//! Benchmark speaker enrollment on LibriSpeech test-clean, converted with
//! tools/librispeech_to_wav.py into $STT_DATA/librispeech_wav (default data/).
//! cargo run --release --example speakers -- n=80 threads=8
//! Use multiples of 80 for equal numbers of same- and cross-sex trials per reader.
//! Use skip=80 to continue on the next pair of sentences for each reader.
//! Add overlap-only to preserve all solo voices or nearby to test the
//! first unused sentences after enrollment instead of the last ones.
//! Acceptance means a nonempty transcript. All target words count toward WER,
//! including deletions when the enrolled engine rejects a target.

use std::collections::BTreeMap;
use std::path::PathBuf;
use stt::{decode_wav, SAMPLE_RATE, STT};

// test-clean reader IDs grouped by the F/M column of LibriSpeech SPEAKERS.TXT.
// https://huggingface.co/datasets/s3prl/librispeech_metadata/blob/main/SPEAKERS.TXT
const READERS: [[u16; 20]; 2] = [
    [
        121, 237, 1221, 1284, 1580, 1995, 2094, 2961, 3570, 3575, 3729, 4446, 4507, 4970, 4992,
        5142, 5683, 6829, 8463, 8555,
    ],
    [
        61, 260, 672, 908, 1089, 1188, 1320, 2300, 2830, 4077, 5105, 5639, 6930, 7021, 7127, 7176,
        7729, 8224, 8230, 8455,
    ],
];

struct Clip {
    path: PathBuf,
    text: String,
    bytes: u64,
}

impl Clip {
    fn audio(&self) -> Vec<f32> {
        let data = std::fs::read(&self.path).unwrap();
        let wav = decode_wav(&data).unwrap();
        assert_eq!(wav.sample_rate, SAMPLE_RATE);
        wav.samples
    }
}

struct Speaker {
    enrollment: Vec<f32>,
    test: Vec<Clip>,
}

