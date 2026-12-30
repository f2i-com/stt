//! A short CTC prefix beam for uncertain phrases. Keep the best alignment
//! for timestamps, but rank readings by the sum over their alignments.

use super::{known, negation, Conformer};
use crate::conformer::context;

const WIDTH: usize = if cfg!(feature = "australian-mates") {
    8
} else {
    5
};
// 360 ms for Everyday, 240 ms for the original search.
const FRAMES: usize = if cfg!(feature = "australian-mates") {
    9
} else {
    6
};
type Path = [usize; FRAMES];

#[derive(Clone, Copy, Default)]
struct Alignment {
    mass: f32,
    peak: f32,
    path: Path,
}

#[derive(Default)]
struct Prefix {
    labels: Path,
    len: usize,
    // A repeated token is emitted twice only if a blank intervenes.
    blank: Alignment,
    token: Alignment,
}

impl Prefix {
    fn mass(&self) -> f32 {
        self.blank.mass + self.token.mass
    }

    fn extend(
        &self,
        id: usize,
        blank: usize,
        previous: usize,
        weight: f32,
        frame: usize,
        next: &mut Vec<Self>,
    ) {
        for (state, last) in [(&self.blank, blank), (&self.token, previous)] {
            if state.mass == 0. {
                continue;
            }
            let mut labels = self.labels;
            let mut len = self.len;
            if id != blank && id != last {
                labels[len] = id;
                len += 1;
            }
            let index = next
                .iter()
                .position(|p| p.len == len && p.labels == labels)
                .unwrap_or_else(|| {
                    next.push(Self {
                        labels,
                        len,
                        ..Self::default()
                    });
                    next.len() - 1
                });
            let dest = if id == blank {
                &mut next[index].blank
            } else {
                &mut next[index].token
            };
            dest.mass += state.mass * weight;
            let peak = state.peak * weight;
            if peak > dest.peak {
                dest.peak = peak;
                dest.path = state.path;
                dest.path[frame] = id;
            }
        }
    }
}

fn search(
    probs: &[f32],
    classes: usize,
    previous: usize,
    greedy: &[usize],
    scale: f32,
) -> Vec<Prefix> {
    let blank = classes - 1;
    let mut initial = Prefix::default();
    let state = if previous == blank {
        &mut initial.blank
    } else {
        &mut initial.token
    };
    state.mass = 1.;
    state.peak = 1.;
    let mut beam = vec![initial];
    let mut next = Vec::new();
    let mut choices = Vec::new();
    for (frame, row) in probs.chunks_exact(classes).enumerate() {
        // Scaling each row by its maximum keeps even the longest candidate
        // near unit weight. The common factor cancels when comparing paths.
        let best = row[greedy[frame]];
        choices.clear();
        for (id, &score) in row.iter().enumerate() {
            if score >= best - 6. {
                choices.push((id, score));
            }
        }
        choices.sort_unstable_by(|a, b| b.1.total_cmp(&a.1));
        for &(id, score) in choices.iter().take(WIDTH) {
            let weight = ((score - best) * scale).exp();
            for prefix in &beam {
                let last = if prefix.len == 0 {
                    previous
                } else {
                    prefix.labels[prefix.len - 1]
                };
                prefix.extend(id, blank, last, weight, frame, &mut next);
            }
        }
        next.sort_unstable_by(|a, b| b.mass().total_cmp(&a.mass()));
        next.truncate(WIDTH);
        std::mem::swap(&mut beam, &mut next);
        next.clear();
    }
    beam
}

