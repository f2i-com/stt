import assert from "node:assert/strict";
import { once } from "node:events";
import fs from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import zlib from "node:zlib";
import { makeServer } from "../demo/serve.mjs";

// Use node:http to inspect the actual wire bytes, before browser decompression.
export async function checkBrotli(wasmBytes, compressed) {
  assert.ok(zlib.brotliDecompressSync(compressed).equals(wasmBytes), "stt.wasm.br must match stt.wasm");
  assert.ok(compressed.length < wasmBytes.length, "Brotli should reduce the download");

  // Exercise missing and stale sidecars without modifying the built package.
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "stt-brotli-"));
  const file = path.join(dir, "test.wasm");
  const raw = Buffer.from([0, 97, 115, 109, 1, 0, 0, 0]);
  const br = zlib.brotliCompressSync(raw);
  const server = makeServer(dir);
  try {
    fs.writeFileSync(file, raw);
    server.listen(0, "127.0.0.1");
    await once(server, "listening");
    const url = `http://127.0.0.1:${server.address().port}/test.wasm?v=1`;
    const check = async (accept, expected, method = "GET") => {
      const headers = accept === undefined ? {} : { "Accept-Encoding": accept };
      const [res] = await once(http.request(url, { method, headers }).end(), "response");
      const chunks = [];
      for await (const chunk of res) chunks.push(chunk);
      assert.equal(res.headers.vary, "Accept-Encoding");
      assert.equal(res.statusCode, expected ? 200 : 406, accept);
      if (!expected) return;
      assert.equal(res.headers["content-type"], "application/wasm");
      assert.equal(res.headers["content-encoding"], expected === br ? "br" : undefined);
      if (res.headers["transfer-encoding"] === "chunked") {
        assert.equal(method, "GET");
        assert.equal(expected, br);
      } else {
        assert.equal(Number(res.headers["content-length"]), expected.length);
      }
      assert.deepEqual(Buffer.concat(chunks), method === "HEAD" ? Buffer.alloc(0) : expected);
    };
    await check("br", raw);
    await check("br, identity;q=0", null);
    fs.writeFileSync(file + ".br", br);
    await check("gzip, BR", br);
    await check("br", br, "HEAD");
    await check("*;q=0.5", br);
    await check(undefined, raw);
    await check("gzip", raw);
    await check("br;q=0, *;q=1", raw);
    await check("br;q=0.5, identity;q=1", raw);
    await check("br;q=0, identity;q=0", null);
    fs.utimesSync(file + ".br", 1, 1);
    await check("br", raw);

    // Exercise the real module through fetch, automatic decompression and
    // streaming compilation. The smoke test runs dictation on this instance.
    fs.writeFileSync(file, wasmBytes);
    fs.writeFileSync(file + ".br", compressed);
    const closing = await fetch(url, { headers: { "Accept-Encoding": "br", Connection: "close" } });
    assert.equal(closing.headers.get("transfer-encoding"), "chunked");
    assert.ok(Buffer.from(await closing.arrayBuffer()).equals(wasmBytes));
    const response = await fetch(url, { headers: { "Accept-Encoding": "br" } });
    assert.equal(response.headers.get("content-encoding"), "br");
    assert.equal(Number(response.headers.get("content-length")), compressed.length);
    return await WebAssembly.instantiateStreaming(response);
  } finally {
    server.close();
    fs.rmSync(file + ".br", { force: true });
    fs.rmSync(file, { force: true });
    fs.rmdirSync(dir);
  }
}
