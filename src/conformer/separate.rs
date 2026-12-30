//! Reference-conditioned speech separation. A pooled reference conditions a
//! temporal network that estimates target magnitude in each time/frequency bin.
//! Reuse the Conformer's weight reader, linear layers and normalization.

use super::net::{LayerNorm, Linear};
use super::weights::Weights;
use crate::fft::Fft;
use std::sync::OnceLock;

const H: usize = 96;
const D: usize = 64;
const N: usize = 512;
const HOP: usize = N / 2;
type Frame = [f32; N];
pub(crate) type Embedding = [f32; H];
pub(crate) type VoicePrint = [f32; D];

struct Residual {
    stride: usize,
    norm: LayerNorm,
    linear: Linear,
}

impl Residual {
    fn load(w: &mut Weights, name: &str, stride: usize, width: usize) -> Result<Self, String> {
        Ok(Self {
            stride,
            norm: LayerNorm::load(w, &format!("{name}.norm"), width)?,
            linear: Linear::load(w, &format!("{name}.linear"), width, 3 * width, true)?,
        })
    }

    fn apply(&self, x: &mut [f32], frames: usize) {
        let mut y = self.norm.apply(x, frames);
        for v in &mut y {
            *v /= 1. + (-*v).exp();
        }
        // Dilated three-tap temporal convolution with zero padding.
        let width = x.len() / frames;
        let mut joined = vec![0.; frames * width * 3];
        for (t, row) in joined.chunks_exact_mut(3 * width).enumerate() {
            for (i, chunk) in row.chunks_exact_mut(width).enumerate() {
                let idx = t + i * self.stride;
                if (self.stride..self.stride + frames).contains(&idx) {
                    let start = (idx - self.stride) * width;
                    chunk.copy_from_slice(&y[start..start + width]);
                }
            }
        }
        let delta = self.linear.apply(&joined, frames);
        for (v, d) in x.iter_mut().zip(delta) {
            *v += d;
        }
    }
}

// A small second encoder shares the spectrum and temporal layer code. Its
// two outputs answer different questions: who is speaking, and is there
// more than one voice? A weak speaker match alone doesn't imply overlap.
struct Verifier {
    input: Linear,
    layers: Vec<Residual>,
    norm: LayerNorm,
    projection: Linear,
    voices: Linear,
}

impl Verifier {
    fn load() -> Result<Self, String> {
        let mut w = Weights::from_bytes(include_bytes!("../../models/voice_filter.bin"))?;
        Ok(Self {
            input: Linear::load(&mut w, "enc.0", D, HOP, true)?,
            layers: (0..4)
                .map(|i| Residual::load(&mut w, &format!("enc.{}", i + 1), 1 << i, D))
                .collect::<Result<_, _>>()?,
            norm: LayerNorm::load(&mut w, "enc.5", D)?,
            projection: Linear::load(&mut w, "proj", D, D * 2, true)?,
            voices: Linear::load(&mut w, "voices", 1, D * 2, true)?,
        })
    }

    fn apply(&self, magnitude: &[f32]) -> (VoicePrint, f32) {
        let frames = magnitude.len() / HOP;
        let x = centered_log_magnitudes(magnitude, 30.);
        let mut hidden = self.input.apply(&x, frames);
        for layer in &self.layers {
            layer.apply(&mut hidden, frames);
        }
        let hidden = self.norm.apply(&hidden, frames);
        let mut pooled = [0.; D * 2];
        pooled[..D].copy_from_slice(&mean::<D>(&hidden));
        for row in hidden.chunks_exact(D) {
            for i in 0..D {
                pooled[D + i] += (row[i] - pooled[i]).powi(2);
            }
        }
        for s in &mut pooled[D..] {
            *s = (*s / frames as f32 + 1e-4).sqrt();
        }
        let print = self.projection.apply(&pooled, 1);
        let norm = dot(&print, &print).sqrt().max(1e-10);
        let overlap = self.voices.apply(&pooled, 1)[0];
        (
            std::array::from_fn(|i| print[i] / norm),
            1. / (1. + (-overlap).exp()),
        )
    }
}

fn log_magnitudes(magnitude: &[f32], scale: f32) -> Vec<f32> {
    let rms = (dot(magnitude, magnitude) / magnitude.len() as f32)
        .sqrt()
        .max(1e-10);
    magnitude
        .iter()
        .map(|x| (1. + scale * x / rms).ln())
        .collect()
}

