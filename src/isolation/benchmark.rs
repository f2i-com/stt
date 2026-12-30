//! Native speaker benchmarks. Convert LibriSpeech test-clean with
//! tools/librispeech_to_wav.py into $STT_DATA/librispeech_wav (default data/).
//! cargo test --release --lib isolation::benchmark -- --ignored --nocapture --test-threads=1
//!
//! For the similar-voice cases only, use isolation::benchmark::similar as the filter.
//! The separate CMU ARCTIC check uses $STT_DATA/arctic095 when available.
//! Each row of tests/data/{automatic,similar,arctic}.tsv contains the same/cross-sex pairing,
//! target and interferer WAV IDs for the mixture, then preceding solo WAV IDs
//! in playback order. The recognizer never sees the labels.
//! Each LibriSpeech reader supplies three original trials and two similar-voice trials.
//! See tests/data/README.md for the pairing method and exclusion rules.
//! The sex groups follow LibriSpeech SPEAKERS.TXT as in examples/speakers.rs.
//! Context clips are capped at four seconds. The final target stays complete.
//! Only the final mixed turn is scored against the target transcript.

use super::*;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

const CASES: &str = include_str!("../../tests/data/automatic.tsv");
const SIMILAR: &str = include_str!("../../tests/data/similar.tsv");
const CLOSEST: &str = include_str!("../../tests/data/closest.txt");
const CLOSEST_REPLAY: &str = include_str!("../../tests/data/closest-replay.tsv");
const TRANSFER: &str = include_str!("../../tests/data/transfer.tsv");
const ARCTIC: &str = include_str!("../../tests/data/arctic.tsv");
const ARCTIC_READERS: [&str; 7] = ["awb", "bdl", "jmk", "ksp", "rms", "clb", "slt"];

fn data_root() -> PathBuf {
    std::env::var_os("STT_DATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("data"))
}

struct Corpus {
    root: PathBuf,
    labels: BTreeMap<String, String>,
    arctic: bool,
}

fn librispeech() -> Corpus {
    let root = data_root().join("librispeech_wav");
    let text = std::fs::read_to_string(root.join("transcripts.tsv"))
        .expect("convert LibriSpeech test-clean with tools/librispeech_to_wav.py first");
    let mut labels = BTreeMap::new();
    for line in text.lines() {
        let (id, reference) = line.split_once('\t').unwrap();
        labels.insert(id.to_owned(), reference.to_owned());
    }
    assert_eq!(labels.len(), 2620, "expected all test-clean transcripts");
    Corpus {
        root,
        labels,
        arctic: false,
    }
}

fn arctic_folder(root: &Path, speaker: &str) -> PathBuf {
    root.join(speaker).join(format!("cmu_us_{speaker}_arctic"))
}

fn arctic_female(speaker: &str) -> bool {
    matches!(speaker, "clb" | "slt")
}

// Match the tokenization of the clean ARCTIC benchmark in examples/bench.rs.
fn arctic_text(text: &str) -> String {
    text.to_ascii_lowercase()
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '\''))
        .map(|word| word.trim_matches('\''))
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

impl Corpus {
    fn read(&self, id: &str) -> Vec<f32> {
        let path = if self.arctic {
            let (speaker, clip) = id.split_once('-').unwrap();
            arctic_folder(&self.root, speaker)
                .join("wav")
                .join(format!("{clip}.wav"))
        } else {
            self.root.join(format!("{id}.wav"))
        };
        let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let wav = crate::decode_wav(&bytes).unwrap();
        assert_eq!(wav.sample_rate, SAMPLE_RATE);
        wav.samples
    }
}

fn reader(id: &str) -> &str {
    id.split_once('-').unwrap().0
}

fn evaluate<T: Sync, R: Send>(items: &[T], run: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let workers = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(6);
    std::thread::scope(|scope| {
        let jobs: Vec<_> = items
            .chunks(items.len().div_ceil(workers))
            .map(|part| scope.spawn(|| part.iter().map(&run).collect::<Vec<_>>()))
            .collect();
        jobs.into_iter()
            .flat_map(|job| job.join().unwrap())
            .collect()
    })
}

