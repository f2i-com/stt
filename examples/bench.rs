//! Multi-core accuracy & speed benchmark suite for STT (`stt.computer`).
//!
//! Expects public evaluation datasets unpacked under `data/` (or `$STT_DATA`):
//!   cargo run --release --example bench -- librispeech [n=200] [model=path.bin]
//!   cargo run --release --example bench -- librispeech n=200 peak=0.001 [pcm16]
//!   cargo run --release --example bench -- librispeech stream skip=600 n=300 [noise=exercise_bike snr=10]
//!     stream feeds each clip to the detector in 1024-sample packets, then flushes it.
//!     noise mixes in a Speech Commands background with 1 s on either side of the clip.
//!     peak scales each clip to an absolute peak (0.001 is -60 dBFS).
//!     pcm16 rounds the scaled samples to signed 16-bit PCM before recognition.
//!   cargo run --release --example bench -- arctic [n=200] [set=b]
//!   cargo run --release --example bench -- commands [n=500] [hints] [silence] [other] [stream] [pad_ms=2000]
//!     n limits isolated words across labels. Add silence to check all _silence_ clips too.
//!     pad_ms adds that much digital silence before and after each clip.
//!     other adds the first 100 test examples of each of the 25 remaining words.
//!     validation instead runs the first 100 validation clips per word across all 35 words.
//!     hints supplies the same ten command labels for all clips, including silence and other.
//!   cargo run --release --example bench -- fsdd [k=3] [gated]
//!   cargo run --release --example bench -- live [k=1] [stream]

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Instant;
use stt::{decode_wav, CommandSet, Conformer, Resampler, Segmenter, SegmenterConfig, SAMPLE_RATE};

struct Args(HashMap<String, String>);

impl Args {
    fn parse(iter: impl Iterator<Item = String>) -> Self {
        let mut map = HashMap::new();
        for a in iter {
            match a.split_once('=') {
                Some((k, v)) => map.insert(k.to_string(), v.to_string()),
                None => map.insert(a, "1".to_string()),
            };
        }
        Args(map)
    }

    fn str(&self, key: &str, default: &str) -> String {
        self.0.get(key).cloned().unwrap_or_else(|| default.to_string())
    }

    fn num<T: std::str::FromStr>(&self, key: &str, default: T) -> T {
        match self.0.get(key) {
            Some(v) => v.parse().unwrap_or_else(|_| panic!("bad value for {key}: {v}")),
            None => default,
        }
    }

    fn flag(&self, key: &str) -> bool {
        self.0.get(key).map(|v| v != "0" && v != "false").unwrap_or(false)
    }
}

