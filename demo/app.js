import init from "../pkg/stt.js";
import { australianHints } from "./au-hints.mjs";
import { models, firstModel } from "./models.js";

const $ = (id) => document.getElementById(id);
const els = {
  brandDot: $("brandDot"),
  perfBadge: $("perfBadge"),
  themeBtn: $("themeBtn"),
  dropPanel: $("dropPanel"),
  modeDictationBtn: $("modeDictationBtn"),
  modeBothBtn: $("modeBothBtn"),
  modeCommandsBtn: $("modeCommandsBtn"),
  micBtn: $("micBtn"),
  sampleBtn: $("sampleBtn"),
  preferGpu: $("preferGpu"),
  hintForm: $("hintForm"),
  wordHints: $("wordHints"),
  applyHints: $("applyHints"),
  addSlang: $("addSlang"),
  clearHints: $("clearHints"),
  hintStatus: $("hintStatus"),
  fileBackend: $("fileBackend"),
  voiceBadge: $("voiceBadge"),
  voiceStatus: $("voiceStatus"),
  autoSpeaker: $("autoSpeaker"),
  recordVoiceBtn: $("recordVoiceBtn"),
  chooseVoiceBtn: $("chooseVoiceBtn"),
  voiceFileInput: $("voiceFileInput"),
  clearVoiceBtn: $("clearVoiceBtn"),
  overlapOnly: $("overlapOnly"),
  fileInput: $("fileInput"),
  copyBtn: $("copyBtn"),
  downloadTxtBtn: $("downloadTxtBtn"),
  clearBtn: $("clearBtn"),
  statusLine: $("statusLine"),
  statusText: $("statusText"),
  speedStat: $("speedStat"),
  meterCanvas: $("meterCanvas"),
  meterState: $("meterState"),
  meterDb: $("meterDb"),
  transcript: $("transcript"),
  wordChips: $("wordChips"),
  heardLabel: $("heardLabel"),
  heardMeta: $("heardMeta"),
  teachForm: $("teachForm"),
  teachInput: $("teachInput"),
  teachBtn: $("teachBtn"),
  cmdList: $("cmdList"),
  exportCmdsBtn: $("exportCmdsBtn"),
  importCmdsInput: $("importCmdsInput"),
  forgetCmdsBtn: $("forgetCmdsBtn"),
  hangSlider: $("hangSlider"),
  hangVal: $("hangVal"),
  onsetSlider: $("onsetSlider"),
  onsetVal: $("onsetVal"),
  strictSlider: $("strictSlider"),
  strictVal: $("strictVal"),
  resetCfgBtn: $("resetCfgBtn"),
  log: $("log"),
};

const STORAGE_KEY = "stt.computer/commands/v1";

// The page's speech-to-speech demo and "On this device" panel (speech.js), when it has them.
const site = globalThis.sttSite ?? null;

const choices = [...document.querySelectorAll("[data-choice]")];
let model = firstModel;
let switching = false;
let fileBusy = false;
let hintsActive = false;
let currentHints = [];
let stt = null;
let sdk = null;
let fileEngine = null;
let session = null;
let activeMode = "dictation";
let teachingLabel = null;
let audioCtx = null;
let preview = null;
let voiceBusy = false;
let overlapOnly = false;
let cancelRecording = null;

// Rolling history for the live level + floor visualizer
const HISTORY = 120;
const levelHist = new Float32Array(HISTORY).fill(-90);
const floorHist = new Float32Array(HISTORY).fill(-85);
const speakHist = new Uint8Array(HISTORY);

function log(msg) {
  const t = new Date().toLocaleTimeString();
  els.log.textContent = `${t}  ${msg}\n` + els.log.textContent.slice(0, 6000);
}

// ---- Theme switcher -----------------------------------------------------------------------
const themes = matchMedia("(prefers-color-scheme: dark)").matches
  ? ["auto", "light", "dark"] : ["auto", "dark", "light"];
let themeIdx = 0;
els.themeBtn.onclick = () => {
  themeIdx = (themeIdx + 1) % themes.length;
  const mode = themes[themeIdx];
  if (mode === "auto") delete document.documentElement.dataset.theme;
  else document.documentElement.dataset.theme = mode;
  els.themeBtn.title = "Theme: " + mode + ". Switch theme";
  els.themeBtn.setAttribute("aria-label", els.themeBtn.title);
};

