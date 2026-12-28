// The demo's rules, sums and file handling, without a browser: node --test "speech-demo/tests/*.test.mjs"
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import { canSpeak, createSession, isEdited, LIMIT_SECONDS } from "../session.js";
import { compareWords, hasWords, MAX_TEXT, plainSpeech, wordsOf } from "../text.js";
import { formatBytes, formatFactor, formatMs, Measurements, NOT_MEASURED, realTimeFactor } from "../measure.js";
import { checkClip, encodeWav, loudest, openAudio, SILENCE, wavSeconds } from "../audio.js";
import { Problem } from "../problem.js";
import { VOICES } from "../voices.js";
import { LOOKS } from "../looks.js";
import { bar, demo } from "../markup.js";
import { getCompanion, sha256 } from "../build/companion.mjs";
import { demoFiles, imports } from "../build/assemble.mjs";

const HEARD = { text: "and henry might return", words: [{ word: "and", start: 0.2, end: 0.3, confidence: 0.9 }, { word: "henry", start: 0.36, end: 0.6, confidence: 0.8 }] };
const tone = (seconds, rate, level = 0.3) => Float32Array.from({ length: Math.round(seconds * rate) }, (_, i) => level * Math.sin(i * 0.1));
/** A session that has heard a recording and spoken it. */
function used() {
  const s = createSession("ryan");
  let { job } = s.send("begin", { activity: "opening" });
  s.send("clip", { job, clip: { url: "blob:1", samples: [], sampleRate: 16000 } });
  s.send("heard", { job, result: structuredClone(HEARD) });
  ({ job } = s.send("begin", { activity: "synthesising" }));
  s.send("spoken", { job, speech: { url: "blob:2", input: HEARD.text, voice: "ryan" } });
  return s;
}
const code = (expected) => (error) => error instanceof Problem && error.code === expected;

test("a whole visit goes through every state in order", () => {
  const s = createSession("ryan");
  const seen = [];
  s.watch((now) => seen.push(now.activity));
  const { job } = s.send("begin", { activity: "asking" });
  s.send("recording", { job });
  s.send("clip", { job, clip: { url: "blob:1" } });
  s.send("heard", { job, result: HEARD });
  const speaking = s.send("begin", { activity: "synthesising" }).job;
  s.send("spoken", { job: speaking, speech: { url: "blob:2" } });
  const checking = s.send("begin", { activity: "checking" }).job;
  s.send("checked", { job: checking, check: { text: "x", steps: [] } });
  assert.deepEqual(seen, ["asking", "recording", "transcribing", "idle", "synthesising", "idle", "checking", "idle"]);
  assert.ok(s.state.speech && s.state.check);
});

test("editing keeps the raw transcript and its timings apart", () => {
  const s = used();
  s.send("edit", { text: "and alice might return" });
  assert.ok(isEdited(s.state));
  assert.equal(s.state.heard.text, HEARD.text);
  assert.deepEqual(s.state.heard.words, HEARD.words);
  assert.throws(() => { s.state.heard.words[0].start = 9; }, TypeError);
  assert.throws(() => { s.state.heard.text = "x"; }, TypeError);
  s.send("restore");
  assert.equal(s.state.text, HEARD.text);
  assert.ok(!isEdited(s.state));
});

test("changing the words or the voice throws the old speech away", () => {
  for (const [type, details] of [["edit", { text: "new words" }], ["voice", { voice: "alice" }]]) {
    const s = used();
    s.send("checked", { job: s.send("begin", { activity: "checking" }).job, check: { text: "x" } });
    s.send("playing", { kind: "generated" });
    s.send(type, details);
    assert.equal(s.state.speech, null);
    assert.equal(s.state.check, null);
    assert.equal(s.state.playing, "");
    assert.ok(s.state.clip && s.state.heard, "the recording stays");
  }
  const s = used();
  s.send("playing", { kind: "original" });
  s.send("voice", { voice: "alice" });
  assert.equal(s.state.playing, "original", "the recording isn't affected by the voice");
});

test("answers to older actions are ignored", () => {
  const s = used();
  const old = s.send("begin", { activity: "synthesising" }).job;
  s.send("voice", { voice: "mara" });
  assert.equal(s.state.activity, "idle");
  s.send("spoken", { job: old, speech: { url: "blob:old" } });
  assert.equal(s.state.speech, null);
  s.send("fail", { job: old, problem: { step: 3, code: "engine" } });
  assert.equal(s.state.problem, null);

  const hearing = s.send("begin", { activity: "opening" }).job;
  s.send("clip", { job: hearing, clip: { url: "blob:3" } });
  s.send("clear");
  s.send("heard", { job: hearing, result: HEARD });
  assert.equal(s.state.text, "");
  assert.equal(s.state.heard, null);

  const first = s.send("begin", { activity: "opening" }).job;
  const second = s.send("begin", { activity: "opening" }).job;
  s.send("clip", { job: first, clip: { url: "blob:first" } });
  assert.equal(s.state.clip, null);
  s.send("clip", { job: second, clip: { url: "blob:second" } });
  assert.equal(s.state.clip.url, "blob:second");
});

