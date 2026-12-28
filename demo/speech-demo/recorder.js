// One short recording from the microphone, kept in memory.
import { Problem } from "./problem.js";

const NAMES = {
  NotAllowedError: "denied", SecurityError: "denied", PermissionDeniedError: "denied",
  NotFoundError: "no-device", DevicesNotFoundError: "no-device", OverconstrainedError: "no-device",
  NotReadableError: "device-busy", TrackStartError: "device-busy", AbortError: "device-busy",
};

/** The same settings as stt.listen(): what the microphone hears, without the browser's effects. */
const AUDIO = { channelCount: 1, echoCancellation: false, noiseSuppression: false, autoGainControl: false };

export class Recorder {
  #limit; #onStart; #onLevel; #onEnd;
  #stream = null; #context = null; #tap = null; #source = null;
  #blocks = []; #length = 0; #over = false; #drained = null;

  /**
   * `onStart` runs once sound is coming in, `onLevel(seconds, level)` for each block, and
   * `onEnd(error, clip)` once, after the microphone has been released.
   */
  constructor({ limitSeconds, onStart, onLevel, onEnd }) {
    this.#limit = limitSeconds;
    this.#onStart = onStart;
    this.#onLevel = onLevel;
    this.#onEnd = onEnd;
  }

  /** Call this from a click. It asks for the microphone. */
  async start() {
    try {
      if (!globalThis.isSecureContext) throw new Problem("insecure");
      const Context = globalThis.AudioContext || globalThis.webkitAudioContext;
      if (!navigator.mediaDevices?.getUserMedia || !Context || !globalThis.AudioWorkletNode) throw new Problem("unsupported");
      // Safari only starts a context that was made during the click.
      this.#context = new Context();
      this.#context.resume().catch(() => {});
      const stream = await navigator.mediaDevices.getUserMedia({ audio: AUDIO });
      this.#stream = stream;
      if (this.#over) return this.#release();
      await this.#context.audioWorklet.addModule(new URL("./tap.js", import.meta.url));
      if (this.#context.state === "suspended") await this.#context.resume();
      if (this.#over) return this.#release();
      this.#tap = new AudioWorkletNode(this.#context, "speech-demo-tap", { numberOfInputs: 1, numberOfOutputs: 0 });
      this.#tap.port.onmessage = ({ data }) => (data === "drained" ? this.#drained?.() : this.#take(data));
      this.#source = this.#context.createMediaStreamSource(stream);
      this.#source.connect(this.#tap);
      // Unplugged, or stopped from the browser's own controls. Keep what there is.
      stream.getAudioTracks()[0].addEventListener("ended", () => this.stop());
      this.#onStart?.();
    } catch (error) {
      if (this.#over) return this.#release();
      this.#over = true;
      this.#release();
      this.#onEnd(error instanceof Problem ? error : new Problem(NAMES[error?.name] || "unsupported", error?.message || error));
    }
  }

  #take(block) {
    if (this.#over && !this.#drained) return;
    const rate = this.#context.sampleRate;
    const room = Math.round(this.#limit * rate) - this.#length;
    if (room <= 0) return;
    const part = block.length > room ? block.slice(0, room) : block;
    this.#blocks.push(part);
    this.#length += part.length;
    if (this.#over) return;
    let sum = 0;
    for (const x of part) sum += x * x;
    this.#onLevel?.(this.#length / rate, Math.sqrt(sum / part.length));
    if (this.#length >= Math.round(this.#limit * rate)) this.stop();
  }

  /** Ends the recording and hands it over. */
  async stop() {
    if (this.#over) return;
    this.#over = true;
    if (!this.#tap) {
      this.#release();
      return this.#onEnd(new Problem("too-short"));
    }
    // Ask for the last part-filled block, and switch the microphone off without waiting for it.
    const last = new Promise((done) => {
      this.#drained = done;
      setTimeout(done, 400);
    });
    this.#tap.port.postMessage({ drain: true });
    this.#hush();
    await last;
    const sampleRate = this.#context.sampleRate;
    const samples = new Float32Array(this.#length);
    let at = 0;
    for (const block of this.#blocks) {
      samples.set(block, at);
      at += block.length;
    }
    this.#release();
    this.#onEnd(null, { samples, sampleRate });
  }

  /** Throws the recording away. `onEnd` isn't called. */
  cancel() {
    this.#over = true;
    this.#release();
  }

  #hush() {
    for (const track of this.#stream?.getTracks() || []) track.stop();
  }

  #release() {
    this.#hush();
    this.#source?.disconnect();
    if (this.#tap) this.#tap.port.onmessage = null;
    if (this.#context && this.#context.state !== "closed") this.#context.close().catch(() => {});
    this.#stream = this.#source = this.#tap = null;
    this.#blocks = [];
  }
}
