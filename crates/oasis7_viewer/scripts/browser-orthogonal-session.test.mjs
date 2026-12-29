// Real Chrome WebCrypto/IDB/HTTP through the public lifecycle and durable sender.
import assert from "node:assert/strict";
import { before, after, beforeEach, test } from "node:test";
import { createServer } from "node:http";
import { spawnSync } from "node:child_process";
import { access, readFile, mkdtemp, rm } from "node:fs/promises";
import { resolve, join, basename } from "node:path";
import { fileURLToPath } from "node:url";
import { tmpdir } from "node:os";
import { loadPlaywright, browserExecutablePath, fullBrowserLaunchOptions } from "../../../scripts/playwright-module-loader.mjs";
import { viewerBuildPaths } from "./viewer-local-output.mjs";
const root = fileURLToPath(new URL("../../../", import.meta.url));
const wasm = process.env.OASIS7_OUTBOX_WASM_DIR ?? join(viewerBuildPaths("release").distDir, "browser-game-client");
const binary = process.env.OASIS7_BROWSER_SESSION_FIXTURE ?? resolve(root, "target/debug/examples/orthogonal_session_fixture");
function fixture(input) {
  const child = spawnSync(binary, [], { input: JSON.stringify(input), encoding: "utf8", timeout: 10000, maxBuffer: 131072 });
  assert.equal(child.status, 0, child.stderr); return JSON.parse(child.stdout);
}
let account, lookups, submitted, replayPolicy, guardReads;
let context, page, server, profile, origin, partition, certificate, nextEpoch, active, mode, history, requests, originals, records, resumeEpochs;
const { chromium } = loadPlaywright(import.meta.url);
async function boot(createNew = true) {
  await page.goto(origin);
  await page.evaluate(async ({ partition, createNew }) => {
    const identity = await import("/src/browser_game_identity.js");
    const { openBrowserDelegatedSession } = await import("/src/orthogonal_browser_session.js");
    const raw = Uint8Array.from(("302e020100300506032b657004220420" + "09".repeat(32)).match(/../g), x => parseInt(x, 16));
    const privateKey = await crypto.subtle.importKey("pkcs8", raw, "Ed25519", false, ["sign"]);
    const master = { publicKeyHex: partition.actor.map(x => x.toString(16).padStart(2, "0")).join(""),
      sign: async bytes => new Uint8Array(await crypto.subtle.sign("Ed25519", privateKey, bytes)) };
    const { loadBrowserGameProtocol } = await import("/src/browser_game_protocol.js");
    const canonical = (await loadBrowserGameProtocol()).OutboxState.canonical_partition(JSON.stringify(partition));
    globalThis.sessionCommits = []; globalThis.strictRequests = 0;
    const makeDatabase = (mode = "strict") => ({ open(...args) {
      const request = indexedDB.open(...args);
      request.addEventListener("success", () => {
        const database = request.result, transaction = database.transaction.bind(database);
        database.transaction = (stores, access, settings) => {
          if (access === "readwrite") {
            if (settings?.durability !== "strict") throw new Error("strict durability was not requested");
            globalThis.strictRequests++;
          }
          const tx = transaction(stores, access, access === "readwrite" && mode === "relaxed" ? { durability: "relaxed" } : settings);
          if (access === "readwrite") {
            const objectStore = tx.objectStore.bind(tx); let original;
            tx.objectStore = name => {
              const store = objectStore(name), put = store.put.bind(store);
              store.put = (value, key) => {
                if (value.pending) original = Array.from(value.pending.original, b => b.toString(16).padStart(2, "0")).join("");
                return put(value, key);
              };
              return store;
            };
            tx.addEventListener("complete", () => { if (original) globalThis.sessionCommits.push(original); });
            if (mode === "abort") tx.abort();
          }
          return tx;
        };
      });
      return request;
    } });
    const realFetch = globalThis.fetch.bind(globalThis);
    globalThis.fetch = (url, init) => {
      if (["/delegate", "/revoke"].some(suffix => String(url).endsWith(suffix))) {
        const raw = Array.from(init.body, b => b.toString(16).padStart(2, "0")).join("");
        if (!globalThis.sessionCommits.includes(raw)) throw new Error("POST preceded actual strict oncomplete");
      }
      return realFetch(url, init);
    };
    const db = identity.createBrowserGameDatabase(), config = { endpoint: location.origin, partitionJson: canonical, timeoutMs: 5000 };
    const storeKey = `orthogonal-session:${canonical}`;
    const ownerScope = JSON.stringify([partition.world.world_id, partition.world.genesis_digest, "player"]);
    globalThis.persistOwner = () => db.update("canonical-owner:" + ownerScope, () => ({
      schema: 1, privateKey, scopeKey: ownerScope, publicKeyHex: master.publicKeyHex,
    }));
    // A completed readonly reload is the committed baseline for exact retries.
    const persisted = await db.get(storeKey);
    if (persisted?.pending) globalThis.sessionCommits.push(Array.from(persisted.pending.original, b => b.toString(16).padStart(2, "0")).join(""));
    const options = { createNew, indexedDB: makeDatabase() };
    const open = (changes = {}, extra = {}) => openBrowserDelegatedSession({ ...config, ...changes }, master, { ...options, ...extra });
    globalThis.s = { master, config, db, storeKey, open, makeDatabase, session: await open(),
      register: { lifetimeTicks: "1000", scopeMask: "1", maxQuotaSpend: "10000" },
      action: { action_id: "move", target_agent_id: "agent", actor_agent_id: null, player_id: "p", public_key: null, auth: null } };
  }, { partition, createNew });
}
const continueSaved = () => page.evaluate(async () => {
  const { continueBrowserOutbox } = await import("/src/browser_orthogonal_recovery.js");
  return continueBrowserOutbox(new AbortController().signal);
});
const continueFailureCode = () => page.evaluate(async () => {
  const { continueBrowserOutbox } = await import("/src/browser_orthogonal_recovery.js");
  try { await continueBrowserOutbox(new AbortController().signal); }
  catch (error) { return error.code; }
  throw new Error("unexpected Continue success");
});
before(async () => {
  await access(binary); await access(join(wasm, "oasis7_browser_game_client_bg.wasm")); partition = fixture({});
  const names = ["orthogonal_browser_session.js", "orthogonal_browser_control.js", "orthogonal_browser_client.js",
    "orthogonal_browser_outbox.js", "browser_game_identity.js", "browser_game_protocol.js",
    "browser_orthogonal_recovery.js", "browser_legacy_run_guard.js",
    "viewer_runtime_config_module.js", "viewer_runtime_config_policy.js"];
  const files = new Map(names.map(n => [n, resolve(root, "crates/oasis7_viewer/software_safe_src", n)]));
  for (const n of ["oasis7_browser_game_client.js", "oasis7_browser_game_client_bg.wasm"]) files.set(n, join(wasm, n));
  server = createServer(async (request, response) => {
    try {
      const path = new URL(request.url, "http://localhost").pathname;
      if (path.startsWith("/v1/agent-client/")) {
        assert.equal(request.method, "GET");
        response.setHeader("content-type", "application/json");
        assert.equal(path, "/v1/agent-client/capabilities");
        guardReads++;
        if (replayPolicy === "unknown") { response.writeHead(503).end(); return; }
        if (replayPolicy === "switch") account = "other";
        response.end(JSON.stringify(["disabled", "switch"].includes(replayPolicy)
          ? { ok: true, enabled: false, authenticated: false, executor_available: false, reason: "deployment_unavailable", presets: [] }
          : { ok: true, enabled: true, authenticated: true, legacy_execution_policy: replayPolicy }));
        return;
      }
      if (!path.startsWith("/v1/")) {
        if (path === "/") {
          const config = { deploymentMode: "hosted_public_join", viewerWsEndpoint: "wss://game.example/ws",
            orthogonalContinue: { world: partition.world, servicePublicKey: partition.service } };
          response.setHeader("content-type", "text/html");
          response.end(`<!doctype html><title>Session lifecycle</title><script type="application/json" id="oasis7-viewer-runtime-config">${JSON.stringify(config)}</script>`);
          return;
        }
        if (path === "/api/public/hosted-account/v2/session") {
          lookups++;
          response.setHeader("content-type", "application/json");
          response.end(JSON.stringify({ api_version: 2, ok: true, authentication: { state: "authenticated" },
            account: { account_id: mode === "switch" && lookups > 1 ? "other" : account } }));
          return;
        }
        const file = files.get(basename(path)); if (!file) { response.writeHead(404).end(); return; }
        response.setHeader("content-type", file.endsWith(".wasm") ? "application/wasm" : "text/javascript"); response.end(await readFile(file)); return;
      }
      const kind = path.endsWith("intents") ? "intent" : path.split("/").at(-1);
      const chunks = []; for await (const chunk of request) chunks.push(chunk);
      const raw = ["delegate", "revoke", "intent"].includes(kind) ? Buffer.concat(chunks).toString("hex") : request.headers["x-oasis7-signed-request"];
      requests.push(kind);
      if (kind === "intent") submitted.push(raw);
      if (["delegate", "revoke"].includes(kind)) {
        assert.equal(request.method, "POST"); assert.equal(request.headers["content-type"], "application/octet-stream");
        assert.equal(Number(request.headers["content-length"]), raw.length / 2); assert.equal(request.headers["transfer-encoding"], undefined);
        const persisted = await page.evaluate(async () => { const r = await s.db.get(s.storeKey); return {
          raw: Array.from(r.pending.original, b => b.toString(16).padStart(2, "0")).join(""), extractable: r.pending.key.privateKey.extractable }; });
        assert.equal(persisted.raw, raw, "HTTP must follow IDB commit"); assert.equal(persisted.extractable, false);
        originals.push(raw);
      }
      if (kind === "view") {
        assert.equal(request.method, "GET");
        assert.equal(path, "/v1/world/view");
        assert.equal(request.headers["x-oasis7-session-certificate"], certificate);
      }
      const cert = ["resume", "intent", "view"].includes(kind) ? request.headers["x-oasis7-session-certificate"] : certificate;
      let rows = kind === "intent" ? [raw] : [...records];
      if (mode === "bare" && kind === "resume") rows = [];
      let result = fixture({ kind, request: raw, certificate: cert, records: rows, nextEpoch, active, tick: mode === "expired" ? "1101" : "100",
        repeated: history.has(raw), damage: ["epoch", "actor"].includes(mode) && ["delegate", "revoke"].includes(kind) ? mode : mode === "digest" ? mode : null });
      if (kind === "resume") resumeEpochs.push(result.payload.result.value.session_epoch);
      if (kind === "delegate" && !history.has(raw)) { certificate = raw; active = true; nextEpoch++; }
      if (kind === "revoke" && !history.has(raw)) active = false;
      // A socket reset can make Chromium retry the initial POST itself. Keep
      // the lost-response case above the replay test separate from this 503.
      if (kind === "intent" && mode === "intent-unavailable") { response.writeHead(503).end(); return; }
      if (kind === "intent" && mode !== "lost-intent") records.add(raw);
      if (kind === "delegate" || kind === "revoke") history.set(raw, result);
      if (mode === `lost-${kind}`) { request.socket.destroy(); return; }
      if (mode === "oversize" && kind === "delegate") { response.end("x".repeat(65537)); return; }
      if (mode === "tamper" && ["delegate", "view"].includes(kind)) result.payload.world.world_id = "another";
      if (mode === "unknown" && kind === "delegate") result.extra = true;
      if (mode === "idle" && kind === "delegate") await new Promise(ok => setTimeout(ok, 1500));
      response.setHeader("content-type", "application/json"); response.end(JSON.stringify(result));
    } catch (error) { console.error(error); response.writeHead(500).end(String(error)); }
  });
  await new Promise(ok => server.listen(0, "127.0.0.1", ok)); origin = `http://127.0.0.1:${server.address().port}`;
  profile = await mkdtemp(join(tmpdir(), "o7-browser-session-"));
  const executable = browserExecutablePath(process.env.OASIS7_PLAYWRIGHT_CHROME_PATH ?? process.env.AGENT_BROWSER_EXECUTABLE_PATH);
  context = await chromium.launchPersistentContext(profile, { ...fullBrowserLaunchOptions(executable), headless: true }); page = await context.newPage();
});
beforeEach(async () => {
  account = "player"; lookups = 0; submitted = []; replayPolicy = "disabled"; guardReads = 0;
  certificate = null; nextEpoch = 0; active = false; mode = "normal"; history = new Map(); requests = []; originals = []; records = new Set(); resumeEpochs = [];
  await page.goto(origin);
  await page.evaluate(async () => {
    for (const name of ["oasis7-browser-game-v1", "oasis7-orthogonal-outbox-v1"]) await new Promise((ok, no) => {
      const r = indexedDB.deleteDatabase(name); r.onsuccess = ok; r.onerror = r.onblocked = no;
    });
  });
  await boot();
});
after(async () => { await context?.close(); await new Promise(ok => server?.close(ok)); if (profile) await rm(profile, { recursive: true, force: true }); });
test("register, recover, action and revoke use durable non-extractable session keys", { timeout: 20000 }, async () => {
  const result = await page.evaluate(() => s.session.register(s.register)); assert.equal(result.epoch, "0");
  const action = await page.evaluate(() => s.session.execute(s.action, "1000")); assert.equal(action.retained, 0);
  await boot(false); assert.equal((await page.evaluate(() => s.session.recover())).registered, true);
  assert.equal((await page.evaluate(() => s.session.revoke())).revoked, true);
  assert.equal((await page.evaluate(() => s.session.recover())).registered, false);
  assert.ok(requests.includes("intent")); assert.ok(requests.includes("revoke"));
});
test("unknown registration reopens and retransmits the exact persisted certificate", { timeout: 20000 }, async () => {
  mode = "lost-delegate"; await assert.rejects(page.evaluate(() => s.session.register(s.register)));
  assert.ok(originals.length); const original = originals[0];
  await boot(false); mode = "normal";
  const retried = await page.evaluate(() => s.session.register(s.register));
  assert.equal(retried.registered, true); assert.equal(retried.recoveredOriginal, true);
  assert.equal(retried.epoch, "0");
  assert.ok(originals.length >= 2); assert.ok(originals.every(v => v === original));
});
test("unknown revoke retries the durable original without erasing stored intents", { timeout: 20000 }, async () => {
  await page.evaluate(() => s.session.register(s.register)); mode = "bare";
  assert.equal((await page.evaluate(() => s.session.execute(s.action, "1000"))).retained, 1);
  mode = "lost-revoke"; await assert.rejects(page.evaluate(() => s.session.revoke()));
  const original = originals.at(-1); await boot(false); mode = "normal";
  await page.evaluate(async () => { await persistOwner(); });
  const beforeContinue = requests.length;
  assert.equal(await continueFailureCode(), "revoke_pending");
  assert.equal(requests.length, beforeContinue);
  // Another legitimate master registration advanced the registry after the lost revoke.
  certificate = await page.evaluate(async () => {
    const { loadBrowserGameProtocol } = await import("/src/browser_game_protocol.js");
    const bridge = new (await loadBrowserGameProtocol()).OrthogonalSession(s.config.partitionJson);
    try { const record = await s.db.get(s.storeKey), info = JSON.parse(bridge.certificate_metadata(record.current.certificate));
      const raw = bridge.prepare_certificate(info.sessionKey, 3, "100", "1100", "1", "10000");
      return Array.from(bridge.finish_certificate(raw, await s.master.sign(bridge.certificate_signing_bytes(raw))), b => b.toString(16).padStart(2, "0")).join("");
    } finally { bridge.free(); }
  });
  nextEpoch = 4; active = true;
  assert.equal((await page.evaluate(() => s.session.recover())).registered, false);
  assert.equal(active, true); assert.equal(nextEpoch, 4);
  assert.equal(originals.at(-1), original);
  const retained = await page.evaluate(async () => { const { openBrowserOrthogonalOutbox } = await import("/src/orthogonal_browser_outbox.js");
    const p = await openBrowserOrthogonalOutbox(s.config.partitionJson); try { return (await p.pending()).length; } finally { p.close(); } });
  assert.equal(retained, 1);
});
test("valid service signatures with wrong operation actor or epoch retain pending originals", { timeout: 20000 }, async () => {
  for (const damage of ["epoch", "actor"]) {
    mode = damage; await assert.rejects(page.evaluate(() => s.session.register(s.register)));
    const pending = await page.evaluate(async () => (await s.db.get(s.storeKey)).pending !== null); assert.equal(pending, true);
    mode = "normal"; assert.equal((await page.evaluate(() => s.session.recover())).registered, true);
    await page.evaluate(() => s.session.revoke());
  }
});
test("malformed, tampered and oversized replies never activate a session", { timeout: 20000 }, async () => {
  for (const damage of ["unknown", "tamper", "oversize"]) {
    mode = damage; await assert.rejects(page.evaluate(() => s.session.register(s.register)));
    assert.equal(await page.evaluate(async () => (await s.db.get(s.storeKey)).current), null);
    mode = "normal"; assert.equal((await page.evaluate(() => s.session.recover())).registered, true);
    await page.evaluate(() => s.session.revoke());
  }
});
test("failed real IDB transaction cannot emit a delegate", { timeout: 10000 }, async () => {
  await assert.rejects(page.evaluate(async () => {
    const bad = await s.open({}, { indexedDB: s.makeDatabase("abort") }); await bad.register(s.register);
  }));
  assert.deepEqual(requests, ["authority"]);
});
test("absolute deadline and close during signing retain originals and stop later network", { timeout: 10000 }, async () => {
  mode = "idle";
  await assert.rejects(page.evaluate(async () => { const p = await s.open({ timeoutMs: 500 }); await p.register(s.register); }));
  assert.ok(requests.includes("delegate"));
  assert.equal(await page.evaluate(async () => (await s.db.get(s.storeKey)).pending !== null), true);
  mode = "normal"; await page.evaluate(() => s.session.recover());
  const before = requests.length;
  await assert.rejects(page.evaluate(async () => { const { openBrowserDelegatedSession } = await import("/src/orthogonal_browser_session.js");
    let entered; const ready = new Promise(ok => entered = ok); let release;
    const delay = new Promise(ok => release = ok), owner = { ...s.master, sign: async raw => { entered(); await delay; return s.master.sign(raw); } };
    const p = await openBrowserDelegatedSession(s.config, owner, { indexedDB: s.makeDatabase() });
    const work = p.recover(); await ready; p.close(); release(); await work;
  }));
  assert.equal(requests.length, before);
});
test("multitab revision conflicts prevent a losing key from becoming sendable", { timeout: 20000 }, async () => {
  const result = await page.evaluate(async () => {
    const { openBrowserDelegatedSession } = await import("/src/orthogonal_browser_session.js");
    let count = 0, release; const barrier = new Promise(ok => release = ok);
    const owner = { ...s.master, sign: async raw => {
      if (new TextDecoder().decode(raw.subarray(0, 28)) === "oasis7.session_delegation.v1") {
        if (++count === 2) release(); await barrier;
      }
      return s.master.sign(raw);
    } };
    const left = await openBrowserDelegatedSession(s.config, owner, { indexedDB: s.makeDatabase() });
    const right = await openBrowserDelegatedSession(s.config, owner, { indexedDB: s.makeDatabase() });
    return Promise.allSettled([left.register(s.register), right.register(s.register)]).then(rows => rows.map(v => v.status));
  });
  assert.ok(result.includes("fulfilled")); assert.ok(result.includes("rejected"));
  assert.equal(new Set(originals).size, 1);
  assert.equal((await page.evaluate(() => s.session.recover())).registered, true);
});
test("fresh authority digest mismatch blocks action before durable intent publication", { timeout: 10000 }, async () => {
  await page.evaluate(() => s.session.register(s.register)); mode = "digest";
  const before = requests.filter(v => v === "intent").length;
  await assert.rejects(page.evaluate(() => s.session.execute(s.action, "1000")));
  assert.equal(requests.filter(v => v === "intent").length, before);
  mode = "normal"; assert.equal((await page.evaluate(() => s.session.recover())).registered, true);
});
test("corrupt identity state and missing existing state fail without network or replacement", { timeout: 10000 }, async () => {
  await page.evaluate(async () => { await s.db.update(s.storeKey, value => ({ ...value, revision: -1 })); });
  await assert.rejects(page.evaluate(() => s.open())); assert.deepEqual(requests, []);
  assert.equal(await page.evaluate(async () => (await s.db.get(s.storeKey)).revision), -1);
  await assert.rejects(page.evaluate(async () => {
    const { openBrowserDelegatedSession } = await import("/src/orthogonal_browser_session.js");
    const part = JSON.parse(s.config.partitionJson); part.world.genesis_digest += "-other";
    await openBrowserDelegatedSession({ ...s.config, partitionJson: JSON.stringify(part) }, s.master, {});
  }));
  assert.deepEqual(requests, []);
});
test("typed bootstrap preserves MAX numeric CBOR and rejects weak keys, counters and revoke overflow", { timeout: 10000 }, async () => {
  const result = await page.evaluate(async () => {
    const { loadBrowserGameProtocol } = await import("/src/browser_game_protocol.js"), bridge = await loadBrowserGameProtocol();
    const bootstrap = new bridge.OrthogonalSession(s.config.partitionJson), zero = new Uint8Array(64);
    try {
      const bytes = bootstrap.authority_signing_bytes("18446744073709551615");
      const raw = bootstrap.finish_authority("18446744073709551615", await s.master.sign(bytes));
      const nonce = JSON.parse(new TextDecoder().decode(raw)).request.nonce;
      const part = JSON.parse(s.config.partitionJson); part.actor = [1, ...Array(31).fill(0)];
      const weak = new bridge.OrthogonalSession(JSON.stringify(part));
      const refused = [];
      for (const run of [() => bootstrap.authority_signing_bytes("01"), () => bootstrap.authority_signing_bytes("0"),
        () => bootstrap.authority_signing_bytes("18446744073709551616"), () => bootstrap.prepare_revocation(0xffffffff, "1"),
        () => bootstrap.prepare_revocation(1, "0"), () => weak.finish_authority("1", Uint8Array.from([1, ...Array(63).fill(0)])),
        () => bootstrap.finish_authority("1", zero)]) {
        try { run(); refused.push(false); } catch { refused.push(true); }
      }
      weak.free(); return { nonce, bytes: Array.from(bytes), refused };
    } finally { bootstrap.free(); }
  });
  assert.equal(result.nonce, "18446744073709551615");
  assert.ok(Buffer.from(result.bytes).includes(Buffer.from("1bffffffffffffffff", "hex")));
  assert.deepEqual(result.refused, Array(7).fill(true)); assert.deepEqual(requests, []);
});
async function observePacketCopies(operation) {
  return page.evaluate(async name => {
    const { loadBrowserGameProtocol } = await import("/src/browser_game_protocol.js");
    const prototype = (await loadBrowserGameProtocol()).OutboxState.prototype;
    const original = prototype.original, certificate = prototype.packet_certificate;
    let originals = 0, certificates = 0;
    prototype.original = function (index) { originals++; return original.call(this, index); };
    prototype.packet_certificate = function (index) { certificates++; return certificate.call(this, index); };
    try {
      const result = name === "recover" ? await s.session.recover() : await s.session.register(s.register);
      return { result, originals, certificates };
    } finally {
      prototype.original = original;
      prototype.packet_certificate = certificate;
    }
  }, operation);
}

