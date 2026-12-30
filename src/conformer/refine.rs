//! Conservative alternatives to the best frame-by-frame CTC path.
//! Keep the selected frame IDs so that words, timing and confidence always agree.

use super::{Conformer, PassAudio, SAMPLE_RATE};

#[cfg(feature = "context-model")]
mod beam;
#[cfg(all(feature = "context-model", feature = "australian"))]
mod prior;

const STRIDE: usize = SAMPLE_RATE as usize / 25;
const SHORT_CLIP: usize = 3 * SAMPLE_RATE as usize / 2;

// See tools/export_vocabulary.py and models/README.md. Keeping sorted big-endian
// FNV-1a fingerprints avoids building a heap-based dictionary at startup.
pub(super) fn fingerprint(word: &str) -> [u8; 4] {
    word.bytes()
        .fold(2_166_136_261u32, |hash, byte| {
            (hash ^ u32::from(byte)).wrapping_mul(16_777_619)
        })
        .to_be_bytes()
}

pub(super) const VOCABULARY: usize = 97_592;

// Each prefix starts with a set bit followed by a zero per row. An extra
// set bit terminates the last bucket. Sample every 64th boundary so search
// skips to a local block. Eight bytes of padding allow a final u64 read.
pub(super) const fn index_bytes(heads: usize, rows: usize) -> usize {
    4 * heads.div_ceil(64) + (heads + rows + 1).div_ceil(8) + 8 + 2 * rows
}

pub(super) fn search_bucket(
    table: &[u8],
    heads: usize,
    rows: usize,
    prefix: usize,
    key: [u8; 2],
) -> Option<usize> {
    let (samples, rest) = table.split_at(4 * heads.div_ceil(64));
    let start = u32::from_le_bytes(samples.as_chunks::<4>().0[prefix / 64]) as usize;
    let mut byte = start / 8;
    let read = |i| u64::from_le_bytes(rest[i..i + 8].try_into().unwrap());
    let mut bits = read(byte) & (u64::MAX << (start % 8));
    let mut skip = prefix % 64;
    while skip >= bits.count_ones() as usize {
        skip -= bits.count_ones() as usize;
        byte += 8;
        bits = read(byte);
    }
    for _ in 0..skip {
        bits &= bits - 1;
    }
    let mut next = || {
        while bits == 0 {
            byte += 8;
            bits = read(byte);
        }
        let pos = byte * 8 + bits.trailing_zeros() as usize;
        bits &= bits - 1;
        pos
    };
    // Subtract preceding boundary bits to convert bit positions to row IDs.
    let lo = next() - prefix;
    let hi = next() - prefix - 1;
    let tails = table[table.len() - rows * 2..].as_chunks::<2>().0;
    tails[lo..hi].binary_search(&key).ok().map(|i| lo + i)
}

pub(super) fn search_fingerprint([a, b, c, d]: [u8; 4]) -> Option<usize> {
    const INDEX: &[u8; index_bytes(65536, VOCABULARY)] =
        include_bytes!("../../models/english_words.bin");
    search_bucket(
        INDEX,
        65536,
        VOCABULARY,
        u16::from_be_bytes([a, b]) as usize,
        [c, d],
    )
}

// The spelling and context tables mostly cover written English. Preserve
// conversational readings the acoustic decoder actually found, even when
// a book spelling (e.g. "serve" for "servo") is more frequent.
pub(super) fn conversational(word: &str) -> bool {
    // The standard build also protects the rest of the Studio's colloquial
    // vocabulary when the acoustic pass already produced it without hints.
    if cfg!(feature = "australian-mates")
        && matches!(
            word,
            "heaps" | "thongs" | "cheers" | "yarn" | "blimey" | "crikey" | "reckoned"
        )
    {
        return true;
    }
    cfg!(feature = "australian")
        && matches!(
            word,
            "um" | "uh"
                | "ah"
                | "er"
                | "hm"
                | "hmm"
                | "mhm"
                | "mm"
                | "yeah"
                | "nah"
                | "yep"
                | "yup"
                | "ya"
                | "youse"
                | "dunno"
                | "kinda"
                | "sorta"
                | "gotta"
                | "gonna"
                | "wanna"
                | "g'day"
                | "arvo"
                | "arvos"
                | "avo"
                | "aussie"
                | "aussies"
                | "bloke"
                | "blokes"
                | "billy"
                | "barbie"
                | "brekkie"
                | "bikkie"
                | "bikkies"
                | "chippy"
                | "chockers"
                | "cuppa"
                | "dinkum"
                | "esky"
                | "footy"
                | "mate"
                | "mates"
                | "mozzie"
                | "mozzies"
                | "rego"
                | "reckon"
                | "reckons"
                | "servo"
                | "servos"
                | "smoko"
                | "snags"
                | "sparky"
                | "sunnies"
                | "swag"
                | "tradie"
                | "tradies"
                | "tucker"
                | "ute"
                | "utes"
                | "woolies"
        )
}

// Back a close, acoustically supported local spelling against an unknown
// spelling. Don't change ordinary words or infer speech from text alone.
fn local_spelling(old: &str, new: &str) -> bool {
    conversational(new)
        && new.len() >= 4
        && old.len().abs_diff(new.len()) <= 2
        && old.as_bytes().first() == new.as_bytes().first()
        && uncertain_spelling(old)
}

fn known(word: &str) -> bool {
    conversational(word) || search_fingerprint(fingerprint(word)).is_some()
}

fn uncertain_spelling(word: &str) -> bool {
    // Leave contractions and non-English/custom characters alone.
    word.bytes().all(|b| b.is_ascii_lowercase()) && !known(word)
}

// Muted lead-ins and tails skew per-band normalisation and can make an
// isolated word look like a long phrase. Keep at least 160 ms of context,
// trim only digital zeros and preserve the encoder's original frame grid.
pub(super) fn trim_padding(samples: &[f32]) -> (&[f32], usize) {
    let trim = |zeros: usize| {
        if zeros >= SAMPLE_RATE as usize {
            zeros / STRIDE - 4
        } else {
            0
        }
    };
    let start = trim(samples.iter().take_while(|&&s| s == 0.0).count());
    let samples = &samples[start * STRIDE..];
    let end = trim(samples.iter().rev().take_while(|&&s| s == 0.0).count());
    (&samples[..samples.len() - end * STRIDE], start)
}

// A DC offset can be mistaken for a dominant tone by the noise estimator.
// A single large click can also disable gain for an entire quiet phrase.
// Correct either before measuring room noise or deciding how much to boost.
fn repair_input(samples: &[f32]) -> Option<Vec<f32>> {
    let (mut sum, mut energy, mut count) = (0.0f64, 0.0f64, 0usize);
    let (mut peak, mut index) = (0.0f32, 0);
    for (i, &sample) in samples.iter().enumerate().filter(|(_, s)| s.is_finite()) {
        sum += f64::from(sample);
        energy += f64::from(sample).powi(2);
        count += 1;
        if sample.abs() > peak {
            peak = sample.abs();
            index = i;
        }
    }
    if count < 2 {
        return None;
    }
    let n = count as f64;
    let mean = sum / n;
    if mean * mean > 0.5 * energy / n {
        return Some(samples.iter().map(|s| s - mean as f32).collect());
    }
    // Require one sample to carry over half the energy of the whole pass.
    if peak >= 0.01 && f64::from(peak).powi(2) > 0.5 * energy {
        let mut audio = samples.to_vec();
        audio[index] = match (index, samples.len() - index) {
            (0, _) => samples[1],
            (_, 1) => samples[index - 1],
            _ => 0.5 * (samples[index - 1] + samples[index + 1]),
        };
        return Some(audio);
    }
    None
}

fn prepare_audio(samples: &[f32]) -> Option<Vec<f32>> {
    let (mut peak, mut energy, mut count) = (0.0f32, 0.0f64, 0usize);
    for &sample in samples.iter().filter(|s| s.is_finite()) {
        peak = peak.max(sample.abs());
        energy += f64::from(sample).powi(2);
        count += 1;
    }
    let power = energy / count.max(1) as f64;
    // The log-mel floor masks quiet consonants. Only boost varying, very
    // quiet audio with peak above five times RMS to avoid steady room noise.
    let gain = if (1e-5..0.01).contains(&peak) && f64::from(peak).powi(2) > 25.0 * power {
        (0.0625 / peak).min(256.0)
    } else {
        1.0
    };
    // A recording can start mid-syllable with no room tone before it.
    // If the first frame is within 3 dB of the overall level or louder,
    // give the encoder one frame of left context. Keep isolated words
    // on their own retry path and leave steady signals alone.
    let abrupt = samples.len() > SHORT_CLIP
        && f64::from(peak).powi(2) > 9.0 * power
        && samples[..STRIDE]
            .iter()
            .map(|&s| f64::from(s).powi(2))
            .sum::<f64>()
            >= 0.5 * power * STRIDE as f64;
    if gain == 1.0 && !abrupt {
        return None;
    }
    let mut audio = Vec::with_capacity(samples.len() + STRIDE);
    if abrupt {
        audio.resize(STRIDE, 0.0);
    }
    audio.extend(samples.iter().map(|s| s * gain));
    Some(audio)
}

