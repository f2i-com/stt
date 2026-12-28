// Tries the built page in a real browser, with the real engines:
//
//   node speech-demo/tests/browser.mjs http://localhost:8080/dist/ [chromium,firefox,webkit] [check ...]
//
// Needs Playwright. Set PLAYWRIGHT to its folder if it isn't installed here. AXE can name the
// folder of axe-core, for the accessibility scan. PARALLEL sets how many checks run at once, and
// CHANNEL picks another Chromium, such as chrome or msedge.
import assert from "node:assert/strict";
import fs from "node:fs";
import { createRequire } from "node:module";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { encodeWav } from "../audio.js";

const require = createRequire(import.meta.url);
const playwright = require(process.env.PLAYWRIGHT || "playwright");
const [address, names = "chromium", ...only] = process.argv.slice(2);
if (!address) {
  console.error("Give the address of a built page.");
  process.exit(1);
}
const SAMPLE = fileURLToPath(new URL("../sample.wav", import.meta.url));
const PHRASE = "and henry might return to england at any moment";
const EDITED = "and alice might return to england at any moment";
const tone = (seconds, level) => Buffer.from(encodeWav(Float32Array.from({ length: seconds * 16000 }, (_, i) => level * Math.sin(i * 0.1)), 16000));
const file = (name, buffer) => ({ name, mimeType: "audio/wav", buffer });

// Runs before the page's own scripts, and notes what the engines, sounds and microphone do.
function watchPage() {
  const seen = (globalThis.seen = { jobs: [], workers: 0, tracks: [], urls: new Set(), both: 0, now: [], play: [] });
  const Real = globalThis.Worker;
  globalThis.Worker = class extends Real {
    constructor(url, options) {
      super(url, options);
      if (options?.name?.startsWith("speech-demo")) {
        seen.workers++;
        this.demo = options.name.split("-").pop();
      }
    }
    postMessage(message, ...rest) {
      if (this.demo) seen.jobs.push({ engine: this.demo, type: message.type, text: message.text, pitch: message.settings?.pitchHz, rate: message.sampleRate });
      return super.postMessage(message, ...rest);
    }
  };
  // The page glides to where it scrolls, and a check would press a button while it is still moving.
  addEventListener("DOMContentLoaded", () => document.documentElement.style.setProperty("scroll-behavior", "auto", "important"));
  const make = URL.createObjectURL;
  const drop = URL.revokeObjectURL;
  URL.createObjectURL = (blob) => { const url = make.call(URL, blob); seen.urls.add(url); return url; };
  URL.revokeObjectURL = (url) => { seen.urls.delete(url); drop.call(URL, url); };
  const ask = navigator.mediaDevices?.getUserMedia;
  if (ask) {
    navigator.mediaDevices.getUserMedia = async (...args) => {
      const stream = await ask.apply(navigator.mediaDevices, args);
      seen.tracks.push(...stream.getTracks());
      return stream;
    };
  }
  const play = HTMLMediaElement.prototype.play;
  HTMLMediaElement.prototype.play = function () {
    if (seen.block) {
      seen.block--;
      return Promise.reject(new DOMException("needs a click", "NotAllowedError"));
    }
    seen.media ??= new Set();
    seen.media.add(this);
    return play.call(this);
  };
}

/** Pages that are open, with what they logged, to explain a check that fails. */
const open = new Map();
async function explain() {
  const lines = [];
  for (const [page, trail] of open) {
    if (page.isClosed()) continue;
    const state = await page.evaluate(() => ({ ...document.querySelector("[data-activity]")?.dataset, states: [...document.querySelectorAll(".sd-state, .sd-problem p")].map((e) => e.textContent).filter(Boolean), jobs: seen.jobs.map((j) => `${j.engine} ${j.type}`).join(", ") })).catch((e) => e.message);
    lines.push(`open page: ${JSON.stringify(state)}`, ...trail.slice(-8));
  }
  return lines;
}

