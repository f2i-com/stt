//! Pruned English trigram model. Rank readings supported by the acoustic
//! decoder. No free text generation. See tools/export_language_model.py.

use super::refine::{fingerprint, index_bytes, search_bucket, search_fingerprint, VOCABULARY};

const WORDS: usize = 32_768;
const REDUCED: bool = cfg!(all(feature = "australian", not(feature = "australian-mates")));
const PAIRS: usize = if REDUCED {
    46_000
} else {
    100_000
};
const TRIPLES: usize = if REDUCED {
    8_000
} else {
    24_000
};
const EXTRA: usize = 2_180;
const RANK_END: usize = VOCABULARY.div_ceil(64) * 10;
const WORD_END: usize = RANK_END + 4 * EXTRA + 2 * WORDS * 3 / 4;
const PAIR_END: usize = WORD_END + index_bytes(WORDS, PAIRS) + 2 * PAIRS * 3 / 4;
#[cfg(any(not(feature = "australian"), feature = "australian-mates"))]
const MODEL: &[u8; PAIR_END + index_bytes(PAIRS, TRIPLES) + TRIPLES * 3 / 4] =
    include_bytes!("../../models/english_context.bin");
#[cfg(all(feature = "australian", not(feature = "australian-mates")))]
const MODEL: &[u8; PAIR_END + index_bytes(PAIRS, TRIPLES) + TRIPLES * 3 / 4] =
    include_bytes!("../../models/au_context.bin");

type Id = u16;
const UNKNOWN: Id = Id::MAX;

#[derive(Clone, Copy)]
struct Word {
    id: Id,
    cost: i32,
    backoff: i32,
}

// One bit per spelling-index entry indicates a shared word. Its rank among
// the set bits is the context ID. Only the extra words store full hashes.
fn word_id(key: [u8; 4]) -> Option<usize> {
    if let Some(i) = search_fingerprint(key) {
        let block = &MODEL[(i / 64) * 10..];
        let rank = u16::from_le_bytes([block[0], block[1]]);
        let mask = u64::from_le_bytes(block[2..10].try_into().unwrap());
        let bit = 1u64 << (i % 64);
        return (mask & bit != 0).then(|| rank as usize + (mask & (bit - 1)).count_ones() as usize);
    }
    let extra = MODEL[RANK_END..RANK_END + 4 * EXTRA].as_chunks::<4>().0;
    extra.binary_search(&key).ok().map(|i| WORDS - EXTRA + i)
}

// Each score has a nibble in the first plane and two high bits in the
// second. Look up either a cost or a backoff without expanding the table.
fn score(data: &[u8], i: usize) -> i32 {
    let low = (data[i / 2] >> (4 * (i % 2))) & 15;
    let high = (data[data.len() / 3 * 2 + i / 4] >> (2 * (i % 4))) & 3;
    i32::from(low | (high << 4))
}

fn lookup(word: &str) -> Word {
    let scores = &MODEL[RANK_END + 4 * EXTRA..WORD_END];
    match word_id(fingerprint(word)) {
        Some(i) => Word {
            id: i as Id,
            cost: 32 + score(scores, i),
            backoff: score(scores, WORDS + i),
        },
        None => Word {
            id: UNKNOWN,
            cost: 96,
            backoff: 0,
        },
    }
}

fn pair(a: Id, b: Id) -> Option<usize> {
    if a == UNKNOWN || b == UNKNOWN {
        return None;
    }
    let pairs = &MODEL[WORD_END..WORD_END + index_bytes(WORDS, PAIRS)];
    search_bucket(pairs, WORDS, PAIRS, a as usize, b.to_be_bytes())
}

// A score is -16 log10(P). Back off to a shorter history when a sequence
// was pruned, including the history's signed ARPA backoff penalty.
fn cost(history: &[Word], next: Word) -> i32 {
    let Some(last) = history.last() else {
        return next.cost;
    };
    let scores = &MODEL[WORD_END + index_bytes(WORDS, PAIRS)..PAIR_END];
    let fallback = pair(last.id, next.id).map_or(next.cost + last.backoff, |i| score(scores, i));
    if history.len() < 2 {
        return fallback;
    }
    let Some(prefix) = pair(history[history.len() - 2].id, last.id) else {
        return fallback;
    };
    let (triples, costs) = MODEL[PAIR_END..].split_at(index_bytes(PAIRS, TRIPLES));
    match search_bucket(triples, PAIRS, TRIPLES, prefix, next.id.to_be_bytes()) {
        Some(i) => score(costs, i),
        None => fallback + score(scores, PAIRS + prefix),
    }
}