fn hinted(hints: &[String], word: &str) -> bool {
    hints.iter().any(|h| h.eq_ignore_ascii_case(word))
}

pub(super) fn negation(word: &str) -> bool {
    matches!(word, "no" | "not" | "never" | "cannot")
        || (cfg!(feature = "australian") && word == "nah")
        || word.ends_with("n't")
}

// A close acoustic alternative can replace one word or repair a boundary.
// Keep the surrounding transcript intact.
fn improves(before: &str, after: &str, hints: &[String], gap: f32, paired: bool) -> bool {
    let mut old = before.split_whitespace();
    let mut new = after.split_whitespace();
    while let (Some(a), Some(b)) = (old.next(), new.next()) {
        if a == b {
            continue;
        }
        if hinted(hints, a) || negation(a) || negation(b) {
            return false;
        }
        if old.clone().eq(new.clone()) {
            if !paired && hinted(hints, b) {
                return true;
            }
            if gap <= 3.5 && before.contains(' ') && local_spelling(a, b) {
                return true;
            }
            if (paired && b.len() == 1) || !uncertain_spelling(a) || !known(b) {
                return false;
            }
            // For weaker acoustic evidence, require agreement from both
            // dictionaries. Never extend the budget on isolated commands.
            #[cfg(feature = "context-model")]
            if gap > 2.0 && before.contains(' ') {
                // For the weakest alternatives require matching ends and
                // nearly equal lengths, so a short prefix cannot win.
                let interior = a.as_bytes().first() == b.as_bytes().first()
                    && a.as_bytes().last() == b.as_bytes().last()
                    && a.len().abs_diff(b.len()) <= 1;
                return (gap <= 3.0 || (gap <= 4.0 && interior))
                    && super::context::supports_spelling(a, b);
            }
            return gap <= 2.0;
        }
        if paired || gap > 2.0 {
            return false;
        }
        if let Some(rest) = a.strip_prefix(b) {
            let Some(word) = new.next() else {
                return false;
            };
            if negation(rest)
                || negation(word)
                || !uncertain_spelling(a)
                || !known(b)
                || !known(word)
                || !old.clone().eq(new)
            {
                return false;
            }
            if rest == word {
                return gap <= 1.3;
            }
            // A fused word can have a misspelled ending ("rosebshes").
            // Keep the prefix, avoid deleting a middle fragment or doubling
            // a neighbour, and leave potential compounds intact.
            #[cfg(feature = "context-model")]
            if a.len() >= 7
                && before.contains(' ')
                && !a.ends_with(word)
                && old.next() != Some(word)
            {
                return super::context::supports_split(a, b, word) && !known(&format!("{b}{word}"));
            }
            return false;
        }
        if let Some(rest) = b.strip_prefix(a) {
            return gap <= 1.3
                && !negation(rest)
                && !conversational(a)
                && !conversational(rest)
                && known(b)
                && !hinted(hints, rest)
                && (uncertain_spelling(a) || uncertain_spelling(rest))
                && old.next() == Some(rest)
                && old.eq(new);
        }
        return false;
    }
    false
}

fn path_score(probs: &[f32], path: &[usize], classes: usize) -> f32 {
    probs
        .chunks_exact(classes)
        .zip(path)
        .map(|(row, &id)| row[id])
        .sum()
}

// Resample around the centre of a short clip. Equal padding on each side
// keeps the word near its original frames and preserves the output length.
#[cfg(feature = "small-model")]
fn faster_word(samples: &[f32], percent: usize) -> Vec<f32> {
    let len = samples.len() * percent / 100;
    let start = (samples.len() - len) / 2;
    let step = 100.0 / percent as f32;
    let mut output = vec![0.0; samples.len()];
    for (i, sample) in output[start..start + len].iter_mut().enumerate() {
        let position = (i as f32 + 0.5) * step - 0.5;
        let j = position as usize;
        let next = samples[(j + 1).min(samples.len() - 1)];
        *sample = samples[j] + (next - samples[j]) * (position - j as f32);
    }
    output
}

// Test two slight rate changes only when the first two paths disagree.
// The extra reads vote but never supply words, confidence or timestamps.
#[cfg(feature = "australian-mates")]
fn rate_check(samples: &[f32], pct: usize) -> Vec<f32> {
    (0..samples.len() * pct / 100)
        .map(|i| {
            let k = 100 * i;
            let j = k / pct;
            let frac = (k % pct) as f32 / pct as f32;
            samples[j] + frac * (samples[(j + 1).min(samples.len() - 1)] - samples[j])
        })
        .collect()
}

#[cfg(feature = "australian-mates")]
fn consensus(joint: &str, raw: &str, delayed: &str, slow: &str, fast: &str) -> usize {
    fn distance(a: &str, b: &str) -> usize {
        let mut row: Vec<_> = (0..=b.split_whitespace().count()).collect();
        for x in a.split_whitespace() {
            let mut prev = row[0];
            row[0] += 1;
            for (j, y) in b.split_whitespace().enumerate() {
                let old = row[j + 1];
                row[j + 1] = (prev + usize::from(x != y)).min(1 + old.min(row[j]));
                prev = old;
            }
        }
        *row.last().unwrap()
    }
    let cost = |s| {
        [raw, delayed, slow, fast]
            .iter()
            .map(|v| distance(s, v))
            .sum::<usize>()
    };
    let (a, b, c) = (cost(joint), cost(raw), cost(delayed));
    if b < a && b < c {
        1
    } else if c < a && c < b {
        2
    } else {
        0
    }
}

// The joint alignment can splice two different word-piece spellings into
// a word neither pass heard. Prefer an actual reading only if it repairs a
// short span, keeping both sides and any negations intact.
fn repairs_spelling(joint: &str, reading: &str) -> bool {
    let common = joint
        .split_whitespace()
        .zip(reading.split_whitespace())
        .take_while(|(a, b)| a == b)
        .count();
    let old: Vec<_> = joint.split_whitespace().skip(common).collect();
    let new: Vec<_> = reading.split_whitespace().skip(common).collect();
    let tail = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let (old, new) = (&old[..old.len() - tail], &new[..new.len() - tail]);
    (1..=2).contains(&old.len())
        && (1..=2).contains(&new.len())
        && old.iter().any(|s| uncertain_spelling(s))
        && !old.iter().any(|s| conversational(s))
        && new.iter().all(|s| known(s))
        && !old.iter().chain(new).any(|s| negation(s))
}

// An independent reading has acoustic support of its own. Only let
// context break this tie when the audio has not been masked.
#[cfg(feature = "context-model")]
fn context_prefers_reading(
    joint: &str,
    reading: &str,
    hints: &[String],
    source: PassAudio,
) -> bool {
    source == PassAudio::Original && super::context::prefers(joint, reading, hints, 0.0)
}

// A single uncertain word start can be hidden by the average over a
// long sentence. Inspect the original acoustic path, before corrections
// can introduce a lower-probability token.
fn weak_word_start(probs: &[f32], path: &[usize], vocab: &[String]) -> bool {
    probs
        .chunks_exact(vocab.len() + 1)
        .zip(path)
        .any(|(row, &id)| {
            row[id] < -0.5
                && vocab
                    .get(id)
                    .is_some_and(|piece| piece.starts_with(super::WORD_START))
        })
}

// For standard unmasked phrases, retry a weak word start or an average
// CTC path loss above a quarter of a log unit per word.
fn needs_alignment(
    text: &str,
    hints: &[String],
    source: PassAudio,
    score: f32,
    weak_start: bool,
) -> bool {
    score < -0.5
        && hints.is_empty()
        && text.contains(' ')
        && (cfg!(feature = "small-model")
            || source != PassAudio::Original
            || weak_start
            || score < -0.25 * text.split_whitespace().count() as f32)
}

