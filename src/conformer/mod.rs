//! Free-form speech recognition with a small Conformer-CTC network.
//!
//! The network architecture and weights are NVIDIA's `stt_en_conformer_ctc_small`
//! (13 million parameters, CC-BY-4.0); this module is an independent Rust implementation
//! of its inference. Audio in, lower-case English text + word timestamps & confidences out.

#[cfg(feature = "context-model")]
mod context;
#[cfg(feature = "noise-suppression")]
mod denoise;
mod mel;
mod net;
#[cfg(feature = "enhanced-decoding")]
mod refine;
#[cfg(feature = "speaker-separation")]
pub(crate) mod separate;
mod weights;

pub use mel::{MelFrontEnd, N_MELS, SAMPLE_RATE};
pub use net::Encoder;

use weights::Weights;

/// Which signal the decoder is reading. A voice mask can leave a faint
/// copy of another speaker, so the two masked modes vary the retry level.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum PassAudio {
    Original,
    Enrolled,
    Automatic,
}

const D_MODEL: usize = 176;
const HEADS: usize = 4;
/// Each encoder output frame spans 4 mel frames (4 × 10 ms = 40 ms).
pub const FRAME_SECONDS: f64 = 0.04;
/// SentencePiece marks the start of a word with this character.
const WORD_START: char = '\u{2581}';

/// Longest stretch of audio transcribed in one pass, in seconds. Longer recordings are cut at
/// pauses first: the network was trained on short utterances, every pass normalises its
/// features over its whole length, and the cost of attention grows with the square of the
/// length. On six recordings of about 135 s each (813 s of LibriSpeech test-clean), one pass
/// per recording gave 3.27% WER at 3.9× real time; passes cut at pauses give 2.90% at 12.7×.
pub const MAX_PASS_SECONDS: usize = 24;
/// A cut is made no earlier than this far into a pass, so passes stay long enough for context.
const MIN_PASS_SECONDS: usize = 12;
/// The cut goes in the middle of the quietest stretch of this many 10 ms blocks.
const CUT_BLOCKS: usize = 20;

/// Splits 16 kHz audio into the passes it is transcribed in: consecutive ranges covering all of
/// it, each at most [`MAX_PASS_SECONDS`] long, with every cut placed in the quietest 200 ms
/// between 12 and 24 seconds into the pass (normally a pause between words). Audio of up to
/// 24 seconds is a single pass.
pub fn pass_ranges(samples: &[f32]) -> Vec<std::ops::Range<usize>> {
    split_passes(samples, false)
}

pub(crate) fn split_passes(
    samples: &[f32],
    prefer_short_tail: bool,
) -> Vec<std::ops::Range<usize>> {
    const BLOCK: usize = SAMPLE_RATE as usize / 100;
    let max_len = MAX_PASS_SECONDS * SAMPLE_RATE as usize;
    let mut ranges = Vec::new();
    let mut start = 0;
    if samples.len() > max_len {
        // Running total of block energies, so any stretch's energy is one subtraction.
        let mut total = vec![0.0f64; 1];
        for block in samples.chunks(BLOCK) {
            let e: f64 = block
                .iter()
                .filter(|v| v.is_finite())
                .map(|&v| v as f64 * v as f64)
                .sum();
            total.push(total[total.len() - 1] + e);
        }
        while samples.len() - start > max_len {
            let first = (start + MIN_PASS_SECONDS * SAMPLE_RATE as usize) / BLOCK;
            let last = (start + max_len) / BLOCK - CUT_BLOCKS;
            let quietest = (first..=last)
                .min_by(|&a, &b| {
                    let ea = total[a + CUT_BLOCKS] - total[a];
                    let eb = total[b + CUT_BLOCKS] - total[b];
                    let order = ea.total_cmp(&eb);
                    if !prefer_short_tail || !order.is_eq() {
                        return order;
                    }
                    // A later, equally quiet pause can leave a final turn
                    // short enough to decode in one piece. Keep the earliest
                    // cut once the rest already fits.
                    let excess = |i| {
                        samples
                            .len()
                            .saturating_sub((i + CUT_BLOCKS / 2) * BLOCK + max_len)
                    };
                    excess(a).cmp(&excess(b))
                })
                .unwrap_or(first);
            let cut = (quietest + CUT_BLOCKS / 2) * BLOCK;
            ranges.push(start..cut);
            start = cut;
        }
    }
    ranges.push(start..samples.len());
    ranges
}

