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
for (const file of ["stt-nano.wasm", "stt-large.wasm", "stt.wasm", "stt-small.wasm", "stt.js", "webgpu.mjs",
  "stt-webgpu.wasm", "stt-small-webgpu.wasm"]) {
  copyFileSync(join(root, "pkg", file), join(output, "pkg", file));
}
// Servers that support it can send these smaller copies. See demo/public/.htaccess.
for (const file of ["stt-nano.wasm.br", "stt-large.wasm.br", "stt.wasm.br", "stt-small.wasm.br"]) {
  if (existsSync(join(root, "pkg", file))) copyFileSync(join(root, "pkg", file), join(output, "pkg", file));
}
for (const folder of ["fonts", "img"]) cpSync(join(root, "demo", folder), join(output, folder), { recursive: true });
cpSync(join(root, "demo/public"), output, { recursive: true });
copyFileSync(join(root, "LICENSE"), join(output, "LICENSE.txt"));
copyFileSync(join(root, "tests/data/address.wav"), join(output, "address.wav"));
copyFileSync(join(root, "tests/data/henry.wav"), join(output, "henry.wav"));
copyFileSync(join(root, "tests/data/README.md"), join(output, "sample-credits.md"));
mkdirSync(join(output, "docs"));
for (const doc of ["playground", "dialogue-credits", "local-credits", "mates-credits", "modern-credits"]) {
  copyFileSync(join(root, "docs", doc + ".md"), join(output, "docs", doc + ".md"));
}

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
write("model-credits.md", read("models/README.md").replaceAll("../docs/", "./docs/"));
write("models.js", read("demo/models.js"));
write("au-hints.mjs", read("demo/au-hints.mjs"));
write("word_score.mjs", read("src/word_score.mjs"));
function hostScript(file) {
  return read("demo/" + file)
    .replace('"./models.js"', `"./${stamp("models.js")}"`)
    .replace('"./au-hints.mjs"', `"./${stamp("au-hints.mjs")}"`)
    .replace('"../src/word_score.mjs"', `"./${stamp("word_score.mjs")}"`)
    .replace('"../pkg/stt.js"', `"./${stamp("pkg/stt.js")}"`)
    .replace('"../pkg/webgpu.mjs"', `"./${stamp("pkg/webgpu.mjs")}"`)
    .replaceAll("./speech-demo/", `./${shared}`)
    .replaceAll("../target/studio/", "./")
    .replaceAll("../tests/data/", "./")
    .replaceAll("../pkg/", "./pkg/");
}
for (const file of ["app.js", "listen.js", "speech.js"]) write(file, hostScript(file));

let page = read("demo/index.html").replaceAll("../pkg/", "./pkg/");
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
// The shared demo writes speech-assets.json. Build Standard last for legacy links.
for (const [key, file, weights] of [
  ["nano", "stt-nano.wasm", "conformer_au.bin"],
  ["large", "stt-large.wasm", "conformer_au_mates.bin"],
  ["small", "stt-small.wasm", "conformer_small_6bit.bin"],
  ["standard", "stt.wasm", "conformer_small_compact.bin"],
]) {
  await writeAssets(output, {
    companion: tts,
    models: [
      { name: `STT, inside ${file}`, bytes: statSync(join(root, "models", weights)).size, uses: ["demo", "studio"] },
      { name: "TTS, neural.ttsn with its tables in tts.wasm", bytes: tts.modelBytes, uses: ["demo"] },
    ],
    files: [
      { name: `${file}, the STT engine and its model`, url: `pkg/${file}`, engine: "stt", role: "wasm", uses: ["demo", "studio"] },
      { name: "stt.js", url: stamp("pkg/stt.js"), engine: "stt", role: "sdk", uses: ["demo", "studio"] },
      { name: "tts.wasm, the TTS engine", url: `${companion}tts.wasm`, engine: "tts", role: "wasm", uses: ["demo"] },
      { name: "neural.ttsn, the voices", url: `${companion}neural.ttsn`, engine: "tts", role: "model", uses: ["demo"], asIs: true },
      { name: "tts.js", url: `${companion}tts.js`, engine: "tts", role: "sdk", uses: ["demo"] },
      { name: "webgpu.mjs, for graphics cards", url: `${companion}webgpu.mjs`, engine: "tts", role: "gpu", uses: ["demo"] },
      { name: "Settings for all thirteen voices", url: `${shared}voices.js`, uses: ["demo"] },
      { name: "Sample recording", url: `${shared}sample.wav`, uses: ["demo"], asIs: true },
    ],
  });
  if (key !== "standard") copyFileSync(join(output, "speech-assets.json"), join(output, `speech-assets-${key}.json`));
}
console.log(`The website is ready in target/studio, with ${tts.name} ${tts.version} and speech-to-speech demo ${pinned.version}. Preview it with npm run demo, then open /target/studio/`);
