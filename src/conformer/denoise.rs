//! Per-utterance suppression of persistent background noise in 16 kHz speech.
//! Estimate its spectrum from quieter frames, then apply a smoothed soft mask.

use crate::fft::Fft;

const N: usize = 512; // 32 ms
const HOP: usize = N / 2;
const BINS: usize = HOP + 1;

/// Leave short commands, clean audio and steady noise alone. Returning None
/// keeps the original samples and avoids a second PCM buffer on these paths.
pub(super) fn suppress(samples: &[f32]) -> Option<Vec<f32>> {
    if samples.len() < 24_000 || samples.iter().any(|s| !s.is_finite()) {
        return None;
    }
    // Rank frames by AC power. A biased microphone alone should not trigger
    // suppression. Non-finite input is handled by the normal mel frontend.
    let mut frames: Vec<_> = samples
        .windows(N)
        .step_by(HOP)
        .enumerate()
        .map(|(i, frame)| {
            let (mut sum, mut power) = (0.0, 0.0);
            for &s in frame {
                sum += s;
                power += s * s;
            }
            (power - sum * sum / N as f32, i)
        })
        .collect();
    let average = frames.iter().map(|f| f.0).sum::<f32>() / frames.len() as f32;
    if !average.is_finite() || average < 1e-9 {
        return None;
    }
    frames.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    let floor = frames[frames.len() / 10].0;
    if floor < average * 0.04 || floor > average * 0.60 {
        return None;
    }

    let fft = Fft::new(N);
    // Half-overlapping sine windows, squared by analysis and synthesis, sum to one.
    let window: [f32; N] =
        std::array::from_fn(|k| ((k as f32 + 0.5) * std::f32::consts::PI / N as f32).sin());
    let mut re = [0.0; N];
    let mut im = [0.0; N];
    let mut noise = [0.0; BINS];
    let quiet = &frames[..frames.len() / 6];
    for &(_, frame) in quiet {
        for k in 0..N {
            re[k] = samples[frame * HOP + k] * window[k];
        }
        im.fill(0.0);
        fft.forward(&mut re, &mut im);
        for k in 0..BINS {
            noise[k] += re[k] * re[k] + im[k] * im[k];
        }
    }
    for power in &mut noise {
        *power = *power / quiet.len() as f32 + 1e-15;
    }
    let total = noise.iter().sum::<f32>();
    if noise.iter().any(|&p| p > 0.25 * total) {
        return None; // A single dominant tone is a poor broadband noise estimate.
    }
    // Hiss concentrated above 2 kHz can mask consonants. Use a narrow
    // three-bin filter and a shorter history there to preserve their onsets.
    let hiss = noise[..64].iter().sum::<f32>() < 0.25 * total;
    let mut previous = [0.0; BINS];
    let mut smooth = [0.0; BINS];
    let mut out = vec![0.0; samples.len()];
    for frame in 0..=samples.len().div_ceil(HOP) {
        // Centre the first frame on sample zero and zero-pad both ends.
        let centre = frame * HOP;
        let lo = HOP.saturating_sub(centre);
        let hi = (samples.len() + HOP - centre).min(N);
        re.fill(0.0);
        im.fill(0.0);
        for k in lo..hi {
            re[k] = samples[centre + k - HOP] * window[k];
        }
        fft.forward(&mut re, &mut im);
        for k in 0..BINS {
            let ratio = (re[k] * re[k] + im[k] * im[k]) / noise[k];
            smooth[k] = 0.6 * ratio + 0.4 * previous[k];
            previous[k] = if hiss { ratio } else { smooth[k] };
        }
        for k in 0..BINS {
            let ratio = if hiss {
                0.5 * smooth[k] + 0.25 * (smooth[k.saturating_sub(1)] + smooth[(k + 1).min(HOP)])
            } else {
                // Widen the averaging band with frequency to reduce isolated
                // musical noise.
                let width = (k / 6).clamp(1, 8);
                let band = &smooth[k.saturating_sub(width)..=(k + width).min(HOP)];
                band.iter().sum::<f32>() / band.len() as f32
            };
            // Use the same gradual transition for both noise types. At six
            // times the noise power the bin retains half its amplitude.
            let gain = (ratio / (ratio + 6.0)).max(0.08);
            // Mirror the real signal's spectrum and conjugate for inverse FFT.
            re[k] *= gain;
            im[k] *= -gain;
            if k != 0 && k != HOP {
                re[N - k] = re[k];
                im[N - k] = -im[k];
            }
        }
        fft.forward(&mut re, &mut im);
        for k in lo..hi {
            out[centre + k - HOP] += re[k] * window[k] / N as f32;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::suppress;

    #[test]
    fn reduces_background_without_moving_the_signal() {
        // Include a partial final hop. A central tone stands in for voicing.
        let mut tone = vec![0.0; 48_137];
        for (i, s) in tone[16_000..32_000].iter_mut().enumerate() {
            *s = 0.1 * (std::f32::consts::TAU * 250.0 * i as f32 / 16_000.0).sin();
        }
        assert!(suppress(&tone).is_none());
        assert!(suppress(&[]).is_none());
        assert!(suppress(&[0.0; 32_000]).is_none());

        // Positive correlation emphasizes lower frequencies, negative adds hiss.
        for sign in [1.0, -1.0] {
            let mut seed = 42u32;
            let mut last = 0.0;
            let mut noisy = tone.clone();
            for s in &mut noisy {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let noise = 0.022 * ((seed >> 8) as f32 / 8_388_608.0 - 1.0);
                *s += noise + sign * last;
                last = noise;
            }
            let filtered = suppress(&noisy).unwrap();
            assert_eq!(filtered.len(), noisy.len());
            assert!(filtered.iter().all(|s| s.is_finite()));
            let power = |x: &[f32]| x.iter().map(|s| s * s).sum::<f32>();
            // Both backgrounds should drop by at least 10 dB.
            assert!(power(&filtered[..15_000]) < 0.1 * power(&noisy[..15_000]));
            let projection: f32 = tone.iter().zip(&filtered).map(|(a, b)| a * b).sum();
            assert!(projection > 0.95 * power(&tone));
            *noisy.last_mut().unwrap() = f32::NAN;
            assert!(suppress(&noisy).is_none());
        }
    }
}
