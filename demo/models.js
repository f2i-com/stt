// Only the selected module is fetched. Keep old links to Standard and Small working.
export const models = {
  nano: { name: "Nano", file: "stt-nano.wasm" },
  large: { name: "Large", file: "stt-large.wasm" },
  standard: { name: "Standard", file: "stt.wasm", gpu: "stt-webgpu.wasm" },
  small: { name: "Small", file: "stt-small.wasm", gpu: "stt-small-webgpu.wasm" },
};
const choice = new URLSearchParams(location.search).get("model");
export const firstModel = Object.hasOwn(models, choice) ? choice : "large";
