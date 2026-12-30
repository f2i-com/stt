//! Live speech detection: turns a continuous microphone stream into separate utterances.
//!
//! The AC level of every 10 ms block is compared with the background level, taken from the
//! quieter blocks of the last second. An utterance starts when the level stays well
//! above the background, and ends after a short stretch that is either near the
//! background or far below the loudest part of the utterance. A little audio from before
//! the start is kept so soft word onsets are not lost.

use std::collections::VecDeque;

// Treat 200 ms of digital silence as a closed microphone gate. Look for speech
// for up to 250 ms on reopening, while the default pre-roll still holds the onset.
const GATE_BLOCKS: usize = 20;
const REOPEN_BLOCKS: usize = 25;

#[derive(Clone, Debug)]
pub struct SegmenterConfig {
    /// Level above the background that counts as speech starting, dB. In
    /// dictation, varying voiced sounds can start up to 7 dB lower (9 dB
    /// in steady background noise), always above release_db.
    pub onset_db: f32,
    /// Level above the background under which speech counts as paused, dB.
    /// In dictation, varying voiced sounds can continue up to 4 dB lower.
    pub release_db: f32,
    /// Speech also counts as paused this far below the loudest block of the utterance, dB.
    /// This ends utterances cleanly in rooms whose background level wanders.
    pub drop_db: f32,
    /// Blocks quieter than this are never speech, dB re full scale.
    pub min_level_db: f32,
    /// Blocks quieter than this are digital silence. A sustained mute resets the floor.
    pub silence_db: f32,
    /// How far back the background estimate looks, ms.
    pub floor_window_ms: f32,
    /// Consecutive loud blocks needed to start (10 ms each).
    pub onset_blocks: usize,
    /// Quiet needed to end an utterance, ms.
    pub hang_ms: f32,
    /// Audio kept from before the start, ms.
    pub pre_roll_ms: f32,
    /// Longest utterance, ms; longer speech is cut here.
    pub max_ms: f32,
    /// Once an utterance is this long, a much shorter pause (`soft_hang_ms`) ends it, so
    /// long speech is split between words rather than at `max_ms`. Dictation uses this;
    /// by default it equals `max_ms` and has no effect.
    pub soft_max_ms: f32,
    pub soft_hang_ms: f32,
}

impl Default for SegmenterConfig {
    fn default() -> Self {
        SegmenterConfig {
            onset_db: 15.0,
            release_db: 8.0,
            drop_db: 35.0,
            min_level_db: -60.0,
            silence_db: -85.0,
            floor_window_ms: 1000.0,
            onset_blocks: 3,
            hang_ms: 350.0,
            pre_roll_ms: 250.0,
            max_ms: 5000.0,
            soft_max_ms: 5000.0,
            soft_hang_ms: 150.0,
        }
    }
}

/// One detected utterance.
#[derive(Clone, Debug)]
pub struct Utterance {
    pub samples: Vec<f32>,
    /// Position of the first sample in the stream, in samples since the start.
    pub start_sample: u64,
}

pub struct Segmenter {
    cfg: SegmenterConfig,
    dictation: bool,
    timing: Timing,
    block: usize,
    pending: Vec<f32>,
    pre_roll: VecDeque<f32>,
    capture: Vec<f32>,
    capture_start: u64,
    position: u64,
    recent: VecDeque<f32>,
    floor_db: f32,
    muted_blocks: usize,
    reopening: bool,
    loud_run: usize,
    quiet_run: usize,
    speaking: bool,
    peak_db: f32,
    level_db: f32,
}

struct Timing {
    pre_roll_len: usize,
    recent_len: usize,
    hang_blocks: usize,
    max_samples: usize,
    soft_hang_blocks: usize,
    soft_max_samples: usize,
}

impl Timing {
    fn new(sample_rate: u32, block: usize, cfg: &SegmenterConfig) -> Self {
        let samples = |ms: f32| (sample_rate as f32 * ms / 1000.0) as usize;
        let blocks = |ms: f32| (ms / 10.0).round().max(1.0) as usize;
        Self {
            // Even with no pre-roll, keep the blocks used to confirm speech.
            pre_roll_len: samples(cfg.pre_roll_ms).max(block.saturating_mul(cfg.onset_blocks)),
            recent_len: blocks(cfg.floor_window_ms),
            hang_blocks: blocks(cfg.hang_ms),
            max_samples: samples(cfg.max_ms),
            soft_hang_blocks: blocks(cfg.soft_hang_ms),
            soft_max_samples: samples(cfg.soft_max_ms),
        }
    }
}