// ---- Visualizer canvas --------------------------------------------------------------------
function drawMeter() {
  const canvas = els.meterCanvas;
  const ctx = canvas.getContext("2d");
  const w = canvas.width;
  const h = canvas.height;
  ctx.clearRect(0, 0, w, h);

  const dbToY = (db) => {
    const clamped = Math.max(-85, Math.min(0, db));
    return h - ((clamped + 85) / 85) * (h - 14) - 4;
  };

  const barW = w / HISTORY;
  for (let i = 0; i < HISTORY; i++) {
    const y = dbToY(levelHist[i]);
    const barH = Math.max(2, h - y);
    ctx.fillStyle = speakHist[i] ? "#34d399" : "rgba(120, 145, 165, 0.42)";
    ctx.fillRect(i * barW + 1, y, Math.max(1, barW - 1.5), barH);
  }

  // Adaptive floor line
  ctx.beginPath();
  ctx.strokeStyle = "#fbbf24";
  ctx.lineWidth = 1.6;
  for (let i = 0; i < HISTORY; i++) {
    const x = i * barW + barW * 0.5;
    const y = dbToY(floorHist[i]);
    if (i === 0) ctx.moveTo(x, y);
    else ctx.lineTo(x, y);
  }
  ctx.stroke();
}

function pushMeterSample(levelDb, floorDb, speaking) {
  levelHist.copyWithin(0, 1);
  floorHist.copyWithin(0, 1);
  speakHist.copyWithin(0, 1);
  levelHist[HISTORY - 1] = levelDb;
  floorHist[HISTORY - 1] = floorDb;
  speakHist[HISTORY - 1] = speaking ? 1 : 0;
  els.meterState.textContent = teachingLabel
    ? `TEACHING “${teachingLabel}”`
    : speaking
      ? "SPEAKING"
      : session
        ? "LISTENING"
        : "MIC IDLE";
  els.meterDb.textContent = `level ${levelDb.toFixed(0)} dB · floor ${floorDb.toFixed(0)} dB`;
  drawMeter();
}

// ---- Transcript & Word Timings ------------------------------------------------------------
function appendTranscript(text, words, duration, tookMs, backend = "cpu") {
  if (tookMs > 0) site?.ran({ inferenceMs: tookMs, audioSeconds: duration, backend, memory: sdk?.exports.memory.buffer.byteLength });
  if (!text) return;
  els.transcript.textContent += (els.transcript.textContent ? " " : "") + text;
  els.transcript.scrollTop = els.transcript.scrollHeight;

  els.wordChips.textContent = "";
  for (const w of words || []) {
    const chip = document.createElement("span");
    chip.className = "word-chip";
    const wordSpan = document.createElement("strong");
    wordSpan.textContent = w.word;
    const metaSpan = document.createElement("span");
    metaSpan.className = "wt";
    metaSpan.textContent = `${w.start.toFixed(2)}s · ${Math.round(w.confidence * 100)}%`;
    chip.append(wordSpan, metaSpan);
    els.wordChips.append(chip);
  }

  if (duration && tookMs > 0) {
    const rtf = (duration * 1000) / tookMs;
    els.speedStat.textContent = `${models[model].name} · ${duration.toFixed(1)}s in ${Math.round(tookMs)}ms (${rtf.toFixed(0)}× real time)`;
    els.perfBadge.textContent = `${rtf.toFixed(0)}× Real Time · Zero Network`;
  }
}

// ---- Persistence for Taught Commands ------------------------------------------------------
function saveCommands() {
  if (!stt) return;
  try {
    const bytes = stt.exportCommands();
    let bin = "";
    for (const b of bytes) bin += String.fromCharCode(b);
    localStorage.setItem(STORAGE_KEY, btoa(bin));
  } catch (err) {
    log(`could not save commands: ${err.message}`);
  }
}

function restoreCommands() {
  if (!stt) return;
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (!raw) return;
    const bytes = Uint8Array.from(atob(raw), (c) => c.charCodeAt(0));
    if (stt.importCommands(bytes)) {
      const n = stt.labels().length;
      if (n > 0) log(`restored ${n} saved command(s) from browser storage`);
    }
  } catch {}
}

function renderCommands() {
  els.cmdList.textContent = "";
  const cmds = stt ? stt.commands() : [];
  if (!cmds.length) {
    const li = document.createElement("li");
    li.style.color = "var(--muted)";
    li.textContent = "No commands taught yet. Enter a phrase above and click Teach.";
    els.cmdList.append(li);
    return;
  }
  for (const { label, count } of cmds) {
    const li = document.createElement("li");
    const name = document.createElement("span");
    name.className = "cmd-name";
    name.textContent = label;
    const cnt = document.createElement("span");
    cnt.className = "cmd-count";
    cnt.textContent = `${count} take${count === 1 ? "" : "s"}`;
    const addBtn = document.createElement("button");
    addBtn.className = "sm";
    addBtn.textContent = "+ Add take";
    addBtn.onclick = () => armTeach(label);
    const rmBtn = document.createElement("button");
    rmBtn.className = "sm";
    rmBtn.textContent = "Remove";
    rmBtn.onclick = async () => {
      if (session) await session.removeCommand(label);
      else stt.removeCommand(label);
      saveCommands();
      renderCommands();
    };
    li.append(name, cnt, addBtn, rmBtn);
    els.cmdList.append(li);
  }
}

