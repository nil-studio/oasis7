export class BrowserGameStorageError extends Error {
  constructor(code) { super(code); this.name = "BrowserGameStorageError"; this.code = code; }
}
export const gameStorageFail = (code) => { throw new BrowserGameStorageError(code); };

export function openRetryableIndexedDB(options = {}) {
  const hasExplicitRef = Object.hasOwn(options, "indexedDBRef");
  const resolveIndexedDB = () => hasExplicitRef ? options.indexedDBRef : globalThis.indexedDB;
  const {
    dbName,
    version = 1,
    onUpgrade,
    validateDatabase,
    createError = (code) => new BrowserGameStorageError(code),
    unavailableCode = "indexeddb_unavailable",
    blockedCode = unavailableCode,
  } = options;
  let opening;
  const open = () => {
    const idb = resolveIndexedDB();
    if (!idb?.open) return Promise.reject(createError(unavailableCode));
    if (!opening) {
      let attempt;
      let failed = false;
      attempt = new Promise((resolve, reject) => {
        const failOpen = (code) => {
          failed = true;
          if (attempt !== undefined && opening === attempt) opening = undefined;
          reject(createError(code));
        };
        let request;
        try {
          request = idb.open(dbName, version);
        } catch {
          failOpen(unavailableCode);
          return;
        }
        request.onupgradeneeded = () => {
          try {
            onUpgrade?.(request.result, request);
          } catch {
            failOpen(unavailableCode);
          }
        };
        request.onerror = () => failOpen(unavailableCode);
        request.onblocked = () => failOpen(blockedCode);
        request.onsuccess = () => {
          const db = request.result;
          let invalidCode = null;
          if (!failed && typeof validateDatabase === "function") {
            try {
              invalidCode = validateDatabase(db) || null;
            } catch (error) {
              invalidCode = typeof error?.code === "string" ? error.code : unavailableCode;
            }
          }
          if (failed || invalidCode) {
            try { db?.close?.(); } catch {}
            if (!failed) failOpen(invalidCode || unavailableCode);
            return;
          }
          if (db && typeof db === "object") {
            db.onversionchange = () => {
              try { db.close?.(); } catch {}
              if (opening === attempt) opening = undefined;
            };
            db.onclose = () => {
              if (opening === attempt) opening = undefined;
            };
          }
          resolve(db);
        };
      });
      if (!failed) opening = attempt;
      return attempt;
    }
    return opening;
  };
  const close = () => {
    const pending = opening;
    opening = undefined;
    pending?.then((db) => {
      try { db?.close?.(); } catch {}
    }).catch(() => {});
  };
  return { open, close };
}

// A transaction only runs synchronous local mutations. No network or crypto await
// is allowed inside it; IDB commit must succeed before its result is published.
export function createBrowserGameDatabase(indexedDB, { strict = false } = {}) {
  const handle = openRetryableIndexedDB({
    ...(indexedDB !== undefined ? { indexedDBRef: indexedDB } : {}),
    dbName: "oasis7-browser-game-v1",
    version: 1,
    unavailableCode: "indexeddb_unavailable",
    blockedCode: "indexeddb_blocked",
    onUpgrade: (db) => {
      if (!db.objectStoreNames.contains("records")) db.createObjectStore("records");
    },
  });
  const transaction = async (key, mutate) => {
    const db = await handle.open();
    return new Promise((resolve, reject) => {
      let tx; let result; let failure;
      try {
        const mode = mutate ? "readwrite" : "readonly";
        tx = strict && mutate ? db.transaction("records", mode, { durability: "strict" }) : db.transaction("records", mode);
        if (strict && mutate && tx.durability !== "strict") {
          tx.abort();
          throw new BrowserGameStorageError("indexeddb_strict_unavailable");
        }
        const store = tx.objectStore("records");
        const request = store.get(key);
        request.onsuccess = () => {
          try {
            result = mutate ? mutate(request.result) : request.result;
            if (mutate) store.put(result, key);
          } catch (error) { failure = error; tx.abort(); }
        };
        tx.oncomplete = () => resolve(result);
        tx.onabort = tx.onerror = () => reject(failure instanceof BrowserGameStorageError
          ? failure : new BrowserGameStorageError("indexeddb_transaction_failed"));
      } catch (error) { reject(error instanceof BrowserGameStorageError ? error : new BrowserGameStorageError("indexeddb_transaction_failed")); }
    });
  };
  return {
    get: (key) => transaction(key),
    update: (key, mutate) => transaction(key, mutate),
    close: handle.close,
  };
}