// Remove the average frequency response of this recording.
fn centered_log_magnitudes(magnitude: &[f32], scale: f32) -> Vec<f32> {
    let mut x = log_magnitudes(magnitude, scale);
    let centre = mean::<HOP>(&x);
    for row in x.chunks_exact_mut(HOP) {
        for (v, m) in row.iter_mut().zip(&centre) {
            *v -= m;
        }
    }
    x
}

fn dot(x: &[f32], y: &[f32]) -> f32 {
    x.iter().zip(y).map(|(a, b)| a * b).sum()
}

pub(crate) fn similarity(a: &Embedding, b: &Embedding) -> f32 {
    dot(a, b) / (dot(a, a) * dot(b, b)).sqrt().max(1e-8)
}

// Track a narrow range of frequencies through time. Each band sees half
// a band on either side, but predicts corrections only for its centre.
const BAND: usize = 16;
const BAND_WIDTH: usize = 24;

struct Subband {
    input: Linear,
    layers: Vec<Residual>,
    norm: LayerNorm,
    output: Linear,
}

impl Subband {
    fn load(w: &mut Weights) -> Result<Self, String> {
        Ok(Self {
            input: Linear::load(w, "local.0", BAND_WIDTH, 4 * BAND, true)?,
            layers: [1, 2, 4, 1]
                .into_iter()
                .enumerate()
                .map(|(i, stride)| {
                    Residual::load(w, &format!("local.{}", i + 1), stride, BAND_WIDTH)
                })
                .collect::<Result<_, _>>()?,
            norm: LayerNorm::load(w, "local.5", BAND_WIDTH)?,
            output: Linear::load(w, "local.6", BAND, BAND_WIDTH, true)?,
        })
    }

    fn correct(&self, spectrum: &[f32], mask: &mut [f32]) {
        let frames = mask.len() / HOP;
        // Every band must read the same full-band prediction. Processing
        // one at a time bounds temporary memory even for long utterances.
        let original = mask.to_vec();
        let mut features = vec![0.; frames * 4 * BAND];
        for band in (0..HOP).step_by(BAND) {
            let start = band.saturating_sub(BAND / 2);
            let end = (band + BAND + BAND / 2).min(HOP);
            let pad = start + BAND / 2 - band;
            features.fill(0.);
            for (t, row) in features.chunks_exact_mut(4 * BAND).enumerate() {
                let bins = t * HOP + start..t * HOP + end;
                for (part, source) in row.chunks_exact_mut(2 * BAND).zip([spectrum, &original]) {
                    part[pad..pad + bins.len()].copy_from_slice(&source[bins.clone()]);
                }
            }
            let mut code = self.input.apply(&features, frames);
            for layer in &self.layers {
                layer.apply(&mut code, frames);
            }
            let delta = self.output.apply(&self.norm.apply(&code, frames), frames);
            for (row, update) in mask.chunks_exact_mut(HOP).zip(delta.chunks_exact(BAND)) {
                for (m, d) in row[band..band + BAND].iter_mut().zip(update) {
                    *m += d;
                }
            }
        }
    }
}

// Learn a correction to the difference of the two masks. With similar
// voices, the two independent predictions can claim the same syllable.
struct Contrast {
    input: Linear,
    layers: Vec<Residual>,
    norm: LayerNorm,
    output: Linear,
    subband: Subband,
}

impl Contrast {
    fn load() -> Result<Self, String> {
        let mut w = Weights::from_bytes(include_bytes!("../../models/speaker_contrast.bin"))?;
        Ok(Self {
            input: Linear::load(&mut w, "globalnet.0", D, 4 * H + HOP, true)?,
            layers: (0..5)
                .map(|i| Residual::load(&mut w, &format!("globalnet.{}", i + 1), 1 << i, D))
                .collect::<Result<_, _>>()?,
            norm: LayerNorm::load(&mut w, "globalnet.6", D)?,
            output: Linear::load(&mut w, "globalnet.7", HOP, D, true)?,
            subband: Subband::load(&mut w)?,
        })
    }