pub struct Conformer {
    front_end: MelFrontEnd,
    pub(crate) encoder: Encoder,
    vocab: Vec<String>,
}

/// One recognised word piece and the output frame (40 ms each) where it was emitted.
#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    pub id: usize,
    pub frame: usize,
}

/// One recognised word with its start/end timestamps (seconds) and CTC confidence (`0.0..=1.0`).
#[derive(Clone, Debug, PartialEq)]
pub struct WordTiming {
    pub word: String,
    pub start: f64,
    pub end: f64,
    pub confidence: f64,
}

/// Full transcription of an audio clip or utterance.
#[derive(Clone, Debug, PartialEq)]
pub struct Transcript {
    pub text: String,
    pub words: Vec<WordTiming>,
    pub duration: f64,
    pub confidence: f64,
}

#[derive(Clone, Copy, Debug)]
struct TokenSpan {
    id: usize,
    start_frame: usize,
    end_frame: usize,
    peak_prob: f32,
}

// Ordinary callers use the local encoder, which never suspends. Only the
// optional WebGPU host polls an inference again after its dispatch completes.
fn local<F: std::future::Future>(future: F) -> F::Output {
    use std::task::{Context, Poll, Waker};
    match std::pin::pin!(future).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(result) => result,
        Poll::Pending => unreachable!("local encoder cannot suspend"),
    }
}

impl Conformer {
    /// Loads a weight file written by `tools/export_conformer.py`.
    pub fn from_bytes(bytes: &[u8]) -> Result<Conformer, String> {
        let mut weights = Weights::from_bytes(bytes)?;
        let filterbank = weights.take("fb", N_MELS * 257)?;
        let window = weights.take("window", 400)?;
        let vocab = std::mem::take(&mut weights.vocab);
        let classes = vocab.len() + 1;
        Ok(Conformer {
            front_end: MelFrontEnd::new(filterbank, &window)?,
            encoder: Encoder::load(&mut weights, D_MODEL, HEADS, classes)?,
            vocab,
        })
    }

    pub fn vocab(&self) -> &[String] {
        &self.vocab
    }

    /// Normalised log-mel features (`frames × 80`) for 16 kHz samples.
    pub fn features(&self, samples: &[f32]) -> (Vec<f32>, usize) {
        self.front_end.features(samples)
    }

    /// Log-probabilities over word pieces for precomputed features
    /// (`frames_out × (pieces + 1)`, blank last).
    pub fn log_probs_from_features(&self, features: &[f32], frames: usize) -> (Vec<f32>, usize) {
        self.encoder.log_probs(features, frames)
    }

    async fn infer_path(&self, samples: &[f32]) -> (Vec<f32>, Vec<usize>) {
        let (features, frames) = self.features(samples);
        #[cfg(all(feature = "webgpu", target_arch = "wasm32"))]
        let log_probs = if crate::wasm::gpu::active() && frames > 0 {
            let t = Encoder::output_frames(frames);
            let mut logits = crate::wasm::gpu::dispatch(
                features, self.encoder.positions(t), t * self.encoder.classes,
            ).await;
            self.encoder.log_softmax(&mut logits);
            logits
        } else {
            self.encoder.log_probs(&features, frames).0
        };
        #[cfg(not(all(feature = "webgpu", target_arch = "wasm32")))]
        let log_probs = self.encoder.log_probs(&features, frames).0;
        let path = log_probs
            .chunks_exact(self.encoder.classes)
            .map(|row| {
                (0..row.len())
                    .max_by(|&a, &b| row[a].total_cmp(&row[b]))
                    .unwrap()
            })
            .collect();
        (log_probs, path)
    }