test("rekey retains an unproven old epoch without copying it and refuses to skip it for a new action", { timeout: 15000 }, async () => {
  await page.evaluate(() => s.session.register(s.register)); mode = "bare";
  assert.equal((await page.evaluate(() => s.session.execute(s.action, "1000"))).retained, 1);
  const packet = await page.evaluate(async () => { const { openBrowserOrthogonalOutbox } = await import("/src/orthogonal_browser_outbox.js");
    const p = await openBrowserOrthogonalOutbox(s.config.partitionJson); try { const [v] = await p.pending();
      return { epoch: v.epoch(), original: Array.from(v.original()), certificate: Array.from(v.certificate()) }; } finally { p.close(); } });
  const intentCount = requests.filter(v => v === "intent").length;
  const replayed = await observePacketCopies("recover");
  assert.equal(replayed.result.recovery.retained, 1);
  assert.deepEqual([replayed.originals, replayed.certificates], [1, 1]);
  assert.equal(requests.filter(v => v === "intent").length, intentCount + 1);
  assert.deepEqual([...records], [Buffer.from(packet.original).toString("hex")]);

  const proofStart = resumeEpochs.length;
  const { result: registered, originals: copiedOriginals, certificates: copiedCertificates } = await observePacketCopies("register");
  assert.equal(registered.epoch, "1"); assert.equal(registered.recovery.retained, 1);
  assert.deepEqual(registered.recovery.oldEpochRequiresProof, ["0"]);
  assert.deepEqual(resumeEpochs.slice(proofStart), [1, 0, 1]);
  assert.deepEqual([copiedOriginals, copiedCertificates], [0, 0]);
  assert.equal(requests.filter(v => v === "intent").length, intentCount + 1);
  const before = requests.filter(v => v === "intent").length;
  await assert.rejects(page.evaluate(() => s.session.execute(s.action, "1000")));
  assert.equal(requests.filter(v => v === "intent").length, before);
  const after = await page.evaluate(async () => { const { openBrowserOrthogonalOutbox } = await import("/src/orthogonal_browser_outbox.js");
    const p = await openBrowserOrthogonalOutbox(s.config.partitionJson); try { const [v] = await p.pending();
      return { epoch: v.epoch(), original: Array.from(v.original()), certificate: Array.from(v.certificate()) }; } finally { p.close(); } });
  assert.deepEqual(after, packet);
  await page.evaluate(async () => { await persistOwner(); });
  assert.equal(await continueSaved(), "old_epoch_proof");
  assert.equal(guardReads, 0);
  assert.equal(requests.filter(v => v === "intent").length, before);
});

