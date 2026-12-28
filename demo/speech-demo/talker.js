// The chosen character. Their picture is always there. While they speak, the live version
// takes its place if this browser can draw it and motion is welcome.
import { VOICES } from "./voices.js";

const calm = matchMedia("(prefers-reduced-motion: reduce)");
const hz = new Map(VOICES.map((v) => [v.id, v.hz]));

export class Talker {
  #box; #picture; #who = ""; #seat = null; #parts = null; #frame = 0;

  /** `box` holds the picture, an <img>. `picture(id)` gives its address. */
  constructor(box, picture) {
    this.#box = box;
    this.#picture = picture;
  }

  show(who) {
    if (who === this.#who) return;
    this.stop();
    this.#who = who;
    this.#box.querySelector("img").src = this.#picture(who);
  }

  /** Gets the live character ready, so it can start with the first word. */
  async prepare() {
    if (calm.matches || this.#parts) return;
    try {
      this.#parts = await Promise.all([import("./seat.js"), import("./avatars/avatar-renderer.js")]);
    } catch {
      // The picture is enough.
    }
  }

  /** `time()` is where the sound has got to, or below zero once it has ended. */
  play(speech, time) {
    this.stop();
    if (calm.matches || !this.#parts) return;
    const [{ Seat }, { sampleSpeechAt }] = this.#parts;
    const who = this.#who;
    let clock = 0;
    let stamp = 0;
    let ended = 0;
    const step = (now) => {
      try {
        if (!this.#seat) {
          this.#seat = new Seat();
          this.#box.append(this.#seat.el);
        }
        this.#seat.cast(who);
        const t = time();
        // Some browsers update an audio element's time only a few times a second.
        if (t !== clock) {
          clock = t;
          stamp = now;
        }
        const at = t < 0 ? -1 : Math.min(speech.duration, t + Math.min(0.25, (now - stamp) / 1000));
        this.#seat.draw(now, at < 0 ? null : sampleSpeechAt(speech, at, hz.get(who)), hz.get(who), {}, null);
        this.#box.classList.add("live");
        if (at < 0) ended ||= now;
      } catch {
        return this.stop();
      }
      // Half a second for the mouth to close.
      this.#frame = ended && now - ended > 500 ? 0 : requestAnimationFrame(step);
      if (!this.#frame) this.stop();
    };
    this.#frame = requestAnimationFrame(step);
  }

  stop() {
    cancelAnimationFrame(this.#frame);
    this.#frame = 0;
    this.#box.classList.remove("live");
  }

  /** Frees the drawing memory. The next line makes a new one. */
  rest() {
    this.stop();
    this.#seat?.live.dispose();
    this.#seat?.el.remove();
    this.#seat = null;
  }
}
