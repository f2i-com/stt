//! Per-engine target speaker processing at 16 kHz. Ambient noise suppression
//! still runs inside the recognizer, after speaker selection.
#[cfg(feature = "speaker-separation")]
use crate::conformer::separate;
use crate::{conformer, speaker::SpeakerProfile, Conformer, Transcript, SAMPLE_RATE};
use std::borrow::Cow;
use std::ops::Range;

/// Only acoustic summaries of likely solo speech survive between live turns.
/// Files use a temporary instance so unrelated recordings never share a voice.
#[derive(Default)]
pub(super) struct Automatic {
    #[cfg(feature = "speaker-separation")]
    history: std::collections::VecDeque<Observation>,
    #[cfg(feature = "speaker-separation")]
    turn: u64,
}

#[cfg(feature = "speaker-separation")]
struct Observation {
    turn: u64,
    profile: SpeakerProfile,
    print: separate::VoicePrint,
    reference: separate::Embedding,
    seconds: f32,
    clear: bool,
}

#[cfg(feature = "speaker-separation")]
impl Observation {
    const CLEAR_MATCH: f32 = 2.5;

    fn print_similarity(&self, other: &Self) -> f32 {
        self.print.iter().zip(other.print).map(|(x, y)| x * y).sum()
    }

    // The separator already computes a spectral embedding for each
    // reference. It helps distinguish voices with similar pitch or timbre.
    fn similarity(&self, other: &Self) -> f32 {
        let cosine = self.print_similarity(other);
        let spectral = separate::similarity(&self.reference, &other.reference);
        cosine + 2. * (self.profile.similarity(&other.profile) + spectral)
    }

    // A borderline solo window needs a stronger match to corroborate
    // a clear observation. It cannot initiate a selection on its own.
    fn threshold(&self) -> f32 {
        if self.clear {
            Self::CLEAR_MATCH
        } else {
            2.8
        }
    }
}

#[cfg(feature = "speaker-separation")]
impl Automatic {
    const SOLO: Range<f32> = 0.0..0.8;

    fn observe(&mut self, samples: &[f32]) {
        self.observe_windows(samples, 3, Self::SOLO);
    }

    fn observe_windows(&mut self, samples: &[f32], seconds: usize, overlap: Range<f32>) {
        const RATE: usize = SAMPLE_RATE as usize;
        const LIMIT: usize = 32;
        // Spread analysis over long files. Do not split a short phrase or
        // count overlapping windows twice as evidence for the same voice.
        let step = samples.len().div_ceil(LIMIT * 2 * RATE).max(1);
        let mut number = 0;
        let mut previous = None;
        for range in turns(samples) {
            let turn = &samples[range.clone()];
            if turn.len() < RATE {
                continue;
            }
            // Short hesitations can split the recognition windows. Require
            // another quarter second beyond the retained room tone before
            // counting two such windows as separate appearances.
            if previous.is_none_or(|end| range.start.saturating_sub(end) >= RATE / 4) {
                self.turn = self.turn.wrapping_add(1);
            }
            previous = Some(range.end);
            let windows = ((turn.len() + RATE * seconds / 2) / (seconds * RATE)).max(1);
            // A quiet stretch within a long overlap can sound like a
            // return by one speaker. Only accept a whole unsplit turn
            // as confirmation, never a window from the mixture itself.
            if overlap.start >= Self::SOLO.end && windows > 1 {
                continue;
            }
            for slice in turn.chunks(turn.len().div_ceil(windows)) {
                number += 1;
                if (number - 1) % step != 0 {
                    continue;
                }
                let Ok(profile) = SpeakerProfile::enroll(slice) else {
                    continue;
                };
                let Some((reference, print, clear)) =
                    separate::Analysis::new(slice).window_reference(&overlap)
                else {
                    continue;
                };
                if self.history.len() == LIMIT {
                    self.history.pop_front();
                }
                self.history.push_back(Observation {
                    turn: self.turn,
                    clear,
                    profile,
                    print,
                    reference,
                    seconds: slice.len() as f32 / RATE as f32,
                });
            }
        }
    }

    // A similar voice or a borderline solo window can be missed by the
    // initial vote. Look for a contrasting example only after the winner
    // is settled, without changing the votes.
    fn secondary_reference(&self, winner: &Observation) -> Option<&Observation> {
        let score = |candidate: &Observation| {
            let closest = self
                .history
                .iter()
                .filter(|x| x.turn != candidate.turn)
                .map(|x| candidate.similarity(x))
                .fold(0.0_f32, f32::max);
            0.5 * (closest + winner.similarity(candidate))
        };
        let (rival, support) = self
            .history
            .iter()
            .filter(|x| x.turn != winner.turn)
            .map(|x| (x, score(x)))
            .min_by(|a, b| a.1.total_cmp(&b.1))?;
        // Require independent corroboration of the winner that is
        // stronger than the proposed rival's support.
        self.history
            .iter()
            .any(|x| {
                if x.turn == winner.turn || x.turn == rival.turn {
                    return false;
                }
                let agreement = winner.similarity(x);
                // With one clear observation per turn, the voice print can
                // resolve a narrow lead if it favors the same pair over both
                // alternatives. Longer histories need the usual margin.
                agreement > support.max(2.65)
                    && (agreement > support + 0.25
                        || self.history.len() == 3
                            && rival.clear
                            && x.clear
                            && winner.print_similarity(x)
                                > rival
                                    .print_similarity(winner)
                                    .max(rival.print_similarity(x))
                                    + 0.08)
            })
            .then_some(rival)
    }

    fn primary(&self) -> Option<Voice> {
        self.recurring_voice(false).or_else(|| self.overlap_pair())
    }

    fn observe_and_select(&mut self, samples: &[f32]) -> Option<Voice> {
        let fresh = self.turn == 0;
        self.observe(samples);
        let selected = self.primary();
        if selected.is_some() || !fresh || self.turn < 3 {
            return selected;
        }
        // A long window can obscure shorter solo turns. On an inconclusive
        // recording with several turns, retry near the verifier's training
        // duration. Keep these observations out of the persistent history.
        let mut retry = Automatic::default();
        retry.observe_windows(samples, 2, Self::SOLO);
        retry.recurring_voice(true).or_else(|| {
            // Two clear turns, a possible return and a separate overlap.
            // Use the original window length so turn numbers line up.
            if self.turn < 4 || self.history.len() != 2 {
                return None;
            }
            let mut check = Automatic::default();
            check.observe_windows(samples, 3, Self::SOLO.end..0.98);
            self.confirm_return(&check)
        })
    }

