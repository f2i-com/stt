// npm run test:webgpu -- [--small] [--gpu]
// --gpu requires hardware and the optional Node WebGPU provider "webgpu".
import assert from "node:assert/strict";
import fs from "node:fs";
import { createRecognizer } from "../src/webgpu.mjs";

const small = process.argv.includes("--small");
const hardware = process.argv.includes("--gpu");
const pkg = new URL("../pkg/", import.meta.url);
const module = new WebAssembly.Module(fs.readFileSync(
  new URL(small ? "stt-small-webgpu.wasm" : "stt-webgpu.wasm", pkg)));
assert.deepEqual(WebAssembly.Module.imports(module), []);
const clips = ["henry", "beauty", "fellow"].map(name =>
  fs.readFileSync(new URL("./data/" + name + ".wav", import.meta.url)));
const cpu = await createRecognizer(module, { gpu: null });
assert.equal(cpu.backend, "cpu");
assert.equal(cpu.fallbackReason, null);
const reference = await cpu.transcribeWav(clips[0]);
assert.equal(reference.text, "and henry might return to england at any moment");

function compare(result, expected) {
  assert.equal(result.text, expected.text);
  assert.equal(result.duration, expected.duration);
  assert.ok(Math.abs(result.confidence - expected.confidence) < 0.001);
  assert.equal(result.words.length, expected.words.length);
  result.words.forEach((word, i) => {
    const ref = expected.words[i];
    assert.equal(word.word, ref.word);
    assert.equal(word.start, ref.start);
    assert.equal(word.end, ref.end);
    assert.ok(Math.abs(word.confidence - ref.confidence) < 0.002);
  });
}

for (const requestAdapter of [
  async () => null,
  async () => ({ info: { isFallbackAdapter: true } }),
  async () => ({ isFallbackAdapter: true }),
  async () => { throw Error("Adapter unavailable"); },
  async () => ({ requestDevice() { throw Error("Device unavailable"); } }),
  () => new Promise(() => {}),
]) {
  const errors = [];
  const instance = await createRecognizer(module, {
    gpu: { requestAdapter }, timeoutMs: 100, onFallback: reason => errors.push(reason),
  });
  assert.equal(instance.backend, "cpu");
  assert.ok(instance.fallbackReason);
  assert.deepEqual(errors, [instance.fallbackReason]);
  compare(await instance.transcribeWav(clips[0]), reference);
  instance.dispose();
  await assert.rejects(instance.transcribeWav(clips[0]), /disposed/);
}
console.log("CPU, software adapter, denied, unavailable and stalled WebGPU checks passed.");

if (hardware) {
  const { create, globals } = await import(process.env.STT_WEBGPU_MODULE || "webgpu");
  Object.assign(globalThis, globals);
  let issued;
  const provider = create([]);
  // Observe submission and inject loss without relying on a particular
  // graphics driver. Bind methods against real WebGPU objects for brand checks.
  let submissions = 0, lose = false;
  const wrapped = (object, overrides) => new Proxy(object, {
    get(target, key) {
      if (key in overrides) return overrides[key];
      const value = target[key];
      return typeof value === "function" ? value.bind(target) : value;
    },
  });
  const instance = await createRecognizer(module, { gpu: {
    async requestAdapter() {
      const adapter = await provider.requestAdapter();
      assert.ok(adapter);
      return wrapped(adapter, {
        async requestDevice() {
          issued = await adapter.requestDevice();
          const queue = wrapped(issued.queue, {
            submit(commands) {
              submissions++;
              issued.queue.submit(commands);
              if (lose) issued.destroy();
            },
          });
          return wrapped(issued, { queue });
        },
      });
    },
  } });
  try {
    assert.equal(instance.backend, "webgpu", instance.fallbackReason);
    await assert.rejects(instance.transcribeWav(new Uint8Array(15)));
    assert.equal(instance.backend, "webgpu");
    const batch = [0, 1, 2].map(i => instance.transcribeWav(clips[i]));
    const results = await Promise.all(batch);
    for (let i = 0; i < clips.length; i++) compare(results[i], await cpu.transcribeWav(clips[i]));
    assert.ok(submissions >= clips.length);
    assert.equal((await instance.transcribe(new Float32Array(16000))).text, "");

    const data = clips[0].subarray(44);
    const samples = Float32Array.from(new Int16Array(
      data.buffer, data.byteOffset, data.byteLength / 2), x => x / 32768);
    const speech = new Float32Array(samples.length * 9);
    for (let i = 0; i < 9; ++i) speech.set(samples, samples.length * i);
    const before = submissions;
    compare(await instance.transcribe(speech), await cpu.transcribe(speech));
    assert.ok(submissions - before >= 2, "long audio must use multiple passes");
    assert.equal(instance.backend, "webgpu", instance.fallbackReason);

    const benchmark = async engine => {
      const durations = [];
      for (let i = 0; i < 5; ++i) {
        const t = performance.now();
        compare(await engine.transcribeWav(clips[0]), reference);
        durations.push(performance.now() - t);
      }
      return durations.sort((a,b) => a-b)[2].toFixed(1);
    };
    const cpuMs = await benchmark(cpu);
    const gpuMs = await benchmark(instance);
    assert.equal(instance.backend, "webgpu");
    console.log(`henry.wav warm median (5 runs) CPU ${cpuMs} ms, WebGPU ${gpuMs} ms`);

    lose = true;
    compare(await instance.transcribeWav(clips[0]), reference);
    assert.equal(instance.backend, "cpu");
    assert.ok(instance.fallbackReason);
    const submitted = submissions;
    compare(await instance.transcribeWav(clips[0]), reference);
    assert.equal(submissions, submitted);
    console.log("Real WebGPU, parity, multi-pass audio, serialized jobs and device loss passed.");
  } finally {
    instance.dispose();
  }
}
cpu.dispose();
