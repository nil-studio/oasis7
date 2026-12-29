import { loadBrowserGameProtocol } from "./browser_game_protocol.js";
import { BrowserGameStorageError } from "./browser_game_identity.js";

const MAX_FILE = 1048575, HEADER = 29, OVERHEAD = HEADER + 16;
const encoder = new TextEncoder(), packets = new WeakSet();
const fail = (code) => { throw new BrowserGameStorageError(code); };
const mapped = (error) => error instanceof BrowserGameStorageError ? error
  : new BrowserGameStorageError(typeof error === "string" && error.startsWith("outbox_") ? error : "outbox_invalid");
function bytes(value, limit) {
  if (!(value instanceof Uint8Array) || value.length > limit) fail("outbox_invalid");
  return value.slice();
}
function equal(a, b) { return a.length === b.length && a.every((v, i) => v === b[i]); }
function validate(record) {
  const key = record?.key, sealed = record?.sealed;
  if (!record || Object.keys(record).length !== 2 || !Object.hasOwn(record, "key")
    || !Object.hasOwn(record, "sealed") || key?.type !== "secret" || key.extractable !== false
    || key.algorithm?.name !== "AES-GCM" || key.algorithm.length !== 256
    || key.usages?.length !== 2 || !key.usages.includes("encrypt") || !key.usages.includes("decrypt")
    || !(sealed instanceof Uint8Array) || sealed.length < OVERHEAD || sealed.length > MAX_FILE
    || sealed[0] !== 1) fail("outbox_recovery_required");
  return record;
}
function revision(sealed) { return new DataView(sealed.buffer, sealed.byteOffset, sealed.byteLength).getBigUint64(1, true); }
function aad(scope, sealed) {
  const name = encoder.encode(`oasis7/browser-orthogonal-outbox/v1:${scope}`);
  const result = new Uint8Array(name.length + 17);
  result.set(name); result.set(sealed.subarray(0, 17), name.length);
  return result;
}
async function seal(scope, key, plaintext, previous) {
  const next = previous ? revision(previous) + 1n : 0n;
  if (next > 0xffffffffffffffffn || plaintext.length + OVERHEAD > MAX_FILE) fail("outbox_backpressure");
  const result = new Uint8Array(plaintext.length + OVERHEAD);
  result[0] = 1; new DataView(result.buffer).setBigUint64(1, next, true);
  result.set(previous ? previous.subarray(9, 17) : crypto.getRandomValues(new Uint8Array(8)), 9);
  result.set(crypto.getRandomValues(new Uint8Array(12)), 17);
  result.set(new Uint8Array(await crypto.subtle.encrypt({ name: "AES-GCM", iv: result.subarray(17, HEADER),
    additionalData: aad(scope, result) }, key, plaintext)), HEADER);
  return result;
}
async function unseal(scope, record) {
  validate(record);
  try {
    return new Uint8Array(await crypto.subtle.decrypt({ name: "AES-GCM", iv: record.sealed.subarray(17, HEADER),
      additionalData: aad(scope, record.sealed) }, record.key, record.sealed.subarray(HEADER)));
  } catch { fail("outbox_recovery_required"); }
}
export function createOrthogonalOutboxDatabase(indexedDBRef = globalThis.indexedDB) {
  let opening;
  const open = () => {
    if (!indexedDBRef?.open) return Promise.reject(new BrowserGameStorageError("outbox_storage_unavailable"));
    if (!opening) {
      const attempt = new Promise((resolve, reject) => {
        let failed = false;
        const failOpen = (code) => {
          failed = true;
          if (opening === attempt) opening = undefined;
          reject(new BrowserGameStorageError(code));
        };
        let request;
        try { request = indexedDBRef.open("oasis7-orthogonal-outbox-v1", 1); }
        catch { failOpen("outbox_storage_unavailable"); return; }
        request.onupgradeneeded = () => request.result.createObjectStore("records");
        request.onerror = request.onblocked = () => failOpen("outbox_storage_unavailable");
        request.onsuccess = () => {
          const db = request.result;
          if (failed || db.objectStoreNames.length !== 1 || !db.objectStoreNames.contains("records")) {
            db.close(); failOpen("outbox_recovery_required"); return;
          }
          db.onversionchange = () => { db.close(); if (opening === attempt) opening = undefined; };
          resolve(db);
        };
      });
      attempt.catch(() => { if (opening === attempt) opening = undefined; });
      opening = attempt;
    }
    return opening;
  };
  async function transaction(key, mutate) {
    const db = await open();
    return new Promise((resolve, reject) => {
      let tx, timer, result, failure;
      const done = (error) => { clearTimeout(timer); if (error) reject(mapped(error)); else resolve(result); };
      try {
        tx = db.transaction("records", mutate ? "readwrite" : "readonly", { durability: "strict" });
        timer = setTimeout(() => {
          try { tx.abort(); } catch { /* Completion may already have happened. */ }
          done(new BrowserGameStorageError("outbox_storage_unknown"));
        }, 10000);
        tx.oncomplete = () => done();
        tx.onabort = () => done(failure ?? new BrowserGameStorageError("outbox_storage_aborted"));
        if (tx.durability !== "strict") {
          failure = new BrowserGameStorageError("outbox_storage_unsupported"); tx.abort(); return;
        }
        const store = tx.objectStore("records"), request = store.get(key);
        request.onsuccess = () => {
          try {
            result = mutate ? mutate(request.result) : request.result;
            if (mutate) store.put(result, key);
          } catch (error) { failure = mapped(error); tx.abort(); }
        };
      } catch {
        try { tx?.abort(); } catch { /* Preserve uncertainty. */ }
        done(new BrowserGameStorageError("outbox_storage_unknown"));
      }
    });
  }
  return { read: (key) => transaction(key), write: transaction,
    close: () => { const pending = opening; opening = undefined; pending?.then(db => db.close()).catch(() => {}); } };
}
function packet(scope, core, index, row) {
  const original = core.original(index), certificate = core.packet_certificate(index);
  const value = Object.freeze({ partition: () => JSON.parse(scope), epoch: () => row.epoch,
    sequence: () => row.sequence, original: () => original.slice(), certificate: () => certificate.slice() });
  packets.add(value); return value;
}
export function isBrowserDurablePacket(value) { return packets.has(value); }

