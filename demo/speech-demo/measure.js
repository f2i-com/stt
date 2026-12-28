// Timings and sizes for "On this device". Everything stays in this page.

/** Seconds of work per second of audio. Null when there is no audio to divide by. */
export function realTimeFactor(inferenceMs, audioSeconds) {
  if (!Number.isFinite(inferenceMs) || inferenceMs < 0 || !(audioSeconds > 0) || !Number.isFinite(audioSeconds)) return null;
  return inferenceMs / (audioSeconds * 1000);
}

const known = (n) => typeof n === "number" && Number.isFinite(n) && n >= 0;
export const NOT_MEASURED = "Not measured yet";

/** Seconds, everywhere: 0.03 s, 1.25 s, 12.4 s. */
export function formatMs(ms) {
  if (!known(ms)) return NOT_MEASURED;
  const s = ms / 1000;
  return s > 0 && s < 0.01 ? "under 0.01 s" : `${s.toFixed(s < 10 ? 2 : 1)} s`;
}
export const formatSeconds = (s) => (known(s) ? formatMs(s * 1000) : NOT_MEASURED);
export function formatFactor(factor) {
  if (!known(factor)) return NOT_MEASURED;
  return factor > 0 && factor < 0.01 ? "under 0.01×" : `${factor.toFixed(2)}×`;
}
/** Decimal megabytes and kilobytes, as download sizes are usually given. */
export function formatBytes(bytes) {
  if (!known(bytes)) return "Not known";
  return bytes >= 100_000 ? `${(bytes / 1e6).toFixed(bytes < 1e6 ? 2 : 1)} MB` : `${Math.max(bytes ? 1 : 0, Math.round(bytes / 1000))} KB`;
}

const blank = () => ({ backend: "", load: null, first: null, latest: null, runs: 0, memory: null });

/** Collects what each engine reports. Dispatches "change" after every update. */
export class Measurements extends EventTarget {
  constructor() {
    super();
    this.engines = { stt: blank(), tts: blank() };
    this.toPlayable = null;
  }

  /** `downloadMs` is null when the page already had the files. */
  loaded(engine, { downloadMs = null, startMs = null, backend = "", memory = null }) {
    const e = this.engines[engine];
    // Only the first load counts as one. A restart after an error keeps the original figure.
    e.load ??= { downloadMs, startMs, totalMs: (downloadMs || 0) + (startMs || 0) };
    if (backend) e.backend = backend;
    if (known(memory)) e.memory = memory;
    this.#changed();
  }

  /** One piece of inference. `audioSeconds` is the audio heard (STT) or made (TTS). */
  ran(engine, { inferenceMs, audioSeconds, backend = "", memory = null }) {
    const e = this.engines[engine];
    const run = { inferenceMs, audioSeconds, backend, factor: realTimeFactor(inferenceMs, audioSeconds), number: ++e.runs };
    e.first ??= run;
    e.latest = run;
    if (backend) e.backend = backend;
    if (known(memory)) e.memory = memory;
    this.#changed();
  }

  /** From pressing Speak until the audio could be played. */
  playable(ms) {
    this.toPlayable = ms;
    this.#changed();
  }

  #changed() {
    this.dispatchEvent(new Event("change"));
  }
}
