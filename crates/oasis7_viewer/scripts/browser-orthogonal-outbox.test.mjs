// Actual WASM + Chromium IndexedDB/WebCrypto. Signed fixtures are not a Host.
import assert from "node:assert/strict";
import { before, after, test } from "node:test";
import { createServer } from "node:http";
import { readFile, mkdtemp, rm, access } from "node:fs/promises";
import { resolve, join, basename } from "node:path";
import { fileURLToPath } from "node:url";
import { tmpdir } from "node:os";
import { loadPlaywright, browserExecutablePath, fullBrowserLaunchOptions } from "../../../scripts/playwright-module-loader.mjs";
import { viewerBuildPaths } from "./viewer-local-output.mjs";
const root = fileURLToPath(new URL("../../../", import.meta.url));
const wasm = process.env.OASIS7_OUTBOX_WASM_DIR ?? join(viewerBuildPaths("release").distDir, "browser-game-client");
const fixture = resolve(root, "fixtures/orthogonal-outbox/browser-v1.json");
let server, profile, origin, context, page;
const { chromium } = loadPlaywright(import.meta.url);
const chrome = browserExecutablePath(
  process.env.OASIS7_PLAYWRIGHT_CHROME_PATH ?? process.env.AGENT_BROWSER_EXECUTABLE_PATH,
);
const launch = () => chromium.launchPersistentContext(profile, { ...fullBrowserLaunchOptions(chrome), headless: true });
async function boot(target) {
  await target.goto(origin);
  await target.evaluate(async () => {
    const m = await import("/src/orthogonal_browser_outbox.js");
    const f = await (await fetch("/fixture.json")).json();
    const b = s => Uint8Array.from(s.match(/../g), v => parseInt(v, 16));
    const { loadBrowserGameProtocol } = await import("/src/browser_game_protocol.js");
    const core = (await loadBrowserGameProtocol()).OutboxState;
    const scope = core.canonical_partition(JSON.stringify(f.partition));
    globalThis.w = { m, f, b, scope, request: b(f.request), cert: b(f.certificate) };
    w.db = async (change, key = `outbox:${scope}`) => {
      const db = await new Promise((ok, no) => { const r = indexedDB.open("oasis7-orthogonal-outbox-v1", 1); r.onsuccess = () => ok(r.result); r.onerror = () => no(r.error); });
      try { return await new Promise((ok, no) => {
        const tx = db.transaction("records", change ? "readwrite" : "readonly", { durability: "strict" });
        const store = tx.objectStore("records"), request = store.get(key); let result;
        request.onsuccess = () => { result = request.result; if (change) { result = change(result); if (result === undefined) store.delete(key); else store.put(result, key); } };
        tx.oncomplete = () => ok(result); tx.onabort = () => no(tx.error);
      }); } finally { db.close(); }
    };
    w.create = async (resume = "resume_initial") => { globalThis.p = await m.createBrowserOrthogonalOutbox(scope, "0", w.request, b(f[resume])); };
    w.send = (index = 0, authority = "authority") => p.enqueue(w.request, b(f[authority]), w.cert, b(f.packets[index]));
    w.refused = async (action, code) => { try { await action(); throw Error("unexpected success"); } catch (error) { if (error.code !== code) throw error; } };
  });
}
async function reset() {
  for (const tab of context.pages()) if (tab !== page) await tab.close();
  await page.evaluate(async () => {
    globalThis.p?.close();
    await new Promise((ok, no) => { const r = indexedDB.deleteDatabase("oasis7-orthogonal-outbox-v1"); r.onsuccess = ok; r.onerror = r.onblocked = () => no(Error("database not closed")); });
  });
}
before(async () => {
  await access(join(wasm, "oasis7_browser_game_client_bg.wasm"));
  const files = new Map(["orthogonal_browser_outbox.js", "browser_game_protocol.js", "browser_game_identity.js"]
    .map(name => [name, resolve(root, "crates/oasis7_viewer/software_safe_src", name)]));
  for (const name of ["oasis7_browser_game_client.js", "oasis7_browser_game_client_bg.wasm"]) files.set(name, join(wasm, name));
  server = createServer(async (request, response) => {
    const path = new URL(request.url, "http://localhost").pathname;
    if (path === "/") { response.end("<!doctype html><title>Outbox contract</title>"); return; }
    const file = path === "/fixture.json" ? fixture : files.get(basename(path));
    if (!file) { response.writeHead(404).end(); return; }
    try { response.setHeader("Content-Type", file.endsWith(".wasm") ? "application/wasm" : file.endsWith(".json") ? "application/json" : "text/javascript"); response.end(await readFile(file)); }
    catch { response.writeHead(500).end(); }
  });
  await new Promise(ok => server.listen(0, "127.0.0.1", ok));
  origin = `http://127.0.0.1:${server.address().port}`;
  profile = await mkdtemp(join(tmpdir(), "o7-outbox-"));
  context = await launch(); page = await context.newPage(); await boot(page);
});
after(async () => {
  await context?.close();
  if (server) await new Promise(ok => server.close(ok));
  if (profile) await rm(profile, { recursive: true, force: true });
});
test("strict commit, browser restart and exact per-original proof reconciliation", { timeout: 120000 }, async () => {
  await page.evaluate(async () => {
    await w.create();
    const packet = await w.send();
    if (!w.m.isBrowserDurablePacket(packet) || packet.sequence() !== "40") throw Error("not durable");
    const changed = packet.original(); changed[0] ^= 1;
    if (packet.original()[0] !== w.b(w.f.packets[0])[0]) throw Error("mutable original");
    if (w.m.isBrowserDurablePacket(Object.create(packet))) throw Error("forged packet");
    await p.rememberCertificate(w.request, w.b(w.f.authority), w.cert);
    await p.setCursor("opaque-cursor"); p.close();
  });
  await context.close(); context = await launch(); page = await context.newPage(); await boot(page);
  const result = await page.evaluate(async () => {
    globalThis.p = await w.m.openBrowserOrthogonalOutbox(w.scope);
    const saved = await p.pending();
    if (saved.length !== 1 || !saved[0].original().every((v, i) => v === w.b(w.f.packets[0])[i])) throw Error("restart changed original");
    if ((await p.metadata()).cursor !== "opaque-cursor") throw Error("lost cursor");
    await w.refused(() => w.create(), "outbox_conflict");
    await w.refused(() => p.enqueue(w.b("ff"), w.b(w.f.authority), w.cert, w.b(w.f.packets[1])), "outbox_invalid");
    await w.send(1); await w.send(2); // Expired 41 remains an immutable pending original.
    const counts = [(await p.pending()).length];
    for (const name of ["resume_bare", "resume_partial", "resume_complete"]) {
      await p.reconcile("0", w.request, w.b(w.f[name])); counts.push((await p.pending()).length);
    }
    return { counts, next: await p.nextSequence("0") };
  });
  assert.deepEqual(result, { counts: [3, 3, 2, 0], next: "43" });
});
test("64 exact 4096-byte originals, bounded ciphertext and full u64 strings", { timeout: 120000 }, async () => {
  await reset();
  const result = await page.evaluate(async () => {
    await w.create();
    for (let i = 0; i < 64; i++) await w.send(i);
    await w.refused(() => w.send(64), "outbox_backpressure");
    const before = await w.db();
    const { loadBrowserGameProtocol } = await import("/src/browser_game_protocol.js");
    const prototype = (await loadBrowserGameProtocol()).OutboxState.prototype;
    const pendingJson = prototype.pending_json;
    let metadataReads = 0, pending;
    // Count WASM calls, not timing on a particular browser runner.
    prototype.pending_json = function () { metadataReads++; return pendingJson.call(this); };
    try { pending = await p.pending(); }
    finally { prototype.pending_json = pendingJson; }

    const equalBytes = (actual, expected) => actual.length === expected.length
      && actual.every((byte, index) => byte === expected[index]);
    const intact = pending.every((packet, index) => {
      const original = packet.original();
      return w.m.isBrowserDurablePacket(packet) && packet.epoch() === 0
        && packet.sequence() === String(40 + index) && original.length === 4096
        && equalBytes(original, w.b(w.f.packets[index]))
        && equalBytes(packet.certificate(), w.cert);
    });
    const stored = await w.db();
    return { count: pending.length, intact, metadataReads, size: stored.sealed.length,
      unchanged: equalBytes(before.sealed, stored.sealed), next: await p.nextSequence("0") };
  });
  assert.equal(result.count, 64);
  assert.equal(result.intact, true);
  assert.equal(result.metadataReads, 1);
  assert.equal(result.unchanged, true);
  assert(result.size < 1048576); assert.equal(result.next, "104");
  await reset();
  assert.deepEqual(await page.evaluate(async () => {
    await w.create("resume_max");
    const before = await w.db();
    const status = await p.continuationStatus("0");
    await p.continuationStatus("0");
    await w.refused(() => p.continuationStatus("1"), "outbox_recovery_required");
    const after = await w.db();
    return { status, unchanged: before.sealed.toString() === after.sealed.toString(),
      next: await p.nextSequence("0"), tick: (await p.metadata()).lastServiceTick };
  }), { status: { oldEpochRequiresProof: [], retained: 0, nextSequence: undefined, serverTick: "18446744073709551615" },
    unchanged: true, next: undefined, tick: "18446744073709551615" });
});
test("two independent tabs cannot commit different originals at the same sequence", { timeout: 120000 }, async () => {
  await reset(); await page.evaluate(() => w.create());
  const other = await context.newPage(); await boot(other);
  await other.evaluate(async () => { globalThis.p = await w.m.openBrowserOrthogonalOutbox(w.scope); });
  const results = await Promise.all([page, other].map((tab, index) => tab.evaluate(async index => {
    try { const packet = await p.enqueue(w.request, w.b(w.f.authority), w.cert, w.b(index ? w.f.conflict : w.f.packets[0])); return w.m.isBrowserDurablePacket(packet); }
    catch (error) { if (error.code !== "outbox_conflict") throw error; return false; }
  }, index)));
  assert.equal(results.filter(Boolean).length, 1);
  assert.deepEqual(await page.evaluate(async () => ({ count: (await p.pending()).length, next: await p.nextSequence("0") })), { count: 1, next: "41" });
  await other.evaluate(() => p.close()); await other.close();
});
test("duplicate retry persists the higher service tick across reopen", async () => {
  await reset();
  await page.evaluate(async () => {
    await w.create(); await w.send(); await w.send(0, "authority_high"); p.close();
    globalThis.p = await w.m.openBrowserOrthogonalOutbox(w.scope);
    if ((await p.metadata()).lastServiceTick !== "300") throw Error("duplicate tick lost");
    await w.refused(() => w.send(0, "authority_low"), "outbox_invalid");
  });
});
test("aborted and unknown transactions never publish a packet; reopen authenticates the winner", { timeout: 120000 }, async () => {
  await reset();
  await page.evaluate(async () => {
    await w.create();
    const put = IDBObjectStore.prototype.put;
    IDBObjectStore.prototype.put = function (...args) { const result = put.apply(this, args); this.transaction.abort(); return result; };
    try { await w.refused(() => w.send(), "outbox_storage_aborted"); } finally { IDBObjectStore.prototype.put = put; }
    if ((await p.pending()).length) throw Error("aborted record visible");
    const descriptor = Object.getOwnPropertyDescriptor(IDBTransaction.prototype, "oncomplete"); let drop = true;
    Object.defineProperty(IDBTransaction.prototype, "oncomplete", { ...descriptor, set(handler) {
      if (this.mode === "readwrite" && drop) { drop = false; descriptor.set.call(this, () => {}); } else descriptor.set.call(this, handler);
    } });
    try { await w.refused(() => w.send(), "outbox_storage_unknown"); } finally { Object.defineProperty(IDBTransaction.prototype, "oncomplete", descriptor); }
    await w.refused(() => p.pending(), "outbox_recovery_required"); p.close();
    globalThis.p = await w.m.openBrowserOrthogonalOutbox(w.scope);
    if ((await p.pending()).length !== 1 || await p.nextSequence("0") !== "41") throw Error("unknown commit lost");
  });
});
test("corrupt records and copied partitions are preserved and refused", { timeout: 120000 }, async () => {
  await reset();
  await page.evaluate(async () => {
    await w.create(); p.close(); const original = await w.db();
    for (const damage of [v => { v.sealed[0] = 2; return v; }, v => { v.sealed[v.sealed.length - 1] ^= 1; return v; },
      v => { delete v.key; return v; }, v => ({ ...v, unknown: true }), () => undefined]) {
      await w.db(() => structuredClone(original)); await w.db(damage);
      const before = await w.db();
      await w.refused(() => w.m.openBrowserOrthogonalOutbox(w.scope), "outbox_recovery_required");
      const after = await w.db();
      if (before?.sealed?.toString() !== after?.sealed?.toString() || Boolean(before?.key) !== Boolean(after?.key)) throw Error("healed corruption");
    }
    await w.db(() => original);
    const partition = JSON.parse(w.scope); partition.world.genesis_digest = "other-genesis";
    const { loadBrowserGameProtocol } = await import("/src/browser_game_protocol.js");
    const different = (await loadBrowserGameProtocol()).OutboxState.canonical_partition(JSON.stringify(partition));
    await w.db(() => original, `outbox:${different}`);
    await w.refused(() => w.m.openBrowserOrthogonalOutbox(different), "outbox_recovery_required");
  });
});