function updateStatus() {
  if (teachingLabel) {
    els.statusLine.className = "status-line teaching";
    els.statusText.textContent = `Say “${teachingLabel}” clearly into your microphone now…`;
    return;
  }
  els.statusLine.className = "status-line";
  if (session) {
    const modeDesc =
      activeMode === "dictation"
        ? "Dictation active — pause briefly to transcribe."
        : activeMode === "both"
          ? "Hybrid active — short taught commands trigger actions. Longer speech becomes text."
          : "Commands mode active — say any taught command.";
    els.statusText.textContent = modeDesc;
  } else {
    els.statusText.textContent = "";
  }
}

// ---- Personal voice filter ---------------------------------------------------------------
// Keep enrollment separate from dictation and the saved command library.
function updateVoiceControls() {
  const locked = !stt || Boolean(session) || els.micBtn.disabled || voiceBusy;
  els.wordHints.disabled = els.applyHints.disabled = els.addSlang.disabled = locked;
  els.clearHints.disabled = locked || !hintsActive;
  for (const btn of choices) btn.disabled = switching || fileBusy || voiceBusy || !!session || (!!stt && els.micBtn.disabled);
  $("openFile").disabled = !stt || switching || fileBusy || voiceBusy || !!session;
  els.sampleBtn.disabled = $("openFile").disabled;
  document.querySelector(".meter").hidden = !(session || cancelRecording);
  const active = Boolean(stt?.hasSpeaker);
  const automatic = Boolean(stt?.autoSpeaker);
  const canRecord = navigator.mediaDevices?.getUserMedia && window.MediaRecorder && window.OfflineAudioContext;
  const manual = overlapOnly ? "Overlap only" : "Enrolled";
  els.voiceBadge.textContent = automatic ? "Automatic" : active ? manual : "Off";
  els.voiceBadge.classList.toggle("live", active || automatic);
  updateBackend();
  els.autoSpeaker.disabled = locked;
  els.autoSpeaker.checked = automatic;
  els.recordVoiceBtn.disabled = !cancelRecording && (locked || !canRecord);
  els.recordVoiceBtn.classList.toggle("danger", Boolean(cancelRecording));
  els.recordVoiceBtn.textContent = cancelRecording ? "Cancel recording" : "Record my voice · 8 s";
  els.chooseVoiceBtn.disabled = locked;
  els.clearVoiceBtn.disabled = locked || !active;
  els.overlapOnly.disabled = locked || !active;
  els.overlapOnly.checked = overlapOnly;
  if (session) els.voiceStatus.textContent = "Stop the microphone to change the voice filter.";
  else if (!canRecord && !automatic && !els.voiceStatus.textContent) {
    els.voiceStatus.textContent = "Recording is unavailable here. Choose a local WAV file instead.";
  }
}

async function recordVoice() {
  els.voiceStatus.textContent = "Waiting for microphone access…";
  site?.playing();
  preview?.stop();
  const stream = await navigator.mediaDevices.getUserMedia({
    audio: { channelCount: 1, echoCancellation: false, noiseSuppression: false, autoGainControl: false },
  });
  let timer, countdown;
  try {
    const recorder = new MediaRecorder(stream);
    const parts = [];
    return await new Promise((resolve, reject) => {
      let cancelled = false;
      const stop = () => { if (recorder.state !== "inactive") recorder.stop(); };
      recorder.ondataavailable = (e) => { if (e.data.size) parts.push(e.data); };
      recorder.onerror = (e) => reject(e.error || new Error("Recording failed"));
      recorder.onstop = () => resolve(cancelled ? null : new Blob(parts, { type: recorder.mimeType }));
      recorder.start();
      cancelRecording = () => {
        cancelled = true;
        stop();
        for (const track of stream.getTracks()) track.stop();
      };
      window.addEventListener("pagehide", cancelRecording, { once: true });
      els.brandDot.classList.add("recording");
      els.meterState.textContent = "VOICE SAMPLE";
      els.statusText.textContent = "Recording a personal voice sample…";
      updateVoiceControls();
      const end = performance.now() + 8000;
      const tick = () => {
        const left = Math.max(0, Math.ceil((end - performance.now()) / 1000));
        els.voiceStatus.textContent = `Speak naturally in a quiet room. ${left} s remaining.`;
      };
      tick();
      countdown = setInterval(tick, 1000);
      timer = setTimeout(stop, 8000);
    });
  } finally {
    clearInterval(countdown);
    clearTimeout(timer);
    for (const track of stream.getTracks()) track.stop();
    window.removeEventListener("pagehide", cancelRecording);
    cancelRecording = null;
    els.brandDot.classList.remove("recording");
    els.meterState.textContent = "MIC IDLE";
    updateVoiceControls();
  }
}

