//! Text-independent voice matching for microphone filtering.
//! This cannot authenticate a person or distinguish a replay.
//! A profile contains statistics of one speaker's speech, without the recording.
//! Match one speaker at a time. A mixture has no single speaker identity.

use crate::frontend::{FrontEnd, FrontEndConfig};

const RATE: usize = 16_000;
const DIM: usize = 24;
const MAX_SAMPLES: usize = RATE * 30;
const MIN_ACTIVE: usize = 40;
const MAGIC: &[u8; 8] = b"STVP\x01\0\0\0";
pub(crate) const PROFILE_BYTES: usize = 16 + 4 * (DIM + DIM * (DIM + 1) / 2);

// Rough cepstral centre and scale for English speech with this frontend.
// First coefficients vary much more with phoneme and recording conditions.
const CENTRE: [f32; DIM] = [
    4., -2., 2., -2., -1., -1., -1., -0.25, -0.25, -0.25, -0.25, -0.25, 0., -0.5, -0.5, -0.5, -0.5,
    -0.5, -0.5, -0.5, -0.5, -0.5, -0.25, -0.25,
];
const SCALE: [f32; DIM] = [
    10., 5., 4.5, 3.5, 3., 2.5, 2.25, 2., 1.75, 1.5, 1.5, 1.5, 1.5, 1.25, 1.25, 1.25, 1.25, 1.25,
    1.25, 1.25, 1.25, 1.25, 1.25, 1.25,
];

#[derive(Clone)]
pub(crate) struct SpeakerProfile {
    mean: [f32; DIM],
    precision: Vec<f32>,
    pitch: f32,    // log2 Hz
    active: usize, // 10 ms hops
}

// Normalized autocorrelation at 4 kHz over a 30 ms frame. Prefer shorter
// periods slightly so a multiple of the true period does not win a close tie.
fn pitch(frame: &[f32]) -> Option<f32> {
    let mut x = [0.; 120];
    let mut sum = 0.;
    for (bin, group) in x.iter_mut().zip(frame.chunks_exact(4)) {
        *bin = group.iter().sum();
        sum += *bin;
    }
    for bin in &mut x {
        *bin -= sum / 120.;
    }
    let mut corr = [0.; 65];
    for lag in 9..=64 {
        let (mut cross, mut power) = (0., 0.);
        for (&a, &b) in x[lag..].iter().zip(&x) {
            cross += a * b;
            power += a * a + b * b;
        }
        corr[lag] = 2. * cross / (power + 1e-10);
    }
    let mut best = 0.5;
    let mut f = None;
    for lag in 10..64 {
        let (a, b, c) = (corr[lag - 1], corr[lag], corr[lag + 1]);
        let score = b - 0.0015 * lag as f32;
        if b > a && b >= c && score > best {
            let fine = lag as f32 + 0.5 * (a - c) / (a - 2. * b + c);
            f = Some((4000. / fine).log2());
            best = score;
        }
    }
    f
}

// Symmetric positive definite matrices have positive elimination pivots.
// Reuse this check when reading a saved profile.
fn inverse(mut a: Vec<f32>) -> Option<Vec<f32>> {
    let mut result = vec![0.; DIM * DIM];
    for i in 0..DIM {
        result[i * DIM + i] = 1.;
    }
    for i in 0..DIM {
        let row = i * DIM;
        let pivot = a[row + i];
        if !pivot.is_finite() || pivot <= 1e-6 {
            return None;
        }
        for k in 0..DIM {
            a[row + k] /= pivot;
            result[row + k] /= pivot;
        }
        for j in 0..DIM {
            if i == j {
                continue;
            }
            let other = j * DIM;
            let factor = a[other + i];
            for k in 0..DIM {
                a[other + k] -= factor * a[row + k];
                result[other + k] -= factor * result[row + k];
            }
        }
    }
    Some(result)
}

impl SpeakerProfile {
    pub(crate) fn enroll(samples: &[f32]) -> Result<Self, String> {
        if samples.len() < RATE {
            return Err("speaker enrollment needs at least one second of speech".into());
        }
        Self::extract(samples, MIN_ACTIVE, 20)
            .ok_or_else(|| "not enough clear speech to enroll a speaker".into())
    }