pub(super) fn phrase_cost(text: &str) -> i32 {
    let words: Vec<_> = text.split_whitespace().map(lookup).collect();
    words
        .iter()
        .enumerate()
        .map(|(i, &word)| cost(&words[..i], word))
        .sum()
}

pub(super) fn contains(word: &str) -> bool {
    word_id(fingerprint(word)).is_some()
}

pub(super) fn supports_spelling(before: &str, after: &str) -> bool {
    !contains(before) && contains(after)
}

pub(super) fn supports_split(before: &str, first: &str, second: &str) -> bool {
    let [a, b] = [first, second].map(lookup);
    // Two rare words can be a misheard name. Require the product of the
    // two unigram probabilities to be at least 10^-8.
    a.id != UNKNOWN
        && b.id != UNKNOWN
        && a.cost + b.cost <= 128
        && word_id(fingerprint(before)).is_none()
}

pub(super) fn prefers(before: &str, after: &str, hints: &[String], gap: f32) -> bool {
    if gap > 2.0 || before == after {
        return false;
    }
    let old: Vec<_> = before.split_whitespace().collect();
    let new: Vec<_> = after.split_whitespace().collect();
    if old.len() < 2 || old.len() != new.len() {
        return false;
    }
    let Some(i) = old.iter().zip(&new).position(|(x, y)| x != y) else {
        return false;
    };
    let protected = |word: &str| {
        super::refine::negation(word) || hints.iter().any(|h| h.eq_ignore_ascii_case(word))
    };
    if old[i + 1..] != new[i + 1..]
        || protected(old[i])
        || protected(new[i])
        || super::refine::conversational(old[i])
    {
        return false;
    }
    // Only this word and the following two predictions can change. Don't
    // penalize long phrases, or replace a name absent from the compact model.
    let start = i.saturating_sub(2);
    let end = (i + 3).min(old.len());
    let mut window: Vec<_> = old[start..end].iter().map(|w| lookup(w)).collect();
    let pos = i - start;
    let original = window[pos];
    let replacement = lookup(new[i]);
    if original.id == UNKNOWN || replacement.id == UNKNOWN {
        return false;
    }
    let score = |words: &[Word]| -> i32 {
        (pos..words.len())
            .map(|k| cost(&words[..k], words[k]))
            .sum()
    };
    let baseline = score(&window);
    window[pos] = replacement;
    // Require strong context, discounting the advantage of a common word.
    // The acoustic gap is in natural log units. A wider gap requires a
    // proportionally larger language-model margin. Recovering a suffix
    // across frames can leave a blank ahead on one frame. Even then a
    // change still needs support from the surrounding words.
    let gain = baseline - score(&window) - (original.cost - replacement.cost).max(0) / 2;
    gain as f32 > 16.0 + 24.0 * gap.max(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_and_extra_words_keep_scores_and_backoffs() {
        let [i, dont, know] = ["i", "don't", "know"].map(lookup);
        assert_eq!(cost(&[], dont), 54);
        assert_eq!(cost(&[i], dont), 32);
        assert_eq!(cost(&[i, dont], know), 9);
        let [to, be, or] = ["to", "be", "or"].map(lookup);
        assert_eq!(cost(&[to, be], or), 43 + 3 + 2);
        // A spelling entry can still be unknown to the language model.
        assert!(search_fingerprint(fingerprint("linux")).is_some());
        assert_eq!(lookup("linux").id, UNKNOWN);
        assert_eq!(cost(&[to, be], lookup("linux")), 96 + 3 + 2);
    }

    #[test]
    fn context_needs_one_close_word_and_respects_hints() {
        let a = "i want two see";
        let b = "i want to see";
        assert!(prefers(a, b, &[], 0.4));
        assert!(!prefers(b, a, &[], 0.4));
        assert!(!prefers(a, b, &[], 2.1));
        assert!(!prefers(a, b, &["TWO".into()], 0.4));
        assert!(!prefers(a, "i want to go", &[], 0.1));
        assert!(!prefers(a, "i want to", &[], 0.1));
        assert!(!prefers("i want quux see", b, &[], 0.1));
        assert!(!prefers("two", "to", &[], 0.1));
        assert!(!prefers("i do not know", "i do now know", &[], 0.0));
    }
}