// Mirror the audio passthrough condition in Voice::transcribe_mode. Identical
// text could hide a mask that changed the samples, so inspect every region.
fn unchanged(voice: Option<&Voice>, samples: &[f32]) -> bool {
    let Some(voice) = voice else { return true };
    let passes = voice.passes(samples, true);
    if passes != conformer::pass_ranges(samples) {
        return false;
    }
    passes.into_iter().all(|range| {
        let pass = &samples[range];
        let regions = turns(pass);
        !regions.is_empty()
            && regions
                .into_iter()
                .all(|r| matches!(voice.select_mode(&pass[r], true), Some(Cow::Borrowed(_))))
    })
}

#[test]
#[ignore = "requires the LibriSpeech test-clean WAV corpus"]
fn automatic_solo() {
    let corpus = librispeech();
    let files: Vec<_> = corpus.labels.keys().collect();
    let outcomes = evaluate(&files, |id| {
        let input = corpus.read(id);
        let mut history = Automatic::default();
        let selected = history.observe_and_select(&input);
        (selected.is_some(), unchanged(selected.as_ref(), &input))
    });
    let selected = outcomes.iter().filter(|v| v.0).count();
    let kept = outcomes.iter().filter(|v| v.1).count();
    println!(
        "Standalone files {} | selected {selected} | unchanged {kept}",
        files.len()
    );
    for (id, (_, kept)) in files.iter().zip(outcomes) {
        if !kept {
            println!("Changed audio {id}");
        }
    }
    assert_eq!(kept, files.len(), "automatic mode changed solo speech");
}

// Keep the complete reference sentence. Center and crop or zero-pad the
// other reader, then equalize RMS over the target duration before summing.
fn mix(target: &[f32], other: &[f32]) -> Vec<f32> {
    let n = target.len().min(other.len());
    let start = (other.len() - n) / 2;
    let other = &other[start..start + n];
    let energy = |x: &[f32]| x.iter().map(|v| v * v).sum::<f32>();
    let gain = (energy(target) / energy(other)).sqrt();
    assert!(gain.is_finite());
    let mut mixed = target.to_vec();
    for (sample, &value) in mixed[(target.len() - n) / 2..].iter_mut().zip(other) {
        *sample += gain * value;
    }
    let peak = mixed.iter().map(|s| s.abs()).fold(1., f32::max);
    for sample in &mut mixed {
        *sample /= peak;
    }
    mixed
}

fn errors(reference: &str, heard: &str) -> usize {
    let words: Vec<_> = heard.split_whitespace().collect();
    let mut row: Vec<usize> = (0..=words.len()).collect();
    for word in reference.split_whitespace() {
        let mut diagonal = row[0];
        row[0] += 1;
        for (i, &candidate) in words.iter().enumerate() {
            let delta = usize::from(!word.eq_ignore_ascii_case(candidate));
            let cost = (diagonal + delta).min(1 + row[i].min(row[i + 1]));
            diagonal = std::mem::replace(&mut row[i + 1], cost);
        }
    }
    row[words.len()]
}

struct Trial {
    turns: usize,
    cross: bool,
    female_arctic_target: bool,
    words: usize,
    raw: usize,
    filtered: usize,
    selected: bool,
    correct: bool,
    clean_unchanged: bool,
}