impl Segmenter {
    /// Short utterances and taught commands use a strict onset and release.
    pub fn new(sample_rate: u32, cfg: SegmenterConfig) -> Segmenter {
        let block = (sample_rate as usize / 100).max(1);
        Segmenter {
            dictation: false,
            timing: Timing::new(sample_rate, block, &cfg),
            block,
            pending: Vec::with_capacity(block),
            pre_roll: VecDeque::new(),
            capture: Vec::new(),
            capture_start: 0,
            position: 0,
            recent: VecDeque::new(),
            floor_db: cfg.silence_db,
            muted_blocks: 0,
            // Starting on a vowel is just like a microphone gate reopening.
            reopening: true,
            loud_run: 0,
            quiet_run: 0,
            speaking: false,
            peak_db: -100.0,
            level_db: -100.0,
            cfg,
        }
    }

    /// Use pitch-assisted detection and longer speech tracking for free-form dictation.
    pub fn for_dictation(sample_rate: u32, cfg: SegmenterConfig) -> Segmenter {
        Segmenter {
            dictation: true,
            ..Self::new(sample_rate, cfg)
        }
    }

    // Same rate, new detection settings. Preserve capture, lookback and clock.
    pub(crate) fn configure(&mut self, sample_rate: u32, cfg: SegmenterConfig) {
        self.timing = Timing::new(sample_rate, self.block, &cfg);
        self.cfg = cfg;
    }

    /// Level of the most recent block, dB re full scale.
    pub fn level_db(&self) -> f32 {
        self.level_db
    }

    /// Tracked background level, dB re full scale.
    pub fn floor_db(&self) -> f32 {
        self.floor_db
    }

    pub fn speaking(&self) -> bool {
        self.speaking
    }

    /// Feeds audio; every utterance that completes is appended to `out`.
    pub fn push(&mut self, samples: &[f32], out: &mut Vec<Utterance>) {
        let mut rest = samples;
        while !rest.is_empty() {
            let take = (self.block - self.pending.len()).min(rest.len());
            self.pending.extend_from_slice(&rest[..take]);
            rest = &rest[take..];
            if self.pending.len() == self.block {
                let block = std::mem::take(&mut self.pending);
                self.process_block(&block, out);
                self.pending = block;
                self.pending.clear();
            }
        }
    }

    /// Ends the stream: an utterance in progress is emitted as it stands.
    pub fn flush(&mut self, out: &mut Vec<Utterance>) {
        // Include the last partial block without padding the audio or carrying
        // it into the next phrase. A partial block alone cannot confirm onset.
        self.position += self.pending.len() as u64;
        if self.speaking {
            // An explicit cut can leave the whole floor window full of loud
            // speech. Keep older room tone, but don't use this utterance as
            // the noise baseline for a quieter speaker after the cut.
            let older = self
                .recent
                .len()
                .saturating_sub(self.capture.len() / self.block);
            self.recent.truncate(older);
            if older == 0 {
                self.floor_db = self.cfg.silence_db;
                self.reopening = true;
            }
            self.capture.extend_from_slice(&self.pending);
            self.finish(out);
        } else {
            self.pre_roll.clear();
            self.loud_run = 0;
        }
        self.pending.clear();
    }

    fn finish(&mut self, out: &mut Vec<Utterance>) {
        out.push(Utterance {
            samples: std::mem::take(&mut self.capture),
            start_sample: self.capture_start,
        });
        self.speaking = false;
        self.loud_run = 0;
        self.quiet_run = 0;
        self.pre_roll.clear();
    }

