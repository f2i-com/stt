// Score the packaged WASM on the same local test-clean WAVs as examples/bench.rs.
// node tools/bench_wasm.mjs [--small] [--auto] [--mixtures | --similar] [n=100] [threads=4]
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { availableParallelism } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { Worker, isMainThread, parentPort, workerData } from "node:worker_threads";
import { decodeWav, initSync, STT } from "../pkg/stt.js";

const root = fileURLToPath(new URL("../", import.meta.url));
const dir = path.join(process.env.STT_DATA || path.join(root, "data"), "librispeech_wav");

function option(key, fallback) {
  const arg = process.argv.find(a => a.startsWith(key + "="));
  if (!arg) return fallback;
  const value = Number(arg.slice(key.length + 1));
  if (!Number.isSafeInteger(value) || value < 1) throw new Error("Invalid " + arg);
  return value;
}

function words(text) {
  return text.toLowerCase().split(/[^a-z0-9']+/).map(w => w.replace(/^'+|'+$/g, "")).filter(Boolean);
}

function distance(reference, hypothesis) {
  const costs = Array.from({ length: hypothesis.length + 1 }, (_, j) => j);
  for (const word of reference) {
    let diagonal = costs[0]++;
    for (let j = 0; j < hypothesis.length; j++) {
      const cost = Math.min(costs[j] + 1, costs[j + 1] + 1, diagonal + (word !== hypothesis[j]));
      diagonal = costs[j + 1];
      costs[j + 1] = cost;
    }
  }
  return costs.at(-1);
}

// Pool word counts across recordings. Averaging per-file WER would give a
// short sentence the same weight as a long one.
function summarize(rows) {
  const errors = rows.reduce((sum, row) => sum + row.errors, 0);
  const total = rows.reduce((sum, row) => sum + row.total, 0);
  return { errors, total, count: rows.length };
}

function report(label, { errors, total, count }, mixtures) {
  assert(total > 0, "Expected at least one reference word");
  console.log(label, (100 * errors / total).toFixed(2) + "% WER",
    errors, "errors in", total, mixtures ? "target words across" : "words across", count, "recordings");
}

// One complete recording per case. The recognizer has to find the pauses.
// Only the scorer uses the start time of the final equal-RMS mixture.
function conversation(stt, ids) {
  const read = id => {
    const wav = decodeWav(readFileSync(path.join(dir, id + ".wav")));
    if (wav.sampleRate !== 16000) throw new Error("Expected 16 kHz audio for " + id);
    return wav.samples;
  };
  const [target, other, ...turns] = ids;
  const mixed = read(target);
  const noise = read(other);
  const n = Math.min(mixed.length, noise.length);
  const start = Math.floor((noise.length - n) / 2);
  const part = noise.subarray(start, start + n);
  const energy = samples => samples.reduce((sum, x) => sum + x * x, 0);
  const gain = Math.sqrt(energy(mixed) / energy(part));
  if (!Number.isFinite(gain)) throw new Error("Empty interfering signal for " + other);
  const offset = Math.floor((mixed.length - n) / 2);
  for (let i = 0; i < n; i++) mixed[offset + i] += gain * part[i];
  const peak = mixed.reduce((p, x) => Math.max(p, Math.abs(x)), 1);
  for (let i = 0; i < mixed.length; i++) mixed[i] /= peak;

  const context = turns.map(id => read(id).subarray(0, 4 * 16000));
  const pause = 16000 * 0.8;
  const length = context.reduce((sum, x) => sum + x.length + pause, 0);
  const audio = new Float32Array(length + mixed.length);
  let at = 0;
  for (const turn of context) {
    audio.set(turn, at);
    at += turn.length + pause;
  }
  audio.set(mixed, at);
  const boundary = (at - pause / 2) / 16000;
  return stt.transcribe(audio, 16000).words
    .filter(w => (w.start + w.end) / 2 >= boundary)
    .map(w => w.word).join(" ");
}

if (isMainThread) {
  const file = process.argv.includes("--small") ? "stt-small.wasm" : "stt.wasm";
  const auto = process.argv.includes("--auto");
  const module = await WebAssembly.compile(readFileSync(path.join(root, "pkg", file)));
  const transcripts = readFileSync(path.join(dir, "transcripts.tsv"), "utf8").trim().split(/\r?\n/);
  const similar = process.argv.includes("--similar");
  if (similar && process.argv.includes("--mixtures")) {
    throw new Error("Select either --similar or --mixtures");
  }
  const mixtures = similar || process.argv.includes("--mixtures");
  const manifest = similar ? "similar.tsv" : "automatic.tsv";
  const lines = mixtures
    ? readFileSync(path.join(root, "tests/data", manifest), "utf8").trim().split(/\r?\n/)
    : transcripts;
  const labels = mixtures ? new Map(transcripts.map(row => row.split("\t"))) : null;
  // A partial run samples the entire list so it doesn't only cover the first few readers.
  const count = Math.min(option("n", lines.length), lines.length);
  const threads = Math.min(option("threads", Math.min(availableParallelism(), 4)), count);
  const groups = Array.from({ length: threads }, () => []);
  for (let i = 0; i < count; i++) {
    groups[i % threads].push(lines[Math.floor(i * lines.length / count)]);
  }
  const batches = await Promise.all(groups.map(rows => new Promise((resolve, reject) => {
    const worker = new Worker(new URL(import.meta.url), { workerData: { rows, module, auto, labels } });
    worker.once("message", resolve);
    worker.once("error", reject);
    worker.once("exit", code => {
      if (code) reject(new Error("Worker exited with code " + code));
    });
  })));
  const scores = batches.flat();
  const all = summarize(scores);
  assert.equal(all.count, count, "Expected one score per recording");
  const label = [file, auto ? "automatic" : "unfiltered", mixtures ? manifest : "solo"].join(" ");
  report(label, all, mixtures);
  if (mixtures) {
    const same = summarize(scores.filter(row => row.group === "same"));
    const cross = summarize(scores.filter(row => row.group === "cross"));
    assert.equal(same.count + cross.count, count);
    assert.equal(same.total + cross.total, all.total);
    assert.equal(same.errors + cross.errors, all.errors);
    if (same.count) report("  Same sex", same, true);
    if (cross.count) report("  Cross sex", cross, true);
    if (similar) {
      // Calibration labels are used for reporting only, after recognition.
      const ids = new Set(readFileSync(path.join(root, "tests/data/closest.txt"), "utf8").trim().split(/\r?\n/));
      const closest = summarize(scores.filter(row => ids.has(row.id)));
      if (count === lines.length) assert.equal(closest.count, ids.size);
      if (closest.count) report("  Closest partner", closest, true);
    }
  }
} else {
  initSync(workerData.module);
  const stt = new STT();
  if (workerData.auto) stt.setAutoSpeaker(true);
  const scores = workerData.rows.map(line => {
    const fields = line.split("\t");
    const group = workerData.labels ? fields.shift() : null;
    if (workerData.labels) assert(group === "same" || group === "cross", "Unknown mixture group " + group);
    // After the group label, the first field always identifies the target.
    const id = fields[0];
    const reference = words(workerData.labels ? workerData.labels.get(id) || "" : fields[1]);
    if (!reference.length) throw new Error("Missing reference for " + line);
    const heard = workerData.labels
      ? conversation(stt, fields)
      : stt.transcribe(readFileSync(path.join(dir, id + ".wav"))).text;
    return { group, id, total: reference.length, errors: distance(reference, words(heard)) };
  });
  stt.free();
  parentPort.postMessage(scores);
}
