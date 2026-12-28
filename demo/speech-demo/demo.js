// "Hear your words in another voice": record, review, and listen. Both sites mount this.
import { LIMIT_SECONDS, canSpeak, createSession, isBusy, isEdited, isListening } from "./session.js";
import { compareWords, hasWords, plainSpeech } from "./text.js";
import { encodeWav, openAudio, checkClip } from "./audio.js";
import { Measurements } from "./measure.js";
import { devicePanel, pageTransfers } from "./panel.js";
import { Recorder } from "./recorder.js";
import { Engine } from "./engines.js";
import { Player } from "./player.js";
import { Talker } from "./talker.js";
import { Problem } from "./problem.js";
import { VOICES } from "./voices.js";
import { demo as markup } from "./markup.js";

const voices = new Map(VOICES.map((v) => [v.id, v]));
const here = (path) => new URL(path, import.meta.url).href;
const clock = (s) => `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, "0")}`;

// What to say when something goes wrong, and what the visitor can do about it.
const HELP = {
  denied: ["The microphone is blocked for this page. Allow it in your browser’s site settings, then record again. You can also use a file or the sample.", "record", "sample"],
  "no-device": ["No microphone was found. Connect one and record again, or use a file or the sample.", "record", "sample"],
  "device-busy": ["The microphone couldn’t start. Another app may be using it. Close that app, then record again.", "record", "sample"],
  insecure: ["Browsers only allow the microphone on a secure (https) page. You can still choose a file or try the sample.", "choose", "sample"],
  unsupported: ["This browser can’t record here. You can still choose a file or try the sample.", "choose", "sample"],
  silence: ["That was silent. Check that the right microphone is selected and isn’t muted, then try again.", "record", "sample"],
  "too-short": ["That was too short to hear a word. Try again and say a whole sentence.", "record", "sample"],
  "too-long": ["That file is longer than 30 seconds, which is the limit for this demo. Choose a shorter one, or use the STT studio for long recordings.", "choose", "sample"],
  "too-big": ["That file is too large for this demo. Choose a recording of up to 30 seconds.", "choose", "sample"],
  "bad-file": ["This browser couldn’t read that file as audio. Try a WAV, MP3 or M4A file.", "choose", "sample"],
  "no-words": ["STT didn’t find any English words in that. Record again, or type the words yourself.", "record", "sample"],
  "no-speech": ["There’s nothing there the voice can say. Use English words, then try again."],
  download: ["The download didn’t finish. Check your connection and try again.", "retry"],
  offline: ["You’re offline, and this part hasn’t been downloaded yet. Connect, then try again.", "retry"],
  memory: ["This device ran out of memory. Close some other tabs, then try again.", "retry"],
  engine: ["The speech engine stopped. Try again, and it’ll start afresh.", "retry"],
  playback: ["This browser couldn’t play the audio. You can still download it."],
};
const ACTIONS = { record: "Record again", choose: "Choose audio", sample: "Try sample", retry: "Try again" };

/**
 * `engines` gives the files for { stt, tts }: { sdk, wasm: { url, bytes }, model, gpu }, or functions
 * that return them. `defaultVoice()` is the voice chosen elsewhere on the page, if there is one.
 * `onSound()` runs before the demo plays or records, so the page can stop its own sound first.
 */
