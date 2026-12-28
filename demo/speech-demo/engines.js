// The page's side of an engine's worker.
import { Problem } from "./problem.js";

/** Problems with what was asked, not with the engine. Anything else gets a fresh worker. */
const HARMLESS = new Set(["bad-file", "no-speech", "superseded"]);

export class Engine {
  #name; #files; #onState; #measure;
  #worker = null; #loading = null; #calls = new Map(); #next = 0; #busy = false; #waiting = null;
  /** What the browser fetched for this engine. */
  transfers = [];

  /**
   * `files` is { sdk, wasm, model, gpu }, or a function that returns it, so a page can offer an
   * engine it has already compiled. `onState` gets { status, progress, problem }.
   */
  constructor(name, files, { onState, measure }) {
    this.#name = name;
    this.#files = files;
    this.#onState = onState;
    this.#measure = measure;
  }

  /** Starts the engine once. After a failure, the next call tries again. */
  load() {
    this.#loading ??= this.#start().catch((error) => {
      const problem = Problem.from(error);
      this.#reset(problem);
      this.#onState({ status: "error", progress: null, problem: problem.code });
      throw problem;
    });
    return this.#loading;
  }

  async #start() {
    this.#onState({ status: "loading", progress: null, problem: "" });
    const files = typeof this.#files === "function" ? await this.#files() : this.#files;
    this.#worker = new Worker(new URL("./worker.js", import.meta.url), { type: "module", name: `speech-demo-${this.#name}` });
    this.#worker.onmessage = ({ data }) => this.#receive(data);
    this.#worker.onerror = (event) => {
      event.preventDefault?.();
      this.#reset(new Problem("engine", event.message || "the worker stopped"));
    };
    const loaded = await this.#call("load", { engine: this.#name, ...files }, [], (progress) =>
      this.#onState({ status: "loading", progress: progress.stage === "download" && progress.total ? Math.min(1, progress.loaded / progress.total) : null, problem: "" }));
    this.transfers = loaded.files;
    this.#measure.loaded(this.#name, loaded);
    this.#onState({ status: "ready", progress: null, problem: "" });
  }

  /**
   * Runs one job. The engine can't be interrupted, so while it works only the newest request
   * waits. An older one that never started ends with "superseded".
   */
  async run(type, job, transfer = []) {
    await this.load();
    while (this.#busy) {
      this.#waiting?.reject(new Problem("superseded"));
      await new Promise((resolve, reject) => { this.#waiting = { resolve, reject }; });
    }
    this.#busy = true;
    try {
      // The job before this one may have taken the engine down with it.
      await this.load();
      const value = await this.#call(type, job, transfer);
      if (value.inferenceMs !== undefined) this.#measure.ran(this.#name, value);
      return value;
    } catch (error) {
      if (!HARMLESS.has(error.code)) {
        this.#reset(error);
        this.#onState({ status: "idle", progress: null, problem: "" });
      }
      throw error;
    } finally {
      this.#busy = false;
      const next = this.#waiting;
      this.#waiting = null;
      next?.resolve();
    }
  }

  #call(type, job, transfer, onProgress) {
    const id = ++this.#next;
    return new Promise((resolve, reject) => {
      this.#calls.set(id, { resolve, reject, onProgress });
      try {
        this.#worker.postMessage({ id, type, ...job }, transfer);
      } catch (error) {
        this.#calls.delete(id);
        reject(Problem.from(error));
      }
    });
  }

  #receive({ id, value, progress, problem }) {
    const call = this.#calls.get(id);
    if (!call) return;
    if (progress) return call.onProgress?.(progress);
    this.#calls.delete(id);
    if (problem) call.reject(new Problem(problem.code, problem.detail));
    else call.resolve(value);
  }

  #reset(problem) {
    this.#worker?.terminate();
    this.#worker = null;
    this.#loading = null;
    const calls = [...this.#calls.values()];
    this.#calls.clear();
    for (const call of calls) call.reject(problem);
  }

  dispose() {
    this.#reset(new Problem("superseded"));
    this.#waiting?.reject(new Problem("superseded"));
    this.#waiting = null;
  }
}