async function enrollVoice(file) {
  if (!stt || session || voiceBusy || els.micBtn.disabled) return;
  voiceBusy = true;
  els.micBtn.disabled = els.sampleBtn.disabled = els.teachBtn.disabled = els.fileInput.disabled = true;
  updateVoiceControls();
  try {
    const sample = file || await recordVoice();
    if (!sample) {
      els.voiceStatus.textContent = "Recording cancelled. The filter is unchanged.";
      return;
    }
    els.voiceStatus.textContent = "Preparing voice profile…";
    const bytes = await sample.arrayBuffer();
    // WAV goes directly to the SDK. Decode the browser's recorder format locally.
    const audio = file ? bytes : await new OfflineAudioContext(1, 16000, 16000).decodeAudioData(bytes);
    stt.enrollSpeaker(audio);
    overlapOnly = false;
    els.voiceStatus.textContent = "Filter on. Start the microphone or transcribe a file.";
  } catch (err) {
    els.voiceStatus.textContent = `Couldn't set up the voice filter. ${err.message}`;
  } finally {
    voiceBusy = false;
    els.micBtn.disabled = els.sampleBtn.disabled = els.teachBtn.disabled = els.fileInput.disabled = false;
    updateVoiceControls();
    updateStatus();
  }
}

els.autoSpeaker.onchange = () => {
  if (els.autoSpeaker.disabled) return;
  try {
    stt.setAutoSpeaker(els.autoSpeaker.checked);
    overlapOnly = false;
    els.voiceStatus.textContent = stt.autoSpeaker
      ? "Automatic selection is on for dictation. Start the microphone or choose a file."
      : "Filter off. All speakers are included.";
  } catch (err) {
    els.voiceStatus.textContent = `Couldn't change automatic selection. ${err.message}`;
  }
  updateVoiceControls();
};
els.recordVoiceBtn.onclick = () => cancelRecording ? cancelRecording() : enrollVoice();
els.chooseVoiceBtn.onclick = () => els.voiceFileInput.click();
els.voiceFileInput.onchange = () => {
  const file = els.voiceFileInput.files?.[0];
  els.voiceFileInput.value = "";
  if (file) enrollVoice(file);
};
els.clearVoiceBtn.onclick = () => {
  if (!stt || session || voiceBusy || els.micBtn.disabled) return;
  stt.clearSpeaker();
  overlapOnly = false;
  els.voiceStatus.textContent = "Profile cleared. All speakers are included.";
  updateVoiceControls();
};
els.overlapOnly.onchange = () => {
  if (els.overlapOnly.disabled) return;
  try {
    stt.setOverlapOnly(els.overlapOnly.checked);
    overlapOnly = els.overlapOnly.checked;
    els.voiceStatus.textContent = "";
  } catch (err) {
    els.voiceStatus.textContent = `Couldn't change the voice filter. ${err.message}`;
  }
  updateVoiceControls();
};

// ---- Mode & Controls ----------------------------------------------------------------------
async function selectMode(mode) {
  activeMode = mode;
  $("commands").hidden = mode === "dictation";
  els.dropPanel.dataset.mode = mode;
  for (const button of document.querySelectorAll(".seg button")) {
    button.setAttribute("aria-pressed", String(button.id === ({dictation: "modeDictationBtn", commands: "modeCommandsBtn", both: "modeBothBtn"})[mode]));
  }
  els.modeDictationBtn.classList.toggle("active", mode === "dictation");
  els.modeBothBtn.classList.toggle("active", mode === "both");
  els.modeCommandsBtn.classList.toggle("active", mode === "commands");
  if (!stt) return;
  const next = session ? await session.configure({ mode }) : stt.configure({ mode });
  els.hangSlider.value = Math.round(next.hangMs);
  els.hangVal.textContent = `${Math.round(next.hangMs)} ms`;
  updateStatus();
}

async function applySliders() {
  if (!stt) return;
  const hangMs = Number(els.hangSlider.value);
  const onsetDb = Number(els.onsetSlider.value);
  const t = Number(els.strictSlider.value) / 100;
  const maxDistance = +(3.8 + t * 1.8).toFixed(2);
  const maxRatio = +(0.85 + t * 0.13).toFixed(2);

  els.hangVal.textContent = `${hangMs} ms`;
  els.onsetVal.textContent = `+${onsetDb} dB`;
  els.strictVal.textContent = maxDistance.toFixed(2);

  const patch = { hangMs, onsetDb, maxDistance, maxRatio };
  if (session) await session.configure(patch);
  else stt.configure(patch);
}

