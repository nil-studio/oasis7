// Actual Chrome TLS/H2 -> protocol-only test gateway -> real World/CAS BlobDataHttp.
// The Node transport and fixture certificate trust do not qualify production gateway budgets.
import assert from "node:assert/strict";
import { before, after, beforeEach, afterEach, test } from "node:test";
import { createSecureServer } from "node:http2";
import { request as upstreamRequest } from "node:http";
import { createServer as createHttpsServer } from "node:https";
import { spawn, spawnSync } from "node:child_process";
import { mkdtemp, readFile, rm, access } from "node:fs/promises";
import { tmpdir } from "node:os";
import { resolve, join, basename } from "node:path";
import { fileURLToPath } from "node:url";
import { loadPlaywright, browserExecutablePath, fullBrowserLaunchOptions } from "../../../scripts/playwright-module-loader.mjs";
import { viewerBuildPaths } from "./viewer-local-output.mjs";
const root = fileURLToPath(new URL("../../../", import.meta.url));
const wasm = process.env.OASIS7_BLOB_WASM_DIR ?? join(viewerBuildPaths("release").distDir, "browser-game-client");
const binary = process.env.OASIS7_BLOB_FIXTURE ?? resolve(root, "target/debug/examples/orthogonal_browser_blob_fixture");
let h1Server, h1Origin, h1Posts = 0;
let temporary, browser, page, pageServer, gateway, pageOrigin, endpoint, child, fixture, fixtureRoot, mode, stats;
const sessions = new Set(), pending = new Set(), activeStreams = new Set();
function track(stream) { activeStreams.add(stream); stream.once("close", () => activeStreams.delete(stream)); return stream; }
function write(stream, bytes) {
  if (stream.destroyed || stream.writableEnded) return Promise.reject(new Error("fixture stream closed"));
  if (stream.write(bytes)) return Promise.resolve();
  const events = stream.stream ?? stream;
  return new Promise((ok, no) => {
    const clean = () => { events.off("drain", ready); events.off("error", failed); events.off("close", failed); };
    const ready = () => { clean(); ok(); }; const failed = error => { clean(); no(error ?? new Error("fixture stream closed")); };
    events.once("drain", ready); events.once("error", failed); events.once("close", failed);
    if (events.destroyed || events.closed) failed();
  });
}
function watch(server) { server.on("session", session => { sessions.add(session); session.on("close", () => sessions.delete(session)); }); }
async function drain(reader, bound) { const parts = []; let length = 0; for await (const bytes of reader) { length += bytes.length; if (length > bound) throw new Error("fixture response bound"); parts.push(bytes); } return Buffer.concat(parts); }
function resign(reply, route, metadata = false) {
  const result = spawnSync(binary, ["resign"], { input: JSON.stringify({ reply, route, metadata }), encoding: "utf8", timeout: 5000, maxBuffer: 32768 });
  assert.equal(result.status, 0, result.stderr); return Buffer.from(result.stdout.trim());
}
async function proxy(input, output) {
  const path = input.url; stats.paths.push(path); stats.protocols.add(input.httpVersion);
  if (mode === "cors") { output.setHeader("access-control-allow-origin", "https://wrong.invalid"); output.writeHead(204).end(); return; }
  const forwarded = Object.fromEntries(Object.entries(input.headers).filter(([name]) => !name.startsWith(":") && !["connection", "host", "content-length", "transfer-encoding"].includes(name)));
  let body, length = 0;
  if (input.method === "POST" && path === "/v1/blobs/presign") { body = await drain(input, 4096); length = body.length; }
  else if (input.method === "POST" && path === "/v1/blobs/upload") {
    const raw = forwarded["x-oasis7-signed-request"]; assert.ok(typeof raw === "string" && raw.length <= 8192 && /^[0-9a-f]+$/.test(raw));
    const data = JSON.parse(Buffer.from(raw, "hex").toString()).request, chunks = Math.ceil(data.byte_len / 262144);
    assert.ok(Number.isInteger(data.byte_len) && data.byte_len > 0 && data.byte_len <= 0xffffffff);
    length = data.byte_len + chunks * (8 + Math.ceil(Math.log2(chunks)) * 32);
    if (mode === "badtoken") forwarded["x-oasis7-upload-token"] = forwarded["x-oasis7-upload-token"].replace(/.$/, c => c === "0" ? "1" : "0");
  }
  forwarded["content-length"] = String(length);
  let up;
  const response = new Promise((resolveResponse, reject) => {
    up = upstreamRequest(new URL(path, fixture.endpoint), { method: input.method, headers: forwarded, agent: false }, resolveResponse);
    track(up); up.on("error", reject); up.setTimeout(12000, () => up.destroy(new Error("fixture upstream deadline")));
  });
  const sending = (async () => {
    if (body) { up.end(body); return; }
    if (!length) { up.end(); return; }
    let seen = 0, last = Buffer.alloc(0);
    // A real H2 END_STREAM, not receipt of the declared last byte, releases the final raw byte.
    for await (const chunk of input) {
      seen += chunk.length; stats.maxGatewayChunk = Math.max(stats.maxGatewayChunk, chunk.length);
      if (seen > length) throw new Error("extra H2 body");
      const bytes = last.length ? Buffer.concat([last, chunk]) : chunk;
      last = Buffer.from(bytes.subarray(bytes.length - 1));
      for (let offset = 0; offset < bytes.length - 1; offset += 65536) {
        const part = bytes.subarray(offset, Math.min(offset + 65536, bytes.length - 1));
        stats.maxForwardChunk = Math.max(stats.maxForwardChunk, part.length); await write(up, part);
      }
    }
    if (seen !== length) throw new Error("short H2 body"); up.end(last);
  })();
  void sending.catch(error => up.destroy(error));
  try {
    input.phase = "response"; const incoming = track(await response);
    for (const [name, value] of Object.entries(incoming.headers)) if (value !== undefined && !["connection", "transfer-encoding", "keep-alive"].includes(name)) output.setHeader(name, value);
    if (input.method === "OPTIONS") { output.writeHead(incoming.statusCode).end(await drain(incoming, 4096)); await sending; return; }
    const isJson = incoming.headers["content-type"] === "application/json";
    if (isJson) {
      let bytes = await drain(incoming, 8192);
      if (mode === "signature") { const reply = JSON.parse(bytes); reply.signature_hex = "00".repeat(64); bytes = Buffer.from(JSON.stringify(reply)); }
      if (mode === "world") { const reply = JSON.parse(bytes); reply.payload.world.world_id = "foreign"; bytes = resign(reply, path); }
      if (mode === "unknown") { const reply = JSON.parse(bytes); reply.unknown = true; bytes = Buffer.from(JSON.stringify(reply)); }
      if (mode === "oversize") bytes = Buffer.concat([bytes, Buffer.alloc(8193, 32)]);
      if (mode === "contenttype") output.setHeader("content-type", "text/plain");
      output.setHeader("content-length", String(bytes.length)); output.writeHead(incoming.statusCode); output.end(bytes);
    } else {
      if (mode === "metadata" && incoming.headers["x-oasis7-blob-metadata"]) {
        const reply = JSON.parse(Buffer.from(incoming.headers["x-oasis7-blob-metadata"], "hex").toString()); reply.payload.cid[0] ^= 1;
        output.setHeader("x-oasis7-blob-metadata", resign(reply, path, true).toString("hex"));
      }
      output.writeHead(incoming.statusCode);
      for await (const bytes of incoming) {
        input.phase = "output-write"; await write(output, bytes); input.phase = "incoming-read";
      }
      if (!incoming.complete) throw new Error("upstream missing terminator");
      if (mode === "noeof") output.stream.close(2); else output.end();
    }
    input.phase = "sending"; await sending;
  } catch (error) { up.destroy(); output.destroy(error); throw error; }
}
before(async () => {
  assert.ok(wasm, "set OASIS7_BLOB_WASM_DIR to this candidate's actual bindgen output"); await access(binary);
  temporary = await mkdtemp(join(tmpdir(), "o7-web-blob-")); const cert = join(temporary, "cert.pem"), key = join(temporary, "key.pem");
  const generated = spawnSync("openssl", ["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-keyout", key, "-out", cert, "-days", "1", "-subj", "/CN=localhost", "-addext", "subjectAltName=IP:127.0.0.1"], { timeout: 5000, encoding: "utf8" }); assert.equal(generated.status, 0, generated.stderr);
  const tls = { key: await readFile(key), cert: await readFile(cert), settings: { initialWindowSize: 16384, maxConcurrentStreams: 8, maxFrameSize: 16384, maxHeaderListSize: 16384, headerTableSize: 4096 } };
  const files = new Map(["orthogonal_browser_blob.js", "browser_game_protocol.js"].map(name => [name, resolve(root, "crates/oasis7_viewer/software_safe_src", name)]));
  for (const name of ["oasis7_browser_game_client.js", "oasis7_browser_game_client_bg.wasm"]) files.set(name, join(wasm, name));
  pageServer = createSecureServer(tls, async (request, response) => {
    if (request.url === "/") { response.end('<!doctype html><input type="file" id="file">'); return; }
    const path = files.get(basename(request.url)); if (!path) { response.writeHead(404).end(); return; }
    response.setHeader("content-type", path.endsWith(".wasm") ? "application/wasm" : "text/javascript"); response.end(await readFile(path));
  }); watch(pageServer);
  gateway = createSecureServer(tls, (request, response) => {
    track(request); track(response); request.on("error", () => {}); response.on("error", () => {});
    const job = proxy(request, response); job.route = request.url; job.input = request; pending.add(job);
    void job.catch(error => { if (error.code === "ERR_ASSERTION" || error instanceof SyntaxError) stats.fixtureErrors.push(String(error)); }).finally(() => pending.delete(job));
  }); watch(gateway);
  await Promise.all([new Promise(ok => pageServer.listen(0, "127.0.0.1", ok)), new Promise(ok => gateway.listen(0, "127.0.0.1", ok))]);
  pageOrigin = `https://127.0.0.1:${pageServer.address().port}`; endpoint = `https://127.0.0.1:${gateway.address().port}`;
  h1Server = createHttpsServer(tls, (request, response) => {
    response.setHeader("access-control-allow-origin", pageOrigin);
    response.setHeader("access-control-allow-methods", "POST, OPTIONS");
    response.setHeader("access-control-allow-headers", request.headers["access-control-request-headers"] ?? "");
    if (request.method === "POST") h1Posts++;
    response.writeHead(204).end();
  });
  await new Promise(ok => h1Server.listen(0, "127.0.0.1", ok)); h1Origin = `https://127.0.0.1:${h1Server.address().port}`;
  const { chromium } = loadPlaywright(import.meta.url);
  browser = await chromium.launch({ ...fullBrowserLaunchOptions(browserExecutablePath(process.env.OASIS7_PLAYWRIGHT_CHROME_PATH ?? process.env.AGENT_BROWSER_EXECUTABLE_PATH)), headless: true });
  const context = await browser.newContext({ ignoreHTTPSErrors: true }); page = await context.newPage();
});
beforeEach(async () => {
  mode = "normal"; h1Posts = 0; stats = { paths: [], protocols: new Set(), maxGatewayChunk: 0, maxForwardChunk: 0, fixtureErrors: [] }; fixtureRoot = await mkdtemp(join(temporary, "case-"));
  child = spawn(binary, [], { stdio: ["pipe", "pipe", "pipe"] }); let errors = ""; child.stderr.on("data", data => { errors = (errors + data).slice(-65536); });
  const ready = new Promise((ok, no) => {
    let bytes = ""; const timer = setTimeout(() => no(new Error(`fixture boot deadline: ${errors}`)), 10000);
    child.once("exit", code => { clearTimeout(timer); no(new Error(`fixture exited ${code}: ${errors}`)); });
    child.stdout.on("data", chunk => { bytes += chunk; if (bytes.length > 8192) { no(new Error("fixture stdout bound")); return; } const n = bytes.indexOf("\n"); if (n >= 0) { clearTimeout(timer); try { ok(JSON.parse(bytes.slice(0, n))); } catch (error) { no(error); } } });
  });
  child.stdin.end(JSON.stringify({ root: fixtureRoot, origin: pageOrigin, size: 8650753, seed: 42 })); fixture = await ready;
  await page.goto(pageOrigin); await page.setInputFiles("#file", fixture.path);
  await page.evaluate(async ({ fixture, endpoint }) => {
    const api = await import("/src/orthogonal_browser_blob.js"), decode = hex => Uint8Array.from(hex.match(/../g), x => parseInt(x, 16));
    const cryptoKey = await crypto.subtle.importKey("pkcs8", decode("302e020100300506032b657004220420" + "08".repeat(32)), "Ed25519", false, ["sign"]);
    const session = Object.freeze({ publicKeyHex: fixture.session, sign: async bytes => new Uint8Array(await crypto.subtle.sign("Ed25519", cryptoKey, bytes)) });
    const config = { endpoint, partitionJson: JSON.stringify(fixture.partition), certificate: decode(fixture.certificate), timeoutMs: 15000, nonce: "18446744073709551615" };
    globalThis.blobTest = { api, config, session, fixture, prepare: () => api.prepareBrowserBlobSource(config, document.querySelector("#file").files[0]), upload: source => api.uploadBrowserBlob(config, session, source), download: sink => api.downloadBrowserBlob(config, session, fixture.cid, fixture.byteLength, sink) };
  }, { fixture, endpoint });
});
afterEach(async () => {
  for (const stream of activeStreams) stream.destroy();
  for (const session of sessions) session.destroy();
  const process = child;
  if (process && process.exitCode === null && process.signalCode === null) {
    let timer;
    try { process.kill("SIGTERM"); await Promise.race([new Promise(ok => process.once("exit", ok)), new Promise((_, no) => { timer = setTimeout(() => { process.kill("SIGKILL"); no(new Error("fixture did not terminate")); }, 3000); })]); }
    finally { clearTimeout(timer); }
  }
  let timer;
  try { await Promise.race([Promise.allSettled([...pending]), new Promise((_, no) => { timer = setTimeout(() => no(new Error(`fixture gateway cleanup deadline: ${[...pending].map(job => `${job.route}:${job.input.phase}`)} streams=${[...activeStreams].map(s => `${s.constructor.name}:${s.destroyed}:${s.readableEnded}:${s.writableEnded}`)}`)), 3000); })]); }
  finally { clearTimeout(timer); }
  assert.deepEqual(stats.fixtureErrors, [], "a fixture/signing failure cannot masquerade as client rejection");
  await rm(fixtureRoot, { recursive: true, force: true });
});
after(async () => { await browser?.close(); for (const session of sessions) session.destroy(); await Promise.all([pageServer, gateway, h1Server].filter(Boolean).map(server => new Promise(ok => server.close(ok)))); if (temporary) await rm(temporary, { recursive: true, force: true }); });
test("real H2 cross-origin >8MiB upload and bounded BYOB GET reach actual CAS", { timeout: 30000 }, async () => {
  const result = await page.evaluate(async () => { const source = await blobTest.prepare(); const metadata = JSON.parse(source.metadataJson); const upload = await blobTest.upload(source); let total = 0, maximum = 0; const download = await blobTest.download(bytes => { total += bytes.length; maximum = Math.max(maximum, bytes.length); }); return { total, maximum, cid: metadata.cid, stored: upload.metadata.result.kind, uploadVerified: blobTest.api.isBrowserVerifiedBlob(upload), readVerified: blobTest.api.isBrowserVerifiedBlob(download), forged: blobTest.api.isBrowserVerifiedBlob({ metadata: download.metadata }), frozen: Object.isFrozen(download.metadata.cid) }; });
  assert.equal(result.total, 8650753); assert.ok(result.maximum <= 65536); assert.equal(result.stored, "stored"); assert.ok(result.uploadVerified && result.readVerified && result.frozen); assert.equal(result.forged, false);
  assert.equal(Buffer.from(result.cid).toString("hex"), fixture.cid); assert.deepEqual([...stats.protocols], ["2.0"]); assert.ok(stats.maxForwardChunk <= 65536); assert.ok(stats.paths.some(path => path.startsWith("/v1/blobs/")));
});
for (const bad of ["signature", "world", "unknown", "oversize", "contenttype"]) test(`strict ${bad} rejects a final AlreadyPresent carrier without fallback masking`, { timeout: 30000 }, async () => {
  const metadata = await page.evaluate(async () => { const source = await blobTest.prepare(); const metadata = source.metadataJson; await blobTest.upload(source); return metadata; }); mode = bad;
  await assert.rejects(page.evaluate(async metadata => blobTest.upload({ metadataJson: metadata, read() { throw new Error("AlreadyPresent cannot read source"); } }), metadata));
});
test("bad proof or source extra bytes never produce verified storage", { timeout: 30000 }, async () => {
  for (const fault of ["proof", "extra"]) await assert.rejects(page.evaluate(async fault => {
    const real = await blobTest.prepare();
    const source = { metadataJson: real.metadataJson, close: () => real.close(), async read(index, signal) { const part = await real.read(index, signal); if (part && fault === "proof") part.proof[0] ^= 1; if (part === null && fault === "extra") return { bytes: new Uint8Array(1), proof: new Uint8Array() }; return part; } };
    return blobTest.upload(source);
  }, fault));
});
test("strict signed GET metadata and missing EOF cannot publish provisional bytes", { timeout: 30000 }, async () => {
  await page.evaluate(async () => blobTest.upload(await blobTest.prepare())); mode = "metadata";
  await page.evaluate(() => { globalThis.metadataDeliveries = 0; });
  await assert.rejects(page.evaluate(() => blobTest.download(() => { globalThis.metadataDeliveries++; })));
  assert.equal(await page.evaluate(() => globalThis.metadataDeliveries), 0, "strict metadata must reject before any provisional delivery");
  mode = "noeof"; await assert.rejects(page.evaluate(() => blobTest.download(() => {})));
  mode = "normal"; await assert.rejects(page.evaluate(() => blobTest.download(() => { throw new Error("sink failure"); })));
});
test("source deadline and cancellation do not install or wait on an unbounded callback", { timeout: 30000 }, async () => {
  await assert.rejects(page.evaluate(async () => { const real = await blobTest.prepare(); return blobTest.api.uploadBrowserBlob({ ...blobTest.config, timeoutMs: 200 }, blobTest.session, { metadataJson: real.metadataJson, read: () => new Promise(() => {}), close: () => real.close() }); }));
  await assert.rejects(page.evaluate(async () => { const real = await blobTest.prepare(); const abort = new AbortController(); abort.abort(); try { return await blobTest.api.uploadBrowserBlob({ ...blobTest.config, signal: abort.signal }, blobTest.session, real); } finally { real.close(); } }));
});
test("CORS denial and wrong token do not become storage receipts", { timeout: 30000 }, async () => {
  mode = "cors"; await assert.rejects(page.evaluate(async () => blobTest.upload(await blobTest.prepare())));
  mode = "badtoken"; await assert.rejects(page.evaluate(async () => blobTest.upload(await blobTest.prepare())));
});

