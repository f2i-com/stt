// Gets the other project's released engine for a site build, and proves it is the right one.
//
// A lock file lists each file with its address, size and SHA-256. Downloads are kept in an
// ignored folder and checked on every build, so a changed or damaged file stops the build.
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { VOICES } from "../voices.js";

export const sha256 = (data) => createHash("sha256").update(data).digest("hex");
const stop = (message) => { throw new Error(`Companion files: ${message}`); };

function wrong(file, data) {
  if (data.length !== file.bytes) return `is ${data.length} bytes, and the lock file says ${file.bytes}`;
  if (sha256(data) !== file.sha256) return `has SHA-256 ${sha256(data)}, and the lock file says ${file.sha256}`;
  return "";
}

/**
 * Returns { name, version, folder, files }, with the path of each file on this computer.
 * `from` is a checkout of the other project to use in place of its release, for testing.
 */
export async function getCompanion({ lockFile, cache, from = "" }) {
  const lock = JSON.parse(fs.readFileSync(lockFile, "utf8"));
  if (from) {
    const files = lock.files.map((f) => ({ ...f, path: path.resolve(from, f.local) }));
    // The compressed copy is optional in a checkout. Everything else has to be there.
    const here = files.filter((f) => fs.existsSync(f.path) || (f.role !== "wasm-br" && stop(`${f.path} is missing. Build ${lock.name} first`)));
    for (const f of here) f.bytes = fs.statSync(f.path).size;
    const mark = sha256(Buffer.concat(here.map((f) => Buffer.from(sha256(fs.readFileSync(f.path)), "hex")))).slice(0, 10);
    console.log(`Using ${lock.name} from ${path.resolve(from)}. This build is for testing, not for release.`);
    return { ...lock, version: "local", folder: `${lock.name}-local-${mark}`, files: here };
  }
  const folder = path.join(cache, `${lock.name}-${lock.version}`);
  fs.mkdirSync(folder, { recursive: true });
  const files = await Promise.all(lock.files.map(async (file) => {
    const saved = path.join(folder, file.name);
    if (!fs.existsSync(saved) || wrong(file, fs.readFileSync(saved))) {
      let data;
      try {
        const response = await fetch(file.url, { signal: AbortSignal.timeout(300_000) });
        if (!response.ok) throw new Error(`HTTP ${response.status}`);
        data = Buffer.from(await response.arrayBuffer());
      } catch (error) {
        stop(`${file.name} couldn't be downloaded from ${file.url} (${error.message})`);
      }
      const problem = wrong(file, data);
      if (problem) stop(`${file.name} from ${file.url} ${problem}`);
      // A build that is interrupted never leaves a half-written file under the real name.
      const part = `${saved}.${process.pid}.part`;
      fs.writeFileSync(part, data);
      fs.renameSync(part, saved);
      console.log(`Downloaded ${lock.name} ${lock.version}: ${file.name}, ${data.length} bytes, checksum verified`);
    }
    return { ...file, path: saved };
  }));
  return { ...lock, folder: `${lock.name}-${lock.version}`, files };
}

/** Runs an engine once, the way the demo does. Files that load but don't fit the demo fail here. */
export async function checkEngine(name, files) {
  const at = (role) => files.find((f) => f.role === role)?.path ?? stop(`${name} has no ${role} file`);
  try {
    const sdk = await import(pathToFileURL(at("sdk")).href);
    const api = await sdk.default(fs.readFileSync(at("wasm")));
    if (!(api.exports?.memory instanceof WebAssembly.Memory)) throw new Error("the SDK doesn't report its memory");
    if (name === "stt") {
      const wav = fs.readFileSync(new URL("../sample.wav", import.meta.url));
      const { samples, sampleRate } = api.decodeWav(new Uint8Array(wav));
      const stt = new api.STT();
      const { text, words } = stt.transcribe({ samples, sampleRate });
      if (!/\bhenry\b/.test(text) || !(words[1]?.end > words[1]?.start) || !(words[1].confidence > 0)) throw new Error(`it heard "${text}" in the sample`);
    } else {
      const tts = new api.TTS("male");
      tts.loadOverlay(fs.readFileSync(at("model")));
      const { createSpeechRenderer } = await import(pathToFileURL(at("gpu")).href);
      if (typeof createSpeechRenderer !== "function" || typeof tts.enableWebGPU !== "function") throw new Error("the WebGPU helper doesn't fit the SDK");
      for (const v of VOICES) {
        tts.configure({ preset: v.settings.gender, volume: 1, variation: 0.5, folds: false, seed: 0, ...v.settings });
        const kept = tts.settings;
        for (const [key, value] of Object.entries(v.settings)) {
          if (typeof value === "number" && Math.abs(kept[key] - value) > 0.02 * Math.max(1, Math.abs(value))) throw new Error(`${v.name}'s ${key} became ${kept[key]}, not ${value}`);
        }
      }
      const speech = await tts.speakAsync("Hello there.");
      if (!(speech.samples.length > speech.sampleRate / 4) || !speech.visemes?.length || !api.encodeWav(speech.samples, speech.sampleRate).length) throw new Error("it made no speech");
    }
  } catch (error) {
    stop(`this ${name} doesn't work with the speech-to-speech demo. ${error.message}`);
  }
}

/** Rewrites a lock file for a new release. Prints what changed so it can be reviewed. */
export async function updateLock(lockFile, version) {
  const lock = JSON.parse(fs.readFileSync(lockFile, "utf8"));
  const tag = `v${version.replace(/^v/, "")}`;
  for (const file of lock.files) {
    file.url = file.url.replaceAll(`/${lock.tag}/`, `/${tag}/`);
    const response = await fetch(file.url);
    if (!response.ok) stop(`${file.url} gave HTTP ${response.status}`);
    const data = Buffer.from(await response.arrayBuffer());
    const next = { bytes: data.length, sha256: sha256(data) };
    if (next.sha256 !== file.sha256) console.log(`${file.name}: ${file.bytes} to ${next.bytes} bytes, ${next.sha256}`);
    Object.assign(file, next);
  }
  lock.version = tag.slice(1);
  lock.tag = tag;
  fs.writeFileSync(lockFile, `${JSON.stringify(lock, null, 2)}\n`);
  console.log(`${path.basename(lockFile)} now pins ${lock.name} ${lock.version}. Build, test and review it before committing.`);
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const [lockFile, version] = process.argv.slice(2);
  if (!lockFile || !/^v?\d+\.\d+\.\d+$/.test(version || "")) {
    console.error("Usage: node speech-demo/build/companion.mjs <lock file> <version>");
    process.exit(1);
  }
  await updateLock(lockFile, version);
}