// ---- Live Microphone Session (`stt.listen()`) ---------------------------------------------
async function startMic() {
  if (voiceBusy || els.micBtn.disabled) return;
  els.micBtn.disabled = true;
  site?.playing();
  preview?.stop();
  updateVoiceControls();
  try {
    session = await stt.listen({
      mode: activeMode,
      onPhrase: (p) => {
        appendTranscript(p.text, p.words, p.durationSeconds, p.tookMs || 0);
        log(`dictated ${p.durationSeconds.toFixed(1)}s in ${Math.round(p.tookMs || 0)}ms: "${p.text}"`);
      },
      onCommand: (e) => {
        if (e.label === null) {
          els.heardLabel.className = "heard-label muted";
          els.heardLabel.textContent = "Speech detected (no commands taught yet)";
          els.heardMeta.textContent = "Add a command phrase below.";
        } else if (e.accepted) {
          els.heardLabel.className = "heard-label";
          els.heardLabel.textContent = e.label;
          const ru = e.runnerUp ? ` · runner-up "${e.runnerUp}" (${e.runnerUpDistance.toFixed(2)})` : "";
          els.heardMeta.textContent = `accepted · distance ${e.distance.toFixed(2)}${ru}`;
          log(`command "${e.label}" accepted (d=${e.distance.toFixed(2)})`);
        } else {
          els.heardLabel.className = "heard-label muted";
          els.heardLabel.textContent = `Not sure (closest: ${e.label})`;
          els.heardMeta.textContent = `rejected · distance ${e.distance.toFixed(2)}`;
          log(`rejected weak match "${e.label}" (d=${e.distance.toFixed(2)})`);
        }
      },
      onTaught: (e) => {
        teachingLabel = null;
        saveCommands();
        renderCommands();
        updateStatus();
        els.heardLabel.className = "heard-label";
        els.heardLabel.textContent = `Taught “${e.label}”`;
        els.heardMeta.textContent = `${e.count} example${e.count === 1 ? "" : "s"} stored (${e.durationSeconds.toFixed(2)}s)`;
        log(`taught "${e.label}" (${e.count} total)`);
      },
      onIgnored: (e) => {
        log(`ignored audio (${Math.round(e.durationSeconds * 1000)} ms)`);
      },
      onLevel: ({ levelDb, floorDb, speaking }) => {
        pushMeterSample(levelDb, floorDb, speaking);
      },
      onError: (err) => log(`error: ${err.message}`),
    });

    if (teachingLabel) {
      await session.teachNext(teachingLabel);
    }

    els.brandDot.classList.add("recording");
    els.micBtn.querySelector("span").textContent = "Stop microphone";
    els.micBtn.className = "danger";
    log(
      `microphone open at ${session.sampleRate} Hz (${session.usingWorker ? "Web Worker" : "main thread"})`
    );
    updateStatus();
  } catch (err) {
    els.statusText.textContent = `Could not access microphone: ${err.message}`;
    log(`mic error: ${err.message}`);
  } finally {
    els.micBtn.disabled = false;
    updateVoiceControls();
  }
}

async function stopMic() {
  if (!session) return;
  els.micBtn.disabled = true;
  try {
    await session.stop();
  } finally {
    session = null;
    teachingLabel = null;
    els.brandDot.classList.remove("recording");
    els.micBtn.querySelector("span").textContent = "Start microphone";
    els.micBtn.className = "primary";
    els.micBtn.disabled = false;
    els.voiceStatus.textContent = "";
    updateVoiceControls();
    pushMeterSample(-90, -85, false);
    updateStatus();
    log("microphone stopped");
  }
}

async function armTeach(label) {
  const clean = label.trim().toLowerCase();
  if (!clean || !stt || voiceBusy || els.micBtn.disabled) return;
  teachingLabel = clean;
  updateStatus();
  if (!session) {
    await startMic();
  } else {
    await session.teachNext(clean);
  }
}

// ---- Sample Audio & File Transcription ----------------------------------------------------
async function playPcmPreview(samples, sampleRate) {
  try {
    const Ctx = window.AudioContext || window.webkitAudioContext;
    if (!Ctx) return;
    audioCtx ??= new Ctx();
    if (audioCtx.state === "suspended") await audioCtx.resume();
    const buf = audioCtx.createBuffer(1, samples.length, sampleRate);
    buf.copyToChannel(samples, 0);
    const src = audioCtx.createBufferSource();
    src.buffer = buf;
    src.connect(audioCtx.destination);
    if (voiceBusy || session) return;
    site?.playing();
    preview?.stop();
    preview = src;
    src.start();
  } catch {}
}

function applyHints(value) {
  if (els.applyHints.disabled) return;
  const hints = [...new Set(value.toLowerCase().split(/[,\s]+/).filter(Boolean))];
  try {
    stt.setWordHints(hints);
    currentHints = hints;
    hintsActive = hints.length > 0;
    $("hintCount").textContent = hints.length ? hints.length + " active" : "Off";
    els.wordHints.value = hints.join(", ");
    els.hintStatus.textContent = hintsActive
      ? `${hints.length} active. Reloading clears your hints.`
      : "No active hints.";
    updateVoiceControls();
  } catch (error) {
    els.hintStatus.textContent = "Hints unchanged. " + error.message;
  }
}
els.hintForm.onsubmit = event => {
  event.preventDefault();
  applyHints(els.wordHints.value);
};
els.clearHints.onclick = () => applyHints("");
els.addSlang.onclick = () => applyHints([els.wordHints.value, ...australianHints].join(", "));

