// Run the SDK's actual inline processor with asynchronous ports and a fake mic.
import assert from "node:assert/strict";

export async function checkWorklet({ STT, decodeWav }, enrollmentWav) {
  const original = globalThis.AudioWorkletNode;
  const originalWorker = globalThis.Worker;
  const originalContext = globalThis.AudioContext;
  const navigatorDescriptor = Object.getOwnPropertyDescriptor(globalThis, "navigator");
  let Processor, tap, processor;
  const ctx = {
    sampleRate: 16000,
    state: "running",
    audioWorklet: {
      async addModule(url) {
        const source = await (await fetch(url)).text();
        class Base {
          port = { postMessage: (data) => queueMicrotask(() => tap.port.onmessage?.({ data })) };
        }
        Function("AudioWorkletProcessor", "registerProcessor", source)(Base, (_, ctor) => {
          assert.equal(Processor, undefined, "a context cannot register the same processor twice");
          Processor = ctor;
        });
      },
    },
    createMediaStreamSource: () => ({ connect() {}, disconnect() {} }),
  };
  const stt = new STT("commands");
  const received = [];
  const boundaries = [];
  stt.push = (samples) => { received.push(...samples); return []; };
  stt.flush = () => { boundaries.push(received.length); return []; };
  const listen = () => stt.listen({ stream: {}, audioContext: ctx, worker: false });
  const feed = (frames, value) => {
    for (let i = 0; i < frames; i++) processor.process([[new Float32Array(128).fill(value)]]);
  };
  try {
    globalThis.AudioWorkletNode = class {
      constructor(_ctx, _name, options) {
        assert.equal(options.channelCount, 1);
        assert.equal(options.channelCountMode, "explicit");
        tap = this;
        processor = new Processor();
        this.port = {
          postMessage: (data) => queueMicrotask(() => processor.port.onmessage({ data })),
          close() {},
        };
      }
      disconnect() {}
    };
    // A rejected Worklet module must release the SDK's own microphone and
    // context. The same error must leave caller-owned resources untouched.
    let stopped = 0, closedContexts = 0, attempts = 0;
    const stream = { getTracks: () => [{ stop() { stopped++; } }] };
    const blocked = {
      ...ctx,
      audioWorklet: { async addModule() { attempts++; throw new Error("blocked module"); } },
      async close() { closedContexts++; },
    };
    Object.defineProperty(globalThis, "navigator", {
      configurable: true, value: { mediaDevices: { async getUserMedia() { return stream; } } },
    });
    globalThis.AudioContext = class { constructor() { return blocked; } };
    await assert.rejects(stt.listen({ worker: false }), /blocked module/);
    await assert.rejects(stt.listen({ worker: false, stream, audioContext: blocked }), /blocked module/);
    assert.equal(attempts, 2, "failed Worklet loads may be retried");
    assert.equal(stopped, 1);
    assert.equal(closedContexts, 1);

    // The non-worker path reuses its engine. A loud room in a previous
    // session must not mask the first quiet word in a new recording.
    const dict = new STT();
    const record = async (samples) => {
      const phrases = [];
      const mic = await dict.listen({
        stream: {}, audioContext: ctx, worker: false, onPhrase: (p) => phrases.push(p),
      });
      for (let i = 0; i < samples.length; i += 128) {
        processor.process([[samples.subarray(i, i + 128)]]);
      }
      await mic.stop();
      return phrases;
    };
    try {
      const hum = Float32Array.from({ length: 16000 }, (_, i) => 0.02 * Math.sin(i * Math.PI / 40));
      assert.deepEqual(await record(hum), []);
      const quiet = decodeWav(enrollmentWav).samples.subarray(41 * 160, 71 * 160).map((v) => 0.1 * v);
      const phrases = await record(quiet);
      assert.deepEqual(phrases.map((p) => p.text), ["henry"]);
      assert.equal(phrases[0].startSeconds, 0);
    } finally {
      dict.free();
    }

    stt.teachNext("before");
    const session = await listen();
    assert.equal(stt.teaching, "before");
    stt.cancelTeach();
    assert.equal(stt.settings.minLevelDb, -60);
    await session.configure({ mode: "dictation" });
    assert.equal(stt.settings.minLevelDb, -78);
    assert.equal((await session.configure(48000)).sampleRate, ctx.sampleRate);
    await assert.rejects(session.configure({ sampleRate: NaN }), /sampleRate/);
    await session.configure({ minLevelDb: -55 });
    await session.configure({ mode: "commands" });
    assert.equal(stt.settings.minLevelDb, -55);
    feed(11, 1); // One full packet in flight and 384 samples in the worklet.
    await session.flush();
    await session.flush();
    feed(2, 2);
    session.pause();
    await Promise.resolve();
    feed(3, 3);
    await session.flush();
    session.resume();
    await Promise.resolve();
    feed(9, 4);
    await session.stop();
    await session.stop();
    assert.deepEqual(boundaries, [1408, 1408, 1664, 2816]);
    assert.deepEqual(received, [...Array(1408).fill(1), ...Array(256).fill(2), ...Array(1152).fill(4)]);

    // Execute the SDK's worker source with a separate real WASM instance.
    // Deliver messages asynchronously in order, as on a worker port.
    const messages = [], speakerStates = [], automaticStates = [];
    let corruptProfile = false;
    globalThis.Worker = class {
      constructor(url) {
        this.scope = {
          postMessage: (data) => {
            if (data.type === "ready" || (data.type === "reply" && data.id === this.speakerId)) {
              const state = data.type === "ready" ? data : data.value;
              speakerStates.push(state.hasSpeaker);
              automaticStates.push(state.autoSpeaker);
            }
            queueMicrotask(() => this.onmessage({ data }));
          },
        };
        this.ready = fetch(url).then((res) => res.text()).then((src) => Function("self", src)(this.scope));
      }
      postMessage(message, transfer = []) {
        const data = structuredClone(message, { transfer });
        messages.push(data.type);
        if (data.type === "init" || data.type === "setSpeaker") {
          if (data.type === "setSpeaker") this.speakerId = data.id;
          if (data.autoSpeaker) assert.equal(data.speaker, null);
          if (data.speaker) {
            assert.deepEqual(new Uint8Array(data.speaker), stt.exportSpeaker());
            if (corruptProfile) data.speaker = new ArrayBuffer(1);
          }
        }
        this.ready = this.ready.then(() => this.scope.onmessage({ data }))
          .catch((err) => this.onerror(err));
      }
      terminate() {}
    };
    const speaking = [], events = [];
    stt.enrollSpeaker(enrollmentWav);
    const workerSession = await stt.listen({
      stream: {}, audioContext: ctx, worker: true,
      onSpeaking: (v) => speaking.push(v), onEvent: (e) => events.push(e),
    });
    assert.ok(workerSession.usingWorker);
    assert.ok(stt.hasSpeaker);
    feed(1, 0);
    await workerSession.clearSpeaker();
    assert.deepEqual(messages, ["init", "audio", "flush", "setSpeaker"]);
    assert.equal(stt.hasSpeaker, false);
    // Restoring controls from another device cannot change the rate of this mic.
    const preset = Object.freeze({ sampleRate: 48000, hangMs: 400 });
    const applied = await workerSession.configure(preset);
    assert.equal(applied.sampleRate, ctx.sampleRate);
    assert.equal(stt.sampleRate, ctx.sampleRate);
    assert.equal(applied.hangMs, preset.hangMs);
    workerSession.pause();
    corruptProfile = true;
    await assert.rejects(workerSession.enrollSpeaker(enrollmentWav));
    assert.equal(stt.hasSpeaker, false, "failed worker update rolls back local enrollment");
    corruptProfile = false;
    await workerSession.enrollSpeaker(enrollmentWav);
    assert.ok(workerSession.paused && processor.paused);
    assert.ok(stt.hasSpeaker);
    await assert.rejects(workerSession.enrollSpeaker(new Float32Array(48000), 16000));
    assert.ok(stt.hasSpeaker);
    const originalProfile = stt.exportSpeaker();
    await workerSession.setOverlapOnly(true);
    assert.notDeepEqual(stt.exportSpeaker(), originalProfile);
    assert.ok(workerSession.paused && processor.paused);
    await workerSession.setOverlapOnly(false);
    assert.deepEqual(stt.exportSpeaker(), originalProfile);
    await workerSession.clearSpeaker();
    assert.deepEqual(speakerStates, [true, false, true, true, true, false]);
    workerSession.resume();
    await Promise.resolve();
    await workerSession.teachNext("tone");
    const pcm = Float32Array.from({ length: 186 * 128 }, (_, i) =>
      (i < 16000 ? 0.001 : 0.2) * Math.sin(i * Math.PI / 40));
    for (let i = 0; i < pcm.length; i += 128) processor.process([[pcm.subarray(i, i + 128)]]);
    await workerSession.flush();
    assert.equal(stt.teaching, undefined);
    assert.equal(stt.commandCount("tone"), 1);
    await workerSession.stop();
    assert.deepEqual(speaking, [true, false]);
    assert.deepEqual(events.map((e) => e.type), ["taught"]);
    const end = events[0].startSeconds + events[0].durationSeconds;
    assert.ok(Math.abs(end - (128 + pcm.length) / ctx.sampleRate) < 1e-9);

    // A command armed before listen() must also reach the next worker.
    stt.teachNext("before");
    const armed = await stt.listen({ stream: {}, audioContext: ctx, worker: true });
    assert.ok(armed.usingWorker);
    for (let i = 0; i < pcm.length; i += 128) processor.process([[pcm.subarray(i, i + 128)]]);
    await armed.stop();
    assert.equal(stt.teaching, undefined);
    assert.equal(stt.commandCount("before"), 1);

    // Automatic selection transfers only the opt-in flag. A failed manual
    // enrollment must leave both engines in automatic mode.
    stt.configure("dictation");
    assert.equal(stt.autoSpeaker, false);
    assert.throws(() => stt.setAutoSpeaker("false"), TypeError);
    stt.importSpeaker(originalProfile);
    stt.setAutoSpeaker(false);
    assert.deepEqual(stt.exportSpeaker(), originalProfile);
    stt.setAutoSpeaker(true);
    assert.equal(stt.hasSpeaker, false);
    assert.equal(stt.exportSpeaker().length, 0);
    assert.throws(() => stt.setOverlapOnly(true));
    assert.throws(() => stt.importSpeaker(new Uint8Array(1)));
    stt.reset();
    assert.equal(stt.autoSpeaker, true);
    const firstAuto = automaticStates.length;
    const auto = await stt.listen({ stream: {}, audioContext: ctx, worker: true });
    assert.ok(auto.usingWorker);
    auto.pause();
    const before = messages.length;
    await assert.rejects(auto.setAutoSpeaker(1), TypeError);
    assert.equal(messages.length, before);
    corruptProfile = true;
    await assert.rejects(auto.enrollSpeaker(enrollmentWav));
    assert.equal(stt.autoSpeaker, true);
    corruptProfile = false;
    await auto.enrollSpeaker(enrollmentWav);
    assert.ok(stt.hasSpeaker && !stt.autoSpeaker);
    await auto.setAutoSpeaker(true);
    assert.ok(stt.autoSpeaker && !stt.hasSpeaker);
    await auto.setAutoSpeaker(false);
    assert.ok(!stt.autoSpeaker && !stt.hasSpeaker);
    await auto.setAutoSpeaker(true);
    await auto.clearSpeaker();
    assert.equal(stt.autoSpeaker, false);
    assert.ok(auto.paused && processor.paused);
    assert.deepEqual(automaticStates.slice(firstAuto), [true, false, true, false, true, false]);
    await auto.stop();
    stt.setAutoSpeaker(true);
    stt.importSpeaker(originalProfile);
    assert.ok(stt.hasSpeaker && !stt.autoSpeaker);
    stt.configure("commands");

    // A worker that cannot import the profile must not process mic audio.
    corruptProfile = true;
    stt.enrollSpeaker(enrollmentWav);
    const fallback = await stt.listen({ stream: {}, audioContext: ctx, worker: true });
    assert.equal(fallback.usingWorker, false);
    assert.ok(stt.hasSpeaker);
    await fallback.clearSpeaker();
    assert.equal(stt.hasSpeaker, false);
    await fallback.stop();

    let requests = 0;
    const failed = await listen();
    tap.port.postMessage = () => { requests++; };
    tap.onprocessorerror();
    await failed.stop();
    const closed = await listen();
    ctx.state = "closed";
    tap.port.postMessage = () => { requests++; };
    await closed.stop();
    assert.equal(requests, 0);
  } finally {
    stt.free();
    if (original === undefined) delete globalThis.AudioWorkletNode;
    else globalThis.AudioWorkletNode = original;
    if (originalWorker === undefined) delete globalThis.Worker;
    else globalThis.Worker = originalWorker;
    if (originalContext === undefined) delete globalThis.AudioContext;
    else globalThis.AudioContext = originalContext;
    if (navigatorDescriptor) Object.defineProperty(globalThis, "navigator", navigatorDescriptor);
    else delete globalThis.navigator;
  }
}