    // An echo or brief interruption can make a repeat sound like overlap.
    // A strong match in a separate turn may confirm a clear voice, but
    // never mix the uncertain audio into either speaker's reference.
    fn confirm_return(&self, check: &Self) -> Option<Voice> {
        let (a, b) = (self.history.front()?, self.history.get(1)?);
        if !a.clear
            || !b.clear
            || a.turn == b.turn
            || a.similarity(b).max(b.similarity(a)) >= Observation::CLEAR_MATCH
        {
            return None;
        }
        let mut choice: Option<(&Observation, &Observation)> = None;
        for x in &check.history {
            if x.turn == a.turn || x.turn == b.turn || x.seconds < 2. {
                continue;
            }
            for (target, rival) in [(a, b), (b, a)] {
                let score = target.similarity(x).min(x.similarity(target));
                if score >= 3.25
                    && score > rival.similarity(x).max(x.similarity(rival)) + 0.6
                    && target.print_similarity(x) >= 0.65
                {
                    if choice.is_some_and(|(v, _)| v.turn != target.turn) {
                        return None;
                    }
                    choice = Some((target, rival));
                }
            }
        }
        let (target, rival) = choice?;
        Some(Voice {
            profile: target.profile.clone(),
            reference: target.reference,
            background: Some(rival.reference),
            print: Some(target.print),
            overlap_only: true,
        })
    }

    // A single strongly matching pair of clear turns can guide separation
    // when duration votes are inconclusive. Never use it to reject solo speech.
    fn overlap_pair(&self) -> Option<Voice> {
        if self.history.len() < 3 {
            return None;
        }
        let mut best = None;
        let mut score = 0.;
        for (i, a) in self.history.iter().enumerate() {
            if !a.clear {
                continue;
            }
            for b in self.history.iter().skip(i + 1) {
                if a.turn == b.turn || !b.clear {
                    continue;
                }
                // The profile score depends on how much speech the other
                // sample contains. Require a match in both directions.
                let value = a.similarity(b).min(b.similarity(a));
                if value > score {
                    score = value;
                    best = Some((a, b));
                }
            }
        }
        let (a, b) = best?;
        if score < 2.8 || a.seconds + b.seconds < 3. {
            return None;
        }
        let others = || {
            self.history
                .iter()
                .filter(|x| x.turn != a.turn && x.turn != b.turn)
        };
        let rival = others().min_by(|x, y| {
            (x.similarity(a) + x.similarity(b)).total_cmp(&(y.similarity(a) + y.similarity(b)))
        })?;
        // Abstain if another pair of independent turns has comparable support.
        let bound = (score - 0.4).max(Observation::CLEAR_MATCH);
        for x in others() {
            if others().any(|y| x.turn != y.turn && x.similarity(y) >= bound) {
                return None;
            }
        }
        let print: separate::VoicePrint = std::array::from_fn(|i| a.print[i] + b.print[i]);
        let norm = print.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-8);
        Some(Voice {
            profile: a.profile.clone(),
            reference: std::array::from_fn(|i| (a.reference[i] + b.reference[i]) * 0.5),
            background: rival
                .clear
                .then_some(rival)
                .or_else(|| self.secondary_reference(a).filter(|r| r.turn != b.turn))
                .map(|r| r.reference),
            print: Some(print.map(|x| x / norm)),
            overlap_only: true,
        })
    }

    // Find a recurring voice by duration, independent of order and gain.
    // A single excerpt or a close contest is insufficient to infer intent.
    fn recurring_voice(&self, retry: bool) -> Option<Voice> {
        if self.history.len() < 2 {
            return None;
        }
        // Give a single uninterrupted turn at most three seconds of votes.
        // Count the accepted windows of that turn together.
        let votes: Vec<_> = self
            .history
            .iter()
            .map(|a| {
                let duration = self
                    .history
                    .iter()
                    .filter(|b| a.turn == b.turn)
                    .map(|b| b.seconds)
                    .sum::<f32>();
                a.seconds * (3. / duration).min(1.)
            })
            .collect();
        let total: f32 = votes.iter().sum();
        // A count alone treats marginal matches as strong ones. Rank by
        // continuous agreement and keep duration as a separate safeguard.
        #[derive(Default)]
        struct Support {
            seconds: f32,
            rank: f32,
            closest: f32,
        }
        let support: Vec<_> = self
            .history
            .iter()
            .map(|a| {
                let mut evidence = Support::default();
                for (b, vote) in self.history.iter().zip(&votes) {
                    let score = a.similarity(b);
                    if a.turn != b.turn {
                        evidence.closest = evidence.closest.max(score);
                    }
                    if score >= b.threshold() {
                        evidence.seconds += vote;
                    }
                    evidence.rank += vote * (score - 1.8).clamp(0., 1.8);
                }
                evidence
            })
            .collect();
        let (winner, best) = self
            .history
            .iter()
            .zip(&support)
            .filter(|(a, _)| a.clear)
            .max_by(|a, b| a.1.rank.total_cmp(&b.1.rank))?;
        // Prefer a clear, distinct voice with little corroboration across
        // other turns. The separator checks it against the current mixture.
        let rival = self
            .history
            .iter()
            .zip(&support)
            .filter(|(a, score)| {
                let similarity = winner.similarity(a);
                a.clear
                    && a.turn != winner.turn
                    && score.closest < 3.2
                    && (similarity < Observation::CLEAR_MATCH
                        || (score.rank < 0.85 * best.rank && similarity < 3.1))
            })
            .min_by(|a, b| a.1.closest.total_cmp(&b.1.closest));
        // Two matching clear turns can tie in rank. Treat them as
        // corroboration if the rival is far from every other turn.
        let distinct = rival.is_some_and(|(_, score)| score.closest < 1.5);
        let rival = rival.map(|(a, _)| a);
        // When only two distinct turns are available, require a stronger
        // match. A third turn can provide a contrasting example.
        let several = self
            .history
            .iter()
            .any(|a| a.turn != self.history[0].turn && a.turn != self.history.back().unwrap().turn);
        let background = rival.or_else(|| self.secondary_reference(winner));
        if retry {
            // A shorter window is less reliable on its own. Require an
            // independent clear turn that matches the winner in both
            // directions and has a clear margin over the competing voice.
            let rival = background?;
            let confirmed = self.history.iter().any(|x| {
                if !x.clear || x.turn == winner.turn || x.turn == rival.turn {
                    return false;
                }
                let agreement = x.similarity(winner).min(winner.similarity(x));
                agreement >= 2.8
                    && agreement > rival.similarity(winner).max(rival.similarity(x)) + 0.4
            });
            if !confirmed {
                return None;
            }
        }
        let mut repeated = false;
        let mut reference = [0.; 96];
        let mut print = [0.; 64];
        let mut weight = 0.;
        let mut seconds = 0.;
        for ((other, score), vote) in self.history.iter().zip(&support).zip(votes) {
            let similarity = winner.similarity(other);
            let competing = rival.is_some_and(|r| r.turn == other.turn);
            let supported =
                distinct && !competing && other.clear && similarity >= Observation::CLEAR_MATCH;
            let contested = (score.rank >= 0.95 * best.rank && similarity < 2.75)
                || (score.seconds >= 0.8 * best.seconds && similarity < other.threshold());
            if contested && !supported {
                return None;
            }
            // Never use any part of the rival's turn to establish recurrence
            // or to build the foreground reference.
            if similarity < other.threshold() || competing {
                continue;
            }
            seconds += vote;
            if !supported && score.rank < 0.85 * best.rank && other.turn != winner.turn {
                // A short match may have little support of its own. It can
                // confirm a return when it matches this voice much better
                // than the rival, without changing the acoustic reference.
                repeated |= rival.is_some_and(|r| similarity > r.similarity(other) + 1.);
                continue;
            }
            repeated |= other.turn != winner.turn && (several || similarity >= 3.);
            // A tentative rival may have matched enough to contribute
            // to the original votes. Keep its entire turn out of the
            // foreground embedding and voice print used for separation.
            if background.is_some_and(|r| r.turn == other.turn) {
                continue;
            }
            let vote = vote * (similarity - 2.4).clamp(0., 1.);
            weight += vote;
            for (v, x) in reference.iter_mut().zip(other.reference) {
                *v += vote * x;
            }
            for (v, x) in print.iter_mut().zip(other.print) {
                *v += vote * x;
            }
        }
        if !repeated || seconds < 3. || seconds < 0.55 * total {
            return None;
        }
        let norm = print.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-8);
        Some(Voice {
            profile: winner.profile.clone(),
            reference: reference.map(|v| v / weight),
            background: background.map(|r| r.reference),
            print: Some(print.map(|x| x / norm)),
            overlap_only: retry,
        })
    }
}