test("expired effective authority forbids action while master revocation still matches its stored row", { timeout: 10000 }, async () => {
  await page.evaluate(() => s.session.register(s.register)); mode = "expired";
  const before = requests.filter(v => v === "intent").length;
  await assert.rejects(page.evaluate(() => s.session.execute(s.action, "1200")));
  assert.equal(requests.filter(v => v === "intent").length, before);
  assert.equal((await page.evaluate(() => s.session.revoke())).revoked, true);
  assert.equal((await page.evaluate(() => s.session.recover())).registered, false);
});

test("real relaxed durability fallback is rejected before a delegate can leave", { timeout: 10000 }, async () => {
  await assert.rejects(page.evaluate(async () => {
    const fallback = await s.open({}, { indexedDB: s.makeDatabase("relaxed") }); await fallback.register(s.register);
  }));
  assert.deepEqual(requests, ["authority"]);
  assert.equal(await page.evaluate(async () => (await s.db.get(s.storeKey)).pending), null);
  assert.ok(await page.evaluate(() => globalThis.strictRequests) > 0);
});
test("existing owner and executor identity APIs retain their key scopes and signatures", { timeout: 10000 }, async () => {
  const result = await page.evaluate(async () => {
    const { createBrowserOwnerIdentity, createBrowserExecutorIdentity } = await import("/src/browser_game_identity.js");
    const scope = { worldId: "legacy", genesisDigest: "genesis", accountId: "account", agentId: "agent-a" };
    const owner = await createBrowserOwnerIdentity().getOrCreate(scope);
    const reopened = await createBrowserOwnerIdentity().getOrCreate({ ...scope, agentId: "agent-b" });
    const executorA = await createBrowserExecutorIdentity().getOrCreate(scope);
    const executorB = await createBrowserExecutorIdentity().getOrCreate({ ...scope, agentId: "agent-b" });
    const bytes = new TextEncoder().encode("legacy identity compatibility");
    const publicKey = await crypto.subtle.importKey("raw", Uint8Array.from(owner.publicKeyHex.match(/../g), s => parseInt(s, 16)), "Ed25519", false, ["verify"]);
    return { stable: owner.publicKeyHex === reopened.publicKeyHex, separate: executorA.publicKeyHex !== executorB.publicKeyHex,
      verified: await crypto.subtle.verify("Ed25519", publicKey, await owner.sign(bytes), bytes) };
  });
  assert.deepEqual(result, { stable: true, separate: true, verified: true }); assert.deepEqual(requests, []);
});

