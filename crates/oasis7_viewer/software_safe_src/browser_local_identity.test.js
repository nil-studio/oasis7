import { describe, it } from "vitest";
import assert from "node:assert/strict";
import { webcrypto } from "node:crypto";
import { createBrowserOwnerIdentity, createBrowserExecutorIdentity } from "./browser_game_identity.js";
import { createBrowserLocalIdentity } from "./browser_local_identity.js";

const origin = "https://game.example";
const namespace = "preview:eu-1";
const config = { namespace, location: { origin }, cryptoImpl: webcrypto };
function memory() {
  const records = new Map();
  return {
    records,
    get: async key => structuredClone(records.get(key)),
    async update(key, mutate) {
      const next = mutate(structuredClone(records.get(key)));
      records.set(key, structuredClone(next));
      return structuredClone(next);
    },
  };
}
const create = (storage, overrides = {}) => createBrowserLocalIdentity({ ...config, storage, ...overrides });
const challenge = (identity, intent = "enroll") => ({
  intent, origin, namespace, public_key: identity.publicKeyHex,
  operation_id: "local_operation-0", nonce: "ab".repeat(32),
});

describe("browser local identity", () => {
  it("leaves a fresh device unregistered until explicit start and persists one usable key across tabs", async () => {
    const storage = memory();
    await assert.rejects(create(storage).getExisting(), { code: "identity_missing" });
    assert.equal(storage.records.size, 0);
    const identities = await Promise.all(Array.from({ length: 5 }, () => create(storage).getOrCreate()));
    const returning = await create(storage).getExisting();
    assert.equal(storage.records.size, 1);
    assert.deepEqual(Object.keys(returning).sort(), ["publicKeyHex", "signChallenge"]);
    assert.match(returning.publicKeyHex, /^[0-9a-f]{64}$/);
    for (const identity of identities) assert.equal(identity.publicKeyHex, returning.publicKeyHex);
    const [record] = storage.records.values();
    assert.equal(record.privateKey.extractable, false);
    await assert.rejects(webcrypto.subtle.exportKey("pkcs8", record.privateKey));
  });

  it("separates login by origin and namespace without borrowing an Owner or an Executor", async () => {
    const storage = memory();
    const scope = { worldId: "world", genesisDigest: "genesis", accountId: "owner", agentId: "agent" };
    const keys = [
      await createBrowserExecutorIdentity({ storage }).getOrCreate(scope),
      await createBrowserOwnerIdentity({ storage }).getOrCreate(scope),
      await create(storage).getOrCreate(),
      await create(storage, { location: { origin: "https://other.example" } }).getOrCreate(),
      await create(storage, { namespace: "prod" }).getOrCreate(),
    ];
    assert.equal(new Set(keys.map(key => key.publicKeyHex)).size, keys.length);
    for (const options of [{ namespace: "" }, { namespace: "a/b" }, { namespace: "s".repeat(129) },
      { location: { origin: "http://game.example" } }, { location: { origin: "null" } },
      { location: { origin: origin + "/game" } }]) {
      assert.throws(() => create(storage, options), { code: "identity_scope_invalid" });
    }
  });

  it("signs only the selected operation with the agreed UTF-8 wire encoding", async () => {
    const identity = await create(memory()).getOrCreate();
    const key = await webcrypto.subtle.importKey("raw", Buffer.from(identity.publicKeyHex, "hex"), "Ed25519", false, ["verify"]);
    for (const intent of ["enroll", "resume", "first_bind"]) {
      const request = challenge(identity, intent);
      const proof = await identity.signChallenge(intent, request);
      assert.deepEqual(Object.keys(proof).sort(), ["operation_id", "signature"]);
      assert.equal(proof.operation_id, request.operation_id);
      assert.match(proof.signature, /^[0-9a-f]{128}$/);
      const bytes = Buffer.from(JSON.stringify(["oasis7.local-identity.v1", intent, origin, namespace,
        identity.publicKeyHex, request.operation_id, request.nonce]));
      assert.equal(await webcrypto.subtle.verify("Ed25519", key, Buffer.from(proof.signature, "hex"), bytes), true);
    }
  });

  it("rejects mismatched context, arbitrary signing and malformed challenges", async () => {
    const identity = await create(memory()).getOrCreate();
    for (const changed of [{ extra: "unexpected" }, { intent: "first_bind" }, { origin: "https://other.example" },
      { namespace: "other" }, { public_key: "ff".repeat(32) }, { operation_id: "short" },
      { operation_id: "s".repeat(129) }, { operation_id: ["local_operation-0"] },
      { nonce: "A".repeat(64) }, { nonce: "00".repeat(31) }, { nonce: ["00".repeat(32)] }]) {
      await assert.rejects(identity.signChallenge("enroll", { ...challenge(identity), ...changed }),
        { code: "local_identity_challenge_invalid" });
    }
    await assert.rejects(identity.signChallenge("admin", challenge(identity, "admin")), { code: "local_identity_challenge_invalid" });
    await assert.rejects(identity.signChallenge("enroll", new Uint8Array([1])), { code: "local_identity_challenge_invalid" });
  });

  it("requires durable readback and never silently replaces a damaged credential", async () => {
    const storage = memory();
    await assert.rejects(create({ ...storage, get: async () => undefined }).getOrCreate(),
      { code: "local_identity_commit_failed" });
    const [record] = storage.records.values();
    record.publicKeyHex = "00".repeat(32);
    await assert.rejects(create(storage).getOrCreate(), { code: "local_identity_corrupt" });
    assert.equal(storage.records.size, 1);
    assert.equal([...storage.records.values()][0].publicKeyHex, "00".repeat(32));
    await assert.rejects(create(undefined, { indexedDB: {} }).getOrCreate(), { code: "indexeddb_unavailable" });
    await assert.rejects(create(memory(), { cryptoImpl: {} }).getOrCreate(), { code: "webcrypto_unavailable" });
    await assert.rejects(create({ ...memory(), update: async () => { throw new Error("blocked"); } }).getOrCreate(),
      { code: "local_identity_storage_unavailable" });
  });

  it("does not continue signing with a stale handle after local data is cleared or replaced", async () => {
    const storage = memory();
    const first = await create(storage).getOrCreate();
    storage.records.clear();
    const sign = () => first.signChallenge("resume", challenge(first, "resume"));
    await assert.rejects(sign(), { code: "identity_missing" });
    assert.equal(storage.records.size, 0);
    const second = await create(storage).getOrCreate();
    assert.notEqual(first.publicKeyHex, second.publicKeyHex);
    await assert.rejects(sign(), { code: "local_identity_changed" });
  });
});
