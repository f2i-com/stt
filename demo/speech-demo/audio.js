// Reading audio files and writing WAVs. Everything stays in memory.
import { Problem } from "./problem.js";

export const MAX_FILE_BYTES = 50_000_000;
// A file that hides its length has to be small enough to decode safely.
const MAX_UNKNOWN_BYTES = 8_000_000;
const DECODE_RATE = 48_000;

/** A 16-bit mono WAV. */
export function encodeWav(samples, sampleRate) {
  const bytes = new Uint8Array(44 + samples.length * 2);
  const view = new DataView(bytes.buffer);
  const ascii = (at, text) => { for (let i = 0; i < text.length; i++) bytes[at + i] = text.charCodeAt(i); };
  ascii(0, "RIFF");
  view.setUint32(4, bytes.length - 8, true);
  ascii(8, "WAVEfmt ");
  view.setUint32(16, 16, true);
  view.setUint16(20, 1, true);
  view.setUint16(22, 1, true);
  view.setUint32(24, sampleRate, true);
  view.setUint32(28, sampleRate * 2, true);
  view.setUint16(32, 2, true);
  view.setUint16(34, 16, true);
  ascii(36, "data");
  view.setUint32(40, samples.length * 2, true);
  for (let i = 0; i < samples.length; i++) {
    const s = Math.max(-1, Math.min(1, samples[i]));
    view.setInt16(44 + i * 2, Math.round(s * 32767), true);
  }
  return bytes;
}

/** Reads a WAV's length from its header, without decoding it. Null when it isn't a WAV. */
export function wavSeconds(bytes) {
  if (bytes.length < 12) return null;
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const tag = (at) => String.fromCharCode(bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]);
  if (tag(0) !== "RIFF" || tag(8) !== "WAVE") return null;
  let perSecond = 0;
  for (let at = 12; at + 8 <= bytes.length;) {
    const size = view.getUint32(at + 4, true);
    if (tag(at) === "fmt " && at + 20 <= bytes.length) perSecond = view.getUint32(at + 16, true);
    // Some recorders leave the size unset, so never believe more than the file holds.
    if (tag(at) === "data") return perSecond ? Math.min(size, bytes.length - at - 8) / perSecond : 0;
    at += 8 + size + (size & 1);
  }
  return 0;
}

/** The loudest tenth of a second, as RMS. A muted microphone gives almost nothing. */
export function loudest(samples, sampleRate) {
  const block = Math.max(1, Math.round(sampleRate / 10));
  let top = 0;
  for (let at = 0; at < samples.length; at += block) {
    const end = Math.min(samples.length, at + block);
    let sum = 0;
    for (let i = at; i < end; i++) sum += samples[i] * samples[i];
    // A few stray samples at the end shouldn't count as a loud block.
    top = Math.max(top, Math.sqrt(sum / (end - at > block / 4 ? end - at : block)));
  }
  return top;
}
export const SILENCE = 0.0016; // about -56 dB

export function checkClip({ samples, sampleRate }, limitSeconds) {
  const seconds = samples.length / sampleRate;
  // Container formats can add a few milliseconds of padding to a 30-second clip.
  if (seconds > limitSeconds + 0.25) throw new Problem("too-long", seconds.toFixed(1));
  if (seconds < 0.25) throw new Problem("too-short", seconds.toFixed(2));
  if (loudest(samples, sampleRate) < SILENCE) throw new Problem("silence");
  return { samples, sampleRate, seconds };
}

function mono(buffer) {
  if (buffer.numberOfChannels === 1) return buffer.getChannelData(0).slice();
  const out = new Float32Array(buffer.length);
  for (let c = 0; c < buffer.numberOfChannels; c++) {
    const from = buffer.getChannelData(c);
    for (let i = 0; i < out.length; i++) out[i] += from[i] / buffer.numberOfChannels;
  }
  return out;
}

/** The length from the browser's own player, which reads only the start of the file. */
function mediaSeconds(file) {
  return new Promise((done) => {
    const url = URL.createObjectURL(file);
    const audio = new Audio();
    const finish = (seconds) => {
      clearTimeout(timer);
      audio.onloadedmetadata = audio.onerror = null;
      audio.removeAttribute("src");
      URL.revokeObjectURL(url);
      done(Number.isFinite(seconds) ? seconds : null);
    };
    const timer = setTimeout(finish, 4000);
    audio.preload = "metadata";
    audio.onloadedmetadata = () => finish(audio.duration);
    audio.onerror = () => finish();
    audio.src = url;
  });
}

/**
 * Opens a recording. WAV goes to `decodeWav`, which is the STT SDK's own decoder in its worker.
 * Other formats use the browser's decoder, as STT's transcribeFile() does.
 */
export async function openAudio(file, { limitSeconds, decodeWav }) {
  if (file.size > MAX_FILE_BYTES) throw new Problem("too-big");
  if (!file.size) throw new Problem("bad-file", "empty");
  let bytes;
  try {
    bytes = new Uint8Array(await file.arrayBuffer());
  } catch (error) {
    throw new Problem("bad-file", error.message);
  }
  let seconds = wavSeconds(bytes);
  const wav = seconds !== null;
  if (!wav) {
    seconds = await mediaSeconds(file);
    if (seconds === null && file.size > MAX_UNKNOWN_BYTES) throw new Problem("too-big");
  }
  if (seconds > limitSeconds + 0.25) throw new Problem("too-long", seconds.toFixed(1));

  if (wav) {
    try {
      return checkClip(await decodeWav(bytes), limitSeconds);
    } catch (error) {
      // Only an unusual kind of WAV is worth another try. Everything else has a better answer.
      if (error.code !== "bad-file") throw error;
    }
  }
  const Offline = globalThis.OfflineAudioContext || globalThis.webkitOfflineAudioContext;
  if (!Offline) throw new Problem("bad-file", "this browser can only open WAV files here");
  let decoded;
  try {
    decoded = await new Offline(1, 1, DECODE_RATE).decodeAudioData(bytes.slice().buffer);
  } catch (error) {
    throw new Problem("bad-file", error?.message);
  }
  return checkClip({ samples: mono(decoded), sampleRate: decoded.sampleRate }, limitSeconds);
}
