// Produce a relocatable website, with its Studio, from the tested WASM and host files.
//
//   npm run build:site
//
// The speech-to-speech demo also needs TTS, which is downloaded from its release and checked
// against tools/tts.lock.json. To test with a local checkout of f2i-com/tts instead:
//
//   npm run build:site -- --tts ../tts
import { createHash } from "node:crypto";
import { copyFileSync, cpSync, existsSync, mkdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { checkVendored } from "../demo/speech-demo/build/vendor.mjs";
import { checkEngine, getCompanion } from "../demo/speech-demo/build/companion.mjs";
import { copyCompanion, copyDemo, writeAssets } from "../demo/speech-demo/build/assemble.mjs";
import { demo as demoMarkup } from "../demo/speech-demo/markup.js";

const root = fileURLToPath(new URL("../", import.meta.url));
const output = join(root, "target", "studio");
const at = process.argv.indexOf("--tts");
const localTts = at > 0 ? process.argv[at + 1] : "";
if (at > 0 && !localTts) throw new Error("--tts needs the path of a TTS checkout");

const pinned = checkVendored({ folder: join(root, "demo/speech-demo"), lockFile: join(root, "tools/speech-demo.lock.json") });
const tts = await getCompanion({ lockFile: join(root, "tools/tts.lock.json"), cache: join(root, "target/companion"), from: localTts });
await Promise.all([
  checkEngine("tts", tts.files),
  checkEngine("stt", [{ role: "sdk", path: join(root, "pkg/stt.js") }, { role: "wasm", path: join(root, "pkg/stt.wasm") }]),
]);

rmSync(output, { recursive: true, force: true });
mkdirSync(join(output, "pkg"), { recursive: true });
for (const file of ["stt.wasm", "stt-small.wasm", "stt.js", "webgpu.mjs",
  "stt-webgpu.wasm", "stt-small-webgpu.wasm"]) {
  copyFileSync(join(root, "pkg", file), join(output, "pkg", file));
}
// Servers that support it can send these smaller copies. See demo/public/.htaccess.
for (const file of ["stt.wasm.br", "stt-small.wasm.br"]) {
  if (existsSync(join(root, "pkg", file))) copyFileSync(join(root, "pkg", file), join(output, "pkg", file));
}
for (const folder of ["fonts", "img"]) cpSync(join(root, "demo", folder), join(output, folder), { recursive: true });
cpSync(join(root, "demo/public"), output, { recursive: true });
copyFileSync(join(root, "LICENSE"), join(output, "LICENSE.txt"));
copyFileSync(join(root, "tests/data/henry.wav"), join(output, "henry.wav"));
copyFileSync(join(root, "tests/data/README.md"), join(output, "sample-credits.md"));
copyFileSync(join(root, "models/README.md"), join(output, "model-credits.md"));

const shared = copyDemo(output);
const companion = await copyCompanion(output, tts);

// Every script and style carries a version, so caches never mix an old one with a new page.
const read = (file) => readFileSync(join(root, file), "utf8");
const stamp = (file) => `${file}?v=${createHash("sha256").update(readFileSync(join(output, file))).digest("hex").slice(0, 16)}`;
function write(file, text) {
  if (/\.\.\/(pkg|tests|target|demo)\//.test(text)) throw new Error(`${file} still points outside the site`);
  writeFileSync(join(output, file), text);
}
write("styles.css", `${read("demo/speech-demo/demo.css")}\n${read("demo/styles.css")}`);
write("app.js", read("demo/app.js").replace('from "../pkg/stt.js"', `from "./${stamp("pkg/stt.js")}"`)
  .replaceAll("../pkg/", "./pkg/").replaceAll("../tests/data/", "./"));
write("listen.js", read("demo/listen.js").replaceAll("../tests/data/", "./"));
write("speech.js", read("demo/speech.js").replaceAll("./speech-demo/", `./${shared}`).replace("../target/studio/", "./"));

let page = read("demo/index.html");
const swap = (from, to) => {
  if (page.split(from).length !== 2) throw new Error(`demo/index.html should have this once: ${from}`);
  page = page.replace(from, () => to);
};
swap('<link rel="stylesheet" href="./styles.css">\n<link rel="stylesheet" href="./speech-demo/demo.css">', `<link rel="stylesheet" href="./${stamp("styles.css")}">`);
swap('<div class="sd"></div>', `<div class="sd">${demoMarkup({ people: `./${shared}people/` })}\n      </div>`);
for (const file of ["speech.js", "listen.js", "app.js"]) swap(`src="./${file}"`, `src="./${stamp(file)}"`);
page = page.replaceAll("https://stt.computer/img/share.jpg", `https://stt.computer/${stamp("img/share.jpg")}`);
write("index.html", page);
write("404.html", read("demo/404.html").replace("/styles.css", `/${stamp("styles.css")}`));

// What the first use downloads, measured from the files in this build.
await writeAssets(output, {
  companion: tts,
  models: [
    { name: "STT, inside stt.wasm", bytes: statSync(join(root, "models/conformer_small_compact.bin")).size, uses: ["demo", "studio"] },
    { name: "TTS, neural.ttsn with its tables in tts.wasm", bytes: tts.modelBytes, uses: ["demo"] },
  ],
  files: [
    { name: "stt.wasm, the STT engine and its model", url: "pkg/stt.wasm", engine: "stt", role: "wasm", uses: ["demo", "studio"] },
    { name: "stt.js", url: stamp("pkg/stt.js"), engine: "stt", role: "sdk", uses: ["demo", "studio"] },
    { name: "tts.wasm, the TTS engine", url: `${companion}tts.wasm`, engine: "tts", role: "wasm", uses: ["demo"] },
    { name: "neural.ttsn, the voices", url: `${companion}neural.ttsn`, engine: "tts", role: "model", uses: ["demo"], asIs: true },
    { name: "tts.js", url: `${companion}tts.js`, engine: "tts", role: "sdk", uses: ["demo"] },
    { name: "webgpu.mjs, for graphics cards", url: `${companion}webgpu.mjs`, engine: "tts", role: "gpu", uses: ["demo"] },
    { name: "Settings for all thirteen voices", url: `${shared}voices.js`, uses: ["demo"] },
    { name: "Sample recording", url: `${shared}sample.wav`, uses: ["demo"], asIs: true },
  ],
});
console.log(`The website is ready in target/studio, with ${tts.name} ${tts.version} and speech-to-speech demo ${pinned.version}. Preview it with npm run demo, then open /target/studio/`);