    async fn decode_spans(&self, samples: &[f32], hints: &[String], source: PassAudio) -> Vec<TokenSpan> {
        // Even a constant signal can produce "okay". Check for variation
        // instead of imposing an amplitude cutoff on very quiet speech.
        let mut finite = samples.iter().copied().filter(|s| s.is_finite());
        let Some(first) = finite.next() else {
            return Vec::new();
        };
        if !finite.any(|s| s != first) {
            return Vec::new();
        }
        // Keep raw feature extraction available for reference comparisons.
        #[cfg(not(feature = "enhanced-decoding"))]
        let ((log_probs, path), frame_offset) = {
            let _ = (hints, source);
            (self.infer_path(samples).await, 0)
        };
        #[cfg(feature = "enhanced-decoding")]
        let ((log_probs, path), frame_offset) = {
            let (audio, offset) = refine::trim_padding(samples);
            (self.decode_path(audio, hints, source).await, offset)
        };

        // Compute timings and confidence from the chosen path, including any substitutions.
        let classes = self.encoder.classes;
        let blank = classes - 1;
        let mut spans: Vec<TokenSpan> = Vec::new();
        let mut previous = blank;
        for (frame, (row, best)) in log_probs.chunks_exact(classes).zip(path).enumerate() {
            let frame = frame + frame_offset;
            if best != blank {
                let prob = row[best].exp().clamp(0.0, 1.0);
                if best != previous {
                    spans.push(TokenSpan {
                        id: best,
                        start_frame: frame,
                        end_frame: frame + 1,
                        peak_prob: prob,
                    });
                } else if let Some(last) = spans.last_mut() {
                    last.end_frame = frame + 1;
                    last.peak_prob = last.peak_prob.max(prob);
                }
            }
            previous = best;
        }
        spans
    }

    /// Recognised word pieces (CTC repeats merged, blanks dropped), from the
    /// whole of `samples` in one pass. For long audio see [`pass_ranges`].
    pub fn pieces(&self, samples: &[f32]) -> Vec<Piece> {
        local(self.decode_spans(samples, &[], PassAudio::Original))
            .into_iter()
            .map(|s| Piece {
                id: s.id,
                frame: s.start_frame,
            })
            .collect()
    }

    /// Joins word pieces into text.
    pub fn text_of(&self, pieces: &[Piece]) -> String {
        self.text_from_ids(pieces.iter().map(|p| p.id))
    }

    fn text_from_ids(&self, ids: impl Iterator<Item = usize>) -> String {
        let mut text = String::new();
        let mut space = false;
        for id in ids {
            let Some(token) = self.vocab.get(id) else {
                continue;
            };
            if token == "<unk>" {
                continue;
            }
            for ch in token.chars() {
                if ch == WORD_START {
                    space = !text.is_empty();
                } else {
                    if space {
                        text.push(' ');
                        space = false;
                    }
                    text.push(ch);
                }
            }
        }
        text
    }

    /// Transcribes 16 kHz mono audio (samples in `-1..1`) into lower-case text. Recordings
    /// longer than [`MAX_PASS_SECONDS`] are transcribed in passes cut at pauses.
    pub fn transcribe(&self, samples: &[f32]) -> String {
        let mut text = String::new();
        for range in pass_ranges(samples) {
            let part = self.text_of(&self.pieces(&samples[range]));
            if !part.is_empty() {
                if !text.is_empty() {
                    text.push(' ');
                }
                text.push_str(&part);
            }
        }
        text
    }

