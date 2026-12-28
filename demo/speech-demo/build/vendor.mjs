// Copies this folder into another project and records exactly what was copied. The other project
// runs it from its own checkout, and checks its copy on every build.
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { sha256 } from "./companion.mjs";

const list = (folder) => fs.readdirSync(folder, { recursive: true, withFileTypes: true }).filter((d) => d.isFile())
  .map((d) => path.relative(folder, path.join(d.parentPath, d.name)).replaceAll("\\", "/")).sort();
const git = (folder, ...args) => execFileSync("git", ["-C", folder, ...args], { encoding: "utf8" }).trim();

export function vendor({ checkout, to, lockFile }) {
  const from = path.join(checkout, "speech-demo");
  if (!fs.existsSync(path.join(from, "version.json"))) throw new Error(`${from} isn't the speech-to-speech demo`);
  const files = {};
  for (const name of list(to)) if (!fs.existsSync(path.join(from, name))) fs.rmSync(path.join(to, name));
  for (const name of list(from)) {
    const data = fs.readFileSync(path.join(from, name));
    fs.mkdirSync(path.dirname(path.join(to, name)), { recursive: true });
    fs.writeFileSync(path.join(to, name), data);
    files[name] = sha256(data);
  }
  const lock = {
    source: "https://github.com/f2i-com/tts/tree/main/speech-demo",
    version: JSON.parse(fs.readFileSync(path.join(from, "version.json"), "utf8")).version,
    commit: git(checkout, "rev-parse", "HEAD"),
    // True means the copy has changes that aren't in that commit yet, which is only for testing.
    uncommitted: git(checkout, "status", "--porcelain", "--", "speech-demo") !== "",
    files,
  };
  fs.writeFileSync(lockFile, `${JSON.stringify(lock, null, 2)}\n`);
  return lock;
}

/** Stops the build if the copy isn't what the lock file says. */
export function checkVendored({ folder, lockFile }) {
  const lock = JSON.parse(fs.readFileSync(lockFile, "utf8"));
  const here = list(folder);
  const wrong = [
    ...Object.entries(lock.files).filter(([name, hash]) => !here.includes(name) || sha256(fs.readFileSync(path.join(folder, name))) !== hash).map(([name]) => name),
    ...here.filter((name) => !lock.files[name]),
  ];
  if (wrong.length) throw new Error(`The copy of the speech-to-speech demo differs from its lock file: ${wrong.slice(0, 5).join(", ")}. Change it in f2i-com/tts, then update the copy.`);
  return lock;
}
