// Words in and words out: what may be spoken, and how two versions of a sentence compare.

/** The longest text the demo speaks, in characters. */
export const MAX_TEXT = 1000;

/**
 * A transcript is plain speech, never a script. TTS acts on tags such as [laugh] only in
 * speakScript(), which the demo never calls: speak() reads them out as words. The brackets
 * are changed here as well, so no engine version can take a visitor's words for a direction.
 */
export function plainSpeech(text) {
  return String(text ?? "")
    .normalize("NFC")
    .replace(/\p{Cf}/gu, "")
    .replace(/[\p{Cc}\p{Zl}\p{Zp}]+/gu, " ")
    .replace(/[[{<]/g, "(")
    .replace(/[\]}>]/g, ")")
    .replace(/\s+/g, " ")
    .trim()
    .slice(0, MAX_TEXT);
}

/** Whether there is a letter or a number to say. */
export const hasWords = (text) => /[\p{L}\p{N}]/u.test(plainSpeech(text));

/** The words of a text without case or punctuation, for comparing. */
export function wordsOf(text) {
  return plainSpeech(text).normalize("NFKC").toLowerCase().replace(/[’‘ʼ]/g, "'").match(/[\p{L}\p{N}]+(?:'[\p{L}\p{N}]+)*/gu) || [];
}

/**
 * Compares two texts word by word. Returns the steps from the first to the second:
 * { type: "same", word }, { type: "changed", from, to }, { type: "missing", word } or { type: "extra", word }.
 */
export function compareWords(from, to) {
  const a = wordsOf(from);
  const b = wordsOf(to);
  // Longest run of words the two share, by dynamic programming.
  const best = Array.from({ length: a.length + 1 }, () => new Uint16Array(b.length + 1));
  for (let i = a.length - 1; i >= 0; i--) {
    for (let j = b.length - 1; j >= 0; j--) best[i][j] = a[i] === b[j] ? best[i + 1][j + 1] + 1 : Math.max(best[i + 1][j], best[i][j + 1]);
  }
  const steps = [];
  let missing = [];
  let extra = [];
  const settle = () => {
    // A word swapped for another reads better as one change than as a loss and a gain.
    while (missing.length && extra.length) steps.push({ type: "changed", from: missing.shift(), to: extra.shift() });
    for (const word of missing) steps.push({ type: "missing", word });
    for (const word of extra) steps.push({ type: "extra", word });
    missing = [];
    extra = [];
  };
  let i = 0;
  let j = 0;
  while (i < a.length || j < b.length) {
    if (i < a.length && j < b.length && a[i] === b[j]) {
      settle();
      steps.push({ type: "same", word: a[i] });
      i++;
      j++;
    } else if (j >= b.length || (i < a.length && best[i + 1][j] >= best[i][j + 1])) missing.push(a[i++]);
    else extra.push(b[j++]);
  }
  settle();
  const different = steps.filter((s) => s.type !== "same").length;
  return { steps, different, same: steps.length - different, words: a.length };
}
