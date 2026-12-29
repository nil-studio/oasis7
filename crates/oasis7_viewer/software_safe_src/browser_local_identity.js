// dark: #10339. Local login credentials have their own scope before the first account exists.
import {
  BrowserGameStorageError, createBrowserGameDatabase, createBrowserSigningKey, gameStorageFail, validateBrowserSigningKey,
} from "./browser_game_identity.js";

const purpose = "local-identity-v1";
const intents = new Set(["enroll", "resume", "first_bind"]);

function signingInput(selectedIntent, request, origin, namespace, publicKeyHex) {
  if (!request || typeof request !== "object" || Array.isArray(request)
    || Object.keys(request).length !== 6
    || !["intent", "origin", "namespace", "public_key", "operation_id", "nonce"].every(field => Object.hasOwn(request, field))) {
    gameStorageFail("local_identity_challenge_invalid");
  }
  const { intent, origin: source, namespace: realm, public_key, operation_id, nonce } = request;
  if (!intents.has(selectedIntent) || selectedIntent !== intent || origin !== source
    || namespace !== realm || public_key !== publicKeyHex
    || typeof operation_id !== "string" || !/^[A-Za-z0-9_-]{16,128}$/.test(operation_id)
    || typeof nonce !== "string" || !/^[0-9a-f]{64}$/.test(nonce)) {
    gameStorageFail("local_identity_challenge_invalid");
  }
  const bytes = new TextEncoder().encode(JSON.stringify([
    "oasis7.local-identity.v1", intent, origin, namespace, publicKeyHex, operation_id, nonce,
  ]));
  return { bytes: Uint8Array.from(bytes), operation_id };
}

function localError(error) {
  if (!(error instanceof BrowserGameStorageError)) gameStorageFail("local_identity_storage_unavailable");
  if (error.code === "executor_identity_corrupt") gameStorageFail("local_identity_corrupt");
  if (error.code === "executor_crypto_unsupported") gameStorageFail("local_identity_crypto_unsupported");
  if (error.code === "executor_signing_failed") gameStorageFail("local_identity_signing_failed");
  throw error;
}

