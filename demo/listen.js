// The recording at the top of the page, and the studio's plain-language status.
const figure = document.querySelector(".heard");
const button = figure.querySelector("button");
const words = [...figure.querySelectorAll(".words li")];
const starts = words.map((li) => Number(li.dataset.at));
const shown = 2.6; // seconds drawn in the sound wave
let audio;

function draw() {
  const t = audio.currentTime;
  figure.style.setProperty("--p", Math.min(1, t / shown));
  words.forEach((li, i) => {
    li.classList.toggle("said", t >= starts[i]);
    li.classList.toggle("now", t >= starts[i] && t < (starts[i + 1] ?? 2.6));
  });
  if (!audio.paused) requestAnimationFrame(draw);
}

function stop() {
  audio.pause();
  audio.currentTime = 0;
  figure.classList.remove("playing");
  figure.style.setProperty("--p", 0);
  button.textContent = "Play the recording";
}

globalThis.sttSite?.onQuiet(() => figure.classList.contains("playing") && stop());
button.hidden = false;
button.onclick = async () => {
  if (figure.classList.contains("playing")) return stop();
  if (!audio) {
    audio = new Audio(new URL("../tests/data/henry.wav", import.meta.url).href);
    audio.onended = stop;
  }
  globalThis.sttSite?.playing();
  figure.classList.add("playing");
  button.textContent = "Stop";
  try {
    await audio.play();
    draw();
  } catch {
    stop();
    button.textContent = "This browser couldn’t play it";
  }
};

// app.js writes technical details in the badge. Show the simple version beside the heading.
const badge = document.getElementById("perfBadge");
const state = document.getElementById("state");
const dot = document.getElementById("brandDot");
const update = () => {
  const text = badge.textContent;
  const loading = text.startsWith("Loading");
  const failed = text === "Load Failed";
  state.parentElement.classList.toggle("ready", !loading && !failed);
  state.textContent = failed ? "The speech model didn’t load. Reload the page to try again."
    : loading ? "Loading the speech model…"
    : dot.classList.contains("recording") ? "Listening" : "Ready";
};
const watch = new MutationObserver(update);
watch.observe(badge, { childList: true, characterData: true, subtree: true });
watch.observe(dot, { attributes: true, attributeFilter: ["class"] });
update();
