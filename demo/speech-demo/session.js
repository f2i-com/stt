// The demo's state and every way it can change. There is no page or engine in here, so the
// rules can be tested on their own.
import { hasWords } from "./text.js";

export const LIMIT_SECONDS = 30;

const engine = () => ({ status: "idle", progress: null, problem: "" }); // idle, loading, ready, error

export const initialState = (voice = "ryan") => ({
  engines: { stt: engine(), tts: engine() },
  activity: "idle", // idle, asking, recording, opening, transcribing, synthesising, checking
  job: 0, // Only the newest job may change anything. Each new action raises it.
  playing: "", // "original", "generated" or nothing, so the two can never sound together
  clip: null, // the audio that was recorded or chosen
  heard: null, // what STT wrote, with its word timings, never edited
  text: "", // the words to speak
  voice,
  speech: null, // generated audio, with the text and voice it was made from
  blocked: false, // the browser wants a click before it will play sound
  check: null, // the round trip
  problem: null, // { step, code, detail }
});

const forgetSpeech = (s) => ({
  ...s,
  speech: null,
  check: null,
  blocked: false,
  playing: s.playing === "generated" ? "" : s.playing,
  // Speech being made from the old words or voice no longer counts.
  ...(["synthesising", "checking"].includes(s.activity) ? { activity: "idle", job: s.job + 1 } : {}),
});

const rules = {
  engine: (s, { engine: name, ...patch }) => ({ ...s, engines: { ...s.engines, [name]: { ...s.engines[name], ...patch } } }),

  // Starting something new stops any sound and outdates whatever was still running.
  begin: (s, { activity }) => ({ ...(activity === "synthesising" ? forgetSpeech(s) : s), activity, job: s.job + 1, playing: "", problem: null }),
  recording: (s, { job }) => (job === s.job ? { ...s, activity: "recording" } : s),
  cancel: (s) => ({ ...s, activity: "idle", job: s.job + 1, playing: "", problem: null }),

  // The words stay until new ones replace them, so a refused microphone, a bad file or a failed
  // transcription never costs anyone their edits. The old timings go with the old recording.
  clip: (s, { job, clip }) => (job === s.job ? { ...forgetSpeech({ ...s, activity: "idle" }), activity: "transcribing", clip, heard: null } : s),
  heard: (s, { job, result }) => {
    if (job !== s.job) return s;
    const heard = Object.freeze({ ...result, words: Object.freeze(result.words.map((w) => Object.freeze({ ...w }))) });
    return { ...s, activity: "idle", heard, text: heard.text || s.text, problem: heard.text ? null : { step: 2, code: "no-words" } };
  },
  retry: (s) => (s.clip ? { ...s, activity: "transcribing", job: s.job + 1, problem: null } : s),

  edit: (s, { text }) => (text === s.text ? s : { ...forgetSpeech(s), text, problem: s.problem?.step === 3 || s.problem?.code === "no-words" ? null : s.problem }),
  restore: (s) => (s.heard?.text ? rules.edit(s, { text: s.heard.text }) : s),
  voice: (s, { voice }) => (voice === s.voice ? s : { ...forgetSpeech(s), voice, problem: s.problem?.step === 3 ? null : s.problem }),

  spoken: (s, { job, speech }) => (job === s.job ? { ...s, activity: "idle", speech } : s),
  playing: (s, { kind }) => (kind === "generated" && !s.speech ? s : kind === "original" && !s.clip ? s : { ...s, playing: kind, blocked: false }),
  ended: (s, { kind }) => (kind && kind !== s.playing ? s : { ...s, playing: "" }),
  blocked: (s) => ({ ...s, playing: "", blocked: true }),

  checked: (s, { job, check }) => (job === s.job && s.speech ? { ...s, activity: "idle", check } : s),
  uncheck: (s) => ({ ...s, check: null }),

  fail: (s, { job, problem }) => (job === s.job ? { ...s, activity: "idle", playing: "", problem } : s),
  dismiss: (s) => ({ ...s, problem: null }),
  // The engines stay loaded. Everything the visitor said, chose or typed goes.
  clear: (s) => ({ ...initialState(s.voice), engines: s.engines, job: s.job + 1 }),
};

export function reduce(state, event) {
  const rule = rules[event.type];
  if (!rule) throw new Error(`Unknown event "${event.type}"`);
  return rule(state, event);
}

export const isEdited = (s) => Boolean(s.heard?.text) && s.text !== s.heard.text;
export const canSpeak = (s) => s.activity === "idle" && hasWords(s.text);
export const isBusy = (s) => s.activity !== "idle";
export const isListening = (s) => s.activity === "asking" || s.activity === "recording";

export function createSession(voice) {
  let state = initialState(voice);
  const watchers = new Set();
  return {
    get state() { return state; },
    /** Applies an event and returns the new state. */
    send(type, details = {}) {
      const next = reduce(state, { type, ...details });
      if (next !== state) {
        const before = state;
        state = next;
        for (const watch of watchers) watch(state, before);
      }
      return state;
    },
    watch(fn) {
      watchers.add(fn);
      return () => watchers.delete(fn);
    },
  };
}
