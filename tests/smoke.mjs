// Smoke & integration test of the built self-contained WebAssembly package (`pkg/stt.wasm` + `pkg/stt.js`).
//
//   npm run build
//   node tests/smoke.mjs
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { checkWorklet } from "./worklet.mjs";
import { checkBrotli } from "./brotli.mjs";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const edition = ["large", "nano"].find(id => process.argv.includes("--" + id));
const au = !!edition;
const small = au || process.argv.includes("--small");
const wasmPath = path.join(root, "pkg", edition ? `stt-${edition}.wasm` : small ? "stt-small.wasm" : "stt.wasm");
const wasmBytes = fs.readFileSync(wasmPath);
const paired = edition === "large";
if (paired) assert.ok(wasmBytes.length < 20_000_000, `${edition} module must fit under 20 MB`);
else if (au) assert.ok(wasmBytes.length < 10_000_000, "AU module must fit under 10 MB");
else if (small) assert.ok(wasmBytes.length < 10 * 1024 * 1024, "small module must fit under 10 MiB");
const henryWav = fs.readFileSync(path.join(root, "tests", "data", "henry.wav"));
const SENTENCE = "and henry might return to england at any moment";

// --- 1. Pure single-file `stt.wasm` test (ZERO `.js` files, ZERO external imports!) -------
const { module: rawMod, instance: rawInst } =
  await checkBrotli(wasmBytes, fs.readFileSync(wasmPath + ".br"));
assert.equal(WebAssembly.Module.imports(rawMod).length, 0, "stt.wasm has zero external imports");
const w = rawInst.exports;
if (au) {
  // wasm-opt may split data sections at zeroes. Check the assembled memory.
  const memory = Buffer.from(w.memory.buffer);
  const expected = paired
    ? ["conformer_au_mates.bin", "everyday_forward.bin", "everyday_reverse.bin"]
    : ["conformer_au.bin", "au_context.bin", "speech_prior.bin"];
  for (const name of expected) {
    const weights = fs.readFileSync(path.join(root, "models", name));
    assert.ok(weights.length && memory.includes(weights), `Expected embedded ${edition} model ${name}`);
  }
}
const internalGlue = new TextDecoder().decode(
  new Uint8Array(w.memory.buffer, w.stt_glue_ptr(), w.stt_glue_len())
);
const { STT: StandaloneSTT, decodeWav: standaloneDecodeWav } = Function("wasm", internalGlue)(w);
assert.equal(StandaloneSTT.hasEmbeddedModel(), true);

const standalone = new StandaloneSTT();
const standaloneTr = standalone.transcribe(henryWav);
assert.equal(standaloneTr.text, SENTENCE);
assert.equal(standaloneTr.words.length, 9);
assert.ok(standaloneTr.confidence > 0.7 && standaloneTr.confidence <= 1.0);
assert.ok(standaloneTr.duration > 3.0 && standaloneTr.duration < 5.0);
assert.ok(
  standaloneTr.words.every(
    (wd, i, a) =>
      wd.word.length > 0 &&
      wd.start < wd.end &&
      wd.confidence > 0.4 &&
      (i === 0 || a[i - 1].end <= wd.start + 1e-9)
  ),
  JSON.stringify(standaloneTr.words)
);
standalone.free();
await checkWorklet(Function("wasm", "wasmModule", internalGlue)(w, rawMod), henryWav);

// Also verify raw C-ABI directly on `stt.wasm` without even running the JS glue:
const rawHandle = w.stt_new(0, 0, 0, 0);
assert.ok(rawHandle >= 1);
const wavPtr = w.stt_alloc(henryWav.length);
new Uint8Array(w.memory.buffer, wavPtr, henryWav.length).set(henryWav);
assert.equal(w.stt_transcribe_wav(rawHandle, wavPtr, henryWav.length), 0);
const cAbiJson = JSON.parse(
  new TextDecoder().decode(new Uint8Array(w.memory.buffer, w.stt_json_ptr(), w.stt_json_len()))
);
assert.equal(cAbiJson.text, SENTENCE);
w.stt_drop(rawHandle);

// --- 2. ES module loader (`pkg/stt.js`) ---------------------------------------------------
const { initSync, STT, Dictation, Listener, decodeWav, encodeWav } = await import(
  pathToFileURL(path.join(root, "pkg", "stt.js")).href
);
initSync(wasmBytes);