    fn apply(
        &self,
        hidden: &[f32],
        spectrum: &[f32],
        target: &Embedding,
        other: &Embedding,
    ) -> Vec<f32> {
        let net = network();
        let frames = hidden.len() / H;
        let a = net.decode(hidden, target);
        let b = net.decode(hidden, other);
        let difference: Embedding = std::array::from_fn(|i| target[i] - other[i]);
        let mut features = Vec::with_capacity((4 * H + HOP) * frames);
        for (((x, y), h), bins) in a
            .chunks_exact(H)
            .zip(b.chunks_exact(H))
            .zip(hidden.chunks_exact(H))
            .zip(spectrum.chunks_exact(HOP))
        {
            features.extend(x.iter().zip(y).map(|(u, v)| u - v));
            features.extend_from_slice(h);
            features.extend(h.iter().zip(difference).map(|(v, d)| v * d));
            features.extend_from_slice(&difference);
            features.extend_from_slice(bins);
        }
        let mut code = self.input.apply(&features, frames);
        for layer in &self.layers {
            layer.apply(&mut code, frames);
        }
        let mut mask = self.output.apply(&self.norm.apply(&code, frames), frames);
        let fg = net.output.apply(&a, frames);
        let bg = net.output.apply(&b, frames);
        for ((m, x), y) in mask.iter_mut().zip(fg).zip(bg) {
            *m += 0.72 * (x - y);
        }
        self.subband.correct(spectrum, &mut mask);
        mask
    }
}

struct Network {
    verifier: Verifier,
    contrast: Contrast,
    input: Linear,
    encoder: Vec<Residual>,
    encoder_norm: LayerNorm,
    merge: Linear,
    decoder: Vec<Residual>,
    decoder_norm: LayerNorm,
    output: Linear,
    fft: Fft,
    window: Frame,
}

impl Network {
    fn load() -> Result<Self, String> {
        let mut w = Weights::from_bytes(include_bytes!("../../models/speaker_mask.bin"))?;
        let mut blocks = |stem, start, strides: &[usize]| {
            strides
                .iter()
                .enumerate()
                .map(|(i, &s)| Residual::load(&mut w, &format!("{stem}.{}", i + start), s, H))
                .collect::<Result<Vec<_>, String>>()
        };
        let encoder = blocks("encode", 1usize, &[1, 2, 4])?;
        let decoder = blocks("decode", 0, &[1, 2, 4, 8, 16, 1])?;
        Ok(Self {
            verifier: Verifier::load()?,
            contrast: Contrast::load()?,
            input: Linear::load(&mut w, "encode.0", H, HOP, true)?,
            encoder,
            encoder_norm: LayerNorm::load(&mut w, "encode.4", H)?,
            merge: Linear::load(&mut w, "merge", H, H * 3, true)?,
            decoder,
            decoder_norm: LayerNorm::load(&mut w, "decode.6", H)?,
            output: Linear::load(&mut w, "decode.7", HOP, H, true)?,
            fft: Fft::new(N),
            window: std::array::from_fn(|k| {
                ((k as f32 + 0.5) * std::f32::consts::PI / N as f32).sin()
            }),
        })
    }

    fn encode(&self, samples: &[f32]) -> Analysis {
        let frames = samples.len().div_ceil(HOP) + 1;
        let mean = samples.iter().sum::<f32>() / samples.len().max(1) as f32;
        let mut spectrum = Vec::with_capacity(frames);
        let mut magnitude = Vec::with_capacity(frames * HOP);
        for t in 0..frames {
            let mut re = [0.; N];
            let mut im = [0.; N];
            for (k, v) in re.iter_mut().enumerate() {
                if let Some(sample) = samples.get((t * HOP + k).wrapping_sub(HOP)) {
                    *v = (sample - mean) * self.window[k];
                }
            }
            self.fft.forward(&mut re, &mut im);
            for k in 1..=HOP {
                magnitude.push((re[k] * re[k] + im[k] * im[k]).sqrt());
            }
            spectrum.push((re, im));
        }
        Analysis {
            spectrum,
            magnitude,
            len: samples.len(),
        }
    }

    fn encode_magnitudes(&self, magnitude: &[f32]) -> Vec<f32> {
        let frames = magnitude.len() / HOP;
        let features = log_magnitudes(magnitude, 10.);
        let mut hidden = self.input.apply(&features, frames);
        for block in &self.encoder {
            block.apply(&mut hidden, frames);
        }
        self.encoder_norm.apply(&hidden, frames)
    }

