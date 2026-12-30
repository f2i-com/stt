// Height envelope of the first 2.6 s of henry.wav, from the original site artwork.
const peaks = [8,7,7,6,7,6,6,6,6,6,6,6,5,6,6,16,28,40,48,47,25,20,49,49,44,27,30,34,54,58,89,96,79,42,36,35,33,30,32,39,42,35,36,39,42,33,22,26,29,41,65,73,71,77,61,15,17,9,17,21,44,50,65,48,7,7,6,38,47,24,28,19,53,66,67,54,56,39,25,17,8,5,5,41,22,48,9,46,33,7,15,35,42,37,35,32,23,17,19,17,24,30,33,38,23,41,35,33,15,13,17,6,44,46,36,53,51,29,7,4,6,24,33,11,34,30,43,57,55,52,57,27,27,29,30,31,27,25,25,25,16,21,14,13,20,20,21,27,26,30,35,31,33,40,32,27,27,12,13,15,7,25,7,30,6,6,10,10,7,6,6,36,28];
const figure = document.querySelector(".heard");
const button = figure.querySelector("button");
const words = [...figure.querySelectorAll(".words li")];
const canvas = figure.querySelector("canvas");
const ctx = canvas.getContext("2d");
const reduce = matchMedia("(prefers-reduced-motion: reduce)");
let audio;
let frame;
const seconds = 2.6;

function paint(time = 0) {
  const w = canvas.clientWidth, h = canvas.clientHeight;
  if (!w || !h) return;
  const dpr = Math.min(2, devicePixelRatio || 1);
  if (canvas.width !== Math.round(dpr * w) || canvas.height !== Math.round(dpr * h)) {
    canvas.width = Math.round(dpr * w);
    canvas.height = Math.round(dpr * h);
  }
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  ctx.clearRect(0, 0, w, h);
  const play = Math.min(1, time / seconds);
  const center = h * 0.5;
  const step = w / peaks.length;
  const fade = ctx.createLinearGradient(0, 0, w, 0);
  fade.addColorStop(0, "#53ddb1");
  fade.addColorStop(.3, "#8ff3c4");
  fade.addColorStop(.64, "#d1f993");
  fade.addColorStop(1, "#ffe36b");
  // The light traces run behind the measured amplitude bars.
  ctx.strokeStyle = fade;
  for (let j = 0; j < 27; j++) {
    ctx.globalAlpha = .11 + (j % 5) * .016;
    ctx.lineWidth = .8;
    ctx.beginPath();
    for (let x = 0; x <= w; x += 2) {
      const t = x / w;
      const amp = (Math.sin(Math.PI * t) ** .8) * h;
      const phase = 5.7 * Math.PI * t + j * .093 + (reduce.matches ? 0 : time * 2);
      const y = Math.sin(phase) * (.24 + .13 * Math.sin(t * 8 - j * .18)) + .095 * Math.sin(t * 34 - j * .17);
      ctx.lineTo(x, center + amp * y);
    }
    ctx.stroke();
  }
  ctx.globalAlpha = 1;
  ctx.lineWidth = Math.max(1.05, step * .56);
  ctx.lineCap = "round";
  for (let i = 0; i < peaks.length; i++) {
    const t = (i + .5) / peaks.length;
    const height = Math.max(1, Math.pow(peaks[i] / 96, 1.12) * (h - 12) * .5);
    ctx.strokeStyle = t <= play ? "#fff" : fade;
    ctx.globalAlpha = .7 + .3 * Math.min(1, height / 20);
    ctx.beginPath();
    ctx.moveTo(t * w, center - height);
    ctx.lineTo(t * w, center + height);
    ctx.stroke();
  }
  ctx.globalAlpha = 1;
  if (play && play < 1) {
    ctx.fillStyle = "#fff";
    ctx.fillRect(w * play, 3, 1.5, h - 6);
  }
}

function draw() {
  const t = audio.currentTime;
  paint(t);
  words.forEach((li, i) => {
    li.classList.toggle("said", t >= +li.dataset.at);
    li.classList.toggle("now", t >= +li.dataset.at && t < +(words[i + 1]?.dataset.at ?? seconds));
  });
  if (!audio.paused) frame = requestAnimationFrame(draw);
}
function stop() {
  cancelAnimationFrame(frame);
  audio.pause();
  audio.currentTime = 0;
  figure.classList.remove("playing");
  button.setAttribute("aria-label", button.title = "Play the recording");
  paint();
}
new ResizeObserver(() => paint(audio?.currentTime)).observe(canvas);
globalThis.sttSite?.onQuiet(() => figure.classList.contains("playing") && stop());
button.disabled = false;
button.onclick = async () => {
  if (figure.classList.contains("playing")) return stop();
  if (!audio) {
    audio = new Audio(new URL("../tests/data/henry.wav", import.meta.url).href);
    audio.onended = stop;
  }
  globalThis.sttSite?.playing();
  figure.classList.add("playing");
  button.setAttribute("aria-label", button.title = "Stop playback");
  try {
    await audio.play();
    draw();
  } catch {
    stop();
    button.title = "Playback failed. Try again.";
  }
};

const badge = document.getElementById("perfBadge");
const state = document.getElementById("state");
const dot = document.getElementById("brandDot");
const update = () => {
  const loading = badge.textContent.startsWith("Loading");
  const failed = badge.textContent === "Load Failed";
  state.parentElement.classList.toggle("ready", !loading && !failed);
  state.textContent = failed ? "Load failed" : loading ? "Loading…" :
    dot.classList.contains("recording") ? "Listening" :
    ["Small", "Standard"].includes(state.parentElement.title) ? state.parentElement.title + " ready" : "Ready";
};
const watch = new MutationObserver(update);
watch.observe(badge, { childList: true, characterData: true, subtree: true });
watch.observe(dot, { attributes: true, attributeFilter: ["class"] });
update();
