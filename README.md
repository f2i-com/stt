# STT (`stt.computer`)

**STT** is an English speech-to-text and taught voice-command engine written in pure Rust and compiled to a **single self-contained WebAssembly file (`stt.wasm`)**. Sister project to [**TTS** (`tts.computer`)](https://github.com/f2i-com/tts).

Microphone streams, `.wav` / `.mp3` / `.webm` files, or `Float32Array` PCM go in — English transcripts with word-level timestamps & confidences, or matched voice commands, come out. **Zero servers, zero external WASM imports, and zero runtime dependencies.**

- **Single-file `stt.wasm`** (11.39 MiB raw, 10.88 MiB with Brotli) with **0 external WASM imports**. The optional [small build](#choosing-a-build) is **just under 10 MiB raw, 9.49 MiB with Brotli**. Both include the 13M-parameter Conformer-CTC, English spelling and context models, voice filter, noise suppression, DTW command matcher and JavaScript `STT` SDK.
- **Optional voice filter** can follow a recurring speaker automatically or use a voice you enrol. The three speaker networks take 362 KB combined. Audio stays on the device.
- **3.29% word error rate** on LibriSpeech `test-clean` using the default decoder in the [native benchmark](#conformer-dictation-accuracy), with **word-level start/end timestamps and CTC confidence scores**
- **[Optional WebGPU transcription](docs/webgpu.md)** runs the Conformer encoder on compatible hardware, with automatic CPU fallback for WAV and PCM recordings. Build the standalone browser or Node.js module with `npm run build:webgpu`.
- **128-bit WASM SIMD** and an inline Web Worker for `stt.listen()` keep microphone inference off the browser's main thread.
- **Taught voice commands + Hybrid mode** (`stt.teach()`, `stt.teachNext()`, `mode: "both"`) — enroll custom spoken commands in 1–3 examples via Dynamic Time Warping (**96.4%** digit accuracy, **93.9%** consumer microphone command accuracy) with zero neural network, or combine live commands and dictation simultaneously
- **Seamless companion to [`TTS`](https://github.com/f2i-com/tts)** — `stt.transcribe()` accepts RIFF `.wav` bytes, `Float32Array`, Web Audio `AudioBuffer`, browser `File`/`Blob`, or `{ samples, sampleRate }` objects returned directly by `TTS`

---

## Quick Start: Embed `stt.wasm` Anywhere

### Option 1: Single `.wasm` File Only (Zero `.js` Files, Zero `.bin` Files!)

Download **`stt.wasm`** from [Releases](https://github.com/f2i-com/stt/releases) and drop it next to any HTML file. Because `stt.wasm` has **zero external imports**, embeds the speech model, and carries its own JavaScript SDK internally (`stt_glue_ptr` / `stt_glue_len`), 4 lines load the complete `STT` engine:

```html
<!doctype html>
<button id="mic">Start Dictation</button>
<p id="transcript"></p>

<script type="module">
  // Load ONLY stt.wasm — the model and complete JavaScript `STT` SDK live inside the WASM!
  async function loadSTT(url = "./stt.wasm") {
    const { module, instance: { exports: w } } = await WebAssembly.instantiateStreaming(fetch(url));
    return Function("wasm", "wasmModule", new TextDecoder().decode(
      new Uint8Array(w.memory.buffer, w.stt_glue_ptr(), w.stt_glue_len())
    ))(w, module);
  }

  const { STT } = await loadSTT("./stt.wasm");
  const stt = new STT();

  document.getElementById("mic").onclick = async () => {
    await stt.listen({
      onPhrase: (p) => { document.getElementById("transcript").textContent += p.text + " "; },
    });
  };
</script>
```

### Option 2: ES Module Loader (`stt.js` + `stt.wasm`)

If you use a bundler (Vite, Webpack, Rollup) or strict CSP (`script-src 'self'`), import `stt.js`:

```js
import init, { STT, decodeWav } from "./stt.js";

await init(); // fetches ./stt.wasm (or pass a custom URL / Uint8Array)

const stt = new STT();
const mic = await stt.listen({
  onPhrase: (phrase) => console.log(phrase.text, phrase.words),
});
```

### Option 3: Node.js / Bun / Deno

```js
import fs from "node:fs";
import { initSync, STT } from "./pkg/stt.js";

initSync(fs.readFileSync("./pkg/stt.wasm"));

const stt = new STT();
const result = stt.transcribe(fs.readFileSync("./speech.wav"));
console.log(result.text, result.words);
```

*(Or without `stt.js` in Node: `const { module, instance: { exports: w } } = await WebAssembly.instantiate(fs.readFileSync("./stt.wasm"));` and unpack `stt_glue_ptr` / `stt_glue_len` identically to Option 1.)*

---

## JavaScript & WebAssembly API

### 1. One-Shot Transcription & Word Timestamps

`stt.transcribe(input, sampleRate?)` accepts:
- `Uint8Array` or `ArrayBuffer` of any RIFF `.wav` file (8- to 32-bit PCM, including 12- and 20-bit, or 32-bit float, mono or stereo, any sample rate — automatically downmixed and resampled to 16 kHz)
- `Float32Array` mono PCM in `-1..1` at `sampleRate` (defaults to `stt.sampleRate`)
- Browser `AudioBuffer`
- `{ samples, sampleRate }` (including the `Speech` object returned directly by `TTS.speak()`)

```js
const stt = new STT();

// Transcribe WAV bytes, PCM Float32Array, AudioBuffer, or TTS output:
const res = stt.transcribe(wavBytes);
console.log(res.text);  // "and henry might return to england at any moment"
console.log(res.words); // [{ word: "and", start: 0.56, end: 0.64, confidence: 0.99 }, ...]

// Plain string helper:
const text = stt.transcribeText(pcmFloat32, 48000);

// Async browser/URL helper (handles File, Blob, URL, .wav, .mp3, .webm, .ogg, .m4a):
const fromFile = await stt.transcribeFile(fileInput.files[0]);
```

`stt.transcribe()` and `stt.transcribeFile()` return:

| Field | Type | Description |
|---|---|---|
| `text` | `string` | Recognized lower-case English text |
| `words` | `Array<{ word, start, end, confidence }>` | Word timestamps in seconds and CTC confidence (`0..1`) |
| `duration` | `number` | Clip duration in seconds |
| `confidence` | `number` | Mean word confidence (`0..1`) |

Recordings of any length can be passed. Anything longer than 24 seconds is cut at pauses and transcribed in passes, so long files keep short-clip accuracy and speed: on six recordings of about two minutes each, a single pass per recording gave 3.27% WER at 3.9× real time, and the passes give 2.90% at 12.7×. Samples that are NaN or infinite are read as silence.

---

### Personal voice filter

Filtering starts off. In the [local demo](#build-test--run-demo-locally), open **Voice filter** and tick **Follow the main speaker automatically** before starting the microphone or transcribing a recording. No separate example is needed.

```js
const stt = new STT();
stt.setAutoSpeaker(true);
const result = await stt.transcribeFile(file);
const session = await stt.listen({ onPhrase: p => console.log(p.text) });
// Use session methods to change modes while listening.
await session.setAutoSpeaker(false);
await session.stop();
```

Automatic mode estimates which voice recurs across clear turns. For example, two or three phrases with short pauses give it evidence to follow that speaker if somebody talks over them later. It cannot tell who you are or who you want to hear. If everyone talks at once from the start, or there is no clear lead, it passes the audio through. It can choose the wrong person, and a background speaker may still get through.

Each file is analysed independently, including evidence from later in the recording. Live dictation can only use evidence heard so far. Early transcripts stay as emitted. The engine keeps up to 32 acoustic summaries in memory. A new session, `reset()` or re-enabling automatic mode starts fresh. Automatic selection applies only to dictation. It does not restrict taught commands.

Check `stt.autoSpeaker` for the automatic mode setting. Enabling it clears the manual profile, including its command filter. `stt.hasSpeaker` stays false and `exportSpeaker()` returns an empty array in automatic mode. Manual enrolment or import replaces automatic mode. `clearSpeaker()` disables both. In Rust use `stt.set_auto_speaker(true)?`.

#### Choosing a specific speaker

Choose **Record my voice** or **Choose WAV**. Speak naturally for 8–12 seconds in a quiet place, using the microphone you plan to use for dictation. This gives the filter a reference even when the recording starts with overlapping speech.

- **Filter dictation only when voices overlap** preserves likely solo speech from anyone. Choose this after enrolment if you normally dictate alone and want help when someone talks over you.
- Leave that box **unchecked** if you also want the engine to ignore other people speaking alone. This is the default after enrolment. It can reject your own voice if you change microphones or rooms.
- **Clear voice** removes the profile and stops filtering. If the entire recording has one speaker, leaving the filter off avoids any risk of rejection.

```js
const stt = new STT();
stt.enrollSpeaker(referenceWav); // WAV bytes, AudioBuffer or mono PCM with a sample rate
stt.setOverlapOnly(true); // Optional. All solo speakers can pass.
const result = stt.transcribe(conversationWav);
console.log(result.text, result.words);

const session = await stt.listen({ onPhrase: p => console.log(p.text) });
// During live capture, use the session methods to update the worker too.
await session.enrollSpeaker(otherVoicePcm, 16000);
await session.setOverlapOnly(true);
await session.clearSpeaker();
await session.stop();
```

- `stt.hasSpeaker` reports whether a manual profile is active. Use `stt.clearSpeaker()` outside a live session. Invalid or insufficient enrolment audio throws and leaves the previous profile unchanged. Only the first 30 seconds are analysed.
- `stt.exportSpeaker()` returns a copy of the derived profile (1,956 bytes in the default build), or an empty array when disabled. `stt.importSpeaker(bytes)` restores the profile and its overlap setting. Older 1,700-byte profiles still load with the earlier matching logic. Enrol again to use the new voice matcher and overlap-only mode.
- Treat profiles as sensitive data. The demo keeps them in memory and forgets them on reload. Profiles survive `reset()` and configuration changes and stay out of settings and command packs.
- Rust uses `stt.enroll_speaker(&samples, sample_rate)?`, `set_overlap_only(true)?`, `has_speaker()`, `clear_speaker()`, `export_speaker()` and `import_speaker(&bytes)?` on `STT`. The lower-level `Conformer` API stays speaker-independent.
- Dictation returns empty text if no speech matches. Times and duration refer to the original audio. Taught commands use voice matching before learning or recognising a command. A rejected example leaves `teachNext` armed.

Similar voices may still get through. Short clips, changes in microphone or room, and equally loud speakers can also cause missed words. **Do not use this for authentication or access control.** Record a speaker only with their consent.

### Optional word hints

When you know which names or words to expect, give the recognizer a short list. Hints are off by default. They apply to one-shot transcription and live dictation, including the dictation fallback in hybrid mode.

```js
const stt = new STT();
stt.setWordHints(["up", "down", "left", "right"]);
const result = stt.transcribe(wavBytes);
stt.setWordHints([]); // Clear before changing topics.
```

Set hints before calling `listen()`. During a live session, use `await session.setWordHints(["Henry", "O'Brien"])` to update both the engine and its microphone worker. In Rust, use `stt.set_word_hints(&["Henry".into()])?`.

Hints can favour a close acoustic alternative. They cannot force an exact transcript, and an unrelated hint can pull a word toward the wrong spelling. The recognizer still returns lowercase text and accepts words outside the list. Taught command matching is unchanged.

Each engine accepts up to 128 single words of up to 48 ASCII letters and internal apostrophes each. Matching ignores case. A failed update preserves the previous list. Hints survive `reset()` and are separate from `settings` and saved commands. Use the default `enhanced-decoding` build.

### 2. Live Browser Microphone (`stt.listen()`)

`await stt.listen(options)` opens the microphone via `AudioWorklet`, tracks the room's background noise floor in real time, splits speech cleanly at natural pauses, and automatically runs `STT` inside an **inline background Web Worker** (using the already-compiled `WebAssembly.Module` — zero extra network fetches) so transcription never blocks the main thread:

```js
const stt = new STT();

const session = await stt.listen({
  mode: "dictation", // "dictation" (default) | "commands" | "both"
  onPhrase: (p) => {
    console.log(p.text, p.words, `${p.durationSeconds.toFixed(1)}s in ${Math.round(p.tookMs)}ms`);
  },
  onSpeaking: (speaking) => console.log("speaking:", speaking),
  onLevel: ({ levelDb, floorDb, speaking }) => updateMeter(levelDb, floorDb, speaking),
});

// Control the live session at any time:
session.pause();
session.resume();
await session.flush(); // transcribe any phrase currently in progress
await session.stop();  // closes microphone tracks, AudioContext, and background Worker
```

Both `flush()` and `stop()` ask the AudioWorklet for its partial packet before finishing recognition. A suspended or failed audio context can prevent delivery. The SDK waits up to 500 ms for that packet.

Each microphone session starts with a fresh detector and stream clock, including when the worker is disabled. Enrolled commands and pending teaching requests carry over. Use `session.configure()` to adjust thresholds during a phrase without losing captured audio. It keeps the actual `AudioContext` sample rate even if a saved preset specifies a different one. Entering or leaving commands-only mode resets the detector.

---

### 3. Taught Voice Commands & Hybrid Mode (`"commands"` / `"both"`)

Teach custom spoken commands in 1–3 examples — matched by Dynamic Time Warping over normalized mel-cepstral + delta features with **zero neural network**. Use `mode: "commands"` for ultra-lightweight command control, or `mode: "both"` to trigger taught commands on short phrases while dictating everything else:

```js
const stt = new STT({ mode: "both" });

// Enroll from clips (WAV, Float32Array, AudioBuffer, or TTS output) or live via teachNext():
stt.teach("lights on", lightsOnWav);

const mic = await stt.listen({
  mode: "both",
  onCommand: (cmd) => {
    if (cmd.accepted) console.log("Command triggered:", cmd.label, cmd.distance);
  },
  onPhrase: (phrase) => {
    console.log("Dictated:", phrase.text);
  },
  onTaught: (ev) => {
    console.log(`Taught "${ev.label}" (${ev.count} examples)`);
  },
});

// Arm live microphone enrollment for the next spoken utterance:
await mic.teachNext("clear screen");

// Persist and restore taught commands (e.g. localStorage or IndexedDB):
const savedBytes = stt.exportCommands(); // Uint8Array
stt.importCommands(savedBytes);          // true
```

---

### 4. Low-Level Chunked Streaming (`push` / `flush`)

For custom audio pipelines (Node.js streams, WebRTC tracks, custom Workers, Electron):

```js
const stt = new STT({ sampleRate: 48000, mode: "dictation" });

for (const event of stt.push(float32Chunk)) {
  if (event.type === "phrase") {
    console.log(event.text, event.startSeconds, event.durationSeconds);
  }
}
for (const event of stt.flush()) {
  if (event.type === "phrase") console.log(event.text);
}
stt.free();
```

Dedicated single-purpose classes `Dictation` (`new Dictation(sampleRate, customModelBytes?)`) and `Listener` (`new Listener(sampleRate)`) are also exported alongside `STT`, plus `decodeWav(bytes)` and `encodeWav(samples, sampleRate)`.

---

### 5. Detection & Matching Controls

```js
new STT();                                        // 16 kHz, "dictation", embedded Conformer model
new STT(48000);                                   // 48 kHz input shorthand
new STT("commands");                              // zero-model DTW command mode
new STT({ sampleRate: 48000, mode: "both", hangMs: 500 });

stt.configure({ hangMs: 450, maxDistance: 4.2 }); // atomic validation & update
stt.settings;                                     // plain JSON-serializable settings object
```

| Option | Default | Effect |
|---|---|---|
| `sampleRate` | `16000` | Input PCM sample rate in Hz (`4000–384000`; auto-detected for `.wav` and `listen()`) |
| `mode` | `"dictation"` | `"dictation"`, `"commands"`, or `"both"` |
| `model` | *(embedded)* | Optional custom `STTW`/`VRCW` Conformer weight buffer (`Uint8Array`) |
| `hangMs` | `600` / `350` | Quiet duration in ms required to finish a phrase (`600` dictation, `350` commands) |
| `preRollMs` | `300` / `250` | Pre-onset audio kept in ms so soft initial consonants are preserved |
| `maxMs` | `20000` / `5000` | Maximum phrase duration in ms before automatic split |
| `softMaxMs` | `8000` | Phrase length in ms after which a brief pause (`softHangMs`) splits long speech |
| `softHangMs` | `150` | Brief pause in ms used once `softMaxMs` is reached |
| `onsetDb` | `15` | Normal onset above room noise in dB. In dictation and hybrid modes, a varying, pitched sound can start up to 7 dB lower if it also exceeds `releaseDb`. |
| `releaseDb` | `8` | Pause threshold in dB above room noise. In dictation and hybrid modes, a varying, pitched sound can continue up to 4 dB below this threshold while retaining at least half the configured margin. |
| `dropDb` | `35` | dB drop below utterance peak that also counts as paused |
| `minLevelDb` | `-78` / `-60` | Minimum block level for onset in dBFS (`-78` dictation and hybrid, `-60` commands). Raise this to ignore faint sounds. |
| `maxDistance` | `4.6` | Maximum DTW distance accepted for taught commands (lower = stricter) |
| `maxRatio` | `0.92` | Maximum `distance / runnerUpDistance` ratio accepted for taught commands |

---

### 6. Raw C-ABI WebAssembly Exports (Non-JS Hosts)

Because `stt.wasm` has **zero host imports**, any WebAssembly runtime (`wasmtime`, `wazero`, `wasmer`, Rust, Go, Python, C#) can call its linear-memory exports directly without JavaScript:

- `stt_new(opts_ptr, opts_len, model_ptr, model_len) -> handle` (`(0, 0, 0, 0)` for default `STT` with embedded Conformer model)
- `stt_set_word_hints(handle, ptr, len) -> 0` (UTF-8 JSON array of strings, `[]` clears the list)
- `stt_enroll_speaker(handle, f32_ptr, f32_len, sample_rate) -> 0`, `stt_clear_speaker(handle) -> 0`, `stt_has_speaker(handle) -> 0 | 1`
- `stt_set_overlap_only(handle, enabled) -> 0` takes 1 to preserve likely solo dictation and 0 for the default filter. Enrol a speaker first.
- `stt_export_speaker(handle) -> 0` (copy the bytes from `stt_bytes_ptr()` and `stt_bytes_len()`), `stt_import_speaker(handle, ptr, len) -> 0`. Negative status indicates an error.
- `stt_alloc(len) -> ptr` / `stt_alloc_f32(len) -> ptr`
- `stt_transcribe_wav(handle, wav_ptr, wav_len) -> 0` / `stt_transcribe_pcm(handle, f32_ptr, f32_len, sample_rate) -> 0`
- `stt_push(handle, f32_ptr, f32_len) -> event_count` / `stt_flush(handle) -> event_count`
- `stt_json_ptr() -> ptr`, `stt_json_len() -> len` (UTF-8 JSON transcript or events)
- `stt_drop(handle)`

---

## How It Works & Benchmarks

1. **Streaming Resampler & Adaptive Speech Segmenter** (`src/resample.rs`, `src/stream.rs`). Windowed-sinc resampling converts microphone audio to 16 kHz for dictation. The detector measures 10 ms blocks after removing DC bias and retains 250–300 ms of pre-roll. At startup, after a forced split or after 200 ms of digital silence, it checks for pitch and changes in level so the first word can be heard immediately. It estimates background noise from the 20th percentile of recent levels. During active dictation it uses the 5th percentile to keep a run of louder words from masking quieter ones. Commands-only mode keeps the stricter estimate throughout.
2. **Conformer-CTC Speech Recognition** (`src/conformer/`). This pure-Rust implementation of NVIDIA's 16-layer `stt_en_conformer_ctc_small` uses an 80-band log-mel frontend, convolutional subsampling, relative-positional multi-head self-attention, depthwise separable convolutions and 1,024-piece CTC decoding with word timestamps and confidence scores. The full-precision implementation was verified to within `1e-4` log-probability against the reference ONNX export. The default quantized weights change predictions, as measured below. For audio longer than 24 seconds, each pass ends in the quietest 200 ms between 12 and 24 seconds to limit attention costs.
3. **Few-Shot Voice Commands** (`src/frontend.rs`, `src/features.rs`, `src/dtw.rs`, `src/commands.rs`): Utterance-normalized MFCC + regression delta extraction with Sakoe-Chiba banded Dynamic Time Warping and runner-up ratio rejection.

### Personalised speaker isolation

The [dictation path](src/isolation.rs) checks turns across pauses. A small network estimates speaker similarity and whether voices overlap. The default mode combines similarity with [pitch and spectral statistics](src/speaker.rs) for solo voices. If every turn passes unchanged, the recogniser receives the original audio, including pauses. Overlap-only mode skips the solo identity check and requires stronger evidence of competing speech.

With a manually enrolled voice, a tentative overlap can lead the mask to suppress the enrolled speaker. If the speaker passes the solo identity check but the mask would keep less than 40% of the spectral magnitude, the filter leaves the audio intact. This safeguard only applies after the target passes the minimum presence check. A confident overlap still triggers separation.

For solo dictation with at least three seconds of active enrolment speech, a close match also considers how the spectral features vary together. This can help recognise the speaker when the balance of frequencies changes. Short enrolments and taught commands keep their original matching rules.

For mixtures, the [separator](src/conformer/separate.rs) refines the two voices together. Each estimate also uses frames where that person appears to dominate. Both passes reuse the existing weights. In the initial manual estimate, the enrolled voice has 2.5 times the weight of the local foreground estimate.

Automatic selection compares the voice print, pitch profile and acoustic features already computed by the separator. It needs a clear solo example and a match across a pause. A less certain example can support a clear one. Each uninterrupted turn contributes up to three seconds, so a single long interruption has limited influence. The leader needs three seconds of support, at least 55% of the weighted total and a margin over competing voices.

If those votes are inconclusive, two clear turns that closely match in both directions can still guide separation. Together they must last at least three seconds. The selector also needs a third turn and abstains if another independent pair has comparable support. This fallback passes solo speech through and only separates a confident overlap when the estimated target share is 30–70%.

If the selector still abstains on a fresh recording with at least three turns, it tries shorter windows of about two seconds. A clear return must match the leading voice more strongly than the competing voice. This retry only guides overlap and leaves the original history intact.

Close matches across turns count more than marginal ones. A clear voice that has little support from other turns can serve as the competing voice. The selector excludes its entire turn from the main voice profile. A short return can help establish that a voice recurs without changing the profile. Automatic references stay in memory and are never exported.

If the first vote finds no clear competitor, the selector looks again for a contrasting example. It uses the least supported turn only if a third turn independently confirms the main voice by a sufficient margin. This preserves the speaker choice and keeps the proposed competitor's entire turn out of the main voice profile, even when the voices are similar enough to vote for each other.

Brief interruptions can be hard to detect across a long turn. If the usual selector has a competing voice and the whole-turn overlap score is just below the threshold, it checks two-second windows half a second apart. Two consecutive windows must indicate overlap and the target share must be 30–70%.

When the voices sound alike, automatic mode checks whether the mixture has shifted from the main voice towards the competing one. If so, it emphasises their acoustic differences and subtracts less of the estimated background, which can contain parts of the main speaker's words. If both masks claim the same sounds, the separator also emphasises features that distinguish the main voice from the current mixture. This adjustment applies only to that turn.

A [contrast network](tools/finetune_joint.py) compares both voices even when their individual masks claim the same sounds. If no second voice sample is available, a confident overlap lets the filter estimate that voice from the sound removed by the first mask. This works with manual enrolment and automatic selection. The estimate is discarded after the turn.

The network first predicts a mask for the full spectrum, then tracks 16 frequency bands separately to refine that prediction. It uses the original target reference and sharpens the masks while estimating local voices. The final audio uses a softer mask with 30% of the first prediction and 70% of the second. These extra passes cost processing time.

After separation, a single gain caps the turn at 0.006 RMS. For turns over 1.5 seconds without hints, both builds can retry uncertain multi-word phrases with a 20 ms delay. Automatic mode reads the audio at half level first to reduce interference, then at full level to recover quieter consonants. Manually enrolled voices use the reverse order. Automatic mode allows an extra 40 ms of timing difference when both readings support the same word piece over silence. This can cost an extra recognition pass on overlapping speech. Solo audio bypasses the mask and uses the usual decoder settings.

For long files with a competing speaker, automatic mode checks whether an equally quiet pause would avoid an extra pass through overlapping speech. It moves a cut only if the new plan needs fewer passes and keeps a verified overlap together. The 24-second limit on each pass still applies.

Taught commands always use the pitch and spectral matcher when enrolled. Dictation turns shorter than 750 ms use that matcher in default mode and pass through in overlap-only mode. To omit the neural speaker models and keep basic voice matching, build with `--no-default-features --features embedded-model,context-model,noise-suppression`. Re-enrol if you switch between builds with and without the separator.

#### Automatic mode at equal loudness

The [automatic benchmark](src/isolation/benchmark.rs) simulates 120 conversations with 40 LibriSpeech readers and 720 distinct clips. It feeds two to four solo turns from the recurring reader and one from the other reader in [a fixed order](tests/data/automatic.tsv). Each context turn supplies up to four seconds. Two new sentences then play together at equal RMS. Only the competing sentence is cropped or padded. Scoring uses the full target sentence, including missed words when the filter rejects speech. There are 2,499 target words. The benchmark supplies turn boundaries, so live microphone endpoint detection is a separate test.

| Native target WER | Standard | Small |
|---|---:|---:|
| Filter off | 82.83% | 83.27% |
| Previous automatic, all 120 mixtures | 24.85% | 25.97% |
| Automatic, all 120 mixtures | 23.21% | 23.57% |
| Automatic, 60 same-sex pairs | 33.75% | 34.25% |
| Automatic, 60 cross-sex pairs | 13.56% | 13.79% |

Both builds identified the recurring reader in 114 conversations, abstained in five and made one other or ambiguous selection. The standard build went from 621 to 580 word errors and the small build from 649 to 589. Automatic mode preserved the original audio and pass boundaries on all 2,620 standalone files and on 119 of 120 clean final turns replayed with conversation history. Continuous overlap from the start gives the filter no clear example to follow.

The [WASM benchmark](tools/bench_wasm.mjs) runs complete recordings with 800 ms pauses. It passes one buffer per conversation and uses word timestamps to score just the final mixture. Scores can differ from the native test because the file decoder finds its own turns and can use evidence from the entire recording. The benchmark uses the group labels only to report errors. Speaker selection has no access to the reader IDs or sex labels.

#### Similar voices at equal loudness

The [second set](tests/data/similar.tsv) pairs each reader with two acoustically similar readers. Each partner ranked among the three closest of 19 same-sex candidates on [separate calibration recordings](tests/data/README.md#similar-voices-at-equal-loudness). The 80 trials use different recordings from development, with the same readers. These are simulated mixtures and the similarity scores use acoustic features rather than listener judgements.

| Automatic WASM WER, complete recordings | Standard before | Standard now | Small before | Small now |
|---|---:|---:|---:|---:|
| Similar voices, 80 recordings, 1,605 target words | 43.80% (703) | 41.62% (668) | 44.30% (711) | 42.24% (678) |
| Closest partner within that set, 37 recordings, 747 target words | 42.97% (321) | 40.83% (305) | 44.31% (331) | 41.23% (308) |
| Broader set, 120 recordings, 2,499 target words | 24.69% (617) | 22.41% (560) | 25.21% (630) | 22.29% (557) |
| Same-sex pairs within the broader set, 1,194 target words | 34.34% (410) | 31.99% (382) | 35.18% (420) | 31.91% (381) |
| Cross-sex pairs within the broader set, 1,305 target words | 15.86% (207) | 13.64% (178) | 16.09% (210) | 13.49% (176) |

Counts in parentheses are word errors. On the 80 similar-voice recordings the standard build made 35 fewer errors and the small build made 33 fewer. The [closest partner subset](tests/data/closest.txt) includes 37 readers whose closest match was available for a trial. On that subset the standard build made 16 fewer errors (5.0% relative reduction) and the small build made 23 fewer (6.9%). These fixed tests helped compare changes. The training clips for the separator came from separate datasets.

With known turn boundaries, automatic similar-voice WER fell from 45.05% to 42.80% (723 to 687 errors) on standard and from 46.04% to 44.36% (739 to 712) on small. Both identified the target in 77 of 80 cases and abstained in three, as before. All 80 clean replays passed unchanged. Even with the correct speaker selected, substantial word errors remain during overlap.

The [manual enrolment test](src/isolation/benchmark.rs) replays the same mixtures with only the target reader's earlier solo clips for enrolment. Each clip supplies up to four seconds. The filter receives no reference for the competing voice. The standard build made 231 fewer word errors overall and 100 fewer on the closest pairs, a 24.8% relative reduction on that subset.

| Native WER with target enrolled | Standard before | Standard now | Small before | Small now |
|---|---:|---:|---:|---:|
| All 80 similar pairs, 1,605 words | 58.75% (943) | 44.36% (712) | 57.69% (926) | 45.23% (726) |
| Closest 37 pairs, 747 words | 54.08% (404) | 40.70% (304) | 52.48% (392) | 42.44% (317) |

The optional [CMU ARCTIC check](tests/data/README.md#transfer-to-cmu-arctic) uses seven different speakers in 84 equal-volume mixtures. It covers every same-sex pairing without ranking them by similarity. On 743 target words, native WER rose from 47.24% to 47.51% (351 to 353 errors) on standard and from 46.70% to 49.66% (347 to 369) on small. Both identified 83 targets, abstained once and preserved all 84 clean replays. Results varied by pair. For example, the only female pair had 72.94% WER on standard across 24 trials, one fewer error than before. The commands below include this check when the recordings are installed.

```sh
cargo test --release --lib isolation::benchmark -- --include-ignored --nocapture --test-threads=1
cargo test --release --lib --features small-model isolation::benchmark -- --include-ignored --nocapture --test-threads=1
```

#### Manual enrolment

The native release benchmark used 160 trials across 40 LibriSpeech `test-clean` readers and 3,298 target words. Each profile used the first 12 seconds of that reader's audio. Evaluation used other sentences. The benchmark pairs recordings of similar length, mixes them at a fixed RMS ratio and scores only the target transcript. Rejected target words count as deletions. Lower word error rates are better.

| Input | Filter off | Previous enrolled | Current enrolled | Current overlap only | Small build, enrolled |
|---|---:|---:|---:|---:|---:|
| Target speaking alone | 3.15% | 7.79% | 6.91% | 3.15% | 6.79% |
| Both voices equally loud | 82.38% | 35.35% | **24.74%** | 25.68% | 25.50% |
| Target 6 dB louder | 44.42% | 20.98% | **18.98%** | 20.10% | 19.07% |

The filter-off and overlap-only columns use the standard build. Overlap-only mode matched all 160 unfiltered solo targets and passed all 160 other speakers alone. After manual enrolment, both builds produced text for 148 solo targets, matched unfiltered text on 141 and rejected 146 other speakers. On these 160 sentences the unfiltered small build scored 2.97% WER.

A second solo check uses the first six unused sentences per reader after enrolment (`nearby`), covering 5,644 words. Standard enrolled WER rose from 3.60% to 3.76% (203 to 212 errors). The filter accepted 238 of 240 targets, down from 239, and rejected 211 other speakers, up from 210. With the filter off, errors rose from 177 to 179. For a single speaker in a quiet room, leave filtering off or use overlap-only mode to avoid losing an entire sentence to a failed voice match.

These overlaps were simulated and the same readers informed development. Results vary by voice and room. At equal loudness, standard enrolled WER fell from 47.16% to 34.25% on the 80 same-sex pairs and from 24.19% to 15.75% on the 80 cross-sex pairs. The filter can leave competing words or drop target speech. It returns a transcript without a separated audio file. Other benchmarks below use the filter off unless indicated.

```sh
cargo run --release --example speakers -- n=160 skip=240 threads=8
cargo run --release --example speakers -- n=160 skip=240 threads=8 overlap-only
cargo run --release --features small-model --example speakers -- n=160 skip=240 threads=8
cargo run --release --example speakers -- n=240 threads=8 nearby
```

### Context and background noise

The default build includes two independent stages for dictation, including streamed dictation. Both run on the device. Neither affects DTW matching for taught commands.

- [Noise suppression](src/conformer/denoise.rs) estimates persistent background sound from quieter moments. It attenuates frequencies with a high noise level and preserves timing. It skips clips shorter than 1.5 seconds and recordings without a clear background noise floor. It cannot identify a preferred speaker or separate overlapping voices.
- A [compact English trigram model](src/conformer/context.rs) considers up to two words on each side of an uncertain word. For example, if both “two” and “to” fit the audio in “I want two see”, the context can favor “to”. This stage changes only one word per comparison and protects explicit word hints, common negations and words outside its vocabulary. It can only choose tokens proposed by the acoustic model. It has no generative text component.

For an offline comparison without either stage, build with `--no-default-features --features embedded-model,enhanced-decoding`. Add `context-model` or `noise-suppression` to that comma-separated list to enable just one. To try the original int8 weights with the current decoder, append `model=models/conformer_small_int8.bin` to a dictation benchmark.

### Live speech detection

The dictation detector checks for pitch and a changing level near the background noise floor. It averages groups of samples before checking pitch so high-frequency noise is less likely to hide a quiet syllable. This helps keep a phrase together through a dip in volume. The minimum level and maximum drop from the phrase peak still apply.

These comparisons replay the same recordings in 1,024-sample packets at 16 kHz without hints. The original detector used int8 weights. The previous and current standard builds use the same mixed-precision acoustic weights.

| Streaming input | Metric | Original detector | Earlier mixed-precision build | Previous standard | Current standard |
|---|---|---:|---:|---:|---:|
| LibriSpeech, clean | WER | 4.55% | 3.40% | 3.31% | **3.29%** |
| With exercise bike at 10 dB SNR | WER | 16.10% | 9.57% | 9.22% | **8.81%** |
| With running water at 10 dB SNR | WER | 17.31% | 9.76% | **9.06%** | 9.22% |
| With exercise bike at 5 dB SNR | WER | — | — | 22.03% | **21.08%** |
| With running water at 5 dB SNR | WER | — | — | 18.88% | **18.72%** |
| Scaled to −60 dBFS peak, 16-bit PCM | WER | 100% | 6.57% | 6.46% | **6.40%** |
| Speech Commands, 4,074 isolated words | Exact match | 78.5% | 80.6% | 82.7% | **82.7%** |
| Speech Commands, 408 background clips | Clips that triggered detection | **19** | 23 | 22 | 22 |
| Same 408 clips | Clips that produced text | 2 | 5 | 1 | **1** |

Calling `flush()` during speech now removes that phrase from the detector's background estimate while preserving earlier room tone. This helps it catch the start of a quieter phrase after a loud one. Consecutive microphone sessions can share an `AudioContext`. If a session fails to start, the SDK releases the microphone and context it opened.

The LibriSpeech rows use clips 601–900 of `test-clean` (5,143 reference words). The noisy trials mix recordings from the Speech Commands background folder at a fixed signal-to-noise ratio, with one second of room sound on each side. At 5 dB, bike errors fell from 1,133 to 1,084 and water errors from 971 to 963. At 10 dB, water errors rose from 466 to 474. The quiet trial scales each recording separately. The original detector required a block above −60 dBFS, so it missed every clip in that trial. These are simulated conditions. Real microphones and automatic gain control can behave differently.

For faint speech, use the dictation defaults. If background sounds trigger too often, try `await session.configure({ minLevelDb: -60, onsetDb: 18 })`. Commands-only mode retains its stricter thresholds. In a separate test of 7,885 streamed taught words from 100 speakers, the original and revised detectors matched the correct label on 80.4% of clips before rejection.

```sh
cargo run --release --example bench -- librispeech stream skip=600 n=300
cargo run --release --example bench -- librispeech stream skip=600 n=300 noise=exercise_bike snr=10
cargo run --release --example bench -- librispeech stream skip=600 n=300 noise=running_tap snr=10
cargo run --release --example bench -- librispeech stream skip=600 n=300 noise=exercise_bike snr=5
cargo run --release --example bench -- librispeech stream skip=600 n=300 noise=running_tap snr=5
cargo run --release --example bench -- librispeech stream skip=600 n=300 peak=0.001 pcm16
cargo run --release --example bench -- commands stream silence
cargo run --release --example bench -- live stream speakers=100
```

### Conformer Dictation Accuracy

These are native release builds without vocabulary hints. Lower word error rates (WER) and higher exact match rates are better. The older default shown in this table used 127 quantization levels for the main encoder projections. The current default uses 103 levels, lossless entropy coding and the decoder changes below.

| Dataset | Metric | Greedy CTC, int8 | Enhanced, int8 | Older default, 127 levels | Current default |
|---|---|---:|---:|---:|---:|
| LibriSpeech `test-clean`, 2,620 clips | WER | 3.70% | 3.44% | 3.37% | **3.29%** |
| LibriSpeech, first 300 clips scaled to −60 dBFS peak, 16-bit PCM | WER | — | 3.19% | 3.18% | **2.88%** |
| CMU ARCTIC B, 7 speakers × 200 sentences | WER | 3.90% | 3.69% | 3.86% | **3.65%** |
| CMU ARCTIC A, 7 speakers × 200 sentences | WER | 4.04% | 3.71% | 3.83% | **3.54%** |
| Speech Commands, 10 isolated words, 4,074 clips | Exact match | 72.2% | 80.6% | 80.5% | **82.4%** |
| Speech Commands, 25 other words, 100 clips each | Exact match | 69.6% | 74.7% | 74.3% | **75.1%** |
| Speech Commands `_silence_`, 408 clips | Non-empty transcripts | 10 | 7 | 8 | **5** |

The decoder can split an unfamiliar spelling into two words when a close acoustic alternative preserves the prefix and the surrounding words. If the ending changes, both words need support from the spelling index and context model. The decoder protects hints, negations and recognised compounds.

For multi-word speech longer than 1.5 seconds without hints, the standard decoder can now retry an uncertain reading even if all spellings are familiar. It shifts the audio by 20 ms and compares both readings. The confidence threshold scales with the number of words to limit the extra processing.

Compared with the preceding 103-level build, this reduced errors from 1,743 to 1,729 across 52,576 LibriSpeech reference words. Exact sentence matches rose from 62.6% to 62.7%. On ARCTIC B, errors fell from 464 to 458 across 12,554 words. On ARCTIC A, they fell from 456 to 446 across 12,600 words. These datasets informed development and precision selection. Results can vary with the speaker and recording conditions.

Use hints only when they fit the topic. In the previous build, supplying all ten command words raised exact matches on those words from 80.5% to 88.9% but lowered accuracy on the 25 unrelated words from 74.3% to 73.8%.

On a separate set of 3,500 clips (the first 100 entries per word in Speech Commands `validation_list.txt`), exact matches went from 75.2% with the previous build to 76.2% with the compact build. These were whole-clip runs without hints.

The [enhanced decoder](src/conformer/refine.rs) also handles faint audio, spelling and isolated words on the device.

- For very quiet recordings, limited gain before mel feature extraction helps preserve consonants. The decoder removes a dominant DC offset before noise estimation. A single click that carries more than half the recording's energy can be replaced using neighbouring samples so it doesn't disable gain. For phrases longer than 1.5 seconds with an abrupt start, the decoder can add 40 ms of context before the audio, then map predictions back to the original timeline.
- A second or more of digital silence at either end can distort feature normalisation. The decoder trims whole 40 ms frames of zeros, keeping at least 160 ms of context. It preserves the original duration and word times. In a replay of 1,000 Speech Commands clips with two seconds of zeros on each side, exact matches rose from 50.7% to 78.5%. Both builds produced text on four of 408 background clips padded the same way.
- When two adjacent frames emit the same token, the decoder can check a replacement against word hints and context. Both frames must support the replacement within the same total score limit as a single frame.
- When a spelling is unfamiliar, the decoder can try changes to two nearby token predictions under a shared score limit. Weaker alternatives need support from both the spelling index and the context vocabulary. It can also split or join a word if the letters and surrounding words stay the same. For an uncertain phrase with an unresolved spelling, one extra pass shifted by 20 ms can replace a single word while preserving its neighbours. Rare names can still be mistaken for familiar words. Add hints for names you expect.
- For an uncertain isolated word up to 1.5 seconds long, the model processes two copies together. Short predictions can retry with shifts of 20, 30 and 10 ms while confidence remains low. Paired retries need matching readings on the two copies and a better average acoustic score, with a small preference for hints. The small model has [additional retries](#choosing-a-build). These cost processing time. Word times stay within the original recording.
- With noise suppression enabled, a weak single-word prediction on a 0.75–1.5 second clip can be suppressed when the loud and quiet frames differ by less than 8 dB. This reduces false transcripts on steady noise. It can also suppress a very even, quiet utterance.

Run the benchmarks with the datasets unpacked under `data/` or `STT_DATA`. To compare greedy decoding, insert `--no-default-features --features embedded-model` before `--example` and omit `hints`. This also leaves out the English index. Build the current WASM locally with `npm run build` to use the new decoder.

```sh
cargo run --release --example bench -- librispeech
cargo run --release --example bench -- arctic
cargo run --release --example bench -- arctic set=a
cargo run --release --example bench -- commands silence other
cargo run --release --example bench -- commands n=1000 pad_ms=2000 silence
cargo run --release --example bench -- commands validation
cargo run --release --example bench -- commands silence other hints
cargo run --release --example bench -- librispeech n=300 peak=0.001 pcm16
```

The Node.js WASM smoke test measured **9–14× real time** on the included sentence in local runs without concurrent benchmarks. Use `node tests/smoke.mjs` after building to check your own device. Longer audio, short-word retries and CPU load affect processing time.

### Taught Voice Commands (Zero Neural Network)

| Benchmark | 1 example | 2 examples | 3 examples |
|---|---|---|---|
| Free Spoken Digit Dataset (10 digits, 6 speakers, 2,820 test clips) | 93.8% | — | **96.4%** |
| Google Speech Commands (~22 words, 400 speakers, consumer microphones) | 83.8% | 91.2% | **93.9%** |

For a microphone gate test, run `cargo run --release --example bench -- fsdd gated`. Each held-out digit is surrounded by one second of zeros on both sides and streamed through the detector. With three examples per digit and default rejection thresholds, correctly accepted digits rose from 1,420 to 2,102 out of 2,820 after the onset change. The table above measures top-1 matching on already isolated clips.

---

## Build, Test & Run Demo Locally

Requires Rust (with `rustup target add wasm32-unknown-unknown`) and Node.js 18+:

```sh
npm run build      # produces pkg/stt.wasm, pkg/stt.wasm.br, pkg/stt.js and pkg/stt.d.ts
npm test           # runs Rust release unit tests + Node WASM smoke tests
npm run build:small  # optional pkg/stt-small.wasm and pkg/stt-small.wasm.br
npm run test:small   # runs the same checks with the smaller model
npm run demo       # starts local studio at http://localhost:8081/demo/

# Native CLI example:
cargo run --release --example transcribe -- --words tests/data/henry.wav
cargo run --release --example transcribe -- --json tests/data/henry.wav
cargo run --release --no-default-features --example transcribe -- --model models/conformer_small_compact.bin tests/data/henry.wav
```

### Choosing a build

The demo uses the standard model by default. To try the small model after building it, open [the small demo](http://localhost:8081/demo/?model=small). Both share the same SDK. Enabling WebGPU loads a second module on the first WAV transcription.

For a ready-to-host Studio, extract [stt-demo-site.zip](https://github.com/f2i-com/stt/releases/download/v1.3.0/stt-demo-site.zip) into a folder on an HTTPS server. To build it yourself, run `npm run build`, `npm run build:small`, `npm run build:webgpu`, `npm run build:webgpu -- --small`, then `npm run build:site`. Serve `target/studio/` with JavaScript MIME types for `.js` and `.mjs`, and `application/wasm` for `.wasm`.

That folder is the whole of [stt.computer](https://stt.computer/), and it also works in a subfolder. Its [speech-to-speech demo](https://stt.computer/#speech-to-speech) writes down a sentence and has a [TTS](https://github.com/f2i-com/tts) character read the corrected words, all in the browser. `build:site` needs Node.js 22. The first time, it downloads the TTS release pinned in `tools/tts.lock.json` and checks it. The demo itself is a pinned copy from TTS in `demo/speech-demo`. Change it there, then run `npm run update:speech-demo -- ../tts`. [How it works, and how to test both projects together](demo/speech-demo/README.md).

```js
import init, { STT } from "./pkg/stt.js";
await init(new URL("./pkg/stt-small.wasm", import.meta.url));
const stt = new STT();
stt.setAutoSpeaker(true);
```

| Local benchmark | Standard | Small |
|---|---:|---:|
| Raw module | 11,947,520 bytes | 10,481,345 bytes |
| Brotli download | 11,409,378 bytes | 9,945,861 bytes |
| LibriSpeech clean WER, 2,620 clips | **3.29%** | 3.30% |
| LibriSpeech quiet WER, first 300 clips | **2.88%** | 2.98% |
| Speech Commands exact matches, 4,074 clips | 82.4% | **82.7%** |
| Speech Commands other words, 2,500 clips | **75.1%** | 74.4% |
| Speech Commands validation, 3,500 clips | 76.2% | **76.4%** |
| Exercise bike streamed WER, 10 dB | **8.81%** | 8.83% |
| Running water streamed WER, 10 dB | 9.22% | **8.89%** |
| Automatic equal-volume speech WER, 120 mixtures | **23.21%** | 23.57% |
| Automatic similar-voice WER, 80 mixtures | **42.80%** | 44.36% |
| Enrolled equal-volume speech WER, 160 mixtures | **24.74%** | 25.50% |

On 52,576 clean words, the small model made 1,736 errors and standard made 1,729. They matched 62.6% and 62.7% of sentences exactly. In the earlier background test both produced text for five of 408 clips. These datasets informed development. Small differences may reverse on another microphone or voice.

The small decoder compares uncertain phrases against a second reading delayed by 20 ms. When both readings agree, their words take priority over a conflicting merge. If combining word pieces creates an unfamiliar spelling, an original reading can repair up to two words with the surrounding text unchanged. These checks keep the chosen path's confidence and timings. Uncertain isolated words can get a retry with 200 ms of silence between copies, then shorter versions centred on the original clip and a final shifted single copy. Extra inference costs CPU time. Both models expand to the same dimensions in memory.

Scores come from native release builds, using the commands above. Add `--features small-model` before `--example` to reproduce the small decoder and weights together. File sizes come from local WASM builds and vary by toolchain. The small build checks that the raw module is below 10 MiB (10,485,760 bytes). Install Binaryen for `wasm-opt` SIMD optimisation. If needed, the build retries using Rust's size optimisation.

To check the actual modules with automatic mode enabled, build both files and run the following commands. The [Node benchmark](tools/bench_wasm.mjs) samples evenly across the local LibriSpeech file list. On this 300-file sample (5,992 words), small made 218 errors (3.64%) and standard made 222 (3.70%). Omit `n=300` to score all files or `--auto` to disable automatic mode.

```sh
node tools/bench_wasm.mjs --auto n=300 threads=8
node tools/bench_wasm.mjs --small --auto n=300 threads=8
node tools/bench_wasm.mjs --auto --mixtures threads=12
node tools/bench_wasm.mjs --auto --similar threads=12
node tools/bench_wasm.mjs --small --auto --mixtures threads=12
node tools/bench_wasm.mjs --small --auto --similar threads=12
```

### Design references for the small build

- [PyCTCDecode](https://github.com/kensho-technologies/pyctcdecode) combines CTC word pieces and language scores. [Distill's CTC guide](https://distill.pub/2017/ctc/) explains why multiple alignments can imply one text. This decoder keeps its search bounded to two timing offsets for phrases and the embedded English tables.
- [pyannote.audio](https://github.com/pyannote/pyannote-audio/blob/main/src/pyannote/audio/pipelines/speaker_diarization.py) can exclude overlapping speech when extracting speaker embeddings. [VoiceFilter](https://arxiv.org/abs/1810.04826) conditions a spectrogram mask on a speaker reference. Here a clear turn anchors automatic selection and the existing separator checks a possible second voice.
- [whisper.cpp](https://github.com/ggml-org/whisper.cpp) demonstrates integer weight quantisation and [sherpa-onnx](https://k2-fsa.github.io/sherpa/onnx/wasm/hf-spaces.html) provides browser examples with WASM SIMD. This package uses its own mixed-precision weights and SIMD kernels. The size limit covers the model, decoder, voice filter and JS glue together.

### Serving the compressed module

The local gzip sizes were 11,466,850 bytes for the standard build and 10,020,591 bytes for the small build. The acoustic weights are already entropy coded. Brotli further reduces the small module by 5.1%.

The build precompresses the final WASM at Brotli quality 11. Keep fetching **`stt.wasm`**. The demo server sends the bytes from `stt.wasm.br` if the client accepts Brotli and serves the raw module otherwise. On your own server, keep both files together and configure precompressed responses on the same URL. Return `Content-Type: application/wasm` and `Vary: Accept-Encoding` on both versions, and add `Content-Encoding: br` only on the compressed response. Browsers decode it before WebAssembly streaming compilation.

For local file reads or an ordinary static host without content negotiation, use `stt.wasm`. The compressed file alone is not an executable module. Compression reduces bytes transferred. The engine still expands acoustic weights to floating point at startup.

For a lightweight build without embedded speech weights or language data, run `cargo build --release --no-default-features --target wasm32-unknown-unknown --lib`. This retains the command engine and accepts custom weights at runtime.

---

## Third-Party Data & Attribution

- The embedded `models/conformer_small_compact.bin`, `models/conformer_small_6bit.bin` and earlier exports are quantized conversions of **NVIDIA's `stt_en_conformer_ctc_small`**, licensed under [CC-BY-4.0](https://creativecommons.org/licenses/by/4.0/). See [model credits](./models/README.md).
- `models/english_context.bin` contains pruned and quantized scores from the [public-domain LibriSpeech language model on OpenSLR](https://www.openslr.org/11/).
- `models/english_words.bin` is a filtered and hashed index of [david47k's English word list](https://github.com/david47k/top-english-wordlists) based on Google Books Ngrams, licensed under [CC BY 3.0](https://creativecommons.org/licenses/by/3.0/). See [model credits and regeneration instructions](./models/README.md).
- `models/speaker_mask.bin`, `models/speaker_contrast.bin` and `models/voice_filter.bin` were trained locally on Google Speech Commands v0.02 training speakers and [Mini LibriSpeech train-clean-5](https://www.openslr.org/31/). See [training instructions and credits](./models/README.md).
- The [test recordings](./tests/data/README.md) come from LibriSpeech `test-clean` (© Vassil Panayotov, [CC-BY-4.0](https://creativecommons.org/licenses/by/4.0/)).
- The website's speech-to-speech demo uses the engine and voices from [TTS](https://github.com/f2i-com/tts) and characters from [bot.computer](https://github.com/f2i-com/bot), both under the Apache License 2.0. TTS pronunciations come from the CMU Pronouncing Dictionary (BSD 2-Clause). The website's fonts use the SIL Open Font License 1.1. See [all credits](./demo/public/NOTICE.txt).
- All Rust DSP, Conformer inference, DTW command recognition, and WebAssembly code is original to this project with zero runtime dependencies.

## License

STT is created by [f2i.com](https://f2i.com) and released as open source under the [Apache License 2.0](LICENSE).

The embedded speech model and English word index are third-party works under their own licences: CC BY 4.0 for NVIDIA's model and CC BY 3.0 for the word list. If you share STT or a product that includes it, keep the credits listed above.