    fn decode(&self, hidden: &[f32], reference: &Embedding) -> Vec<f32> {
        let frames = hidden.len() / H;
        let mut merged = Vec::with_capacity(frames * 3 * H);
        for frame in hidden.chunks_exact(H) {
            merged.extend_from_slice(frame);
            merged.extend(frame.iter().zip(reference).map(|(x, y)| x * y));
            merged.extend_from_slice(reference);
        }
        let mut x = self.merge.apply(&merged, frames);
        for block in &self.decoder {
            block.apply(&mut x, frames);
        }
        self.decoder_norm.apply(&x, frames)
    }

    fn logits(&self, hidden: &[f32], reference: &Embedding) -> Vec<f32> {
        self.output
            .apply(&self.decode(hidden, reference), hidden.len() / H)
    }
}

fn network() -> &'static Network {
    static MODEL: OnceLock<Network> = OnceLock::new();
    MODEL.get_or_init(|| Network::load().expect("bundled speaker mask must match its network"))
}

pub(crate) struct Analysis {
    spectrum: Vec<(Frame, Frame)>,
    magnitude: Vec<f32>,
    len: usize,
}

fn mean<const WIDTH: usize>(hidden: &[f32]) -> [f32; WIDTH] {
    let mut v = [0.; WIDTH];
    for row in hidden.chunks_exact(WIDTH) {
        for (x, y) in v.iter_mut().zip(row) {
            *x += y;
        }
    }
    v.map(|x| x / (hidden.len() / WIDTH) as f32)
}

pub(crate) fn reference(samples: &[f32]) -> (Embedding, VoicePrint) {
    let net = network();
    let a = net.encode(samples);
    (
        mean(&net.encode_magnitudes(&a.magnitude)),
        net.verifier.apply(&a.magnitude).0,
    )
}

pub(crate) struct Estimate<'a> {
    pub similarity: f32,
    pub share: f32,
    reference: &'a Embedding,
    logits: Vec<f32>,
    hidden: Vec<f32>,
    analysis: Analysis,
}

// Weight direct subtraction only when the independent masks agree on
// different parts of this turn. The joint model can still use both
// references when the independent masks claim the same syllables.
struct Competitor {
    logits: Vec<f32>,
    weight: f32,
    strength: f32,
}

impl Analysis {
    pub(crate) fn new(samples: &[f32]) -> Self {
        network().encode(samples)
    }

    pub(crate) fn verify(&self, reference: &VoicePrint) -> (f32, f32) {
        let (print, overlap) = network().verifier.apply(&self.magnitude);
        (dot(reference, &print), overlap)
    }

    // A short overlap can be diluted by the rest of a long turn. Check
    // windows of the same length the verifier saw in training (2.048 s),
    // and require confirmation half a second later.
    pub(crate) fn persistent_overlap(&self) -> bool {
        let mut previous = false;
        for window in self.magnitude.windows(128 * HOP).step_by(32 * HOP) {
            let strong = network().verifier.apply(window).1 >= 0.98;
            if previous && strong {
                return true;
            }
            previous = strong;
        }
        false
    }

    pub(crate) fn spectral_similarity(&self, reference: &Embedding) -> f32 {
        let hidden = network().encode_magnitudes(&self.magnitude);
        similarity(reference, &mean(&hidden))
    }

    // Only a clear solo window may serve as the starting point for a new voice.
    pub(crate) fn window_reference(
        &self,
        accepted: &std::ops::Range<f32>,
    ) -> Option<(Embedding, VoicePrint, bool)> {
        let net = network();
        let (print, overlap) = net.verifier.apply(&self.magnitude);
        accepted.contains(&overlap).then(|| {
            (
                mean(&net.encode_magnitudes(&self.magnitude)),
                print,
                overlap < 0.5,
            )
        })
    }

    pub(crate) fn estimate(self, reference: &Embedding) -> Estimate<'_> {
        let net = network();
        let hidden = net.encode_magnitudes(&self.magnitude);
        let embedding = mean::<H>(&hidden);
        let similarity = dot(reference, &embedding)
            / (dot(reference, reference) * dot(&embedding, &embedding))
                .sqrt()
                .max(1e-10);
        let logits = net.logits(&hidden, reference);
        let target = self
            .magnitude
            .iter()
            .zip(&logits)
            .map(|(x, m)| x / (1. + (-m).exp()))
            .sum::<f32>();
        let share = target / self.magnitude.iter().sum::<f32>().max(1e-10);
        Estimate {
            similarity,
            share,
            reference,
            logits,
            hidden,
            analysis: self,
        }
    }
}