assert.deepEqual(STT.modes(), ["dictation", "commands", "both"]);
assert.equal(STT.modelSampleRate(), 16000);

// Dictation can wait for a quiet continuation. Command-only detection keeps
// its original thresholds, and explicit overrides survive mode changes.
const modes = new STT();
for (const [mode, releaseDb, softHangMs] of [["dictation", 6, 300], ["commands", 8, 150], ["both", 6, 300]]) {
  modes.configure({ mode });
  assert.equal(modes.settings.releaseDb, releaseDb);
  assert.equal(modes.settings.softHangMs, softHangMs);
}
modes.configure({ releaseDb: 10, softHangMs: 200 });
modes.configure({ mode: "commands" });
assert.equal(modes.settings.releaseDb, 10);
assert.equal(modes.settings.softHangMs, 200);
modes.free();

const clip = decodeWav(henryWav);
if (au) {
  const engine = new STT();
  for (const [file, text] of [
    ["report.wav", "you'll find the results at the tail end of that report"],
    ["address.wav", "hi how would i go about changing my um address"],
  ]) {
    const audio = fs.readFileSync(path.join(root, "tests", "data", file));
    assert.equal(engine.transcribeText(audio), text);
    const pcm = decodeWav(audio).samples;
    for (const chunk of [128, 1024]) {
      engine.reset();
      const events = [];
      for (let i = 0; i < pcm.length; i += chunk) events.push(...engine.push(pcm.subarray(i, i + chunk)));
      events.push(...engine.flush());
      assert.deepEqual(events.map(e => e.text), [text]);
    }
  }
  engine.free();
}
assert.equal(clip.sampleRate, 16000);
assert.ok(clip.samples instanceof Float32Array && clip.samples.length > 48000);
assert.equal(String.fromCharCode(...encodeWav(clip.samples.subarray(0, 64), 16000).slice(0, 4)), "RIFF");

// --- 3. One-shot transcription across WAV, Float32Array, and `{ samples, sampleRate }` ----
const stt = new STT();
const began = performance.now();
const fromPcm = stt.transcribe(clip.samples, 16000);
const tookSec = (performance.now() - began) / 1000;
const rtf = clip.duration / tookSec;
assert.equal(fromPcm.text, SENTENCE);
assert.ok(rtf > 2, `expected >2x real time in WASM, got ${rtf.toFixed(1)}x`);

// After real speech, digital silence from 0.2 to 3 seconds must stay empty.
for (let i = 0; i < 100; i++) {
  const n = 3200 + Math.round(i * (48000 - 3200) / 99);
  const silence = stt.transcribe(new Float32Array(n), 16000);
  assert.equal(silence.text, "", `Unexpected text on ${n} silent samples`);
  assert.deepEqual(silence.words, [], `Unexpected words on ${n} silent samples`);
}

// A muted microphone before and after a short word should not move its timestamps.
const paddedWord = new Float32Array(4 * 16000 + 4800);
paddedWord.set(clip.samples.subarray(41 * 160, 71 * 160), 32000);
const paddedResult = stt.transcribe(paddedWord, 16000);
assert.equal(paddedResult.text, "henry");
assert.equal(paddedResult.duration, 4.3);
assert.ok(paddedResult.words[0].start >= 1.84 && paddedResult.words[0].end <= 2.46);

// Accepts `{ samples, sampleRate }` (just like `TTS.speak()` output!) directly:
assert.equal(stt.transcribeText(clip), SENTENCE);
// Isolate two words where the single best CTC path gave "andry" and
// "returned". Extra acoustic context must not duplicate words or extend time.
for (const [from, to, word] of [[41, 71, "henry"], [85, 126, "return"]]) {
  const part = clip.samples.subarray(from * 160, to * 160);
  const tr = stt.transcribe(part, 16000);
  assert.equal(tr.text, word);
  assert.deepEqual(tr.words.map((w) => w.word), [word]);
  assert.equal(tr.duration, part.length / 16000);
  assert.ok(tr.words[0].start < tr.words[0].end && tr.words[0].end <= tr.duration);
}
// Empty input returns empty string cleanly:
assert.equal(stt.transcribeText(new Float32Array(0), 16000), "");
assert.equal(stt.transcribeText(new Float32Array(16000), 16000), "");
assert.equal(stt.transcribeText(clip.samples.map((s) => s * 0.001), 16000), SENTENCE);
for (const bias of [0.1, -0.01]) {
  assert.equal(stt.transcribeText(clip.samples.map((s) => bias + s * 0.001), 16000), SENTENCE);
}
assert.equal(stt.transcribeText(new Float32Array(16000).fill(1e-6)), "");