// The lightweight asynchronous API has no speaker enrollment or word hints.
function updateBackend() {
  const filtering = stt?.hasSpeaker || stt?.autoSpeaker;
  els.fileBackend.classList.remove("live");
  els.preferGpu.disabled = !models[model].gpu || !stt || filtering || hintsActive || !navigator.gpu;
  if (hintsActive) {
    els.fileBackend.textContent = "CPU · word hints";
    return;
  }
  if (!navigator.gpu) els.fileBackend.textContent = "CPU · WebGPU unavailable";
  else if (filtering) els.fileBackend.textContent = "CPU · voice filter";
  else if (!els.preferGpu.checked) els.fileBackend.textContent = "CPU";
  else els.fileBackend.textContent = fileEngine ? "Loading…" : "Auto · CPU fallback";
  const current = fileEngine;
  current?.then(engine => {
    if (current === fileEngine && wantsGpu()) {
      const accelerated = engine?.backend === "webgpu";
      els.fileBackend.textContent = accelerated ? "WebGPU" : "CPU · fallback";
      els.fileBackend.classList.toggle("live", accelerated);
    }
  });
}

function wantsGpu() {
  return els.preferGpu.checked && !els.preferGpu.disabled;
}

els.preferGpu.onchange = () => {
  if (!wantsGpu()) {
    fileEngine?.then(engine => engine?.dispose());
    fileEngine = null;
  }
  updateBackend();
};

async function loadFileEngine() {
  try {
    const { createRecognizer } = await import("../pkg/webgpu.mjs");
    const file = models[model].gpu;
    const response = await fetch(new URL("../pkg/" + file, import.meta.url));
    if (!response.ok) throw Error("Missing " + file);
    return await createRecognizer(await response.arrayBuffer(), {
      onFallback: reason => {
        log("WAV recognition switched to CPU. " + reason);
        updateBackend();
      },
    });
  } catch (err) {
    log("Using CPU. Build the optional WebGPU files first. " + err.message);
    return null;
  }
}

// Which engine wrote the last WAV down, for the timings.
let fileRanOn = "cpu";
async function transcribeWav(bytes) {
  fileRanOn = "cpu";
  if (!wantsGpu()) return stt.transcribe(bytes);
  fileEngine ??= loadFileEngine();
  updateBackend();
  const job = fileEngine;
  const engine = await job;
  if (!wantsGpu() || !engine || fileEngine !== job) return stt.transcribe(bytes);
  const result = await engine.transcribeWav(bytes);
  fileRanOn = engine.backend === "webgpu" ? "webgpu" : "cpu";
  updateBackend();
  return result;
}

function updateFileStatus(result) {
  updateStatus();
  if (!result.text && (stt.hasSpeaker || stt.autoSpeaker)) {
    els.statusText.textContent = "No speech transcribed. Turn off the voice filter to try all speakers.";
  }
}

els.sampleBtn.onclick = async () => {
  if (voiceBusy || switching || session || fileBusy || !stt) return;
  setFileBusy(true);
  try {
    els.statusText.textContent = "Transcribing the sample…";
    const resp = await fetch(models[model].gpu ? "../tests/data/henry.wav" : "../tests/data/address.wav");
    if (!resp.ok) throw new Error("Sample HTTP " + resp.status);
    const wavBytes = new Uint8Array(await resp.arrayBuffer());
    const decoded = sdk.decodeWav(wavBytes);
    playPcmPreview(decoded.samples, decoded.sampleRate);

    const t0 = performance.now();
    const res = await transcribeWav(wavBytes);
    const tookMs = performance.now() - t0;
    appendTranscript(res.text, res.words, res.duration, tookMs, fileRanOn);
    log(`sample clip (${res.duration.toFixed(2)}s) transcribed in ${Math.round(tookMs)}ms: "${res.text}"`);
    updateFileStatus(res);
  } catch (err) {
    els.statusText.textContent = "Could not transcribe the sample. Please try again.";
    log(`sample error: ${err.message}`);
  } finally {
    setFileBusy(false);
  }
};

function setFileBusy(busy) {
  fileBusy = busy;
  els.micBtn.disabled = els.teachBtn.disabled = busy;
  updateVoiceControls();
}