impl Estimate<'_> {
    fn masked_reference(&self, mask: &[f32], sign: f32) -> Embedding {
        let net = network();
        let magnitude: Vec<_> = self
            .analysis
            .magnitude
            .iter()
            .zip(mask)
            .map(|(x, m)| x / (1. + (sign * m).exp()))
            .collect();
        // Use the unmasked encoder frames where this speaker dominates
        // to reduce the spectral bias of an estimate from masked audio.
        let mut reference = mean(&net.encode_magnitudes(&magnitude));
        let mut dominant = [0.; H];
        let mut total = 0.;
        for ((part, mix), row) in magnitude
            .chunks_exact(HOP)
            .zip(self.analysis.magnitude.chunks_exact(HOP))
            .zip(self.hidden.chunks_exact(H))
        {
            let weight = (part.iter().sum::<f32>() / mix.iter().sum::<f32>().max(1e-10)).powi(4);
            for (sum, value) in dominant.iter_mut().zip(row) {
                *sum += weight * value;
            }
            total += weight;
        }
        if total > 1e-6 {
            for (value, sum) in reference.iter_mut().zip(dominant) {
                *value = 0.75 * *value + 0.25 * sum / total;
            }
        }
        reference
    }

    pub(crate) fn isolate(
        mut self,
        background: Option<&Embedding>,
        confident_overlap: bool,
    ) -> Vec<f32> {
        let net = network();
        // Only automatic mode supplies a second reference. The original
        // logits have already been used to check target presence and share.
        let competing = background.map(|voice| {
            let logits = net.logits(&self.hidden, voice);
            let mut weight = background_weight(&self.logits, &logits, &self.analysis.magnitude);
            let mixture = mean(&self.hidden);
            let strength = contrast_strength(self.reference, voice, &mixture);
            if let Some(adjusted) =
                focused_reference(self.reference, voice, &mixture, strength, weight)
            {
                self.logits = net.logits(&self.hidden, &adjusted);
                weight += strength * (0.4 - weight);
            }
            Competitor {
                logits,
                weight,
                strength,
            }
        });
        // With similar voices the estimated background can contain parts
        // of foreground words. Rely more on the observed voices and take
        // less away from the foreground during both refinement passes.
        let strength = competing.as_ref().map_or(0., |c| c.strength);
        // Refine both voices together. Keep the enrolled voice as the
        // stronger anchor so the foreground can adapt without taking over.
        // Neither estimated reference persists beyond this utterance.
        let refine = |mask: &[f32]| {
            let bg = self.masked_reference(mask, 1.);
            let fg = self.masked_reference(mask, -1.);
            let mut other = net.logits(&self.hidden, &bg);
            let current = net.logits(&self.hidden, &fg);
            for ((v, target), local) in other.iter_mut().zip(&self.logits).zip(current) {
                let regular = 0.65 * (target + 0.4 * local - *v);
                let similar = 0.70 * target + 0.25 * local - 0.45 * *v;
                *v = regular + strength * (similar - regular);
            }
            if let Some(c) = &competing {
                for (v, x) in other.iter_mut().zip(&c.logits) {
                    *v -= c.weight * x;
                }
            }
            (other, fg, bg)
        };
        let (first, _, _) = refine(&self.logits);
        let (mut contrast, fg, bg) = refine(&first);
        if background.is_some() || confident_overlap {
            // The initial mask can exaggerate differences to reveal a
            // second voice. Anchor the joint estimates to the unmodified
            // speaker, so that exaggeration does not carry into both passes.
            let foreground = self.reference;
            // An enrolled voice or a solo history may have no example of
            // the other speaker. Estimate that voice from the complementary
            // mask, and keep the estimate local to this overlap.
            let target = std::array::from_fn(|i| 0.70 * foreground[i] + 0.30 * fg[i]);
            let other = background.map_or(bg, |voice| {
                std::array::from_fn(|i| 0.55 * voice[i] + 0.45 * bg[i])
            });
            // Changes in individual frequency bins help when the pooled
            // speaker features are nearly identical. Both passes share them.
            let spectrum = centered_log_magnitudes(&self.analysis.magnitude, 10.);
            let joint = net.contrast.apply(&self.hidden, &spectrum, &target, &other);
            for (m, j) in contrast.iter_mut().zip(&joint) {
                *m += 0.8 * (j - *m);
            }
            // Sharpen only the masks used to estimate the two local
            // voices. This keeps uncertain bins out of both profiles
            // while preserving soft gains for reconstructed speech.
            let fg = self.masked_reference(&contrast, -1.8);
            let bg = self.masked_reference(&contrast, 1.8);
            let target = if background.is_some() {
                std::array::from_fn(|i| 0.4 * foreground[i] + 0.6 * fg[i])
            } else {
                std::array::from_fn(|i| 0.5 * (foreground[i] + fg[i]))
            };
            let other = background.map_or(bg, |voice| {
                std::array::from_fn(|i| 0.2 * voice[i] + 0.8 * bg[i])
            });
            let updated = net.contrast.apply(&self.hidden, &spectrum, &target, &other);
            for ((m, old), new) in contrast.iter_mut().zip(joint).zip(updated) {
                *m = 0.3 * old + 0.7 * new;
            }
        }
        // Apply soft gains to both halves of the real spectrum. Conjugate
        // before the forward transform to obtain the inverse's real part.
        let mut out = vec![0.; self.analysis.len];
        for (t, (mut re, mut im)) in self.analysis.spectrum.into_iter().enumerate() {
            re[0] = 0.;
            for k in 1..=HOP {
                let index = t * HOP + k - 1;
                let mask = 1. / (1. + (-contrast[index]).exp());
                let gain = mask.powf(1.3).max(0.01);
                re[k] *= gain;
                im[k] *= -gain;
                re[N - k] = re[k];
                im[N - k] = -im[k];
            }
            net.fft.forward(&mut re, &mut im);
            for (k, v) in re.iter().enumerate() {
                if let Some(sample) = out.get_mut((t * HOP + k).wrapping_sub(HOP)) {
                    *sample += v * net.window[k] / N as f32;
                }
            }
        }
        out
    }
}