// --- 4. Configuration & validation --------------------------------------------------------
assert.equal(stt.mode, "dictation");
assert.equal(stt.sampleRate, 16000);
const beforeSettings = JSON.stringify(stt.settings);
assert.throws(() => stt.configure({ unknownOption: 123 }), /unknown setting/);
assert.throws(() => stt.configure({ hangMs: NaN }), /hangMs must be a finite number/);
assert.throws(() => stt.configure({ mode: "magic" }), /unknown mode/);
assert.equal(JSON.stringify(stt.settings), beforeSettings, "failed configure leaves settings untouched");

// Word hints are separate from settings and may be cleared without reconfiguring.
// A competing hint can retain the original single-pass reading. Check isolation,
// atomic updates, and clearing using the same short clip as the retry test above.
const ambiguous = clip.samples.subarray(85 * 160, 126 * 160);
const separate = new STT();
stt.setWordHints(["Returned"]);
assert.equal(stt.transcribeText(ambiguous), "returned");
assert.equal(separate.transcribeText(ambiguous), "return");
separate.free();
assert.throws(() => stt.setWordHints(["return", "bad hint"]));
assert.equal(stt.transcribeText(ambiguous), "returned");
assert.equal(stt.transcribeText(new Float32Array(16000)), "");
stt.setWordHints(["Henry", "O'Brien"]);
assert.throws(() => stt.setWordHints("Henry"), TypeError);
assert.throws(() => stt.setWordHints(["Henry", 1]), TypeError);
assert.throws(() => stt.setWordHints(["two words"]));
assert.throws(() => stt.setWordHints(["a".repeat(49)]));
assert.throws(() => stt.setWordHints(Array(129).fill("hello")));
assert.equal(JSON.stringify(stt.settings), beforeSettings);
stt.setWordHints([]);
assert.equal(stt.transcribeText(ambiguous), "return");

// Speaker state belongs to the individual engine, separate from settings
// and taught commands. Failed enrollment must leave the old profile intact.
const speaker = new STT();
assert.equal(speaker.hasSpeaker, false);
assert.throws(() => speaker.setOverlapOnly(true));
assert.equal(speaker.exportSpeaker().length, 0);
const savedCommands = speaker.exportCommands();
speaker.enrollSpeaker(henryWav);
assert.ok(speaker.hasSpeaker);
assert.equal(stt.hasSpeaker, false);
const profile = speaker.exportSpeaker();
assert.equal(profile.length, 1956);
assert.throws(() => speaker.importSpeaker(profile.subarray(0, 1700)));
const fellow = fs.readFileSync(path.join(root, "tests", "data", "fellow.wav"));
const beauty = fs.readFileSync(path.join(root, "tests", "data", "beauty.wav"));
assert.equal(speaker.transcribeText(fellow), "so i did push this fellow");
assert.equal(speaker.transcribeText(beauty), "");
assert.throws(() => speaker.setOverlapOnly("false"));
speaker.setOverlapOnly(true);
const overlapProfile = speaker.exportSpeaker();
assert.notDeepEqual(overlapProfile, profile);
speaker.clearSpeaker();
speaker.importSpeaker(overlapProfile);
assert.equal(speaker.transcribeText(beauty), "it was the beauty of it");
speaker.setOverlapOnly(false);
assert.deepEqual(speaker.exportSpeaker(), profile);
assert.equal(speaker.transcribeText(beauty), "");
assert.ok(profile instanceof Uint8Array && profile.length > 0);
assert.ok(profile.length < henryWav.length);
assert.deepEqual(speaker.exportCommands(), savedCommands);
assert.equal(JSON.stringify(speaker.settings), beforeSettings);
assert.throws(() => speaker.enrollSpeaker(new Float32Array(48000), 16000));
assert.throws(() => speaker.importSpeaker(profile.subarray(0, 1)));
speaker.reset();
assert.deepEqual(speaker.exportSpeaker(), profile);
assert.equal(speaker.transcribeText(clip), SENTENCE);
speaker.clearSpeaker();
assert.equal(speaker.hasSpeaker, false);
assert.equal(speaker.transcribeText(beauty), "it was the beauty of it");
speaker.importSpeaker(profile.buffer);
assert.equal(speaker.hasSpeaker, true);
speaker.configure({ sampleRate: 48000 });
assert.equal(speaker.hasSpeaker, true);
speaker.enrollSpeaker(clip.samples, clip.sampleRate);
speaker.clearSpeaker();
assert.equal(speaker.exportSpeaker().length, 0);
// Different sentence for enrollment. Mix the full target with a second
// reader at equal RMS and check the complete WASM path in both modes.
speaker.enrollSpeaker(fellow);
const otherSamples = decodeWav(beauty).samples;
const interference = clip.samples.map((_, i) => otherSamples[i % otherSamples.length]);
const energy = (samples) => samples.reduce((sum, v) => sum + v * v, 0);
const ratio = Math.sqrt(energy(clip.samples) / energy(interference));
const mixedVoices = clip.samples.map((x, i) => (x + ratio * interference[i]) / 2);
const focused = speaker.transcribe(mixedVoices, 16000);
assert.match(focused.text, /henry might return/);
assert.notEqual(focused.text, stt.transcribeText(mixedVoices, 16000));
speaker.setOverlapOnly(true);
assert.deepEqual(speaker.transcribe(mixedVoices, 16000), focused);
assert.deepEqual(speaker.transcribe(clip), stt.transcribe(clip));
speaker.free();