test("a refused microphone, a bad file or a failed transcription keeps the edits", () => {
  const s = used();
  s.send("edit", { text: "my own words" });
  s.send("fail", { job: s.send("begin", { activity: "asking" }).job, problem: { step: 1, code: "denied" } });
  assert.equal(s.state.text, "my own words");
  assert.ok(canSpeak(s.state));
  const { job } = s.send("begin", { activity: "opening" });
  s.send("clip", { job, clip: { url: "blob:4" } });
  assert.equal(s.state.heard, null, "old timings never sit beside a new recording");
  s.send("fail", { job, problem: { step: 2, code: "download" } });
  assert.equal(s.state.text, "my own words");
  s.send("heard", { job: s.send("retry").job, result: { text: "", words: [] } });
  assert.equal(s.state.text, "my own words");
  assert.equal(s.state.problem.code, "no-words");
});

test("the recording and the speech never play together", () => {
  const s = used();
  s.send("playing", { kind: "original" });
  s.send("playing", { kind: "generated" });
  assert.equal(s.state.playing, "generated");
  s.send("ended", { kind: "original" });
  assert.equal(s.state.playing, "generated");
  s.send("begin", { activity: "asking" });
  assert.equal(s.state.playing, "", "recording starts in silence");
  s.send("clear");
  s.send("playing", { kind: "generated" });
  assert.equal(s.state.playing, "", "there is nothing left to play");
});

test("blocked playback keeps the speech for the Play button", () => {
  const s = used();
  s.send("blocked");
  assert.ok(s.state.speech && s.state.blocked);
  s.send("playing", { kind: "generated" });
  assert.equal(s.state.blocked, false);
});

test("clearing keeps the engines and the voice, and nothing the visitor said", () => {
  const s = used();
  s.send("engine", { engine: "stt", status: "ready" });
  s.send("voice", { voice: "alice" });
  s.send("clear");
  const { clip, heard, text, speech, check, engines, voice, activity } = s.state;
  assert.deepEqual({ clip, heard, text, speech, check, voice, activity }, { clip: null, heard: null, text: "", speech: null, check: null, voice: "alice", activity: "idle" });
  assert.equal(engines.stt.status, "ready");
  assert.throws(() => s.send("nonsense"));
});

test("only real words can be spoken", () => {
  const s = createSession("ryan");
  for (const text of ["", "   ", "...?!", "[]", "\u200b"]) {
    s.send("edit", { text });
    assert.ok(!canSpeak(s.state), JSON.stringify(text));
  }
  for (const text of ["hi", "4", "é"]) assert.ok(hasWords(text));
});

test("a transcript can't direct the voice", () => {
  assert.equal(plainSpeech("Hello [laugh] there {tone} <b>now</b>"), "Hello (laugh) there (tone) (b)now(/b)");
  assert.ok(!/[[\]{}<>]/.test(plainSpeech("[[ryan]] {{x}} <<y>> [sing]la[/sing]")));
  assert.equal(plainSpeech(" one\r\n\ttwo\u2028three\u0000 "), "one two three");
  assert.equal(plainSpeech(null), "");
  assert.equal(plainSpeech("a".repeat(5000)).length, MAX_TEXT);
});

test("word differences", () => {
  assert.deepEqual(wordsOf("Don’t stop, Henry!"), ["don't", "stop", "henry"]);
  assert.equal(compareWords("And Henry might.", "and henry might").different, 0);
  const swap = compareWords("and alice might return", "and alison might return");
  assert.deepEqual(swap.steps.filter((s) => s.type !== "same"), [{ type: "changed", from: "alice", to: "alison" }]);
  assert.deepEqual([swap.same, swap.words, swap.different], [3, 4, 1]);
  assert.deepEqual(compareWords("one two three", "one three").steps[1], { type: "missing", word: "two" });
  assert.deepEqual(compareWords("one three", "one two three").steps[1], { type: "extra", word: "two" });
  assert.equal(compareWords("hello", "").different, 1);
  assert.deepEqual(compareWords("", "").steps, []);
});