/** One open page with short names for the things a visitor does. */
async function visit(browser, { context = {}, before, hash = "" } = {}) {
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 900 }, ...context });
  await ctx.addInitScript(watchPage);
  const page = await ctx.newPage();
  page.setDefaultTimeout(25_000);
  const errors = [];
  const requests = [];
  page.on("pageerror", (e) => errors.push(e.message));
  page.on("console", (m) => { if (m.type() === "error" && !/Failed to load resource|net::ERR|Speech-to-speech demo/.test(m.text())) errors.push(m.text()); });
  const trail = [];
  page.on("console", (m) => trail.push(`${m.type()}: ${m.text().slice(0, 300)}`));
  page.on("requestfailed", (r) => trail.push(`failed: ${r.url()} ${r.failure()?.errorText}`));
  open.set(page, trail);
  page.on("request", (r) => requests.push({ url: r.url(), method: r.method(), body: r.postData() }));
  await before?.(page, ctx);
  await page.goto(address + hash);
  const el = (name) => page.locator(`[data-sd="${name}"]`);
  const root = page.locator("[data-activity]");
  const text = page.locator("#sdText");
  const activity = (value) => page.waitForFunction((v) => document.querySelector("[data-activity]").dataset.activity === v, value);
  return {
    ctx, page, el, text, root, errors, requests, activity,
    seen: () => page.evaluate(() => ({ ...seen, urls: seen.urls.size, tracks: seen.tracks.map((t) => t.readyState), media: undefined })),
    playing: (kind) => page.waitForFunction((k) => document.querySelector("[data-activity]").dataset.playing === k, kind),
    heard: async (words) => {
      await page.waitForFunction(() => document.querySelector("[data-activity]").dataset.activity === "idle" && document.querySelector("#sdText").value);
      if (words) assert.equal(await text.inputValue(), words);
    },
    spoken: () => page.waitForFunction(() => document.querySelector("[data-activity]").dataset.activity === "idle" && !document.querySelector('[data-sd="download"]').disabled),
    problem: async (step, words) => {
      await page.waitForFunction((n) => document.querySelector(`[data-sd="problem${n}"]`).textContent, step);
      assert.match(await el(`problem${step}`).innerText(), words);
    },
    voice: (id) => page.locator(`input[name="sd-voice"][value="${id}"]`).check(),
    choose: (what) => el("file").setInputFiles(what),
    /** The WAV that Download gives. */
    async download() {
      const [download] = await Promise.all([page.waitForEvent("download"), el("download").click()]);
      return { name: download.suggestedFilename(), data: fs.readFileSync(await download.path()) };
    },
    async done({ expectErrors = false } = {}) {
      if (!expectErrors) assert.deepEqual(errors, []);
      await ctx.close();
    },
  };
}

function readWav(data) {
  assert.equal(data.toString("latin1", 0, 4) + data.toString("latin1", 8, 16), "RIFFWAVEfmt ");
  assert.equal(data.readUInt32LE(4), data.length - 8);
  assert.equal(data.readUInt32LE(40), data.length - 44);
  assert.deepEqual([data.readUInt16LE(20), data.readUInt16LE(22), data.readUInt16LE(34)], [1, 1, 16]);
  const rate = data.readUInt32LE(24);
  const samples = new Int16Array(data.buffer.slice(data.byteOffset + 44, data.byteOffset + data.length));
  return { rate, seconds: samples.length / rate, rms: Math.sqrt(samples.reduce((sum, x) => sum + (x / 32768) ** 2, 0) / samples.length), samples };
}

