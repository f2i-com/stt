//! Cooperative WebGPU host. The JS recognizer owns one instance and serializes
//! calls. Each encoder evaluation (including decoder retries) suspends once,
//! keeping the exact same preprocessing, pass boundaries and decoder as CPU.

use super::{transcript_to_json, HOST};
use crate::{decode_wav, embedded_conformer, mono_16k, Transcript};
use std::cell::{Cell, RefCell};
use std::future::{poll_fn, Future};
use std::pin::Pin;
use std::task::{Context, Poll, Waker};

type Job = Pin<Box<dyn Future<Output = Transcript>>>;

thread_local! {
    static JOB: RefCell<Option<Job>> = const { RefCell::new(None) };
    static ACTIVE: Cell<bool> = const { Cell::new(false) };
}

pub(crate) fn active() -> bool {
    ACTIVE.get()
}

pub(crate) async fn dispatch(features: Vec<f32>, positions: Vec<f32>, len: usize) -> Vec<f32> {
    // The host can write logits into this allocation while the job is
    // suspended. Never retain a JS view across WASM calls (memory can grow).
    let mut logits = vec![0.0; len];
    let mut sent = false;
    poll_fn(|_| {
        if sent {
            return Poll::Ready(());
        }
        sent = true;
        HOST.with_borrow_mut(|h| {
            h.out_bytes.clear();
            for n in [
                features.as_ptr() as usize,
                features.len(),
                positions.as_ptr() as usize,
                positions.len(),
                logits.as_mut_ptr() as usize,
                logits.len(),
            ] {
                h.out_bytes.extend_from_slice(&n.to_le_bytes());
            }
        });
        Poll::Pending
    })
    .await;
    logits
}

#[no_mangle]
pub extern "C" fn stt_gpu_weights() -> i32 {
    // The optional WebGPU shader assumes exactly 4*d feed-forward units.
    if cfg!(feature = "australian-mates") {
        return HOST.with_borrow_mut(|h| h.set_err("Australian Standard uses WASM SIMD"));
    }
    HOST.with_borrow_mut(|h| match embedded_conformer() {
        Ok(model) => {
            h.out_bytes.clear();
            for n in model.encoder.webgpu_layout() {
                h.out_bytes.extend_from_slice(&n.to_le_bytes());
            }
            0
        }
        Err(e) => h.set_err(e),
    })
}

// WAV bytes are supplied via stt_alloc. PCM uses stt_alloc_f32.
#[no_mangle]
pub extern "C" fn stt_gpu_begin(rate: u32) -> i32 {
    HOST.with_borrow_mut(|h| {
        let model = match embedded_conformer() {
            Ok(model) => model,
            Err(e) => return h.set_err(e),
        };
        let samples = if rate == 0 {
            match decode_wav(&h.scratch_in) {
                Ok(audio) => mono_16k(&audio.samples, audio.sample_rate).into_owned(),
                Err(e) => return h.set_err(e),
            }
        } else {
            mono_16k(&h.scratch_f32, rate).into_owned()
        };
        JOB.with_borrow_mut(|slot| {
            *slot = Some(Box::pin(async move {
                model.transcribe_async(&samples, &[]).await
            }));
        });
        0
    })
}

// Returns 1 with features, positions and destination in stt_bytes or 0
// with the complete transcript in stt_json. No host imports are required.
#[no_mangle]
pub extern "C" fn stt_gpu_poll() -> i32 {
    JOB.with_borrow_mut(|slot| {
        let Some(job) = slot else {
            return HOST.with_borrow_mut(|h| h.set_err("no pending transcription"));
        };
        ACTIVE.set(true);
        let status = job.as_mut().poll(&mut Context::from_waker(Waker::noop()));
        ACTIVE.set(false);
        match status {
            Poll::Pending => 1,
            Poll::Ready(transcript) => {
                *slot = None;
                HOST.with_borrow_mut(|h| h.out_json = transcript_to_json(&transcript));
                0
            }
        }
    })
}

#[no_mangle]
pub extern "C" fn stt_gpu_cancel() {
    JOB.with_borrow_mut(|slot| *slot = None);
}