fn trial(corpus: &Corpus, model: &Conformer, row: &str) -> Trial {
    let fields: Vec<_> = row.split('\t').collect();
    let (target, other) = (fields[1], fields[2]);
    let mut history = Automatic::default();
    let mut origins = Vec::new();
    let mut solo = Automatic::default();
    // Each source line supplies one live input, clipped to four seconds
    // for context only. Use the same observer as the dictation engine.
    for id in &fields[3..] {
        let audio = corpus.read(id);
        let context = &audio[..audio.len().min(4 * SAMPLE_RATE as usize)];
        history.observe(context);
        solo.observe(context);
        origins.push((history.turn, reader(id)));
    }
    let clean = corpus.read(target);
    // Replay the same history with a clean final turn in a separate detector.
    // Never add that clean target to the mixture's history.
    solo.observe(&clean);
    let clean_unchanged = unchanged(solo.primary().as_ref(), &clean);
    let mixed = mix(&clean, &corpus.read(other));
    let raw = model.transcribe(&mixed);
    let heard = dictate(model, &mixed, &[], None, Some(&mut history));
    let voice = history.primary();
    // The selected acoustic profile is cloned from the winning observation.
    // Attribute it to its input turn. A winner from the mixture is ambiguous
    // and receives no credit. Abstentions and rejections still count in WER.
    let correct = voice.as_ref().is_some_and(|v| {
        let profile = v.profile.to_bytes();
        let winner = history
            .history
            .iter()
            .find(|o| o.profile.to_bytes() == profile)
            .unwrap();
        origins
            .iter()
            .find(|(last, _)| winner.turn <= *last)
            .is_some_and(|(_, id)| *id == reader(target))
    });
    let reference = &corpus.labels[target];
    let score = |text: &str| {
        if corpus.arctic {
            errors(reference, &arctic_text(text))
        } else {
            errors(reference, text)
        }
    };
    Trial {
        turns: fields.len() - 4,
        cross: fields[0] == "cross",
        female_arctic_target: arctic_female(reader(target)),
        words: reference.split_whitespace().count(),
        raw: score(&raw),
        filtered: score(&heard.text),
        selected: voice.is_some(),
        correct,
        clean_unchanged,
    }
}

#[test]
#[ignore = "requires the LibriSpeech test-clean WAV corpus"]
fn automatic_conversations() {
    conversations(CASES, librispeech());
}

#[test]
#[ignore = "requires the LibriSpeech test-clean WAV corpus"]
fn similar_conversations() {
    conversations(SIMILAR, librispeech());
}

#[test]
#[ignore = "requires the LibriSpeech test-clean WAV corpus"]
fn similar_enrolled() {
    // Use the same mixtures and target context as the automatic test.
    // Enrol only from earlier solo clips, with no example of the rival.
    let model = crate::embedded_conformer().unwrap();
    let corpus = librispeech();
    let closest: BTreeSet<_> = CLOSEST.lines().collect();
    let rows: Vec<_> = SIMILAR.lines().collect();
    let trials = evaluate(&rows, |row| {
        let fields: Vec<_> = row.split('\t').collect();
        let (target, other) = (fields[1], fields[2]);
        let mut enrollment = Vec::new();
        for &id in &fields[3..] {
            if reader(id) == reader(target) {
                assert_ne!(id, target);
                let solo = corpus.read(id);
                enrollment.extend_from_slice(&solo[..solo.len().min(4 * SAMPLE_RATE as usize)]);
            }
        }
        let voice = Voice::enroll(&enrollment).unwrap();
        let mixed = mix(&corpus.read(target), &corpus.read(other));
        let heard = dictate(&model, &mixed, &[], Some(&voice), None);
        let text = &corpus.labels[target];
        (
            closest.contains(target),
            errors(text, &heard.text),
            text.split_whitespace().count(),
        )
    });
    for (name, restrict) in [("All", false), ("Closest partner", true)] {
        let (mut count, mut edits, mut words) = (0, 0, 0);
        for &(close, errors, n) in &trials {
            if !restrict || close {
                count += 1;
                edits += errors;
                words += n;
            }
        }
        let wer = 100. * edits as f64 / words as f64;
        println!("{name} | {count} mixtures | enrolled 0 dB WER {wer:.2}% ({edits}/{words})");
    }
}

