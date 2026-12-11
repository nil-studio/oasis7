// Real Chromium/IDB/HTTP through the public sender. This signer fixture is not a Host.
import assert from "node:assert/strict";
import { before, after, beforeEach, test } from "node:test";
import { createServer } from "node:http";
import { spawnSync } from "node:child_process";
import { readFile, mkdtemp, rm, access } from "node:fs/promises";
import { resolve, join, basename } from "node:path";
import { fileURLToPath } from "node:url";
import { tmpdir } from "node:os";
import { loadPlaywright, browserExecutablePath, fullBrowserLaunchOptions } from "../../../scripts/playwright-module-loader.mjs";
import { viewerBuildPaths } from "./viewer-local-output.mjs";
const root = fileURLToPath(new URL("../../../", import.meta.url));
const wasm = process.env.OASIS7_OUTBOX_WASM_DIR ?? join(viewerBuildPaths("release").distDir, "browser-game-client");
const binary = process.env.OASIS7_BROWSER_SENDER_FIXTURE ?? resolve(root, "target/debug/examples/orthogonal_browser_fixture");
function fixture(input) {
  const child = spawnSync(binary, [], { input: JSON.stringify(input), encoding: "utf8", timeout: 10000, maxBuffer: 131072 });
  assert.equal(child.status, 0, child.stderr); return JSON.parse(child.stdout);
}
let server, context, page, profile, origin, data, mode, sent, records, requests;
const { chromium } = loadPlaywright(import.meta.url);
async function boot(target = page) {
  await target.goto(origin);
  await target.evaluate(async data => {
    const { executeBrowserIntent } = await import("/src/orthogonal_browser_client.js");
    const provider = await import("/src/orthogonal_browser_outbox.js");
    const decode = hex => Uint8Array.from(hex.match(/../g), x => parseInt(x, 16));
    const wallet = async seed => {
      const der = decode("302e020100300506032b657004220420" + seed.repeat(32));
      const privateKey = await crypto.subtle.importKey("pkcs8", der, "Ed25519", false, ["sign"]);
      const publicKeyHex = seed === "09" ? data.partition.actor.map(x => x.toString(16).padStart(2, "0")).join("") : data.session;
      return Object.freeze({ publicKeyHex, sign: async raw => new Uint8Array(await crypto.subtle.sign("Ed25519", privateKey, raw)) });
    };
    const master = await wallet("09"), session = await wallet("08");
    const config = { endpoint: location.origin, partitionJson: JSON.stringify(data.partition), certificate: decode(data.certificate), timeoutMs: 5000 };
    globalThis.s = { config, provider, master, session, decode, execute: changes => executeBrowserIntent({ ...config, ...changes }, master, session),
      action: { action_id: "move", target_agent_id: "agent", actor_agent_id: null, player_id: "p", public_key: null, auth: null } };
  }, data);
}
before(async () => {
  await access(binary); await access(join(wasm, "oasis7_browser_game_client_bg.wasm"));
  data = fixture({});
  // DER public key is independently derived by Node, never supplied by the bridge.
  const { createPrivateKey, createPublicKey } = await import("node:crypto");
  const key = createPrivateKey({ key: Buffer.from("302e020100300506032b657004220420" + "08".repeat(32), "hex"), format: "der", type: "pkcs8" });
  data.session = createPublicKey(key).export({ format: "der", type: "spki" }).subarray(-32).toString("hex");
  const files = new Map(["orthogonal_browser_client.js", "orthogonal_browser_control.js", "orthogonal_browser_outbox.js", "browser_game_protocol.js", "browser_game_identity.js"].map(name => [name, resolve(root, "crates/oasis7_viewer/software_safe_src", name)]));
  for (const name of ["oasis7_browser_game_client.js", "oasis7_browser_game_client_bg.wasm"]) files.set(name, join(wasm, name));
  server = createServer(async (request, response) => {
    try {
      const path = new URL(request.url, "http://localhost").pathname;
      if (path.startsWith("/v1/")) {
        requests++;
        const chunks = []; for await (const chunk of request) chunks.push(chunk);
        const kind = path.endsWith("authority") ? "authority" : path.endsWith("resume") ? "resume" : "intent";
        const raw = kind === "intent" ? Buffer.concat(chunks).toString("hex") : request.headers["x-oasis7-signed-request"];
        if (kind === "intent") {
          const persisted = await page.evaluate(async () => { const p = await s.provider.openBrowserOrthogonalOutbox(s.config.partitionJson); try { return (await p.pending()).map(x => Array.from(x.original(), b => b.toString(16).padStart(2, "0")).join("")); } finally { p.close(); } });
          assert.ok(persisted.includes(raw), "HTTP preceded durable publication");
          sent.push(raw); if (mode === "lost") { request.socket.destroy(); return; } records.set(raw, raw); }
        if (mode === "oversize") { response.end("x".repeat(65537)); return; }
        if (mode === "idle") { setTimeout(() => response.end(), 1000); return; }
        const rows = kind === "intent" ? [raw] : mode === "bare" ? [] : [...records.values()];
        const result = fixture({ kind, request: raw, records: rows, bad_proof: mode === "badproof" && kind === "resume", last: records.size ? "40" : "39" });
        if (mode === "bad") result.payload.world.world_id = "other-world";
        response.setHeader("content-type", "application/json"); response.end(JSON.stringify(result)); return;
      }
      if (path === "/") { response.end("<!doctype html><title>Durable sender</title>"); return; }
      const file = files.get(basename(path)); if (!file) { response.writeHead(404).end(); return; }
      response.setHeader("content-type", file.endsWith(".wasm") ? "application/wasm" : "text/javascript"); response.end(await readFile(file));
    } catch (error) { response.writeHead(500).end(String(error)); }
  });
  await new Promise(ok => server.listen(0, "127.0.0.1", ok)); origin = `http://127.0.0.1:${server.address().port}`;
  profile = await mkdtemp(join(tmpdir(), "o7-web-sender-"));
  const chrome = browserExecutablePath(process.env.OASIS7_PLAYWRIGHT_CHROME_PATH ?? process.env.AGENT_BROWSER_EXECUTABLE_PATH);
  context = await chromium.launchPersistentContext(profile, { ...fullBrowserLaunchOptions(chrome), headless: true }); page = await context.newPage(); await boot();
});
beforeEach(async () => {
  mode = "normal"; sent = []; records = new Map(); requests = 0;
  await page.evaluate(async () => { await new Promise((ok, no) => { const r = indexedDB.deleteDatabase("oasis7-orthogonal-outbox-v1"); r.onsuccess = ok; r.onerror = r.onblocked = no; }); });
});
after(async () => { await context?.close(); await new Promise(ok => server?.close(ok)); if (profile) await rm(profile, { recursive: true, force: true }); });
test("lost outcome persists before HTTP and reopens byte-identical originals", { timeout: 15000 }, async () => {
  mode = "lost";
  await assert.rejects(page.evaluate(() => s.execute({ createNew: true, action: s.action, maxTickExpiry: "1000" })));
  assert.ok(sent.length >= 1); const original = sent[0], attempts = sent.length;
  assert.ok(sent.every(raw => raw === original));
  await page.reload(); await boot(); mode = "normal";
  const result = await page.evaluate(() => s.execute({}));
  assert.ok(sent.length > attempts); assert.ok(sent.every(raw => raw === original)); assert.equal(result.retained, 0); assert.equal(result.nextSequence, "41");
});
test("ACK without per-original resume proof retains the immutable packet", { timeout: 15000 }, async () => {
  mode = "bare";
  const result = await page.evaluate(() => s.execute({ createNew: true, action: s.action, maxTickExpiry: "1000" }));
  assert.equal(result.acknowledgments, 1); assert.equal(result.retained, 1);
});
test("Continue reports one persisted version when another tab commits during the report", { timeout: 15000 }, async () => {
  const { partition, request, authority_high, certificate, packets: [original] } = JSON.parse(
    await readFile(resolve(root, "fixtures/orthogonal-outbox/browser-v1.json"), "utf8"));
  const observer = await context.newPage(), other = await context.newPage();
  let writerCommits = 0;
  try {
    await boot(observer);
    await observer.evaluate(() => s.execute({ createNew: true }));
    await other.goto(origin);
    await observer.exposeFunction("commitDuringContinueReport", async () => {
      const committed = await other.evaluate(async vector => {
        const { openBrowserOrthogonalOutbox } = await import("/src/orthogonal_browser_outbox.js");
        const b = hex => Uint8Array.from(hex.match(/../g), byte => parseInt(byte, 16));
        const outbox = await openBrowserOrthogonalOutbox(JSON.stringify(vector.partition));
        try {
          const packet = await outbox.enqueue(b(vector.request), b(vector.authority_high), b(vector.certificate), b(vector.original));
          return { sequence: packet.sequence(), tick: (await outbox.metadata()).lastServiceTick };
        } finally { outbox.close(); }
      }, { partition, request, authority_high, certificate, original });
      assert.deepEqual(committed, { sequence: "40", tick: "300" });
      writerCommits++;
    });
    const observed = await observer.evaluate(async () => {
      const transaction = IDBDatabase.prototype.transaction, decrypt = SubtleCrypto.prototype.decrypt;
      let writes = 0, reportReads = 0, interleaved = false;
      IDBDatabase.prototype.transaction = function (...args) {
        const tx = transaction.apply(this, args);
        if (this.name === "oasis7-orthogonal-outbox-v1") {
          if (args[1] === "readwrite") tx.addEventListener("complete", () => writes++);
          else if (args[1] === "readonly" && writes === 3) reportReads++;
        }
        return tx;
      };
      SubtleCrypto.prototype.decrypt = async function (...args) {
        const plaintext = await decrypt.apply(this, args);
        // Reconcile, remember the certificate, then final Resume. After the
        // first report read of that version, commit legally in the other tab.
        if (writes === 3 && !interleaved) {
          interleaved = true;
          await globalThis.commitDuringContinueReport();
        }
        return plaintext;
      };
      try { return { result: await s.execute({}), writes, reportReads }; }
      finally {
        IDBDatabase.prototype.transaction = transaction;
        SubtleCrypto.prototype.decrypt = decrypt;
      }
    });
    assert.equal(writerCommits, 1);
    // The former split observed the old tick (100) and the newer count and
    // sequence (1/41). The report now stays on the version it first read.
    assert.deepEqual(observed, { result: { acknowledgments: 0, oldEpochRequiresProof: [],
      retained: 0, nextSequence: "40", serverTick: "100" }, writes: 3, reportReads: 1 });
    assert.deepEqual(await observer.evaluate(async () => {
      const outbox = await s.provider.openBrowserOrthogonalOutbox(s.config.partitionJson);
      try { return await outbox.continuationStatus("0"); } finally { outbox.close(); }
    }), { oldEpochRequiresProof: [], retained: 1, nextSequence: "41", serverTick: "300" });
  } finally {
    await Promise.all([other.close(), observer.close()]);
  }
});
test("valid signed mismatching original proof retains the durable original", { timeout: 15000 }, async () => {
  mode = "badproof";
  await assert.rejects(page.evaluate(() => s.execute({ createNew: true, action: s.action, maxTickExpiry: "1000" })));
  const retained = await page.evaluate(async () => { const p = await s.provider.openBrowserOrthogonalOutbox(s.config.partitionJson); try { return (await p.pending()).length; } finally { p.close(); } });
  assert.equal(sent.length, 1); assert.equal(retained, 1);
});
test("transaction abort prevents sending an unpersisted action", { timeout: 15000 }, async () => {
  await page.evaluate(() => s.execute({ createNew: true }));
  await page.evaluate(() => { globalThis.originalTransaction = IDBDatabase.prototype.transaction; IDBDatabase.prototype.transaction = function(...args) { const tx = originalTransaction.apply(this, args); if (args[1] === "readwrite") queueMicrotask(() => tx.abort()); return tx; }; });
  try { await assert.rejects(page.evaluate(() => s.execute({ action: s.action, maxTickExpiry: "1000" }))); }
  finally { await page.evaluate(() => { IDBDatabase.prototype.transaction = originalTransaction; }); }
  assert.equal(sent.length, 0);
});
test("missing state and invalid signer never perform a network request", { timeout: 15000 }, async () => {
  await assert.rejects(page.evaluate(() => s.execute({}))); assert.equal(requests, 0);
  await assert.rejects(page.evaluate(() => s.execute({ createNew: true, endpoint: "http://localhost" }))); assert.equal(requests, 0);
  await assert.rejects(page.evaluate(async () => { const { executeBrowserIntent } = await import("/src/orthogonal_browser_client.js"); return executeBrowserIntent({ ...s.config, createNew: true }, { ...s.master, publicKeyHex: "00".repeat(32) }, s.session); }));
  await assert.rejects(page.evaluate(async () => { const { executeBrowserIntent } = await import("/src/orthogonal_browser_client.js"); return executeBrowserIntent({ ...s.config, createNew: true, timeoutMs: 100 }, s.master, { ...s.session, sign: () => new Promise(() => {}) }); }));
  assert.equal(requests, 0);
  await page.evaluate(() => { globalThis.realOpen = IDBFactory.prototype.open; IDBFactory.prototype.open = () => ({}); });
  try { await assert.rejects(page.evaluate(() => s.execute({ timeoutMs: 100 }))); }
  finally { await page.evaluate(() => { IDBFactory.prototype.open = realOpen; }); }
  assert.equal(requests, 0);
});
test("bad full-world signature, oversized response and absolute timeout fail closed", { timeout: 15000 }, async () => {
  for (const fault of ["bad", "oversize", "idle"]) {
    mode = fault; await assert.rejects(page.evaluate(() => s.execute({ createNew: true, timeoutMs: 100 })));
  }
  assert.equal(sent.length, 0);
});
test("typed bridge rejects noncanonical counters, unknown action fields and wrong signer", { timeout: 15000 }, async () => {
  const refused = await page.evaluate(async () => {
    const { loadBrowserGameProtocol } = await import("/src/browser_game_protocol.js");
    const bridge = await loadBrowserGameProtocol(), signer = new bridge.OrthogonalSigner(s.config.partitionJson, s.config.certificate);
    const fails = action => { try { action(); return false; } catch { return true; } };
    try { return [fails(() => signer.control_signing_bytes("authority", "01", "0")),
      fails(() => signer.prepare_intent("00", "1000", JSON.stringify(s.action))),
      fails(() => signer.prepare_intent("40", "1000", JSON.stringify({ ...s.action, unknown: 1 }))),
      fails(() => signer.finish_control("authority", "1", "0", new Uint8Array(64)))]; }
    finally { signer.free(); }
  });
  assert.deepEqual(refused, [true, true, true, true]); assert.equal(requests, 0);
});
test("MAX nonce has typed numeric CBOR and real nonextractable WebCrypto signature", { timeout: 15000 }, async () => {
  const vector = JSON.parse(await readFile(resolve(root, "fixtures/orthogonal-control/authority-nonce-v1.json"), "utf8"));
  const result = await page.evaluate(async vector => {
    const vectorKey = await crypto.subtle.importKey("pkcs8", s.decode("302e020100300506032b657004220420" + "07".repeat(32)), "Ed25519", false, ["sign"]);
    const vectorSignature = Array.from(new Uint8Array(await crypto.subtle.sign("Ed25519", vectorKey, s.decode(vector.canonical_hex))));
    const { loadBrowserGameProtocol } = await import("/src/browser_game_protocol.js"); const bridge = await loadBrowserGameProtocol();
    const signer = new bridge.OrthogonalSigner(s.config.partitionJson, s.config.certificate);
    try {
      const bytes = signer.control_signing_bytes("authority", "18446744073709551615", "0");
      const signature = await s.master.sign(bytes); const raw = signer.finish_control("authority", "18446744073709551615", "0", signature);
      return { vectorSignature, nonce: JSON.parse(new TextDecoder().decode(raw)).request.nonce, bytes: Array.from(bytes), signature: Array.from(signature) };
    } finally { signer.free(); }
  }, vector);
  assert.equal(Buffer.from(result.vectorSignature).toString("hex"), vector.signature_hex);
  assert.equal(result.nonce, vector.request.nonce); assert.equal(result.signature.length, 64);
  // Existing independent vector and real World-bound bridge differ only in the world ID.
  assert.ok(Buffer.from(result.bytes).includes(Buffer.from("1bffffffffffffffff", "hex")));
});
