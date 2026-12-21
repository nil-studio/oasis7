import { browserControlOrigin, createBrowserControlOperation } from "./orthogonal_browser_control.js";
import { loadBrowserGameProtocol } from "./browser_game_protocol.js";
import { createBrowserOrthogonalOutbox, openBrowserOrthogonalOutbox, isBrowserDurablePacket } from "./orthogonal_browser_outbox.js";

function nonce() { return new DataView(crypto.getRandomValues(new Uint8Array(8)).buffer).getBigUint64(0, true).toString(); }
function key(signer, expected) {
  if (!signer || signer.publicKeyHex !== expected || typeof signer.sign !== "function") throw new Error("signer/certificate mismatch");
}
function equal(a, b) { return a.length === b.length && a.every((v, i) => v === b[i]); }

/** Public opt-in sender. Its fixture transport does not assert that a real Host is deployed. */
export async function executeBrowserIntent(config, master, session, lifecycle) {
  const origin = browserControlOrigin(config.endpoint), timeout = config.timeoutMs ?? 1500;
  if (!Number.isInteger(timeout) || timeout < 100 || timeout > 30000
    || (config.action === undefined) !== (config.maxTickExpiry === undefined)
    || (config.createNew !== undefined && typeof config.createNew !== "boolean")
    || (config.maxTickExpiry !== undefined && typeof config.maxTickExpiry !== "string")
    || !(config.certificate instanceof Uint8Array) || config.certificate.length > 4096) throw new Error("invalid browser operation");
  const { bounded, call } = createBrowserControlOperation(origin, timeout, lifecycle);
  const certificate = config.certificate.slice(), bridge = await bounded(loadBrowserGameProtocol);
  const partition = bridge.OutboxState.canonical_partition(config.partitionJson);
  const signer = new bridge.OrthogonalSigner(partition, certificate), epoch = signer.epoch();
  let outbox;
  const storage = (method, ...args) => bounded(() => outbox[method](...args));
  const control = async (kind, requested = epoch) => {
    const n = nonce(), owner = kind === "authority" ? master : session;
    const signature = await bounded(() => owner.sign(signer.control_signing_bytes(kind, n, requested)));
    const request = signer.finish_control(kind, n, requested, signature);
    return [request, await call(kind, request, kind === "resume" ? certificate : undefined)];
  };
  const resume = async target => {
    const [request, response] = await control("resume", target);
    await storage("reconcile", target, request, response);
  };
  try {
    key(master, signer.actor_key()); key(session, signer.session_key());
    // Missing/corrupt existing state fails before any network operation; never heal it.
    if (!config.createNew) outbox = await bounded(() => openBrowserOrthogonalOutbox(partition), p => p.close());
    const [request, response] = await control("resume");
    if (outbox) await storage("reconcile", epoch, request, response);
    else outbox = await bounded(() => createBrowserOrthogonalOutbox(partition, epoch, request, response), p => p.close());
    for (const old of await storage("pendingEpochs")) if (old !== epoch) await resume(old);
    const [authorityRequest, authorityResponse] = await control("authority");
    await storage("rememberCertificate", authorityRequest, authorityResponse, certificate);
    if (config.action !== undefined) {
      const sequence = await storage("nextSequence", epoch);
      // An interrupted first action is reconciled via Continue only. Never
      // issue a replacement after a lost reply, including after a reload.
      if (config.firstOnly && (epoch !== "0" || sequence !== "1" || (await storage("pendingEpochs")).length)) {
        throw Object.assign(new Error("first action already issued"), { code: "action_exists" });
      }
      if (typeof sequence !== "string") throw new Error("sequence exhausted");
      if (config.firstOnly) await bounded(() => lifecycle.beforeSend("intent"));
      const unsigned = signer.prepare_intent(sequence, config.maxTickExpiry, JSON.stringify(config.action));
      const signature = await bounded(() => session.sign(signer.intent_signing_bytes(unsigned)));
      const original = signer.finish_intent(unsigned, signature);
      // This awaited publication, not a plain pending DTO, is the only route to sending.
      await storage("enqueue", authorityRequest, authorityResponse, certificate, original);
    }
    const pending = await storage("pendingForEpoch", epoch);
    pending.sort((a, b) => BigInt(a.sequence()) < BigInt(b.sequence()) ? -1 : BigInt(a.sequence()) > BigInt(b.sequence()) ? 1 : 0);
    let acknowledgments = 0;
    for (const packet of pending) {
      if (!isBrowserDurablePacket(packet) || JSON.stringify(packet.partition()) !== partition) throw new Error("durable partition mismatch");
      if (String(packet.epoch()) !== epoch) continue;
      if (!equal(packet.certificate(), certificate)) throw new Error("certificate differs; originals retained");
      const original = packet.original(), response = await call("intent", original, packet.certificate());
      signer.verify_ack(original, response); acknowledgments++;
    }
    await resume(epoch); // ACK alone never removes an original.
    return Object.freeze({ acknowledgments, ...(await storage("continuationStatus", epoch)) });
  } finally { outbox?.close(); signer.free(); }
}