test("deployed Continue reopens only the pinned account after page reload and reconciles the original", { timeout: 30000 }, async () => {
  await page.evaluate(async () => { await persistOwner(); await s.session.register(s.register); });
  mode = "lost-intent";
  await assert.rejects(page.evaluate(() => s.session.execute(s.action, "1000")));
  const original = submitted.at(-1);
  assert.ok(original);
  await page.goto(origin + "/?endpoint=https://other.example&actor=someone");
  const before = requests.length;
  account = "other"; mode = "normal";
  await assert.rejects(continueSaved(), /identity_missing/);
  account = "player"; mode = "switch"; lookups = 0;
  await assert.rejects(continueSaved(), /account changed/);
  assert.equal(requests.length, before);
  mode = "digest";
  await assert.rejects(continueSaved());
  assert.equal(records.size, 0);
  mode = "normal";
  assert.equal(await continueSaved(), "reconciled");
  assert.deepEqual([...records], [original]);
  assert.ok(submitted.length >= 2 && submitted.every(raw => raw === original));
  const count = submitted.length;
  await page.reload();
  assert.equal(await continueSaved(), "reconciled");
  assert.equal(submitted.length, count);
});
test("Continue never finishes a pending registration or initializes missing state", { timeout: 15000 }, async () => {
  await assert.rejects(continueSaved(), /identity_missing/);
  await page.evaluate(async () => { await persistOwner(); });
  await assert.rejects(continueSaved(), /existing session required/);
  assert.equal(await continueFailureCode(), "session_missing");
  assert.deepEqual(requests, []);
  mode = "lost-delegate";
  await assert.rejects(page.evaluate(() => s.session.register(s.register)));
  const before = requests.length;
  mode = "normal";
  await assert.rejects(continueSaved(), /existing session required/);
  assert.equal(await continueFailureCode(), "delegate_pending");
  assert.equal(requests.length, before);
  assert.equal(await page.evaluate(async () => (await s.db.get(s.storeKey)).pending.kind), "delegate");
});