function pendingPackets(scope, core, epoch) {
  const result = [];
  JSON.parse(core.pending_json()).forEach((row, index) => {
    if (epoch === undefined || String(row.epoch) === epoch) result.push(packet(scope, core, index, row));
  });
  return result;
}

async function provider(partitionJson, initial) {
  if (typeof partitionJson !== "string" || !globalThis.isSecureContext || !globalThis.crypto?.subtle
    || !globalThis.indexedDB) fail("outbox_storage_unavailable");
  const Core = (await loadBrowserGameProtocol()).OutboxState;
  if (typeof Core !== "function") fail("outbox_protocol_unavailable");
  let scope;
  try { scope = Core.canonical_partition(partitionJson); } catch (error) { throw mapped(error); }
  const db = createOrthogonalOutboxDatabase(), key = `outbox:${scope}`;
  let stopped = false, active = false;
  async function run(action, publish) {
    if (stopped) fail("outbox_recovery_required");
    if (active) fail("outbox_busy");
    active = true;
    let core;
    try {
      const before = validate(await db.read(key));
      core = new Core(scope, await unseal(scope, before));
      const result = action(core);
      if (publish) {
        const sealed = await seal(scope, before.key, core.encode(), before.sealed);
        await db.write(key, stored => {
          validate(stored);
          if (!equal(stored.sealed, before.sealed)) fail("outbox_conflict");
          // This provider never rotates keys; persist the authenticated pair.
          return { key: before.key, sealed };
        });
        return publish(core, result);
      }
      return result;
    } catch (error) {
      const classified = mapped(error);
      if (classified.code === "outbox_storage_unknown") stopped = true;
      throw classified;
    } finally { core?.free(); active = false; }
  }
  try {
    if (initial) {
      let core;
      try {
        core = Core.initialize(scope, initial.epoch, initial.request, initial.response);
        const secret = await crypto.subtle.generateKey({ name: "AES-GCM", length: 256 }, false, ["encrypt", "decrypt"]);
        const sealed = await seal(scope, secret, core.encode());
        await db.write(key, stored => {
          if (stored !== undefined) fail("outbox_conflict");
          return { key: secret, sealed };
        });
      } finally { core?.free(); }
    } else { await run(() => undefined); }
  } catch (error) { db.close(); throw mapped(error); }
  return Object.freeze({
    nextSequence: (epoch) => run(core => core.next_sequence(epoch)),
    metadata: () => run(core => ({ certificate: core.certificate(), cursor: core.cursor(), lastServiceTick: core.last_service_tick() })),
    pending: () => run(core => pendingPackets(scope, core)),
    // run authenticates and validates all rows before either selective read.
    pendingEpochs: () => run(core => [...new Set(JSON.parse(core.pending_json()).map(row => String(row.epoch)))]),
    pendingForEpoch: (epoch) => {
      if (typeof epoch !== "string" || !/^(0|[1-9][0-9]{0,9})$/.test(epoch) || Number(epoch) > 0xffffffff) fail("outbox_epoch_invalid");
      return run(core => pendingPackets(scope, core, epoch));
    },
    // Report one authenticated persisted version, not current service authority.
    continuationStatus: (epoch) => run(core => {
      const nextSequence = core.next_sequence(epoch), pending = JSON.parse(core.pending_json());
      const oldEpochRequiresProof = [...new Set(pending.map(row => row.epoch))]
        .filter(other => String(other) !== epoch).sort((a, b) => a - b).map(String);
      return { oldEpochRequiresProof, retained: pending.length, nextSequence, serverTick: core.last_service_tick() };
    }),
    async enqueue(request, response, certificate, original) {
      const input = [bytes(request, 8192), bytes(response, 65536), bytes(certificate, 4096), bytes(original, 4096)];
      return run(core => core.enqueue(...input), (core, index) =>
        packet(scope, core, index, JSON.parse(core.pending_json())[index]));
    },
    async rememberCertificate(request, response, certificate) {
      const input = [bytes(request, 8192), bytes(response, 65536), bytes(certificate, 4096)];
      return run(core => core.remember_certificate(...input), (_, result) => result);
    },
    async reconcile(epoch, request, response) {
      const input = [epoch, bytes(request, 8192), bytes(response, 65536)];
      return run(core => core.reconcile(...input), (_, result) => result);
    },
    setCursor: (value) => run(core => core.set_cursor(value), (_, result) => result),
    close() { stopped = true; db.close(); },
  });
}
export async function createBrowserOrthogonalOutbox(partitionJson, epoch, request, response) {
  const input = { epoch, request: bytes(request, 8192), response: bytes(response, 65536) };
  return provider(partitionJson, input);
}
export function openBrowserOrthogonalOutbox(partitionJson) { return provider(partitionJson); }
