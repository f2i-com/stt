// One canvas pair showing one live character, in the same place as their picture.
import { LiveAvatar } from "./avatars/turntable/live-avatar.js";
import { createAnimState, stepAvatarPhysics } from "./avatars/avatar-renderer.js";
import { LOOKS } from "./looks.js";

const calm = matchMedia("(prefers-reduced-motion: reduce)");

export class Seat {
  constructor(orbitControls = false) {
    this.el = document.createElement("div");
    this.el.className = "seat";
    const back = document.createElement("canvas");
    const front = document.createElement("canvas");
    this.el.append(back, front);
    this.live = new LiveAvatar(front, back, { orbitControls });
    this.anim = createAnimState();
    this.who = "";
  }

  cast(who) {
    if (this.who === who) return;
    this.who = who;
    this.el.dataset.who = who;
    this.anim = createAnimState();
    this.live.setView("front");
  }

  draw(now, sample, pitch, options, pointer) {
    const w = this.el.clientWidth;
    const h = this.el.clientHeight;
    if (!w || !h) return;
    const dpr = Math.min(devicePixelRatio || 1, 2);
    const back = this.live.fallback;
    const bw = Math.round(w * dpr);
    const bh = Math.round(h * dpr);
    if (back.width !== bw || back.height !== bh) {
      back.width = bw;
      back.height = bh;
      this.live.backdropKey = null;
    }
    this.anim.idleLife = !calm.matches;
    stepAvatarPhysics(this.anim, now, sample, pointer, pitch);
    this.live.render(LOOKS[this.who], this.anim, now, { transparent: true, framing: "half", ...options });
  }
}