    fn extract(samples: &[f32], min_active: usize, min_voiced: usize) -> Option<Self> {
        let samples = &samples[..samples.len().min(MAX_SAMPLES)];
        if samples.len() < 2400 {
            return None;
        }
        let dc = (samples.iter().map(|&s| f64::from(s)).sum::<f64>() / samples.len() as f64) as f32;
        let peak = samples.iter().fold(0.0f32, |m, &s| m.max((s - dc).abs()));
        if !dc.is_finite() || !peak.is_finite() || peak < 1e-5 {
            return None;
        }
        let samples: Vec<_> = samples.iter().map(|s| (s - dc) / peak).collect();
        let fe = FrontEnd::new(
            RATE as u32,
            &FrontEndConfig {
                win_ms: 30.,
                hop_ms: 10.,
                n_mel: 48,
                n_cep: DIM,
                f_lo: 60.,
                f_hi: 7500.,
                ..Default::default()
            },
        );
        let features = fe.analyze(&samples);
        let mut levels = features.level_db.clone();
        levels.sort_unstable_by(f32::total_cmp);
        // Use a high percentile instead of the loudest instant to resist clicks.
        let loud = levels[levels.len() * 95 / 100];
        if loud - levels[levels.len() / 10] < 1.5 {
            return None; // Sustained tone or steady background.
        }
        let cutoff = loud - 20.;
        let mut mean = [0.; DIM];
        let mut covariance = vec![0.; DIM * DIM];
        let mut pitches = Vec::new();
        let mut active = 0;
        for i in 0..features.n {
            if features.level_db[i] < cutoff {
                continue;
            }
            let start = i * fe.hop_samples();
            if let Some(p) = pitch(&samples[start..start + fe.win_samples()]) {
                pitches.push(p);
            }
            active += 1;
            let frame = features.cep_row(i);
            for (k, &x) in frame.iter().enumerate() {
                mean[k] += x;
                for (j, &y) in frame[..=k].iter().enumerate() {
                    covariance[k * DIM + j] += x * y;
                }
            }
        }
        if active < min_active || pitches.len() < min_voiced.max(active / 10) {
            return None;
        }
        for m in &mut mean {
            *m /= active as f32;
        }
        let mut variance = 0.;
        for i in 0..DIM {
            for j in 0..=i {
                let cov = (covariance[i * DIM + j] / active as f32 - mean[i] * mean[j])
                    / (SCALE[i] * SCALE[j]);
                covariance[i * DIM + j] = cov;
                covariance[j * DIM + i] = cov;
            }
            variance += covariance[i * DIM + i];
            // Stabilize the inverse for clips with few different sounds.
            covariance[i * DIM + i] += 0.4;
        }
        if variance < 1.0 {
            return None;
        }
        for i in 0..DIM {
            mean[i] = (mean[i] - CENTRE[i]) / SCALE[i];
        }
        let precision = inverse(covariance)?;
        pitches.sort_unstable_by(f32::total_cmp);
        Some(Self {
            mean,
            precision,
            pitch: pitches[pitches.len() / 2],
            active,
        })
    }

    // Compare mean spectral shapes in a metric that downweights directions
    // varying within either voice (e.g. vowels). Compare the off-diagonal
    // correlations separately and give median pitch a smaller tie-breaking vote.
    pub(crate) fn similarity(&self, other: &Self) -> f32 {
        self.compare(other).0
    }

    fn compare(&self, other: &Self) -> (f32, f32) {
        let (mut aa, mut ab, mut bb) = (0., 0., 0.);
        let (mut xx, mut xy, mut yy) = (0., 0., 0.);
        for i in 0..DIM {
            for j in 0..DIM {
                let x = self.precision[i * DIM + j];
                let y = other.precision[i * DIM + j];
                aa += (x + y) * self.mean[i] * self.mean[j];
                ab += (x + y) * self.mean[i] * other.mean[j];
                bb += (x + y) * other.mean[i] * other.mean[j];
                if i != j {
                    xx += x * x;
                    xy += x * y;
                    yy += y * y;
                }
            }
        }
        let cosine_loss =
            |a: f32, b: f32, c: f32| 1.0 - (b / (a * c).max(1e-12).sqrt()).clamp(-1.0, 1.0);
        let n = other.active as f32;
        let shape_loss = cosine_loss(xx, xy, yy);
        let distance = cosine_loss(aa, ab, bb)
            + shape_loss
            + 0.3 * (self.pitch - other.pitch).abs()
            + (aa + bb - 2. * ab).max(0.) / (2. * DIM as f32 * (1. + 50. / n));
        // Shorter utterances provide a noisier estimate of the speaker.
        let allowance = 1.
            + 0.22 * (180. / n).log2().clamp(0., 3.)
            + 0.075 * (280. / self.active as f32).log2().clamp(0., 2.);
        (1. / (1. + distance / (1.15 * allowance)), 1. - shape_loss)
    }