pub(super) fn dictate(
    model: &Conformer,
    samples: &[f32],
    hints: &[String],
    manual: Option<&Voice>,
    automatic: Option<&mut Automatic>,
) -> Transcript {
    #[cfg(not(feature = "speaker-separation"))]
    let _ = automatic;
    #[cfg(feature = "speaker-separation")]
    if let Some(history) = automatic {
        if let Some(voice) = history.observe_and_select(samples) {
            return voice.transcribe_mode(model, samples, hints, true);
        }
    }
    match manual {
        Some(voice) => voice.transcribe(model, samples, hints),
        None => model.transcribe_with_hints(samples, hints),
    }
}

pub(super) struct Voice {
    profile: SpeakerProfile,
    #[cfg(feature = "speaker-separation")]
    reference: separate::Embedding,
    // Transient automatic evidence only. Never exported with a profile.
    #[cfg(feature = "speaker-separation")]
    background: Option<separate::Embedding>,
    #[cfg(feature = "speaker-separation")]
    print: Option<separate::VoicePrint>,
    #[cfg(feature = "speaker-separation")]
    overlap_only: bool,
}

impl Voice {
    pub fn enroll(samples: &[f32]) -> Result<Self, String> {
        let samples = &samples[..samples.len().min(30 * SAMPLE_RATE as usize)];
        let profile = SpeakerProfile::enroll(samples)?;
        #[cfg(feature = "speaker-separation")]
        let (reference, print) = separate::reference(samples);
        Ok(Self {
            profile,
            #[cfg(feature = "speaker-separation")]
            reference,
            #[cfg(feature = "speaker-separation")]
            background: None,
            #[cfg(feature = "speaker-separation")]
            print: Some(print),
            #[cfg(feature = "speaker-separation")]
            overlap_only: false,
        })
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let bytes = self.profile.to_bytes();
        #[cfg(not(feature = "speaker-separation"))]
        return bytes;
        #[cfg(feature = "speaker-separation")]
        {
            let mut bytes = bytes;
            bytes.extend_from_slice(match (self.print.is_some(), self.overlap_only) {
                (false, _) => b"TSM1",
                (true, false) => b"TSM2",
                (true, true) => b"TSO2",
            });
            for v in self
                .reference
                .iter()
                .chain(self.print.as_slice().iter().flatten())
            {
                bytes.extend_from_slice(&v.to_le_bytes());
            }
            bytes
        }
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        #[cfg(feature = "speaker-separation")]
        let (bytes, reference, print, overlap_only) = {
            const INVALID: &str = "invalid speaker separation profile";
            let (data, tail) = bytes
                .split_at_checked(crate::speaker::PROFILE_BYTES)
                .ok_or(INVALID)?;
            let (tag, values) = tail.split_at_checked(4).ok_or(INVALID)?;
            let (v, extra) = values
                .split_at_checked(std::mem::size_of::<separate::Embedding>())
                .ok_or(INVALID)?;
            fn read<const N: usize>(bytes: &[u8]) -> [f32; N] {
                std::array::from_fn(|i| {
                    f32::from_le_bytes(bytes[4 * i..4 * i + 4].try_into().unwrap())
                })
            }
            let v: separate::Embedding = read(v);
            if !v.iter().all(|x| x.abs() < 32.) || v.iter().all(|&x| x == 0.) {
                return Err(INVALID.into());
            }
            let print = match tag {
                b"TSM1" if extra.is_empty() => None,
                b"TSM2" | b"TSO2" if extra.len() == std::mem::size_of::<separate::VoicePrint>() => {
                    let print: separate::VoicePrint = read(extra);
                    if !(0.99..=1.01).contains(&print.iter().map(|v| v * v).sum::<f32>()) {
                        return Err(INVALID.into());
                    }
                    Some(print)
                }
                _ => return Err(INVALID.into()),
            };
            (data, v, print, tag == b"TSO2")
        };
        Ok(Self {
            profile: SpeakerProfile::from_bytes(bytes)?,
            #[cfg(feature = "speaker-separation")]
            reference,
            #[cfg(feature = "speaker-separation")]
            background: None,
            #[cfg(feature = "speaker-separation")]
            print,
            #[cfg(feature = "speaker-separation")]
            overlap_only,
        })
    }

    pub fn set_overlap_only(&mut self, enabled: bool) -> Result<(), String> {
        #[cfg(feature = "speaker-separation")]
        if self.print.is_some() {
            self.overlap_only = enabled;
            return Ok(());
        }
        if enabled {
            return Err(
                "overlap-only mode requires a new enrollment with speaker separation enabled"
                    .into(),
            );
        }
        Ok(())
    }

    pub fn matches(&self, samples: &[f32]) -> bool {
        self.profile.matches(samples)
    }