#[test]
fn arctic_manifest() {
    let mut files = BTreeSet::new();
    let mut targets = BTreeMap::new();
    let mut pairs = BTreeMap::new();
    for row in ARCTIC.lines() {
        let fields: Vec<_> = row.split('\t').collect();
        assert_eq!(fields[0], "same");
        assert!((6..=8).contains(&fields.len()));
        let (a, b) = (reader(fields[1]), reader(fields[2]));
        assert!(ARCTIC_READERS.contains(&a) && ARCTIC_READERS.contains(&b));
        assert_ne!(a, b);
        assert_eq!(arctic_female(a), arctic_female(b));
        *pairs.entry((a, b)).or_insert(0) += 1;
        targets.entry(a).or_insert([0; 3])[fields.len() - 6] += 1;
        let mut others = 0;
        for id in &fields[1..] {
            assert!(files.insert(*id));
            assert!([a, b].contains(&reader(id)));
            others += usize::from(reader(id) == b);
        }
        assert_eq!(others, 2);
    }
    assert_eq!(files.len(), 504);
    assert_eq!(pairs.len(), 22);
    for ((a, _), count) in pairs {
        assert_eq!(count, if arctic_female(a) { 12 } else { 3 });
    }
    for speaker in ARCTIC_READERS {
        assert_eq!(targets[speaker], [4; 3]);
    }
    assert_eq!(arctic_text("Well, 'don't' do-it."), "well don't do it");
}

#[test]
#[ignore = "requires the seven CMU ARCTIC 0.95 voices"]
fn arctic_conversations() {
    let root = data_root().join("arctic095");
    // The combined benchmark command also supports LibriSpeech-only installs.
    if !root.exists() {
        eprintln!("Skipping CMU ARCTIC, no {}", root.display());
        return;
    }
    let mut labels = BTreeMap::new();
    for speaker in ARCTIC_READERS {
        let index = arctic_folder(&root, speaker).join("etc/txt.done.data");
        let text =
            std::fs::read_to_string(&index).unwrap_or_else(|e| panic!("{}: {e}", index.display()));
        for line in text.lines() {
            let Some((prefix, rest)) = line.split_once('"') else {
                continue;
            };
            let id = prefix.split_whitespace().nth(1).unwrap();
            let (reference, _) = rest.rsplit_once('"').unwrap();
            labels.insert(format!("{speaker}-{id}"), arctic_text(reference));
        }
    }
    let mut prompts = BTreeSet::new();
    for id in ARCTIC.lines().flat_map(|row| row.split('\t').skip(1)) {
        assert!(prompts.insert(&labels[id]), "repeated ARCTIC prompt {id}");
    }
    conversations(
        ARCTIC,
        Corpus {
            root,
            labels,
            arctic: true,
        },
    );
}

fn conversations(cases: &str, corpus: Corpus) {
    let model = crate::embedded_conformer().unwrap();
    let lines: Vec<_> = cases.lines().collect();
    let trials = evaluate(&lines, |row| trial(&corpus, &model, row));
    let report = |name: &str, keep: fn(&Trial) -> bool| {
        let rows: Vec<_> = trials.iter().filter(|v| keep(v)).collect();
        let count = rows.len();
        let correct = rows.iter().filter(|v| v.correct).count();
        let selected = rows.iter().filter(|v| v.selected).count();
        let clean = rows.iter().filter(|v| v.clean_unchanged).count();
        let words: usize = rows.iter().map(|v| v.words).sum();
        let raw: usize = rows.iter().map(|v| v.raw).sum();
        let auto: usize = rows.iter().map(|v| v.filtered).sum();
        let pct = |e| 100. * e as f64 / words as f64;
        println!(
            "{name} | identified {correct}/{count} | other or ambiguous {} | abstained {} | clean unchanged {clean}/{count}",
            selected - correct,
            count - selected
        );
        println!(
            "  0 dB target WER unfiltered {:.2}% ({raw}/{words}) | automatic {:.2}% ({auto}/{words})",
            pct(raw),
            pct(auto)
        );
    };
    report("All", |_| true);
    report("2 target turns", |v| v.turns == 2);
    report("3 target turns", |v| v.turns == 3);
    report("4 target turns", |v| v.turns == 4);
    if corpus.arctic {
        report("Male targets", |v| !v.female_arctic_target);
        report("Female targets", |v| v.female_arctic_target);
    } else if trials.iter().any(|v| v.cross) {
        report("Same sex", |v| !v.cross);
        report("Cross sex", |v| v.cross);
    }
}