export function browserIdentityScope(scope) {
  const fields = [scope?.worldId, scope?.genesisDigest, scope?.accountId, scope?.agentId];
  if (fields.some((value) => typeof value !== "string" || !value.trim() || value.length > 512)) {
    gameStorageFail("identity_scope_invalid");
  }
  return JSON.stringify(fields);
}
const hex = (bytes) => Array.from(bytes, (value) => value.toString(16).padStart(2, "0")).join("");

export function createBrowserExecutorIdentity(options = {}) { return createSigningIdentityStore(options, "executor", browserIdentityScope); }
export function createBrowserOwnerIdentity(options = {}) {
  return createSigningIdentityStore(options, "canonical-owner", (scope) => {
    const values = [scope?.worldId, scope?.genesisDigest, scope?.accountId];
    if (values.some((value) => typeof value !== "string" || !value.trim() || value.length > 512)) gameStorageFail("identity_scope_invalid");
    return JSON.stringify(values);
  });
}
function createSigningIdentityStore({ indexedDB, storage,
  cryptoImpl = globalThis.crypto } = {}, purpose, identityScope) {
  const database = storage ?? createBrowserGameDatabase(indexedDB);
  return {
    async getExisting(scope) {
      const scopeKey = identityScope(scope);
      const existing = await database.get(`${purpose}:${scopeKey}`);
      if (existing === undefined) gameStorageFail("identity_missing");
      return validateBrowserSigningKey(existing, scopeKey, purpose, cryptoImpl);
    },
    async getOrCreate(scope) {
      const scopeKey = identityScope(scope);
      if (!cryptoImpl?.subtle) gameStorageFail("webcrypto_unavailable");
      const key = `${purpose}:${scopeKey}`;
      const existing = await database.get(key);
      if (existing !== undefined) return validateBrowserSigningKey(existing, scopeKey, purpose, cryptoImpl);
      const candidate = await createBrowserSigningKey(scopeKey, cryptoImpl);
      const winner = await database.update(key, (stored) => stored === undefined ? candidate : stored);
      return validateBrowserSigningKey(winner, scopeKey, purpose, cryptoImpl);
    },
  };
}

export async function validateBrowserSigningKey(record, scopeKey, purpose, cryptoImpl = globalThis.crypto) {
  if (record?.schema !== 1 || record.scopeKey !== scopeKey
    || !/^[0-9a-f]{64}$/.test(record.publicKeyHex)
    || record.privateKey?.type !== "private" || record.privateKey.extractable !== false
    || record.privateKey.algorithm?.name !== "Ed25519"
    || record.privateKey.usages?.length !== 1 || record.privateKey.usages[0] !== "sign") {
    gameStorageFail("executor_identity_corrupt");
  }
  // A persisted public/private pair must still correspond after reload.
  try {
    const publicBytes = Uint8Array.from(record.publicKeyHex.match(/../g), (part) => parseInt(part, 16));
    const publicKey = await cryptoImpl.subtle.importKey("raw", publicBytes, "Ed25519", false, ["verify"]);
    const challenge = new TextEncoder().encode(`oasis7/browser-${purpose}-storage/v1:${scopeKey}`);
    const signature = await cryptoImpl.subtle.sign("Ed25519", record.privateKey, challenge);
    if (!await cryptoImpl.subtle.verify("Ed25519", publicKey, signature, challenge)) gameStorageFail("executor_identity_corrupt");
  } catch { gameStorageFail("executor_identity_corrupt"); }
  return Object.freeze({ publicKeyHex: record.publicKeyHex,
    async sign(bytes) {
      if (!(bytes instanceof Uint8Array)) gameStorageFail("signing_bytes_invalid");
      try { return new Uint8Array(await cryptoImpl.subtle.sign("Ed25519", record.privateKey, bytes)); }
      catch { gameStorageFail("executor_signing_failed"); }
    } });
}

export async function createBrowserSigningKey(scopeKey, cryptoImpl = globalThis.crypto) {
  try {
    const pair = await cryptoImpl.subtle.generateKey("Ed25519", false, ["sign", "verify"]);
    return { schema: 1, scopeKey, privateKey: pair.privateKey,
      publicKeyHex: hex(new Uint8Array(await cryptoImpl.subtle.exportKey("raw", pair.publicKey))) };
  } catch { gameStorageFail("executor_crypto_unsupported"); }
}