async function handleAudioFile(file) {
  if (!file || !stt || voiceBusy || fileBusy || switching || session) return;
  setFileBusy(true);
  els.statusText.textContent = `Transcribing ${file.name}…`;
  try {
    fileRanOn = "cpu";
    const t0 = performance.now();
    const res = wantsGpu() && /\.wav$/i.test(file.name)
      ? await transcribeWav(new Uint8Array(await file.arrayBuffer()))
      : await stt.transcribeFile(file);
    const tookMs = performance.now() - t0;
    appendTranscript(res.text, res.words, res.duration, tookMs, fileRanOn);
    log(`file "${file.name}" (${res.duration.toFixed(2)}s) transcribed in ${Math.round(tookMs)}ms`);
    updateFileStatus(res);
  } catch (err) {
    els.statusText.textContent = `Could not transcribe ${file.name}: ${err.message}`;
    log(`file error: ${err.message}`);
  } finally {
    setFileBusy(false);
  }
}

els.fileInput.onchange = () => {
  if (els.fileInput.files?.[0]) handleAudioFile(els.fileInput.files[0]);
  els.fileInput.value = "";
};

els.dropPanel.addEventListener("dragover", (e) => {
  e.preventDefault();
  els.dropPanel.classList.add("drag-over");
});
els.dropPanel.addEventListener("dragleave", () => els.dropPanel.classList.remove("drag-over"));
els.dropPanel.addEventListener("drop", (e) => {
  e.preventDefault();
  els.dropPanel.classList.remove("drag-over");
  const file = e.dataTransfer?.files?.[0];
  if (file) handleAudioFile(file);
});

// ---- Buttons & Events ---------------------------------------------------------------------
els.micBtn.onclick = () => (session ? stopMic() : startMic());
els.modeDictationBtn.onclick = () => selectMode("dictation");
els.modeBothBtn.onclick = () => selectMode("both");
els.modeCommandsBtn.onclick = () => selectMode("commands");

$("openFile").onclick = () => els.fileInput.click();
$("options").onclick = () => {
  $("preferences").hidden = !$("preferences").hidden;
  $("options").setAttribute("aria-expanded", String(!$("preferences").hidden));
};

function updateTranscript() {
  const text = els.transcript.textContent.trim();
  const n = text ? text.split(/\s+/).length : 0;
  $("wordCount").textContent = n + (n === 1 ? " word" : " words");
  els.copyBtn.disabled = els.clearBtn.disabled = els.downloadTxtBtn.disabled = !text;
  els.wordChips.parentElement.hidden = !els.wordChips.childElementCount;
  if (!text) els.speedStat.textContent = "";
}
new MutationObserver(updateTranscript).observe(els.transcript, { childList: true });
els.copyBtn.onclick = async () => {
  try {
    await navigator.clipboard.writeText(els.transcript.textContent);
    els.copyBtn.classList.add("copied");
    setTimeout(() => els.copyBtn.classList.remove("copied"), 1600);
  } catch {
    els.statusText.textContent = "Copy unavailable. Select the transcript and copy it manually.";
  }
};
els.clearBtn.onclick = () => {
  els.transcript.textContent = "";
  els.wordChips.textContent = "";
};
els.downloadTxtBtn.onclick = () => {
  const blob = new Blob([els.transcript.textContent], { type: "text/plain;charset=utf-8" });
  const a = document.createElement("a");
  a.href = URL.createObjectURL(blob);
  a.download = "transcript.txt";
  a.click();
  URL.revokeObjectURL(a.href);
};

els.teachForm.onsubmit = (e) => {
  e.preventDefault();
  armTeach(els.teachInput.value);
  els.teachInput.value = "";
};

els.exportCmdsBtn.onclick = () => {
  if (!stt) return;
  const bytes = stt.exportCommands();
  const blob = new Blob([bytes], { type: "application/octet-stream" });
  const a = document.createElement("a");
  a.href = URL.createObjectURL(blob);
  a.download = "commands.sttcmds";
  a.click();
  URL.revokeObjectURL(a.href);
};

els.importCmdsInput.onchange = async () => {
  const f = els.importCmdsInput.files?.[0];
  els.importCmdsInput.value = "";
  if (!f || !stt) return;
  const bytes = new Uint8Array(await f.arrayBuffer());
  const ok = session ? await session.importCommands(bytes) : stt.importCommands(bytes);
  if (ok) {
    saveCommands();
    renderCommands();
    log(`imported ${stt.labels().length} command(s) from ${f.name}`);
  } else {
    log(`failed to import ${f.name}: invalid or incompatible command file`);
  }
};

els.forgetCmdsBtn.onclick = async () => {
  if (!stt) return;
  if (session) await session.clearCommands();
  else stt.clearCommands();
  saveCommands();
  renderCommands();
  log("cleared all taught commands");
};

els.hangSlider.oninput = applySliders;
els.onsetSlider.oninput = applySliders;
els.strictSlider.oninput = applySliders;
els.resetCfgBtn.onclick = async () => {
  els.hangSlider.value = activeMode === "commands" ? 350 : 600;
  els.onsetSlider.value = 15;
  els.strictSlider.value = 45;
  await applySliders();
};