#[test]
fn validates_conversation_design_and_scoring() {
    let mut files = BTreeSet::new();
    let mut pairs = BTreeSet::new();
    let mut readers = BTreeSet::new();
    let mut counts = BTreeMap::new();
    for line in CASES.lines() {
        let fields: Vec<_> = line.split('\t').collect();
        let (target, other) = (reader(fields[1]), reader(fields[2]));
        readers.insert(target);
        assert_ne!(target, other);
        assert!(pairs.insert((target, other)));
        assert!(matches!(fields[0], "cross" | "same"));
        assert!((6..=8).contains(&fields.len()));
        let mut distractors = 0;
        for (i, id) in fields[1..].iter().enumerate() {
            assert!(files.insert(*id));
            assert!([target, other].contains(&reader(id)));
            distractors += usize::from(i >= 2 && reader(id) == other);
        }
        assert_eq!(distractors, 1);
        let turns = fields.len() - 4;
        assert_eq!(counts.insert((target, turns), fields[0]), None);
    }
    assert_eq!(readers.len(), 40);
    assert_eq!(files.len(), 720);
    assert_eq!(counts.len(), 120);
    for turns in 2..=4 {
        let cross = counts
            .iter()
            .filter(|((_, n), group)| *n == turns && **group == "cross")
            .count();
        assert_eq!(cross, 20);
    }
    assert_eq!(errors("a b c", ""), 3);
    assert_eq!(errors("one more phrase", "ONE longer phrase here"), 2);
}

// Two independent calibration utterances and the remaining number of
// available recordings for each reader. Ordered by numeric reader ID.
// Groups follow the F/M labels in LibriSpeech SPEAKERS.TXT.
const CALIBRATION: [(char, &str, &str, usize); 40] = [
    ('M', "61-70970-0037", "61-70968-0024", 22),
    ('F', "121-127105-0013", "121-121726-0007", 22),
    ('F', "237-134500-0033", "237-126133-0011", 22),
    ('M', "260-123286-0023", "260-123288-0027", 22),
    ('M', "672-122797-0007", "672-122797-0056", 22),
    ('M', "908-31957-0020", "908-31957-0007", 22),
    ('M', "1089-134686-0015", "1089-134691-0022", 22),
    ('M', "1188-133604-0039", "1188-133604-0025", 15),
    ('F', "1221-135767-0005", "1221-135767-0010", 12),
    ('F', "1284-1180-0015", "1284-1180-0009", 22),
    ('M', "1320-122612-0005", "1320-122617-0031", 22),
    ('F', "1580-141084-0016", "1580-141083-0002", 22),
    ('F', "1995-1826-0017", "1995-1837-0029", 22),
    ('F', "2094-142345-0054", "2094-142345-0048", 22),
    ('M', "2300-131720-0014", "2300-131720-0041", 12),
    ('M', "2830-3980-0023", "2830-3980-0037", 22),
    ('F', "2961-961-0015", "2961-961-0013", 12),
    ('F', "3570-5694-0013", "3570-5695-0003", 17),
    ('F', "3575-170457-0048", "3575-170457-0028", 22),
    ('F', "3729-6852-0037", "3729-6852-0038", 13),
    ('M', "4077-13751-0001", "4077-13751-0000", 10),
    ('F', "4446-2275-0029", "4446-2275-0000", 22),
    ('F', "4507-16021-0049", "4507-16021-0051", 22),
    ('F', "4970-29095-0024", "4970-29095-0034", 22),
    ('F', "4992-23283-0018", "4992-23283-0010", 22),
    ('M', "5105-28240-0004", "5105-28240-0000", 22),
    ('F', "5142-33396-0042", "5142-33396-0052", 22),
    ('M', "5639-40744-0029", "5639-40744-0006", 13),
    ('F', "5683-32865-0008", "5683-32866-0028", 22),
    ('F', "6829-68769-0034", "6829-68771-0005", 22),
    ('M', "6930-81414-0008", "6930-76324-0004", 22),
    ('M', "7021-79740-0001", "7021-85628-0020", 22),
    ('M', "7127-75946-0020", "7127-75947-0007", 22),
    ('M', "7176-92135-0036", "7176-92135-0044", 22),
    ('M', "7729-102255-0035", "7729-102255-0025", 14),
    ('M', "8224-274381-0011", "8224-274384-0005", 6),
    ('M', "8230-279154-0023", "8230-279154-0022", 12),
    ('M', "8455-210777-0018", "8455-210777-0039", 22),
    ('F', "8463-294828-0033", "8463-287645-0012", 22),
    ('F', "8555-284447-0018", "8555-284447-0003", 22),
];