    // Check for a voiced interval via normalized autocorrelation over 40 ms, bounded to 320
    // samples at any input rate. Test periods corresponding to 75–400 Hz.
    fn voiced(&self, smooth: bool, min_correlation: f32) -> bool {
        let (a, b) = if self.speaking {
            (self.capture.as_slice(), &[][..])
        } else {
            self.pre_roll.as_slices()
        };
        let n = self.block * 4;
        if a.len() + b.len() < n {
            return false;
        }
        let step = self.block.div_ceil(if smooth { 40 } else { 80 });
        let mut buf = [0.0; 320];
        let x = &mut buf[..n / step];
        let mut samples = a.iter().chain(b).rev();
        if smooth {
            // For speech near the room level, average before decimating to
            // ~4 kHz to reduce high-frequency noise. Scale cancels below.
            for v in x.iter_mut() {
                *v = samples.by_ref().take(step).sum();
            }
        } else {
            for (v, &s) in x.iter_mut().zip(samples.step_by(step)) {
                *v = s;
            }
        }
        let mean = x.iter().sum::<f32>() / x.len() as f32;
        for v in x.iter_mut() {
            *v -= mean;
        }
        for lag in (x.len() / 16).max(1)..=x.len() / 3 {
            let mut cross = 0.0;
            let mut power = 0.0;
            for (&a, &b) in x.iter().zip(&x[lag..]) {
                cross += a * b;
                power += a * a + b * b;
            }
            if 2.0 * cross > min_correlation * power {
                return true;
            }
        }
        false
    }

    fn above_onset(&self, level: f32, steady_room: bool) -> bool {
        if level <= self.cfg.min_level_db {
            return false;
        }
        let above_room = level - self.floor_db;
        if above_room > self.cfg.onset_db {
            return true;
        }
        let margin = if steady_room { 9.0 } else { 7.0 };
        self.dictation
            && above_room > self.cfg.release_db.max(self.cfg.onset_db - margin)
            && self.varying_voice(level, steady_room)
    }

    // A level change by itself could be broadband noise, and a steady hum has pitch too.
    fn varying_voice(&self, level: f32, steady_room: bool) -> bool {
        // Steady noise reduces pitch correlation. Look further back for
        // level changes, but exclude room tone so the leading edge of a
        // constant hum cannot supply the required variation by itself.
        let (blocks, correlation) = if steady_room { (6, 0.55) } else { (4, 0.65) };
        let (low, high) = self
            .recent
            .iter()
            .rev()
            .take(blocks)
            .filter(|&&db| !steady_room || db > self.floor_db + self.cfg.release_db * 0.5)
            .fold((level, level), |(lo, hi), &db| (lo.min(db), hi.max(db)));
        high - low >= 1.5 && self.voiced(true, correlation)
    }

    fn paused(&self, level: f32) -> bool {
        if level < self.peak_db - self.cfg.drop_db {
            return true;
        }
        let above_room = level - self.floor_db;
        if above_room >= self.cfg.release_db {
            return false;
        }
        // Quiet syllables can remain audible under the normal release level.
        // Keep at least half the configured margin above background noise.
        let margin = (self.cfg.release_db * 0.5).min(4.0);
        !(self.dictation
            && level > self.cfg.min_level_db
            && above_room > self.cfg.release_db - margin
            && self.varying_voice(level, false))
    }

    // Also report whether we have a stable noise floor for a softer onset.
    fn update_floor(&mut self, level: f32) -> bool {
        if !level.is_finite() || level <= self.cfg.silence_db {
            self.muted_blocks = self.muted_blocks.saturating_add(1);
            if self.muted_blocks >= GATE_BLOCKS && !self.speaking {
                self.floor_db = self.cfg.silence_db;
            }
            return false;
        }
        // A gate may close and reopen inside the same phrase. Keep its room
        // estimate in that case so returning noise still counts as a pause.
        if self.muted_blocks >= GATE_BLOCKS {
            self.reopening = !self.speaking;
            if self.reopening {
                self.recent.clear();
            }
        }
        self.muted_blocks = 0;
        self.recent.push_back(level);
        while self.recent.len() > self.timing.recent_len {
            self.recent.pop_front();
        }
        // Speech can occupy nearly the entire window. Use a lower percentile
        // during capture so a run of vowels doesn't raise the release threshold
        // above the following words. Keep the stricter estimate while idle.
        let mut sorted: Vec<f32> = self.recent.iter().copied().collect();
        sorted.sort_by(f32::total_cmp);
        let n = sorted.len();
        self.floor_db = sorted[if self.dictation && self.speaking {
            n / 20
        } else {
            n / 5
        }];

        if self.reopening {
            // The first frames after a mute can be entirely speech. Check for
            // both level variation and voicing so a fan restarting stays quiet.
            // Ignore an outlier at each end, e.g. a partial first block or click.
            let varying = n >= 5 && sorted[n - 2] - sorted[1] >= 3.0;
            if self.speaking || (varying && self.voiced(false, 0.65)) {
                self.floor_db = self.cfg.silence_db;
            } else if n >= 2 {
                self.floor_db = self.floor_db.max(sorted[1]);
            }
            // Once speech starts, let it fill most of the history window before
            // using it to end the phrase. Otherwise a loud first word can turn
            // quieter words in the same phrase into a false pause.
            let limit = if self.speaking {
                self.timing.recent_len - self.timing.recent_len / 5
            } else {
                REOPEN_BLOCKS.min(self.timing.recent_len)
            };
            self.reopening = n < limit;
        }
        // Require half a second of observations. The 20th and 67th percentiles
        // should be close together, leaving room for a rising first word.
        self.dictation && !self.speaking && n >= 50 && sorted[2 * n / 3] - sorted[n / 5] < 3.0
    }