// --- 5. Live 48 kHz streaming dictation + hybrid `"both"` mode ----------------------------
let seed = 1;
const rand = () => {
  seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
  return seed / 2 ** 31 - 1;
};
const noise = (n, amp) => Float32Array.from({ length: n }, () => amp * rand());
function toneWord(sr, tones, stretch = 1) {
  const per = Math.round(sr * 0.08 * stretch);
  const out = new Float32Array(per * tones.length);
  let phase = 0;
  tones.forEach((hz, k) => {
    for (let i = 0; i < per; i++) {
      phase += (2 * Math.PI * hz) / sr;
      out[k * per + i] = 0.3 * Math.sin(phase) + 0.1 * Math.sin(2.3 * phase) + 0.0005 * rand();
    }
  });
  return out;
}
const concat = (...parts) => {
  const out = new Float32Array(parts.reduce((n, p) => n + p.length, 0));
  let at = 0;
  for (const p of parts) {
    out.set(p, at);
    at += p.length;
  }
  return out;
};

// Use a real WAV with recurring solo speech, another reader and an overlap.
// Check the solo turns separately so the final mixture cannot supply a match.
const automatic = new STT();
assert.equal(automatic.autoSpeaker, false);
automatic.setAutoSpeaker(true);
const pause = new Float32Array(16000 * 0.7);
const solo = concat(clip.samples, pause, clip.samples, pause, otherSamples, pause, decodeWav(fellow).samples, pause);
const conversation = concat(solo, mixedVoices);
const autoResult = await automatic.transcribeFile(encodeWav(conversation, 16000));
const soloWords = autoResult.words.filter((word) => word.start < solo.length / 16000).map((word) => word.word);
assert.ok(soloWords.includes("henry"), autoResult.text);
assert.ok(soloWords.includes("fellow"), autoResult.text);
assert.ok(!soloWords.includes("beauty"), autoResult.text);
assert.match(autoResult.words.filter(w => w.start >= solo.length / 16000).map(w => w.word).join(" "), /henry might/);
for (const word of autoResult.words.filter(w => w.start >= solo.length / 16000)) {
  assert.ok(word.start < word.end && word.end <= conversation.length / 16000, "masked speech stays on the original clock");
  assert.ok(word.confidence >= 0 && word.confidence <= 1, "valid confidence for a separated word");
}
assert.equal(automatic.exportSpeaker().length, 0);
assert.equal(automatic.transcribeText(beauty), "it was the beauty of it", "each file starts fresh");
const liveWords = [];
for (let start = 0; start < conversation.length; start += 1024) {
  liveWords.push(...automatic.push(conversation.subarray(start, start + 1024)));
}
liveWords.push(...automatic.flush());
assert.ok(liveWords.some(event => event.text?.includes("fellow")));
assert.ok(liveWords.some(event => event.startSeconds > 12 && event.text?.includes("henry")));
assert.ok(!liveWords.some(event => event.text?.includes("beauty")));
automatic.reset();
const fresh = [...automatic.push(otherSamples), ...automatic.flush()];
assert.ok(fresh.some(event => event.text?.includes("beauty")), "reset clears previous live evidence");
automatic.free();

