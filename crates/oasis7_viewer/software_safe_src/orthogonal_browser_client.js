import { loadBrowserGameProtocol } from "./browser_game_protocol.js";
import { createBrowserOrthogonalOutbox, openBrowserOrthogonalOutbox, isBrowserDurablePacket } from "./orthogonal_browser_outbox.js";

const hex = bytes => Array.from(bytes, byte => byte.toString(16).padStart(2, "0")).join("");
function nonce() { return new DataView(crypto.getRandomValues(new Uint8Array(8)).buffer).getBigUint64(0, true).toString(); }
function endpoint(value) {
  if (typeof value !== "string" || value.length > 2048) throw new Error("invalid endpoint");
  const url = new URL(value), host = url.hostname;
  const local = host === "[::1]" || /^127(?:\.(?:0|[1-9][0-9]{0,2})){3}$/.test(host);
  if (url.origin !== value || url.username || url.password || url.search || url.hash
    || (url.protocol !== "https:" && !(url.protocol === "http:" && local))) throw new Error("exact HTTPS or numeric loopback origin required");
  return value;
}
function key(signer, expected) {
  if (!signer || signer.publicKeyHex !== expected || typeof signer.sign !== "function") throw new Error("signer/certificate mismatch");
}
function equal(a, b) { return a.length === b.length && a.every((v, i) => v === b[i]); }

/** Public opt-in sender. Its fixture transport does not assert that a real Host is deployed. */
export async function executeBrowserIntent(config, master, session) {
  const origin = endpoint(config.endpoint), timeout = config.timeoutMs ?? 1500;
  if (!Number.isInteger(timeout) || timeout < 100 || timeout > 30000
    || (config.action === undefined) !== (config.maxTickExpiry === undefined)
    || !(config.certificate instanceof Uint8Array) || config.certificate.length > 4096) throw new Error("invalid browser operation");
  const certificate = config.certificate.slice(), bridge = await loadBrowserGameProtocol();
  const partition = bridge.OutboxState.canonical_partition(config.partitionJson);
  const signer = new bridge.OrthogonalSigner(partition, certificate), epoch = signer.epoch();
  const deadline = performance.now() + timeout;
  let outbox;
  const call = async (kind, raw, cert) => {
    if (!(raw instanceof Uint8Array) || raw.length > 4096) throw new Error("request bound");
    const path = `/v1/${kind === "intent" ? "intents" : `sessions/${kind}`}`;
    const headers = new Headers();
    if (kind === "intent") headers.set("content-type", "application/octet-stream");
    else headers.set("x-oasis7-signed-request", hex(raw));
    if (cert) headers.set("x-oasis7-session-certificate", hex(cert));
    if ([...headers].reduce((sum, [k, v]) => sum + k.length + v.length + 4, origin.length + path.length + 256) > 16384) throw new Error("application header bound");
    const remaining = deadline - performance.now();
    if (remaining <= 0) throw new Error("deadline elapsed; originals retained");
    const controller = new AbortController(), timer = setTimeout(() => controller.abort(), remaining);
    let reader;
    try {
      const response = await fetch(origin + path, { method: kind === "intent" ? "POST" : "GET", headers,
        body: kind === "intent" ? raw : undefined, signal: controller.signal, redirect: "error", credentials: "omit", cache: "no-store" });
      if (!response.ok || !response.body) throw new Error("HTTP rejected; originals retained");
      reader = response.body.getReader();
      const chunks = []; let size = 0;
      while (true) {
        const { value, done } = await reader.read();
        if (done) break;
        size += value.length;
        if (size > 65536) throw new Error("response bound; originals retained");
        chunks.push(value);
      }
      if (performance.now() >= deadline) throw new Error("response deadline; originals retained");
      const bytes = new Uint8Array(size); let offset = 0;
      for (const chunk of chunks) { bytes.set(chunk, offset); offset += chunk.length; }
      return bytes;
    } finally { clearTimeout(timer); if (reader) { await reader.cancel().catch(() => {}); reader.releaseLock(); } }
  };
  const control = async (kind, requested = epoch) => {
    const n = nonce(), owner = kind === "authority" ? master : session;
    const signature = await owner.sign(signer.control_signing_bytes(kind, n, requested));
    const request = signer.finish_control(kind, n, requested, signature);
    return [request, await call(kind, request, kind === "resume" ? certificate : undefined)];
  };
  const resume = async target => {
    const [request, response] = await control("resume", target);
    await outbox.reconcile(target, request, response);
  };
  try {
    key(master, signer.actor_key()); key(session, signer.session_key());
    // Missing/corrupt existing state fails before any network operation; never heal it.
    if (!config.createNew) outbox = await openBrowserOrthogonalOutbox(partition);
    const [request, response] = await control("resume");
    if (outbox) await outbox.reconcile(epoch, request, response);
    else outbox = await createBrowserOrthogonalOutbox(partition, epoch, request, response);
    for (const old of new Set((await outbox.pending()).map(p => p.epoch()))) if (old !== epoch) await resume(old);
    const [authorityRequest, authorityResponse] = await control("authority");
    await outbox.rememberCertificate(authorityRequest, authorityResponse, certificate);
    if (config.action !== undefined) {
      const sequence = await outbox.nextSequence(epoch);
      if (sequence === null) throw new Error("sequence exhausted");
      const unsigned = signer.prepare_intent(sequence, config.maxTickExpiry, JSON.stringify(config.action));
      const signature = await session.sign(signer.intent_signing_bytes(unsigned));
      const original = signer.finish_intent(unsigned, signature);
      // This awaited publication, not a plain pending DTO, is the only route to sending.
      await outbox.enqueue(authorityRequest, authorityResponse, certificate, original);
    }
    const pending = await outbox.pending(), oldEpochRequiresProof = new Set();
    pending.sort((a, b) => BigInt(a.sequence()) < BigInt(b.sequence()) ? -1 : BigInt(a.sequence()) > BigInt(b.sequence()) ? 1 : 0);
    let acknowledgments = 0;
    for (const packet of pending) {
      if (!isBrowserDurablePacket(packet) || JSON.stringify(packet.partition()) !== partition) throw new Error("durable partition mismatch");
      if (packet.epoch() !== epoch) { oldEpochRequiresProof.add(packet.epoch()); continue; }
      if (!equal(packet.certificate(), certificate)) throw new Error("certificate differs; originals retained");
      const original = packet.original(), response = await call("intent", original, packet.certificate());
      signer.verify_ack(original, response); acknowledgments++;
    }
    await resume(epoch); // ACK alone never removes an original.
    const metadata = await outbox.metadata();
    return Object.freeze({ acknowledgments, oldEpochRequiresProof: [...oldEpochRequiresProof], retained: (await outbox.pending()).length,
      nextSequence: await outbox.nextSequence(epoch), serverTick: metadata.lastServiceTick });
  } finally { outbox?.close(); signer.free(); }
}
