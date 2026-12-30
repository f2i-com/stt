// Exercise the actual static distribution, independently of the source demo.
// Run npm run build:site before npm run test:site.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync, statSync } from "node:fs";
import { test } from "node:test";
import { brotliDecompressSync } from "node:zlib";

const site = new URL("../target/studio/", import.meta.url);
const text = file => readFileSync(new URL(file, site), "utf8");
const html = text("index.html");
const releases = { nano: "stt-nano.wasm", large: "stt-large.wasm", standard: "stt.wasm", small: "stt-small.wasm" };

// Ensure an asset still resolves when the site is installed in a subdirectory.
function asset(ref, versioned = false) {
  const url = new URL(ref, site);
  assert.ok(url.href.startsWith(site.href), "Outside packaged site: " + ref);
  assert.ok(statSync(url).isFile(), ref);
  if (versioned || url.searchParams.has("v")) {
    const hash = createHash("sha256").update(readFileSync(url)).digest("hex").slice(0, 16);
    assert.equal(url.searchParams.get("v"), hash, "Missing or stale asset stamp: " + ref);
  }
  return url;
}

test("playground controls, labels, navigation and downloads have targets", () => {
  const ids = Array.from(html.matchAll(/\sid="([^"]+)"/g), m => m[1]);
  const known = new Set(ids);
  assert.equal(known.size, ids.length, "Duplicate HTML id");
  for (const [, list] of html.matchAll(/\s(?:for|aria-controls|aria-labelledby|aria-describedby)="([^"]+)"/g)) {
    for (const id of list.split(/\s+/)) assert.ok(known.has(id), "Missing label or control: " + id);
  }
  for (const file of ["app.js", "listen.js", "speech.js"]) {
    for (const [, id] of text(file).matchAll(/(?:\$|getElementById)\("([^"]+)"\)/g)) {
      assert.ok(known.has(id), file + " references missing #" + id);
    }
  }
  for (const [, attr, ref] of html.matchAll(/\s(src|href)="([^"]+)"/g)) {
    if (attr === "href" && ref.startsWith("https://")) continue;
    const url = new URL(ref, site);
    if (url.hash) assert.ok(known.has(url.hash.slice(1)), ref);
    if (url.pathname !== site.pathname) asset(ref, /\.(?:css|js)$/.test(url.pathname) && !ref.includes("pkg/"));
  }
  for (const name of ["nano", "large"]) {
    assert.ok(html.includes('data-choice="' + name + '"'));
    assert.ok(html.includes('href="./pkg/' + releases[name]), "Missing download for " + name);
  }
  assert.ok(html.includes('href="./pkg/stt.js'));
  assert.ok(html.indexOf('src="./speech.js?') < html.indexOf('src="./app.js?'), "Install the shared engine before the playground");
});