    fn process_block(&mut self, block: &[f32], out: &mut Vec<Utterance>) {
        // DC bias can drown out an entire quiet utterance in the level meter.
        // Measure variance in f64 so subtracting the bias preserves small signals.
        // Leave captured PCM untouched, including low frequencies across blocks.
        let mut sum = 0.0;
        let mut power = 0.0;
        for &s in block {
            let x = if s.is_finite() { f64::from(s) } else { 0.0 };
            sum += x;
            power += x * x;
        }
        let n = block.len() as f64;
        let energy = (power / n - (sum / n).powi(2)).max(0.0) as f32;
        let level = 10.0 * (energy + 1e-12).log10();
        self.level_db = level;
        let steady_room = self.update_floor(level);

        if self.speaking {
            self.capture.extend_from_slice(block);
            self.peak_db = self.peak_db.max(level);
            if self.paused(level) {
                self.quiet_run += 1;
            } else {
                self.quiet_run = 0;
            }
            let hang = if self.capture.len() >= self.timing.soft_max_samples {
                self.timing.soft_hang_blocks
            } else {
                self.timing.hang_blocks
            };
            if self.quiet_run >= hang {
                self.finish(out);
            } else if self.capture.len() >= self.timing.max_samples {
                // A forced cut can land mid-word. Don't use the previous
                // phrase as the noise baseline for its own continuation.
                self.finish(out);
                self.recent.clear();
                self.reopening = true;
            }
        } else {
            self.pre_roll.extend(block.iter().copied());
            // Keep 40 ms for the voicing test even with pre-roll disabled.
            while self.pre_roll.len() > self.timing.pre_roll_len.max(4 * self.block) {
                self.pre_roll.pop_front();
            }
            if self.above_onset(level, steady_room) {
                self.loud_run += 1;
            } else {
                self.loud_run = 0;
            }
            if self.loud_run >= self.cfg.onset_blocks {
                self.speaking = true;
                self.peak_db = level;
                self.quiet_run = 0;
                self.capture.clear();
                let start = self.pre_roll.len().saturating_sub(self.timing.pre_roll_len);
                self.capture.extend(self.pre_roll.range(start..).copied());
                self.capture_start = self.position + block.len() as u64 - self.capture.len() as u64;
            }
        }
        self.position += block.len() as u64;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(n: usize, amp: f32, seed: &mut u32) -> Vec<f32> {
        (0..n)
            .map(|_| {
                *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                amp * ((*seed >> 8) as f32 / 8_388_608.0 - 1.0)
            })
            .collect()
    }

    #[test]
    fn finds_two_bursts_in_background_noise() {
        let sr = 16_000;
        let mut seed = 7;
        let mut stream = noise(sr, 0.002, &mut seed);
        stream.extend(noise(sr / 2, 0.2, &mut seed));
        stream.extend(noise(sr, 0.002, &mut seed));
        stream.extend(noise(sr / 4, 0.2, &mut seed));
        stream.extend(noise(sr, 0.002, &mut seed));

        // Chunk size must not matter.
        for chunk in [128, 1000, 4096] {
            let mut seg = Segmenter::new(sr as u32, SegmenterConfig::default());
            let mut found = Vec::new();
            for part in stream.chunks(chunk) {
                seg.push(part, &mut found);
            }
            assert_eq!(found.len(), 2, "chunk {chunk}");
            // First burst starts at 1.0 s; the capture begins up to 250 ms earlier.
            let start = found[0].start_sample as f32 / sr as f32;
            assert!((0.74..=1.0).contains(&start), "start {start}");
            let secs = found[0].samples.len() as f32 / sr as f32;
            assert!((0.8..=1.2).contains(&secs), "length {secs}");
            let second = found[1].start_sample as f32 / sr as f32;
            assert!((2.24..=2.5).contains(&second), "second {second}");
            assert!(!seg.speaking());
        }
    }

    #[test]
    fn keeps_onset_and_partial_tail_with_zero_pre_roll() {
        let mut seg = Segmenter::new(
            16_000,
            SegmenterConfig {
                pre_roll_ms: 0.0,
                ..Default::default()
            },
        );
        let mut found = Vec::new();
        let mut seed = 4;
        seg.push(&noise(16_000, 0.001, &mut seed), &mut found);
        let speech = noise(160 * 8 + 77, 0.2, &mut seed);
        seg.push(&speech, &mut found);
        seg.flush(&mut found);
        seg.flush(&mut found);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].start_sample, 16_000);
        assert_eq!(found[0].samples, speech);
        seg.push(&speech, &mut found);
        seg.flush(&mut found);
        assert_eq!(found[1].start_sample, 16_000 + speech.len() as u64);
        assert_eq!(found[1].samples, speech);
    }

    #[test]
    fn explicit_flush_keeps_a_quieter_next_utterance() {
        let clip = crate::decode_wav(include_bytes!("../tests/data/henry.wav")).unwrap();
        // Start during speech so there is no new room tone to calibrate on.
        let input = &clip.samples[3_200..];
        let quiet: Vec<_> = input.iter().map(|sample| sample * 0.1).collect();
        let mut seg = Segmenter::for_dictation(16_000, crate::dictation::dictation_segmenter());
        let mut found = Vec::new();
        for samples in [input, &quiet] {
            for part in samples.chunks(128) {
                seg.push(part, &mut found);
            }
            seg.flush(&mut found);
        }
        assert_eq!(found.len(), 2);
        assert_eq!(found[1].start_sample, input.len() as u64);
        assert_eq!(found[1].samples, quiet);
        seg.push(&noise(16_000, 0.02, &mut 7), &mut found);
        seg.flush(&mut found);
        assert_eq!(found.len(), 2);
    }

    #[test]
    fn gated_words_keep_the_onset_and_quieter_tail() {
        for sr in [8_000, 16_000, 48_000] {
            let mut audio = vec![0.0; sr];
            let mut starts = Vec::new();
            // Each word starts abruptly, rises by 6 dB, then drops well below
            // the onset level for longer than the normal 350 ms hang time.
            for volume in [0.2, 0.01] {
                starts.push(audio.len());
                for i in 0..sr * 3 / 5 {
                    let gain = match i * 100 / sr {
                        0..=5 => 0.5,
                        6..=15 => 1.0,
                        _ => 0.1,
                    };
                    let phase = std::f32::consts::TAU * 180.0 * i as f32 / sr as f32;
                    audio.push(volume * gain * phase.sin());
                }
                audio.extend(std::iter::repeat_n(0.0, sr));
            }
            for chunk in [128, 1024, audio.len()] {
                let mut seg = Segmenter::new(sr as u32, SegmenterConfig::default());
                let mut found = Vec::new();
                for part in audio.chunks(chunk) {
                    seg.push(part, &mut found);
                }
                assert_eq!(found.len(), 2, "rate {sr}, chunk {chunk}");
                for (u, &start) in found.iter().zip(&starts) {
                    let first = u.start_sample as usize;
                    assert!(first <= start && first + u.samples.len() >= start + sr * 3 / 5);
                }
                assert!(!seg.speaking());
                assert_eq!(seg.floor_db(), SegmenterConfig::default().silence_db);
            }
        }
    }

    #[test]
    fn brief_mute_mid_capture_does_not_merge_phrases() {
        let mut seg = Segmenter::for_dictation(16_000, crate::dictation::dictation_segmenter());
        let mut found = Vec::new();
        let mut seed = 42;
        seg.push(&noise(16_000, 0.002, &mut seed), &mut found);
        seg.push(&noise(4_800, 0.06, &mut seed), &mut found);
        seg.push(&[0.0; 3_520], &mut found);
        seg.push(&noise(11_200, 0.002, &mut seed), &mut found);
        assert_eq!(found.len(), 1);
        seg.push(&noise(4_800, 0.06, &mut seed), &mut found);
        seg.flush(&mut found);
        assert_eq!(found.len(), 2);
    }

    #[test]
    fn soft_onset_needs_both_pitch_and_variation() {
        let mut seed = 45;
        let room = noise(16_000, 0.01, &mut seed);
        for (voiced, varying) in [(true, true), (false, true), (true, false)] {
            let mut seg = Segmenter::for_dictation(16_000, crate::dictation::dictation_segmenter());
            let mut found = Vec::new();
            seg.push(&room, &mut found);
            // About 10–13 dB above the room, below the 15 dB normal onset.
            let mut signal = noise(8_000, 1.0, &mut seed);
            for (i, x) in signal.iter_mut().enumerate() {
                if voiced {
                    *x = (std::f32::consts::TAU * i as f32 / 80.0).sin();
                }
                *x *= if varying && (i / 160) % 6 < 3 {
                    0.025
                } else {
                    0.034
                };
            }
            seg.push(&signal, &mut found);
            seg.flush(&mut found);
            assert_eq!(
                found.len(),
                usize::from(voiced && varying),
                "{voiced} {varying}"
            );
        }
    }

    #[test]
    fn softer_onset_requires_a_steady_room_and_respects_thresholds() {
        let room = noise(16_000, 0.01, &mut 45);
        // A voiced sound alternating between 4 and 7 dB above the room.
        let voice: Vec<_> = (0..3_200)
            .map(|i| {
                let gain = if (i / 480) % 2 == 0 { 0.013 } else { 0.018 };
                gain * (std::f32::consts::TAU * i as f32 / 80.0).sin()
            })
            .collect();
        for (steady, onset_db, release_db, expected) in [
            (true, 15.0, 6.0, true),
            (false, 15.0, 6.0, false),
            (true, 18.0, 6.0, false),
            (true, 15.0, 8.0, false),
        ] {
            let cfg = SegmenterConfig {
                onset_db,
                release_db,
                ..crate::dictation::dictation_segmenter()
            };
            let mut seg = Segmenter::for_dictation(16_000, cfg);
            let mut found = Vec::new();
            let mut background = room.clone();
            if !steady {
                for sample in &mut background[..8_000] {
                    *sample *= 2.0;
                }
            }
            seg.push(&background, &mut found);
            seg.push(&voice, &mut found);
            assert!(found.is_empty());
            assert_eq!(seg.speaking(), expected, "{steady} {onset_db} {release_db}");
        }
    }

    #[test]
    fn dictation_keeps_quiet_words_in_background_noise() {
        // A second of room noise on either side. At these levels the start
        // of "so I did" and the end of "at any moment" are easy to clip.
        let cases: [(&[u8], f32); 4] = [
            (include_bytes!("../tests/data/fellow.wav"), 6.0),
            (include_bytes!("../tests/data/fellow.wav"), 5.0),
            (include_bytes!("../tests/data/henry.wav"), 3.0),
            (include_bytes!("../tests/data/henry.wav"), 0.0),
        ];
        for (wav, snr_db) in cases {
            let speech = crate::decode_wav(wav).unwrap().samples;
            let rms = (speech.iter().map(|s| s * s).sum::<f32>() / speech.len() as f32).sqrt();
            let amp = rms * 3.0f32.sqrt() * 10.0f32.powf(-snr_db / 20.0);
            let mut input = noise(speech.len() + 32_000, amp, &mut 42);
            for (mixed, sample) in input[16_000..].iter_mut().zip(&speech) {
                *mixed += sample;
            }
            let mut seg = Segmenter::for_dictation(16_000, crate::dictation::dictation_segmenter());
            let mut found = Vec::new();
            for packet in input.chunks(128) {
                seg.push(packet, &mut found);
            }
            assert_eq!(found.len(), 1);
            let start = found[0].start_sample as usize;
            let end = start + found[0].samples.len();
            assert!(start <= 16_000 + 4_800, "late start {start} at {snr_db} dB");
            assert!(
                end >= 16_000 + speech.len() - 3_200,
                "early end {end} at {snr_db} dB"
            );
        }
    }

    #[test]
    fn long_dictation_keeps_a_short_gap_but_still_ends_on_a_pause() {
        let mut seed = 41;
        let room = noise(16_000, 0.001, &mut seed);
        let mut audio = room.clone();
        // Leave room tone in the rolling noise estimate throughout the phrase.
        for _ in 0..18 {
            audio.extend(noise(6_400, 0.08, &mut seed));
            audio.extend_from_slice(&room[..1_600]);
        }
        audio.extend_from_slice(&room[..1_600]); // 200 ms including the last gap
        audio.extend(noise(4_800, 0.08, &mut seed));
        let speech_end = audio.len();
        audio.extend_from_slice(&room);
        for packet in [128, 1024] {
            let mut seg = Segmenter::for_dictation(16_000, crate::dictation::dictation_segmenter());
            let mut found = vec![];
            for part in audio.chunks(packet) {
                seg.push(part, &mut found);
            }
            assert!(!seg.speaking());
            assert_eq!(found.len(), 1);
            let end = found[0].start_sample as usize + found[0].samples.len();
            assert_eq!(end - speech_end, 4_800);
        }
    }

    #[test]
    fn soft_release_respects_user_thresholds_and_steady_hum() {
        let room = noise(16_000, 0.01, &mut 12);
        let loud = noise(1_600, 0.1, &mut 15);
        // The tail is 5–7 dB above room tone. It can extend the phrase
        // only if it varies and falls within the configured release margin.
        for (varying, release_db, expect_speech) in
            [(true, 8.0, true), (false, 8.0, false), (true, 12.0, false)]
        {
            let cfg = SegmenterConfig {
                release_db,
                ..crate::dictation::dictation_segmenter()
            };
            let mut seg = Segmenter::for_dictation(16_000, cfg);
            let mut found = Vec::new();
            seg.push(&room, &mut found);
            seg.push(&loud, &mut found);
            let tail: Vec<_> = (0..11_200)
                .map(|i| {
                    let gain = if varying && i / 480 % 2 == 0 {
                        0.014
                    } else {
                        0.018
                    };
                    gain * (std::f32::consts::TAU * i as f32 / 80.0).sin()
                })
                .collect();
            seg.push(&tail, &mut found);
            assert_eq!(seg.speaking(), expect_speech, "{varying}, {release_db}");
            seg.push(&room, &mut found);
            assert_eq!(found.len(), 1);
        }
    }

    #[test]
    fn forced_cuts_keep_continuous_voiced_speech() {
        let mut seg = Segmenter::new(
            16_000,
            SegmenterConfig {
                max_ms: 500.0,
                ..Default::default()
            },
        );
        let speech: Vec<_> = (0..22_400)
            .map(|i| {
                let gain = if (i / 800) % 2 == 0 { 0.08 } else { 0.16 };
                gain * (std::f32::consts::TAU * i as f32 / 80.0).sin()
            })
            .collect();
        let mut found = Vec::new();
        for part in speech.chunks(127) {
            seg.push(part, &mut found);
        }
        seg.flush(&mut found);
        assert_eq!(found.len(), 3);
        for (i, u) in found.iter().enumerate() {
            assert_eq!(u.start_sample, (i * 8000) as u64);
            assert_eq!(
                u.samples,
                &speech[i * 8000..((i + 1) * 8000).min(speech.len())]
            );
        }
    }

    #[test]
    fn dc_offset_is_not_a_speech_onset() {
        let mut seg = Segmenter::for_dictation(16_000, crate::dictation::dictation_segmenter());
        let mut found = Vec::new();
        seg.push(&noise(16_000, 0.001, &mut 5), &mut found);
        seg.push(&[0.1; 16_000], &mut found);
        seg.flush(&mut found);
        assert!(found.is_empty());
    }

    #[test]
    fn reopening_onto_noise_does_not_trigger_speech() {
        let sr = 16_000;
        let mut seed = 7;
        // Start halfway through a block, then vary noise power by 6 dB to
        // ensure that a change in level alone does not count as a voice.
        let mut audio = vec![0.0; sr + sr / 200];
        for _ in 0..10 {
            audio.extend(noise(sr / 20, 0.02, &mut seed));
            audio.extend(noise(sr / 20, 0.04, &mut seed));
        }
        let mut seg = Segmenter::new(sr as u32, SegmenterConfig::default());
        let mut found = Vec::new();
        seg.push(&audio, &mut found);
        seg.flush(&mut found);
        assert!(found.is_empty());
        assert!(seg.floor_db() > -45.0);
    }

    #[test]
    fn silence_and_steady_noise_trigger_nothing() {
        let mut seed = 3;
        for amp in [0.0, 0.01, 0.2] {
            let mut seg = Segmenter::new(48_000, SegmenterConfig::default());
            let mut found = Vec::new();
            seg.push(&noise(48_000 * 3, amp, &mut seed), &mut found);
            seg.flush(&mut found);
            assert!(found.is_empty(), "amp {amp}");
        }
    }
}
