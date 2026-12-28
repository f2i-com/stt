// Puts the shared demo and both engines into a built site, and measures what a visitor downloads.
import fs from "node:fs";
import path from "node:path";
import { brotliCompress, constants } from "node:zlib";
import { promisify } from "node:util";
import { fileURLToPath } from "node:url";
import { sha256 } from "./companion.mjs";

const source = fileURLToPath(new URL("../", import.meta.url));
const squeeze = promisify(brotliCompress);
export const brotli = (data) => squeeze(data, { params: { [constants.BROTLI_PARAM_QUALITY]: 11, [constants.BROTLI_PARAM_SIZE_HINT]: data.length } });

// What the browser needs. Build scripts, tests and notes stay behind.
const SHIPPED = (name) => /^(?!build\/|tests\/).*\.(js|css|wav|webp)$/.test(name) || /^avatars\/(LICENSE|NOTICE)$/.test(name) || name === "sample-credits.md";
export const demoFiles = (folder = source) => fs.readdirSync(folder, { recursive: true, withFileTypes: true })
  .filter((d) => d.isFile()).map((d) => path.relative(folder, path.join(d.parentPath, d.name)).replaceAll("\\", "/"))
  .filter(SHIPPED).sort();

/** The modules a file needs before it can run, in the order a browser would find them. */
export function imports(site, entry, seen = new Set()) {
  const text = fs.readFileSync(path.join(site, entry), "utf8");
  for (const [, from] of text.matchAll(/^(?:import|export)\s(?:[^"';]*?\sfrom\s+)?["'](\.[^"'?]+)[^"']*["']/gm)) {
    const next = path.posix.join(path.posix.dirname(entry), from);
    if (seen.has(next)) continue;
    seen.add(next);
    imports(site, next, seen);
  }
  return seen;
}

/** Copies the demo to speech-demo/<hash>/, so a changed file can never mix with a cached one. */
export function copyDemo(site) {
  const names = demoFiles();
  const mark = sha256(Buffer.concat(names.flatMap((n) => [Buffer.from(n), fs.readFileSync(path.join(source, n))]))).slice(0, 12);
  const folder = `speech-demo/${mark}/`;
  for (const name of names) {
    fs.mkdirSync(path.dirname(path.join(site, folder, name)), { recursive: true });
    fs.copyFileSync(path.join(source, name), path.join(site, folder, name));
  }
  return folder;
}

/** Copies an engine's files and its notices to companion/<name-version>/. */
export async function copyCompanion(site, companion) {
  const folder = `companion/${companion.folder}/`;
  fs.mkdirSync(path.join(site, folder), { recursive: true });
  for (const file of companion.files) fs.copyFileSync(file.path, path.join(site, folder, file.name));
  const wasm = companion.files.find((f) => f.role === "wasm");
  if (!companion.files.some((f) => f.role === "wasm-br")) fs.writeFileSync(path.join(site, folder, `${wasm.name}.br`), await brotli(fs.readFileSync(wasm.path)));
  return folder;
}

/**
 * Writes speech-assets.json. `files` is [{ url, name, engine, role, uses }]. A url may be a list of
 * files to count together. `asIs` marks files that hosts send without compressing.
 */
export async function writeAssets(site, { files, models, companion }) {
  const measured = await Promise.all(files.map(async ({ url, asIs, ...rest }) => {
    let bytes = 0;
    let compressed = 0;
    for (const one of [url].flat()) {
      const file = path.join(site, one.split("?")[0]);
      const data = fs.readFileSync(file);
      bytes += data.length;
      compressed += asIs ? data.length : fs.existsSync(`${file}.br`) ? fs.statSync(`${file}.br`).size : (await brotli(data)).length;
    }
    return { ...rest, ...(Array.isArray(url) ? {} : { url }), bytes, compressed };
  }));
  const list = { companion: { name: companion.name, version: companion.version }, files: measured, models };
  fs.writeFileSync(path.join(site, "speech-assets.json"), `${JSON.stringify(list, null, 1)}\n`);
  return list;
}
