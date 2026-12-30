# STT · English speech recognition in the browser

[Try Large](https://stt.computer/?model=large#studio) · [Try Nano](https://stt.computer/?model=nano#studio) · [Download a build](https://github.com/f2i-com/stt/releases) · [Compare accuracy](docs/playground.md)

STT transcribes live speech and audio files on your device. Each model comes in a single WebAssembly file with its JavaScript SDK and no external WASM imports. You can also teach custom voice commands and combine them with dictation.

**Version 1.4.0** adds two English models trained with Australian speech. Large is the playground default. Nano uses about half the download. Both run on the CPU and use the same API.

| Playground model | WASM | Raw size | Brotli | File WER | Streaming WER |
|---|---|---:|---:|---:|---:|
| [Nano](https://stt.computer/?model=nano#studio) | `stt-nano.wasm` | 9.92 MB | 9.48 MB | 11.54% | 11.91% |
| [Large](https://stt.computer/?model=large#studio) | `stt-large.wasm` | 19.23 MB | 18.51 MB | **10.85%** | **11.21%** |

Lower word error rate (WER) is better. These results include repetitions and fillers across 19,808 words from ten unscripted Australian customer service role-plays. The [benchmark guide](docs/playground.md) explains the test, limitations and how to score your own recording. Sizes use decimal MB for the complete recognition module. Working memory and optional speech synthesis are separate.

The original [Standard and Small builds](#choosing-a-build) remain available. An SDK call to `init()` without an argument still loads `stt.wasm` (Standard).

- **Voice filtering** can follow a recurring speaker or a voice you enrol. The three speaker networks take about 361 KB combined.
- **Word timings and confidence scores** are available with each transcript.
- **[Optional WebGPU transcription](docs/webgpu.md)** accelerates WAV and PCM inputs on supported devices with Standard and Small. The microphone uses the CPU.
- **128-bit WASM SIMD** and an inline Web Worker for `stt.listen()` keep microphone inference off the browser's main thread.
- **Voice commands and Hybrid mode** use dynamic time warping to match spoken commands from one to three examples. Use `stt.teach()` or `stt.teachNext()` to register a command and `mode: "both"` to combine commands with dictation.
- **[TTS integration](https://github.com/f2i-com/tts)** lets you pass the `{ samples, sampleRate }` returned by `TTS.speak()` directly to `stt.transcribe()`. Use `stt.transcribeFile()` for a browser `File` or `Blob`.

---

## Quick start

### Single WebAssembly file

Download `stt-large.wasm` or `stt-nano.wasm` from [Releases](https://github.com/f2i-com/stt/releases) and put it next to your HTML file. Serve the folder over HTTPS or localhost with the MIME type `application/wasm`. This example runs the SDK embedded in the module, so use it only with a trusted build.

```html
<!doctype html>
<button id="mic">Start Dictation</button>
<p id="transcript"></p>

<script type="module">
  async function loadSTT(url) {
    const { module, instance: { exports: w } } = await WebAssembly.instantiateStreaming(fetch(url));
    return Function("wasm", "wasmModule", new TextDecoder().decode(
      new Uint8Array(w.memory.buffer, w.stt_glue_ptr(), w.stt_glue_len())
    ))(w, module);
  }

  const { STT } = await loadSTT("./stt-large.wasm");
  const stt = new STT();

  document.getElementById("mic").onclick = async () => {
    await stt.listen({
      onPhrase: (p) => { document.getElementById("transcript").textContent += p.text + " "; },
    });
  };
</script>
```

### JavaScript module loader

The external SDK avoids evaluating the embedded JavaScript. Pass the URL of the model you want to use.

```js
import init, { STT, decodeWav } from "./stt.js";

await init(new URL("./stt-nano.wasm", import.meta.url));

const stt = new STT();
const mic = await stt.listen({
  onPhrase: (phrase) => console.log(phrase.text, phrase.words),
});
```

### Node.js, Bun or Deno

```js
import fs from "node:fs";
import { initSync, STT } from "./pkg/stt.js";

initSync(fs.readFileSync("./pkg/stt.wasm"));

const stt = new STT();
const result = stt.transcribe(fs.readFileSync("./speech.wav"));
console.log(result.text, result.words);
```

The single-file example also works in Node.js. Replace `WebAssembly.instantiateStreaming(fetch(url))` with `WebAssembly.instantiate(fs.readFileSync(url))`.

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

In the playground, open **Settings** and enter names or terms in **Word hints** and click **Apply** before starting the microphone. Hints apply to files too. Studio uses the CPU while hints are active. Use **Clear hints** to go back to the default decoder.

The decoder checks whether a hint matches the initial reading or a close acoustic alternative. If none match, the normal phrase search, missing word endings and second reading remain available. A matching hint still protects the first reading from those wider changes. Adding a long list of common words can therefore hurt accuracy.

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
| `softHangMs` | `300` / `150` | Brief pause in ms used once `softMaxMs` is reached (dictation and hybrid / commands) |
| `onsetDb` | `15` | Normal onset above room noise in dB. In dictation and hybrid modes, a varying, pitched sound can start up to 7 dB lower, or 9 dB lower in steady background noise, if it also exceeds `releaseDb`. |
| `releaseDb` | `6` / `8` | Pause threshold in dB above room noise (dictation and hybrid / commands). In dictation and hybrid modes, a varying, pitched sound can continue up to 4 dB below this threshold while retaining at least half the configured margin. |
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

The following engineering benchmarks cover the original Standard and Small builds unless labelled otherwise. See the [Nano and Large benchmarks](docs/playground.md#word-error-rates) for the two playground models.

1. **Streaming Resampler & Adaptive Speech Segmenter** (`src/resample.rs`, `src/stream.rs`). Windowed-sinc resampling converts microphone audio to 16 kHz for dictation. The detector measures 10 ms blocks after removing DC bias and retains 250–300 ms of pre-roll. At startup, after a forced split or after 200 ms of digital silence, it checks for pitch and changes in level so the first word can be heard immediately. It estimates background noise from the 20th percentile of recent levels. During active dictation it uses the 5th percentile to keep a run of louder words from masking quieter ones. Commands-only mode keeps the stricter estimate throughout.
2. **Conformer-CTC Speech Recognition** (`src/conformer/`). This pure-Rust implementation of NVIDIA's 16-layer `stt_en_conformer_ctc_small` uses an 80-band log-mel frontend, convolutional subsampling, relative-positional multi-head self-attention, depthwise separable convolutions and 1,024-piece CTC decoding with word timestamps and confidence scores. The full-precision implementation was verified to within `1e-4` log-probability against the reference ONNX export. The default quantized weights change predictions, as measured below. For audio longer than 24 seconds, each pass ends in the quietest 200 ms between 12 and 24 seconds to limit attention costs.
3. **Few-Shot Voice Commands** (`src/frontend.rs`, `src/features.rs`, `src/dtw.rs`, `src/commands.rs`): Utterance-normalized MFCC + regression delta extraction with Sakoe-Chiba banded Dynamic Time Warping and runner-up ratio rejection.

### Personalised speaker isolation

The [dictation path](src/isolation.rs) checks turns across pauses. A small network estimates speaker similarity and whether voices overlap. The default mode combines similarity with [pitch and spectral statistics](src/speaker.rs) for solo voices. If every turn passes unchanged, the recogniser receives the original audio, including pauses. Overlap-only mode skips the solo identity check and requires stronger evidence of competing speech.

With a manually enrolled voice, a tentative overlap can lead the mask to suppress the enrolled speaker. If the speaker passes the solo identity check but the mask would keep less than 40% of the spectral magnitude, the filter leaves the audio intact. This safeguard only applies after the target passes the minimum presence check. A confident overlap still triggers separation.

For solo dictation with at least three seconds of active enrolment speech, a close match also considers how the spectral features vary together. This can help recognise the speaker when the balance of frequencies changes. For replies with one second or less of active speech, this extra evidence can only strengthen a match. Longer replies can provide evidence against a match, with the full penalty available after four seconds. Short enrolments and taught commands keep their original matching rules.

For mixtures, the [separator](src/conformer/separate.rs) refines the two voices together. Each estimate also uses frames where that person appears to dominate. Both passes reuse the existing weights. In the initial manual estimate, the enrolled voice has 2.5 times the weight of the local foreground estimate.

Automatic selection compares the voice print, pitch profile and acoustic features already computed by the separator. It needs a clear solo example and a match across a pause. A less certain example can support a clear one. Each uninterrupted turn contributes up to three seconds, so a single long interruption has limited influence. The leader needs three seconds of support, at least 55% of the weighted total and a margin over competing voices.

If those votes are inconclusive, two clear turns that closely match in both directions can still guide separation. Together they must last at least three seconds. The selector also needs a third turn and abstains if another independent pair has comparable support. This fallback passes solo speech through and only separates a confident overlap when the estimated target share is 30–70%.

If the selector still abstains on a fresh recording with at least three turns, it tries shorter windows of about two seconds. A clear return must match the leading voice more strongly than the competing voice. This retry only guides overlap and leaves the original history intact.

If both attempts fail, a recording with at least four turns and exactly two distinct, clear observations has one more check. An uncertain return by one of the voices must occupy a whole, unsplit turn of at least two seconds. The acoustic match must be strong in both directions, with a clear margin over the competing voice. Conflicting returns cause the selector to abstain. The return contributes no audio to either profile. This fallback can guide separation of a confident, balanced overlap and leaves solo speech alone.

Close matches across turns count more than marginal ones. A clear voice that has little support from other turns can serve as the competing voice. The selector excludes its entire turn from the main voice profile. A short return can help establish that a voice recurs without changing the profile. Automatic references stay in memory and are never exported.

If the first vote finds no clear competitor, the selector looks again for a contrasting example. It uses the least supported turn only if a third turn independently confirms the main voice. With exactly three clear observations from different turns, a narrow lead can suffice when the same two turns also match each other more strongly on voice prints than either matches the third. This preserves the speaker choice and keeps the proposed competitor's entire turn out of the main voice profile, even when the voices are similar enough to vote for each other.

Brief interruptions can be hard to detect across a long turn. If the usual selector has a competing voice and the whole-turn overlap score is just below the threshold, it checks two-second windows half a second apart. Two consecutive windows must indicate overlap. For these tentative cases, each speaker must account for at least a third of the estimated spectral magnitude.

When the voices sound alike, automatic mode checks whether the mixture has shifted from the main voice towards the competing one. If so, it emphasises their acoustic differences and subtracts less of the estimated background, which can contain parts of the main speaker's words. If both masks claim the same sounds, the separator also emphasises features that distinguish the main voice from the current mixture. This adjustment applies only to that turn.

A [contrast network](tools/finetune_joint.py) compares both voices even when their individual masks claim the same sounds. If no second voice sample is available, a confident overlap lets the filter estimate that voice from the sound removed by the first mask. This works with manual enrolment and automatic selection. The estimate is discarded after the turn.

The network first predicts a mask for the full spectrum, then tracks 16 frequency bands separately to refine that prediction. Two [training runs](models/README.md) on 251 LibriSpeech readers teach the separator how much speech belongs to the target and how to recover that speech when voices overlap. A final calibration step combines those objectives in one decoder. During recognition the filter retains the original target reference and sharpens the masks while estimating local voices. The final audio uses a softer mask with 30% of the first prediction and 70% of the second. These extra passes cost processing time.

After separation, a single gain caps the turn at 0.006 RMS. For turns over 1.5 seconds with no matching hint, both builds can retry uncertain multi-word phrases with a 20 ms delay. Automatic mode reads the audio at half level first to reduce interference, then at full level to recover quieter consonants. Manually enrolled voices use the reverse order. Automatic mode allows an extra 40 ms of timing difference when both readings support the same word piece over silence. In the standard build, automatic mode gives a word piece less weight if both readings support it weakly or the full-level retry gives it very little support. In the small build, if either reading favours silence, the other must supply an extra log unit of evidence for that piece. This can cost an extra recognition pass on overlapping speech. Solo audio bypasses the mask and uses the usual decoder settings.

For long files with a competing speaker, automatic mode checks whether an equally quiet pause would avoid an extra pass through overlapping speech. It moves a cut only if the new plan needs fewer passes and keeps a verified overlap together. The 24-second limit on each pass still applies.

Taught commands always use the pitch and spectral matcher when enrolled. Dictation turns shorter than 750 ms use that matcher in default mode and pass through in overlap-only mode. To omit the neural speaker models and keep basic voice matching, build with `--no-default-features --features embedded-model,context-model,noise-suppression`. Re-enrol if you switch between builds with and without the separator.

#### Automatic mode at equal loudness

The [automatic benchmark](src/isolation/benchmark.rs) simulates 120 conversations with 40 LibriSpeech readers and 720 distinct clips. It feeds two to four solo turns from the recurring reader and one from the other reader in [a fixed order](tests/data/automatic.tsv). Each context turn supplies up to four seconds. Two new sentences then play together at equal RMS. Only the competing sentence is cropped or padded. Scoring uses the full target sentence, including missed words when the filter rejects speech. There are 2,499 target words. The benchmark supplies turn boundaries, so live microphone endpoint detection is a separate test.

| Native target WER | Standard | Small |
|---|---:|---:|
| Filter off | 82.75% | 82.91% |
| Automatic v1.1.0, all 120 mixtures | 23.21% | 23.57% |
| Automatic, all 120 mixtures | 20.33% | 20.01% |
| Automatic, 60 same-sex pairs | 29.31% | 28.56% |
| Automatic, 60 cross-sex pairs | 12.11% | 12.18% |

Both builds identified the recurring reader in 114 conversations, abstained in five and made one other or ambiguous selection. Standard made 508 word errors and small made 500, previously 516 and 512 respectively. Automatic mode preserved the original audio and pass boundaries on all 2,620 standalone files and on 119 of 120 clean final turns replayed with conversation history. Continuous overlap from the start gives the filter no clear example to follow.

The [WASM benchmark](tools/bench_wasm.mjs) runs complete recordings with 800 ms pauses. It passes one buffer per conversation and uses word timestamps to score just the final mixture. Scores can differ from the native test because the file decoder finds its own turns and can use evidence from the entire recording. The benchmark uses the group labels only to report errors. Speaker selection has no access to the reader IDs or sex labels.

#### Similar voices at equal loudness

The [second set](tests/data/similar.tsv) pairs each reader with two acoustically similar readers. Each partner ranked among the three closest of 19 same-sex candidates on [separate calibration recordings](tests/data/README.md#similar-voices-at-equal-loudness). The 80 trials use different recordings from development, with the same readers. These are simulated mixtures. Acoustic features determine similarity. The previous columns use the earlier local build with the same separator weights, before the changes to automatic speaker selection and overlap decoding. These simulated recordings informed development.

| Automatic WASM WER, complete recordings | Previous standard | Standard now | Previous small | Small now |
|---|---:|---:|---:|---:|
| Similar voices, 80 recordings, 1,605 target words | 35.58% (571) | 34.33% (551) | 36.45% (585) | 35.08% (563) |
| Closest partner within that set, 37 recordings, 747 target words | 36.01% (269) | 34.94% (261) | 37.08% (277) | 35.48% (265) |
| Fresh sentences from 25 of those pairs, 41 recordings, 842 target words | 42.64% (359) | 37.05% (312) | 43.35% (365) | 38.60% (325) |
| Broader set, 120 recordings, 2,499 target words | 20.41% (510) | 20.29% (507) | 20.69% (517) | 20.57% (514) |
| Same-sex pairs within the broader set, 1,194 target words | 29.23% (349) | 28.98% (346) | 29.23% (349) | 29.40% (351) |
| Cross-sex pairs within the broader set, 1,305 target words | 12.34% (161) | 12.34% (161) | 12.87% (168) | 12.49% (163) |

Counts in parentheses are word errors. The [closest partner subset](tests/data/closest.txt) includes 37 readers whose closest match was available for a trial. Across all 80 recordings standard made 20 fewer errors and small made 22 fewer. The closest 37 account for 8 and 12 of those reductions respectively.

The [41 additional recordings](tests/data/closest-replay.tsv) reuse the earlier solo turns for 25 of those pairs. They use 82 different clips for the final overlap, chosen by duration before scoring. On standard, 11 improved and 30 tied. On small, 8 improved, 32 tied and 1 worsened. One recording accounted for 30 of the 47 errors saved on standard and 27 of the 40 on small. The new return check helped choose the recurring voice on this recording. Another recording from the same pair saved five and six errors respectively. On a different pair, both builds still made 33 errors in 34 words.

For a separate check we fixed [48 additional mixtures](tests/data/README.md#new-mixtures-for-similar-voices) before testing the changes. The readers are familiar but the 96 final clips are absent from the other three mixture manifests. Over 960 target words, automatic WASM errors fell from 281 to 277 on standard (29.27% to 28.85%) and from 282 to 276 on small (29.38% to 28.75%). Both builds worsened on three of the 48 recordings. Of these 48 trials, 14 had a pairing absent from the three earlier manifests in either direction. On those 14 trials, standard saved one error and small made one more. The larger gains on the 41 development recordings may be specific to those speakers and histories.

With known turn boundaries, both builds previously made 599 errors (37.32%) on the 80 similar-voice trials. Standard now scores 36.57% (587 errors) and small 36.95% (593 errors). Both identified the target in 77 of 80 cases and abstained in three. All 80 clean replays passed unchanged. Even with the correct speaker selected, substantial word errors remain during overlap.

The [manual enrolment test](src/isolation/benchmark.rs) replays the same mixtures with only the target reader’s earlier solo clips for enrolment. Each clip supplies up to four seconds. The error counts matched the previous build on both sets.

| Native WER with target enrolled | Standard | Small |
|---|---:|---:|
| All 80 similar pairs, 1,605 words | 39.25% (630) | 38.63% (620) |
| Closest 37 pairs, 747 words | 38.02% (284) | 37.48% (280) |

On the 41 additional recordings, manual enrolment held at 44.66% (376 errors) on standard and 45.01% (379 errors) on small. The [enrolled benchmark](tools/bench_wasm.mjs) creates a fresh profile from earlier target clips in each recording and transcribes just the final mixture. Automatic mode has to choose the target but can also use earlier clips of the other voice.

The optional [CMU ARCTIC check](tests/data/README.md#transfer-to-cmu-arctic) uses seven other speakers in 84 equal-volume mixtures. It covers every same-sex pairing without ranking them by similarity. On 743 target words, native WER went from 41.45% to 40.65% (308 to 302 errors) on standard and from 41.59% to 40.51% (309 to 301) on small. Both identified 83 targets, abstained once and preserved all 84 clean replays. Results varied by pair. The only female pair had 64.68% WER on standard across 24 trials.

```sh
cargo test --release --lib isolation::benchmark -- --include-ignored --nocapture --test-threads=1
cargo test --release --lib --features small-model isolation::benchmark -- --include-ignored --nocapture --test-threads=1
```

#### Manual enrolment

The native release benchmark used 160 trials across 40 LibriSpeech `test-clean` readers and 3,298 target words. Each profile used the first 12 seconds of that reader's audio. Evaluation used other sentences. The benchmark pairs recordings of similar length, mixes them at a fixed RMS ratio and scores only the target transcript. Rejected target words count as deletions. Lower word error rates are better.

| Input | Filter off | Previous enrolled | Current enrolled | Current overlap only | Small build, enrolled |
|---|---:|---:|---:|---:|---:|
| Target speaking alone | 3.03% | 6.67% | 6.61% | 3.03% | 6.43% |
| Both voices equally loud | 82.26% | 21.98% | 21.98% | 22.95% | **21.92%** |
| Target 6 dB louder | 43.94% | 16.37% | **16.37%** | 17.74% | 16.77% |

The filter-off and overlap-only columns use the standard build. Overlap-only mode matched all 160 unfiltered solo targets and passed all 160 other speakers alone. After manual enrolment, both builds produced text for 149 solo targets, matched unfiltered text on 143 and rejected 147 other speakers. On these 160 sentences the unfiltered small build scored 2.88% WER.

A second solo check uses the first six unused sentences per reader after enrolment (`nearby`), covering 5,644 words. Standard enrolled WER held at 3.58% (202 errors). The filter accepted 239 of 240 targets and rejected 212 other speakers. With the filter off, WER held at 3.14% (177 errors). For a single speaker in a quiet room, leave filtering off or use overlap-only mode to avoid losing an entire sentence to a failed voice match.

These overlaps were simulated and the same readers informed development. Results vary by voice and room. At equal loudness, standard enrolled WER held at 29.63% on the 80 same-sex pairs and 14.75% on the 80 cross-sex pairs. The filter can leave competing words or drop target speech. It returns a transcript without a separated audio file. Other benchmarks below use the filter off unless indicated.

```sh
cargo run --release --example speakers -- n=160 skip=240 threads=8
cargo run --release --example speakers -- n=160 skip=240 threads=8 overlap-only
cargo run --release --features small-model --example speakers -- n=160 skip=240 threads=8
cargo run --release --example speakers -- n=240 threads=8 nearby
```

### Context and background noise

The default build includes two independent stages for dictation, including streamed dictation. Both run on the device. Neither affects DTW matching for taught commands.

- [Noise suppression](src/conformer/denoise.rs) estimates persistent background sound from quieter moments. It attenuates frequencies with a high noise level and preserves timing. It skips clips shorter than 1.5 seconds and recordings without a clear background noise floor. It cannot identify a preferred speaker or separate overlapping voices.
- A [compact English trigram model](src/conformer/context.rs) considers up to two words on each side of an uncertain word. For example, if both “two” and “to” fit the audio in “I want two see”, the context can favor “to”. This check considers one word at a time and protects explicit word hints, common negations and words outside its vocabulary. It can only choose tokens proposed by the acoustic model. On unmasked speech, strong context can also break a one-word tie between the combined result and either original reading. A word ending recovered across two frames keeps the same minimum requirement for context even if one frame favours a blank.

For an offline comparison without either stage, build with `--no-default-features --features embedded-model,enhanced-decoding`. Add `context-model` or `noise-suppression` to that comma-separated list to enable just one. To try the original int8 weights with the current decoder, append `model=models/conformer_small_int8.bin` to a dictation benchmark.

### Live speech detection

Dictation and hybrid mode now wait for 300 ms of quiet after the first 8 seconds, up from 150 ms. The pause threshold drops from 8 to 6 dB above room noise. This keeps softer continuations together at the cost of waiting longer for some phrases. The normal 600 ms pause, 20 s cap and commands-only settings are unchanged. To use the previous behaviour, set `{ releaseDb: 8, softHangMs: 150 }`.

The dictation detector checks for pitch and a changing level near the background noise floor. It averages groups of samples before checking pitch so high-frequency noise is less likely to hide a quiet syllable. This helps keep a phrase together through a dip in volume. The minimum level and maximum drop from the phrase peak still apply.

The detector now checks for at least half a second of steady background levels before accepting a weaker voiced onset. On the 300-clip set below, this reduced errors by 39 with exercise bike noise and 84 with running water at 5 dB SNR. Clean errors and the number of triggers on the 408 background clips stayed the same.

These earlier comparisons predate the steady-background change. They replay the same recordings in 1,024-sample packets at 16 kHz without hints. The original detector used int8 weights. The later builds use the same mixed-precision acoustic weights.

| Streaming input | Metric | Original detector | Earlier mixed-precision build | Standard v1.1.0 | Before steady-background change |
|---|---|---:|---:|---:|---:|
| LibriSpeech, clean | WER | 4.55% | 3.40% | 3.29% | **3.11%** |
| With exercise bike at 10 dB SNR | WER | 16.10% | 9.57% | 8.81% | **8.05%** |
| With running water at 10 dB SNR | WER | 17.31% | 9.76% | 9.22% | **8.17%** |
| With exercise bike at 5 dB SNR | WER | — | — | 21.08% | **18.90%** |
| With running water at 5 dB SNR | WER | — | — | 18.72% | **17.07%** |
| Scaled to −60 dBFS peak, 16-bit PCM | WER | 100% | 6.57% | 6.40% | **5.66%** |
| Speech Commands, 4,074 isolated words | Exact match | 78.5% | 80.6% | 82.7% | **82.7%** |
| Speech Commands, 408 background clips | Clips that triggered detection | **19** | 23 | 22 | 22 |
| Same 408 clips | Clips that produced text | 2 | 5 | 1 | **1** |

Calling `flush()` during speech now removes that phrase from the detector's background estimate while preserving earlier room tone. This helps it catch the start of a quieter phrase after a loud one. Consecutive microphone sessions can share an `AudioContext`. If a session fails to start, the SDK releases the microphone and context it opened.

The LibriSpeech rows use clips 601–900 of `test-clean` (5,143 reference words). The noisy trials mix recordings from the Speech Commands background folder at a fixed signal-to-noise ratio, with one second of room sound on each side. The quiet trial scales each recording separately. Compared with the prior 8 dB / 150 ms defaults, clean errors fell from 162 to 160. Bike errors fell from 452 to 414 at 10 dB and 1,074 to 972 at 5 dB. Water errors fell from 473 to 420 and 961 to 878 respectively.

On a second slice (clips 1,201–1,500, 5,716 words), clean WER went from 3.32% to 3.18% and pink noise at 10 dB went from 6.23% to 5.74%. Reproduce with `skip=1200 n=300` and optionally `noise=pink_noise snr=10`. These are simulated microphone conditions on read speech. Real conversations, accents and automatic gain control can behave differently.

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
| LibriSpeech `test-clean`, 2,620 clips | WER | 3.70% | 3.44% | 3.37% | **3.18%** |
| LibriSpeech, first 300 clips scaled to −60 dBFS peak, 16-bit PCM | WER | — | 3.19% | 3.18% | **2.74%** |
| CMU ARCTIC B, 7 speakers × 200 sentences | WER | 3.90% | 3.69% | 3.86% | **3.42%** |
| CMU ARCTIC A, 7 speakers × 200 sentences | WER | 4.04% | 3.71% | 3.83% | **3.34%** |
| Speech Commands, 10 isolated words, 4,074 clips | Exact match | 72.2% | 80.6% | 80.5% | **82.4%** |
| Speech Commands, 25 other words, 100 clips each | Exact match | 69.6% | 74.7% | 74.3% | **75.1%** |
| Speech Commands `_silence_`, 408 clips | Non-empty transcripts | 10 | 7 | 8 | **2** |

For multi-word speech with no matching hint, the decoder checks whether two adjacent frames both favoured a blank over the same continuation of a word. It adds up the probabilities of hearing the continuation in the first frame, the second frame or both. If that total beats the probability of two blanks by more than 20%, it can restore the missing piece at the stronger frame. It protects negations and word boundaries. This uses existing acoustic scores without another recognition pass.

The decoder can split an unfamiliar spelling into two words when a close acoustic alternative preserves the prefix and the surrounding words. If the ending changes, both words need support from the spelling index and context model. The decoder protects hints, negations and recognised compounds. For weak spelling alternatives it requires agreement from both dictionaries. Extending the search from three to four log units also requires matching first and last letters and a length difference of at most one.

For multi-word speech longer than 1.5 seconds with no matching hint, the standard decoder checks both the average confidence across the phrase and individual word starts. A single uncertain word start can trigger a second reading even if the rest of the phrase is clear. The decoder shifts the audio by 20 ms and compares both readings. This adds processing time on uncertain phrases.

The [CTC prefix beam search](src/conformer/refine/beam.rs) considers up to five prefixes over at most six frames (240 ms) of uncertain speech. It sums the evidence for alignments that spell the same text and keeps the strongest alignment for word timing. The English context model can support a substitution, a split or a join. It protects negations, contractions and explicit word hints. The search requires multiple words and more than 1.5 seconds of audio.

On unmasked speech a replacement recognised by both dictionaries can get an extra log unit of support if the original spelling is missing from the context table. It must preserve the first letter. If the original spelling is already recognised, it must also preserve the ending and stay within one letter of the original length. Names and unusual spellings can still be misheard.

On automatically separated speech, the search runs only on the combined reading after timing alignment. It halves the log-probability gaps and doubles the context weight to account for residue from the competing voice. Word confidence and timestamps still use the original acoustic scores and frame positions. Manually enrolled separation keeps its previous decoding rule.

On 52,576 LibriSpeech words, standard went from 1,679 to 1,672 errors, with 63.9% exact sentence matches. ARCTIC A held at 421 errors across 12,600 words and ARCTIC B from 442 to 429 across 12,554 words. At −60 dBFS the decoder made 194 errors across 7,083 words, down from 198. These datasets informed development. The same prompts recur across ARCTIC speakers, so some spelling corrections count several times.

Use hints only when they fit the topic. In the previous build, supplying all ten command words raised exact matches on those words from 80.5% to 88.9% but lowered accuracy on the 25 unrelated words from 74.3% to 73.8%.

On a separate set of 3,500 clips (the first 100 entries per word in Speech Commands `validation_list.txt`), exact matches went from 75.2% with the previous build to 76.2% with the compact build. These were whole-clip runs without hints.

The [enhanced decoder](src/conformer/refine.rs) also handles faint audio, spelling and isolated words on the device.

Both WASM builds returned text on two of 408 unpadded Speech Commands background clips, down from five. Several clips come from the same source recording. Both builds returned empty transcripts for all 100 [digital silence checks](tests/smoke.mjs) (0.2 to 3 seconds).

- For very quiet recordings, limited gain before mel feature extraction helps preserve consonants. The decoder removes a dominant DC offset before noise estimation. A single click that carries more than half the recording's energy can be replaced using neighbouring samples so it doesn't disable gain. For phrases longer than 1.5 seconds with an abrupt start, the decoder can add 40 ms of context before the audio, then map predictions back to the original timeline.
- A second or more of digital silence at either end can distort feature normalisation. The decoder trims whole 40 ms frames of zeros, keeping at least 160 ms of context. It preserves the original duration and word times. In a replay of 1,000 Speech Commands clips with two seconds of zeros on each side, exact matches rose from 50.7% to 78.5%. Both builds produced text on four of 408 background clips padded the same way.
- When two adjacent frames emit the same token, the decoder can check a replacement against word hints and context. Both frames must support the replacement within the same total score limit as a single frame.
- When a spelling is unfamiliar, the decoder can try changes to two nearby token predictions under a shared score limit. Weaker alternatives need support from both the spelling index and the context vocabulary. It can also split or join a word if the letters and surrounding words stay the same. For an uncertain phrase with an unresolved spelling, one extra pass shifted by 20 ms can replace a single word while preserving its neighbours. Rare names can still be mistaken for familiar words. Add hints for names you expect.
- For an uncertain isolated word up to 1.5 seconds long, the model processes two copies together. Short predictions can retry with shifts of 20, 30 and 10 ms while confidence remains low. Paired retries need matching readings on the two copies and a better average acoustic score, with a small preference for hints. The small model has [additional retries](#choosing-a-build). These cost processing time. Word times stay within the original recording.
- For weak single-word predictions on 0.75–1.5 second clips, noise suppression compares the 10th and 95th percentiles of 30 ms frame power. If any frame is smooth enough to be voiced, this check can reject a prediction when the spread is below about 8 dB. For rougher sounds the threshold is about 12 dB. This can still suppress very even, quiet speech.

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

Use Rust with the `wasm32-unknown-unknown` target and Node.js 22 or later. Install Binaryen for `wasm-opt` optimisation. Recognition builds use the checked-in weights and need no training data.

```sh
rustup target add wasm32-unknown-unknown
npm run build:playground
npm run test:nano
npm run test:large
```

For the complete website, continue with these commands. The first website build downloads the [TTS](https://github.com/f2i-com/tts) companion files pinned in `tools/tts.lock.json` and checks their hashes.

```sh
npm run build
npm test
npm run build:small
npm run test:small
npm run build:webgpu
npm run build:webgpu -- --small
npm run build:site
npm run test:site
npm run demo
```

Open the [built playground](http://localhost:8081/target/studio/#studio). To host it, serve the contents of `target/studio/` over HTTPS. You can also extract `stt-demo-site.zip` from [Releases](https://github.com/f2i-com/stt/releases). Set the MIME type to `text/javascript` for `.js` and `.mjs` and `application/wasm` for `.wasm`.

The [speech-to-speech demo](https://stt.computer/#speech-to-speech) lets a TTS voice read back the transcript. The shared demo is pinned in `demo/speech-demo`. To update it, change the TTS project and run `npm run update:speech-demo -- ../tts`. See the [integration guide](demo/speech-demo/README.md).

### Native CLI

```sh
cargo run --release --example transcribe -- --words tests/data/henry.wav
cargo run --release --features australian --example transcribe -- --json tests/data/address.wav
cargo run --release --features australian-mates --example transcribe -- --words tests/data/address.wav
cargo run --release --no-default-features --example transcribe -- --model models/conformer_small_compact.bin tests/data/henry.wav
```

### Choosing a build

| Model | Build command | Module in `pkg/` | Rust feature |
|---|---|---|---|
| [Large](https://stt.computer/?model=large#studio) | `npm run build:large` | `stt-large.wasm` | `australian-mates` |
| [Nano](https://stt.computer/?model=nano#studio) | `npm run build:nano` | `stt-nano.wasm` | `australian` |
| [Standard](https://stt.computer/?model=standard#studio) | `npm run build` | `stt.wasm` | Default features |
| [Small](https://stt.computer/?model=small#studio) | `npm run build:small` | `stt-small.wasm` | `small-model` |

`npm run build:playground` builds Nano and Large. Each build also generates a Brotli copy, `pkg/stt.js` and `pkg/stt.d.ts`. You can use a different model by passing its URL to the SDK.

```js
import init, { STT } from "./pkg/stt.js";
await init(new URL("./pkg/stt-small.wasm", import.meta.url));
const stt = new STT();
stt.setAutoSpeaker(true);
```

| Local benchmark | Standard | Small |
|---|---:|---:|
| Raw module | 11,980,443 bytes | 10,478,016 bytes |
| Brotli download | 11,422,061 bytes | 9,951,558 bytes |
| LibriSpeech clean WER, 2,620 clips | **3.18%** | 3.23% |
| LibriSpeech quiet WER, first 300 clips | **2.74%** | 2.92% |
| Speech Commands exact matches, 4,074 clips | 82.4% | **82.7%** |
| Speech Commands other words, 2,500 clips | **75.1%** | 74.4% |
| Speech Commands validation, 3,500 clips | 76.2% | **76.4%** |
| Exercise bike streamed WER, 10 dB, before steady-background change | 8.05% | **7.99%** |
| Running water streamed WER, 10 dB, before steady-background change | 8.17% | **7.95%** |
| Automatic equal-volume speech WER, 120 mixtures | 20.33% | **20.01%** |
| Automatic similar-voice WER, 80 mixtures | **36.57%** | 36.95% |
| Enrolled equal-volume speech WER, 160 mixtures | 21.98% | **21.92%** |

On 52,576 clean words, small went from 1,710 to 1,698 errors and matched 63.4% of sentences exactly. ARCTIC A went from 419 to 418 errors (3.32%) and ARCTIC B from 438 to 426 (3.39%). At −60 dBFS the small build went from 210 to 207 errors. These datasets informed development. Small differences may reverse on another microphone or voice.

The small decoder compares uncertain phrases against a second reading delayed by 20 ms. When both readings agree, their words take priority over a conflicting merge. If combining word pieces creates an unfamiliar spelling, an original reading can repair up to two words with the surrounding text unchanged. These checks keep the chosen path's confidence and timings. Uncertain isolated words can get a retry with 200 ms of silence between copies, then shorter versions centred on the original clip and a final shifted single copy. Extra inference costs CPU time. Both models expand to the same dimensions in memory.

Scores come from native release builds, using the commands above. Add `--features small-model` before `--example` to reproduce the small decoder and weights together. File sizes come from local WASM builds and vary by toolchain. The small build checks that the raw module is below 10 MiB (10,485,760 bytes). Install Binaryen for `wasm-opt` SIMD optimisation. The small build uses `-Oz` to fit the speed-optimised Rust build within the size limit. If needed, it retries using Rust's size optimisation.

To check the actual modules with automatic mode enabled, build both files and run the following commands. The [Node benchmark](tools/bench_wasm.mjs) samples evenly across the local LibriSpeech file list. On this 300-file sample (5,992 words), standard went from 214 to 208 errors (3.57% to 3.47%) and small went from 212 to 213 (3.54% to 3.55%). Omit `n=300` to score all files or `--auto` to disable automatic mode.

```sh
node tools/bench_wasm.mjs --auto n=300 threads=8
node tools/bench_wasm.mjs --small --auto n=300 threads=8
node tools/bench_wasm.mjs --auto --mixtures threads=12
node tools/bench_wasm.mjs --auto --similar threads=12
node tools/bench_wasm.mjs --auto --closest-replay threads=12
node tools/bench_wasm.mjs --auto --transfer threads=12
node tools/bench_wasm.mjs --small --auto --mixtures threads=12
node tools/bench_wasm.mjs --small --auto --similar threads=12
node tools/bench_wasm.mjs --small --auto --closest-replay threads=12
node tools/bench_wasm.mjs --small --auto --transfer threads=12
node tools/bench_wasm.mjs --enrolled --closest-replay threads=12
node tools/bench_wasm.mjs --small --enrolled --closest-replay threads=12
```

### Design references for the small build

- [PyCTCDecode](https://github.com/kensho-technologies/pyctcdecode) combines CTC word pieces and language scores. [Distill's CTC guide](https://distill.pub/2017/ctc/) explains why multiple alignments can imply one text. This decoder keeps its search bounded to two timing offsets for phrases and the embedded English tables.
- [pyannote.audio](https://github.com/pyannote/pyannote-audio/blob/main/src/pyannote/audio/pipelines/speaker_diarization.py) can exclude overlapping speech when extracting speaker embeddings. [VoiceFilter](https://arxiv.org/abs/1810.04826) conditions a spectrogram mask on a speaker reference. Here a clear turn anchors automatic selection and the existing separator checks a possible second voice.
- [whisper.cpp](https://github.com/ggml-org/whisper.cpp) demonstrates integer weight quantisation and [sherpa-onnx](https://k2-fsa.github.io/sherpa/onnx/wasm/hf-spaces.html) provides browser examples with WASM SIMD. This package uses its own mixed-precision weights and SIMD kernels. The size limit covers the model, decoder, voice filter and JS glue together.

### Serving the compressed module

The build precompresses the final WASM at Brotli quality 11. Fetch the selected `.wasm` URL, such as `stt-nano.wasm`. The demo server sends the bytes from the matching `.wasm.br` sidecar if the client accepts Brotli and serves the raw module otherwise. On your own server, keep both files together and configure precompressed responses on the same URL. Return `Content-Type: application/wasm` and `Vary: Accept-Encoding` on both versions, and add `Content-Encoding: br` only on the compressed response. Browsers decode it before WebAssembly streaming compilation.

For local file reads or an ordinary static host without content negotiation, use `stt.wasm`. The compressed file alone is not an executable module. Compression reduces bytes transferred. The engine still expands acoustic weights to floating point at startup.

For a lightweight build without embedded speech weights or language data, run `cargo build --release --no-default-features --target wasm32-unknown-unknown --lib`. This retains the command engine and accepts custom weights at runtime.

---

## Third-Party Data & Attribution

- The embedded acoustic models, including the fine-tuned Nano and Large weights, are quantized versions of **NVIDIA's `stt_en_conformer_ctc_small`**, licensed under [CC-BY-4.0](https://creativecommons.org/licenses/by/4.0/). See [model credits](./models/README.md).
- `models/english_context.bin` contains pruned and quantized scores from the [public-domain LibriSpeech language model on OpenSLR](https://www.openslr.org/11/).
- `models/english_words.bin` is a filtered and hashed index of [david47k's English word list](https://github.com/david47k/top-english-wordlists) based on Google Books Ngrams, licensed under [CC BY 3.0](https://creativecommons.org/licenses/by/3.0/). See [model credits and regeneration instructions](./models/README.md).
- `models/speaker_mask.bin`, `models/speaker_contrast.bin` and `models/voice_filter.bin` were trained locally on Google Speech Commands v0.02 training speakers and [Mini LibriSpeech train-clean-5](https://www.openslr.org/31/). The final stages used [LibriSpeech train-clean-100](https://www.openslr.org/12/). See [training notes and credits](./models/README.md).
- The [test recordings](./tests/data/README.md) come from LibriSpeech `test-clean` (Vassil Panayotov et al., CC BY 4.0), MInDS-14 (Gerz et al., PolyAI, CC BY 4.0) and GLOBE (Wang, Song and Jha, CC0).
- The website's speech-to-speech demo uses the engine and voices from [TTS](https://github.com/f2i-com/tts) and characters from [bot.computer](https://github.com/f2i-com/bot), both under the Apache License 2.0. TTS pronunciations come from the CMU Pronouncing Dictionary (BSD 2-Clause). The website's fonts use the SIL Open Font License 1.1. See [all credits](./demo/public/NOTICE.txt).
- All Rust DSP, Conformer inference, DTW command recognition, and WebAssembly code is original to this project with zero runtime dependencies.

## License

STT is created by [f2i.com](https://f2i.com) and released as open source under the [Apache License 2.0](LICENSE).

NVIDIA’s speech model is licensed under CC BY 4.0 and the English word list under CC BY 3.0. The source recordings, additional datasets, voices and fonts have their own terms. Keep the [model credits](models/README.md), [recording credits](tests/data/README.md) and applicable [notices](demo/public/NOTICE.txt) with your distribution.