// Similar voices can both claim the same sounds. If their masks fail
// to explain different parts of the signal, emphasise what distinguishes
// the target from the current mixture as well as the other voice. Only the
// latter needs evidence that the historical competitor is still present.
// This temporary reference never enters the speaker history.
fn focused_reference(
    target: &Embedding,
    other: &Embedding,
    mixture: &Embedding,
    strength: f32,
    weight: f32,
) -> Option<Embedding> {
    let shared = weight == 0. && target != other && similarity(target, other) > 0.45;
    if strength == 0. && !shared {
        return None;
    }
    // The compact acoustic model benefits from a stronger distinction
    // between the shared spectrum and the foreground reference.
    let mixture_gain = if cfg!(feature = "small-model") {
        1.
    } else {
        0.6
    };
    Some(std::array::from_fn(|i| {
        let v = target[i] + 0.6 * strength * (target[i] - other[i]);
        if shared {
            v + mixture_gain * (target[i] - mixture[i])
        } else {
            v
        }
    }))
}

// The second speaker in the history may have left. Compare the change
// from the target to the current mixture with the change from the target
// to the proposed competitor. Both a plausible direction and similar
// timbre are required. Equal references have no direction.
fn contrast_strength(target: &Embedding, other: &Embedding, mixture: &Embedding) -> f32 {
    let change = |v: &Embedding| std::array::from_fn(|i| v[i] - target[i]);
    let direction = similarity(&change(mixture), &change(other));
    // Avoid displacing a reference that is already distinct. Ease in the
    // correction between cosine similarities of 0.5 and 0.6.
    let timbre = ((similarity(target, other) - 0.5) * 10.).clamp(0., 1.);
    ((direction - 0.3) * 5.).clamp(0., 1.) * timbre
}