#[test]
fn similar_manifest() {
    let mut used: BTreeSet<_> = CASES
        .lines()
        .flat_map(|line| line.split('\t').skip(1))
        .collect();
    used.extend(["61-70968-0048", "61-70968-0018", "121-127105-0033"]);
    let mut readers = BTreeMap::new();
    for (group, a, b, _) in CALIBRATION {
        assert!(used.insert(a) && used.insert(b));
        assert_eq!(reader(a), reader(b));
        assert!(readers.insert(reader(a), group).is_none());
    }
    let closest: BTreeSet<_> = CLOSEST.lines().collect();
    assert_eq!(closest.len(), 37);
    let mut contexts = BTreeMap::new();
    let mut pairs = BTreeSet::new();
    let mut targets = BTreeMap::new();
    let mut turns = [0; 3];
    for line in SIMILAR.lines() {
        let fields: Vec<_> = line.split('\t').collect();
        assert_eq!(fields[0], "same");
        assert!((6..=8).contains(&fields.len()));
        turns[fields.len() - 6] += 1;
        let (a, b) = (reader(fields[1]), reader(fields[2]));
        assert_ne!(a, b);
        assert_eq!(readers[a], readers[b]);
        assert!(pairs.insert((a, b)));
        if closest.contains(fields[1]) {
            contexts.insert((a, b), fields[3..].to_vec());
        }
        *targets.entry(a).or_insert(0) += 1;
        let mut others = 0;
        for id in &fields[1..] {
            assert!(used.insert(*id), "trial audio must be distinct");
            let speaker = reader(id);
            assert!(speaker == a || speaker == b);
            others += usize::from(speaker == b);
        }
        // Exactly one solo and one mixed utterance from the other reader.
        assert_eq!(others, 2);
    }
    assert_eq!(pairs.len(), 80);
    assert_eq!(contexts.len(), closest.len());
    assert_eq!(targets.len(), 40);
    assert!(targets.values().all(|&count| count == 2));
    assert_eq!(turns, [28, 26, 26]);

    // Reuse the original ordered pair and exact solo history. Both final
    // utterances must be fresh across all trials and calibration clips.
    let mut repeats = BTreeMap::new();
    for row in CLOSEST_REPLAY.lines() {
        let fields: Vec<_> = row.split('\t').collect();
        assert_eq!(fields[0], "same");
        let pair = (reader(fields[1]), reader(fields[2]));
        assert_eq!(fields[3..], contexts[&pair]);
        assert!(used.insert(fields[1]) && used.insert(fields[2]));
        *repeats.entry(pair).or_insert(0) += 1;
    }
    assert_eq!(CLOSEST_REPLAY.lines().count(), 41);
    assert_eq!(repeats.len(), 25);
    assert!(repeats.values().all(|&n| n <= 2));

    // These conversations may reuse earlier context, but every final
    // utterance must be new to all three preceding mixture manifests.
    let mut unique = BTreeSet::new();
    let mut turns = [0; 3];
    for row in TRANSFER.lines() {
        let fields: Vec<_> = row.split('\t').collect();
        assert!((6..=8).contains(&fields.len()));
        assert_eq!(fields[0], "same");
        turns[fields.len() - 6] += 1;
        let (a, b) = (reader(fields[1]), reader(fields[2]));
        assert_ne!(a, b);
        assert_eq!(readers[a], readers[b]);
        assert!(used.insert(fields[1]) && used.insert(fields[2]));
        let mut rivals = 0;
        for id in &fields[1..] {
            assert!(unique.insert(*id));
            assert!(reader(id) == a || reader(id) == b);
            rivals += usize::from(reader(id) == b);
        }
        assert_eq!(rivals, 2);
    }
    assert_eq!(turns, [16; 3]);
    assert_eq!(unique.len(), 288);
}

