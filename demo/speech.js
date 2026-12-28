// Connects the speech-to-speech demo, the menu and the "On this device" panel to this page.
// The demo is a pinned copy from f2i-com/tts. See "Speech-to-speech demo" in the README.
import { mount } from "./speech-demo/demo.js";
import { devicePanel } from "./speech-demo/panel.js";
import { Measurements } from "./speech-demo/measure.js";
import { setUpNav } from "./speech-demo/nav.js";
import { readAssets } from "./speech-demo/assets.js";

// Written by npm run build:site, which also downloads the voices.
const assets = readAssets(new URL("../target/studio/speech-assets.json", import.meta.url));

// The studio's engine is compiled once, and the demo's worker gets the compiled copy.
let module = null;
let settle;
const settled = new Promise((done) => { settle = done; });
const stops = new Set();

const demo = mount(document.querySelector("#speech-to-speech .sd"), {
  sizes: () => assets.sizes("demo"),
  onSound: () => stops.forEach((stop) => stop()),
  engines: {
    async stt() {
      // Wait for the studio's own download instead of starting a second one beside it.
      await settled;
      return assets.engine("stt", { wasm: module });
    },
    tts: () => assets.engine("tts"),
  },
});
setUpNav();

const measure = new Measurements();
document.getElementById("studioPanel").append(devicePanel({
  measure, engines: ["stt"], sizes: () => assets.sizes("studio"),
  scope: "The live microphone uses a second copy of the engine in the background. Its memory isn’t included here.",
}));

globalThis.sttSite = {
  /** Other parts of the page say how to stop their own sound and microphone. */
  onQuiet: (stop) => stops.add(stop),
  /** The studio or the recording at the top is about to use the speakers or the microphone. */
  playing: () => demo.quiet(),
  ran: (run) => measure.ran("stt", run),
  failed: () => settle(),
  loaded({ module: compiled, file, totalMs, memory }) {
    module = compiled;
    const fetched = performance.getEntriesByType("resource").find((r) => r.name.split("?")[0].endsWith(`/${file}`));
    const downloadMs = fetched ? Math.min(totalMs, fetched.duration) : null;
    measure.loaded("stt", { downloadMs, startMs: totalMs - (downloadMs ?? 0), backend: "cpu", memory });
    settle();
  },
};