// Compare centred masks (2 * sigmoid(logit) - 1), weighting audible
// time-frequency bins more than silence. The overlap detector has already
// established that two voices are likely. This measures how complementary
// the two proposed masks are, independent of overall microphone gain.
fn background_weight(target: &[f32], other: &[f32], magnitude: &[f32]) -> f32 {
    let mut product = 0.;
    let mut power = 0.;
    for ((&a, &b), &level) in target.iter().zip(other).zip(magnitude) {
        let x = (a * 0.5).tanh();
        let y = (b * 0.5).tanh();
        product += x * y * level;
        power += (x * x + y * y) * level;
    }
    let agreement = -2. * product / power.max(1e-6);
    0.30 * (agreement * 4.).clamp(0., 1.)
}

#[cfg(test)]
mod tests {
    use super::{background_weight, contrast_strength, focused_reference, network, BAND, H, HOP};

    #[test]
    fn subband_context_stops_at_spectrum_edges() {
        let mut spectrum = vec![0.; HOP * 4];
        let mut mask = vec![0.; spectrum.len()];
        // Repeat the two edge patterns in the interior, surrounded by
        // zeroes. Neither edge should see bins from an adjacent frame.
        for bin in [0, 3 * BAND] {
            spectrum[HOP + bin] = 2.;
            mask[2 * HOP + bin] = -1.;
        }
        for bin in [HOP - 1, HOP - 3 * BAND - 1] {
            spectrum[2 * HOP + bin] = 1.;
            mask[bin] = 3.;
        }
        network().contrast.subband.correct(&spectrum, &mut mask);
        assert!(mask.iter().all(|x| x.is_finite()));
        for row in mask.chunks_exact(HOP) {
            assert_eq!(&row[..BAND], &row[3 * BAND..4 * BAND]);
            assert_eq!(&row[HOP - BAND..], &row[HOP - 4 * BAND..HOP - 3 * BAND]);
        }
        assert_ne!(mask[HOP], mask[HOP + 6 * BAND]);
    }

    #[test]
    fn shared_mask_uses_the_mixture_without_relying_on_an_absent_rival() {
        let mut target = [0.; H];
        target[0] = 1.;
        let mut other = target;
        other[1] = 1.;
        let mut mixture = target;
        mixture[2] = 0.5;
        let strength = contrast_strength(&target, &other, &mixture);
        assert_eq!(strength, 0.);
        let focused = focused_reference(&target, &other, &mixture, strength, 0.).unwrap();
        assert_eq!(focused[0], target[0]);
        assert_eq!(focused[1], 0.);
        assert_eq!(
            focused[2],
            if cfg!(feature = "small-model") {
                -0.5
            } else {
                -0.3
            }
        );
        assert!(focused_reference(&target, &other, &mixture, strength, 0.3).is_none());
        assert!(focused_reference(&target, &target, &mixture, 0., 0.).is_none());
        other[0] = 0.;
        assert!(focused_reference(&target, &other, &mixture, 0., 0.).is_none());
    }

    #[test]
    fn contrast_needs_a_similar_voice_present_in_the_mixture() {
        let mut target = [0.; H];
        target[0] = 1.;
        let mut other = target;
        other[1] = 1.;
        let mut mixture = target;
        mixture[1] = 0.5;
        assert_eq!(contrast_strength(&target, &other, &mixture), 1.);
        assert_eq!(contrast_strength(&target, &target, &mixture), 0.);
        assert_eq!(contrast_strength(&target, &other, &target), 0.);
        // Movement towards an already distinct voice needs no extra
        // contrast. Strength rises smoothly for similar references.
        other[1] = 3.;
        assert_eq!(contrast_strength(&target, &other, &mixture), 0.);
        other[1] = 1.5;
        let partial = contrast_strength(&target, &other, &mixture);
        assert!(partial > 0. && partial < 1.);
        mixture[1] = -0.5;
        assert_eq!(contrast_strength(&target, &other, &mixture), 0.);
        other[0] = 0.;
        assert_eq!(contrast_strength(&target, &other, &other), 0.);
    }

    #[test]
    fn a_competing_mask_must_explain_different_audio() {
        let a = [3., -3.];
        let b = [-3., 3.];
        assert_eq!(background_weight(&a, &a, &[1., 2.]), 0.);
        assert_eq!(background_weight(&a, &b, &[0., 0.]), 0.);
        assert_eq!(background_weight(&a, &b, &[0.01, 0.02]), 0.30);
        assert_eq!(background_weight(&a, &[3., 3.], &[1., 0.]), 0.);
    }
}
