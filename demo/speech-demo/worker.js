// One speech engine in its own thread, so the page stays responsive while it works.
// The page sends { id, type, ... } and gets { id, value } or { id, problem } back.
import { Problem } from "./problem.js";

// Give up on a download that has gone quiet, however long the whole of it takes.
const STALL_MS = 30_000;

let stt = null;
let tts = null;
let decodeWav = null;
let encodeWav = null;
let exports = null;
let gpuNote = "";
let applied = "";

const memory = () => exports?.memory?.buffer.byteLength ?? null;

async function download({ url, bytes: expected }, report) {
  const quiet = new AbortController();
  let timer;
  const heard = () => {
    clearTimeout(timer);
    timer = setTimeout(() => quiet.abort(), STALL_MS);
  };
  heard();
  try {
    const response = await fetch(url, { signal: quiet.signal });
    if (!response.ok || !response.body) throw new Problem("download", `${response.status} for ${url}`);
    const parts = [];
    let size = 0;
    for (const reader = response.body.getReader(); ;) {
      const { done, value } = await reader.read();
      if (done) break;
      heard();
      parts.push(value);
      size += value.length;
      report(size);
    }
    // A page sent in place of a missing file, or a download cut short, is the wrong size.
    if (!size || (expected && size !== expected)) throw new Problem("download", `${url} is ${size} bytes, not ${expected}`);
    const all = new Uint8Array(size);
    let at = 0;
    for (const part of parts) {
      all.set(part, at);
      at += part.length;
    }
    return all;
  } catch (error) {
    if (error instanceof Problem) throw error;
    throw new Problem(navigator.onLine === false ? "offline" : "download", `${url}: ${quiet.signal.aborted ? "stalled" : error.message}`);
  } finally {
    clearTimeout(timer);
  }
}

async function code(url) {
  try {
    return await import(url);
  } catch (error) {
    throw new Problem(navigator.onLine === false ? "offline" : "download", `${url}: ${error.message}`);
  }
}

/** What the browser actually fetched, including the size on the wire when it says. */
function transfers() {
  return performance.getEntriesByType("resource").map((r) => ({ url: r.name, encoded: r.encodedBodySize, decoded: r.decodedBodySize, transfer: r.transferSize }));
}

const jobs = {
  /** `wasm` and `model` are { url, bytes }, or { ready } with what the page already has. */
  async load({ engine, sdk, wasm, model, gpu }, report) {
    const began = performance.now();
    const files = [wasm, model].filter((f) => f?.url && !f.ready);
    const total = files.reduce((sum, f) => sum + (f.bytes || 0), 0);
    const got = new Map();
    const fetched = (file) => download(file, (size) => {
      got.set(file, size);
      report({ stage: "download", loaded: [...got.values()].reduce((a, b) => a + b, 0), total });
    });
    const [source, modelBytes, api] = await Promise.all([
      wasm.ready ?? fetched(wasm),
      model ? (model.ready ?? fetched(model)) : null,
      code(sdk),
    ]);
    const downloaded = performance.now();
    report({ stage: "start" });

    const engineApi = await api.default(source);
    exports = engineApi.exports;
    if (engine === "stt") {
      ({ decodeWav } = engineApi);
      stt = new engineApi.STT();
      stt.warmup();
    } else {
      ({ encodeWav } = engineApi);
      tts = new engineApi.TTS("male");
      tts.loadOverlay(modelBytes);
      if (gpu && navigator.gpu) {
        // Anything that goes wrong here leaves the CPU path, which needs no extra files.
        try {
          await tts.enableWebGPU(await import(gpu), { onFallback: (why) => { gpuNote = String(why); } });
        } catch (error) {
          gpuNote = error.message;
        }
      }
    }
    const done = performance.now();
    return {
      downloadMs: files.length ? downloaded - began : null, startMs: done - downloaded,
      backend: engine === "stt" ? "cpu" : tts.backend, note: gpuNote, memory: memory(), files: transfers(),
    };
  },

  decode({ bytes }) {
    let clip;
    try {
      clip = decodeWav(bytes);
    } catch (error) {
      throw Problem.from(error, "bad-file");
    }
    return { samples: clip.samples, sampleRate: clip.sampleRate };
  },

  /** `{ samples, sampleRate }` is the same shape for a recording and for a TTS result. */
  transcribe({ samples, sampleRate }) {
    const began = performance.now();
    const result = stt.transcribe({ samples, sampleRate });
    const inferenceMs = performance.now() - began;
    return {
      text: result.text.trim(),
      words: result.words.map(({ word, start, end, confidence }) => ({ word, start, end, confidence })),
      inferenceMs, audioSeconds: samples.length / sampleRate, backend: "cpu", memory: memory(),
    };
  },

  async speak({ text, settings }) {
    const key = JSON.stringify(settings);
    if (key !== applied) {
      // The same reset the studio does, so nothing carries over from the last character.
      tts.configure({ preset: settings.gender, volume: 1, variation: 0.5, folds: false, seed: 0, ...settings });
      applied = key;
    }
    const began = performance.now();
    // speakAsync() reads its text as plain words. Script tags only work in speakScript().
    const speech = await tts.speakAsync(text);
    const inferenceMs = performance.now() - began;
    if (!speech.samples.length) throw new Problem("no-speech");
    return {
      samples: speech.samples, sampleRate: speech.sampleRate, seconds: speech.samples.length / speech.sampleRate,
      wav: encodeWav(speech.samples, speech.sampleRate),
      mouth: {
        duration: speech.duration, visemes: speech.visemes, visemeRate: speech.visemeRate, visemeFields: speech.visemeFields,
        acoustics: speech.acoustics, acousticFields: speech.acousticFields,
      },
      inferenceMs, audioSeconds: speech.samples.length / speech.sampleRate, backend: tts.backend, note: gpuNote, memory: memory(),
    };
  },
};

self.onmessage = async ({ data: { id, type, ...job } }) => {
  try {
    const value = await jobs[type](job, (progress) => self.postMessage({ id, progress }));
    const buffers = [value.samples?.buffer, value.wav?.buffer].filter((b) => b instanceof ArrayBuffer);
    self.postMessage({ id, value }, buffers);
  } catch (error) {
    const { code: why, detail } = Problem.from(error);
    self.postMessage({ id, problem: { code: why, detail } });
  }
};