test("the real-time factor is work divided by audio", () => {
  assert.equal(realTimeFactor(500, 1), 0.5);
  assert.equal(realTimeFactor(300, 3), 0.1);
  for (const bad of [[100, 0], [100, -1], [NaN, 1], [100, NaN], [-1, 1], [100, Infinity], [undefined, 1]]) assert.equal(realTimeFactor(...bad), null);
  assert.equal(formatFactor(0.5), "0.50×");
  assert.equal(formatFactor(null), NOT_MEASURED);
  assert.equal(formatFactor(0.001), "under 0.01×");
  assert.deepEqual([formatMs(1250), formatMs(12_400), formatMs(3), formatMs(0), formatMs(undefined)], ["1.25 s", "12.4 s", "under 0.01 s", "0.00 s", NOT_MEASURED]);
  assert.deepEqual([formatBytes(11_951_486), formatBytes(748_220), formatBytes(27_531), formatBytes(10), formatBytes(null)], ["12.0 MB", "0.75 MB", "28 KB", "1 KB", "Not known"]);
});

test("cold and warm runs are kept apart", () => {
  const m = new Measurements();
  let changes = 0;
  m.addEventListener("change", () => changes++);
  m.loaded("stt", { downloadMs: 900, startMs: 100, backend: "cpu", memory: 1000 });
  m.loaded("stt", { downloadMs: null, startMs: 50, memory: 2000 });
  assert.deepEqual(m.engines.stt.load, { downloadMs: 900, startMs: 100, totalMs: 1000 });
  m.ran("stt", { inferenceMs: 600, audioSeconds: 3 });
  assert.equal(m.engines.stt.first, m.engines.stt.latest);
  m.ran("stt", { inferenceMs: 300, audioSeconds: 3, memory: 3000 });
  const { first, latest, memory, runs } = m.engines.stt;
  assert.deepEqual([first.factor, latest.factor, latest.number, memory, runs], [0.2, 0.1, 2, 3000, 2]);
  m.ran("tts", { inferenceMs: 10, audioSeconds: 0 });
  assert.equal(m.engines.tts.latest.factor, null);
  assert.equal(changes, 5);
});

test("WAV files keep their rate, length and sound", () => {
  for (const rate of [8000, 16_000, 24_000, 44_100, 48_000]) {
    const samples = tone(1.5, rate);
    const wav = encodeWav(samples, rate);
    const view = new DataView(wav.buffer);
    assert.equal(Buffer.from(wav.subarray(0, 4)).toString() + Buffer.from(wav.subarray(8, 16)).toString() + Buffer.from(wav.subarray(36, 40)).toString(), "RIFFWAVEfmt data");
    assert.deepEqual([view.getUint32(4, true), view.getUint16(22, true), view.getUint32(24, true), view.getUint32(28, true), view.getUint16(34, true), view.getUint32(40, true)],
      [wav.length - 8, 1, rate, rate * 2, 16, samples.length * 2]);
    assert.ok(Math.abs(wavSeconds(wav) - 1.5) < 1e-3);
    const back = Float32Array.from({ length: samples.length }, (_, i) => view.getInt16(44 + i * 2, true) / 32767);
    assert.ok(back.every((x, i) => Math.abs(x - samples[i]) < 1e-4));
  }
  assert.equal(new DataView(encodeWav([2, -2], 8000).buffer).getInt16(44, true), 32767, "loud samples are held at the limit");
  assert.equal(wavSeconds(new Uint8Array(100)), null);
  assert.equal(wavSeconds(new Uint8Array(3)), null);
  const unset = encodeWav(tone(1, 16_000), 16_000);
  new DataView(unset.buffer).setUint32(40, 0xffffffff, true);
  assert.equal(wavSeconds(unset), 1, "a recorder that never set the size");
});

test("clips that are too long, too short or silent are refused at any rate", () => {
  for (const rate of [8000, 16_000, 44_100, 48_000]) {
    assert.equal(checkClip({ samples: tone(LIMIT_SECONDS, rate), sampleRate: rate }, LIMIT_SECONDS).seconds, 30);
    assert.throws(() => checkClip({ samples: tone(31, rate), sampleRate: rate }, LIMIT_SECONDS), code("too-long"));
    assert.throws(() => checkClip({ samples: tone(0.1, rate), sampleRate: rate }, LIMIT_SECONDS), code("too-short"));
    assert.throws(() => checkClip({ samples: new Float32Array(rate * 2), sampleRate: rate }, LIMIT_SECONDS), code("silence"));
    assert.throws(() => checkClip({ samples: tone(2, rate, 0.0005), sampleRate: rate }, LIMIT_SECONDS), code("silence"));
  }
  const quiet = tone(2, 16_000, 0.01);
  assert.ok(loudest(quiet, 16_000) > SILENCE, "a quiet speaker is still heard");
});