    // A change of microphone can shift the mean spectrum while the
    // correlations between cepstral coefficients remain recognizable.
    // For solo dictation let these correlations break close matches.
    #[cfg(feature = "speaker-separation")]
    pub(crate) fn matches_solo(&self, samples: &[f32], print: f32) -> bool {
        let Some(other) = Self::extract(samples, 8, 3) else {
            return false;
        };
        let (score, shape) = self.compare(&other);
        // A short enrollment does not contain enough variation to use
        // this extra evidence reliably. Keep its original decision.
        if self.active < 300 {
            return print + 2. * score >= 1.43;
        }
        // Correlations become stronger as more active frames are available.
        // Use the shorter observation to calibrate their expected magnitude
        // and taper the adjustment below 1.5 seconds of active speech.
        let n = self.active.min(other.active) as f32;
        let expected = 0.08 + 0.5 * (n / (n + 200.)).sqrt();
        // A brief reply may cover too few phonemes to make weak
        // correlations reliable evidence against the enrolled speaker.
        // Start using negative evidence after one second of active
        // speech, increasing its weight up to four seconds.
        let penalty = 0.2 * ((n - 100.) / 300.).clamp(0., 1.);
        let adjustment = (1.5 * (shape - expected)).min(0.2) * (n / 150.).min(1.);
        print + 2. * score + adjustment.max(-penalty) >= 1.43
    }

    /// Similarity in 0..=1. This is a decision score, not a probability.
    pub(crate) fn score(&self, samples: &[f32]) -> f32 {
        Self::extract(samples, 8, 3).map_or(0., |other| self.similarity(&other))
    }

    pub(crate) fn matches(&self, samples: &[f32]) -> bool {
        self.score(samples) >= 0.5
    }

