// The page's side of the workers, the recorder and the player, with stand-ins for the browser.
import assert from "node:assert/strict";
import { beforeEach, test } from "node:test";
import { Engine } from "../engines.js";
import { Player } from "../player.js";
import { Recorder } from "../recorder.js";

const soon = () => new Promise((done) => setTimeout(done, 5));

// ---------------------------------------------------------------- engines
let workers;
class FakeWorker {
  constructor() {
    this.sent = [];
    workers.push(this);
  }
  postMessage(message) {
    this.sent.push(message);
    if (message.type === "load" && !FakeWorker.hold) setTimeout(() => this.answer(message.id, { downloadMs: 1, startMs: 1, backend: "cpu", memory: 1, files: [] }));
  }
  answer(id, value) { this.onmessage?.({ data: { id, value } }); }
  refuse(id, code) { this.onmessage?.({ data: { id, problem: { code, detail: "" } } }); }
  terminate() { this.gone = true; }
  get jobs() { return this.sent.filter((m) => m.type !== "load"); }
}
beforeEach(() => {
  workers = [];
  FakeWorker.hold = false;
  globalThis.Worker = FakeWorker;
});
function engine() {
  const states = [];
  const measured = [];
  const made = new Engine("tts", { sdk: "x" }, { onState: (s) => states.push(s.status), measure: { loaded: () => measured.push("load"), ran: (_, v) => measured.push(v.text) } });
  return { made, states, measured };
}

test("an engine loads once and is reused", async () => {
  const { made, states, measured } = engine();
  assert.equal(workers.length, 0, "nothing starts before it is needed");
  await Promise.all([made.load(), made.load()]);
  for (const text of ["a", "b"]) {
    const job = made.run("speak", { text });
    await soon();
    workers[0].answer(workers[0].jobs.at(-1).id, { text, inferenceMs: 1 });
    assert.equal((await job).text, text);
  }
  assert.equal(workers.length, 1);
  assert.deepEqual(states, ["loading", "ready"]);
  assert.deepEqual(measured, ["load", "a", "b"]);
});

test("rapid presses run only the first and the newest", async () => {
  const { made } = engine();
  await made.load();
  const jobs = ["a", "b", "c", "d"].map((text) => made.run("speak", { text }).then((v) => v.text, (e) => e.code));
  await soon();
  const [w] = workers;
  assert.deepEqual(w.jobs.map((j) => j.text), ["a"]);
  w.answer(w.jobs[0].id, { text: "a" });
  await soon();
  assert.deepEqual(w.jobs.map((j) => j.text), ["a", "d"]);
  w.answer(w.jobs[1].id, { text: "d" });
  assert.deepEqual(await Promise.all(jobs), ["a", "superseded", "superseded", "d"]);
});

test("a crashed engine starts afresh, and the job waiting for it still runs", async () => {
  const { made, states } = engine();
  await made.load();
  const first = made.run("speak", { text: "a" }).catch((e) => e.code);
  const second = made.run("speak", { text: "b" });
  await soon();
  workers[0].onerror({ message: "unreachable" });
  assert.equal(await first, "engine");
  await soon();
  assert.ok(workers[0].gone);
  assert.equal(workers.length, 2);
  workers[1].answer(workers[1].jobs[0].id, { text: "b" });
  assert.equal((await second).text, "b");
  assert.deepEqual(states, ["loading", "ready", "idle", "loading", "ready"]);
});

test("a bad file doesn't cost the engine, and a failed load can be tried again", async () => {
  const { made, states } = engine();
  await made.load();
  const job = made.run("decode", {}).catch((e) => e.code);
  await soon();
  workers[0].refuse(workers[0].jobs[0].id, "bad-file");
  assert.equal(await job, "bad-file");
  assert.ok(!workers[0].gone);

  const { made: other, states: seen } = engine();
  FakeWorker.hold = true;
  const failed = other.load().catch((e) => e.code);
  await soon();
  workers[1].refuse(workers[1].sent[0].id, "download");
  assert.equal(await failed, "download");
  assert.ok(workers[1].gone);
  FakeWorker.hold = false;
  await other.load();
  assert.deepEqual(seen, ["loading", "error", "loading", "ready"]);
  assert.deepEqual(states, ["loading", "ready"]);
  made.dispose();
  assert.ok(workers[0].gone);
});

