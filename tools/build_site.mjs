// Produce a relocatable Studio from the tested WASM and host files.
import { copyFileSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../", import.meta.url));
const output = join(root, "target", "studio");
mkdirSync(join(output, "pkg"), { recursive: true });

for (const file of ["stt.wasm", "stt-small.wasm", "stt.js", "webgpu.mjs",
  "stt-webgpu.wasm", "stt-small-webgpu.wasm"]) {
  copyFileSync(join(root, "pkg", file), join(output, "pkg", file));
}
for (const file of ["index.html", "styles.css"]) {
  copyFileSync(join(root, "demo", file), join(output, file));
}
const app = readFileSync(join(root, "demo", "app.js"), "utf8")
  .replaceAll("../pkg/", "./pkg/").replaceAll("../tests/data/", "./");
writeFileSync(join(output, "app.js"), app);
copyFileSync(join(root, "tests/data/henry.wav"), join(output, "henry.wav"));
copyFileSync(join(root, "tests/data/README.md"), join(output, "sample-credits.md"));
copyFileSync(join(root, "models/README.md"), join(output, "model-credits.md"));
console.log("Speech Recognition Studio is ready in target/studio.");