    /// Save the lower triangle only. Voice profiles are sensitive personal data.
    pub(crate) fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(PROFILE_BYTES);
        bytes.extend_from_slice(MAGIC);
        bytes.extend_from_slice(&(self.active as u32).to_le_bytes());
        bytes.extend_from_slice(&self.pitch.to_le_bytes());
        for x in self.mean {
            bytes.extend_from_slice(&x.to_le_bytes());
        }
        for i in 0..DIM {
            for j in 0..=i {
                bytes.extend_from_slice(&self.precision[i * DIM + j].to_le_bytes());
            }
        }
        bytes
    }

    pub(crate) fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        const INVALID: &str = "invalid speaker profile";
        if bytes.len() != PROFILE_BYTES || !bytes.starts_with(MAGIC) {
            return Err(INVALID.into());
        }
        let active = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
        let mut values = bytes[12..]
            .chunks_exact(4)
            .map(|v| f32::from_le_bytes(v.try_into().unwrap()));
        let pitch = values.next().unwrap();
        if !(MIN_ACTIVE..=MAX_SAMPLES / 160).contains(&active) || !(5.9..=8.8).contains(&pitch) {
            return Err(INVALID.into());
        }
        let mean = std::array::from_fn(|_| values.next().unwrap());
        if !mean.iter().all(|x| x.abs() < 100.) {
            return Err(INVALID.into());
        }
        let mut precision = vec![0.; DIM * DIM];
        for i in 0..DIM {
            for j in 0..=i {
                let value = values.next().unwrap();
                if !value.is_finite() || value.abs() > 2.51 {
                    return Err(INVALID.into());
                }
                precision[i * DIM + j] = value;
                precision[j * DIM + i] = value;
            }
        }
        inverse(precision.clone()).ok_or(INVALID)?;
        Ok(Self {
            mean,
            precision,
            pitch,
            active,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn speech() -> Vec<f32> {
        crate::wav::decode_wav(include_bytes!("../tests/data/henry.wav"))
            .unwrap()
            .samples
    }

    #[test]
    fn speaker_round_trip_keeps_a_match_across_level_changes() {
        let samples = speech();
        let profile = SpeakerProfile::enroll(&samples).unwrap();
        assert!(profile.matches(&samples));
        let bytes = profile.to_bytes();
        assert_eq!(bytes.len(), PROFILE_BYTES);
        let restored = SpeakerProfile::from_bytes(&bytes).unwrap();
        assert_eq!(restored.to_bytes(), bytes);
        let quiet: Vec<_> = samples.iter().map(|s| 0.1 + s * 0.001).collect();
        assert!(restored.score(&quiet) > 0.95);
        assert!(!restored.matches(&[]));
        assert!(!restored.matches(&vec![0.; RATE]));
    }

    #[test]
    fn enrollment_requires_enough_voiced_speech() {
        assert!(SpeakerProfile::enroll(&speech()[..RATE / 2]).is_err());
        for x in [0., 0.4, f32::NAN, f32::INFINITY] {
            assert!(SpeakerProfile::enroll(&vec![x; RATE]).is_err());
        }
        let tone: Vec<_> = (0..RATE).map(|i| (0.04 * i as f32).sin()).collect();
        assert!(SpeakerProfile::enroll(&tone).is_err());
    }

    #[cfg(feature = "speaker-separation")]
    #[test]
    fn solo_speech_can_survive_a_change_in_spectral_balance() {
        let samples = speech().repeat(3);
        let mut profile = SpeakerProfile::enroll(&samples).unwrap();
        assert!(profile.active >= 300);
        // Simulate a different frequency response at enrollment. It changes
        // the cepstral means but leaves the within-speaker variation intact.
        for value in profile.mean.iter_mut().skip(1).step_by(3) {
            *value += 1.;
        }
        let score = profile.score(&samples);
        // A borderline print can be corroborated, a clear mismatch cannot.
        let borderline = 1.35 - 2. * score;
        assert!((-1.0..=1.).contains(&borderline));
        assert!(profile.matches_solo(&samples, borderline));
        assert!(!profile.matches_solo(&samples, borderline - 0.2));
        assert!(!profile.matches_solo(&vec![0.; RATE], 1.));
        assert_eq!(profile.score(&samples), score);
    }

    #[cfg(feature = "speaker-separation")]
    fn uncorrelated_profile(samples: &[f32]) -> SpeakerProfile {
        let mut profile = SpeakerProfile::enroll(samples).unwrap();
        assert!(profile.active >= 300);
        for i in 0..DIM {
            for j in 0..DIM {
                if i != j {
                    profile.precision[i * DIM + j] = 0.;
                }
            }
        }
        profile
    }

    #[cfg(feature = "speaker-separation")]
    #[test]
    fn unrelated_cepstral_variation_can_veto_a_borderline_print() {
        let samples = speech().repeat(3);
        let profile = uncorrelated_profile(&samples);
        let borderline = 1.47 - 2. * profile.score(&samples);
        assert!((-1.0..=1.).contains(&borderline));
        assert!(!profile.matches_solo(&samples, borderline));
        assert!(profile.matches_solo(&samples, borderline + 0.2));
    }

    #[cfg(feature = "speaker-separation")]
    #[test]
    fn a_short_reply_needs_less_evidence_from_cepstral_correlations() {
        let samples = speech().repeat(5);
        let profile = uncorrelated_profile(&samples);
        let short = &samples[..RATE];
        let print = 1.45 - 2. * profile.score(short);
        assert!((-1.0..=1.).contains(&print));
        assert!(profile.matches_solo(short, print));
        assert!(!profile.matches_solo(short, print - 0.1));

        // With sustained speech the disagreement can outweigh a slight
        // match, while a clear match is still accepted.
        let print = 1.55 - 2. * profile.score(&samples);
        assert!((-1.0..=1.).contains(&print));
        assert!(!profile.matches_solo(&samples, print));
        assert!(profile.matches_solo(&samples, print + 0.1));
    }

    #[test]
    fn damaged_profiles_are_refused() {
        let good = SpeakerProfile::enroll(&speech()).unwrap().to_bytes();
        for n in [0, 4, PROFILE_BYTES - 1] {
            assert!(SpeakerProfile::from_bytes(&good[..n]).is_err());
        }
        let mut long = good.clone();
        long.push(0);
        assert!(SpeakerProfile::from_bytes(&long).is_err());
        for offset in [0, 4, 8, 12, 16, 16 + 4 * DIM, PROFILE_BYTES - 4] {
            let mut damaged = good.clone();
            damaged[offset..offset + 4].copy_from_slice(&f32::NAN.to_le_bytes());
            assert!(SpeakerProfile::from_bytes(&damaged).is_err());
        }
        let mut singular = good;
        singular[16 + 4 * DIM..].fill(0);
        assert!(SpeakerProfile::from_bytes(&singular).is_err());
    }
}