export function mount(root, { engines, sizes, defaultVoice = () => "", onSound = () => {} }) {
  if (!root.querySelector(".sd-steps")) root.innerHTML = markup({ people: here("people/") });
  const el = Object.fromEntries(Array.from(root.querySelectorAll("[data-sd]"), (e) => [e.dataset.sd, e]));
  const radios = Array.from(root.querySelectorAll('input[name="sd-voice"]'));

  const pickDefault = () => (voices.has(defaultVoice()) ? defaultVoice() : "ryan");
  const session = createSession(pickDefault());
  const measure = new Measurements();
  const talker = new Talker(el.person, (who) => here(`people/${who}.webp`));
  const engine = (name) => new Engine(name, engines[name], { measure, onState: (state) => session.send("engine", { engine: name, ...state }) });
  const stt = engine("stt");
  const tts = engine("tts");
  const player = new Player((kind) => (kind ? session.send("playing", { kind }) : session.send("ended")));
  let recorder = null;
  let picked = false; // the visitor chose a voice here
  let retry = null; // what "Try again" does

  // ---------------------------------------------------------------- jobs

  // Every action gets a number. An answer to an older one is dropped.
  const begin = (activity) => {
    recorder?.cancel();
    recorder = null;
    player.stop();
    talker.stop();
    onSound();
    return session.send("begin", { activity }).job;
  };
  const current = (job) => session.state.job === job;
  const fail = (job, step, error, again) => {
    const problem = Problem.from(error);
    if (problem.code === "superseded" || !current(job)) return;
    if (problem.detail) console.warn(`Speech-to-speech demo: ${problem.message}`);
    retry = again;
    session.send("fail", { job, problem: { step, code: problem.code } });
  };
  // Both engines start with the first press, while the visitor is still talking.
  let pictures = null;
  const wake = () => {
    stt.load().catch(() => {});
    // Everyone's picture comes along once the voices are here, so any of them works offline.
    tts.load().then(() => {
      pictures ??= VOICES.map((v) => Object.assign(new Image(), { src: here(`people/${v.id}.webp`) }));
    }).catch(() => {});
  };

  async function hear(job, clip) {
    if (!current(job)) return;
    const url = URL.createObjectURL(new Blob([encodeWav(clip.samples, clip.sampleRate)], { type: "audio/wav" }));
    session.send("clip", { job, clip: { ...clip, url } });
    await transcribe(job);
  }

  async function transcribe(job) {
    const { samples, sampleRate } = session.state.clip;
    try {
      const result = await stt.run("transcribe", { samples, sampleRate });
      session.send("heard", { job, result: { text: result.text, words: result.words } });
    } catch (error) {
      fail(job, 2, error, () => transcribe(session.send("retry").job));
    }
  }

  function record() {
    const job = begin("asking");
    wake();
    el.elapsed.textContent = "0:00";
    el.level.style.scale = "0 1";
    recorder = new Recorder({
      limitSeconds: LIMIT_SECONDS,
      onStart: () => session.send("recording", { job }),
      onLevel(seconds, level) {
        el.elapsed.textContent = clock(seconds);
        // From -60 dB to full scale
        el.level.style.scale = `${Math.max(0, Math.min(1, 1 + Math.log10(level + 1e-6) / 3)).toFixed(3)} 1`;
      },
      onEnd(error, clip) {
        recorder = null;
        try {
          if (error) throw error;
          hear(job, checkClip(clip, LIMIT_SECONDS));
        } catch (problem) {
          fail(job, 1, problem);
        }
      },
    });
    recorder.start();
  }

  async function open(source) {
    const job = begin("opening");
    wake();
    try {
      const file = await source();
      const clip = await openAudio(file, { limitSeconds: LIMIT_SECONDS, decodeWav: (bytes) => stt.run("decode", { bytes }) });
      await hear(job, clip);
    } catch (error) {
      fail(job, 1, error, () => open(source));
    }
  }
  let sampleFile = null;
  async function sample() {
    if (sampleFile) return sampleFile;
    let response;
    try {
      response = await fetch(here("sample.wav"));
    } catch (error) {
      throw new Problem(navigator.onLine === false ? "offline" : "download", error.message);
    }
    if (!response.ok) throw new Problem("download", `sample.wav ${response.status}`);
    // Kept as plain bytes. Some browsers can't read a blob again once they are offline.
    const bytes = await response.arrayBuffer();
    return (sampleFile = { size: bytes.byteLength, arrayBuffer: async () => bytes });
  }

  async function speak() {
    if (!canSpeak(session.state)) return;
    const pressed = performance.now();
    const job = begin("synthesising");
    player.unlock();
    talker.prepare();
    const { voice } = session.state;
    // Exactly these words go to the voice, and the round trip compares against them.
    const input = plainSpeech(session.state.text);
    try {
      const made = await tts.run("speak", { text: input, settings: voices.get(voice).settings });
      if (!current(job)) return;
      const url = URL.createObjectURL(new Blob([made.wav], { type: "audio/wav" }));
      session.send("spoken", { job, speech: { input, voice, url, samples: made.samples, sampleRate: made.sampleRate, seconds: made.seconds, mouth: made.mouth } });
      const ready = await player.ready(url);
      if (ready === "ready") measure.playable(performance.now() - pressed);
      if (ready !== "stopped" && session.state.speech?.url === url) await play("generated");
    } catch (error) {
      fail(job, 3, error, speak);
    }
  }

  async function play(kind) {
    const { clip, speech } = session.state;
    const source = kind === "original" ? clip : speech;
    if (!source) return;
    talker.stop();
    onSound();
    if (kind === "generated") await talker.prepare();
    const result = await player.play(kind, source.url);
    if (result === "blocked") session.send("blocked");
    if (result === "failed") session.send("fail", { job: session.state.job, problem: { step: kind === "original" ? 2 : 3, code: "playback" } });
    if (result === "playing" && kind === "generated") talker.play(speech.mouth, () => (player.kind === "generated" ? player.time : -1));
  }
  const toggle = (kind) => (session.state.playing === kind ? player.stop() : play(kind));

  async function check() {
    const { speech } = session.state;
    if (!speech || isBusy(session.state)) return;
    const job = begin("checking");
    try {
      // The samples from voice.speak() go straight to STT, at their own rate.
      const result = await stt.run("transcribe", { samples: speech.samples, sampleRate: speech.sampleRate });
      session.send("checked", { job, check: { text: result.text, ...compareWords(speech.input, result.text) } });
    } catch (error) {
      fail(job, 3, error, check);
    }
  }

  function clear() {
    recorder?.cancel();
    recorder = null;
    player.stop();
    talker.rest();
    retry = null;
    el.file.value = "";
    el.text.value = "";
    session.send("clear");
  }

  // ---------------------------------------------------------------- controls

  const press = {
    record: () => (isListening(session.state) ? (session.state.activity === "asking" ? stopAsking() : recorder?.stop()) : record()),
    choose: () => el.file.click(),
    sample: () => open(sample),
    playOriginal: () => toggle("original"),
    restore: () => {
      session.send("restore");
      el.text.focus();
    },
    speak,
    stop: () => {
      if (["synthesising", "checking", "transcribing", "opening"].includes(session.state.activity)) session.send("cancel");
      player.stop();
    },
    replay: () => play("generated"),
    download() {
      const { speech } = session.state;
      if (speech) Object.assign(document.createElement("a"), { href: speech.url, download: `tts-${speech.voice}.wav` }).click();
    },
    hearOriginal: () => toggle("original"),
    hearGenerated: () => toggle("generated"),
    check,
    uncheck: () => {
      session.send("uncheck");
      el.check.focus();
    },
    clear,
  };
  function stopAsking() {
    recorder?.cancel();
    recorder = null;
    session.send("cancel");
  }
  // A button that switches off while it has the focus keeps it until the visitor moves on, so
  // nobody using a keyboard or a screen reader loses their place.
  const isOff = (button) => button.disabled || button.getAttribute("aria-disabled") === "true";
  const off = (button, yes) => {
    const held = yes && document.activeElement === button;
    button.disabled = yes && !held;
    if (held) button.setAttribute("aria-disabled", "true");
    else button.removeAttribute("aria-disabled");
  };
  root.addEventListener("focusout", ({ target }) => {
    if (target.getAttribute("aria-disabled") !== "true") return;
    target.removeAttribute("aria-disabled");
    target.disabled = true;
  });
  for (const [name, action] of Object.entries(press)) el[name].addEventListener("click", () => { if (!isOff(el[name])) action(); });
  el.file.addEventListener("change", () => {
    const file = el.file.files[0];
    el.file.value = "";
    if (file) open(async () => file);
  });
  el.text.addEventListener("input", () => session.send("edit", { text: el.text.value }));
  el.text.addEventListener("keydown", (event) => {
    if (event.key === "Enter" && (event.ctrlKey || event.metaKey)) speak();
  });
  for (const radio of radios) {
    radio.addEventListener("change", () => {
      picked = true;
      session.send("voice", { voice: radio.value });
    });
  }
  // Safari stops showing the focus on a radio button that was reached with the arrow keys.
  root.addEventListener("keydown", () => root.classList.add("sd-keys"));
  root.addEventListener("pointerdown", () => root.classList.remove("sd-keys"));
  root.addEventListener("click", (event) => {
    const action = event.target.closest("[data-sd-action]")?.dataset.sdAction;
    if (!action) return;
    // The button that was pressed disappears with its message.
    const { step } = session.state.problem || {};
    (action === "retry" ? { 2: el.playOriginal, 3: el.speak }[step] || el.sample : el[action]).focus();
    if (action === "retry") retry?.();
    else press[action]();
  });
  // Leaving the page switches the microphone off, even if the browser keeps the page to come back to.
  addEventListener("pagehide", () => {
    if (isListening(session.state)) stopAsking();
    player.stop();
  });

  // ---------------------------------------------------------------- drawing

  const text = (name, value) => { if (el[name].textContent !== value) el[name].textContent = value; };
  const engineState = ({ status, progress }) => ({
    loading: progress === null ? "getting ready…" : `downloading, ${Math.round(progress * 100)}%`, ready: "ready", error: "didn’t load",
  })[status] || "";

  function drawProblem(problem) {
    for (const n of [1, 2, 3]) {
      const box = el[`problem${n}`];
      const mine = problem?.step === n ? HELP[problem.code] || HELP.engine : null;
      const key = mine ? `${problem.code}` : "";
      if (box.dataset.shown === key) continue;
      box.dataset.shown = key;
      if (!mine) {
        box.replaceChildren();
        continue;
      }
      const [message, ...actions] = mine;
      const p = document.createElement("p");
      p.textContent = message;
      const row = document.createElement("div");
      row.className = "sd-row";
      for (const action of actions) {
        const button = Object.assign(document.createElement("button"), { type: "button", textContent: ACTIONS[action] });
        button.dataset.sdAction = action;
        row.append(button);
      }
      box.replaceChildren(p, ...(actions.length ? [row] : []));
    }
  }

  let chips = [];
  let marked = -1;
  function drawWords(heard) {
    marked = -1;
    chips = (heard?.words || []).map((w) => {
      const li = document.createElement("li");
      const word = document.createElement("b");
      word.textContent = w.word;
      const at = document.createElement("small");
      at.textContent = w.start.toFixed(2);
      li.title = `STT was ${Math.round(w.confidence * 100)}% sure`;
      li.append(word, " ", at);
      return li;
    });
    el.words.replaceChildren(...chips);
  }
  // Follows the original recording only. The times say nothing about the new voice.
  function followWords() {
    const { heard, playing } = session.state;
    const t = playing === "original" ? player.time : -1;
    let at = -1;
    if (t >= 0) heard?.words.forEach((w, i) => { if (t >= w.start - 0.02) at = i; });
    if (at !== marked) {
      chips[marked]?.classList.remove("now");
      chips[at]?.classList.add("now");
      marked = at;
    }
    if (playing === "original") requestAnimationFrame(followWords);
  }

  function drawCheck(result, name) {
    if (!result) return el.checkResult.replaceChildren();
    const line = document.createElement("p");
    line.className = "sd-diff";
    for (const s of result.steps) {
      const add = (tag, word, label) => {
        const node = document.createElement(tag);
        if (label) node.append(Object.assign(document.createElement("span"), { className: "sd-sr", textContent: `${label} ` }));
        node.append(word);
        line.append(node, " ");
      };
      if (s.type === "same") line.append(`${s.word} `);
      if (s.type === "changed" || s.type === "missing") add("del", s.from || s.word, s.type === "changed" ? "Spoken:" : "Not heard:");
      if (s.type === "changed" || s.type === "extra") add("ins", s.to || s.word, s.type === "changed" ? "heard as:" : "Also heard:");
    }
    const sum = document.createElement("p");
    sum.textContent = !result.text ? `STT didn’t hear any words in ${name}’s audio.`
      : result.different ? `${result.same} of ${result.words} words came back the same. Crossed-out words were given to ${name}, and underlined words are what STT heard instead.`
        : `All ${result.words} words came back the same.`;
    el.checkResult.replaceChildren(sum, line);
  }

  const DOING = {
    asking: "Waiting for your microphone…", recording: "Recording…", opening: "Opening the audio…", transcribing: "Writing down the words…",
    synthesising: "Making the speech…", checking: "Listening to the result…",
  };

  function draw(s, before) {
    const { stt: hearing, tts: speaking } = s.engines;
    const { name, about } = voices.get(s.voice);
    const listening = isListening(s);
    root.dataset.activity = s.activity;
    root.dataset.playing = s.playing;

    // 1
    text("record", s.activity === "recording" ? "Stop" : s.activity === "asking" ? "Cancel" : "Record");
    el.record.classList.toggle("sd-recording", listening);
    off(el.sample, listening);
    off(el.choose, listening);
    el.meter.hidden = !listening;
    text("state1", ["asking", "opening"].includes(s.activity) ? DOING[s.activity] : "");

    // 2
    const loadingToHear = s.activity === "transcribing" || s.activity === "opening";
    text("state2", loadingToHear && hearing.status === "loading" ? `STT is ${engineState(hearing)}`
      : s.activity === "transcribing" ? DOING.transcribing : hearing.status !== "idle" ? `STT ${engineState(hearing)}` : "");
    el.original.hidden = !s.clip;
    text("playOriginal", s.playing === "original" ? "Stop" : "Play your recording");
    if (s.heard !== before?.heard) drawWords(s.heard);
    if (el.text.value !== s.text) el.text.value = s.text;
    el.text.readOnly = s.activity === "transcribing";
    const edited = isEdited(s);
    el.edited.hidden = !edited;
    el.restore.hidden = !edited;
    text("editNote", edited ? "The times above belong to your recording. They don’t apply to your changes." : "");

    // 3
    const ready = canSpeak(s);
    const loadingToSpeak = s.activity === "synthesising" && speaking.status === "loading";
    text("state3", loadingToSpeak ? `TTS is ${engineState(speaking)}` : s.activity === "synthesising" ? DOING.synthesising
      : s.blocked ? "Your browser is waiting for you to press Play." : speaking.status !== "idle" ? `TTS ${engineState(speaking)}` : "");
    talker.show(s.voice);
    text("name", name);
    text("about", about);
    for (const radio of radios) radio.checked = radio.value === s.voice;
    text("speak", `Speak as ${name}`);
    off(el.speak, !ready);
    off(el.stop, !s.playing && !["synthesising", "transcribing", "opening", "checking"].includes(s.activity));
    text("replay", s.blocked ? "Play" : "Replay");
    el.replay.classList.toggle("sd-primary", s.blocked);
    off(el.replay, !s.speech || listening);
    off(el.download, !s.speech);
    el.compare.hidden = !(s.speech && s.clip);
    text("hearGenerated", name);
    el.hearOriginal.setAttribute("aria-pressed", String(s.playing === "original"));
    el.hearGenerated.setAttribute("aria-pressed", String(s.playing === "generated"));

    // The round trip
    el.checkBox.hidden = !s.speech;
    text("checkName", name);
    text("check", s.activity === "checking" ? "Listening…" : "Check with STT");
    off(el.check, isBusy(s));
    el.uncheck.hidden = !s.check;
    if (s.check !== before?.check) drawCheck(s.check, name);

    off(el.clear, !s.clip && !s.text && !s.speech && !s.problem && !isBusy(s));
    drawProblem(s.problem);
    text("status", announcement(s, before, name));
    if (s.playing === "original" && before?.playing !== "original") requestAnimationFrame(followWords);

    // Old recordings are released as soon as nothing shows them.
    for (const kind of ["clip", "speech"]) {
      const old = before?.[kind]?.url;
      if (old && old !== s[kind]?.url) {
        player.forget(old);
        URL.revokeObjectURL(old);
      }
    }
  }

  // One short sentence for each change that matters, for screen readers and at the foot of the demo.
  function announcement(s, before, name) {
    if (DOING[s.activity]) return DOING[s.activity];
    if (s.problem) return "";
    if (s.playing) return s.playing === "original" ? "Playing your recording." : `${name} is speaking.`;
    if (s.check && s.check !== before?.check) return "The round trip is done.";
    if (s.speech) return s.blocked ? "The speech is ready. Press Play to hear it." : `The speech is ready, ${s.speech.seconds.toFixed(1)} seconds long.`;
    if (s.heard?.text && hasWords(s.text)) return "STT is done. Check the words, then choose a voice.";
    return "";
  }

  session.watch(draw);
  draw(session.state, null);

  let list = null;
  el.panel.append(devicePanel({
    measure, engines: ["stt", "tts"], playable: true, sizes: () => (list ??= sizes().catch((error) => { list = null; throw error; })),
    transfers: () => [...pageTransfers(), ...stt.transfers, ...tts.transfers],
  }));

  return {
    /** The studio on the same page chose another voice. It counts until the visitor picks one here. */
    voiceChanged() {
      if (!picked && !session.state.speech && !isBusy(session.state)) session.send("voice", { voice: pickDefault() });
    },
    /** Something else on the page is about to make a sound. */
    quiet() {
      player.stop();
      if (isListening(session.state)) stopAsking();
    },
    dispose() {
      clear();
      stt.dispose();
      tts.dispose();
    },
  };
}