test("Continue retains an original across a management-only deployment, failed lookup and mid-check account switch", { timeout: 30000 }, async () => {
  await page.evaluate(async () => { await persistOwner(); await s.session.register(s.register); });
  mode = "intent-unavailable";
  await assert.rejects(page.evaluate(() => s.session.execute(s.action, "1000")));
  assert.equal(submitted.length, 1);
  const [original] = submitted;
  await page.reload();
  mode = "normal";
  for (const [policy, failure] of [["management_only", /legacy_migration_required/], ["unknown", /legacy_state_unknown/], ["switch", /account changed/]]) {
    replayPolicy = policy;
    await assert.rejects(continueSaved(), failure);
    assert.deepEqual(submitted, [original]);
    assert.equal(records.size, 0);
  }
  account = "player"; replayPolicy = "disabled";
  assert.equal(await continueSaved(), "reconciled");
  assert.deepEqual(submitted, [original, original]);
  assert.equal(guardReads, 4);
  replayPolicy = "unknown";
  assert.equal(await continueSaved(), "reconciled");
  assert.equal(guardReads, 4);
  assert.deepEqual(submitted, [original, original]);
});

const first = operation => page.evaluate(async operation => {
  const { submitFirstBrowserOperation, inspectBrowserResources } = await import("/src/browser_orthogonal_recovery.js");
  const scope = JSON.parse(s.config.partitionJson);
  const run = operation === "view" ? inspectBrowserResources : submitFirstBrowserOperation;
  return run(new AbortController().signal, {
    config: { world: scope.world, servicePublicKey: scope.service },
    agentId: "builder", accountId: "player", ownerKey: s.master.publicKeyHex, verify: async () => "signed-player",
  }, operation);
}, operation);

