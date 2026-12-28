// Finds the engines. Each site's build writes speech-assets.json with the address, size and
// purpose of every file, so nothing about versions or folders is fixed in the code.
import { Problem } from "./problem.js";

export function readAssets(address) {
  let list = null;
  const load = () => (list ??= (async () => {
    let response;
    try {
      response = await fetch(address);
    } catch (error) {
      throw new Problem(navigator.onLine === false ? "offline" : "download", error.message);
    }
    if (!response.ok) throw new Problem("download", `${address} ${response.status}`);
    return response.json();
  })().catch((error) => {
    list = null;
    throw error;
  }));

  return {
    /**
     * The files for one engine. `ready` holds anything the page already has: a compiled `wasm`
     * module, or the bytes of the `model`.
     */
    async engine(name, ready = {}) {
      const { files } = await load();
      const file = (role) => {
        const found = files.find((f) => f.engine === name && f.role === role);
        return found && { url: new URL(found.url, address).href, bytes: found.bytes, ready: ready[role] || undefined };
      };
      return { sdk: file("sdk").url, wasm: file("wasm"), model: file("model"), gpu: file("gpu")?.url };
    },
    /** The rows for a panel. `use` is "demo" or "studio". */
    async sizes(use) {
      const { files, models } = await load();
      return { base: new URL(address).href, files: files.filter((f) => f.uses.includes(use)), models: models.filter((m) => m.uses.includes(use)) };
    },
  };
}