// The accuracy reference stays separate from the recogniser.
{
  const reference = $("reference"), result = $("accuracyResult");
  const resetScore = () => { result.textContent = ""; };
  reference.addEventListener("input", resetScore);
  new MutationObserver(resetScore).observe(els.transcript, { childList: true, characterData: true, subtree: true });
  $("clearReference").onclick = () => {
    reference.value = "";
    resetScore();
  };
  $("checkWords").onclick = async () => {
    try {
      const { words, distance, hesitationScores, slangTerms, termScores } = await import("../src/word_score.mjs");
      const ref = words(reference.value), hyp = words(els.transcript.textContent);
      if (!ref.length) {
        result.textContent = "Enter the words from your recording first.";
        return;
      }
      if (!hyp.length) {
        result.textContent = "Transcribe a recording first.";
        return;
      }
      if (ref.length * hyp.length > 4_000_000) {
        result.textContent = "Choose a shorter excerpt to compare. Try about 10 minutes at a time.";
        return;
      }
      const errors = distance(ref, hyp);
      const matched = (label, score) => label + " · " + score.correct + " of " + score.expected
        + " matched, " + (score.predicted - score.correct) + " unmatched predictions";
      result.textContent = [
        (100 * errors / ref.length).toFixed(2) + "% word error rate · " + errors
          + (errors === 1 ? " error in " : " errors in ") + ref.length + (ref.length === 1 ? " word" : " words"),
        matched("Fillers", hesitationScores(ref, hyp)),
        matched("Slang (24-word list)", termScores(ref, hyp, word => slangTerms.has(word))),
      ].join("\n");
    } catch {
      result.textContent = "Couldn't load the local scoring module. Check that the whole Studio was extracted.";
    }
  };
}

// ---- Boot `stt.wasm` ----------------------------------------------------------------------
drawMeter();
site?.onQuiet(() => {
  if (session) stopMic();
  cancelRecording?.();
  try { preview?.stop(); } catch {}
  preview = null;
});
function showModel(key) {
  for (const btn of choices) btn.setAttribute("aria-pressed", String(btn.dataset.choice === key));
  $("compute").hidden = !models[key].gpu;
  $("state").parentElement.title = models[key].name;
}

async function loadModel(key) {
  if (switching || fileBusy || voiceBusy || session || (stt && key === model)) return;
  const { name, file } = models[key];
  switching = true;
  els.dropPanel.setAttribute("aria-busy", "true");
  els.micBtn.disabled = els.teachBtn.disabled = true;
  $("commands").inert = true;
  $("preferences").inert = true;
  updateVoiceControls();
  showModel(key);
  els.perfBadge.textContent = `Loading ${name}…`;
  els.statusText.textContent = "";
  const t0 = performance.now();
  let next;
  try {
    const engine = await init(new URL("../pkg/" + file, import.meta.url));
    next = new engine.STT();
    next.warmup();
    next.configure({ mode: activeMode });
    if (stt) {
      next.importCommands(stt.exportCommands());
      if (stt.autoSpeaker) next.setAutoSpeaker(true);
      else if (stt.hasSpeaker) next.importSpeaker(stt.exportSpeaker());
      if (currentHints.length) next.setWordHints(currentHints);
    }
    const former = stt;
    stt = next;
    sdk = engine;
    model = key;
    former?.free();
    fileEngine?.then(engine => engine?.dispose());
    fileEngine = null;
    els.preferGpu.checked = false;
    if (!former) restoreCommands();
    renderCommands();
    await applySliders();
    const totalMs = performance.now() - t0;
    site?.loaded({ key, module: sdk.module, file, totalMs, memory: sdk.exports.memory.buffer.byteLength });
    els.perfBadge.textContent = name + " ready";
    log(`${file} loaded and warmed up in ${Math.round(totalMs)} ms`);
    updateStatus();
    const url = new URL(location.href);
    if (former || url.searchParams.has("model")) {
      url.searchParams.set("model", key);
      history.replaceState(null, "", url);
    }
  } catch (err) {
    if (next && next !== stt) next.free();
    showModel(model);
    els.perfBadge.textContent = stt ? models[model].name + " ready" : "Load Failed";
    els.statusText.textContent = `Couldn’t load ${name}. ` + (stt ? `Still using ${models[model].name}.` : "Try another model or reload.");
    if (!stt) site?.failed();
    log(`Could not load ${file}: ${err.message}`);
  } finally {
    switching = false;
    els.dropPanel.removeAttribute("aria-busy");
    $("commands").inert = $("preferences").inert = !stt;
    els.micBtn.disabled = els.teachBtn.disabled = !stt;
    updateVoiceControls();
  }
}
for (const btn of choices) btn.onclick = () => loadModel(btn.dataset.choice);
loadModel(model);