// ---------------------------------------------------------------- recorder
let track;
let context;
let node;
function microphone({ refuse, rate = 48_000, wait } = {}) {
  track = { stopped: 0, stop() { this.stopped++; }, addEventListener(_, fn) { this.unplug = fn; } };
  const stream = { getTracks: () => [track], getAudioTracks: () => [track] };
  globalThis.isSecureContext = true;
  globalThis.AudioContext = class {
    constructor() { context = this; this.sampleRate = rate; this.state = "running"; this.audioWorklet = { addModule: async () => {} }; }
    // Browsers reject this when the context closes first, as it does after a quick refusal.
    async resume() { if (refuse) throw new Error("Closed before resume completed"); }
    createMediaStreamSource() { return { connect() {}, disconnect() {} }; }
    async close() { this.state = "closed"; }
  };
  globalThis.AudioWorkletNode = class {
    constructor() { node = this; this.port = { postMessage: () => { this.asked = true; queueMicrotask(() => { this.port.onmessage?.({ data: new Float32Array(10).fill(0.5) }); this.port.onmessage?.({ data: "drained" }); }); } }; }
  };
  Object.defineProperty(globalThis, "navigator", { configurable: true, value: { mediaDevices: { getUserMedia: async () => {
    await wait;
    if (refuse) throw Object.assign(new Error(refuse), { name: refuse });
    return stream;
  } } } });
}
const recording = (options = {}) => new Promise((resolve) => {
  const events = { started: 0, times: [] };
  const recorder = new Recorder({ limitSeconds: 30, onStart: () => { events.started++; options.onStart?.(); }, onLevel: (t) => events.times.push(t), onEnd: (error, clip) => resolve({ ...events, error, clip }) });
  options.use?.(recorder, events);
  recorder.start();
});

test("a recording keeps the microphone's rate, and the last part-filled block", async () => {
  for (const rate of [16_000, 44_100, 48_000]) {
    microphone({ rate });
    let recorder;
    const { clip, error, started } = await recording({ use: (r) => { recorder = r; }, onStart: () => {
      node.port.onmessage({ data: new Float32Array(1024).fill(0.1) });
      recorder.stop();
      assert.equal(track.stopped, 1, "the microphone is off at once");
    } });
    assert.equal(error, null);
    assert.equal(started, 1);
    assert.deepEqual([clip.sampleRate, clip.samples.length], [rate, 1034]);
    assert.equal(context.state, "closed");
  }
});

test("a recording stops by itself at 30 seconds exactly", async () => {
  microphone({ rate: 16_000 });
  const { clip, times } = await recording({ onStart: () => { for (let i = 0; i < 600; i++) node.port.onmessage?.({ data: new Float32Array(1024) }); } });
  assert.equal(clip.samples.length, 480_000);
  assert.equal(times.at(-1), 30);
  assert.ok(track.stopped);
});

test("each microphone problem has its own answer", async () => {
  for (const [refuse, expected] of [["NotAllowedError", "denied"], ["NotFoundError", "no-device"], ["NotReadableError", "device-busy"], ["TypeError", "unsupported"]]) {
    microphone({ refuse });
    assert.equal((await recording()).error.code, expected);
    assert.equal(context.state, "closed");
  }
  microphone();
  globalThis.isSecureContext = false;
  assert.equal((await recording()).error.code, "insecure");
});

test("permission given after cancelling still switches the microphone off", async () => {
  let allow;
  microphone({ wait: new Promise((done) => { allow = done; }) });
  let ended = false;
  const recorder = new Recorder({ limitSeconds: 30, onEnd: () => { ended = true; } });
  recorder.start();
  recorder.cancel();
  allow();
  await soon();
  assert.ok(track.stopped >= 1);
  assert.equal(ended, false);
  assert.equal(context.state, "closed");
});

test("an unplugged microphone keeps what was said", async () => {
  microphone();
  const { clip } = await recording({ onStart: () => { node.port.onmessage({ data: new Float32Array(1024) }); track.unplug(); } });
  assert.equal(clip.samples.length, 1034);
});

// ---------------------------------------------------------------- player
class FakeAudio extends EventTarget {
  src = ""; currentTime = 0; playing = false;
  load() { queueMicrotask(() => this.dispatchEvent(new Event("canplay"))); }
  async play() {
    if (FakeAudio.refuse) throw Object.assign(new Error("no"), { name: FakeAudio.refuse });
    this.playing = true;
  }
  pause() { this.playing = false; }
  removeAttribute() { this.src = ""; }
}

test("the player reports what is heard, and why nothing is", async () => {
  globalThis.Audio = FakeAudio;
  FakeAudio.refuse = "";
  const heard = [];
  const player = new Player((kind) => heard.push(kind));
  assert.equal(await player.ready("blob:a"), "ready");
  assert.equal(await player.play("original", "blob:a"), "playing");
  assert.equal(await player.play("generated", "blob:b"), "playing");
  assert.deepEqual(heard, ["original", "", "generated"]);
  player.forget("blob:a");
  assert.equal(player.kind, "generated");
  player.forget("blob:b");
  assert.equal(player.time, -1);
  FakeAudio.refuse = "NotAllowedError";
  assert.equal(await player.play("generated", "blob:b"), "blocked");
  FakeAudio.refuse = "NotSupportedError";
  assert.equal(await player.play("generated", "blob:b"), "failed");
  FakeAudio.refuse = "";
  const late = player.play("generated", "blob:b");
  player.stop();
  assert.equal(await late, "stopped");
});
