# WebGPU transcription

Use the asynchronous recognizer for mono PCM or WAV input. Both WebGPU
builds embed their English model and the CPU encoder. They need one local
ES module and a matching WASM file. Processing stays on the device.

## Build

Install Rust with the `wasm32-unknown-unknown` target and Node.js, then run

```sh
npm run build:webgpu                 # pkg/stt-webgpu.wasm
npm run build:webgpu -- --small      # pkg/stt-small-webgpu.wasm
```

Each command also writes `pkg/webgpu.mjs` and its TypeScript declarations.
The optional GPU builds have a few extra WASM exports. The 10 MiB cap
applies to the compact CPU-only build. The regular single-file WASM builds
still work with this wrapper on CPU.

## Browser

Serve these files over HTTPS or localhost. The browser supplies WebGPU
when available. To use the existing Studio, build its regular SDK too
(`npm run build` or `npm run build:small`), then run `npm run demo`. Open
`/demo/` or `/demo/?model=small` and enable **WebGPU for WAV files & sample**.
The badge reports the selected backend. Studio keeps the microphone,
non-WAV files, commands and voice filtering on the regular CPU engine.

```js
import { createRecognizer } from "./pkg/webgpu.mjs";

const model = await fetch("./pkg/stt-small-webgpu.wasm");
if (!model.ok) throw Error("Could not load STT");
const recognizer = await createRecognizer(await model.arrayBuffer(), {
  onFallback: reason => console.info("Using CPU", reason),
});
try {
  const audio = await fetch("./tests/data/henry.wav");
  const result = await recognizer.transcribeWav(await audio.arrayBuffer());
  console.log(recognizer.backend, result.text, result.words);
} finally {
  recognizer.dispose();
}
```

For PCM use `await recognizer.transcribe(samples, sampleRate)`. Supply a
mono `Float32Array` in the range −1 to 1 and a rate in Hz (default 16000).
For multiple calls, keep the same recognizer until the session ends.
Concurrent requests are serialized. The result contains the usual
`text`, `words`, `confidence` and `duration` fields.

## Node.js

Node environments without a built-in WebGPU implementation can supply
one. This example uses the optional `webgpu` package. Only install a native
provider you trust. A machine without this package can skip the dynamic
import entirely and use CPU.

```js
import { readFile } from "node:fs/promises";
import { createRecognizer } from "./pkg/webgpu.mjs";

let gpu = globalThis.navigator?.gpu;
if (!gpu) {
  try {
    const { create, globals } = await import("webgpu");
    Object.assign(globalThis, globals);
    gpu = create([]);
  } catch {
    gpu = null;
  }
}
const recognizer = await createRecognizer(
  await readFile("./pkg/stt-small-webgpu.wasm"), { gpu },
);
try {
  const result = await recognizer.transcribeWav(await readFile("./tests/data/henry.wav"));
  console.log(recognizer.backend, result.text);
} finally {
  recognizer.dispose();
}
```

## Backend behavior

- Omit `gpu` for automatic selection with `navigator.gpu`. Set `gpu: null`
  to stay on CPU and avoid GPU allocations.
- The host checks for a hardware adapter and compiles the compute pipelines
  once. Missing, software-only, lost or failing adapters trigger CPU fallback.
  A failed dispatch restarts the whole recording on CPU. Invalid audio is
  reported to the caller. It does not change the active backend.
- Read `backend` after transcription for the current backend. An automatic
  switch sets `fallbackReason` and calls the optional `onFallback` once.
  The request, initialization and dispatch timeout defaults to 15000 ms
  per operation. Override it with `timeoutMs` when needed.
- WGSL runs both subsampling convolutions, projection, 16 Conformer
  blocks with relative attention and depthwise convolution, and CTC
  logits. The CPU handles audio features, normalization of logits and
  decoding, including conditional retries. Model parameters are expanded
  once into about 50 MiB of GPU storage. Activations scale with the longest
  processed pass, bounded by the existing 24-second segmentation. Floating
  point roundoff can affect close decisions. Short clips may favor CPU,
  especially while GPU pipelines are being compiled.
- Live streaming, custom models, vocabulary hints and voice isolation
  remain available via the regular synchronous `STT` APIs.

## Validation

```sh
npm run test:webgpu -- --small
# With a compatible hardware adapter and the optional Node provider
npm run test:webgpu -- --small --gpu
```

Omit `--small` for the standard model. The hardware suite checks GPU
submission and real recordings against the CPU result, including word
timings and confidence. It also tests device destruction during a job,
multiple concurrent requests and a recording longer than a single pass.
The hardware test fails if no hardware adapter is available.
