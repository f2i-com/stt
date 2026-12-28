// "On this device": what ran, how long it took, and how much was downloaded.
import { formatBytes, formatFactor, formatMs, formatSeconds, NOT_MEASURED } from "./measure.js";

const ENGINES = { stt: "Speech to text", tts: "Text to speech" };
const node = (tag, text = "", props = {}) => Object.assign(document.createElement(tag), { textContent: text, ...props });

const backend = (e) => (e.backend === "webgpu" ? "Graphics card, with WebGPU" : e.backend ? "Processor, with WebAssembly" : "Not started");
const run = (r) => (r ? `${formatMs(r.inferenceMs)}, ${formatFactor(r.factor)}` : NOT_MEASURED);

function rows(name, e) {
  return [
    ["Runs on", backend(e)],
    ["First load", e.load ? formatMs(e.load.totalMs) : NOT_MEASURED],
    ["Download part", e.load ? (e.load.downloadMs === null ? "None, already on the page" : formatMs(e.load.downloadMs)) : NOT_MEASURED],
    ["Start-up part", e.load ? formatMs(e.load.startMs) : NOT_MEASURED],
    [name === "stt" ? "Audio heard, last time" : "Audio made, last time", formatSeconds(e.latest?.audioSeconds)],
    ["First run (cold)", run(e.first)],
    [e.runs > 1 ? `Latest run (warm, number ${e.runs})` : "Latest run (warm)", e.runs > 1 ? run(e.latest) : NOT_MEASURED],
    ["WebAssembly memory set aside", e.memory === null ? NOT_MEASURED : formatBytes(e.memory)],
  ];
}

/** What the browser has fetched for this page, with sizes where it gives them. */
export const pageTransfers = () => [...performance.getEntriesByType("navigation"), ...performance.getEntriesByType("resource")]
  .map((r) => ({ url: r.name.split("#")[0], encoded: r.encodedBodySize, decoded: r.decodedBodySize }));

/**
 * `engines` picks "stt", "tts" or both. `sizes()` resolves to the build's size list, and
 * `transfers()` gives what this browser fetched, where a page can tell.
 */
export function devicePanel({ measure, engines, sizes, transfers = pageTransfers, playable = false, scope = "" }) {
  const box = node("details", "", { className: "sd-panel" });
  const body = node("div", "", { className: "sd-panel-body" });
  const summary = node("summary", "On this device");
  box.append(summary, body);

  let list = null;
  let failed = false;
  const draw = () => {
    if (!box.open) return;
    const parts = [];
    if (scope) parts.push(node("p", scope, { className: "sd-hint" }));
    const grid = node("div", "", { className: "sd-panel-grid" });
    for (const name of engines) {
      const e = measure.engines[name];
      const dl = node("dl");
      for (const [term, value] of rows(name, e)) {
        const row = node("div");
        row.append(node("dt", term), node("dd", value));
        dl.append(row);
      }
      const part = node("section");
      part.append(node("h4", ENGINES[name]), dl);
      grid.append(part);
    }
    parts.push(grid);
    const page = node("dl", "", { className: "sd-panel-page" });
    const line = (term, value) => {
      const row = node("div");
      row.append(node("dt", term), node("dd", value));
      page.append(row);
    };
    if (playable) line("From pressing Speak to audio you can play", formatMs(measure.toPlayable));
    const heap = performance.memory?.usedJSHeapSize;
    line("JavaScript memory in use on this page", heap ? `${formatBytes(heap)}, an estimate from this browser` : "This browser doesn’t say");
    line("Graphics memory", "Browsers don’t report it");
    parts.push(page);
    parts.push(node("p", "The number with × is the real-time factor: the time taken divided by the length of the audio. 0.5× means one second of audio took half a second. Loading and playing aren’t part of it. WebAssembly memory is the space an engine has set aside so far, which isn’t everything the page uses.", { className: "sd-hint" }));
    if (list) parts.push(...sizeTable(list, new Map(transfers().map((t) => [t.url, t]))));
    else if (failed) parts.push(node("p", "The list of download sizes didn’t load.", { className: "sd-hint" }));
    parts.push(node("p", "These figures stay on this page and are gone when you close it.", { className: "sd-hint" }));
    body.replaceChildren(...parts);
  };

  box.addEventListener("toggle", async () => {
    draw();
    if (!box.open || list) return;
    try {
      list = await sizes();
      failed = false;
    } catch {
      failed = true;
    }
    draw();
  });
  measure.addEventListener("change", draw);
  return box;
}

function sizeTable(list, fetched) {
  const wrap = node("div", "", { className: "sd-sizes" });
  const table = node("table");
  table.append(node("caption", "What the first use downloads"));
  const head = node("tr");
  for (const text of ["Part", "Download", "Unpacked"]) head.append(node("th", text, { scope: "col" }));
  const body = node("tbody");
  let down = 0;
  let raw = 0;
  const starred = [];
  const row = (name, encoded, unpacked, star = "") => {
    const tr = node("tr");
    tr.append(node("th", name, { scope: "row" }), node("td", `${formatBytes(encoded)}${star}`), node("td", formatBytes(unpacked)));
    return tr;
  };
  const known = new Set();
  for (const file of list.files) {
    // Another page load may have left the file in the browser's cache, where its size still counts.
    const address = file.url && new URL(file.url, list.base).href;
    const seen = fetched.get(address);
    if (address) known.add(address);
    if (!seen?.encoded) starred.push(file.name);
    down += seen?.encoded || file.compressed;
    raw += file.bytes;
    body.append(row(file.name, seen?.encoded || file.compressed, file.bytes, seen?.encoded ? "" : " *"));
  }
  body.append(Object.assign(row("Total for speech", down, raw), { className: "sd-total" }));
  // The page itself, its pictures and fonts, and the code that draws the characters
  const rest = [...fetched.values()].filter((f) => f.url.startsWith(location.origin) && !known.has(f.url));
  const sum = (key) => rest.reduce((total, f) => total + (f[key] || 0), 0);
  if (sum("encoded")) body.append(row("The rest of this page, so far", sum("encoded"), sum("decoded")));
  const thead = node("thead");
  thead.append(head);
  table.append(thead, body);
  wrap.append(table);
  const parts = [wrap];
  const note = (text) => parts.push(node("p", text, { className: "sd-hint" }));
  if (starred.length < list.files.length) note("Download is what this browser received, compressed or not.");
  if (starred.length) note("* Not measured in this browser. This is the size with the best compression the site offers, worked out when it was built.");
  if (list.models?.length) note(`The models alone: ${list.models.map((m) => `${m.name}, ${formatBytes(m.bytes)}`).join(". ")}.`);
  return parts;
}