test("startup scripts and local modules use the packaged assets", () => {
  const metadata = JSON.parse(html.match(/<script type="application\/ld\+json">([^<]+)<\/script>/)[1]);
  const pkg = JSON.parse(readFileSync(new URL("../package.json", import.meta.url), "utf8"));
  assert.equal(metadata.softwareVersion, pkg.version);
  for (const file of ["app.js", "listen.js", "speech.js", "styles.css"]) {
    assert.ok(html.includes('"./' + file + '?v='), file);
    const source = text(file);
    assert.doesNotMatch(source, /\.\.\/(?:target|src|pkg|tests|demo)\//);
    for (const [, ref] of source.matchAll(/(?:from\s+|import\()["']([^"']+)["']/g)) {
      // The shared demo uses a content hash in its directory name.
      asset(ref, !/^\.\/speech-demo\/[a-f0-9]{12}\//.test(ref));
    }
  }
  for (const [, ref] of text("styles.css").matchAll(/url\(["']?(\.\/[^"')]+)["']?\)/g)) asset(ref);
  assert.match(text("app.js"), /from "\.\/pkg\/stt\.js\?v=/);
  assert.match(text("speech.js"), /from "\.\/speech-demo\/[a-f0-9]+\/assets\.js"/);
  for (const file of ["NOTICE.txt", "LICENSE.txt", "model-credits.md", "sample-credits.md", ".htaccess", "henry.wav"]) asset(file);
  for (const [, ref] of text("NOTICE.txt").matchAll(/\b(docs\/[\w-]+\.md)\b/g)) asset(ref);
});

test("the offline scorer counts dropped pauses and extra slang", async () => {
  const { words, distance, hesitationScores, slangTerms, termScores } = await import(asset("word_score.mjs"));
  const ref = words("Um, nah, I reckon it's footy.");
  const hyp = words("Nah, I reckon it's forty, mate!");
  assert.equal(distance(ref, hyp), 3);
  assert.equal(hesitationScores(ref, hyp).correct, 0);
  const { correct, expected, predicted } = termScores(ref, hyp, word => slangTerms.has(word));
  assert.deepEqual([correct, expected, predicted], [2, 3, 3]);
});

test("model URLs select the right module and default safely", async t => {
  const saved = globalThis.location;
  t.after(() => {
    if (saved === undefined) delete globalThis.location;
    else globalThis.location = saved;
  });
  for (const key of [...Object.keys(releases), "", "constructor", "unknown"]) {
    globalThis.location = new URL(key ? "?model=" + key : "./", site);
    const { firstModel, models } = await import(new URL("models.js?test=" + key, site));
    const expected = Object.hasOwn(releases, key) ? key : "large";
    assert.equal(firstModel, expected);
    assert.equal(models[firstModel].file, releases[expected]);
    if (models[firstModel].gpu) asset("pkg/" + models[firstModel].gpu);
  }
});

for (const [key, file] of Object.entries(releases)) {
  test(key + " has a matching manifest, WASM and Brotli download", () => {
    const manifest = JSON.parse(text(key === "standard" ? "speech-assets.json" : "speech-assets-" + key + ".json"));
    for (const item of manifest.files) {
      const url = asset(item.url, item.engine === "stt" && item.role === "sdk");
      assert.equal(item.bytes, statSync(url).size, item.name);
    }
    const stt = manifest.files.filter(item => item.engine === "stt");
    const engines = stt.filter(item => item.role === "wasm");
    assert.equal(engines.length, 1);
    const [engine] = engines;
    const sdk = stt.find(item => item.role === "sdk");
    assert.equal(asset(sdk.url).pathname, new URL("pkg/stt.js", site).pathname);
    assert.equal(asset(engine.url).pathname, new URL("pkg/" + file, site).pathname);
    assert.ok(manifest.models.some(model => model.name.includes(file) && model.uses.includes("studio")));
    for (const use of ["studio", "demo"]) assert.ok(engine.uses.includes(use) && sdk.uses.includes(use));
    const raw = readFileSync(asset(engine.url));
    const br = readFileSync(asset("pkg/" + file + ".br"));
    assert.equal(engine.compressed, br.length);
    assert.ok(br.length < raw.length && brotliDecompressSync(br).equals(raw), file + ".br");
    assert.ok(raw.equals(readFileSync(new URL("../pkg/" + file, import.meta.url))), "Website and release binaries differ");
  });
}

test("the packaged SDK can switch between Nano and Large and keep the sample's hesitation", async t => {
  const { default: init } = await import(new URL("pkg/stt.js", site));
  const calls = [];
  t.mock.method(globalThis, "fetch", async url => {
    calls.push(String(url));
    return new Response(readFileSync(asset(url)), { headers: { "Content-Type": "application/wasm" } });
  });
  const sample = readFileSync(asset("address.wav"));
  for (const key of ["large", "nano"]) {
    const url = asset("pkg/" + releases[key]);
    const sdk = await init(url);
    assert.deepEqual(WebAssembly.Module.imports(sdk.module), []);
    const stt = new sdk.STT();
    try {
      stt.warmup();
      assert.equal(stt.transcribeText(sample), "hi how would i go about changing my um address");
      assert.deepEqual(calls.splice(0), [url.href], "Fetch only the chosen model");
    } finally {
      stt.free();
    }
  }
});
