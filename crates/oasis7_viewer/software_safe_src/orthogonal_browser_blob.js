import { loadBrowserGameProtocol } from "./browser_game_protocol.js";
const CHUNK = 262144, MAX_BLOB = 0xffffffff;
const verified = new WeakSet();
const hex = bytes => Array.from(bytes, value => value.toString(16).padStart(2, "0")).join("");
function unhex(value, max) {
  if (typeof value !== "string" || !value.length || value.length > max * 2 || value.length % 2 || !/^[0-9a-f]+$/.test(value)) throw new Error("invalid binary carrier");
  return Uint8Array.from(value.match(/../g), byte => parseInt(byte, 16));
}
function limits(config) {
  if (!config || typeof config.endpoint !== "string" || config.endpoint.length > 512 || typeof config.partitionJson !== "string" || config.partitionJson.length > 4096
    || !(config.certificate instanceof Uint8Array) || config.certificate.length > 4096
    || (config.nonce !== undefined && (typeof config.nonce !== "string" || config.nonce.length > 20))) throw new Error("invalid blob configuration");
  const url = new URL(config.endpoint), timeout = config.timeoutMs ?? 30000;
  if (url.origin !== config.endpoint || url.protocol !== "https:" || url.username || url.password || url.search || url.hash
    || !Number.isInteger(timeout) || timeout < 100 || timeout > 120000) throw new Error("exact HTTPS origin and bounded timeout required");
  return timeout;
}
function configuration(input) {
  const value = { endpoint: input?.endpoint, partitionJson: input?.partitionJson, certificate: input?.certificate, timeoutMs: input?.timeoutMs, nonce: input?.nonce, signal: input?.signal };
  const timeoutMs = limits(value), certificate = Uint8Array.prototype.slice.call(value.certificate, 0, 4097);
  if (certificate.length > 4096) throw new Error("certificate bound");
  return Object.freeze({ ...value, certificate, timeoutMs });
}
function operation(config) {
  let deadline = performance.now() + limits(config), timer;
  const abort = new AbortController(), cancel = () => abort.abort();
  config.signal?.addEventListener("abort", cancel, { once: true }); if (config.signal?.aborted) cancel();
  const check = () => { if (abort.signal.aborted || performance.now() >= deadline) throw new Error("blob deadline or cancellation; no completion"); };
  const schedule = () => { clearTimeout(timer); timer = setTimeout(cancel, Math.max(0, deadline - performance.now())); };
  schedule();
  return { signal: abort.signal, check,
    shorten(until) { deadline = Math.min(deadline, until); check(); schedule(); },
    async wait(start) {
      check(); let rejectAbort;
      try {
        const result = await Promise.race([Promise.resolve().then(() => { check(); return start(); }), new Promise((_, reject) => { rejectAbort = () => reject(new Error("blob deadline or cancellation; no completion")); abort.signal.addEventListener("abort", rejectAbort, { once: true }); })]);
        check(); return result;
      } finally { abort.signal.removeEventListener("abort", rejectAbort); }
    },
    close() { clearTimeout(timer); config.signal?.removeEventListener("abort", cancel); cancel(); },
  };
}
async function signer(config, op) {
  const bridge = await op.wait(loadBrowserGameProtocol);
  const result = new bridge.OrthogonalSigner(config.partitionJson, config.certificate);
  if (typeof result.begin_blob_upload !== "function") { result.free(); throw new Error("blob protocol unavailable"); }
  return result;
}
function sessionKey(session, signer) {
  if (!session || session.publicKeyHex !== signer.session_key() || typeof session.sign !== "function") throw new Error("blob session key mismatch");
}
async function sign(state, session, op) {
  const signature = await op.wait(() => session.sign(state.signing_bytes()));
  if (!(signature instanceof Uint8Array) || signature.length !== 64) throw new Error("signature bound");
  const raw = state.finish_request(signature); op.check();
  if (raw.length > 4096) throw new Error("request bound"); return raw;
}
function headers(config, raw, uploadToken) {
  const result = new Headers({ "x-oasis7-session-certificate": hex(config.certificate) });
  if (raw) result.set("x-oasis7-signed-request", hex(raw));
  if (uploadToken) result.set("x-oasis7-upload-token", uploadToken);
  if ([...result].reduce((n, [key, value]) => n + key.length + value.length + 4, config.endpoint.length + 512) > 16384) throw new Error("application header bound");
  return result;
}
async function jsonReply(response, op) {
  if (response.status !== 200 || response.headers.get("content-type") !== "application/json" || !response.body) throw new Error("blob HTTP rejected");
  const reader = response.body.getReader(), chunks = []; let size = 0;
  try {
    while (true) {
      const { value, done } = await op.wait(() => reader.read()); if (done) break;
      size += value.length; if (size > 8192) throw new Error("storage reply bound"); chunks.push(value);
    }
    const bytes = new Uint8Array(size); let at = 0; for (const chunk of chunks) { bytes.set(chunk, at); at += chunk.length; } return bytes;
  } finally { void reader.cancel().catch(() => {}); try { reader.releaseLock(); } catch {} }
}
function freeze(value) { if (value && typeof value === "object") { for (const child of Object.values(value)) freeze(child); Object.freeze(value); } return value; }
function success(metadata, op) { const result = freeze({ metadata, storageOnly: true }); op.check(); verified.add(result); return result; }
export function isBrowserVerifiedBlob(value) { return verified.has(value); }
/** A File/Blob is read in two bounded passes; only the <=16384-leaf/32768-node tree survives preparation. */
export async function prepareBrowserBlobSource(config, file, kind = 2) {
  config = configuration(config);
  const op = operation(config); let protocol, hasher, retained = false;
  try {
    if (!Number.isInteger(kind) || kind < 1 || kind > 3 || !(file instanceof Blob) || !Number.isInteger(file.size) || file.size < 1 || file.size > MAX_BLOB) throw new Error("source bound");
    protocol = await signer(config, op); hasher = protocol.blob_source(file.size, kind);
    const chunks = Math.ceil(file.size / CHUNK);
    for (let index = 0; index < chunks; index++) {
      const bytes = new Uint8Array(await op.wait(() => file.slice(index * CHUNK, Math.min(file.size, (index + 1) * CHUNK)).arrayBuffer()));
      hasher.push_hash(bytes); op.check();
    }
    const metadataJson = hasher.metadata(); let next = 0, closed = false;
    const source = Object.freeze({ metadataJson,
      async read(index, signal) {
        if (closed || signal?.aborted || index !== next) throw new Error("source order/cancellation"); next++;
        if (index === chunks) return null;
        const bytes = new Uint8Array(await file.slice(index * CHUNK, Math.min(file.size, (index + 1) * CHUNK)).arrayBuffer());
        if (signal?.aborted || closed) throw new Error("source cancelled");
        return { bytes, proof: hasher.proof(index) };
      },
      close() { if (!closed) { closed = true; hasher.free(); } },
    }); op.check(); retained = true; return source;
  } finally { if (!retained) hasher?.free(); protocol?.free(); op.close(); }
}
/** Public opt-in stream. Source read/close promises must terminate; failed/unknown storage never installs. */
export async function uploadBrowserBlob(config, session, source) {
  config = configuration(config);
  const op = operation(config); let protocol, state;
  try {
    const metadataJson = source?.metadataJson, read = source?.read;
    if (typeof metadataJson !== "string" || metadataJson.length > 2048 || typeof read !== "function") throw new Error("blob source");
    const readSource = read.bind(source);
    protocol = await signer(config, op); sessionKey(session, protocol); state = protocol.begin_blob_upload(metadataJson, config.nonce ?? nonce());
    const metadata = JSON.parse(metadataJson), raw = await sign(state, session, op), began = performance.now();
    let response = await op.wait(() => fetch(config.endpoint + "/v1/blobs/presign", { method: "POST", body: raw, headers: new Headers([...headers(config), ["content-type", "application/json"]]), signal: op.signal, redirect: "error", credentials: "omit", cache: "no-store" }));
    const phase = state.verify_presign(await jsonReply(response, op)); op.check();
    if (phase === "already_present") return success(JSON.parse(state.result_json()), op);
    op.shorten(began + state.lifetime_ms());
    const chunks = Math.ceil(metadata.byte_len / CHUNK); let index = 0, bodyComplete = false;
    const body = new ReadableStream({
      async pull(controller) {
        try {
          op.check();
          if (index === chunks) { bodyComplete = true; controller.close(); return; }
          const part = await op.wait(() => readSource(index, op.signal));
          const expected = Math.min(CHUNK, metadata.byte_len - index * CHUNK);
          if (!(part?.bytes instanceof Uint8Array) || part.bytes.length !== expected || !(part.proof instanceof Uint8Array) || part.proof.length > 448) throw new Error("source chunk/proof bound");
          const frame = state.frame(part.bytes, part.proof);
          if (index + 1 === chunks) { if (await op.wait(() => readSource(chunks, op.signal)) !== null) throw new Error("source extra bytes"); state.finish_source(); }
          op.check(); index++; controller.enqueue(frame);
        } catch (error) { controller.error(error); }
      },
    }, { highWaterMark: 0 });
    const uploadHeaders = headers(config, raw, state.upload_token()); uploadHeaders.set("content-type", "application/octet-stream");
    response = await op.wait(() => fetch(config.endpoint + "/v1/blobs/upload", { method: "POST", headers: uploadHeaders, body, duplex: "half", signal: op.signal, redirect: "error", credentials: "omit", cache: "no-store" }));
    const reply = await jsonReply(response, op); if (!bodyComplete) throw new Error("upload body incomplete");
    state.verify_stored(reply); op.check(); return success(JSON.parse(state.result_json()), op);
  } finally { op.close(); state?.free(); protocol?.free(); try { void Promise.resolve(source?.close?.()).catch(() => {}); } catch {} }
}
function nonce() { for (let i = 0; i < 8; i++) { const n = new DataView(crypto.getRandomValues(new Uint8Array(8)).buffer).getBigUint64(0, true); if (n) return n.toString(); } throw new Error("nonce entropy"); }
/** Deliver receives provisional borrowed <=64KiB bytes; publish a sink only after verified completion. */
export async function downloadBrowserBlob(config, session, cid, byteLength, deliver) {
  config = configuration(config);
  const op = operation(config); let protocol, state, reader;
  try {
    if (typeof cid !== "string" || cid.length !== 64 || !Number.isInteger(byteLength) || byteLength < 1 || byteLength > MAX_BLOB || typeof deliver !== "function") throw new Error("read bound");
    protocol = await signer(config, op); sessionKey(session, protocol); state = protocol.begin_blob_read(cid, byteLength, config.nonce ?? nonce());
    const raw = await sign(state, session, op);
    const response = await op.wait(() => fetch(config.endpoint + state.path(), { method: "GET", headers: headers(config, raw), signal: op.signal, redirect: "error", credentials: "omit", cache: "no-store" }));
    if (response.status !== 200 || response.headers.get("content-type") !== "application/octet-stream" || !response.body) throw new Error("read HTTP rejected");
    state.verify_metadata(unhex(response.headers.get("x-oasis7-blob-metadata"), 4096)); op.check();
    // Fetch byte streams are required; no whole-body or unbounded default-reader fallback.
    reader = response.body.getReader({ mode: "byob" }); let buffer = new Uint8Array(65536);
    while (true) {
      const { value, done } = await op.wait(() => reader.read(buffer));
      if (value?.length) {
        if (value.length > 65536) throw new Error("read chunk bound");
        state.push_read(value); await op.wait(() => deliver(value)); buffer = new Uint8Array(value.buffer);
      } else if (!done) throw new Error("read made no progress");
      if (done) break;
    }
    op.check(); const result = JSON.parse(state.finish_read()); op.check(); return success(result, op);
  } finally { op.close(); if (reader) { void reader.cancel().catch(() => {}); try { reader.releaseLock(); } catch {} } state?.free(); protocol?.free(); }
}