const feed = (target, samples, chunk) => {
  const events = [];
  for (let i = 0; i < samples.length; i += chunk) {
    events.push(...target.push(samples.subarray(i, i + chunk)));
  }
  return events;
};

// A gated microphone can open straight onto speech. With the first 300 ms
// of room tone removed the previous floor estimator lost the first six words.
const gated = concat(new Float32Array(16000), clip.samples.subarray(4800), new Float32Array(16000));
const recovered = [...feed(stt, gated, 127), ...stt.flush()];
assert.deepEqual(recovered.map((event) => event.text), [SENTENCE]);
assert.deepEqual(recovered[0].words.map((word) => word.word), SENTENCE.split(" "));
assert.deepEqual(stt.flush(), []);

// Start directly on speech and adjust thresholds while the phrase is active.
// Neither changing controls nor a mic bias should cost any of the nine words.
for (const quiet of [false, true]) {
  const engine = new STT();
  const input = clip.samples.subarray(4800).map((s) => quiet ? 0.1 + s * 0.01 : s);
  const events = feed(engine, input.subarray(0, 17001), 127);
  assert.ok(engine.speaking);
  engine.configure({ hangMs: 550, onsetDb: 16 });
  assert.ok(engine.speaking);
  events.push(...feed(engine, input.subarray(17001), 1024), ...engine.flush());
  assert.deepEqual(events.map((event) => event.text), [SENTENCE]);
  assert.equal(events[0].startSeconds, 0);
  assert.equal(events[0].durationSeconds, input.length / 16000);
  engine.free();
}

// Upsample henry.wav to 48 kHz and stream twice with pauses:
const up48 = new Float32Array(clip.samples.length * 3);
for (let i = 0; i < up48.length; i++) {
  const at = i / 3;
  const k = Math.floor(at);
  const next = Math.min(k + 1, clip.samples.length - 1);
  up48[i] = clip.samples[k] + (at - k) * (clip.samples[next] - clip.samples[k]);
}

const liveStt = new STT({ sampleRate: 48000, mode: "both" });
const CLEAR_TONES = [400, 1200, 700, 2000];
assert.equal(
  liveStt.teach("clear screen", concat(noise(9600, 0.0005), toneWord(48000, CLEAR_TONES), noise(9600, 0.0005)), 48000),
  true
);

const mixedStream = concat(
  noise(48000, 0.0005),
  toneWord(48000, CLEAR_TONES, 1.1), // taught command!
  noise(48000, 0.0005),
  up48, // free-form English sentence!
  noise(72000, 0.0005)
);
const mixedEvents = [...feed(liveStt, mixedStream, 1024), ...liveStt.flush()];
assert.equal(mixedEvents.length, 2, JSON.stringify(mixedEvents));
assert.equal(mixedEvents[0].type, "heard");
assert.equal(mixedEvents[0].label, "clear screen");
assert.equal(mixedEvents[0].accepted, true);
assert.equal(mixedEvents[1].type, "phrase");
assert.equal(mixedEvents[1].text, SENTENCE);
liveStt.free();

// Also verify standalone `Dictation` class (works both without and with explicit model bytes):
const dict = new Dictation(48000);
const dictStream = concat(noise(48000, 0.0005), up48, noise(72000, 0.0005), up48, noise(72000, 0.0005));
const phrases = [...feed(dict, dictStream, 1024), ...dict.flush()];
assert.deepEqual(
  phrases.map((p) => p.text),
  [SENTENCE, SENTENCE]
);
assert.equal(dict.speaking, false);
dict.free();

assert.throws(() => new Dictation(16000, new Uint8Array(100)), /weight file/);

// --- 6. Taught commands (`Listener` / `STT` in commands mode) -----------------------------
const SR = 48000;
const WORDS = {
  lights: [400, 1200, 700, 2000],
  music: [2000, 700, 1200, 400],
  stop: [900, 900, 3000, 500],
};
const gap = () => noise(SR * 0.8, 0.0005);

const listener = new Listener(SR);
assert.equal(listener.sampleRate, SR);
assert.deepEqual(listener.labels(), []);

let events = feed(listener, concat(gap(), toneWord(SR, WORDS.stop), gap()), 960);
assert.equal(events.length, 1);
assert.deepEqual([events[0].type, events[0].label, events[0].accepted], ["heard", null, false]);
assert.equal(events[0].distance, Infinity);