test("explicit registration retries a committed first certificate interrupted before POST", { timeout: 30000 }, async () => {
  await page.evaluate(() => persistOwner());
  await assert.rejects(page.evaluate(() => {
    let checks = 0;
    return s.session.registerFirst(async kind => {
      if (kind === "delegate" && ++checks === 2) throw new Error("interrupted before POST");
    });
  }), /interrupted before POST/);
  const original = await page.evaluate(() => sessionCommits[0]);
  assert.ok(original);
  await boot(false);
  assert.equal(await continueFailureCode(), "delegate_pending");
  assert.equal(originals.length, 0);
  assert.equal(await first("delegate"), "registered");
  assert.deepEqual(originals, [original]);
  assert.equal(submitted.length, 0);
});

test("first delegation resolves a lost ACK without rotating, and only Continue retries sequence one", { timeout: 30000 }, async () => {
  await page.evaluate(() => persistOwner());
  mode = "lost-delegate";
  await assert.rejects(page.evaluate(() => s.session.registerFirst(async () => {})));
  assert.ok(originals.length);
  const count = originals.length;
  await boot(false);
  mode = "normal";
  assert.equal(await first("delegate"), "registered");
  assert.equal(await first("delegate"), "registered");
  assert.equal(originals.length, count);
  assert.equal(submitted.length, 0);
  mode = "intent-unavailable";
  await assert.rejects(first("intent"));
  assert.equal(submitted.length, 1);
  const original = submitted[0];
  mode = "normal";
  await boot(false);
  await assert.rejects(first("intent"));
  assert.equal(submitted.length, 1);
  const offset = requests.length;
  const snapshot = await first("view");
  assert.equal(snapshot.view.data, "9223372036854775807");
  assert.equal(snapshot.continuation.retained, 1);
  assert.deepEqual(requests.slice(offset), ["authority", "view"]);
  assert.equal(submitted.length, 1);
  assert.equal(await continueSaved(), "reconciled");
  assert.deepEqual(submitted, [original, original]);
  await assert.rejects(first("intent"));
  assert.equal(submitted.length, 2);
});