test("Chrome rejects a duplex request over HTTP1 without a whole-body fallback", { timeout: 10000 }, async () => {
  const result = await page.evaluate(async endpoint => {
    try { await fetch(endpoint, { method: "POST", duplex: "half", body: new ReadableStream({
      start(controller) { controller.enqueue(new Uint8Array(65536)); controller.close(); }
    }) }); return false; } catch (error) { return error instanceof TypeError; }
  }, h1Origin);
  assert.equal(result, true); assert.equal(h1Posts, 0);
});

test("u32 object overflow is rejected before source reads or network", { timeout: 10000 }, async () => {
  const before = stats.paths.length;
  const result = await page.evaluate(async () => {
    const oversized = new class extends Blob { get size() { return 0x100000000; } }();
    let rejected = 0;
    for (const work of [() => blobTest.api.prepareBrowserBlobSource(blobTest.config, oversized),
      () => blobTest.api.downloadBrowserBlob(blobTest.config, blobTest.session, blobTest.fixture.cid, 0x100000000, () => {})]) {
      try { await work(); } catch { rejected++; }
    }
    return rejected;
  });
  assert.equal(result, 2); assert.equal(stats.paths.length, before);
});

test("absolute deadline includes source and verified result construction", { timeout: 15000 }, async () => {
  await page.evaluate(async () => blobTest.upload(await blobTest.prepare()));
  const results = [];
  for (const phase of ["storage", "source"]) {
    const result = await page.evaluate(async phase => {
      const real = phase === "storage" ? await blobTest.prepare() : null;
      const freeze = Object.freeze, descriptor = Object.getOwnPropertyDescriptor(performance, "now"), now = performance.now.bind(performance);
      let entered = false, rejected = false, elapsed = 0;
      Object.defineProperty(performance, "now", { configurable: true, value: () => now() + elapsed });
      Object.freeze = value => {
        if (phase === "storage" ? value?.storageOnly === true : typeof value?.metadataJson === "string") { entered = true; elapsed = 6000; }
        return freeze(value);
      };
      try {
        const config = { ...blobTest.config, timeoutMs: 5000 };
        const value = phase === "storage" ? await blobTest.api.uploadBrowserBlob(config, blobTest.session, real)
          : await blobTest.api.prepareBrowserBlobSource(config, document.querySelector("#file").files[0]);
        value.close?.();
      } catch (error) { rejected = /deadline/.test(String(error)); }
      finally { Object.freeze = freeze; if (descriptor) Object.defineProperty(performance, "now", descriptor); else delete performance.now; }
      return { entered, rejected };
    }, phase);
    results.push({ phase, ...result });
  }
  assert.deepEqual(results, ["storage", "source"].map(phase => ({ phase, entered: true, rejected: true })));
});
