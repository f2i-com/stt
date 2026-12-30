// Score the packaged WASM on the same local test-clean WAVs as examples/bench.rs.
// node tools/bench_wasm.mjs [--small | --nano | --large] [--auto | --enrolled] [--mixtures | --similar | --closest-replay | --transfer] [n=100] [threads=4]
// For solo 16 kHz audio: [--manifest=path/to/transcripts.tsv] [--wasm=path] [--stream] [--fillers] [--slang] [--aussie] [--au-hints] [--details] [noise=exercise_bike snr=10]
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { availableParallelism } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { Worker, isMainThread, parentPort, workerData } from "node:worker_threads";
import { decodeWav, initSync, STT } from "../pkg/stt.js";
import { australianHints } from "../demo/au-hints.mjs";
import { clips, mixNoise } from "./speech_samples.mjs";
import { aussieTerms, distance, hesitationScores, slangTerms, termScores, words as normalizedWords } from "../src/word_score.mjs";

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

function read16(file) {
  const wav = decodeWav(readFileSync(file));
  if (wav.sampleRate !== 16000) throw new Error("Expected 16 kHz audio for " + file);
  return wav.samples;
}

function solo(stt, file, noise) {
  const pcm = read16(file);
  const audio = noise ? mixNoise(pcm, noise, workerData.snr) : pcm;
  if (!workerData.stream) return stt.transcribe(audio, 16000).text;
  stt.reset();
  const events = [];
  for (let i = 0; i < audio.length; i += 1024) events.push(...stt.push(audio.subarray(i, i + 1024)));
  events.push(...stt.flush());
  return events.filter(e => e.type === "phrase").map(e => e.text).join(" ");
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

// Report which hesitation words were retained. Keep the same alignment
// tie-break as the aggregate score, even when two fillers are adjacent.
const hesitationWords = ["um", "uh", "ah", "hm", "er"];

// Automatic mode gets one complete recording and must find the pauses.
// Enrolled mode gets earlier solo examples and then just the final turn.
function conversation(stt, ids, replay, enrolled) {
  const read = id => {
    const wav = decodeWav(readFileSync(path.join(dir, id + ".wav")));
    if (wav.sampleRate !== 16000) throw new Error("Expected 16 kHz audio for " + id);
    return wav.samples;
  };
  const [target, other, ...turns] = ids;
  const mixed = read(target);
  const noise = read(other);
  const n = Math.min(mixed.length, noise.length);
  if (replay) {
    const longest = Math.max(mixed.length, noise.length);
    assert(n >= 2 * 16000 && longest <= 15 * 16000 && 10 * n >= 9 * longest,
      `Unexpected replay durations for ${target} and ${other}`);
  }
  const start = Math.floor((noise.length - n) / 2);
  const part = noise.subarray(start, start + n);
  const energy = samples => samples.reduce((sum, x) => sum + x * x, 0);
  const gain = Math.sqrt(energy(mixed) / energy(part));
  if (!Number.isFinite(gain)) throw new Error("Empty interfering signal for " + other);
  const offset = Math.floor((mixed.length - n) / 2);
  for (let i = 0; i < n; i++) mixed[offset + i] += gain * part[i];
  const peak = mixed.reduce((p, x) => Math.max(p, Math.abs(x)), 1);
  for (let i = 0; i < mixed.length; i++) mixed[i] /= peak;

  const solo = id => read(id).subarray(0, 4 * 16000);
  if (enrolled) {
    // Mirror similar_enrolled in src/isolation/benchmark.rs. Speaker IDs
    // select the enrolment audio only. Neither final clip can supply it.
    const reader = id => id.split("-")[0];
    const examples = turns.filter(id => reader(id) === reader(target));
    assert(examples.length && !examples.includes(target) && !examples.includes(other));
    const parts = examples.map(solo);
    const reference = new Float32Array(parts.reduce((n, x) => n + x.length, 0));
    let at = 0;
    for (const part of parts) {
      reference.set(part, at);
      at += part.length;
    }
    stt.clearSpeaker();
    stt.enrollSpeaker(reference, 16000);
    return stt.transcribe(mixed, 16000).text;
  }

  const context = turns.map(solo);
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
  // A missing manifest argument must never silently score the default corpus.
  for (const arg of process.argv.slice(2)) {
    if (!/^--(?:nano|large|small|auto|enrolled|mixtures|similar|closest-replay|transfer|stream|fillers|slang|aussie|au-hints|by-call|details)$/.test(arg)
        && !/^(?:--manifest|--wasm|n|threads|noise|snr)=.+$/.test(arg)) {
      throw new Error("Unexpected benchmark argument: " + arg + ". Use --manifest=path/to/transcripts.tsv for a custom corpus.");
    }
  }
  const modes = ["--mixtures", "--similar", "--closest-replay", "--transfer"].filter(flag => process.argv.includes(flag));
  if (modes.length > 1) throw new Error("Select only one mixture manifest");
  const mixtures = modes.length > 0;
  const similar = modes[0] === "--similar";
  const transfer = modes[0] === "--transfer";
  const replay = modes[0] === "--closest-replay" || transfer;
  const manifest = transfer ? "transfer.tsv" : replay ? "closest-replay.tsv" : similar ? "similar.tsv" : "automatic.tsv";
  const arg = key => process.argv.find(s => s.startsWith(key + "="))?.slice(key.length + 1);
  const editions = ["large", "nano", "small"]
    .filter(id => process.argv.includes("--" + id));
  if (editions.length + Number(!!arg("--wasm")) > 1) throw new Error("Choose one WASM build");
  const file = arg("--wasm") ?? path.join(root, "pkg", editions.length ? `stt-${editions[0]}.wasm` : "stt.wasm");
  const custom = arg("--manifest");
  const stream = process.argv.includes("--stream");
  const details = process.argv.includes("--details");
  const fillers = details || process.argv.includes("--fillers");
  const slang = process.argv.includes("--slang");
  const aussie = process.argv.includes("--aussie");
  const auHints = process.argv.includes("--au-hints");
  const noise = arg("noise");
  const snr = Number(arg("snr") ?? 10);
  if (mixtures && (custom || stream || noise || fillers || slang || aussie || auHints)) throw new Error("Solo options cannot be used with mixtures");
  if (noise && !/^[a-z_]+$/.test(noise)) throw new Error("Invalid background name");
  if (!Number.isFinite(snr) || Math.abs(snr) > 100 || (arg("snr") && !noise)) throw new Error("Invalid noise/SNR");
  const auto = process.argv.includes("--auto");
  const enrolled = process.argv.includes("--enrolled");
  if (auto && enrolled) throw new Error("Choose either --auto or --enrolled");
  if (enrolled && !mixtures) throw new Error("--enrolled requires a mixture manifest with solo context");
  const module = await WebAssembly.compile(readFileSync(file));
  const tsv = readFileSync(custom || path.join(dir, "transcripts.tsv"), "utf8");
  const transcripts = custom ? clips(tsv).map(({file, text}) => [file, text]) : tsv.trim().split(/\r?\n/);
  const lines = mixtures
    ? readFileSync(path.join(root, "tests/data", manifest), "utf8").trim().split(/\r?\n/)
    : transcripts;
  if (replay) assert.equal(lines.length, transfer ? 48 : 41, "Expected the full " + manifest + " manifest");
  const labels = mixtures ? new Map(transcripts.map(row => row.split("\t"))) : null;
  // A partial run samples the entire list so it doesn't only cover the first few readers.
  const count = Math.min(option("n", lines.length), lines.length);
  const threads = Math.min(option("threads", Math.min(availableParallelism(), 4)), count);
  const groups = Array.from({ length: threads }, () => []);
  for (let i = 0; i < count; i++) {
    groups[i % threads].push(lines[Math.floor(i * lines.length / count)]);
  }
  const batches = await Promise.all(groups.map(rows => new Promise((resolve, reject) => {
    const worker = new Worker(new URL(import.meta.url), {
      workerData: { rows, module, auto, enrolled, labels, replay, custom, stream, noise, snr, fillers, slang, aussie, auHints, details }
    });
    worker.once("message", resolve);
    worker.once("error", reject);
    worker.once("exit", code => {
      if (code) reject(new Error("Worker exited with code " + code));
    });
  })));
  const scores = batches.flat();
  const all = summarize(scores);
  assert.equal(all.count, count, "Expected one score per recording");
  const mode = auto ? "automatic" : enrolled ? "enrolled" : "unfiltered";
  const label = [path.basename(file), mode, mixtures ? manifest : custom || "solo",
    stream && "stream", auHints && "with AU hints", noise && `${noise} ${snr}dB`].filter(Boolean).join(" ");
  report(label, all, mixtures);
  if (details) {
    const sum = (list, key) => list.reduce((total, row) => total + row[key], 0);
    for (const key of ["correct", "expected", "predicted"]) {
      assert.equal(sum(scores.flatMap(s => s.breakdown), key), sum(scores.map(s => s.hesitations), key));
    }
    hesitationWords.forEach((word, index) => {
      const counts = scores.map(s => s.breakdown[index]);
      console.log("  Filler", word, sum(counts, "correct"), "of", sum(counts, "expected"),
        "reference tokens,", sum(counts, "predicted"), "predicted");
    });
    if (slang) {
      const rows = scores.flatMap(s => s.informal);
      for (const key of ["correct", "expected", "predicted"]) {
        assert.equal(sum(rows, key), sum(scores.map(s => s.slang), key));
      }
      for (const word of slangTerms) {
        const counts = rows.filter(row => row.word === word);
        if (counts.length) console.log("  Slang", word, sum(counts, "correct"), "of",
          sum(counts, "expected"), "reference tokens,", sum(counts, "predicted"), "predicted");
      }
    }
  }
  if (process.argv.includes("--by-call")) {
    // Group both channels of an AppTek call after recognition only.
    const calls = new Map();
    for (const row of scores) {
      const call = /^(.+)_channel[12]_\d+_\d+(?:\.wav)?$/.exec(row.id)?.[1];
      if (!call) throw new Error("--by-call expects AppTek turn filenames");
      if (!calls.has(call)) calls.set(call, []);
      calls.get(call).push(row);
    }
    for (const name of [...calls.keys()].sort()) report("  " + name, summarize(calls.get(name)), false);
  }
  for (const [key, label] of [["hesitations", "hesitation"], ["slang", "colloquial term"], ["aussie", "regional or informal term"]]) {
    if (!scores[0][key]) continue;
    const details = scores.map(s => s[key]);
    const sum = key => details.reduce((n, s) => n + s[key], 0);
    console.log("  Exact " + label + " matches", sum("correct"), "of", sum("expected"),
      "reference tokens,", sum("predicted"), "predicted");
    if (sum("total")) report("  Excluding " + label + "s", summarize(details), false);
  }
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
  if (workerData.auHints) stt.setWordHints(australianHints);
  const { custom, noise } = workerData;
  const bed = noise && read16(path.join(dir, "..", "speech_commands_full", "_background_noise_", noise + ".wav"));
  const normalize = custom ? normalizedWords : words;
  if (workerData.auto) stt.setAutoSpeaker(true);
  const scores = workerData.rows.map(line => {
    const fields = custom ? line : line.split("\t");
    const group = workerData.labels ? fields.shift() : null;
    if (workerData.labels) assert(group === "same" || group === "cross", "Unknown mixture group " + group);
    // After the group label, the first field always identifies the target.
    const id = fields[0];
    const reference = normalize(workerData.labels ? workerData.labels.get(id) || "" : fields[1]);
    if (!reference.length) throw new Error("Missing reference for " + line);
    const heard = workerData.labels
      ? conversation(stt, fields, workerData.replay, workerData.enrolled)
      : solo(stt, custom ? path.resolve(path.dirname(custom), id) : path.join(dir, id + ".wav"), bed);
    const hypothesis = normalize(heard);
    const hesitations = workerData.fillers ? hesitationScores(reference, hypothesis) : undefined;
    const slang = workerData.slang ? termScores(reference, hypothesis, w => slangTerms.has(w)) : undefined;
    const aussie = workerData.aussie ? termScores(reference, hypothesis, w => aussieTerms.has(w)) : undefined;
    const breakdown = workerData.details
      ? hesitationWords.map(token => termScores(reference, hypothesis, w => w === token))
      : undefined;
    const informal = workerData.details && workerData.slang
      ? [...new Set([...reference, ...hypothesis].filter(w => slangTerms.has(w)))].map(word =>
        ({ word, ...termScores(reference, hypothesis, w => w === word) }))
      : undefined;
    return { group, id, total: reference.length, errors: distance(reference, hypothesis), hesitations, slang, aussie, breakdown, informal };
  });
  stt.free();
  parentPort.postMessage(scores);
}