const checks = {
  async "a whole visit with the sample"({ browser, can }) {
    const v = await visit(browser, { hash: "#speech-to-speech" });
    await v.page.waitForFunction(() => document.activeElement.id === "speechToSpeechTitle");
    assert.equal((await v.seen()).workers, 0, "no engine starts before the visitor does");
    assert.ok(!v.requests.some((r) => /speech-assets|worker\.js|sample\.wav/.test(r.url) && !/people/.test(r.url)), "nothing extra is fetched yet");
    const before = v.requests.length;
    await v.el("sample").click();
    await v.heard(PHRASE);
    assert.equal(await v.page.locator(".sd-words li").count(), 9);
    await v.text.fill(EDITED);
    assert.ok(await v.el("edited").isVisible());
    assert.match(await v.el("words").innerText(), /henry/, "the raw words stay");
    const files = [];
    for (const [id, name] of [["mara", "Mara"], ["alice", "Alice"]]) {
      await v.voice(id);
      assert.ok(await v.el("download").isDisabled(), "a new voice makes the old audio invalid");
      assert.equal(await v.el("speak").innerText(), `Speak as ${name}`);
      await v.el("speak").click();
      await v.spoken();
      if (can.sound) await v.playing("generated");
      const { name: saved, data } = await v.download();
      assert.equal(saved, `tts-${id}.wav`);
      files.push(readWav(data));
      assert.equal(await v.page.locator(".sd-words .now").count(), 0, "the new voice never lights up the old timings");
    }
    for (const f of files) assert.ok(f.rate === 24000 && f.seconds > 1.5 && f.seconds < 8 && f.rms > 0.01, JSON.stringify({ ...f, samples: 0 }));
    assert.ok(files[0].samples.some((x, i) => Math.abs(x - files[1].samples[i]) > 500), "the two voices differ");
    const { jobs } = await v.seen();
    assert.deepEqual(jobs.filter((j) => j.type === "speak").map((j) => j.text), [EDITED, EDITED]);
    assert.equal(new Set(jobs.filter((j) => j.type === "speak").map((j) => j.pitch)).size, 2);
    assert.deepEqual(jobs.filter((j) => j.engine === "stt").map((j) => j.type), ["load", "decode", "transcribe"], "changing voices doesn't run STT again");

    await v.el("check").click();
    await v.page.waitForFunction(() => document.querySelector('[data-sd="checkResult"]').textContent);
    const heard = await v.page.locator(".sd-diff").innerText();
    assert.ok(heard.split(/\s+/).filter((w) => EDITED.includes(w)).length >= 7, heard);
    assert.equal((await v.seen()).jobs.at(-1).rate, 24000, "STT gets the speech at its own rate");
    await v.el("uncheck").click();
    assert.equal(await v.el("checkResult").innerText(), "");

    if (can.sound) {
      await v.el("replay").click();
      await v.playing("generated");
      await v.el("hearOriginal").click();
      await v.playing("original");
      assert.equal(await v.page.evaluate(() => [...seen.media].filter((m) => !m.paused).length), 1, "one sound at a time");
      await v.page.waitForFunction(() => document.querySelector(".sd-words .now"));
      await v.el("hearGenerated").click();
      await v.playing("generated");
      await v.el("stop").click();
      await v.playing("");
    }
    await v.el("restore").click();
    assert.equal(await v.text.inputValue(), PHRASE);
    assert.ok(await v.el("edited").isHidden() && await v.el("download").isDisabled());

    const during = v.requests.slice(before).filter((r) => !r.url.startsWith("blob:"));
    const home = new URL(address);
    for (const r of during) {
      assert.ok(r.url.startsWith(new URL("./", home).href), `${r.url} is outside the site`);
      assert.ok(r.method === "GET" && !r.body, `${r.method} ${r.url}`);
      assert.ok(!/henry|england|moment/i.test(decodeURIComponent(r.url)), r.url);
      assert.match(new URL(r.url).pathname, /\.(js|mjs|json|wasm|ttsn|wav|webp|svg|png)$/);
    }
    assert.deepEqual(await v.page.evaluate(() => [localStorage, sessionStorage].flatMap((s) => Object.values(s)).filter((x) => /henry|england/.test(x))), []);
    await v.el("clear").click();
    assert.equal(await v.text.inputValue(), "");
    assert.ok(await v.el("original").isHidden() && await v.el("checkBox").isHidden());
    assert.ok((await v.seen()).urls <= 1, "only the silent unlock sound is kept");
    await v.done();
  },

  async "it works again with the network gone"({ browser }) {
    const v = await visit(browser);
    await v.el("sample").click();
    await v.heard(PHRASE);
    await v.el("speak").click();
    await v.spoken();
    await v.page.waitForLoadState("networkidle");
    await v.ctx.setOffline(true);
    await v.el("clear").click();
    await v.el("sample").click();
    await v.heard(PHRASE);
    for (const id of ["nell", "alice"]) {
      await v.voice(id);
      await v.page.waitForFunction((who) => { const i = document.querySelector(".sd-person img"); return i.src.includes(who) && i.complete && i.naturalWidth > 0; }, id);
      await v.el("speak").click();
      await v.spoken();
    }
    await v.done();
  },

  async "the microphone"({ browser, can }) {
    if (!can.microphone) return "skipped: this browser can't use a recording as its microphone";
    const v = await visit(browser, { context: { permissions: ["microphone"] } });
    assert.equal((await v.seen()).tracks.length, 0);
    await v.el("record").click();
    await v.activity("recording");
    assert.equal(await v.el("record").innerText(), "Stop");
    assert.ok(await v.el("meter").isVisible());
    await v.page.waitForFunction(() => parseFloat(document.querySelector('[data-sd="level"]').style.scale) > 0.3, null, { polling: 20 });
    await v.page.waitForFunction(() => document.querySelector('[data-sd="elapsed"]').textContent === "0:06");
    await v.el("record").click();
    await v.page.waitForFunction(() => seen.tracks.every((t) => t.readyState === "ended"));
    await v.heard();
    assert.match(await v.text.inputValue(), /might return to england/);
    await v.el("record").click();
    await v.activity("recording");
    await v.el("clear").click();
    assert.deepEqual([...new Set((await v.seen()).tracks)], ["ended"], "clearing switches it off");
    await v.el("record").click();
    await v.activity("recording");
    await v.page.evaluate(() => { globalThis.kept = seen.tracks; dispatchEvent(new PageTransitionEvent("pagehide")); });
    assert.ok(await v.page.evaluate(() => kept.every((t) => t.readyState === "ended")), "leaving switches it off");
    await v.done();
  },

  async "the 30-second limit"({ browser, can }) {
    if (!can.microphone) return "skipped: this browser can't use a recording as its microphone";
    const v = await visit(browser, { context: { permissions: ["microphone"] } });
    v.page.setDefaultTimeout(45_000);
    await v.el("record").click();
    await v.activity("recording");
    const began = Date.now();
    await v.activity("transcribing");
    const took = (Date.now() - began) / 1000;
    assert.ok(took > 28.5 && took < 32, `${took} s`);
    assert.deepEqual((await v.seen()).tracks, ["ended"]);
    await v.heard();
    await v.done();
  },

  async "a refused microphone keeps the words"({ browser, can }) {
    if (!can.refuse) return "skipped: this browser can't refuse on its own";
    const v = await visit(browser);
    await v.text.fill("my own words");
    await v.el("record").click();
    await v.problem(1, /blocked|No microphone/);
    assert.equal(await v.text.inputValue(), "my own words");
    assert.ok(await v.el("speak").isEnabled());
    await v.el("problem1").getByRole("button", { name: "Try sample" }).click();
    await v.heard(PHRASE);
    await v.done();
  },

  async "files it can't use"({ browser }) {
    const v = await visit(browser);
    for (const [what, words] of [
      [file("notes.wav", Buffer.from("these are not sounds, they are only words in a file")), /couldn’t read that file/],
      [file("silence.wav", tone(2, 0)), /silent/],
      [file("long.wav", tone(31, 0.2)), /30 seconds/],
      [file("short.wav", tone(0.1, 0.2)), /too short/],
      [file("empty.wav", Buffer.alloc(0)), /couldn’t read that file/],
    ]) {
      await v.choose(what);
      await v.problem(1, words);
    }
    await v.choose(file("hum.wav", tone(2, 0.2)));
    await v.page.waitForFunction(() => document.querySelector('[data-sd="problem2"]').textContent || document.querySelector("#sdText").value);
    await v.choose(SAMPLE);
    await v.heard(PHRASE);
    assert.equal(await v.page.locator(".sd-problem button").count(), 0);
    await v.done();
  },

  async "an interrupted download can be tried again"({ browser }) {
    let broken = "abort";
    const v = await visit(browser, { before: (page, ctx) => ctx.route(/speech-assets\.json$/, (route) => (broken === "abort" ? route.abort() : broken ? route.fulfill({ status: 404, body: "gone" }) : route.continue())) });
    await v.el("sample").click();
    await v.page.waitForFunction(() => document.querySelector(".sd-problem button"));
    assert.match(await v.page.locator(".sd-problem:not(:empty)").innerText(), /download/);
    broken = "404";
    await v.page.getByRole("button", { name: "Try again" }).click();
    await v.page.waitForFunction(() => document.querySelector(".sd-problem button"));
    broken = "";
    await v.page.getByRole("button", { name: "Try again" }).click();
    await v.heard(PHRASE);
    await v.el("speak").click();
    await v.spoken();
    await v.done();
  },

  async "one engine failing leaves the other"({ browser }) {
    const v = await visit(browser, { before: (page) => page.addInitScript(() => {
      const send = Worker.prototype.postMessage;
      Worker.prototype.postMessage = function (message, ...rest) {
        if (this.demo === "stt" && globalThis.breakIt && message.type === "load") return send.call(this, { ...message, sdk: new URL("missing.js", message.sdk).href }, ...rest);
        return send.call(this, message, ...rest);
      };
      globalThis.breakIt = true;
    }) });
    await v.el("sample").click();
    await v.page.waitForFunction(() => document.querySelector(".sd-problem button"));
    await v.text.fill("typed by hand");
    await v.el("speak").click();
    await v.spoken();
    await v.page.evaluate(() => { globalThis.breakIt = false; });
    await v.el("sample").click();
    await v.heard(PHRASE);
    await v.done();
  },

  async "rapid presses, changes and clearing"({ browser }) {
    const v = await visit(browser);
    await v.el("sample").click();
    await v.heard(PHRASE);
    // Each change makes the speech before it out of date.
    await v.page.evaluate(async () => {
      const press = (n) => document.querySelector(`[data-sd="${n}"]`).click();
      const text = document.querySelector("#sdText");
      for (let i = 0; i < 12; i++) {
        text.value = `take number ${i}`;
        text.dispatchEvent(new Event("input", { bubbles: true }));
        document.querySelectorAll('input[name="sd-voice"]')[i].click();
        press("speak");
        await new Promise((r) => setTimeout(r, i % 3 ? 5 : 60));
      }
    });
    await v.spoken();
    const spoken = (await v.seen()).jobs.filter((j) => j.type === "speak");
    assert.equal(spoken.at(-1).text, "take number 11");
    assert.ok(spoken.length < 12, `${spoken.length} of 12 ran`);
    assert.equal((await v.download()).name, `tts-${await v.page.locator('input[name="sd-voice"]').nth(11).getAttribute("value")}.wav`);
    for (const step of ["sample", "speak", "check"]) {
      if (step !== "sample") {
        await v.text.fill("clear me");
        if (step === "check") { await v.el("speak").click(); await v.spoken(); }
      }
      await v.page.evaluate((n) => { document.querySelector(`[data-sd="${n}"]`).click(); document.querySelector('[data-sd="clear"]').click(); }, step);
      await v.page.waitForTimeout(900);
      assert.equal(await v.text.inputValue(), "", `clearing during ${step}`);
      assert.ok(await v.el("download").isDisabled() && await v.el("original").isHidden() && await v.el("checkBox").isHidden());
    }
    await v.done();
  },

  async "repeated runs release what they used"({ browser }) {
    const v = await visit(browser);
    const counts = [];
    for (let i = 0; i < 6; i++) {
      await v.el("sample").click();
      await v.heard(PHRASE);
      await v.voice(i % 2 ? "ryan" : "alice");
      await v.el("speak").click();
      await v.spoken();
      counts.push((await v.seen()).urls);
    }
    const { workers, jobs } = await v.seen();
    assert.equal(workers, 2);
    assert.equal(jobs.filter((j) => j.type === "load").length, 2);
    assert.ok(Math.max(...counts) <= 3, `object URLs after each run: ${counts}`);
    await v.done();
  },

  async "blocked sound waits for Play"({ browser, can }) {
    if (!can.sound) return "skipped: this browser has no sound here";
    const v = await visit(browser);
    await v.text.fill("press play");
    await v.page.evaluate(() => { seen.block = 2; });
    await v.el("speak").click();
    await v.page.waitForFunction(() => document.querySelector('[data-sd="replay"]').textContent === "Play");
    assert.ok(await v.el("download").isEnabled(), "the result is kept");
    await v.el("replay").click();
    await v.playing("generated");
    assert.equal(await v.el("replay").innerText(), "Replay");
    await v.done();
  },

  async "script tags are read as words"({ browser }) {
    const v = await visit(browser);
    await v.text.fill("Hello [laugh] <b>there</b> {x}");
    await v.el("speak").click();
    await v.spoken();
    assert.equal((await v.seen()).jobs.find((j) => j.type === "speak").text, "Hello (laugh) (b)there(/b) (x)");
    await v.text.fill(" ... ");
    assert.ok(await v.el("speak").isDisabled());
    await v.text.fill('<img src=x onerror="document.title=1">');
    assert.equal(await v.page.locator(".sd img[src=x]").count(), 0);
    await v.done();
  },

  async "without a graphics engine"({ browser, can }) {
    const v = await visit(browser, { before: (page) => page.addInitScript(() => {
      const send = Worker.prototype.postMessage;
      Worker.prototype.postMessage = function (message, ...rest) { return send.call(this, message.type === "load" ? { ...message, gpu: undefined } : message, ...rest); };
    }) });
    await v.text.fill("on the processor");
    await v.el("speak").click();
    await v.spoken();
    await v.el("panel").locator("summary").click();
    await v.page.waitForFunction((sound) => (sound ? /you can play\s+[\d.]+ s/ : /Total for speech/).test(document.querySelector('[data-sd="panel"]').innerText), can.sound);
    const panel = await v.el("panel").innerText();
    assert.match(panel, /Processor, with WebAssembly/);
    assert.match(panel, /Total for speech\s+[\d.]+ MB\s+[\d.]+ MB/);
    await v.done();
  },

  async "the menu and the keyboard"({ browser, name }) {
    const v = await visit(browser, { context: { viewport: { width: 390, height: 800 } } });
    const menu = v.page.getByRole("button", { name: "Menu" });
    assert.equal(await menu.getAttribute("aria-expanded"), "false");
    assert.ok(await v.page.locator(".sh-nav > a").isVisible() && await v.page.locator(".sh-companion").isVisible());
    await menu.focus();
    await v.page.keyboard.press("Enter");
    assert.equal(await menu.getAttribute("aria-expanded"), "true");
    await v.page.keyboard.press("Escape");
    assert.equal(await menu.getAttribute("aria-expanded"), "false");
    assert.ok(await menu.evaluate((b) => b === document.activeElement), "Escape gives the focus back");
    await menu.click();
    await v.page.locator(".sh-menu").getByRole("link", { name: "Speech-to-speech" }).click();
    assert.equal(await menu.getAttribute("aria-expanded"), "false");
    const arrived = () => document.activeElement.id === "speechToSpeechTitle";
    await v.page.waitForFunction(arrived);
    await v.page.waitForTimeout(400);
    assert.ok(await v.page.evaluate(arrived), "the focus stays on the heading");
    assert.equal(new URL(v.page.url()).hash, "#speech-to-speech");
    // Everything from here on without a mouse. Safari only tabs to buttons with Option held.
    const tab = name === "webkit" ? "Alt+Tab" : "Tab";
    const goTo = async (what) => {
      for (let i = 0; i < 25; i++) {
        await v.page.keyboard.press(tab);
        if (await v.page.evaluate((w) => document.activeElement.matches(w), what)) return;
      }
      assert.fail(`Tab never reached ${what}`);
    };
    await goTo('[data-sd="sample"]');
    await v.page.keyboard.press("Enter");
    await v.heard(PHRASE);
    await goTo("#sdText");
    await v.page.keyboard.press("End");
    await v.page.keyboard.type(" soon");
    await goTo('input[name="sd-voice"]');
    await v.page.keyboard.press("ArrowDown");
    const chosen = await v.page.locator('input[name="sd-voice"]:checked').getAttribute("value");
    assert.notEqual(chosen, "ryan");
    assert.ok(await v.page.evaluate(() => getComputedStyle(document.activeElement).outlineStyle !== "none"), "the focus shows");
    await goTo('[data-sd="speak"]');
    await v.page.keyboard.press("Enter");
    assert.ok(await v.page.evaluate(() => document.activeElement.matches('[data-sd="speak"]')), "the focus stays while it works");
    await v.spoken();
    assert.match((await v.seen()).jobs.at(-1).text, /soon/);
    await v.done();
  },

  async "every width, both themes, and calm motion"({ browser, axe }) {
    const found = [];
    for (const [width, colorScheme, zoom] of [[320, "light", 1], [390, "dark", 1], [768, "light", 1], [1440, "dark", 1], [1440, "light", 2]]) {
      const v = await visit(browser, { context: { viewport: { width: width / zoom, height: 900 / zoom }, deviceScaleFactor: zoom, colorScheme, reducedMotion: "reduce" } });
      const label = `${width}px ${colorScheme}${zoom > 1 ? " at 200%" : ""}`;
      await v.text.fill("a word");
      await v.el("speak").click();
      await v.spoken();
      const wide = await v.page.evaluate(() => {
        const w = document.documentElement.clientWidth;
        return { over: document.documentElement.scrollWidth - w, out: [...document.querySelectorAll(".sh-bar *, .sd *")].filter((e) => { const r = e.getBoundingClientRect(); return r.width > 1 && !e.closest(".sd-sr, .sh-menu, details:not([open])") && (r.right > w + 1 || r.left < -1); }).map((e) => e.className || e.tagName).slice(0, 5),
          small: [...document.querySelectorAll(".sh-bar a, .sh-bar button, .sd button, .sd-voice, .sd summary")].filter((e) => { const r = e.getBoundingClientRect(); return r.width && r.height < 43.5; }).map((e) => `${e.textContent.trim()} ${Math.round(e.getBoundingClientRect().height)}`) };
      });
      if (wide.over > 0 || wide.out.length) found.push(`${label}: too wide by ${wide.over}, ${wide.out}`);
      if (wide.small.length) found.push(`${label}: small targets, ${wide.small}`);
      assert.equal(await v.page.locator(".sd-person.live").count(), 0, "no animation when motion is reduced");
      if (axe) {
        await v.el("panel").locator("summary").click();
        await v.page.evaluate(axe);
        const { violations } = await v.page.evaluate(() => globalThis.axe.run(document, { runOnly: ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa"] }));
        for (const x of violations) found.push(`${label}: ${x.id}, ${x.nodes.slice(0, 4).map((n) => `${n.target} ${n.any[0]?.message?.slice(0, 130) || ""}`).join(" | ")}`);
      }
      await v.done();
    }
    assert.deepEqual(found, []);
  },
};

// ---------------------------------------------------------------- running

// The fake microphone repeats the sample with a little quiet after it.
function microphoneFile() {
  const wav = fs.readFileSync(SAMPLE);
  const quiet = Buffer.alloc(32_000 * 0.6);
  const data = Buffer.concat([wav.subarray(44), quiet]);
  const head = Buffer.from(wav.subarray(0, 44));
  head.writeUInt32LE(data.length + 36, 4);
  head.writeUInt32LE(data.length, 40);
  const where = path.join(fs.mkdtempSync(path.join(os.tmpdir(), "speech-demo-mic-")), "mic.wav");
  fs.writeFileSync(where, Buffer.concat([head, data]));
  return where;
}

const axeFolder = process.env.AXE || "";
const axe = axeFolder ? fs.readFileSync(path.join(axeFolder, "axe.min.js"), "utf8") : "";
let failed = 0;
for (const name of names.split(",")) {
  const mic = microphoneFile();
  const chromium = ["--use-fake-device-for-media-stream", `--use-file-for-fake-audio-capture=${mic}`, "--autoplay-policy=no-user-gesture-required"];
  const browser = await playwright[name].launch(name === "chromium" ? { channel: process.env.CHANNEL || "chromium", args: chromium } : name === "firefox" ? { firefoxUserPrefs: { "media.autoplay.default": 0 } } : {});
  const probe = await browser.newPage();
  const sound = await probe.evaluate(() => Boolean(globalThis.AudioContext) && new Audio().canPlayType("audio/wav") !== "");
  await probe.close();
  const can = { sound, microphone: name === "chromium", refuse: name !== "webkit" };
  console.log(`${name} ${browser.version()}, ${address}${axe ? "" : ", without the accessibility scan"}`);
  const queue = Object.entries(checks).filter(([title]) => !only.length || only.some((o) => title.includes(o)));
  await Promise.all(Array.from({ length: Number(process.env.PARALLEL || 4) }, async () => {
    for (let next; (next = queue.shift());) {
      const [title, run] = next;
      const began = Date.now();
      try {
        const note = await run({ browser, can, axe, name });
        console.log(`  ${note ? "–" : "✔"} ${title}${note ? `, ${note}` : ` (${((Date.now() - began) / 1000).toFixed(1)} s)`}`);
      } catch (error) {
        failed++;
        const lines = [...String(error.stack || error).split("\n").slice(0, 14), ...(await explain())];
        console.log(`  ✖ ${title}\n${lines.map((l) => `      ${l}`).join("\n")}`);
      }
    }
  }));
  await browser.close();
  fs.rmSync(path.dirname(mic), { recursive: true });
}
process.exit(failed ? 1 : 0);