// Require one supported replacement or a single boundary change. Never
// introduce a new dictionary miss, erase a standalone word or change a
// contraction or negation here.
fn spelling_bonus(original: &str, candidate: &str, overlap: bool) -> Option<f32> {
    if !candidate.contains(' ') {
        return None;
    }
    let original: Vec<_> = original.split_whitespace().collect();
    let candidate: Vec<_> = candidate.split_whitespace().collect();
    let mut old = original.as_slice();
    let mut new = candidate.as_slice();
    while !old.is_empty() && old.first() == new.first() {
        old = &old[1..];
        new = &new[1..];
    }
    while !old.is_empty() && old.last() == new.last() {
        old = &old[..old.len() - 1];
        new = &new[..new.len() - 1];
    }
    if !overlap && old.len() == 1 && new.len() == 1 && super::local_spelling(old[0], new[0]) {
        return Some(2.0);
    }
    if !matches!((old.len(), new.len()), (1, 1) | (1, 2) | (2, 1))
        || old.iter().any(|s| super::conversational(s))
        || old
            .iter()
            .chain(new)
            .any(|s| s.contains('\'') || negation(s))
        || !new.iter().all(|s| known(s))
    {
        return None;
    }
    // For unmasked speech, give a spelling backed by both dictionaries
    // one log unit of extra support when the old one is missing from
    // the context table. Keep the first letter. If the spelling index
    // recognises the original, also keep its ending and protect plurals.
    let a = old[0];
    let b = new[0];
    let close = old.len() == 1
        && new.len() == 1
        && a.len().abs_diff(b.len()) <= 1
        && a.as_bytes().last() == b.as_bytes().last()
        && !a.ends_with('s');
    let supported = !overlap
        && a.as_bytes().first() == b.as_bytes().first()
        && (close || old.iter().any(|s| !known(s)))
        && old.iter().any(|s| !context::contains(s))
        && new.iter().all(|s| context::contains(s));
    Some(if supported { 1. } else { 0. })
}

