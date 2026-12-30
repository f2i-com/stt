// The speech-to-speech demo is vendored from TTS. Its first use shares
// the playground's selected WebAssembly module without a second download.
import { mount } from "./speech-demo/demo.js";
import { devicePanel } from "./speech-demo/panel.js";
import { Measurements } from "./speech-demo/measure.js";
import { setUpNav } from "./speech-demo/nav.js";
import { readAssets } from "./speech-demo/assets.js";
import { firstModel, models } from "./models.js";

const manifests = new Map();
function assets(key) {
  if (!manifests.has(key)) {
    const suffix = key === "standard" ? "" : "-" + key;
    manifests.set(key, readAssets(new URL("../target/studio/speech-assets" + suffix + ".json", import.meta.url)));
  }
  return manifests.get(key);
}

let selected = firstModel;
let compiled;
let measure;
let settle;
const ready = new Promise(resolve => { settle = resolve; });
const stops = new Set();

// Preserve a session already in progress, including the user's edits and voice.
let speechModel;
const demo = mount(document.querySelector("#speech-to-speech .sd"), {
  sizes: () => assets(speechModel ?? selected).sizes("demo"),
  onSound: () => stops.forEach(stop => stop()),
  engines: {
    async stt() {
      await ready;
      speechModel ??= selected;
      document.getElementById("demoModel").textContent =
        "Speech-to-speech is using " + models[speechModel].name + " for this session.";
      return assets(speechModel).engine("stt", { wasm: speechModel === selected ? compiled : undefined });
    },
    tts: () => assets(selected).engine("tts"),
  },
});
setUpNav();

globalThis.sttSite = {
  onQuiet: stop => stops.add(stop),
  playing: () => {
    demo.quiet();
    for (const stop of stops) stop();
  },
  ran: run => measure?.ran("stt", run),
  failed: () => settle(),
  loaded({ key, module, file, totalMs, memory }) {
    selected = key;
    compiled = module;
    const panel = document.getElementById("studioPanel");
    const wasOpen = panel.firstElementChild?.open;
    measure = new Measurements();
    const details = devicePanel({
      measure, engines: ["stt"], sizes: () => assets(key).sizes("studio"),
      scope: models[key].name + " model. The microphone worker uses additional memory.",
    });
    panel.replaceChildren(details);
    details.open = Boolean(wasOpen);
    const fetched = performance.getEntriesByType("resource").findLast(r => r.name.split("?")[0].endsWith("/" + file));
    const downloadMs = fetched ? Math.min(totalMs, fetched.duration) : null;
    measure.loaded("stt", { downloadMs, startMs: totalMs - (downloadMs ?? 0), backend: "cpu", memory });
    settle();
  },
};