for (const [label, tones] of Object.entries(WORDS)) {
  listener.teachNext(label);
  assert.equal(listener.teaching, label);
  events = feed(listener, concat(toneWord(SR, tones), gap()), 960);
  assert.equal(events.length, 1, label);
  assert.deepEqual([events[0].type, events[0].label, events[0].count], ["taught", label, 1]);
  assert.equal(listener.teaching, undefined);
}
assert.deepEqual(listener.labels(), ["lights", "music", "stop"]);
assert.equal(listener.count("music"), 1);

for (const chunk of [128, 960, 4096]) {
  const s = concat(
    toneWord(SR, WORDS.music, 1.25),
    gap(),
    toneWord(SR, WORDS.lights, 0.85),
    gap(),
    toneWord(SR, WORDS.stop, 1.1),
    gap()
  );
  events = feed(listener, s, chunk);
  assert.deepEqual(
    events.map((e) => e.label),
    ["music", "lights", "stop"],
    `chunk ${chunk}`
  );
  assert.ok(events.every((e) => e.type === "heard" && e.accepted));
  assert.ok(events[0].startSeconds < events[1].startSeconds);
  assert.ok(events.every((e) => e.durationSeconds > 0.3 && e.durationSeconds < 1.5));
  assert.ok(events.every((e) => e.runnerUp && e.runnerUpDistance > e.distance));
}

// Unrecognised word rejected, click ignored:
events = feed(listener, concat(toneWord(SR, [3200, 250, 3200, 250]), gap()), 960);
assert.equal(events.length, 1);
assert.equal(events[0].accepted, false);
const click = noise(SR * 0.03, 0.5);
events = feed(listener, concat(click, gap()), 960);
assert.ok(events.every((e) => e.type === "ignored"));

// Saving, restoring, forgetting:
const saved = listener.exportCommands();
assert.ok(saved instanceof Uint8Array && saved.length > 1000);
const restored = new Listener(SR);
assert.equal(restored.importCommands(saved), true);
assert.deepEqual(restored.labels(), listener.labels());
const probe = concat(noise(SR * 0.2, 0.0005), toneWord(SR, WORDS.lights, 0.95), noise(SR * 0.2, 0.0005));
assert.equal(restored.recognizeClip(probe).label, "lights");
assert.equal(restored.importCommands(saved.subarray(0, saved.length - 5)), false);
assert.equal(new Listener(8000).importCommands(saved), false, "different analysis band");
restored.remove("lights");
assert.deepEqual(restored.labels(), ["music", "stop"]);
restored.clear();
assert.equal(restored.recognizeClip(probe), null);
assert.equal(listener.teachClip("silence", new Float32Array(SR)), false);

listener.maxDistance = 0.01;
assert.equal(listener.recognizeClip(probe).accepted, false);
listener.maxDistance = 4.6;
assert.equal(listener.recognizeClip(probe).accepted, true);

listener.free();
restored.free();
stt.free();

// --- 7. Real spoken digit recordings (optional, runs when data/fsdd is present) -----------
let fsddNote = "";
const fsdd = path.join(root, "data", "fsdd", "recordings");
if (fs.existsSync(fsdd)) {
  const names = ["zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine"];
  let right = 0;
  let total = 0;
  for (const speaker of ["george", "jackson", "lucas", "nicolas", "theo", "yweweler"]) {
    const l = new Listener(8000);
    l.maxDistance = Infinity;
    l.maxRatio = Infinity;
    for (let d = 0; d < 10; d++) {
      for (let take = 0; take < 3; take++) {
        const wav = decodeWav(fs.readFileSync(path.join(fsdd, `${d}_${speaker}_${take}.wav`)));
        assert.ok(l.teachClip(names[d], wav.samples));
      }
    }
    for (let d = 0; d < 10; d++) {
      for (let take = 3; take < 50; take++) {
        const wav = decodeWav(fs.readFileSync(path.join(fsdd, `${d}_${speaker}_${take}.wav`)));
        const heard = l.recognizeClip(wav.samples);
        total += 1;
        right += heard && heard.label === names[d] ? 1 : 0;
      }
    }
    l.free();
  }
  const accuracy = (100 * right) / total;
  assert.ok(accuracy > 94, `FSDD accuracy ${accuracy}`);
  fsddNote = `, FSDD digits ${accuracy.toFixed(1)}% of ${total}`;
}

console.log(
  `ok: self-contained ${path.basename(wasmPath)} works (dictation ${rtf.toFixed(0)}x real time, hybrid commands+dictation ok${fsddNote})`
);