impl Conformer {
    pub(super) fn search_phrase(&self, probs: &[f32], path: &mut [usize], overlap: bool) {
        let classes = self.encoder.classes;
        let mut text = self.path_text(path);
        if !text.contains(' ') {
            return;
        }
        // Separation can leave very confident peaks for the other
        // speaker. Soften only the search scores on the aligned path.
        // The original probabilities still supply the word confidences.
        let (scale, context_weight) = if overlap { (0.5, 0.04) } else { (1., 0.02) };
        #[cfg(feature = "australian")]
        let mut history = super::prior::History::default();
        let mut start = 0;
        while start < path.len() {
            // Confident frames separate decisions. Each window is small
            // enough to explore ambiguous multi-piece spellings together.
            let weak = |i: usize| probs[i * classes + path[i]] < -0.004;
            if !weak(start) {
                start += 1;
                continue;
            }
            let end = (start..(start + FRAMES).min(path.len()))
                .rfind(|&i| weak(i))
                .unwrap()
                + 1;
            let previous = if start == 0 {
                classes - 1
            } else {
                path[start - 1]
            };
            let beam = search(
                &probs[start * classes..end * classes],
                classes,
                previous,
                &path[start..end],
                scale,
            );
            let mut original = [0; FRAMES];
            original[..end - start].copy_from_slice(&path[start..end]);
            #[cfg(feature = "australian")]
            let tokens: Vec<_> = self.tokens(path).collect();
            let mut readings: Vec<(String, Alignment)> = Vec::new();
            let mut unchanged = 0.0f32;
            for prefix in beam {
                // Collapse on the full clock to handle a repeated label at
                // the right edge. Different tokenisations can spell the same word.
                for alignment in [prefix.blank, prefix.token] {
                    if alignment.mass == 0. {
                        continue;
                    }
                    path[start..end].copy_from_slice(&alignment.path[..end - start]);
                    let candidate = self.path_text(path);
                    if candidate == text {
                        unchanged += alignment.mass;
                    } else if let Some((_, existing)) =
                        readings.iter_mut().find(|(s, _)| *s == candidate)
                    {
                        let total = existing.mass + alignment.mass;
                        if alignment.peak > existing.peak {
                            *existing = alignment;
                        }
                        existing.mass = total;
                    } else {
                        readings.push((candidate, alignment));
                    }
                }
            }
            let mut chosen = original;
            let mut replacement = None;
            // Prefer the current reading in a near tie. One log unit of
            // acoustic cost takes 50 points of context gain, or 25 after
            // the automatic overlap alignment.
            let mut best = unchanged.max(1.0_f32).ln() + 0.3;
            let baseline = context::phrase_cost(&text);
            for (candidate, alignment) in readings {
                #[cfg(feature = "australian")]
                if !overlap {
                    // Skip the expensive GRU when neither scoring route
                    // can win, even with the maximum possible prior.
                    if cfg!(feature = "australian-mates")
                        && alignment.mass.ln() + super::prior::MAX_BONUS + 1.3 <= best
                    {
                        let Some(bonus) = spelling_bonus(&text, &candidate, false) else {
                            continue;
                        };
                        let gain = baseline - context::phrase_cost(&candidate);
                        if alignment.mass.ln() + context_weight * gain as f32 + bonus <= best {
                            continue;
                        }
                    }
                    path[start..end].copy_from_slice(&alignment.path[..end - start]);
                    if let Some(prior) = history.bonus(self, path, &tokens, &text, &candidate) {
                        let spelling = spelling_bonus(&text, &candidate, false).unwrap_or_default();
                        let score = alignment.mass.ln() + prior + 0.65 * spelling;
                        if score > best {
                            best = score;
                            chosen = alignment.path;
                            replacement = Some(candidate);
                        }
                        continue;
                    }
                }
                let Some(bonus) = spelling_bonus(&text, &candidate, overlap) else {
                    continue;
                };
                let gain = baseline - context::phrase_cost(&candidate);
                let score = alignment.mass.ln() + context_weight * gain as f32 + bonus;
                if score > best {
                    best = score;
                    chosen = alignment.path;
                    replacement = Some(candidate);
                }
            }
            path[start..end].copy_from_slice(&chosen[..end - start]);
            if let Some(updated) = replacement {
                text = updated;
            }
            start = end;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adds_paths_but_keeps_the_best_timing() {
        // Blank is the best individual choice on both frames. Three
        // alignments of the same token outweigh the all-blank path.
        let scores = [0.4_f32, 0.6, 0.3, 0.7].map(f32::ln);
        let beam = search(&scores, 2, 1, &[1, 1], 1.);
        assert_eq!(beam.len(), 2);
        let winner = &beam[0];
        assert_eq!(&winner.labels[..winner.len], &[0]);
        assert!((winner.mass() - 0.58 / 0.42).abs() < 1e-5);
        assert_eq!(&winner.blank.path[..2], &[0, 1]);
        assert!(winner.blank.peak > winner.token.peak);
        assert_eq!(beam[1].len, 0);
    }

    #[test]
    fn repeated_token_needs_a_blank_even_at_the_left_edge() {
        let on = [0., f32::NEG_INFINITY];
        let off = [f32::NEG_INFINITY, 0.];
        let scores = [on, on, off, on].concat();
        let beam = search(&scores, 2, 0, &[0, 0, 1, 0], 1.);
        assert_eq!(beam.len(), 1);
        assert_eq!(&beam[0].labels[..beam[0].len], &[0]);
        assert_eq!(search(&scores, 2, 1, &[0, 0, 1, 0], 1.)[0].len, 2);
    }

    #[test]
    fn preserves_negation_contractions_and_standalone_words() {
        let allowed = |a, b| spelling_bonus(a, b, false).is_some();
        assert!(allowed("the grave yard gate", "the graveyard gate"));
        assert!(allowed("a good day", "a good way"));
        assert!(!allowed("a good day", "a day"));
        assert!(!allowed("a day", "a good day"));
        assert!(!allowed("i cannot go", "i can go"));
        assert!(!allowed("i can go", "i cannot go"));
        assert!(!allowed("i'll go", "i will go"));
        assert!(!allowed("i will go", "i'll go"));
        assert!(!allowed("a good day", "a strange xyzzy"));
    }

    #[test]
    fn extra_spelling_support_is_only_for_close_unmasked_readings() {
        let original = "a birrd flies";
        let correction = "a bird flies";
        assert_eq!(spelling_bonus(original, correction, false), Some(1.));
        assert_eq!(spelling_bonus(original, correction, true), Some(0.));
        assert_eq!(spelling_bonus(original, "a word flies", false), Some(0.));
        assert_eq!(spelling_bonus("a word flies", correction, false), Some(0.));
        assert_eq!(spelling_bonus("i cannot go", "i can go", false), None);
    }

    #[cfg(feature = "embedded-model")]
    #[test]
    fn context_breaks_a_close_tie_but_preserves_a_clear_reading() {
        let model = crate::embedded_conformer().unwrap();
        let id = |s: &str| model.vocab().iter().position(|word| word == s).unwrap();
        let classes = model.encoder.classes;
        let (two, to) = (id("▁two"), id("▁to"));
        let original = [id("▁i"), id("▁want"), two, id("▁see")];
        let mut scores = vec![f32::NEG_INFINITY; original.len() * classes];
        for (row, token) in scores.chunks_exact_mut(classes).zip(original) {
            row[token] = 0.;
        }
        for (p, overlap, expected) in [
            (0.49_f32, false, to),
            (0.02, false, two),
            (0.12, false, two),
            (0.12, true, to),
            (0.001, true, two),
        ] {
            scores[2 * classes + two] = (1. - p).ln();
            scores[2 * classes + to] = p.ln();
            let mut path = original;
            model.search_phrase(&scores, &mut path, overlap);
            assert_eq!(path, [original[0], original[1], expected, original[3]]);
        }
    }
}