fn corpus(nearby: bool) -> BTreeMap<u16, Speaker> {
    let root = std::env::var_os("STT_DATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("data"))
        .join("librispeech_wav");
    let index = std::fs::read_to_string(root.join("transcripts.tsv")).unwrap();
    let mut clips = BTreeMap::<u16, Vec<Clip>>::new();
    for line in index.lines() {
        let (id, text) = line.split_once('\t').unwrap();
        let speaker = id.split_once('-').unwrap().0.parse().unwrap();
        let path = root.join(format!("{id}.wav"));
        let bytes = path.metadata().unwrap().len();
        clips.entry(speaker).or_default().push(Clip {
            path,
            text: text.to_owned(),
            bytes,
        });
    }

    let mut speakers = BTreeMap::new();
    for &id in READERS.iter().flatten() {
        let mut test = clips.remove(&id).expect("expected all test-clean speakers");
        // Enroll from the beginning, test from the opposite end. Exclude the
        // whole last enrollment utterance even when only part of it was used.
        test.sort_by(|a, b| b.path.cmp(&a.path));
        let mut enrollment = Vec::new();
        let len = 12 * SAMPLE_RATE as usize;
        while enrollment.len() < len {
            enrollment.extend(test.pop().expect("insufficient enrollment speech").audio());
        }
        enrollment.truncate(len);
        if nearby {
            test.reverse();
        }
        speakers.insert(id, Speaker { enrollment, test });
    }
    speakers
}

// Retain the entire target. Center and crop or zero-pad the interfering
// sentence, then set the target-to-interferer RMS ratio without clipping.
fn mix(target: &[f32], other: &[f32], db: f32) -> Vec<f32> {
    let n = target.len().min(other.len());
    let a = (target.len() - n) / 2;
    let b = (other.len() - n) / 2;
    let other = &other[b..b + n];
    let energy = |x: &[f32]| x.iter().map(|s| s * s).sum::<f32>();
    let gain = (energy(target) / energy(other)).sqrt() * 10f32.powf(-db / 20.);
    assert!(gain.is_finite());
    let mut out = target.to_vec();
    for (v, &s) in out[a..a + n].iter_mut().zip(other) {
        *v += s * gain;
    }
    let peak = out.iter().map(|v| v.abs()).fold(1., f32::max);
    for v in &mut out {
        *v /= peak;
    }
    out
}

fn errors(reference: &str, heard: &str) -> usize {
    let words: Vec<_> = heard.split_whitespace().collect();
    let mut row: Vec<usize> = (0..=words.len()).collect();
    for word in reference.split_whitespace() {
        let mut diagonal = row[0];
        row[0] += 1;
        for (j, &candidate) in words.iter().enumerate() {
            let e = (diagonal + usize::from(!word.eq_ignore_ascii_case(candidate)))
                .min(1 + row[j].min(row[j + 1]));
            diagonal = std::mem::replace(&mut row[j + 1], e);
        }
    }
    row[words.len()]
}

#[derive(Default)]
struct Trial {
    cross: bool,
    accepted: bool,
    rejected_other: bool,
    solo_unchanged: bool,
    words: usize,
    baseline: [usize; 3],
    filtered: [usize; 3],
}

fn trial(speakers: &BTreeMap<u16, Speaker>, baseline: &STT, i: usize, overlap_only: bool) -> Trial {
    // Alternate F/M and rotate both the pairing and test sentence every 40 trials.
    let (sex, slot, round) = (i % 2, (i / 2) % 20, i / 40);
    let cross = (slot + round) % 2 == 1;
    let speaker = &speakers[&READERS[sex][slot]];
    let other = &speakers[&READERS[sex ^ usize::from(cross)][(slot + 1 + round * 7 % 19) % 20]];
    let target = speaker
        .test
        .get(round)
        .expect("n exceeds unique test sentences");
    // Converted WAVs are mono 16-bit PCM, so size is a proxy for duration.
    let competitor = other
        .test
        .iter()
        .filter(|c| c.text != target.text)
        .min_by_key(|c| c.bytes.abs_diff(target.bytes))
        .unwrap();
    let (clean, interference) = (target.audio(), competitor.audio());
    let mut enrolled = STT::default();
    enrolled
        .enroll_speaker(&speaker.enrollment, SAMPLE_RATE)
        .unwrap();
    if overlap_only {
        enrolled.set_overlap_only(true).unwrap();
    }
    let hear = |engine: &STT, x: &[f32]| engine.transcribe(x, SAMPLE_RATE).unwrap().text;
    let mut result = Trial {
        cross,
        rejected_other: hear(&enrolled, &interference).trim().is_empty(),
        words: target.text.split_whitespace().count(),
        ..Trial::default()
    };
    let audio = [
        clean.as_slice(),
        &mix(&clean, &interference, 0.),
        &mix(&clean, &interference, 6.),
    ];
    for (k, x) in audio.iter().enumerate() {
        let filtered = hear(&enrolled, x);
        if k == 0 {
            result.accepted = !filtered.trim().is_empty();
        }
        let raw = hear(baseline, x);
        if k == 0 {
            result.solo_unchanged = raw == filtered;
        }
        result.baseline[k] = errors(&target.text, &raw);
        result.filtered[k] = errors(&target.text, &filtered);
    }
    result
}

fn main() {
    let mut n: usize = 80;
    let mut skip: usize = 0;
    let mut overlap_only = false;
    let mut nearby = false;
    let mut threads = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(8);
    for arg in std::env::args().skip(1) {
        match arg.split_once('=') {
            None if arg == "overlap-only" => overlap_only = true,
            None if arg == "nearby" => nearby = true,
            Some(("n", value)) => n = value.parse().expect("bad n"),
            Some(("skip", value)) => skip = value.parse().expect("bad skip"),
            Some(("threads", value)) => threads = value.parse().expect("bad thread count"),
            _ => panic!("expected n=80, skip=0, threads=8, nearby or overlap-only"),
        }
    }
    assert!(n > 0 && threads > 0);
    let speakers = corpus(nearby);
    let baseline = STT::default();
    let mut trials: Vec<_> = (0..n).map(|_| Trial::default()).collect();
    std::thread::scope(|scope| {
        let size = n.div_ceil(threads);
        let (speakers, baseline) = (&speakers, &baseline);
        for (part, chunk) in trials.chunks_mut(size).enumerate() {
            scope.spawn(move || {
                for (i, result) in chunk.iter_mut().enumerate() {
                    *result = trial(speakers, baseline, skip + part * size + i, overlap_only);
                }
            });
        }
    });
    println!("LibriSpeech test-clean, 12 s enrollment, 16 kHz mono, nearby={nearby}, overlap-only={overlap_only}");
    for (group, cross) in [
        ("all", None),
        ("same sex", Some(false)),
        ("cross sex", Some(true)),
    ] {
        let subset: Vec<_> = trials
            .iter()
            .filter(|r| cross.is_none_or(|c| c == r.cross))
            .collect();
        let count = subset.len();
        if count == 0 {
            continue;
        }
        let accepted = subset.iter().filter(|r| r.accepted).count();
        let rejected = subset.iter().filter(|r| r.rejected_other).count();
        let unchanged = subset.iter().filter(|r| r.solo_unchanged).count();
        let words: usize = subset.iter().map(|r| r.words).sum();
        println!(
            "{group}: target accepted {accepted}/{count}, impostor rejected {rejected}/{count}, solo unchanged {unchanged}/{count}"
        );
        let pct = |e: usize| e as f64 * 100. / words as f64;
        for (k, level) in ["clean", "0 dB", "+6 dB"].iter().enumerate() {
            let raw = subset.iter().map(|r| r.baseline[k]).sum();
            let filtered = subset.iter().map(|r| r.filtered[k]).sum();
            println!(
                "  {level}: baseline WER {:.2}% ({raw}/{words}), filtered WER {:.2}% ({filtered}/{words})",
                pct(raw),
                pct(filtered)
            );
        }
    }
}
