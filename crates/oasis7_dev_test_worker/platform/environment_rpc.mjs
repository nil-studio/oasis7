// Worker-only primitives. No request headers, endpoint URLs, or keys cross a binding.
const encode = text => new TextEncoder().encode(text);
const hex = bytes => Array.from(new Uint8Array(bytes), b => b.toString(16).padStart(2, '0')).join('');
function bytes(value) {
  if (typeof value !== 'string' || !/^[0-9a-f]{64}$/.test(value)) throw Error('invalid material');
  return Uint8Array.from(value.match(/../g), h => parseInt(h, 16));
}
function key(secret, usage) {
  return crypto.subtle.importKey('raw', bytes(secret), {name:'HMAC', hash:'SHA-256'}, false, [usage]);
}
export async function issuanceDigest(settings) {
  return hex(await crypto.subtle.digest('SHA-256', encode(settings)));
}
export async function directoryKeyFingerprint(secret) {
  return hex(await crypto.subtle.digest('SHA-256', bytes(secret)));
}
export async function signDirectory(secret, domain, body) {
  const tag = await crypto.subtle.sign('HMAC', await key(secret, 'sign'), encode(domain + '\n' + body));
  return hex(tag) + '\n' + body;
}
export async function openDirectory(secret, domain, wire) {
  if (wire[64] !== '\n') throw Error('invalid envelope');
  const body = wire.slice(65);
  const valid = await crypto.subtle.verify('HMAC', await key(secret, 'verify'),
    bytes(wire.slice(0,64)), encode(domain + '\n' + body));
  if (!valid) throw Error('invalid envelope');
  return body;
}
// Protect credential-bearing commands even if the static binding is misdirected.
// The transport key is domain-separated from read authentication and the site vault.
const operationDomain = 'oasis7.accounts.operation.v1';
async function operationKey(secret, usage) {
  const base = await crypto.subtle.importKey('raw', bytes(secret), 'HKDF', false, ['deriveKey']);
  return crypto.subtle.deriveKey({
    name:'HKDF', hash:'SHA-256', salt:encode(operationDomain), info:encode('request encryption'),
  }, base, {name:'AES-GCM', length:256}, false, [usage]);
}
export async function sealOperation(secret, body) {
  const input = encode(body);
  if (input.length > 32768) throw Error('request too large');
  const iv = crypto.getRandomValues(new Uint8Array(12));
  const ciphertext = await crypto.subtle.encrypt({name:'AES-GCM', iv},
    await operationKey(secret, 'encrypt'), input);
  return signDirectory(secret, operationDomain, hex(iv) + hex(ciphertext));
}
export async function openOperation(secret, wire) {
  if (wire.length > 65657) throw Error('request too large');
  const payload = await openDirectory(secret, operationDomain, wire);
  if (payload.length < 56 || payload.length % 2 || !/^[0-9a-f]+$/.test(payload))
    throw Error('invalid envelope');
  const data = Uint8Array.from(payload.match(/../g), h => parseInt(h, 16));
  const body = await crypto.subtle.decrypt({name:'AES-GCM', iv:data.subarray(0,12)},
    await operationKey(secret, 'decrypt'), data.subarray(12));
  return new TextDecoder('utf-8', {fatal:true}).decode(body);
}
export async function readDirectory(env, binding, wire, operation = false) {
  let timer;
  try {
    const deadline = new Promise((_, reject) => {
      timer = setTimeout(() => reject(Error('unavailable')), 5000);
    });
    const service = env[binding];
    const reply = await Promise.race([
      operation ? service.runOperation(wire) : service.readDirectory(wire), deadline,
    ]);
    if (typeof reply !== 'string' || reply.length > 131072) throw Error('unavailable');
    return reply;
  } finally { clearTimeout(timer); }
}

// Each gateway/target actor owns a single revision fence. Version and replay writes
// are synchronous with respect to its other requests. Never evict a live receipt.
export function checkDirectoryFence(state, actor, env, revision, digest, nonce, expires, now) {
  const ns = env.DEV_TEST_ACCOUNTS;
  if (!state.id.equals(ns.idFromName(actor))) throw Error('wrong actor');
  const db = state.storage.sql;
  state.storage.transactionSync(() => {
    const first = !db.exec("SELECT name FROM sqlite_master WHERE type='table' AND name='directory_fence'").toArray().length;
    if (first) {
      if (revision !== '1' || db.exec("SELECT name FROM sqlite_master WHERE type='table' AND name IN ('site_control','site_nonces','account_registry') LIMIT 1").toArray().length)
        throw Error('missing history');
      db.exec("CREATE TABLE directory_fence (id INTEGER PRIMARY KEY, revision TEXT NOT NULL, digest TEXT NOT NULL)");
      db.exec("CREATE TABLE directory_reads (id TEXT PRIMARY KEY, expiry INTEGER NOT NULL)");
      db.exec("INSERT INTO directory_fence VALUES (1, ?, ?)", revision, digest);
    }
    // A control preflight has no directory nonce. It must still check the
    // replay table before a bound site can be declared usable.
    db.exec("SELECT id, expiry FROM directory_reads LIMIT 1").toArray();
    const row = db.exec("SELECT revision, digest FROM directory_fence WHERE id=1").one();
    if (!/^[1-9][0-9]{0,19}$/.test(row.revision) || !/^[0-9a-f]{64}$/.test(row.digest)
      || BigInt(row.revision) > BigInt(revision)
      || (row.revision === revision && row.digest !== digest)) throw Error('version conflict');
    if (row.revision !== revision) {
      db.exec("UPDATE directory_fence SET revision=?, digest=? WHERE id=1", revision, digest);
    }
    if (nonce) {
      db.exec("DELETE FROM directory_reads WHERE expiry <= ?", now);
      if (expires <= now || db.exec("SELECT COUNT(*) AS n FROM directory_reads").one().n >= 512)
        throw Error('unavailable');
      db.exec("INSERT INTO directory_reads VALUES (?, ?)", nonce, expires);
    }
  });
}
