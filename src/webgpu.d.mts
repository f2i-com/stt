export interface Transcript {
  text: string;
  words: { word: string; start: number; end: number; confidence: number }[];
  duration: number;
  confidence: number;
}

export interface Recognizer {
  readonly backend: "cpu" | "webgpu";
  readonly fallbackReason: string | null;
  transcribeWav(bytes: Uint8Array | ArrayBuffer): Promise<Transcript>;
  transcribe(samples: Float32Array, sampleRate?: number): Promise<Transcript>;
  dispose(): void;
}

export interface RecognizerOptions {
  /** Omit to use navigator.gpu, pass null to force CPU. */
  gpu?: { requestAdapter(): Promise<unknown> } | null;
  timeoutMs?: number;
  onFallback?: (reason: string) => void;
}

export function createRecognizer(
  wasmBytes: BufferSource | WebAssembly.Module, options?: RecognizerOptions
): Promise<Recognizer>;