    fn select_mode<'a>(&self, samples: &'a [f32], automatic: bool) -> Option<Cow<'a, [f32]>> {
        #[cfg(feature = "speaker-separation")]
        if samples.len() >= SAMPLE_RATE as usize * 3 / 4 {
            let analysis = separate::Analysis::new(samples);
            if let Some(print) = &self.print {
                let (similarity, overlap) = analysis.verify(print);
                // A brief turn has fewer frames to distinguish a voice
                // change or room echo from two people speaking at once.
                let min_overlap = if samples.len() < SAMPLE_RATE as usize * 3 / 2 {
                    0.99
                } else {
                    0.98
                };
                let marginal = automatic && overlap < min_overlap;
                if marginal
                    && !(overlap >= 0.90
                        && self.background.is_some()
                        && analysis.persistent_overlap())
                {
                    // Keep uncertain solo speech. Reject a strong combined
                    // mismatch only if the acoustic profile was measurable.
                    if !self.overlap_only && overlap < 0.5 && similarity < 0.65 {
                        let score = self.profile.score(samples);
                        let combined = similarity + 2. * score;
                        // The selector also uses spectral evidence. Check it
                        // before dropping a solo turn that could still match
                        // the selected voice despite a change in pitch.
                        if score > 0.
                            && combined < 1.25
                            && combined + 2. * analysis.spectral_similarity(&self.reference)
                                < Observation::CLEAR_MATCH
                        {
                            return None;
                        }
                    }
                    return Some(Cow::Borrowed(samples));
                }
                // In overlap-only mode, prefer missing a quiet second voice
                // to changing the audio of a single speaker.
                if self.overlap_only && overlap < 0.98 {
                    return Some(Cow::Borrowed(samples));
                }
                // The automatic and overlap-only paths have already
                // returned for solo speech. Only manual dictation uses
                // the extra check on the enrolled voice.
                if overlap < 0.80 {
                    return self
                        .profile
                        .matches_solo(samples, similarity)
                        .then_some(Cow::Borrowed(samples));
                }
                // A second voice weakens the apparent match even when the
                // target is present. Check its share in the mixture instead.
                let target = analysis.estimate(&self.reference);
                // Local overlap alone can be a false alarm. Require both
                // voices to have substantial energy before changing the audio.
                // When only short windows confirm overlap, a partial
                // interruption can make the weaker voice seem louder.
                // Require each estimated share to be at least half the other.
                let min_share = if marginal { 1. / 3. } else { 0.30 };
                if (marginal || automatic && self.overlap_only)
                    && !(min_share..=1. - min_share).contains(&target.share)
                {
                    return Some(Cow::Borrowed(samples));
                }
                if target.share < 0.12 {
                    return None;
                }
                // In manual mode a tentative overlap can be a false alarm
                // on the enrolled speaker. Don't remove most of a matching
                // voice unless there is strong evidence of a second one.
                let solo_match = || similarity + 2. * self.profile.score(samples) >= 1.43;
                if target.share > 0.83
                    || (!automatic && overlap < 0.98 && target.share < 0.40 && solo_match())
                {
                    return Some(Cow::Borrowed(samples));
                }
                return Some(Cow::Owned(
                    target.isolate(self.background.as_ref(), overlap >= min_overlap),
                ));
            }
            // Older profiles have no verifier embedding.
            let score = self.profile.score(samples);
            let target = analysis.estimate(&self.reference);
            // The estimated target share can be low for an overlapping
            // voice. Use the profile to break ties on clean solo speech.
            if target.share < 0.22 && score < 0.50 {
                return None;
            }
            if target.share > 0.80 || (score > 0.56 && target.similarity > 0.8) {
                return Some(Cow::Borrowed(samples));
            }
            return Some(Cow::Owned(target.isolate(None, false)));
        }
        #[cfg(feature = "speaker-separation")]
        if self.overlap_only {
            return Some(Cow::Borrowed(samples));
        }
        (automatic || self.matches(samples)).then_some(Cow::Borrowed(samples))
    }

    #[cfg(all(test, feature = "speaker-separation"))]
    fn select<'a>(&self, samples: &'a [f32]) -> Option<Cow<'a, [f32]>> {
        self.select_mode(samples, false)
    }

    pub fn transcribe(&self, model: &Conformer, samples: &[f32], hints: &[String]) -> Transcript {
        self.transcribe_mode(model, samples, hints, false)
    }

    fn passes(&self, samples: &[f32], automatic: bool) -> Vec<Range<usize>> {
        let usual = conformer::pass_ranges(samples);
        #[cfg(not(feature = "speaker-separation"))]
        let _ = automatic;
        #[cfg(feature = "speaker-separation")]
        if automatic && self.background.is_some() && usual.len() > 2 {
            let Some(print) = &self.print else {
                return usual;
            };
            let shorter = conformer::split_passes(samples, true);
            if shorter.len() >= usual.len() {
                return usual;
            }
            // Ignore cuts in the 200 ms of room tone retained by turns().
            // Verify overlap only when a whole turn can be kept together.
            let pad = SAMPLE_RATE as usize / 5;
            for turn in turns(samples) {
                let splits = |passes: &[Range<usize>]| {
                    let i = passes.partition_point(|p| p.end <= turn.start + pad);
                    passes.get(i).is_some_and(|p| p.end + pad < turn.end)
                };
                if !splits(&usual) || splits(&shorter) {
                    continue;
                }
                let (_, overlap) = separate::Analysis::new(&samples[turn]).verify(print);
                if overlap >= 0.99 {
                    return shorter;
                }
            }
        }
        usual
    }

    fn transcribe_mode(
        &self,
        model: &Conformer,
        samples: &[f32],
        hints: &[String],
        automatic: bool,
    ) -> Transcript {
        let mut out = Transcript {
            text: String::new(),
            words: Vec::new(),
            confidence: 0.,
            duration: samples.len() as f64 / SAMPLE_RATE as f64,
        };
        for pass in self.passes(samples, automatic) {
            let regions = turns(&samples[pass.clone()]);
            let mut accepted = Vec::new();
            for region in &regions {
                let start = pass.start + region.start;
                if let Some(audio) =
                    self.select_mode(&samples[start..pass.start + region.end], automatic)
                {
                    accepted.push((start, audio));
                }
            }
            // Keep the recognizer's normal acoustic context, CTC alignment
            // and timing whenever all turns are unmodified target speech.
            if !accepted.is_empty()
                && accepted.len() == regions.len()
                && accepted.iter().all(|(_, a)| matches!(a, Cow::Borrowed(_)))
            {
                accepted.clear();
                accepted.push((pass.start, Cow::Borrowed(&samples[pass])));
            }
            for (start, mut audio) in accepted {
                // Only masked audio can contain separation residuals. The
                // same protection applies to automatic and enrolled voices.
                let tr = if let Cow::Owned(masked) = &mut audio {
                    limit_residual_level(masked);
                    let source = if automatic {
                        conformer::PassAudio::Automatic
                    } else {
                        conformer::PassAudio::Enrolled
                    };
                    model.transcribe_pass(masked, hints, source)
                } else {
                    model.transcribe_with_hints(&audio, hints)
                };
                if tr.text.is_empty() {
                    continue;
                }
                if !out.text.is_empty() {
                    out.text.push(' ');
                }
                out.text.push_str(&tr.text);
                let offset = start as f64 / SAMPLE_RATE as f64;
                out.words.extend(tr.words.into_iter().map(|mut word| {
                    word.start += offset;
                    word.end += offset;
                    word
                }));
            }
        }
        if !out.words.is_empty() {
            out.confidence =
                out.words.iter().map(|w| w.confidence).sum::<f64>() / out.words.len() as f64;
        }
        out
    }
}

// Speaker masks can leave a quiet copy of the other speaker. The
// recogniser normalises each mel band, so even a faint residue can become
// prominent. Limit the separated signal before the log-mel floor is
// applied. One gain for the whole turn keeps syllable levels in proportion.
fn limit_residual_level(audio: &mut [f32]) {
    const MAX_RMS: f32 = 0.006;
    let energy = audio.iter().map(|s| s * s).sum::<f32>();
    let limit = MAX_RMS * MAX_RMS * audio.len() as f32;
    if energy > limit {
        let gain = (limit / energy).sqrt();
        for s in audio {
            *s *= gain;
        }
    }
}

