//! Small GRU trained on spoken sentences, including the Australian ICE corpus.
//! Only scores wordpiece sequences already present in the acoustic beam.
//! We use ID zero to prime the state, as in tools/train_speech_prior.py.

use super::{conversational, negation, Conformer};
use crate::conformer::net::{dot, sigmoid};
use std::sync::OnceLock;

const VOCAB: usize = 1024;
#[cfg(not(feature = "australian-mates"))]
const EMBED: usize = 64;
#[cfg(not(feature = "australian-mates"))]
const HIDDEN: usize = 96;
#[cfg(feature = "australian-mates")]
const EMBED: usize = 128;
#[cfg(feature = "australian-mates")]
const HIDDEN: usize = 256;
const GATES: usize = HIDDEN * 3;
const LOOKAHEAD: usize = 4;
pub(super) const MAX_BONUS: f32 = 2.1;

#[cfg(not(feature = "australian-mates"))]
const FORWARD: &[u8; 226816] = include_bytes!("../../../models/speech_prior.bin");
#[cfg(feature = "australian-mates")]
const FORWARD: &[u8; 712704] = include_bytes!("../../../models/everyday_forward.bin");
#[cfg(feature = "australian-mates")]
const REVERSE: &[u8; 712704] = include_bytes!("../../../models/everyday_reverse.bin");

struct Prior {
    embedding: Vec<f32>,
    input: Vec<f32>,
    recurrent: Vec<f32>,
    input_bias: Vec<f32>,
    recurrent_bias: Vec<f32>,
    output: Vec<f32>,
    bias: Vec<f32>,
}

fn floats(data: &mut &[u8], n: usize) -> Vec<f32> {
    let (bytes, rest) = data.split_at(n * 4);
    *data = rest;
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes(*b))
        .collect()
}

fn matrix(data: &mut &[u8], rows: usize, cols: usize) -> Vec<f32> {
    let scales = floats(data, rows);
    let (bytes, rest) = data.split_at(rows * cols);
    *data = rest;
    let mut result = Vec::with_capacity(bytes.len());
    for (row, scale) in bytes.chunks_exact(cols).zip(scales) {
        result.extend(row.iter().map(|&x| (x as i8) as f32 * scale));
    }
    result
}

type State = [f32; HIDDEN];
impl Prior {
    fn load(mut data: &[u8]) -> Self {
        let prior = Self {
            embedding: matrix(&mut data, VOCAB, EMBED),
            input: matrix(&mut data, GATES, EMBED),
            recurrent: matrix(&mut data, GATES, HIDDEN),
            input_bias: floats(&mut data, GATES),
            recurrent_bias: floats(&mut data, GATES),
            output: matrix(&mut data, VOCAB, HIDDEN),
            bias: floats(&mut data, VOCAB),
        };
        assert!(data.is_empty());
        prior
    }

    fn step(&self, state: &State, token: usize) -> State {
        let x = &self.embedding[token * EMBED..(token + 1) * EMBED];
        let mut next = [0.; HIDDEN];
        let input = |j: usize| self.input_bias[j] + dot(&self.input[j * EMBED..(j + 1) * EMBED], x);
        let hidden = |j: usize| {
            self.recurrent_bias[j] + dot(&self.recurrent[j * HIDDEN..(j + 1) * HIDDEN], state)
        };
        for i in 0..HIDDEN {
            let reset = sigmoid(input(i) + hidden(i));
            let update = sigmoid(input(i + HIDDEN) + hidden(i + HIDDEN));
            let value = (input(i + 2 * HIDDEN) + reset * hidden(i + 2 * HIDDEN)).tanh();
            next[i] = value + update * (state[i] - value);
        }
        next
    }

    fn logp(&self, state: &State, token: usize) -> f32 {
        let mut scores = [0.; VOCAB];
        let mut peak = f32::NEG_INFINITY;
        for ((s, row), b) in scores
            .iter_mut()
            .zip(self.output.chunks_exact(HIDDEN))
            .zip(&self.bias)
        {
            *s = dot(row, state) + b;
            peak = peak.max(*s);
        }
        scores[token] - peak - scores.iter().map(|s| (s - peak).exp()).sum::<f32>().ln()
    }
}

/// Cache the shared history of successive CTC windows. Compare the disputed
/// tokens and a bounded, equal number of tokens to their right on both paths.
#[derive(Default)]
struct Cache {
    states: Vec<State>,
    tokens: Vec<usize>,
    scores: Vec<f32>,
}

