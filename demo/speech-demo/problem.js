/** An error with a code the page can explain. `detail` is for the console, not for visitors. */
export class Problem extends Error {
  constructor(code, detail = "") {
    super(detail ? `${code}: ${detail}` : code);
    this.name = "Problem";
    this.code = code;
    this.detail = String(detail || "");
  }

  static from(error, fallback = "engine") {
    if (error instanceof Problem) return error;
    const text = String(error?.message || error);
    const memory = error instanceof RangeError || /out of memory|memory access|allocation failed|could not allocate/i.test(text);
    return new Problem(memory ? "memory" : fallback, text);
  }
}
