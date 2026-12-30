// Zero-dependency static server for the STT studio demo (browsers require http://localhost
// or https:// for WebAssembly streaming and microphone access).
//   node demo/serve.mjs [port]     then open http://localhost:8081/demo/
import http from "node:http";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const projectRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const startPort = Number(process.argv[2] || process.env.PORT || 8081);
const types = {
  ".html": "text/html; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".mjs": "text/javascript; charset=utf-8",
  ".wasm": "application/wasm",
  ".json": "application/json",
  ".css": "text/css; charset=utf-8",
  ".svg": "image/svg+xml",
  ".wav": "audio/wav",
  ".webp": "image/webp",
  ".jpg": "image/jpeg",
  ".png": "image/png",
  ".woff2": "font/woff2",
  ".txt": "text/plain; charset=utf-8",
};

// An explicit coding overrides the wildcard, even when its quality is zero.
// An omitted Accept-Encoding header keeps the original, uncompressed response.
function wasmEncodings(header = "") {
  const weights = new Map();
  for (const entry of header.toLowerCase().split(",")) {
    const [name, quality] = entry.trim().split(/\s*;\s*/, 2);
    const q = quality === undefined ? 1 : Number(/^q\s*=\s*(0(?:\.\d{0,3})?|1(?:\.0{0,3})?)$/.exec(quality)?.[1]);
    weights.set(name, Number.isFinite(q) ? q : 0);
  }
  const br = weights.get("br") ?? weights.get("*") ?? 0;
  const identity = weights.get("identity") ?? (weights.get("*") === 0 ? 0 : undefined);
  return { preferBr: br > 0 && br >= (identity ?? 0), allowRaw: identity !== 0 };
}

export function makeServer(root = projectRoot) {
  return http.createServer(async (req, res) => {
    let rel;
    try {
      rel = decodeURIComponent(new URL(req.url, "http://localhost").pathname);
    } catch {
      res.writeHead(400);
      return res.end("bad request");
    }
    if (rel === "/") {
      res.writeHead(302, { Location: "/demo/" });
      return res.end();
    }
    if (rel.endsWith("/")) rel += "index.html";
    if (rel === "/demo/LICENSE.txt") rel = "/LICENSE";
    if (rel === "/demo/NOTICE.txt") rel = "/demo/public/NOTICE.txt";
    const file = path.join(root, rel);
    if (!file.startsWith(root + path.sep)) {
      res.writeHead(403);
      return res.end("forbidden");
    }
    const ext = path.extname(file);
    if (ext === ".wasm") res.setHeader("Vary", "Accept-Encoding");
    try {
      const raw = await fs.promises.stat(file);
      if (!raw.isFile()) throw new Error("not a file");
      let data;
      if (ext === ".wasm") {
        const { preferBr, allowRaw } = wasmEncodings(req.headers["accept-encoding"]);
        if (preferBr) {
          // A rebuild can remove or replace the sidecar while the demo is open.
          const sidecar = file + ".br";
          const br = await fs.promises.stat(sidecar).catch(() => null);
          if (br?.isFile() && br.size > 0 && br.mtimeMs >= raw.mtimeMs) {
            data = await fs.promises.readFile(sidecar).catch(() => null);
            if (data) res.setHeader("Content-Encoding", "br");
          }
        }
        if (!data && !allowRaw) {
          res.writeHead(406);
          return res.end();
        }
      }
      data ??= await fs.promises.readFile(file);
      // Node 24 fetch can abort a large Brotli response if an HTTP/1.1
      // connection closes while its decoder is paused. In that case, use
      // explicit chunk framing so the client can finish reading the body.
      const chunked = req.method === "GET" && req.httpVersion === "1.1" &&
        res.hasHeader("Content-Encoding") && /\bclose\b/i.test(req.headers.connection ?? "");
      res.writeHead(200, {
        "Content-Type": types[ext] || "application/octet-stream",
        ...(chunked ? { "Transfer-Encoding": "chunked" } : { "Content-Length": data.length }),
        "Cache-Control": "no-store",
      });
      res.end(data);
    } catch {
      res.writeHead(404, { "Content-Type": "text/plain" });
      res.end("not found");
    }
  });
}

function listen(port, triesLeft = 10) {
  const server = makeServer();
  server.on("error", (err) => {
    if (err.code === "EADDRINUSE" && triesLeft > 0) {
      listen(port + 1, triesLeft - 1);
    } else {
      throw err;
    }
  });
  server.listen(port, "127.0.0.1", () => {
    console.log(`stt demo: http://localhost:${port}/demo/`);
  });
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  listen(startPort);
}