// A recording may contain multiple turns. Check them independently across
// pauses, keeping up to 200 ms of room tone and using the original timeline.
fn turns(samples: &[f32]) -> Vec<Range<usize>> {
    const HOP: usize = 160;
    let levels: Vec<_> = samples
        .chunks(HOP)
        .map(|frame| {
            let mean = frame.iter().sum::<f32>() / frame.len() as f32;
            frame.iter().map(|x| (x - mean).powi(2)).sum::<f32>()
        })
        .collect();
    // A long muted interval can separate recordings at very different levels.
    // Reset the reference level across these gaps before trimming room tone.
    let mut gaps = Vec::new();
    let mut quiet = 0;
    for (i, &level) in levels.iter().enumerate() {
        if level <= HOP as f32 * 1e-9 {
            quiet += 1;
        } else {
            if quiet >= 45 {
                gaps.push(i - quiet / 2);
            }
            quiet = 0;
        }
    }
    gaps.push(levels.len());
    let mut ranges = Vec::new();
    let mut begin = 0;
    for end in gaps {
        let section = &levels[begin..end];
        // Ignore an isolated click when estimating the loudest speech.
        let peak = section
            .windows(3)
            .map(|w| w[0].min(w[1]).min(w[2]))
            .fold(0., f32::max);
        let floor = peak * 0.00025;
        let mut start = None;
        let mut last = begin;
        for (index, &power) in section.iter().enumerate() {
            let i = begin + index;
            if power <= floor {
                continue;
            }
            if let Some(first) = start {
                if i > last + 45 {
                    ranges.push(first..(last + 21) * HOP);
                    start = None;
                }
            }
            start.get_or_insert(i.saturating_sub(20).max(begin) * HOP);
            last = i;
        }
        if let Some(first) = start {
            ranges.push(first..samples.len().min((last + 21).min(end) * HOP));
        }
        begin = end;
    }
    ranges
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{decode_wav, STT};

    fn clips() -> [Vec<f32>; 3] {
        [
            include_bytes!("../tests/data/henry.wav").as_slice(),
            include_bytes!("../tests/data/fellow.wav"),
            include_bytes!("../tests/data/beauty.wav"),
        ]
        .map(|wav| decode_wav(wav).unwrap().samples)
    }

    #[cfg(feature = "speaker-separation")]
    #[test]
    fn separated_level_limit_preserves_dynamics_and_never_amplifies() {
        let mut loud = [0.4, -0.2, 0., 0.1];
        limit_residual_level(&mut loud);
        let rms = (loud.iter().map(|s| s * s).sum::<f32>() / 4.).sqrt();
        assert!((rms - 0.006).abs() < 1e-7);
        assert_eq!(loud[0], -2. * loud[1]);
        assert_eq!(loud[1], -2. * loud[3]);
        assert_eq!(loud[2], 0.);
        let mut quiet = [0., 0.001, -0.0005];
        let input = quiet;
        limit_residual_level(&mut quiet);
        assert_eq!(quiet, input);
        limit_residual_level(&mut []);
    }

    #[cfg(feature = "speaker-separation")]
    #[test]
    fn automatic_needs_repeated_clear_evidence() {
        let [reference, target, other] = clips();
        let mut uninterrupted = Automatic::default();
        uninterrupted.observe(&reference[4000..42000].repeat(3));
        assert!(uninterrupted.history.len() > 1);
        assert!(uninterrupted.primary().is_none());
        let mut history = Automatic::default();
        history.observe(&other);
        history.observe(&reference);
        assert!(history.primary().is_none());
        history.observe(&reference);
        history.observe(&target);
        let voice = history.primary().expect("recurring reader");
        assert!(voice.background.is_some());
        assert!(voice.select_mode(&other, true).is_none());
        for audio in [&reference, &target] {
            assert!(matches!(
                voice.select_mode(audio, true),
                Some(Cow::Borrowed(_))
            ));
        }
    }

    #[cfg(feature = "speaker-separation")]
    #[test]
    fn brief_hesitation_does_not_establish_recurrence() {
        let [reference, _, _] = clips();
        let speech = &reference[4000..42000];
        let mut file = speech.to_vec();
        file.resize(file.len() + 8000, 0.);
        file.extend_from_slice(speech);
        assert_eq!(turns(&file).len(), 2);
        let mut history = Automatic::default();
        history.observe(&file);
        assert_eq!(history.history.len(), 2);
        assert!(history.primary().is_none());
    }

    #[cfg(feature = "speaker-separation")]
    #[test]
    fn automatic_needs_a_clear_window_and_a_lead() {
        let [reference, _, other] = clips();
        let mut history = Automatic::default();
        history.observe(&reference);
        history.observe(&reference);
        assert!(history.primary().unwrap().background.is_none());
        for item in &mut history.history {
            item.clear = false;
        }
        assert!(history.primary().is_none());
        history.history[0].clear = true;
        assert!(history.primary().is_some());

        // The same two readers alternating equally should not pick a
        // speaker merely because that person supplied the last turn.
        let mut tied = Automatic::default();
        for clip in [&reference, &other, &reference, &other] {
            tied.observe(clip);
        }
        assert_eq!(tied.history.len(), 4);
        for item in &mut tied.history {
            item.seconds = 3.;
        }
        assert!(tied.primary().is_none());
    }

    #[cfg(feature = "speaker-separation")]
    #[test]
    fn uncertain_return_only_confirms_one_distinct_clear_voice() {
        let [speech, _, other] = clips();
        let mut anchors = Automatic::default();
        anchors.observe(&speech);
        anchors.observe(&other);
        let mut check = Automatic::default();
        check.observe(&speech);
        let x = &mut check.history[0];
        x.clear = false;
        x.seconds = 3.;
        x.reference[0] += 0.01;
        // Another window from the same turn cannot establish recurrence.
        assert!(anchors.confirm_return(&check).is_none());
        check.history[0].turn = 3;
        let voice = anchors.confirm_return(&check).unwrap();
        assert!(voice.overlap_only);
        assert_eq!(voice.reference, anchors.history[0].reference);
        assert_eq!(voice.background, Some(anchors.history[1].reference));
        assert_eq!(voice.print, Some(anchors.history[0].print));
        assert!(matches!(
            voice.select_mode(&other, true),
            Some(Cow::Borrowed(_))
        ));

        check.history[0].seconds = 1.5;
        assert!(anchors.confirm_return(&check).is_none());
        check.history[0].seconds = 3.;
        anchors.history[1].clear = false;
        assert!(anchors.confirm_return(&check).is_none());
        anchors.history[1].clear = true;
        // Conflicting returns give neither reader priority.
        check.observe(&other);
        check.history[1].turn = 4;
        check.history[1].clear = false;
        check.history[1].seconds = 3.;
        assert!(anchors.confirm_return(&check).is_none());
    }

    #[cfg(feature = "speaker-separation")]
    #[test]
    fn confirmation_does_not_split_a_long_mixture_into_returns() {
        let [_, a, b] = clips();
        let energy = |x: &[f32]| x.iter().map(|s| s * s).sum::<f32>();
        let gain = (energy(&a) / energy(&b)).sqrt();
        let mixed: Vec<_> = a
            .iter()
            .zip(b.iter().cycle())
            .map(|(x, y)| x + gain * y)
            .collect();
        // Include even strong overlaps here to isolate the whole-turn check.
        let mut evidence = Automatic::default();
        evidence.observe_windows(&mixed, 3, Automatic::SOLO.end..1.01);
        assert_eq!(evidence.history.len(), 1);
        let mut long = Automatic::default();
        long.observe_windows(&mixed.repeat(3), 3, Automatic::SOLO.end..1.01);
        assert_eq!(long.turn, 1);
        assert!(long.history.is_empty());
    }

    #[cfg(feature = "speaker-separation")]
    #[test]
    fn tentative_rival_needs_a_separate_return() {
        let [speech, _, other] = clips();
        let mut history = Automatic::default();
        history.observe(&speech);
        history.observe(&other);
        history.history[1].clear = false;
        let rival = history.history[1].reference;
        assert!(history.secondary_reference(&history.history[0]).is_none());
        history.observe(&speech);
        let voice = history
            .primary()
            .expect("return corroborates the first voice");
        assert_eq!(voice.background, Some(rival));
        // Matching windows of one turn must not count as a second appearance.
        history.history[2].turn = history.history[0].turn;
        assert!(history.secondary_reference(&history.history[0]).is_none());
    }

    #[cfg(feature = "speaker-separation")]
    #[test]
    fn a_narrow_lead_needs_a_distinct_voice_print() {
        let [speech, _, _] = clips();
        let mut history = Automatic::default();
        // The middle turn is spectrally closer to the first. The last
        // turn has the strongest voice-print match and a small overall lead.
        let scores = [(1., 1.), (0.75, 0.64), (0.70, 0.80)];
        for (i, (spectrum, print)) in scores.into_iter().enumerate() {
            history.observe(&speech);
            let x = history.history.back_mut().unwrap();
            x.clear = true;
            x.print.fill(0.);
            x.reference.fill(0.);
            x.print[0] = print;
            x.reference[0] = spectrum;
            x.print[i + 1] = (1. - print * print).sqrt();
            x.reference[i + 1] = (1. - spectrum * spectrum).sqrt();
        }
        let rival = || history.secondary_reference(&history.history[0]);
        assert_eq!(rival().unwrap().turn, history.history[1].turn);

        // A near tie in both measures must still abstain.
        history.history[1].print[0] = 0.75;
        history.history[1].print[2] = (1. - 0.75_f32.powi(2)).sqrt();
        history.history[1].reference = history.history[2].reference;
        history.history[1].reference.swap(2, 3);
        assert!(history.secondary_reference(&history.history[0]).is_none());
    }

    #[cfg(feature = "speaker-separation")]
    #[test]
    fn a_similar_secondary_voice_does_not_leak_into_the_foreground() {
        let [speech, _, _] = clips();
        let mut history = Automatic::default();
        for _ in 0..3 {
            history.observe(&speech);
            let x = history.history.back_mut().unwrap();
            x.seconds = 3.;
            x.clear = true;
            x.print.fill(0.);
            x.print[0] = 1.;
            x.reference.fill(0.);
            x.reference[0] = 1.;
        }
        // All pairs match strongly enough to vote, but two turns have
        // identical embeddings. The remaining turn is the tentative rival.
        history.history[1].reference[..2].copy_from_slice(&[0.8, 0.6]);
        history.history[1].print[..2].copy_from_slice(&[0.8, 0.6]);
        let voice = history.recurring_voice(false).unwrap();
        assert_eq!(voice.background, Some(history.history[1].reference));
        assert_eq!(voice.reference, history.history[0].reference);
        assert_eq!(voice.print, Some(history.history[0].print));
    }

    #[cfg(feature = "speaker-separation")]
    #[test]
    fn shorter_window_retry_needs_a_clear_return_and_only_guides_overlap() {
        let [speech, _, other] = clips();
        let mut history = Automatic::default();
        for clip in [&speech, &other, &speech] {
            history.observe(clip);
            history.history.back_mut().unwrap().seconds = 3.;
        }
        let retry = history.recurring_voice(true).expect("a distinct pair");
        assert!(retry.overlap_only);
        assert_eq!(retry.background, Some(history.history[1].reference));
        assert!(matches!(
            retry.select_mode(&other, true),
            Some(Cow::Borrowed(_))
        ));
        history.history[2].clear = false;
        assert!(history.recurring_voice(true).is_none());
    }

    #[cfg(feature = "speaker-separation")]
    #[test]
    fn clear_pair_only_guides_overlap_when_durations_tie() {
        let [reference, target, other] = clips();
        let mut history = Automatic::default();
        // Two brief returns together last as long as a single competing turn.
        for (clip, seconds) in [(&reference, 1.5), (&other, 3.), (&reference, 1.5)] {
            history.observe(clip);
            history.history.back_mut().unwrap().seconds = seconds;
        }
        assert!(history.recurring_voice(false).is_none());
        let voice = history.primary().expect("one clear recurring pair");
        assert!(voice.overlap_only);
        assert_eq!(voice.background, Some(history.history[1].reference));
        for clip in [&target, &other] {
            assert!(matches!(
                voice.select_mode(clip, true),
                Some(Cow::Borrowed(_))
            ));
        }
        let rms = |x: &[f32]| (x.iter().map(|s| s * s).sum::<f32>() / x.len() as f32).sqrt();
        let ratio = rms(&target) / rms(&other);
        let mixed: Vec<_> = target
            .iter()
            .zip(other.iter().cycle())
            .map(|(a, b)| a + ratio * b)
            .collect();
        let separated = voice.select_mode(&mixed, true).unwrap();
        assert!(matches!(separated, Cow::Owned(_)));
        assert_eq!(separated.len(), target.len());
        let error = |audio: &[f32]| {
            rms(&audio
                .iter()
                .zip(&target)
                .map(|(x, y)| x - y)
                .collect::<Vec<_>>())
        };
        assert!(error(&separated) < 0.9 * error(&mixed));
        // A change in microphone gain should scale the recovered signal
        // without changing which parts of the mixture were assigned to it.
        let quiet: Vec<_> = mixed.iter().map(|s| s * 0.25).collect();
        let low = voice.select_mode(&quiet, true).unwrap();
        assert!(matches!(low, Cow::Owned(_)));
        assert_eq!(low.len(), separated.len());
        assert!(low
            .iter()
            .zip(separated.iter())
            .all(|(x, y)| (4. * x - y).abs() < 1e-4));
        history.history[0].clear = false;
        assert!(history.primary().is_none());
    }

    #[cfg(feature = "speaker-separation")]
    #[test]
    fn distinct_rival_confirms_a_pair_of_matching_clear_turns() {
        let [speech, _, _] = clips();
        let mut history = Automatic::default();
        // Hold pitch and timbre constant and vary just the embeddings.
        // The first two turns score 2.6, a match but too close to a tie
        // to resolve on its own. The third is distant from both.
        let embeddings = [[1., 0.], [0.3, 0.95], [-1., -1.]];
        for (i, embedding) in embeddings.iter().enumerate() {
            history.observe(&speech);
            let turn = &mut history.history[i];
            turn.seconds = 3.;
            turn.clear = true;
            turn.print.fill(0.);
            turn.print[i] = 1.;
            turn.reference.fill(0.);
            turn.reference[..2].copy_from_slice(embedding);
        }
        let rival = history.history.pop_back().unwrap();
        assert!(history.primary().is_none());
        let background = rival.reference;
        history.history.push_back(rival);
        assert_eq!(history.primary().unwrap().background, Some(background));
        history.history[0].clear = false;
        assert!(history.primary().is_none());
        history.history[0].clear = true;
        // An unrelated but less distinct turn cannot resolve the tie.
        history.history[2].reference[..3].copy_from_slice(&[0., 0., 1.]);
        assert!(history.primary().is_none());
    }

    #[cfg(feature = "speaker-separation")]
    #[test]
    fn short_return_confirms_the_speaker_without_shifting_the_reference() {
        let [speech, _, _] = clips();
        let mut history = Automatic::default();
        // The second turn matches the first but is too short to rank
        // alongside it. The third turn is a plausible competing voice.
        let turns = [
            (3., [1., 0., 0.]),
            (1., [0.35, 0.94, 0.]),
            (2.5, [-0.2, -0.14, 0.97]),
        ];
        for (i, (seconds, embedding)) in turns.into_iter().enumerate() {
            history.observe(&speech);
            let obs = &mut history.history[i];
            obs.clear = true;
            obs.seconds = seconds;
            obs.print.fill(0.);
            obs.print[i] = 1.;
            obs.reference.fill(0.);
            obs.reference[..3].copy_from_slice(&embedding);
        }
        let selected = history.primary().expect("clear return");
        assert_eq!(selected.reference, history.history[0].reference);
        assert_eq!(selected.background, Some(history.history[2].reference));

        // Keep the match to the first voice and narrow its lead over
        // the alternative. The short turn alone no longer resolves it.
        history.history[2].reference[1] = 0.1;
        assert!(history.primary().is_none());
    }

    #[cfg(feature = "speaker-separation")]
    #[test]
    fn automatic_keeps_the_competing_turn_out_of_the_reference() {
        let [speech, _, other] = clips();
        let mut history = Automatic::default();
        history.observe(&speech);
        history.observe(&other);
        assert!(history.primary().is_none());
        history.observe(&speech);
        let voice = history.primary().expect("recurring speaker");
        let background = voice.background.expect("other speaker");
        assert_eq!(background, history.history[1].reference);
        for (actual, expected) in voice.reference.iter().zip(history.history[0].reference) {
            assert!((actual - expected).abs() < 1e-5);
        }
    }

    #[test]
    fn profile_is_local_atomic_and_independent_of_commands() {
        let [reference, target, other] = clips();
        let mut stt = STT::default();
        assert!(stt.teach("another speaker", &other, SAMPLE_RATE));
        let commands = stt.export_commands();
        stt.enroll_speaker(&reference, SAMPLE_RATE).unwrap();
        let saved = stt.export_speaker();
        assert!(stt.enroll_speaker(&[], SAMPLE_RATE).is_err());
        assert!(stt.import_speaker(&saved[1..]).is_err());
        stt.reset();
        assert_eq!(saved, stt.export_speaker());
        assert!(!STT::default().has_speaker());
        assert!(stt.recognize_command(&other, SAMPLE_RATE).is_none());
        assert!(!stt.teach("reject", &other, SAMPLE_RATE));
        assert_eq!(commands, stt.export_commands());
        stt.teach_next("next");
        let mut stream = other.clone();
        stream.resize(stream.len() + 16000, 0.);
        stt.push(&stream).unwrap();
        stt.flush().unwrap();
        assert_eq!(stt.teaching(), Some("next"));
        assert!(stt.teach("target", &target, SAMPLE_RATE));
        stt.clear_speaker();
        assert!(stt.export_speaker().is_empty());
        assert!(stt.recognize_command(&other, SAMPLE_RATE).is_some());
        stt.import_speaker(&saved).unwrap();
        assert_eq!(saved, stt.export_speaker());
    }

    #[cfg(feature = "speaker-separation")]
    #[test]
    fn a_later_pause_keeps_a_long_overlap_together_but_leaves_solo_cuts_alone() {
        let [reference, target, other] = clips();
        let mut voice = Voice::enroll(&reference).unwrap();
        voice.background = Some(Voice::enroll(&other).unwrap().reference);
        let rate = SAMPLE_RATE as usize;
        let mut audio = vec![0.; 18 * rate];
        audio.extend(target.iter().copied().cycle().take(22 * rate));
        let solo = conformer::pass_ranges(&audio);
        assert_eq!(solo.len(), 3);
        assert_eq!(voice.passes(&audio, true), solo);

        let rms = |x: &[f32]| (x.iter().map(|s| s * s).sum::<f32>() / x.len() as f32).sqrt();
        let ratio = rms(&target) / rms(&other);
        for (sample, noise) in audio[18 * rate..].iter_mut().zip(other.iter().cycle()) {
            *sample += ratio * noise;
        }
        let ordinary = conformer::pass_ranges(&audio);
        assert_eq!(ordinary.len(), 3);
        assert_eq!(voice.passes(&audio, false), ordinary);
        let selected = voice.passes(&audio, true);
        assert_eq!(selected.len(), 2);
        assert!(selected[1].start <= 18 * rate);
        assert_eq!(selected[1].end, audio.len());
    }

    #[cfg(feature = "speaker-separation")]
    #[test]
    fn marginal_overlap_needs_a_rival_and_balanced_speech() {
        let [target, reference, other] = clips();
        let mut voice = Voice::enroll(&reference).unwrap();
        let rms = |x: &[f32]| (x.iter().map(|s| s * s).sum::<f32>() / x.len() as f32).sqrt();
        // The second voice overlaps only part of the first sentence.
        let mix = |gain: f32| {
            let mut audio = target.repeat(2);
            let ratio = gain * rms(&target) / rms(&other);
            for (s, x) in audio[6400..].iter_mut().zip(&other) {
                *s += ratio * x;
            }
            audio
        };
        let mixed = mix(1.);
        assert!(matches!(
            voice.select_mode(&mixed, true),
            Some(Cow::Borrowed(_))
        ));
        voice.background = Some(Voice::enroll(&other).unwrap().reference);
        let audio = voice.select_mode(&mixed, true).unwrap();
        assert!(matches!(audio, Cow::Owned(_)));
        assert_eq!(audio.len(), mixed.len());
        let quieter = mix(0.5);
        assert!(matches!(
            voice.select_mode(&quieter, true),
            Some(Cow::Borrowed(_))
        ));
        // Simulate a second voice bleeding into the enrolled spectrum.
        // The print still matches, but the proposed mask would remove
        // most of the speech during a tentative overlap.
        let mut enrolled = Voice::enroll(&reference).unwrap();
        assert!(matches!(enrolled.select(&quieter), Some(Cow::Owned(_))));
        for (value, noise) in enrolled.reference.iter_mut().zip(voice.background.unwrap()) {
            *value = 0.4 * *value + 0.6 * noise;
        }
        let share = separate::Analysis::new(&quieter)
            .estimate(&enrolled.reference)
            .share;
        assert!(
            (0.12..0.40).contains(&share),
            "unexpected target share {share}"
        );
        assert!(matches!(enrolled.select(&quieter), Some(Cow::Borrowed(_))));
    }

    #[cfg(feature = "speaker-separation")]
    #[test]
    fn mask_reduces_interference_on_a_different_sentence() {
        let [reference, target, other] = clips();
        let rms = |x: &[f32]| (x.iter().map(|s| s * s).sum::<f32>() / x.len() as f32).sqrt();
        let ratio = rms(&target) / rms(&other);
        let mix: Vec<_> = target
            .iter()
            .zip(other.iter().cycle())
            .map(|(a, b)| a + ratio * b)
            .collect();
        let mut voice = Voice::enroll(&reference).unwrap();
        let isolated = voice.select(&mix).expect("keep the target in the mixture");
        assert!(matches!(isolated, Cow::Owned(_)));
        // With only the enrolled voice available, a confident overlap
        // should use the other voice inferred from this mixture.
        let separate = |confident| {
            separate::Analysis::new(&mix)
                .estimate(&voice.reference)
                .isolate(None, confident)
        };
        assert_eq!(&*isolated, separate(true));
        assert_ne!(&*isolated, separate(false));
        let automatic = voice.select_mode(&mix, true).expect("keep the overlap");
        assert_eq!(automatic, isolated);
        assert!(matches!(
            voice.select_mode(&target, true),
            Some(Cow::Borrowed(_))
        ));
        voice.set_overlap_only(true).unwrap();
        assert_eq!(voice.select(&mix).unwrap(), isolated);
        assert_eq!(isolated.len(), mix.len());
        let error = |audio: &[f32]| {
            rms(&audio
                .iter()
                .zip(&target)
                .map(|(a, b)| a - b)
                .collect::<Vec<_>>())
        };
        assert!(
            error(&isolated) < 0.9 * error(&mix),
            "error before {} after {}",
            error(&mix),
            error(&isolated)
        );
    }

    #[cfg(feature = "speaker-separation")]
    #[test]
    fn overlap_only_is_local_to_dictation_and_survives_export() {
        let [reference, target, other] = clips();
        let mut voice = Voice::enroll(&reference).unwrap();
        assert!(voice.select(&other).is_none());
        assert!(matches!(voice.select(&target), Some(Cow::Borrowed(_))));
        voice.set_overlap_only(true).unwrap();
        let restored = Voice::from_bytes(&voice.to_bytes()).unwrap();
        assert!(matches!(restored.select(&other), Some(Cow::Borrowed(_))));
        assert!(matches!(
            restored.select(&other[..8000]),
            Some(Cow::Borrowed(_))
        ));
        assert!(!restored.matches(&other));
        let mut stt = STT::default();
        stt.import_speaker(&voice.to_bytes()).unwrap();
        assert!(!stt.teach("someone else", &other, SAMPLE_RATE));
        stt.enroll_speaker(&reference, SAMPLE_RATE).unwrap();
        assert_eq!(
            stt.export_speaker(),
            Voice::enroll(&reference).unwrap().to_bytes()
        );
    }

    #[cfg(feature = "speaker-separation")]
    #[test]
    fn legacy_profiles_load_but_damaged_voice_prints_do_not() {
        let [reference, target, other] = clips();
        let voice = Voice::enroll(&reference).unwrap();
        let mut bytes = voice.to_bytes();
        assert_eq!(bytes.len(), 1956);
        for n in [0, 1311, 1312, 1316, 1699, 1700, 1955] {
            assert!(Voice::from_bytes(&bytes[..n]).is_err());
        }
        let end = bytes.len();
        bytes[end - 4..].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(Voice::from_bytes(&bytes).is_err());
        bytes[1700..].fill(0);
        assert!(Voice::from_bytes(&bytes).is_err());
        bytes.truncate(1700);
        bytes[1312..1316].copy_from_slice(b"TSM1");
        let mut legacy = Voice::from_bytes(&bytes).unwrap();
        assert!(legacy.set_overlap_only(true).is_err());
        assert_eq!(legacy.to_bytes(), bytes);
        assert!(legacy.select(&target).is_some());
        assert!(legacy.select(&other).is_none());
    }

    #[cfg(all(feature = "speaker-separation", feature = "embedded-model"))]
    #[test]
    fn solo_pauses_preserve_the_complete_transcript() {
        let [reference, target, _] = clips();
        let mut samples = vec![0.; 12000];
        samples.extend_from_slice(&target);
        samples.resize(samples.len() + 12000, 0.);
        samples.extend_from_slice(&reference);
        samples.resize(samples.len() + 12000, 0.);
        assert_eq!(turns(&samples).len(), 2);
        let mut stt = STT::default();
        let expected = stt.transcribe(&samples, SAMPLE_RATE).unwrap();
        assert!(!expected.text.is_empty());
        stt.set_auto_speaker(true).unwrap();
        assert_eq!(expected, stt.transcribe(&samples, SAMPLE_RATE).unwrap());
        stt.set_auto_speaker(false).unwrap();
        stt.enroll_speaker(&reference, SAMPLE_RATE).unwrap();
        assert_eq!(expected, stt.transcribe(&samples, SAMPLE_RATE).unwrap());
        stt.set_overlap_only(true).unwrap();
        assert_eq!(expected, stt.transcribe(&samples, SAMPLE_RATE).unwrap());
    }

    #[cfg(feature = "embedded-model")]
    #[test]
    fn separated_turns_keep_the_original_clock() {
        let [reference, target, mut other] = clips();
        let mut stt = STT::default();
        stt.enroll_speaker(&reference, SAMPLE_RATE).unwrap();
        assert!(stt.transcribe(&other, SAMPLE_RATE).unwrap().text.is_empty());
        let clean = stt.transcribe(&target, SAMPLE_RATE).unwrap();
        assert!(!clean.text.is_empty());
        assert_eq!(
            clean,
            STT::default().transcribe(&target, SAMPLE_RATE).unwrap()
        );
        other.resize(other.len() + 16000, 0.);
        let offset = other.len() as f64 / SAMPLE_RATE as f64;
        other.extend_from_slice(&target);
        let result = stt.transcribe(&other, SAMPLE_RATE).unwrap();
        assert_eq!(result.text, clean.text);
        assert_eq!(result.duration, other.len() as f64 / SAMPLE_RATE as f64);
        assert!(result.words[0].start >= offset - 0.2);
        assert!(result.words.last().unwrap().end <= result.duration);
        let from = other.len() - target.len();
        for x in &mut other[from..] {
            *x *= 0.005;
        }
        other[from + 2000] = f32::NAN;
        let quiet = stt.transcribe(&other, SAMPLE_RATE).unwrap();
        assert!(!quiet.text.is_empty());
        assert!(quiet.words[0].start >= offset - 0.2);
        other[from + 2000] = 0.;
        assert_eq!(quiet, stt.transcribe(&other, SAMPLE_RATE).unwrap());
    }
}

#[cfg(all(
    test,
    not(target_arch = "wasm32"),
    feature = "speaker-separation",
    feature = "embedded-model"
))]
mod benchmark;