// Reconcile two CTC readings half a frame apart. Normally a nonblank
// pairs with the same frame or the next frame of the delayed reading.
// Maximize the joint log odds over blanks, without reusing a frame.
fn align_readings(
    first: &[f32],
    second: &[f32],
    classes: usize,
    source: PassAudio,
) -> (Vec<f32>, Vec<usize>) {
    let n = first.len() / classes;
    let blank = classes - 1;
    let margin = usize::from(source == PassAudio::Automatic);
    let mut best = vec![(0., 0); n + 2];
    let mut links = vec![(0, 0, blank, 0)];
    for (i, row) in first.chunks_exact(classes).enumerate() {
        let window = i.saturating_sub(margin)..=(i + 1 + margin).min(n);
        for j in window.clone().rev() {
            let Some(other) = second.get(j * classes..(j + 1) * classes) else {
                continue;
            };
            let mut token = blank;
            // A weak syllable can lose to two blank peaks. Calibrate only
            // the joint decision on original speech, retaining the measured
            // frame scores for confidence and the old thresholds on masks.
            let adjustment =
                if cfg!(feature = "australian-mates") && source == PassAudio::Original {
                    0.7
                } else {
                    0.
                };
            let background = row[blank] + other[blank] - adjustment;
            let mut value = background;
            for k in 0..blank {
                let mut combined = row[k] + other[k];
                // The compact model can mistake faint separation residue
                // for a word. When either pass prefers blank, require an
                // extra log unit of evidence from the other reading.
                if cfg!(feature = "small-model")
                    && source == PassAudio::Automatic
                    && (row[k] < row[blank] || other[k] < other[blank])
                {
                    combined -= 1.;
                }
                // Both readings can favour a token over blank while
                // disagreeing with stronger alternatives. Require a wider
                // margin when neither supports it well, or when the
                // full-level retry gives it very little probability.
                if !cfg!(feature = "small-model")
                    && source == PassAudio::Automatic
                    && ((row[k] < -1. && other[k] < -1.) || other[k] < -2.)
                {
                    combined -= 1.5;
                }
                if combined > value {
                    token = k;
                    value = combined;
                }
            }
            // Residual speech can move a token one extra frame. Only allow
            // that displacement if both readings prefer it over blank.
            if (j < i || j > i + 1) && (row[token] < row[blank] || other[token] < other[blank]) {
                continue;
            }
            let score = best[j].0 + (value - background);
            if token != blank && score > best[j + 1].0 {
                links.push((i, j, token, best[j].1));
                best[j + 1] = (score, links.len() - 1);
            }
        }
        for j in window {
            if best[j].0 > best[j + 1].0 {
                best[j + 1] = best[j];
            }
        }
    }
    let mut path = vec![blank; n];
    let mut probs = first.to_vec();
    let mut at = best[n + 1].1;
    while at != 0 {
        let (i, j, token, prev) = links[at];
        path[i] = token;
        let row = &mut probs[i * classes..(i + 1) * classes];
        for (a, b) in row.iter_mut().zip(&second[j * classes..]) {
            *a = 0.5 * (*a + b);
        }
        let norm = row.iter().map(|x| x.exp()).sum::<f32>().ln();
        for a in row {
            *a -= norm;
        }
        at = prev;
    }
    for (row, &id) in probs.chunks_exact_mut(classes).zip(&path) {
        if id == blank && row[blank] < -0.69 {
            row.fill(f32::NEG_INFINITY);
            row[blank] = 0.;
        }
    }
    (probs, path)
}

// Nearly stationary background can produce a weak isolated word. Compare
// AC energy across 30 ms frames, ignoring occasional peaks and dropouts.
// Avoid a level threshold so quiet speech can still pass.
#[cfg(feature = "noise-suppression")]
fn steady_level(samples: &[f32]) -> bool {
    let hop = SAMPLE_RATE as usize / 100;
    if samples.len() < 75 * hop || samples.len() > SHORT_CLIP {
        return false;
    }
    let mut smooth = false;
    let mut powers: Vec<_> = samples
        .windows(3 * hop)
        .step_by(hop)
        .map(|frame| {
            let mean = frame.iter().sum::<f32>() / frame.len() as f32;
            let power = frame.iter().map(|s| (s - mean).powi(2)).sum::<f32>();
            // A smooth interval can be a vowel. Compare first differences
            // with AC power so a quiet voice gets the same protection.
            if !smooth {
                let difference = frame.windows(2).map(|w| (w[1] - w[0]).powi(2)).sum::<f32>();
                smooth = difference < 0.2 * power;
            }
            power
        })
        .collect();
    powers.sort_unstable_by(f32::total_cmp);
    // Allow 12 dB of variation in rough background noise. Keep the
    // original 8 dB limit if even one 30 ms interval looks voiced.
    let ratio = if smooth { 6.3 } else { 16.0 };
    powers[powers.len() * 95 / 100] < ratio * powers[powers.len() / 10]
}