    /// Transcribes 16 kHz mono audio into text, per-word timestamps, and CTC confidences.
    /// Recordings longer than [`MAX_PASS_SECONDS`] are transcribed in passes cut at pauses.
    pub fn transcribe_detailed(&self, samples: &[f32]) -> Transcript {
        self.transcribe_with_hints(samples, &[])
    }

    /// Transcribe 16 kHz mono samples with optional single-word vocabulary hints.
    /// Hints are ignored when the enhanced-decoding feature is disabled.
    pub fn transcribe_with_hints(&self, samples: &[f32], hints: &[String]) -> Transcript {
        local(self.transcribe_async(samples, hints))
    }

    pub(crate) async fn transcribe_async(&self, samples: &[f32], hints: &[String]) -> Transcript {
        let mut text = String::new();
        let mut words = Vec::new();
        for range in pass_ranges(samples) {
            let offset = range.start as f64 / SAMPLE_RATE as f64;
            let pass = self.decode_pass(&samples[range], hints, PassAudio::Original).await;
            if !pass.text.is_empty() {
                if !text.is_empty() {
                    text.push(' ');
                }
                text.push_str(&pass.text);
            }
            words.extend(pass.words.into_iter().map(|w| WordTiming {
                start: w.start + offset,
                end: w.end + offset,
                ..w
            }));
        }
        let confidence = if words.is_empty() {
            0.0
        } else {
            words.iter().map(|w| w.confidence).sum::<f64>() / words.len() as f64
        };
        Transcript {
            text,
            words,
            duration: samples.len() as f64 / SAMPLE_RATE as f64,
            confidence,
        }
    }

    /// Decode a single pass. Untouched solo speech always uses the original signal.
    pub(crate) fn transcribe_pass(&self, samples: &[f32], hints: &[String], source: PassAudio) -> Transcript {
        local(self.decode_pass(samples, hints, source))
    }

