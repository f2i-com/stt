import { words } from "../src/word_score.mjs";

export function clips(tsv, limit = Infinity) {
  const rows = [];
  for (const [i, line] of tsv.split(/\r?\n/).entries()) {
    if (!line.trim()) continue;
    const fields = line.split("\t").map(s => s.trim());
    if (fields.length !== 2 || !fields[0] || !words(fields[1]).length) {
      throw new Error(`Expected WAV path, tab and reference on line ${i + 1}`);
    }
    const [id, text] = fields;
    rows.push({ file: /\.wav$/i.test(id) ? id : id + ".wav", text });
  }
  if (!rows.length) throw new Error("Empty transcript manifest");
  const count = Math.min(limit, rows.length);
  return Array.from({ length: count }, (_, i) => rows[Math.floor(i * rows.length / count)]);
}

// Match the native benchmark's deterministic placement and signal-to-noise
// ratio. Both models get the same complete clip including the one-second pads.
export function mixNoise(samples, background, snr) {
  const pad = 16000;
  const length = samples.length + 2 * pad;
  if (background.length < length) throw new Error("Noise recording is too short");
  const start = (samples.length * 53359) % (background.length - length + 1);
  const mixed = background.slice(start, start + length);
  const energy = a => a.reduce((sum, x) => sum + x * x, 0);
  const power = energy(mixed.subarray(pad, pad + samples.length));
  if (!power) throw new Error("Silent noise recording");
  const gain = Math.sqrt(energy(samples) / power) * 10 ** (-snr / 20);
  for (let i = 0; i < mixed.length; i++) {
    mixed[i] = Math.max(-1, Math.min(1, mixed[i] * gain + (samples[i - pad] ?? 0)));
  }
  return mixed;
}
