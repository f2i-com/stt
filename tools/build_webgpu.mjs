// Builds a second zero-import WASM that supports both ordinary CPU callers
// and the asynchronous WebGPU ABI. Keep the compact CPU build independent.
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const targetDir = path.resolve(root, process.env.CARGO_TARGET_DIR || "target");
const pkg = path.join(root, "pkg");
const small = process.argv.includes("--small");
const features = small ? "small-model,webgpu" : "webgpu";
const name = small ? "stt-small-webgpu.wasm" : "stt-webgpu.wasm";
execFileSync("cargo", [
  "build", "--target-dir", targetDir, "--target", "wasm32-unknown-unknown",
  "--release", "--lib", "--features", features,
], { cwd: root, stdio: "inherit" });
const bytes = fs.readFileSync(path.join(targetDir, "wasm32-unknown-unknown", "release", "stt.wasm"));
const module = new WebAssembly.Module(bytes);
const names = new Set(WebAssembly.Module.exports(module).map(e => e.name));
if (WebAssembly.Module.imports(module).length ||
    !["stt_gpu_begin", "stt_gpu_poll", "stt_gpu_cancel", "stt_gpu_weights", "stt_transcribe_wav"]
      .every(n => names.has(n))) {
  throw Error("Unexpected WebGPU module ABI");
}
fs.mkdirSync(pkg, { recursive: true });
fs.writeFileSync(path.join(pkg, name), bytes);
for (const file of ["webgpu.mjs", "webgpu.d.mts"]) {
  fs.copyFileSync(path.join(root, "src", file), path.join(pkg, file));
}
console.log("Built pkg/" + name + " (" + bytes.length + " bytes) + pkg/webgpu.mjs + pkg/webgpu.d.mts");