    async fn decode_pass(
        &self,
        samples: &[f32],
        hints: &[String],
        source: PassAudio,
    ) -> Transcript {
        let duration = samples.len() as f64 / SAMPLE_RATE as f64;
        if samples.is_empty() {
            return Transcript {
                text: String::new(),
                words: Vec::new(),
                duration: 0.0,
                confidence: 0.0,
            };
        }

        let spans = self.decode_spans(samples, hints, source).await;
        struct RawWord {
            word: String,
            start_frame: usize,
            end_frame: usize,
            prob_sum: f64,
            prob_count: usize,
        }
        let mut raw_words: Vec<RawWord> = Vec::new();
        let mut cur: Option<RawWord> = None;

        for span in &spans {
            let Some(token) = self.vocab.get(span.id) else {
                continue;
            };
            if token == "<unk>" {
                continue;
            }
            let mut touched_cur = false;
            for ch in token.chars() {
                if ch == WORD_START {
                    if let Some(done) = cur.take() {
                        if !done.word.is_empty() {
                            raw_words.push(done);
                        }
                    }
                    touched_cur = false;
                } else {
                    let w = cur.get_or_insert(RawWord {
                        word: String::new(),
                        start_frame: span.start_frame,
                        end_frame: span.end_frame,
                        prob_sum: 0.0,
                        prob_count: 0,
                    });
                    w.word.push(ch);
                    w.end_frame = w.end_frame.max(span.end_frame);
                    touched_cur = true;
                }
            }
            if touched_cur {
                if let Some(w) = cur.as_mut() {
                    w.prob_sum += span.peak_prob as f64;
                    w.prob_count += 1;
                }
            }
        }
        if let Some(done) = cur.take() {
            if !done.word.is_empty() {
                raw_words.push(done);
            }
        }

        let mut words = Vec::with_capacity(raw_words.len());
        let mut prev_end = 0.0f64;
        for (i, rw) in raw_words.iter().enumerate() {
            let next_start_frame = raw_words
                .get(i + 1)
                .map(|nw| nw.start_frame)
                .unwrap_or(usize::MAX);
            // CTC spikes sit on syllable nuclei; give each word a clean non-overlapping span.
            let end_frame = (rw.end_frame + 1)
                .min(next_start_frame.max(rw.end_frame))
                .max(rw.start_frame + 1);
            let mut start = (rw.start_frame as f64 * FRAME_SECONDS)
                .max(prev_end)
                .min(duration);
            let mut end = (end_frame as f64 * FRAME_SECONDS).min(duration);
            if duration > 0.0 && end <= start {
                start = (duration - 0.02).max(prev_end).min(duration);
                end = duration;
            }
            prev_end = end;
            let conf = if rw.prob_count > 0 {
                (rw.prob_sum / rw.prob_count as f64).clamp(0.0, 1.0)
            } else {
                0.0
            };
            words.push(WordTiming {
                word: rw.word.clone(),
                start,
                end,
                confidence: conf,
            });
        }

        let confidence = if words.is_empty() {
            0.0
        } else {
            words.iter().map(|w| w.confidence).sum::<f64>() / words.len() as f64
        };

        Transcript {
            text: words
                .iter()
                .map(|w| w.word.as_str())
                .collect::<Vec<_>>()
                .join(" "),
            words,
            duration,
            confidence,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: usize = SAMPLE_RATE as usize;

    /// Loud noise with digital silence at the given (start second, length in seconds) gaps.
    fn speech_with_gaps(seconds: f32, gaps: &[(f32, f32)]) -> Vec<f32> {
        let mut seed = 9u32;
        (0..(seconds * SR as f32) as usize)
            .map(|i| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let t = i as f32 / SR as f32;
                if gaps.iter().any(|&(at, len)| t >= at && t < at + len) {
                    0.0
                } else {
                    0.3 * ((seed >> 8) as f32 / 8_388_608.0 - 1.0)
                }
            })
            .collect()
    }

    #[test]
    fn later_pause_can_save_a_pass_without_cutting_louder_audio() {
        let x = speech_with_gaps(40., &[(13., 0.4), (18., 0.4)]);
        let regular = pass_ranges(&x);
        assert_eq!(regular.len(), 3);
        let joined = split_passes(&x, true);
        assert_eq!(joined.len(), 2);
        assert_eq!(joined[0].end, joined[1].start);
        assert_eq!(joined[0].end, 18 * SR + SR / 10);
        assert_eq!(joined[1].end, x.len());
        assert!(joined.iter().all(|p| p.len() <= MAX_PASS_SECONDS * SR));

        // Exactly one 200 ms window has zero energy.
        let only_one_pause = speech_with_gaps(40., &[(13., 0.2)]);
        assert_eq!(
            split_passes(&only_one_pause, true),
            pass_ranges(&only_one_pause)
        );
    }

    #[test]
    fn long_audio_is_cut_in_pauses() {
        assert_eq!(pass_ranges(&[]), vec![0..0]);
        let short = vec![0.1f32; MAX_PASS_SECONDS * SR];
        assert_eq!(pass_ranges(&short), vec![0..short.len()]);

        let gaps = [(15.0, 0.4), (31.0, 0.5), (47.5, 0.3)];
        let x = speech_with_gaps(65.0, &gaps);
        let ranges = pass_ranges(&x);
        assert_eq!(ranges.len(), 4, "{ranges:?}");
        assert_eq!(ranges[0].start, 0);
        assert_eq!(ranges[3].end, x.len());
        for (pair, &(at, len)) in ranges.windows(2).zip(&gaps) {
            assert_eq!(pair[0].end, pair[1].start);
            let cut = pair[0].end as f32 / SR as f32;
            assert!(
                cut > at && cut < at + len,
                "cut at {cut} s, gap {at}..{} s",
                at + len
            );
        }
        assert!(ranges.iter().all(|r| r.len() <= MAX_PASS_SECONDS * SR));
    }
}