impl Cache {
    fn score(&mut self, model: &Prior, original: &[usize], candidate: &[usize]) -> f32 {
        if self.states.is_empty() {
            self.states.push(model.step(&[0.; HIDDEN], 0));
        }
        let same = original
            .iter()
            .zip(&self.tokens)
            .take_while(|(a, b)| a == b)
            .count();
        self.tokens.truncate(same);
        self.states.truncate(same + 1);
        self.scores.truncate(same);
        let left = original
            .iter()
            .zip(candidate)
            .take_while(|(a, b)| a == b)
            .count();
        let tail = original[left..]
            .iter()
            .rev()
            .zip(candidate[left..].iter().rev())
            .take_while(|(a, b)| a == b)
            .count()
            .saturating_sub(LOOKAHEAD);
        let end = original.len() - tail;
        while self.tokens.len() < end {
            let i = self.tokens.len();
            self.scores.push(model.logp(&self.states[i], original[i]));
            self.states.push(model.step(&self.states[i], original[i]));
            self.tokens.push(original[i]);
        }
        let mut state = self.states[left];
        let mut gain = -self.scores[left..end].iter().sum::<f32>();
        for &id in &candidate[left..candidate.len() - tail] {
            gain += model.logp(&state, id);
            state = model.step(&state, id);
        }
        // The prior charges for each piece, even for the acoustically
        // supported end of a word. Offset part of that length bias.
        gain + 2.7 * (candidate.len() as f32 - original.len() as f32)
    }
}

#[derive(Default)]
pub(super) struct History {
    forward: Cache,
    #[cfg(feature = "australian-mates")]
    reverse: Cache,
}

impl History {
    fn score(&mut self, original: &[usize], candidate: &[usize]) -> f32 {
        static LEFT: OnceLock<Prior> = OnceLock::new();
        let model = LEFT.get_or_init(|| Prior::load(FORWARD));
        let gain = self.forward.score(model, original, candidate);
        #[cfg(not(feature = "australian-mates"))]
        return gain;
        #[cfg(feature = "australian-mates")]
        {
            // The right context stops at the available audio. No waiting for
            // future chunks, and no leakage between recordings or speakers.
            static RIGHT: OnceLock<Prior> = OnceLock::new();
            let model = RIGHT.get_or_init(|| Prior::load(REVERSE));
            let reverse = |ids: &[usize]| ids.iter().rev().copied().collect::<Vec<_>>();
            let right = self
                .reverse
                .score(model, &reverse(original), &reverse(candidate));
            0.5 * gain + 0.5 * right
        }
    }

    pub(super) fn bonus(
        &mut self,
        stt: &Conformer,
        path: &[usize],
        old: &[usize],
        before: &str,
        after: &str,
    ) -> Option<f32> {
        if stt.vocab.len() != VOCAB || !after.contains(' ') {
            return None;
        }
        // A language model trained in part on edited transcripts can
        // otherwise prefer a formal synonym or drop a repeated hesitation.
        let protected = |w: &&str| negation(w) || matches!(*w, "um" | "uh" | "hm" | "ah" | "er");
        if !before
            .split_whitespace()
            .filter(protected)
            .eq(after.split_whitespace().filter(protected))
        {
            return None;
        }
        let mut remaining = after.split_whitespace();
        for word in before.split_whitespace().filter(|w| conversational(w)) {
            if !remaining.any(|w| w == word) {
                return None;
            }
        }
        let new: Vec<_> = stt.tokens(path).collect();
        if old.contains(&0) || new.contains(&0) {
            return None;
        }
        // Do not let a common expression override clear evidence for a
        // less frequent word, even in a very predictable context.
        let weight = if cfg!(feature = "australian-mates") {
            0.34
        } else {
            0.36
        };
        Some((self.score(old, &new) * weight).clamp(-MAX_BONUS, MAX_BONUS))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quantized_prior_favours_an_infinitive_and_reuses_only_shared_tokens() {
        let mut history = History::default();
        let a = [7, 253, 176, 140]; // i want two see
        let b = [7, 253, 5, 140]; // i want to see
        let gain = history.score(&a, &b);
        assert!(gain > 0.);
        assert!((gain + history.score(&b, &a)).abs() < 0.0001);
        assert!(history.score(&a, &a).abs() < 0.0001);
        assert!((gain - history.score(&a, &b)).abs() < 0.0001);
    }

    #[cfg(feature = "australian-mates")]
    #[test]
    fn new_right_context_invalidates_the_reverse_history() {
        let mut history = History::default();
        for end in [&[140, 7, 253][..], &[5, 140][..], &[140][..], &[]] {
            let mut a = vec![7, 253, 176];
            let mut b = vec![7, 253, 5];
            a.extend_from_slice(end);
            b.extend_from_slice(end);
            let fresh = History::default().score(&a, &b);
            assert!((history.score(&a, &b) - fresh).abs() < 0.0001);
        }
    }

    #[test]
    fn the_prior_cannot_erase_slang_repetitions_or_negations() {
        let stt = crate::embedded_conformer().unwrap();
        for (a, b) in [
            ("yeah mate", "yeah may"),
            ("um um hi", "um hi"),
            ("no way", "a way"),
        ] {
            assert!(History::default()
                .bonus(&stt, &[7, 253], &[7, 5], a, b)
                .is_none());
        }
    }
}