fn par_map<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .min(items.len().max(1));
    let next = AtomicUsize::new(0);
    let parts: Vec<Vec<(usize, R)>> = std::thread::scope(|s| {
        let handles: Vec<_> = (0..threads)
            .map(|_| {
                s.spawn(|| {
                    let mut local = Vec::new();
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        if i >= items.len() {
                            break;
                        }
                        local.push((i, f(&items[i])));
                    }
                    local
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let mut out: Vec<Option<R>> = (0..items.len()).map(|_| None).collect();
    for part in parts {
        for (i, r) in part {
            out[i] = Some(r);
        }
    }
    out.into_iter().map(|o| o.unwrap()).collect()
}

fn pct(num: usize, den: usize) -> f64 {
    100.0 * num as f64 / den.max(1) as f64
}

fn tokenize(text: &str) -> Vec<String> {
    text.to_ascii_lowercase()
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '\''))
        .map(|w| w.trim_matches('\'').to_string())
        .filter(|w| !w.is_empty())
        .collect()
}

fn edit_distance<T: PartialEq>(a: &[T], b: &[T]) -> usize {
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0usize; b.len() + 1];
    for i in 1..=a.len() {
        cur[0] = i;
        for j in 1..=b.len() {
            let sub = prev[j - 1] + usize::from(a[i - 1] != b[j - 1]);
            cur[j] = sub.min(prev[j] + 1).min(cur[j - 1] + 1);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

fn data_root() -> PathBuf {
    std::env::var("STT_DATA")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/data")))
}

fn load_conformer(args: &Args) -> Arc<Conformer> {
    let path = args.str("model", "");
    if path.is_empty() {
        #[cfg(feature = "embedded-model")]
        {
            stt::embedded_conformer().expect("embedded model unavailable")
        }
        #[cfg(not(feature = "embedded-model"))]
        {
            eprintln!("This benchmark needs model=path.bin when built without embedded-model");
            std::process::exit(2);
        }
    } else {
        let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("cannot read {path}: {e}"));
        Arc::new(Conformer::from_bytes(&bytes).unwrap_or_else(|e| panic!("invalid {path}: {e}")))
    }
}

fn read_mono_16k(path: &Path) -> Vec<f32> {
    let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
    let audio = decode_wav(&bytes).unwrap_or_else(|e| panic!("cannot decode {}: {e}", path.display()));
    if audio.sample_rate == SAMPLE_RATE {
        audio.samples
    } else {
        let mut out = Vec::new();
        let mut resampler = Resampler::new(audio.sample_rate, SAMPLE_RATE);
        resampler.process(&audio.samples, &mut out);
        resampler.finish(&mut out);
        out
    }
}

fn detect_speech(samples: &[f32]) -> Vec<stt::Utterance> {
    let mut seg = Segmenter::for_dictation(SAMPLE_RATE, stt::dictation::dictation_segmenter());
    let mut found = Vec::new();
    for packet in samples.chunks(1024) {
        seg.push(packet, &mut found);
    }
    seg.flush(&mut found);
    found
}

fn transcribe_stream(samples: &[f32], transcribe: impl Fn(&[f32]) -> String) -> String {
    detect_speech(samples).iter().map(|u| transcribe(&u.samples)).collect::<Vec<_>>().join(" ")
}

// Choose a repeatable section of the background recording for each clip.
// Match RMS over the original clip, excluding the extra second at each end.
fn mix_noise(samples: &[f32], noise: &[f32], snr_db: f32) -> Vec<f32> {
    let pad = SAMPLE_RATE as usize;
    let len = samples.len() + 2 * pad;
    assert!(noise.len() >= len, "background recording too short");
    let start = samples.len().wrapping_mul(53_359) % (noise.len() - len + 1);
    let bed = &noise[start..start + len];
    let power = |x: &[f32]| x.iter().map(|v| v * v).sum::<f32>();
    let gain = (power(samples) / power(&bed[pad..pad + samples.len()]).max(1e-12)).sqrt()
        * 10.0f32.powf(-snr_db / 20.0);
    let mut audio: Vec<_> = bed.iter().map(|v| v * gain).collect();
    for (v, s) in audio[pad..].iter_mut().zip(samples) {
        *v += s;
    }
    for v in &mut audio {
        *v = v.clamp(-1.0, 1.0);
    }
    audio
}

fn score_wer(
    name: &str,
    items: &[(String, PathBuf)],
    show: usize,
    transcribe: impl Fn(&mut [f32]) -> String + Sync,
) {
    let started = Instant::now();
    let results = par_map(items, |(text, path)| {
        let mut samples = read_mono_16k(path);
        let heard = transcribe(&mut samples);
        (tokenize(text), tokenize(&heard), samples.len())
    });
    let elapsed = started.elapsed().as_secs_f64();
    let words: usize = results.iter().map(|r| r.0.len()).sum();
    let errors: usize = results.iter().map(|r| edit_distance(&r.0, &r.1)).sum();
    let exact = results.iter().filter(|r| r.0 == r.1).count();
    let audio_secs: f64 = results.iter().map(|r| r.2 as f64 / 16_000.0).sum();
    println!(
        "{name}: WER {:.2}% ({errors} errors / {words} words, {} clips, {:.1}% exact); {:.2} h audio in {:.1} s on all cores",
        pct(errors, words),
        results.len(),
        pct(exact, results.len()),
        audio_secs / 3600.0,
        elapsed
    );
    for r in results.iter().filter(|r| r.0 != r.1).take(show) {
        println!("    said:  {}\n    heard: {}", r.0.join(" "), r.1.join(" "));
    }
}

fn bench_librispeech(args: &Args) {
    let model = load_conformer(args);
    let limit: usize = args.num("n", usize::MAX);
    let show: usize = args.num("show", 0);
    let root = data_root().join("librispeech_wav");
    let index = std::fs::read_to_string(root.join("transcripts.tsv"))
        .expect("expected data/librispeech_wav/transcripts.tsv");
    let items: Vec<(String, PathBuf)> = index
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .skip(args.num("skip", 0))
        .map(|(id, text)| (text.to_string(), root.join(format!("{id}.wav"))))
        .take(limit)
        .collect();
    let peak = args.0.get("peak").map(|value| {
        let target: f32 = value.parse().expect("expected a numeric peak");
        assert!(target > 0.0 && target <= 1.0, "expected 0 < peak <= 1");
        println!("Scaling each clip to peak {target}");
        target
    });
    let pcm16 = args.flag("pcm16");
    let stream = args.flag("stream");
    let snr = args.num("snr", 10.0f32);
    let noise = args.0.get("noise").map(|name| {
        println!("Mixing {name} at {snr} dB SNR");
        read_mono_16k(&data_root().join("speech_commands_full/_background_noise_").join(format!("{name}.wav")))
    });
    if pcm16 {
        println!("Rounding input to signed 16-bit PCM");
    }
    let name = if stream { "LibriSpeech test-clean (streamed)" } else { "LibriSpeech test-clean" };
    score_wer(name, &items, show, |samples| {
        let mut mixed = noise.as_ref().map(|bed| mix_noise(samples, bed, snr));
        let samples = mixed.as_deref_mut().unwrap_or(samples);
        if let Some(target) = peak {
            let max = samples.iter().fold(0.0f32, |m, x| m.max(x.abs()));
            if max > 0.0 {
                for sample in samples.iter_mut() {
                    *sample = *sample * target / max;
                }
            }
        }
        if pcm16 {
            for sample in samples.iter_mut() {
                *sample = (*sample * 32768.0).round().clamp(-32768.0, 32767.0) / 32768.0;
            }
        }
        if stream {
            transcribe_stream(samples, |s| model.transcribe(s))
        } else {
            model.transcribe(samples)
        }
    });
}

fn bench_arctic(args: &Args) {
    let model = load_conformer(args);
    let prefix = match args.str("set", "b").as_str() {
        "a" => "arctic_a",
        "b" => "arctic_b",
        _ => panic!("expected set=a or set=b"),
    };
    let limit: usize = args.num("n", 200);
    let show: usize = args.num("show", 0);
    for speaker in args.str("speakers", "bdl,slt,clb,rms,jmk,awb,ksp").split(',') {
        let root = data_root()
            .join("arctic095")
            .join(speaker)
            .join(format!("cmu_us_{speaker}_arctic"));
        let index = std::fs::read_to_string(root.join("etc").join("txt.done.data"))
            .unwrap_or_else(|e| panic!("cannot read ARCTIC transcripts for {speaker}: {e}"));
        let mut items = Vec::new();
        for line in index.lines() {
            let Some(id) = line.split_whitespace().nth(1) else { continue };
            if !id.starts_with(prefix) {
                continue;
            }
            let (Some(q0), Some(q1)) = (line.find('"'), line.rfind('"')) else { continue };
            if q1 <= q0 {
                continue;
            }
            let wav = root.join("wav").join(format!("{id}.wav"));
            if wav.exists() {
                items.push((line[q0 + 1..q1].to_string(), wav));
            }
            if items.len() >= limit {
                break;
            }
        }
        score_wer(&format!("CMU ARCTIC {speaker}"), &items, show, |samples| model.transcribe(samples));
    }
}

fn bench_speech_commands_dictation(args: &Args) {
    let model = load_conformer(args);
    let limit: usize = args.num("n", usize::MAX);
    let show: usize = args.num("show", 0);
    let root = data_root().join("speech_commands");
    let words = ["yes", "no", "up", "down", "left", "right", "on", "off", "stop", "go"];
    let hints = args.flag("hints").then(|| {
        let mut labels = words.map(String::from);
        labels.sort_unstable();
        println!("Hints for all Speech Commands clips: {}", labels.join(", "));
        labels
    });
    let stream = args.flag("stream");
    let pad_ms = args.num("pad_ms", 0usize);
    let pad = pad_ms * SAMPLE_RATE as usize / 1000;
    if pad > 0 {
        println!("Adding {pad_ms} ms of silence at each end");
    }
    let padded = |samples: &[f32]| {
        let mut out = vec![0.0; samples.len() + 2 * pad];
        out[pad..pad + samples.len()].copy_from_slice(samples);
        out
    };
    let decode = |samples: &[f32]| match &hints {
        Some(labels) => model.transcribe_with_hints(samples, labels).text,
        None => model.transcribe(samples),
    };
    let transcribe = |samples: &mut [f32]| {
        let audio = (pad > 0).then(|| padded(samples));
        let samples = audio.as_deref().unwrap_or(samples);
        if stream {
            transcribe_stream(samples, decode)
        } else {
            decode(samples)
        }
    };
    if stream {
        println!("Streaming through the dictation detector");
    }
    let subset = |name: &str, exclude_commands: bool| {
        let full = data_root().join("speech_commands_full");
        let index = std::fs::read_to_string(full.join(name))
            .unwrap_or_else(|e| panic!("cannot read {}: {e}", full.join(name).display()));
        let mut counts = HashMap::new();
        let mut clips = Vec::new();
        for (word, file) in index.lines().filter_map(|line| line.split_once('/')) {
            let count = counts.entry(word).or_insert(0);
            if *count < 100 && !(exclude_commands && words.contains(&word)) {
                clips.push((word.to_string(), full.join(word).join(file)));
                *count += 1;
            }
        }
        clips
    };
    if args.flag("validation") {
        let clips = subset("validation_list.txt", false);
        score_wer("Speech Commands (validation)", &clips, show, transcribe);
        return;
    }
    let wav_files = |word: &str| {
        let mut files: Vec<PathBuf> = std::fs::read_dir(root.join(word))
            .unwrap_or_else(|e| panic!("cannot read {}: {e}", root.join(word).display()))
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "wav"))
            .collect();
        files.sort();
        files
    };
    // Take one clip per label each round so small subsets cover all ten words.
    let mut groups = words.map(|word| (word, wav_files(word).into_iter()));
    let mut items = Vec::new();
    while items.len() < limit {
        let before = items.len();
        for (word, files) in &mut groups {
            if let Some(path) = files.next() {
                items.push((word.to_string(), path));
            }
        }
        if items.len() == before {
            break;
        }
    }
    items.truncate(limit);
    score_wer("Speech Commands (isolated words)", &items, show, transcribe);

    if args.flag("silence") {
        let clips = wav_files("_silence_");
        if stream {
            let triggers = par_map(&clips, |path| !detect_speech(&padded(&read_mono_16k(path))).is_empty());
            let count = triggers.iter().filter(|&&v| v).count();
            println!("Speech Commands (silence): {count}/{} triggered the detector", clips.len());
        }
        let results = par_map(&clips, |path| !transcribe(&mut read_mono_16k(path)).trim().is_empty());
        let nonempty = results.iter().filter(|&&heard| heard).count();
        println!("Speech Commands (silence): {nonempty}/{} non-empty transcriptions", clips.len());
    }

    if args.flag("other") {
        let other = subset("testing_list.txt", true);
        score_wer("Speech Commands (other words)", &other, show, transcribe);
    }
}

fn bench_fsdd(args: &Args) {
    let k: usize = args.num("k", 3);
    let gated = args.flag("gated");
    let fsdd = data_root().join("fsdd").join("recordings");
    let names = ["zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine"];
    let speakers = ["george", "jackson", "lucas", "nicolas", "theo", "yweweler"];
    let results = par_map(&speakers, |speaker| {
        let mut set = CommandSet::new(8_000);
        if !gated {
            set.max_distance = f32::INFINITY;
            set.max_ratio = f32::INFINITY;
        }
        for (d, name) in names.iter().enumerate() {
            for take in 0..k {
                let p = fsdd.join(format!("{d}_{speaker}_{take}.wav"));
                let audio = decode_wav(&std::fs::read(p).unwrap()).unwrap();
                assert!(set.enroll(name, &audio.samples));
            }
        }
        let mut right = 0usize;
        let mut total = 0usize;
        for (d, name) in names.iter().enumerate() {
            for take in k..50 {
                let p = fsdd.join(format!("{d}_{speaker}_{take}.wav"));
                let audio = decode_wav(&std::fs::read(p).unwrap()).unwrap();
                total += 1;
                let mut found = Vec::new();
                let samples = if gated {
                    let mut seg = Segmenter::new(8_000, SegmenterConfig::default());
                    seg.push(&[0.0; 8000], &mut found);
                    seg.push(&audio.samples, &mut found);
                    seg.push(&[0.0; 8000], &mut found);
                    seg.flush(&mut found);
                    let Some(utterance) = found.first() else { continue };
                    &utterance.samples
                } else {
                    &audio.samples
                };
                if let Some(m) = set.recognize(samples) {
                    if (!gated || m.accepted) && set.labels()[m.label] == *name {
                        right += 1;
                    }
                }
            }
        }
        (right, total)
    });
    let right: usize = results.iter().map(|r| r.0).sum();
    let total: usize = results.iter().map(|r| r.1).sum();
    println!(
        "FSDD taught digits ({} speakers, {k} examples/digit{}): {:.2}% correct ({right}/{total})",
        speakers.len(),
        if gated { ", gated, default acceptance" } else { "" },
        pct(right, total)
    );
}

fn bench_live_commands(args: &Args) {
    let k: usize = args.num("k", 1);
    let min_words: usize = args.num("minwords", 15);
    let max_speakers: usize = args.num("speakers", 400);
    let streamed = args.flag("stream");

    let root = data_root().join("speech_commands_full");
    let mut map: BTreeMap<String, BTreeMap<String, Vec<PathBuf>>> = BTreeMap::new();
    for dir in std::fs::read_dir(&root)
        .unwrap_or_else(|e| panic!("cannot list {}: {e}", root.display()))
        .flatten()
    {
        let word = dir.file_name().to_string_lossy().to_string();
        if !dir.path().is_dir() || word.starts_with('_') {
            continue;
        }
        if let Ok(files) = std::fs::read_dir(dir.path()) {
            for path in files.flatten().map(|f| f.path()) {
                if path.extension().is_some_and(|x| x == "wav") {
                    let stem = path.file_stem().unwrap().to_string_lossy().to_string();
                    let speaker = stem.split('_').next().unwrap_or("").to_string();
                    map.entry(speaker).or_default().entry(word.clone()).or_default().push(path);
                }
            }
        }
    }
    for words in map.values_mut() {
        for takes in words.values_mut() {
            takes.sort();
        }
    }

    let chosen: Vec<(&String, &BTreeMap<String, Vec<PathBuf>>)> = map
        .iter()
        .filter(|(_, words)| words.values().filter(|t| t.len() > k).count() >= min_words)
        .take(max_speakers)
        .collect();

    #[derive(Clone, Copy)]
    struct Trial {
        in_vocab: bool,
        correct: bool,
        distance: f32,
        ratio: f32,
        heard: bool,
    }

    let per_speaker: Vec<Vec<Trial>> = par_map(&chosen, |(_, words)| {
        let mut set = CommandSet::new(16_000);
        set.max_distance = f32::INFINITY;
        set.max_ratio = f32::INFINITY;
        let mut tests: Vec<(Option<String>, &PathBuf)> = Vec::new();
        for (word, takes) in words.iter() {
            if takes.len() > k {
                let mut enrolled = 0;
                for take in takes {
                    let ok = enrolled < k
                        && std::fs::read(take)
                            .ok()
                            .and_then(|b| decode_wav(&b).ok())
                            .is_some_and(|a| a.sample_rate == 16_000 && set.enroll(word, &a.samples));
                    if ok {
                        enrolled += 1;
                    } else {
                        tests.push((Some(word.clone()), take));
                    }
                }
            } else {
                for take in takes {
                    tests.push((None, take));
                }
            }
        }

        let labels = set.labels().to_vec();
        let mut trials = Vec::new();
        let mut judge = |truth: &Option<String>, m: Option<stt::Match>| {
            let in_vocab = truth.as_ref().is_some_and(|w| labels.contains(w));
            match m {
                Some(m) => trials.push(Trial {
                    in_vocab,
                    correct: truth.as_deref() == Some(labels[m.label].as_str()),
                    distance: m.distance,
                    ratio: m.runner_up.map(|(_, d)| m.distance / d).unwrap_or(0.0),
                    heard: true,
                }),
                None => trials.push(Trial {
                    in_vocab,
                    correct: false,
                    distance: f32::INFINITY,
                    ratio: 1.0,
                    heard: false,
                }),
            }
        };

        if streamed {
            let mut seg = Segmenter::new(16_000, SegmenterConfig::default());
            let mut found = Vec::new();
            let mut clip_starts = Vec::new();
            let mut pos = 0u64;
            for (_, path) in &tests {
                let clip = std::fs::read(path)
                    .ok()
                    .and_then(|b| decode_wav(&b).ok())
                    .map(|a| a.samples)
                    .unwrap_or_default();
                let mut samples = Vec::with_capacity(clip.len() + 11_200);
                if clip.len() >= 1600 {
                    let quietest = (0..=clip.len() - 1600)
                        .step_by(400)
                        .min_by(|&a, &b| {
                            let e = |s: usize| clip[s..s + 1600].iter().map(|v| v * v).sum::<f32>();
                            e(a).total_cmp(&e(b))
                        })
                        .unwrap_or(0);
                    for _ in 0..7 {
                        samples.extend_from_slice(&clip[quietest..quietest + 1600]);
                    }
                }
                samples.extend_from_slice(&clip);
                clip_starts.push((pos, pos + samples.len() as u64));
                for chunk in samples.chunks(1600) {
                    seg.push(chunk, &mut found);
                }
                pos += samples.len() as u64;
            }
            seg.flush(&mut found);
            let mut matched: Vec<Option<stt::Match>> = vec![None; tests.len()];
            for utt in &found {
                let mid = utt.start_sample + utt.samples.len() as u64 / 2;
                let Some(idx) = clip_starts.iter().position(|&(s, e)| mid >= s && mid < e) else {
                    continue;
                };
                if let Some(m) = set.recognize(&utt.samples) {
                    if matched[idx].as_ref().is_none_or(|prev| m.distance < prev.distance) {
                        matched[idx] = Some(m);
                    }
                }
            }
            for ((truth, _), m) in tests.iter().zip(matched) {
                judge(truth, m);
            }
        } else {
            for (truth, path) in &tests {
                let m = std::fs::read(path)
                    .ok()
                    .and_then(|b| decode_wav(&b).ok())
                    .and_then(|a| set.recognize(&a.samples));
                judge(truth, m);
            }
        }
        trials
    });

    let trials: Vec<_> = per_speaker.into_iter().flatten().collect();
    let known: Vec<_> = trials.iter().filter(|t| t.in_vocab).collect();
    let unknown: Vec<_> = trials.iter().filter(|t| !t.in_vocab).collect();
    println!(
        "Speech Commands taught ({} speakers, k={k}{}): {:.1}% top-1 accuracy ({} clips)",
        chosen.len(),
        if streamed { ", streamed" } else { "" },
        pct(known.iter().filter(|t| t.correct).count(), known.len()),
        known.len()
    );
    let accepted = |t: &&Trial| t.heard && t.distance <= 4.6 && t.ratio <= 0.92;
    let right = known.iter().filter(|t| t.correct && accepted(t)).count();
    let wrong = known.iter().filter(|t| !t.correct && accepted(t)).count();
    let false_accept = unknown.iter().filter(|t| accepted(t)).count();
    println!(
        "  default thresholds (4.6 / 0.92): {:.1}% accepted & right, {:.2}% accepted & wrong, {:.1}% unknown words false-accepted",
        pct(right, known.len()),
        pct(wrong, known.len()),
        pct(false_accept, unknown.len())
    );
}

fn main() {
    let mut argv = std::env::args().skip(1);
    let suite = argv.next().unwrap_or_else(|| "fsdd".to_string());
    let args = Args::parse(argv);
    match suite.as_str() {
        "librispeech" => bench_librispeech(&args),
        "arctic" => bench_arctic(&args),
        "commands" => bench_speech_commands_dictation(&args),
        "fsdd" => bench_fsdd(&args),
        "live" => bench_live_commands(&args),
        other => {
            eprintln!("Unknown benchmark {other:?}; choose: librispeech, arctic, commands, fsdd, live");
            std::process::exit(2);
        }
    }
}