// Recompute the original pairing on separate recordings, without inspecting
// any trial audio or ASR results. Keep this rule fixed as selection evolves.
#[test]
#[ignore = "requires the LibriSpeech test-clean WAV corpus"]
fn similar_calibration() {
    let corpus = librispeech();
    let references = evaluate(&CALIBRATION, |&(_, a, b, _)| {
        let mut clip = corpus.read(a);
        clip.extend(corpus.read(b));
        let (spectral, print) = separate::reference(&clip);
        (SpeakerProfile::enroll(&clip).unwrap(), spectral, print)
    });
    let dot = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(x, y)| x * y).sum::<f32>();
    let mut candidates = Vec::new();
    for (i, (p, a, v)) in references.iter().enumerate() {
        for (j, (q, b, w)) in references.iter().enumerate() {
            if i == j || CALIBRATION[i].0 != CALIBRATION[j].0 {
                continue;
            }
            let spectral = dot(a, b) / (dot(a, a) * dot(b, b)).sqrt().max(1e-8);
            let similarity = dot(v, w) + 2. * (p.similarity(q) + spectral);
            candidates.push((similarity, i, j));
        }
    }
    // Sort decreasingly. Stable sort preserves numeric target then candidate
    // order on ties. Reserve eight target recordings (six for the smallest
    // pool). Each appearance as the interfering reader uses two more.
    candidates.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut capacity = CALIBRATION.map(|(_, _, _, n)| n.saturating_sub(8) / 2);
    let mut ranks = [0; 40];
    let mut chosen = vec![Vec::new(); 40];
    let mut selected = Vec::new();
    let mut by_rank = [0; 19];
    let mut nearest = BTreeSet::new();
    for &(score, i, j) in &candidates {
        ranks[i] += 1;
        if chosen[i].len() < 2 && capacity[j] > 0 {
            capacity[j] -= 1;
            chosen[i].push(j);
            selected.push(score);
            by_rank[ranks[i] - 1] += 1;
            if ranks[i] == 1 {
                nearest.insert((reader(CALIBRATION[i].1), reader(CALIBRATION[j].1)));
            }
        }
    }
    let expected = chosen.iter().enumerate().flat_map(|(i, others)| {
        others
            .iter()
            .map(move |&j| (reader(CALIBRATION[i].1), reader(CALIBRATION[j].1)))
    });
    let actual = SIMILAR.lines().map(|line| {
        let mut fields = line.split('\t').skip(1);
        (
            reader(fields.next().unwrap()),
            reader(fields.next().unwrap()),
        )
    });
    assert!(actual.eq(expected), "the frozen acoustic pairing changed");
    let closest = SIMILAR.lines().filter_map(|row| {
        let mut fields = row.split('\t').skip(1);
        let target = fields.next().unwrap();
        let other = fields.next().unwrap();
        nearest
            .contains(&(reader(target), reader(other)))
            .then_some(target)
    });
    assert!(
        closest.eq(CLOSEST.lines()),
        "the nearest-speaker subset changed"
    );
    assert_eq!(&by_rank[..3], &[37, 37, 6]);
    let median = |v: &[f32]| (v[v.len() / 2 - 1] + v[v.len() / 2]) / 2.;
    let scores: Vec<_> = candidates.iter().map(|x| x.0).collect();
    println!(
        "Median acoustic similarity {:.3} selected versus {:.3} across all same-sex pairs",
        median(&selected),
        median(&scores)
    );
}