export function createBrowserLocalIdentity({
  namespace, location = globalThis.location, indexedDB, storage, cryptoImpl = globalThis.crypto,
} = {}) {
  const origin = location?.origin;
  if (typeof origin !== "string" || !origin.startsWith("https://")
    || !URL.canParse(origin) || new URL(origin).origin !== origin
    || typeof namespace !== "string" || !/^[A-Za-z0-9_.:-]{1,128}$/.test(namespace)) {
    gameStorageFail("identity_scope_invalid");
  }
  const scopeKey = JSON.stringify([origin, namespace]);
  const key = purpose + ":" + scopeKey;
  const database = storage ?? createBrowserGameDatabase(indexedDB, { strict: true });

  async function load(allowCreate) {
    if (!cryptoImpl?.subtle) gameStorageFail("webcrypto_unavailable");
    let record = await database.get(key);
    if (record === undefined) {
      if (!allowCreate) gameStorageFail("identity_missing");
      const candidate = await createBrowserSigningKey(scopeKey, cryptoImpl);
      // Crypto stays outside the transaction. Only publish the committed winner of a two-tab race.
      const winner = await database.update(key, stored => stored === undefined ? candidate : stored);
      record = await database.get(key);
      if (!record || record.publicKeyHex !== winner?.publicKeyHex) gameStorageFail("local_identity_commit_failed");
    }
    if (record?.retired === true) gameStorageFail("local_identity_retired");
    return validateBrowserSigningKey(record, scopeKey, purpose, cryptoImpl);
  }

  async function open(allowCreate) {
    try {
      const { publicKeyHex } = await load(allowCreate);
      return Object.freeze({
        publicKeyHex,
        async signChallenge(selectedIntent, request) {
          const { bytes, operation_id } = signingInput(selectedIntent, request, origin, namespace, publicKeyHex);
          try {
            // Do not retain a key handle across an explicit device reset.
            const active = await load(false);
            if (active.publicKeyHex !== publicKeyHex) gameStorageFail("local_identity_changed");
            const signature = Array.from(await active.sign(bytes), byte => byte.toString(16).padStart(2, "0")).join("");
            return { operation_id, signature };
          } catch (error) { localError(error); }
        },
      });
    } catch (error) { localError(error); }
  }

  return {
    getExisting: () => open(false),
    getOrCreate: () => open(true),
    async retireProtected(publicKeyHex) {
      if (typeof publicKeyHex !== "string" || !/^[0-9a-f]{64}$/.test(publicKeyHex)) gameStorageFail("local_identity_changed");
      await database.update(key, current => {
        if (!current || current.publicKeyHex !== publicKeyHex) gameStorageFail("local_identity_changed");
        // A protected login must never silently enroll a replacement after cleanup.
        return { retired: true, publicKeyHex };
      });
    },
    async resetIdentity(expectedPublicKeyHex) {
      if (!cryptoImpl?.subtle) gameStorageFail("webcrypto_unavailable");
      if (expectedPublicKeyHex !== undefined
        && (typeof expectedPublicKeyHex !== "string" || !/^[0-9a-f]{64}$/.test(expectedPublicKeyHex))) {
        gameStorageFail("local_identity_changed");
      }
      const prior = await database.get(key);
      if (prior?.retired === true) gameStorageFail("local_identity_retired");
      const expected = expectedPublicKeyHex !== undefined ? expectedPublicKeyHex : prior?.publicKeyHex;
      if (prior !== undefined && (!expected || prior.publicKeyHex !== expected)) {
        gameStorageFail("local_identity_changed");
      }
      const candidate = await createBrowserSigningKey(scopeKey, cryptoImpl);
      await database.update(key, current => {
        if (current?.retired === true) gameStorageFail("local_identity_retired");
        if (expected !== undefined) {
          if (!current || current.publicKeyHex !== expected) gameStorageFail("local_identity_changed");
        } else if (current !== undefined) {
          gameStorageFail("local_identity_changed");
        }
        return candidate;
      });
      const saved = await database.get(key);
      if (!saved || saved.retired === true || saved.publicKeyHex !== candidate.publicKeyHex) {
        gameStorageFail("local_identity_commit_failed");
      }
      return validateBrowserSigningKey(saved, scopeKey, purpose, cryptoImpl);
    },
    async getRetiredPublicKey() {
      const record = await database.get(key);
      return record?.retired === true && typeof record.publicKeyHex === "string" && /^[0-9a-f]{64}$/.test(record.publicKeyHex)
        ? record.publicKeyHex : null;
    },
    async resetRetiredIdentity(expectedPublicKeyHex) {
      if (!cryptoImpl?.subtle) gameStorageFail("webcrypto_unavailable");
      if (typeof expectedPublicKeyHex !== "string" || !/^[0-9a-f]{64}$/.test(expectedPublicKeyHex)) {
        gameStorageFail("local_identity_changed");
      }
      const prior = await database.get(key);
      if (prior?.retired !== true || prior.publicKeyHex !== expectedPublicKeyHex) {
        gameStorageFail("local_identity_changed");
      }
      const candidate = await createBrowserSigningKey(scopeKey, cryptoImpl);
      await database.update(key, current => {
        if (current?.retired !== true || current.publicKeyHex !== expectedPublicKeyHex) {
          gameStorageFail("local_identity_changed");
        }
        return candidate;
      });
      const saved = await database.get(key);
      if (!saved || saved.retired === true || saved.publicKeyHex !== candidate.publicKeyHex) {
        gameStorageFail("local_identity_commit_failed");
      }
      return validateBrowserSigningKey(saved, scopeKey, purpose, cryptoImpl);
    },
    close: () => database.close?.(),
  };
}
