// Plays the original recording or the generated speech. There is one audio element, so the two
// can't sound together.
import { encodeWav } from "./audio.js";

export class Player {
  #audio = new Audio();
  #kind = "";
  #turn = 0;
  #quiet = "";

  /** `onChange(kind)` runs with "" when the sound ends or stops. */
  constructor(onChange) {
    this.#audio.preload = "auto";
    this.#audio.addEventListener("ended", () => {
      if (!this.#kind) return;
      this.#kind = "";
      onChange("");
    });
    this.onChange = onChange;
  }

  get kind() { return this.#kind; }
  /** Seconds into the sound, or -1 when nothing is playing. */
  get time() { return this.#kind ? this.#audio.currentTime : -1; }

  /**
   * Safari only plays sound that a click asked for, and speech arrives after the click. Playing a
   * moment of silence during the click keeps the permission for this element.
   */
  unlock() {
    if (this.#kind) return;
    this.#quiet ||= URL.createObjectURL(new Blob([encodeWav(new Float32Array(240), 24000)], { type: "audio/wav" }));
    this.#audio.src = this.#quiet;
    this.#audio.play().catch(() => {});
  }

  /** Waits until the sound could start: "ready", "late" if the browser never says, or "stopped". */
  ready(url) {
    this.stop();
    const turn = ++this.#turn;
    return new Promise((done) => {
      const finish = (event) => {
        clearTimeout(timer);
        this.#audio.removeEventListener("canplay", finish);
        done(turn !== this.#turn ? "stopped" : event ? "ready" : "late");
      };
      const timer = setTimeout(finish, 1500);
      this.#audio.addEventListener("canplay", finish);
      this.#audio.src = url;
      this.#audio.load();
    });
  }

  /** Resolves to "playing", "blocked" when the browser wants a click first, or "stopped". */
  async play(kind, url) {
    this.stop();
    const turn = ++this.#turn;
    if (this.#audio.src !== url) this.#audio.src = url;
    this.#audio.currentTime = 0;
    this.#kind = kind;
    try {
      await this.#audio.play();
      if (turn !== this.#turn) return "stopped";
      this.onChange(kind);
      return "playing";
    } catch (error) {
      if (turn !== this.#turn) return "stopped";
      this.#kind = "";
      return error?.name === "NotAllowedError" ? "blocked" : "failed";
    }
  }

  stop() {
    this.#turn++;
    const was = this.#kind;
    this.#kind = "";
    this.#audio.pause();
    if (was) this.onChange("");
  }

  /** Lets go of a sound that is about to be thrown away. */
  forget(url) {
    if (this.#audio.src !== url) return;
    this.stop();
    this.#audio.removeAttribute("src");
    this.#audio.load();
  }
}