impl Conformer {
    fn tokens<'a>(&self, path: &'a [usize]) -> impl Iterator<Item = usize> + 'a {
        let blank = self.vocab.len();
        let mut previous = blank;
        path.iter().copied().filter(move |&id| {
            let emit = id != blank && id != previous;
            previous = id;
            emit
        })
    }

    fn path_text(&self, path: &[usize]) -> String {
        self.text_from_ids(self.tokens(path))
    }

    // A repeated label emits once. If two adjacent blanks share the same
    // runner-up, compare all three ways to emit it against two blanks.
    fn recover_continuations(&self, probs: &[f32], path: &mut [usize], text: &mut String) {
        let blank = self.vocab.len();
        let classes = blank + 1;
        let best = |row: &[f32]| {
            let mut max = 0;
            for i in 1..blank {
                if row[i] > row[max] {
                    max = i;
                }
            }
            max
        };
        for i in 1..path.len() {
            if path[i - 1] != blank || path[i] != blank {
                continue;
            }
            let a = &probs[(i - 1) * classes..i * classes];
            let b = &probs[i * classes..(i + 1) * classes];
            // If both blanks together have more than half the mass,
            // no alternative can win.
            if a[blank] + b[blank] > -std::f32::consts::LN_2 {
                continue;
            }
            let id = best(a);
            if self.vocab[id] == "<unk>"
                || best(b) != id
                || self.vocab[id].contains(super::WORD_START)
                || (i > 1 && path[i - 2] == id)
                || path.get(i + 1) == Some(&id)
            {
                continue;
            }
            let left = (a[id] - a[blank]).exp();
            let right = (b[id] - b[blank]).exp();
            // Require at least 20% more support, and keep the stronger frame
            // so the token's time still refers to a real observation.
            if left > 1. || right > 1. || left + right + left * right <= 1.2 {
                continue;
            }
            // A standalone boundary is a real token. A suffix after it
            // would start a new word, as would a suffix in leading silence.
            let previous = path[..i - 1].iter().rev().find_map(|&k| self.vocab.get(k));
            if previous.is_none_or(|token| token == "<unk>" || token.ends_with(super::WORD_START)) {
                continue;
            }
            let at = if left > right { i - 1 } else { i };
            path[at] = id;
            let next = self.path_text(path);
            // Don't turn a missing suffix into a dangling hyphen or
            // an apostrophe in the middle of an ordinary spelling.
            if text
                .split_whitespace()
                .zip(next.split_whitespace())
                .all(|(a, b)| {
                    a == b
                        || (!negation(a)
                            && !negation(b)
                            && !conversational(a)
                            && !b.ends_with('-')
                            && b.split_once('\'').is_none_or(|(_, tail)| {
                                matches!(tail, "s" | "d" | "m" | "ve" | "ll" | "re")
                                    || local_spelling(a, b)
                            }))
                })
            {
                *text = next;
            } else {
                path[at] = blank;
            }
        }
    }

    // Rank close frame substitutions by acoustic cost. Reserve the widest
    // search for internal spelling repairs backed by both dictionaries.
    fn check_alternatives(&self, probs: &[f32], path: &mut [usize], hints: &[String]) -> String {
        let mut text = self.path_text(path);
        if hints.is_empty() && text.contains(' ') {
            self.recover_continuations(probs, path, &mut text);
        }
        let context = cfg!(feature = "context-model") && text.contains(' ');
        let uncertain = text.split_whitespace().any(uncertain_spelling);
        if text.is_empty() || (!context && hints.is_empty() && !uncertain) {
            return text;
        }
        let limit = if !hints.is_empty() {
            3.0
        } else if context && uncertain {
            4.0
        } else {
            2.0
        };
        let mut options = Vec::new();
        for (frame, (row, &best)) in probs
            .chunks_exact(self.encoder.classes)
            .zip(path.iter())
            .enumerate()
        {
            if !(-2.5..=-0.01).contains(&row[best]) {
                continue;
            }
            for (id, &p) in row.iter().enumerate() {
                let gap = row[best] - p;
                if id != best && gap <= limit {
                    options.push((gap, frame, id, best));
                }
            }
        }
        options.sort_by(|a, b| a.0.total_cmp(&b.0));
        for &(gap, frame, id, _) in options.iter().take(64) {
            let previous = std::mem::replace(&mut path[frame], id);
            let candidate = self.path_text(path);
            let accept = improves(&text, &candidate, hints, gap, false);
            #[cfg(feature = "context-model")]
            let accept =
                accept || (context && super::context::prefers(&text, &candidate, hints, gap));
            if accept {
                text = candidate;
                if !context && hints.is_empty() && !text.split_whitespace().any(uncertain_spelling)
                {
                    break;
                }
            } else {
                path[frame] = previous;
            }
        }
        // A repeated CTC label emits just one token. Changing either frame
        // alone can insert an extra word, so test the whole token against
        // hints and context with a shared budget. For two different tokens
        // only try to repair an unresolved spelling in a phrase.
        let spelling = text.contains(' ') && text.split_whitespace().any(uncertain_spelling);
        if spelling || context || !hints.is_empty() {
            options.truncate(16);
            for (i, &(a, f, x, old_x)) in options.iter().enumerate() {
                if path[f] != old_x {
                    continue;
                }
                for &(b, g, y, old_y) in &options[i + 1..] {
                    if a + b > limit {
                        break;
                    }
                    if f == g || f.abs_diff(g) > 6 || path[g] != old_y {
                        continue;
                    }
                    let repeated =
                        f.abs_diff(g) == 1 && old_x == old_y && old_x != self.vocab.len() && x == y;
                    if !spelling && !repeated {
                        continue;
                    }
                    path[f] = x;
                    path[g] = y;
                    let candidate = self.path_text(path);
                    let accept = improves(&text, &candidate, hints, a + b, !repeated);
                    #[cfg(feature = "context-model")]
                    let accept = accept
                        || (repeated
                            && context
                            && super::context::prefers(&text, &candidate, hints, a + b));
                    if accept {
                        text = candidate;
                        break;
                    }
                    path[f] = old_x;
                    path[g] = old_y;
                }
            }
        }
        text
    }

    pub(super) async fn decode_path(
        &self,
        samples: &[f32],
        hints: &[String],
        source: PassAudio,
    ) -> (Vec<f32>, Vec<usize>) {
        let repaired = repair_input(samples);
        let samples = repaired.as_deref().unwrap_or(samples);
        if repaired.is_some() && samples.iter().all(|&s| s == samples[0]) {
            return (Vec::new(), Vec::new());
        }
        #[cfg(feature = "noise-suppression")]
        let cleaned = super::denoise::suppress(samples);
        #[cfg(feature = "noise-suppression")]
        let samples = cleaned.as_deref().unwrap_or(samples);
        let adjusted = prepare_audio(samples);
        let audio = adjusted.as_deref().unwrap_or(samples);
        // A quieter reading keeps faint mask residue near the log-mel
        // floor. Use it first with an inferred voice, where the competing
        // voice can leak through. For enrolled voices use it on retry.
        let (mut probs, mut path) = if source == PassAudio::Automatic && samples.len() > SHORT_CLIP
        {
            let quieter: Vec<_> = audio.iter().map(|s| s * 0.5).collect();
            self.infer_path(&quieter).await
        } else {
            self.infer_path(audio).await
        };
        // Remove one frame to align scores and times with the original PCM.
        // On abrupt starts the CTC spike for the first syllable can fall one
        // frame early. Keep it at time zero when followed by a spare blank.
        if audio.len() > samples.len() {
            let blank = self.vocab.len();
            let drop = usize::from(path[0] != blank && path[1] == blank && path[2] != path[0]);
            let classes = self.encoder.classes;
            path.remove(drop);
            probs.drain(drop * classes..(drop + 1) * classes);
        }
        self.refine_path(
            &audio[audio.len() - samples.len()..],
            probs,
            path,
            hints,
            source,
        )
        .await
    }

    async fn refine_path(
        &self,
        samples: &[f32],
        mut probs: Vec<f32>,
        mut path: Vec<usize>,
        hints: &[String],
        source: PassAudio,
    ) -> (Vec<f32>, Vec<usize>) {
        let classes = self.encoder.classes;
        let mut score = path_score(&probs, &path, classes);
        let original_frames = path.len();
        let weak_start = !cfg!(feature = "small-model")
            && source == PassAudio::Original
            && samples.len() > SHORT_CLIP
            && weak_word_start(&probs, &path, &self.vocab);
        // Probe the original path before the English model can rewrite a name.
        // If no hint survived or won a close alternative, discard the trial
        // entirely. Unrelated hints must not disable normal phrase decoding.
        let mut hinted_text = None;
        if !hints.is_empty() {
            let mut trial = path.clone();
            let text = self.check_alternatives(&probs, &mut trial, hints);
            if text.split_whitespace().any(|w| hinted(hints, w)) {
                path = trial;
                hinted_text = Some(text);
            }
        }
        let phrase_hints = if hinted_text.is_some() { hints } else { &[] };
        let read = |scores: &[f32], ids: &mut [usize]| {
            // For automatic separation, search only after reconciling
            // the two levels. Either alone can favour the other voice.
            #[cfg(feature = "context-model")]
            if source == PassAudio::Original
                && phrase_hints.is_empty()
                && samples.len() > SHORT_CLIP
            {
                self.search_phrase(scores, ids, false);
            }
            self.check_alternatives(scores, ids, phrase_hints)
        };
        let mut text = hinted_text.unwrap_or_else(|| read(&probs, &mut path));

        // A 20 ms shift gives ambiguous word pieces a second alignment
        // within the encoder's 40 ms stride.
        if samples.len() > SHORT_CLIP {
            let hints = phrase_hints;
            if needs_alignment(&text, hints, source, score, weak_start) {
                let mut shifted = vec![0.; STRIDE / 2];
                if source == PassAudio::Enrolled {
                    shifted.extend(samples.iter().map(|s| s * 0.5));
                } else {
                    shifted.extend_from_slice(samples);
                }
                let (mut second, mut delayed) = self.infer_path(&shifted).await;
                let (joint, mut selected) = align_readings(&probs, &second, classes, source);
                #[cfg(feature = "context-model")]
                if source == PassAudio::Automatic {
                    self.search_phrase(&joint, &mut selected, true);
                }
                let candidate = read(&joint, &mut selected);
                if !candidate.contains(' ')
                    || !text
                        .split_whitespace()
                        .filter(|x| negation(x))
                        .eq(candidate.split_whitespace().filter(|x| negation(x)))
                {
                    return (probs, path);
                }
                let uncertain = candidate.split_whitespace().any(uncertain_spelling);
                let better = |reading: &str| {
                    #[cfg(feature = "context-model")]
                    if context_prefers_reading(&candidate, reading, hints, source) {
                        return true;
                    }
                    uncertain && repairs_spelling(&candidate, reading)
                };
                if better(&text) {
                    return (probs, path);
                }
                // A unanimous pair of independent readings outranks a
                // conflicting merge. Keep the path that supplied the words
                // so confidence and timing still describe the same audio.
                let verify = uncertain || candidate != text;
                if verify || (cfg!(feature = "context-model") && source == PassAudio::Original) {
                    let other = read(&second, &mut delayed);
                    if verify && other == text {
                        return (probs, path);
                    }
                    #[cfg(feature = "australian-mates")]
                    if source == PassAudio::Original
                        && text != other
                        && other.contains(' ')
                        && delayed[original_frames..]
                            .iter()
                            .all(|&id| id == self.vocab.len())
                        && other
                            .split_whitespace()
                            .filter(|w| negation(w))
                            .eq(text.split_whitespace().filter(|w| negation(w)))
                    {
                        let (s1, mut p1) = self.infer_path(&rate_check(samples, 105)).await;
                        let (s2, mut p2) = self.infer_path(&rate_check(samples, 95)).await;
                        let slow = read(&s1, &mut p1);
                        let fast = read(&s2, &mut p2);
                        if slow.contains(' ') && fast.contains(' ') {
                            match consensus(&candidate, &text, &other, &slow, &fast) {
                                1 => return (probs, path),
                                2 => {
                                    delayed.truncate(original_frames);
                                    second.truncate(original_frames * classes);
                                    return (second, delayed);
                                }
                                _ => {}
                            }
                        }
                    }
                    if other.contains(' ')
                        && better(&other)
                        && delayed[original_frames..]
                            .iter()
                            .all(|&id| id == self.vocab.len())
                    {
                        delayed.truncate(original_frames);
                        second.truncate(original_frames * classes);
                        return (second, delayed);
                    }
                }
                return (joint, selected);
            }
            if score < -0.5
                && text.contains(' ')
                && text
                    .split_whitespace()
                    .any(|w| uncertain_spelling(w) && !hinted(hints, w))
            {
                let mut shifted = vec![0.; STRIDE / 2];
                shifted.extend_from_slice(samples);
                let (mut alt_probs, mut alt) = self.infer_path(&shifted).await;
                // Discard only padding when aligning to the original clock.
                if alt[original_frames..]
                    .iter()
                    .all(|&v| v == self.vocab.len())
                {
                    alt.truncate(original_frames);
                    alt_probs.truncate(original_frames * classes);
                    let gap = score - path_score(&alt_probs, &alt, classes);
                    if gap <= 1.5 {
                        let candidate = read(&alt_probs, &mut alt);
                        if improves(&text, &candidate, hints, gap, true) {
                            return (alt_probs, alt);
                        }
                    }
                }
            }
            return (probs, path);
        }

        // Only retry uncertain isolated words. Never generate speech from an
        // empty result or shorten a phrase to one word.
        if text.split_whitespace().count() != 1
            || hinted(hints, &text)
            || conversational(&text)
            || score >= -0.1
        {
            return (probs, path);
        }

        #[cfg(feature = "noise-suppression")]
        if score < -0.3 && steady_level(samples) {
            path.fill(self.vocab.len());
            return (probs, path);
        }

        // Try the remaining alignments only for short, uncertain readings.
        let few_tokens = self.tokens(&path).take(5).count() <= 4;
        let mut repeated = Vec::with_capacity(2 * samples.len() + STRIDE);
        // The smaller model also tries a little space between the copies.
        // If the word remains uncertain, vary the rate and check it alone
        // as well. Each entry gives the offset, duration (%) and copy count.
        const GAP: usize = 5 * STRIDE;
        let attempts = [
            (0, 100, 2),
            (STRIDE / 2, 100, 2),
            (3 * STRIDE / 4, 100, 2),
            (STRIDE / 4, 100, 2),
            #[cfg(feature = "small-model")]
            (GAP, 100, 2),
            #[cfg(feature = "small-model")]
            (STRIDE / 2, 88, 2),
            #[cfg(feature = "small-model")]
            (0, 92, 1),
            #[cfg(feature = "small-model")]
            (STRIDE / 2, 100, 1),
        ];
        for (i, (offset, rate, copies)) in attempts.into_iter().enumerate() {
            let extra = rate != 100 || copies == 1;
            if i > 0 && (!few_tokens || score >= -0.1)
                || i >= 3 && score >= -0.3
                || extra && (negation(&text) || hinted(hints, &text))
            {
                break;
            }
            #[cfg(feature = "small-model")]
            let faster;
            #[cfg(feature = "small-model")]
            let samples = if rate == 100 {
                samples
            } else {
                faster = faster_word(samples, rate);
                &faster
            };
            let gap = if offset == GAP { GAP } else { 0 };
            repeated.clear();
            repeated.resize(offset, 0.0);
            for _ in 0..copies {
                repeated.extend_from_slice(samples);
                repeated.resize(repeated.len() + gap, 0.);
            }
            let (mut retry_probs, mut retry) = self.infer_path(&repeated).await;
            let retry_score = path_score(&retry_probs, &retry, classes) / copies as f32;
            // Drop a leading blank when the shift is closer to a whole
            // output frame. Keep both copies independent at the boundary.
            let split = (offset + samples.len() + gap)
                .div_ceil(STRIDE)
                .min(retry.len());
            let start = if gap > 0 {
                gap / STRIDE
            } else {
                usize::from(
                    offset > STRIDE / 2 && split > original_frames && retry[0] == self.vocab.len(),
                )
            };
            let n = (split - start).min(original_frames);
            if (gap > 0 || extra)
                && (retry[..start].iter().chain(&retry[start + n..split]))
                    .any(|&id| id != self.vocab.len())
            {
                continue;
            }
            let candidate = self.path_text(&retry[start..start + n]);
            if candidate.split_whitespace().count() != 1
                || copies == 2 && candidate != self.path_text(&retry[split..])
            {
                continue;
            }
            retry.drain(..start);
            retry_probs.drain(..start * classes);
            retry.truncate(n);
            retry_probs.truncate(n * classes);
            // Use the same spelling check on the retry so a more confident
            // repeat of the original misspelling cannot undo a correction.
            let candidate = self.check_alternatives(&retry_probs, &mut retry, hints);
            if extra && (negation(&candidate) || !known(&candidate)) {
                continue;
            }
            let prefer_hint = hinted(hints, &candidate) && retry_score > score - 1.0;
            if retry_score > score || prefer_hint {
                score = retry_score;
                if candidate != text && candidate.split_whitespace().count() == 1 {
                    text = candidate;
                    probs = retry_probs;
                    path = retry;
                    if prefer_hint {
                        break;
                    }
                }
            }
        }
        (probs, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "australian-mates")]
    #[test]
    fn rate_changes_can_decide_a_tie_but_cannot_supply_a_new_reading() {
        let merged = "went to the shops";
        let first = "went to the shop";
        let second = "went to the ship";
        assert_eq!(consensus(merged, first, second, first, first), 1);
        assert_eq!(consensus(merged, first, second, second, second), 2);
        assert_eq!(consensus(merged, first, second, first, second), 0);
        assert_eq!(
            consensus(merged, first, second, "gone home", "gone home"),
            0
        );
        assert_eq!(
            consensus("ah yep", "yeah um yep", "um yep", "um yep", "um yep"),
            2
        );
        for pct in [95, 105] {
            assert!(rate_check(&[], pct).is_empty());
            let output = rate_check(&[0.5; 1000], pct);
            assert_eq!(output.len(), 10 * pct);
            assert!(output.iter().all(|&s| s == 0.5));
        }
    }

    #[cfg(feature = "australian")]
    #[test]
    fn spoken_forms_survive_dictionary_repairs() {
        for word in [
            "um", "uh", "g'day", "dunno", "brekkie", "servo", "arvo", "mozzies",
        ] {
            assert!(known(word));
            assert!(!improves(
                &format!("say {word}"),
                "say hello",
                &[],
                0.0,
                false
            ));
        }
        assert!(negation("nah"));
        assert!(!improves("yeah nah mate", "yeah now mate", &[], 0.0, false));
        assert!(!repairs_spelling("um xqzz", "umbrella"));
        assert!(improves("this arvvo", "this arvo", &[], 0.5, false));
        assert!(improves("gday mate", "g'day mate", &[], 2.5, false));
        assert!(!improves("good day mate", "g'day mate", &[], 0.1, false));
        assert!(!improves("can you serve", "can you servo", &[], 0.1, false));
        assert!(!improves("this arvvo", "this arvo", &[], 3.6, false));
    }

    #[cfg(feature = "australian-mates")]
    #[test]
    fn standard_preserves_informal_australian_words() {
        for word in [
            "heaps", "footy", "thongs", "cheers", "yarn", "blimey", "crikey",
        ] {
            assert!(conversational(word));
        }
    }

    #[cfg(feature = "small-model")]
    #[test]
    fn rate_retry_keeps_the_original_clock() {
        let mut samples = [0.0; 16_001];
        samples[7900..8101].fill(1.0);
        for rate in [88, 92] {
            let retry = faster_word(&samples, rate);
            assert_eq!(retry.len(), samples.len());
            let start = retry.iter().position(|&s| s > 0.5).unwrap();
            let end = retry.iter().rposition(|&s| s > 0.5).unwrap();
            assert!((start + end).abs_diff(16_000) <= 2);
            assert!((end - start).abs_diff(2 * rate) <= 2);
            assert!(faster_word(&[], rate).is_empty());
        }
    }

    #[test]
    fn merged_spelling_repair_keeps_surrounding_words_and_negations() {
        assert!(repairs_spelling("i saw a birrd", "i saw a bird"));
        assert!(repairs_spelling("a tapelike sound", "a tape like sound"));
        assert!(!repairs_spelling("i saw a bird", "i saw a word"));
        assert!(!repairs_spelling("i saw a birrd", "we saw a bird"));
        assert!(!repairs_spelling("i saw a birrd", "i saw a"));
        assert!(!repairs_spelling("i cannt swim", "i cannot swim"));
        assert!(!repairs_spelling("i never swm", "i often swim"));
    }

    #[cfg(feature = "context-model")]
    #[test]
    fn only_unmasked_readings_can_break_a_tie_on_context() {
        let joint = "i want two see";
        let reading = "i want to see";
        let prefer = |source| context_prefers_reading(joint, reading, &[], source);
        assert!(prefer(PassAudio::Original));
        assert!(!prefer(PassAudio::Automatic));
        assert!(!prefer(PassAudio::Enrolled));
    }

    #[test]
    fn compact_automatic_alignment_requires_more_support_for_a_disputed_peak() {
        let first = [-0.2, -1.7];
        let disputed = [-1.3, -0.3];
        for source in [PassAudio::Original, PassAudio::Enrolled] {
            assert_eq!(align_readings(&first, &disputed, 2, source).1, [0]);
        }
        let automatic = PassAudio::Automatic;
        assert_eq!(
            align_readings(&first, &disputed, 2, automatic).1,
            [usize::from(cfg!(feature = "small-model"))]
        );
        let strong = [0., -4.];
        assert_eq!(align_readings(&strong, &disputed, 2, automatic).1, [0]);
        let weak = [-0.64, -0.74];
        assert_eq!(align_readings(&weak, &weak, 2, automatic).1, [0]);
    }

    #[test]
    fn standard_automatic_alignment_checks_support_beyond_the_blank() {
        // Two uncertain peaks beat blank by a total of 1.2 log units.
        let weak = [-1.1, -1.25, -1.72, -1.7];
        let auto = PassAudio::Automatic;
        let expected = if cfg!(feature = "small-model") { 0 } else { 3 };
        assert_eq!(align_readings(&weak, &weak, 4, auto).1, [expected]);
        for source in [PassAudio::Original, PassAudio::Enrolled] {
            assert_eq!(align_readings(&weak, &weak, 4, source).1, [0]);
        }
        let first = [0., -5.];
        let retry = [-3.9, -0.02];
        let expected = usize::from(!cfg!(feature = "small-model"));
        assert_eq!(align_readings(&first, &retry, 2, auto).1, [expected]);
        assert_eq!(align_readings(&first, &first, 2, auto).1, [0]);
    }

    #[test]
    fn automatic_alignment_recovers_a_displaced_peak() {
        let first = [-9., 0., -0.1, -4., -9., 0.];
        let early = [-0.1, -4., -9., 0., -9., 0.];
        let late = [-9., 0., -9., 0., -9., 0., -0.1, -4.];
        for second in [&early[..], &late[..]] {
            for source in [PassAudio::Original, PassAudio::Enrolled] {
                assert_eq!(align_readings(&first, second, 2, source).1, [1, 1, 1]);
            }
            assert_eq!(
                align_readings(&first, second, 2, PassAudio::Automatic).1,
                [1, 0, 1]
            );
        }
        let weak = [-2., -0.1, -9., 0., -9., 0.];
        assert_eq!(
            align_readings(&first, &weak, 2, PassAudio::Automatic).1,
            [1, 1, 1]
        );
    }

    #[test]
    fn uncertain_word_starts_can_trigger_a_second_alignment() {
        let vocab = vec!["▁he".to_owned(), "re".to_owned()];
        let start = [0.55f32, 0.40, 0.05].map(f32::ln);
        let continuation = [0.40f32, 0.55, 0.05].map(f32::ln);
        let blank = [0.40f32, 0.05, 0.55].map(f32::ln);
        let strong = [0.90f32, 0.05, 0.05].map(f32::ln);
        assert!(weak_word_start(&start, &[0], &vocab));
        assert!(!weak_word_start(&continuation, &[1], &vocab));
        assert!(!weak_word_start(&blank, &[2], &vocab));
        assert!(!weak_word_start(&strong, &[0], &vocab));
        assert!(needs_alignment(
            "we could go now or later",
            &[],
            PassAudio::Original,
            -1.1,
            true
        ));
    }

    #[test]
    fn alignment_budget_scales_with_phrase_length() {
        let text = "we could go now";
        assert!(needs_alignment(text, &[], PassAudio::Original, -1.1, false));
        assert_eq!(
            needs_alignment(
                "we could go now or later",
                &[],
                PassAudio::Original,
                -1.1,
                false
            ),
            cfg!(feature = "small-model")
        );
        for source in [
            PassAudio::Original,
            PassAudio::Automatic,
            PassAudio::Enrolled,
        ] {
            assert!(!needs_alignment("go", &[], source, -3.0, true));
            assert!(!needs_alignment(text, &["go".into()], source, -3.0, true));
            assert!(!needs_alignment(text, &[], source, -0.5, true));
        }
        for source in [PassAudio::Automatic, PassAudio::Enrolled] {
            assert!(needs_alignment(text, &[], source, -0.6, false));
        }
    }

    #[test]
    fn delayed_alignment_never_reuses_a_token() {
        // Both first-pass frames can match the same delayed peak.
        let p = [-0.5, -4., -1., -0.1, -4., -3.];
        let q = [-8., -8., 0., -0.1, -7., -4.];
        let (scores, path) = align_readings(&p, &q, 3, PassAudio::Original);
        assert_eq!(path, [2, 0]);
        for row in scores.chunks_exact(3).skip(1) {
            assert!((row.iter().map(|x| x.exp()).sum::<f32>() - 1.).abs() < 1e-5);
        }
    }

    #[cfg(feature = "noise-suppression")]
    #[test]
    fn steady_background_check_is_independent_of_gain() {
        let speech = crate::decode_wav(include_bytes!("../../tests/data/henry.wav")).unwrap();
        let mut noise = vec![0.; SAMPLE_RATE as usize];
        let mut state = 62u32;
        for s in &mut noise {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            *s = (state >> 8) as f32 / 8_388_608. - 1.;
        }
        // A 3x change in amplitude is between 8 and 12 dB. Smoothing
        // the same noise simulates a lower-frequency signal.
        let mut varying = noise.clone();
        for s in &mut varying[8000..] {
            *s *= 3.;
        }
        let smooth: Vec<f32> = varying
            .windows(24)
            .map(|w| w.iter().sum::<f32>() / 24.)
            .collect();
        for gain in [0.0001, 0.2] {
            let scale = |samples: &[f32]| samples.iter().map(|s| s * gain).collect::<Vec<_>>();
            assert!(steady_level(&scale(&noise)));
            assert!(steady_level(&scale(&varying)));
            assert!(!steady_level(&scale(&smooth)));
            assert!(!steady_level(&scale(&speech.samples[..noise.len()])));
            assert!(!steady_level(&scale(&noise[..6000])));
        }
    }

    #[test]
    fn spelling_index_includes_first_and_last_buckets() {
        let lookup = |hash: u32| search_fingerprint(hash.to_be_bytes());
        assert_eq!(lookup(0x203d), Some(0));
        assert_eq!(lookup(0x203c), None);
        assert_eq!(lookup(0xfffff2a7), Some(VOCABULARY - 1));
        assert_eq!(lookup(0xfffff2a8), None);
    }

    fn improves_spelling(a: &str, b: &str) -> bool {
        improves(a, b, &[], 1.0, false)
    }

    #[test]
    fn weak_boundaries_can_change_without_changing_letters() {
        assert!(improves_spelling("a tapelike sound", "a tape like sound"));
        assert!(!improves_spelling("a tapelike sound", "a tape like song"));
        assert!(!improves_spelling("a tapelike sound", "a tap like sound"));
        assert!(!improves("tapelike", "tape like", &[], 1.5, false));
        assert!(!improves(
            "a tapelike sound",
            "a tape like sound",
            &[],
            0.5,
            true
        ));
        assert!(!improves(
            "tapelike",
            "tape like",
            &["tapelike".into()],
            1.0,
            false
        ));
    }

    #[test]
    fn misspelled_splits_need_a_close_supported_phrase() {
        let before = "the rosebshes bloom";
        let after = "the rose bushes bloom";
        assert_eq!(
            improves_spelling(before, after),
            cfg!(feature = "context-model")
        );
        assert!(!improves(before, after, &[], 2.1, false));
        assert!(!improves(before, after, &[], 0.1, true));
        assert!(!improves(before, after, &["Rosebshes".into()], 0.1, false));
        assert!(!improves_spelling("rosebshes", "rose bushes"));
        assert!(!improves_spelling(before, "the rose bushes grew"));
        assert!(!improves_spelling("lord fitzheu", "lord fitz yu"));
        assert!(!improves_spelling("a schoolrom", "a school room"));
        assert!(!improves_spelling(
            "this morningin and",
            "this morning and and"
        ));
        assert!(!improves_spelling("i mustnot", "i must now"));
        assert!(!improves_spelling("i mustnow", "i must not"));
    }

    #[test]
    fn gain_only_applies_to_very_quiet_varying_audio() {
        assert!(prepare_audio(&[0.0; 200]).is_none());
        assert!(prepare_audio(&[0.0005; 200]).is_none());
        let mut samples = [0.0; 200];
        samples[3] = -0.2;
        assert!(prepare_audio(&samples).is_none());
        samples[3] = -0.001;
        let boosted = prepare_audio(&samples).unwrap();
        assert!((boosted[3] + 0.0625).abs() < 1e-6);
        samples[3] = 0.00002;
        assert_eq!(prepare_audio(&samples).unwrap()[3], 256.0 * samples[3]);
    }

    #[cfg(feature = "embedded-model")]
    #[test]
    fn a_single_click_does_not_mask_quiet_speech() {
        let model = crate::embedded_conformer().unwrap();
        let clip = crate::decode_wav(include_bytes!("../../tests/data/henry.wav")).unwrap();
        let mut quiet: Vec<_> = clip.samples.iter().map(|s| s * 0.001).collect();
        quiet[300] = 0.1;
        assert_eq!(
            model.transcribe(&quiet),
            "and henry might return to england at any moment"
        );
        quiet.fill(0.0);
        for i in [0, 300, quiet.len() - 1] {
            quiet[i] = -0.1;
            assert_eq!(model.transcribe(&quiet), "");
            quiet[i] = 0.0;
        }
        // A real burst spread over multiple samples must be preserved.
        quiet[300..304].fill(0.1);
        assert!(repair_input(&quiet).is_none());
    }

    #[cfg(all(feature = "embedded-model", feature = "noise-suppression"))]
    #[test]
    fn dc_offset_does_not_disable_noise_suppression() {
        let model = crate::embedded_conformer().unwrap();
        let clip = crate::decode_wav(include_bytes!("../../tests/data/beauty.wav")).unwrap();
        let mut seed = 42u32;
        let mut last = 0.0;
        let noise: Vec<_> = clip
            .samples
            .iter()
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                last = 0.6 * last + ((seed >> 8) as f32 / 8_388_608.0 - 1.0);
                last
            })
            .collect();
        let energy = |x: &[f32]| x.iter().map(|s| s * s).sum::<f32>();
        let gain = (energy(&clip.samples) / energy(&noise)).sqrt();
        let biased: Vec<_> = clip
            .samples
            .iter()
            .zip(noise)
            .map(|(s, n)| s + gain * n + 0.2)
            .collect();
        assert_eq!(model.transcribe(&biased), "it was the beauty of it");
    }

    #[cfg(feature = "embedded-model")]
    #[test]
    fn digital_padding_keeps_the_original_word_clock() {
        let model = crate::embedded_conformer().unwrap();
        let clip = crate::decode_wav(include_bytes!("../../tests/data/henry.wav")).unwrap();
        let mut padded = vec![0.; 2 * SAMPLE_RATE as usize];
        padded.extend_from_slice(&clip.samples[41 * 160..71 * 160]);
        padded.resize(padded.len() + 2 * SAMPLE_RATE as usize, 0.);
        let tr = model.transcribe_detailed(&padded);
        assert_eq!(tr.text, "henry");
        assert_eq!(tr.duration, 4.3);
        let (short, offset) = trim_padding(&padded);
        assert_eq!(offset, 46);
        let expected = model.transcribe_detailed(short);
        assert_eq!(expected.text, tr.text);
        assert_eq!(tr.words[0].confidence, expected.words[0].confidence);
        assert!((tr.words[0].start - expected.words[0].start - 1.84).abs() < 1e-6);
        assert!((tr.words[0].end - expected.words[0].end - 1.84).abs() < 1e-6);
        // A quiet signal is not digital silence.
        padded[0] = 1e-8;
        assert_eq!(trim_padding(&padded).1, 0);
    }

    #[cfg(feature = "embedded-model")]
    #[test]
    fn shared_runner_up_can_complete_a_word_across_two_blanks() {
        let model = crate::embedded_conformer().unwrap();
        let id = |s: &str| model.vocab().iter().position(|word| word == s).unwrap();
        let (he, know, s) = (id("▁he"), id("▁know"), id("s"));
        let classes = model.encoder.classes;
        let blank = classes - 1;
        let observations = |prefix: &[usize], suffix: &[usize], frames: [(usize, f32); 2]| {
            let mut path = prefix.to_vec();
            path.extend([blank, blank]);
            path.extend_from_slice(suffix);
            let mut probs = vec![f32::NEG_INFINITY; path.len() * classes];
            for (row, &token) in probs.chunks_exact_mut(classes).zip(&path) {
                row[token] = 0.;
            }
            for (row, (piece, q)) in probs
                .chunks_exact_mut(classes)
                .skip(prefix.len())
                .zip(frames)
            {
                row[blank] = (1. - q).ln();
                row[piece] = q.ln();
            }
            (probs, path)
        };
        let decode = |prefix: &[usize], piece: usize, p: f32, hints: &[String]| {
            let (probs, mut path) = observations(prefix, &[], [(piece, p - 0.01), (piece, p)]);
            (model.check_alternatives(&probs, &mut path, hints), path)
        };
        // Check the acoustic rule independently. The English context model
        // can also change "he know" to "he knows" using just one frame.
        let check = |prefix: &[usize], suffix: &[usize], frames| {
            let (probs, mut path) = observations(prefix, suffix, frames);
            let mut text = model.path_text(&path);
            model.recover_continuations(&probs, &mut path, &mut text);
            (text, path)
        };
        let strong = [(s, 0.36), (s, 0.35)];
        assert_eq!(check(&[], &[he, know], strong).0, "he know");
        assert_eq!(check(&[he, know], &[s], strong).0, "he knows");
        assert_eq!(
            check(&[he, know], &[], strong),
            ("he knows".into(), vec![he, know, s, blank])
        );
        assert_eq!(
            check(&[he, know], &[], [(s, 0.36), (id("w"), 0.35)]).0,
            "he know"
        );
        assert_eq!(
            decode(&[he, know], s, 0.36, &[]),
            ("he knows".into(), vec![he, know, blank, s])
        );
        // Two frames at 1/3 each favor a suffix jointly, even though the
        // chosen frame favors blank by ln(2). That negative gap must not
        // let weak context erase the recovered plural.
        let (probs, mut path) = observations(&[id("▁my"), id("▁day")], &[], [(s, 1. / 3.); 2]);
        assert_eq!(model.check_alternatives(&probs, &mut path, &[]), "my days");
        assert_eq!(path[3], s);
        assert_eq!(decode(&[he, know], s, 0.30, &[]).0, "he know");
        assert_eq!(decode(&[he, know], he, 0.36, &[]).0, "he know");
        assert_eq!(decode(&[he, know], s, 0.36, &["know".into()]).0, "he know");
        // The phrase decoder must still recover the suffix with an unrelated
        // vocabulary, while keeping a word that the caller asked to protect.
        let refine = |hints: &[String]| {
            let (probs, path) = observations(&[id("▁my"), id("▁day")], &[], [(s, 1. / 3.); 2]);
            super::super::local(model.refine_path(&[], probs, path, hints, PassAudio::Original)).1
        };
        assert_eq!(refine(&["unrelated".into()]), refine(&[]));
        assert_eq!(model.path_text(&refine(&[])), "my days");
        assert_eq!(model.path_text(&refine(&["Day".into()])), "my day");
        assert_eq!(model.path_text(&refine(&["Days".into()])), "my days");
        assert_eq!(decode(&[know], s, 0.36, &[]).0, "know");
        assert_eq!(decode(&[], s, 0.36, &[]).0, "");
        assert_eq!(decode(&[he, know], id("-"), 0.36, &[]).0, "he know");
        assert_eq!(decode(&[he, know], id("'"), 0.36, &[]).0, "he know");
        assert_eq!(decode(&[he, know, id("▁")], s, 0.36, &[]).0, "he know");
        assert_eq!(decode(&[he, know, s], s, 0.36, &[]).0, "he knows");
        assert_eq!(decode(&[he, id("▁no")], id("w"), 0.36, &[]).0, "he no");
    }

    #[cfg(feature = "embedded-model")]
    #[test]
    fn unrelated_hints_preserve_the_entire_reading_and_clock() {
        let model = crate::embedded_conformer().unwrap();
        let clip = crate::decode_wav(include_bytes!("../../tests/data/henry.wav")).unwrap();
        let hints = ["unrelated".into()];
        for source in [
            PassAudio::Original,
            PassAudio::Enrolled,
            PassAudio::Automatic,
        ] {
            let read = |words: &[String]| model.transcribe_pass(&clip.samples, words, source);
            assert_eq!(read(&hints), read(&[]));
        }
    }

    #[cfg(feature = "embedded-model")]
    #[test]
    fn repeated_tokens_can_follow_hints_within_one_budget() {
        let model = crate::embedded_conformer().unwrap();
        let id = |s: &str| model.vocab().iter().position(|word| word == s).unwrap();
        let (on, one) = (id("▁on"), id("▁one"));
        for (p, expected) in [(0.3f32, "on"), (0.15, "one")] {
            let mut probs = vec![f32::NEG_INFINITY; model.encoder.classes];
            probs[one] = (1.0 - p).ln();
            probs[on] = p.ln();
            let mut path = [one, one];
            let text = model.check_alternatives(&probs.repeat(2), &mut path, &["ON".into()]);
            assert_eq!(text, expected);
            assert_eq!(model.path_text(&path), expected);
        }
    }

    #[cfg(feature = "embedded-model")]
    #[test]
    fn hints_choose_an_alternative_only_with_acoustic_support() {
        let model = crate::embedded_conformer().unwrap();
        let id = |s: &str| model.vocab().iter().position(|word| word == s).unwrap();
        let (on, one) = (id("▁on"), id("▁one"));
        let hints = ["ON".to_string()];
        for (p, expected) in [(0.1f32, on), (0.01, one)] {
            let mut probs = vec![f32::NEG_INFINITY; model.encoder.classes];
            probs[one] = (1.0 - p).ln();
            probs[on] = p.ln();
            let mut path = [one];
            model.check_alternatives(&probs, &mut path, &[]);
            assert_eq!(path, [one]);
            model.check_alternatives(&probs, &mut path, &hints);
            assert_eq!(path, [expected]);
        }
        assert!(!improves(
            "one",
            "on",
            &["one".into(), "on".into()],
            0.2,
            false
        ));
        assert!(!improves("", "on", &hints, 0.2, false));
    }

    #[cfg(all(feature = "context-model", feature = "embedded-model"))]
    #[test]
    fn context_changes_only_the_ambiguous_token_and_keeps_hints() {
        let model = crate::embedded_conformer().unwrap();
        let id = |s: &str| model.vocab().iter().position(|word| word == s).unwrap();
        let original = [id("▁i"), id("▁want"), id("▁two"), id("▁see")];
        let classes = model.encoder.classes;
        let mut probs = vec![f32::NEG_INFINITY; original.len() * classes];
        for (frame, &token) in original.iter().enumerate() {
            probs[frame * classes + token] = 0.0;
        }
        for (p, hints, expected) in [
            (0.41f32, vec![], "i want to see"),
            (0.41, vec!["Two".into()], "i want two see"),
            (0.05, vec![], "i want two see"),
        ] {
            probs[2 * classes + id("▁two")] = (1.0 - p).ln();
            probs[2 * classes + id("▁to")] = p.ln();
            let mut path = original;
            assert_eq!(
                model.check_alternatives(&probs, &mut path, &hints),
                expected
            );
            assert_eq!(model.path_text(&path), expected);
        }
        let mut path = original.to_vec();
        path.insert(2, original[2]);
        probs[2 * classes + id("▁two")] = 0.55f32.ln();
        probs[2 * classes + id("▁to")] = 0.45f32.ln();
        probs.splice(
            2 * classes..2 * classes,
            probs[2 * classes..3 * classes].to_vec(),
        );
        assert_eq!(
            model.check_alternatives(&probs, &mut path, &[]),
            "i want to see"
        );
        assert_eq!(model.path_text(&path), "i want to see");
    }

    #[cfg(feature = "context-model")]
    #[test]
    fn weaker_spelling_evidence_must_preserve_the_word_edges() {
        let before = "a boook";
        let after = "a book";
        assert!(improves(before, after, &[], 3.8, false));
        assert!(!improves(before, after, &[], 4.1, false));
        assert!(!improves("boook", "book", &[], 3.8, false));
        assert!(!improves("a zoook", after, &[], 3.8, false));
        assert!(!improves("a boooz", after, &[], 3.8, false));
        assert!(!improves("a boooook", after, &[], 3.8, false));
        assert!(!improves(before, after, &["Boook".into()], 3.8, false));
        assert!(!improves("i cannnot", "i cannot", &[], 3.8, false));
    }

    #[test]
    fn only_repairs_one_unfamiliar_spelling() {
        assert!(improves_spelling("a beattitude today", "a beatitude today"));
        assert!(!improves_spelling(
            "a beattitude today",
            "a beatitude tomorrow"
        ));
        assert!(!improves_spelling("beattitude today", "today"));
        assert!(!improves_spelling("beattitude", "beat it"));
        assert!(!improves_spelling("it's", "its"));
        assert!(!improves_spelling("help", "held"));
        assert!(!improves_spelling("nott", "not"));
        assert!(!improves_spelling("cannot", "can"));
    }

    #[cfg(feature = "embedded-model")]
    #[test]
    fn repeated_frames_share_one_spelling_budget() {
        let model = crate::embedded_conformer().unwrap();
        let id = |s: &str| model.vocab().iter().position(|word| word == s).unwrap();
        let (z, m) = (id("z"), id("m"));
        let original = [id("▁know"), id("▁the"), z, z];
        let classes = model.encoder.classes;
        for (p, hints, expected) in [
            (0.35f32, vec![], "know them"),
            (0.35, vec!["Thez".into()], "know thez"),
            (0.15, vec![], "know thez"),
            #[cfg(feature = "context-model")]
            (0.20, vec![], "know them"),
            #[cfg(not(feature = "context-model"))]
            (0.20, vec![], "know thez"),
        ] {
            let mut probs = vec![f32::NEG_INFINITY; classes * original.len()];
            for row in probs.chunks_exact_mut(classes).skip(2) {
                row[z] = (1.0 - p).ln();
                row[m] = p.ln();
            }
            let mut path = original;
            assert_eq!(
                model.check_alternatives(&probs, &mut path, &hints),
                expected
            );
            assert_eq!(model.path_text(&path), expected);
        }
    }

    #[cfg(feature = "embedded-model")]
    #[test]
    fn checks_alternatives_only_when_acoustically_close() {
        let model = crate::embedded_conformer().unwrap();
        let id = |s: &str| model.vocab().iter().position(|word| word == s).unwrap();
        let blank = model.vocab().len();
        let classes = blank + 1;
        // The repeated "the" frame collapses and the standalone boundary
        // at the end should not leave trailing whitespace.
        let path = vec![id("▁know"), blank, id("▁the"), id("▁the"), id("z"), id("▁")];
        assert_eq!(model.path_text(&path), "know thez");
        for (p, expected) in [(0.35f32, "know them"), (0.02, "know thez")] {
            let mut probs = vec![f32::NEG_INFINITY; classes * path.len()];
            for (row, &best) in probs.chunks_exact_mut(classes).zip(&path) {
                row[best] = 0.0;
            }
            probs[4 * classes + id("z")] = (1.0 - p).ln();
            probs[4 * classes + id("m")] = p.ln();
            let (_, chosen) = super::super::local(model.refine_path(
                &[],
                probs,
                path.clone(),
                &[],
                super::PassAudio::Original,
            ));
            assert_eq!(model.path_text(&chosen), expected);
        }
    }

    #[cfg(feature = "embedded-model")]
    #[test]
    fn cold_start_keeps_early_spike_at_zero() {
        let model = crate::embedded_conformer().unwrap();
        let clip = crate::decode_wav(include_bytes!("../../tests/data/henry.wav")).unwrap();
        let x = &clip.samples[4800..];
        let tr = model.transcribe_detailed(x);
        assert_eq!(tr.text, "and henry might return to england at any moment");
        assert_eq!(tr.words[0].start, 0.0);
        assert!(tr.words.windows(2).all(|w| w[0].end <= w[1].start));
        assert!(tr.words.last().unwrap().end <= tr.duration);
        assert_eq!(tr.duration, x.len() as f64 / SAMPLE_RATE as f64);
        assert_eq!(model.transcribe(&[0.000001; 16000]), "");
    }

    #[cfg(feature = "embedded-model")]
    #[test]
    fn isolated_word_keeps_its_own_time_range() {
        let model = crate::embedded_conformer().unwrap();
        let clip = crate::decode_wav(include_bytes!("../../tests/data/henry.wav")).unwrap();
        let audio = &clip.samples[85 * 160..126 * 160];
        let (_, greedy) = super::super::local(model.infer_path(audio));
        // The wider encoder recognises this inflection on the first pass.
        // Other builds still exercise the isolated-word retry.
        let initial = if cfg!(feature = "australian-mates") {
            "return"
        } else {
            "returned"
        };
        assert_eq!(model.path_text(&greedy), initial);
        let tr = model.transcribe_detailed(audio);
        assert_eq!(tr.text, "return");
        assert_eq!(tr.text, model.transcribe(audio));
        assert_eq!(tr.words.len(), 1);
        assert_eq!(tr.duration, 0.41);
        let word = &tr.words[0];
        assert!(word.start < word.end && word.end <= tr.duration);
        assert_eq!(model.transcribe(&[0.0; 16_000]), "");
    }
}
