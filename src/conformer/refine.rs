//! Conservative alternatives to the best frame-by-frame CTC path.
//! Keep the selected frame IDs so that words, timing and confidence always agree.

use super::{Conformer, PassAudio, SAMPLE_RATE};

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

fn known(word: &str) -> bool {
    search_fingerprint(fingerprint(word)).is_some()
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
    matches!(word, "no" | "not" | "never" | "cannot") || word.ends_with("n't")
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
            if (paired && b.len() == 1) || !uncertain_spelling(a) || !known(b) {
                return false;
            }
            // For weaker acoustic evidence, require agreement from both
            // dictionaries. Never extend the budget on isolated commands.
            #[cfg(feature = "context-model")]
            if gap > 2.0 && gap <= 3.0 && before.contains(' ') {
                return super::context::supports_spelling(a, b);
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
        && new.iter().all(|s| known(s))
        && !old.iter().chain(new).any(|s| negation(s))
}

// A phrase can contain only familiar words and still be uncertain.
// On standard unmasked speech, budget an extra alignment only when
// the CTC path loses over a quarter of a log unit per word.
fn needs_alignment(text: &str, hints: &[String], source: PassAudio, score: f32) -> bool {
    score < -0.5
        && hints.is_empty()
        && text.contains(' ')
        && (cfg!(feature = "small-model")
            || source != PassAudio::Original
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
            let background = row[blank] + other[blank];
            let mut value = background;
            for k in 0..blank {
                if row[k] + other[k] > value {
                    token = k;
                    value = row[k] + other[k];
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
    let mut powers: Vec<_> = samples
        .windows(3 * hop)
        .step_by(hop)
        .map(|frame| {
            let mean = frame.iter().sum::<f32>() / frame.len() as f32;
            frame.iter().map(|s| (s - mean).powi(2)).sum::<f32>()
        })
        .collect();
    powers.sort_unstable_by(f32::total_cmp);
    // Less than 8 dB between the 10th and 95th percentiles.
    powers[powers.len() * 95 / 100] < 6.3 * powers[powers.len() / 10]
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

    // Rank close frame substitutions by acoustic cost. A hint or corroborated
    // spelling may use three log units (~5% of the best probability).
    // The decoder still needs to produce the spelling from its own tokens.
    fn check_alternatives(&self, probs: &[f32], path: &mut [usize], hints: &[String]) -> String {
        let mut text = self.path_text(path);
        let context = cfg!(feature = "context-model") && text.contains(' ');
        let uncertain = text.split_whitespace().any(uncertain_spelling);
        if text.is_empty() || (!context && hints.is_empty() && !uncertain) {
            return text;
        }
        let limit = if !hints.is_empty() || (context && uncertain) {
            3.0
        } else {
            2.0
        };
        let mut options = Vec::new();
        for (frame, (row, &best)) in probs
            .chunks_exact(self.encoder.classes)
            .zip(path.iter())
            .enumerate()
        {
            if !(-2.5..=-0.04).contains(&row[best]) {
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
        let (mut probs, mut path) =
            if source == PassAudio::Automatic && hints.is_empty() && samples.len() > SHORT_CLIP {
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
        ).await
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
        let mut text = self.check_alternatives(&probs, &mut path, hints);

        // A 20 ms shift gives ambiguous word pieces a second alignment
        // within the encoder's 40 ms stride.
        if samples.len() > SHORT_CLIP {
            if needs_alignment(&text, hints, source, score) {
                let mut shifted = vec![0.; STRIDE / 2];
                if source == PassAudio::Enrolled {
                    shifted.extend(samples.iter().map(|s| s * 0.5));
                } else {
                    shifted.extend_from_slice(samples);
                }
                let (mut second, mut delayed) = self.infer_path(&shifted).await;
                let (joint, mut selected) = align_readings(&probs, &second, classes, source);
                let candidate = self.check_alternatives(&joint, &mut selected, hints);
                if !candidate.contains(' ')
                    || !text
                        .split_whitespace()
                        .filter(|x| negation(x))
                        .eq(candidate.split_whitespace().filter(|x| negation(x)))
                {
                    return (probs, path);
                }
                let uncertain = candidate.split_whitespace().any(uncertain_spelling);
                if uncertain && repairs_spelling(&candidate, &text) {
                    return (probs, path);
                }
                // A unanimous pair of independent readings outranks a
                // conflicting merge. Keep the path that supplied the words
                // so confidence and timing still describe the same audio.
                if uncertain || candidate != text {
                    let other = self.check_alternatives(&second, &mut delayed, hints);
                    if other == text {
                        return (probs, path);
                    }
                    if uncertain
                        && other.contains(' ')
                        && repairs_spelling(&candidate, &other)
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
                        let candidate = self.check_alternatives(&alt_probs, &mut alt, hints);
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
        if text.split_whitespace().count() != 1 || hinted(hints, &text) || score >= -0.1 {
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
    fn alignment_budget_scales_with_phrase_length() {
        let text = "we could go now";
        assert!(needs_alignment(text, &[], PassAudio::Original, -1.1));
        assert_eq!(
            needs_alignment("we could go now or later", &[], PassAudio::Original, -1.1),
            cfg!(feature = "small-model")
        );
        for source in [
            PassAudio::Original,
            PassAudio::Automatic,
            PassAudio::Enrolled,
        ] {
            assert!(!needs_alignment("go", &[], source, -3.0));
            assert!(!needs_alignment(text, &["go".into()], source, -3.0));
            assert!(!needs_alignment(text, &[], source, -0.5));
        }
        for source in [PassAudio::Automatic, PassAudio::Enrolled] {
            assert!(needs_alignment(text, &[], source, -0.6));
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
        for gain in [0.0001, 0.2] {
            let scale = |samples: &[f32]| samples.iter().map(|s| s * gain).collect::<Vec<_>>();
            assert!(steady_level(&scale(&noise)));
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
            let (_, chosen) =
                super::super::local(model.refine_path(&[], probs, path.clone(), &[], super::PassAudio::Original));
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
        assert_eq!(model.path_text(&greedy), "returned");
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