test("signed view survives reload, rejects tampering and never posts pending actions", { timeout: 30000 }, async () => {
  await page.evaluate(() => s.session.registerFirst(async () => {}));
  mode = "intent-unavailable";
  await assert.rejects(page.evaluate(() => s.session.executeFirst(s.action, async () => {})));
  await boot(false);
  mode = "normal";
  const initial = requests.length;
  const read = () => page.evaluate(() => s.session.view("agent", async () => {}));
  const snapshot = await read();
  assert.equal(snapshot.electricity, "-3");
  assert.equal(snapshot.data, "9223372036854775807");
  assert.equal(snapshot.last_committed_seq, null);
  mode = "tamper";
  await assert.rejects(read());
  assert.deepEqual(requests.slice(initial), ["authority", "view", "authority", "view"]);
  assert.equal(submitted.length, 1);
  mode = "normal";
  await page.evaluate(() => s.session.continueExisting(async () => {}));
  assert.deepEqual(submitted, [submitted[0], submitted[0]]);
});

test("Launcher enrollment, interrupted first build, exact recovery and owner mismatch", { timeout: 45000 }, async () => {
  const local = await context.newPage();
  const site = origin.replace("http:", "https:") + "/";
  const token = "fa".repeat(32);
  const pins = { playerId: "local-player", agentId: "starter-agent-0", servicePublicKey: partition.service };
  let owner, posts = 0, interruptView = false;
  const controls = [];
  const loaded = [];
  const unexpected = [];
  await local.route("**/*", async route => {
    const request = route.request();
    const path = request.url().slice(site.length);
    if (request.url().startsWith(site) && !path.includes(token)) {
      if (path === "") {
        const body = owner ? await readFile(resolve(root, "crates/oasis7_viewer/software_safe_src/local_gateway.html"))
          : '<!doctype html><meta charset="utf-8"><link rel="icon" href="data:,"><main id="status"></main><script type="module" src="/enroll.js"></script>';
        return route.fulfill({ contentType: "text/html", body });
      }
      if (path === "local-config.json") {
        const body = JSON.stringify(owner ? { ...pins, world: partition.world, ownerPublicKey: owner }
          : { ...pins, enroll: true, worldId: partition.world.world_id });
        return route.fulfill({ contentType: "application/json", body, headers: { "content-length": String(Buffer.byteLength(body)) } });
      }
      if (path === "local-owner" && request.method() === "POST" && request.postData().startsWith(token + ":")) {
        posts++;
        owner = request.postData().slice(65);
        return route.fulfill({ status: 200, body: "" });
      }
      if (["v1/sessions/authority", "v1/sessions/delegate", "v1/sessions/resume", "v1/intents", "v1/world/view"].includes(path)) {
        const kind = path === "v1/intents" ? "intent" : path.split("/").at(-1);
        controls.push(kind);
        if (kind === "view" && interruptView) {
          interruptView = false;
          return route.fulfill({ status: 503, body: "" });
        }
        const raw = request.method() === "GET" ? request.headers()["x-oasis7-signed-request"] : request.postDataBuffer().toString("hex");
        const signed = fixture({ kind, request: raw, enrolledOwner: owner, certificate, nextEpoch, active,
          records: kind === "intent" ? [raw] : [...records] });
        if (kind === "delegate") {
          originals.push(raw);
          certificate = raw;
          nextEpoch++;
          active = true;
        }
        if (kind === "intent") {
          submitted.push(raw);
          if (submitted.length === 1) return route.fulfill({ status: 503, body: "" });
          records.add(raw);
        }
        return route.fulfill({ json: signed });
      }
      if (/^[a-z_]+\.(css|js)$/.test(path)) {
        if (owner) loaded.push(path);
        return route.fulfill({ path: resolve(root, "crates/oasis7_viewer/software_safe_src", path) });
      }
      if (/^browser-game-client\/oasis7_browser_game_client(\.js|_bg\.wasm)$/.test(path)) {
        return route.fulfill({ path: join(wasm, basename(path)) });
      }
    }
    unexpected.push(request.url());
    return route.abort();
  });
  try {
    await local.goto(site + "#invalid");
    await local.getByText("Launch link expired or is missing its one-time enrollment token.", { exact: false }).waitFor();
    assert.equal(await local.locator("#status a").count(), 0);
    assert.equal(await local.evaluate(() => document.documentElement.lang), "en");
    assert.doesNotMatch(await local.locator("#status").textContent(), /[\u4e00-\u9fff]/);
    assert.equal(posts, 0);
    assert.equal(local.url(), site);
    await local.evaluate(() => localStorage.setItem("oasis7.viewer.locale.v1:viewer", "zh"));
    await local.goto("about:blank");
    await local.goto(site + "#invalid");
    await local.getByText("启动链接已失效或缺少一次性绑定凭证。", { exact: false }).waitFor();
    assert.equal(await local.locator("#status a").count(), 0);
    assert.equal(await local.evaluate(() => document.documentElement.lang), "zh-CN");
    assert.equal(posts, 0);
    assert.equal(local.url(), site);
    await local.goto("about:blank");
    await local.goto(site + "#" + token);
    await local.getByText("请先授权建造。", { exact: true }).waitFor();
    assert.equal(local.url(), site);
    assert.match(owner, /^[0-9a-f]{64}$/);
    assert.equal(posts, 1);
    // Parallel imports can exhaust retries on the single-stream H2 gateway.
    assert.deepEqual(loaded, [
      "local_gateway.js", "local_gateway.css", "local_gateway_config.js", "browser_game_identity.js",
      "browser_game_protocol.js", "orthogonal_browser_control.js", "orthogonal_browser_outbox.js",
      "orthogonal_browser_client.js", "orthogonal_browser_session.js",
    ]);
    await local.locator("#delegate").click();
    await local.getByText("已授权，可以建造冶炼炉。", { exact: true }).waitFor();
    assert.equal(await local.locator("#electricity").textContent(), "-3");
    await local.locator("#intent").click();
    await local.getByText("未能核实结果", { exact: false }).waitFor();
    assert.equal(submitted.length, 1);
    const offset = controls.length;
    interruptView = true;
    await local.evaluate(() => window.dispatchEvent(new Event("online")));
    await local.getByText("本机还有 1 个原件", { exact: false }).waitFor();
    assert.deepEqual(controls.slice(offset), ["authority", "view", "authority", "view"]);
    assert.equal(submitted.length, 1);
    await local.reload();
    await local.getByText("已验证此世界的资源快照。", { exact: true }).waitFor();
    assert.equal(submitted.length, 1);
    await local.locator("#continue").click();
    await local.getByText("已核对待确认操作并刷新资源。", { exact: true }).waitFor();
    assert.deepEqual(submitted, [submitted[0], submitted[0]]);
    assert.equal(originals.length, 1);
    assert.equal(await local.locator("#pending").textContent(), "");
    const beforeSwitch = controls.length;
    owner = "cd".repeat(32);
    await local.evaluate(() => window.dispatchEvent(new Event("online")));
    await local.getByText("世界或身份已变化", { exact: false }).waitFor();
    assert.equal(await local.locator("#electricity").textContent(), "—");
    assert.equal(controls.length, beforeSwitch);
    await local.reload();
    await local.getByText("此浏览器的本地签名密钥与当前本地世界所有者不一致", { exact: false }).waitFor();
    assert.equal(await local.locator("#delegate").isDisabled(), true);
    await local.locator("#locale-toggle").click();
    await local.getByText("does not match the current local world owner", { exact: false }).waitFor();
    assert.equal(await local.evaluate(() => document.documentElement.lang), "en");
    assert.equal(await local.evaluate(() => document.title), "Oasis7 · Local Workshop");
    const englishBodyWithoutToggle = await local.evaluate(() => {
      const clone = document.body.cloneNode(true);
      clone.querySelector("#locale-toggle")?.remove();
      return clone.textContent || "";
    });
    assert.doesNotMatch(englishBodyWithoutToggle, /[\u4e00-\u9fff]/);
    await local.locator("#locale-toggle").click();
    await local.getByText("此浏览器的本地签名密钥与当前本地世界所有者不一致", { exact: false }).waitFor();
    assert.equal(await local.evaluate(() => document.documentElement.lang), "zh-CN");
    assert.deepEqual(unexpected, []);
  } finally { await local.close(); }
});