test("files are checked before they are decoded", async () => {
  let decoded = 0;
  const decodeWav = async (bytes) => { decoded++; return { samples: tone(wavSeconds(bytes), 16_000), sampleRate: 16_000 }; };
  const options = { limitSeconds: LIMIT_SECONDS, decodeWav };
  assert.equal((await openAudio(new Blob([encodeWav(tone(2, 16_000), 16_000)]), options)).seconds, 2);
  assert.equal(decoded, 1);
  await assert.rejects(openAudio(new Blob([encodeWav(tone(40, 8000), 8000)]), options), code("too-long"));
  assert.equal(decoded, 1, "a long file is never decoded");
  await assert.rejects(openAudio(new Blob([]), options), code("bad-file"));
  await assert.rejects(openAudio({ size: 60_000_000 }, options), code("too-big"));
  await assert.rejects(openAudio(new Blob([encodeWav(tone(2, 16_000), 16_000)]), { ...options, decodeWav: async () => { throw new Problem("engine"); } }), code("engine"));
  assert.equal(Problem.from(new RangeError("Array buffer allocation failed")).code, "memory");
  assert.equal(Problem.from(new Error("boom")).code, "engine");
});

test("thirteen different voices, each with a face and a description", () => {
  assert.equal(VOICES.length, 13);
  assert.equal(new Set(VOICES.map((v) => v.id)).size, 13);
  assert.equal(new Set(VOICES.map((v) => JSON.stringify(v.settings))).size, 13);
  const page = demo({ people: "p/" });
  assert.match(page, /<textarea[^>]*spellcheck="false"/, "words never go to an online spell checker");
  for (const v of VOICES) {
    assert.ok(v.name && v.about && v.kind && LOOKS[v.id], v.id);
    assert.ok(page.includes(`value="${v.id}"`));
    for (const kind of ["", "-s", "-face"]) assert.ok(fs.existsSync(new URL(`../people/${v.id}${kind}.webp`, import.meta.url)));
  }
  assert.match(bar({ name: "A&B", mark: "", home: "./", companion: { name: "C", label: "D", href: "https://x/" }, links: [["One", "#1"], ["Two", "#2"]] }), /A&amp;B[\s\S]*aria-expanded="false"/);
});

test("every file the page imports is shipped", () => {
  const root = path.resolve(import.meta.dirname, "..");
  const shipped = new Set(demoFiles());
  for (const entry of ["demo.js", "worker.js", "panel.js", "nav.js", "assets.js"]) {
    for (const file of imports(root, entry)) assert.ok(shipped.has(file), `${entry} needs ${file}`);
  }
  assert.ok(![...shipped].some((f) => /^(build|tests)\//.test(f)));
  for (const f of ["sample.wav", "sample-credits.md", "tap.js", "avatars/LICENSE", "avatars/NOTICE"]) assert.ok(shipped.has(f), f);
});

test("a companion file that is missing, changed or cut short stops the build", async (t) => {
  const folder = fs.mkdtempSync(path.join(os.tmpdir(), "speech-demo-"));
  t.after(() => fs.rmSync(folder, { recursive: true }));
  const good = Buffer.from("the engine");
  const lockFile = path.join(folder, "lock.json");
  const lock = (file) => fs.writeFileSync(lockFile, JSON.stringify({ name: "x", version: "1.0.0", files: [{ role: "wasm", name: "x.wasm", local: "x.wasm", url: "https://example.invalid/x.wasm", bytes: good.length, sha256: sha256(good), ...file }] }));
  const cache = path.join(folder, "cache");
  let served = good;
  let asked = 0;
  t.mock.method(globalThis, "fetch", async () => { asked++; return served ? new Response(served) : new Response("", { status: 404 }); });
  const log = t.mock.method(console, "log", () => {});

  lock({});
  served = null;
  await assert.rejects(getCompanion({ lockFile, cache }), /couldn't be downloaded.*HTTP 404/);
  served = Buffer.from("the engin");
  await assert.rejects(getCompanion({ lockFile, cache }), /is 9 bytes, and the lock file says 10/);
  served = Buffer.from("the engime");
  await assert.rejects(getCompanion({ lockFile, cache }), /has SHA-256/);
  assert.deepEqual(fs.readdirSync(path.join(cache, "x-1.0.0")), [], "nothing wrong is kept");
  served = good;
  const { files } = await getCompanion({ lockFile, cache });
  assert.deepEqual(fs.readFileSync(files[0].path), good);
  asked = 0;
  await getCompanion({ lockFile, cache });
  assert.equal(asked, 0, "a good copy isn't downloaded again");
  fs.writeFileSync(files[0].path, "the engime");
  await getCompanion({ lockFile, cache });
  assert.equal(asked, 1, "a damaged copy is");
  await assert.rejects(getCompanion({ lockFile, cache, from: folder }), /x\.wasm is missing/);
  assert.ok(log.mock.callCount() > 0);
});
