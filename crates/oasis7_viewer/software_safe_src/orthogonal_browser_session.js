import { loadBrowserGameProtocol } from "./browser_game_protocol.js";
import { createBrowserGameDatabase, createBrowserSigningKey, validateBrowserSigningKey } from "./browser_game_identity.js";
import { browserControlOrigin, createBrowserControlOperation } from "./orthogonal_browser_control.js";
import { executeBrowserIntent } from "./orthogonal_browser_client.js";
import { openBrowserOrthogonalOutbox } from "./orthogonal_browser_outbox.js";

const fail = message => { throw new Error(message); };
function requireExisting(code) {
  throw Object.assign(new Error("existing session required"), { code });
}
const hex = bytes => Array.from(bytes, b => b.toString(16).padStart(2, "0")).join("");
const equal = (a, b) => a.length === b.length && a.every((v, i) => v === b[i]);
function decimal(value) {
  if (typeof value !== "string" || !/^(0|[1-9][0-9]{0,19})$/.test(value) || BigInt(value) > 0xffffffffffffffffn) fail("session decimal");
  return BigInt(value);
}
function nonce() {
  let value;
  do { value = new DataView(crypto.getRandomValues(new Uint8Array(8)).buffer).getBigUint64(0, true); } while (!value);
  return value.toString();
}
function validate(record, partition) {
  if (!record || Object.keys(record).length !== 7 || record.schema !== 1 || record.partition !== partition
    || !Number.isSafeInteger(record.revision) || record.revision < 0 || record.revision === Number.MAX_SAFE_INTEGER
    || typeof record.outboxInitialized !== "boolean") fail("session storage recovery required");
  decimal(record.lastTick);
  for (const value of [record.current, record.pending]) if (value !== null) {
    if (!value || Object.keys(value).length !== (value === record.pending ? 4 : 2)
      || Object.keys(value.key ?? {}).length !== 4 || !(value.certificate instanceof Uint8Array) || value.certificate.length > 4096
      || typeof value.key?.scopeKey !== "string" || value.key.scopeKey.length > 8192) fail("session storage recovery required");
  }
  if (record.pending !== null && (!["delegate", "revoke"].includes(record.pending.kind)
    || !(record.pending.original instanceof Uint8Array) || record.pending.original.length > 4096)) fail("session storage recovery required");
  return record;
}

// Stage S1 starter builder only. The first Smelter debits 22 materials and
// 10 electricity. Scope 5 permits gameplay and signed Resume, never uploads.
export const FIRST_DELEGATION = Object.freeze({ lifetimeTicks: "100", scopeMask: "5", maxQuotaSpend: "32" });

/** Explicit lifecycle consumer. No default renderer routing or closed-epoch authority. */
export async function openBrowserDelegatedSession(config, master, options = {}) {
  const endpoint = browserControlOrigin(config.endpoint), timeout = config.timeoutMs ?? 1500;
  if (!Number.isInteger(timeout) || timeout < 100 || timeout > 30000
    || typeof master?.sign !== "function" || (options.createNew !== undefined && typeof options.createNew !== "boolean")
    || Object.keys(options).some(name => !["createNew", "indexedDB"].includes(name))) fail("session configuration");
  const { bounded } = createBrowserControlOperation(endpoint, timeout);
  const protocol = await bounded(loadBrowserGameProtocol);
  if (typeof protocol.OrthogonalSession !== "function") fail("session protocol unavailable");
  const partition = protocol.OutboxState.canonical_partition(config.partitionJson);
  const part = JSON.parse(partition);
  if (master.publicKeyHex !== hex(part.actor)) fail("session master mismatch");
  const db = createBrowserGameDatabase(options.indexedDB, { strict: true });
  const storageKey = `orthogonal-session:${partition}`;
  let record;
  try {
    record = await bounded(() => db.get(storageKey));
    if (record === undefined) {
      if (!options.createNew) requireExisting("session_missing");
      record = await bounded(() => db.update(storageKey, value => value === undefined
        ? { schema: 1, partition, revision: 0, lastTick: "0", outboxInitialized: false, current: null, pending: null } : value));
    }
    validate(record, partition);
  } catch (error) { db.close(); throw error; }
  let closed = false, busy = false;
  async function operation(work, beforeSend) {
    if (closed || busy) fail("session closed or busy");
    busy = true;
    const check = () => { if (closed) fail("session closed; originals retained"); };
    const budget = createBrowserControlOperation(endpoint, timeout, { check, beforeSend }), bridge = new protocol.OrthogonalSession(partition);
    const wait = (start, cleanup) => budget.bounded(start, cleanup);
    const read = async () => {
      const value = validate(await wait(() => db.get(storageKey)), partition);
      for (const item of [value.current, value.pending]) if (item) {
        const key = await signer(item.key);
        if (key.publicKeyHex !== metadata(item.certificate).sessionKey) fail("session key mismatch");
      }
      return value;
    };
    const update = async (before, mutate) => wait(() => db.update(storageKey, stored => {
      validate(stored, partition);
      if (stored.revision !== before.revision) fail("session conflict; originals retained");
      const result = mutate(stored);
      return { ...result, revision: stored.revision + 1 };
    }));
    const signer = async key => wait(() => validateBrowserSigningKey(key, key.scopeKey, "orthogonal-session"));
    const authority = async before => {
      const n = nonce(), signed = await wait(() => master.sign(bridge.authority_signing_bytes(n)));
      const request = bridge.finish_authority(n, signed);
      const response = await wait(() => budget.call("authority", request));
      const payload = JSON.parse(bridge.verify_authority(request, response));
      if (decimal(payload.current_tick) < decimal(before.lastTick)) fail("session tick regression");
      return payload;
    };
    const metadata = certificate => JSON.parse(bridge.certificate_metadata(certificate));
    const active = (payload, certificate, requireActive = true) => {
      const info = metadata(certificate), value = payload.result.value.authority;
      if (!value || (requireActive && !value.active) || value.active_session_epoch !== info.epoch || !equal(value.session_pubkey, Uint8Array.from(info.sessionKey.match(/../g), s => parseInt(s, 16)))
        || !equal(value.certificate_digest, info.digest) || (requireActive && (decimal(payload.current_tick) < decimal(info.issued) || decimal(payload.current_tick) > decimal(info.expires)))
        || decimal(value.allowed_scope_mask) !== decimal(info.scope) || decimal(value.max_quota_spend) !== decimal(info.quota)
        || decimal(value.cumulative_quota_spend) > decimal(info.quota)) fail("session authority mismatch");
      return info;
    };
    try { return await work({ bridge, wait, read, update, signer, authority, active, metadata, call: budget.call, remaining: budget.remaining, lifecycle: { deadline: budget.deadline, check, beforeSend } }); }
    finally { bridge.free(); busy = false; }
  }
  async function finishPending(ctx, before) {
    const pending = before.pending;
    if (!pending) return before;
    const key = await ctx.signer(pending.key);
    if (key.publicKeyHex !== ctx.metadata(pending.certificate).sessionKey
      || (pending.kind === "delegate" && !equal(pending.original, pending.certificate))) fail("session pending binding");
    const response = await ctx.wait(() => ctx.call(pending.kind, pending.original));
    const result = JSON.parse(ctx.bridge.verify_operation(pending.kind, pending.original, response));
    if (decimal(result.current_tick) < decimal(before.lastTick)) fail("session tick regression");
    // Keep the raw operation until this local transaction itself commits.
    return ctx.update(before, stored => ({ ...stored, pending: null, lastTick: result.current_tick,
      current: pending.kind === "delegate" ? { key: pending.key, certificate: pending.certificate } : null }));
  }
  async function recoverWith(ctx, { existingOnly = false, inspectOnly = false } = {}) {
    let before = await ctx.read();
    let continuation;
    if (existingOnly) {
      // Continue is narrower than SDK recovery. Never finish a pending
      // registration/revocation, initialize an Outbox, or synthesize an action.
      if (before.pending) requireExisting(before.pending.kind === "delegate" ? "delegate_pending" : "revoke_pending");
      if (!before.current) requireExisting("session_missing");
      if (!before.outboxInitialized) requireExisting("outbox_uninitialized");
      const existing = await ctx.wait(() => openBrowserOrthogonalOutbox(partition), p => p.close());
      try {
        if (inspectOnly) {
          const epoch = String(ctx.metadata(before.current.certificate).epoch);
          continuation = await ctx.wait(() => existing.continuationStatus(epoch));
        }
      } finally { existing.close(); }
    } else before = await finishPending(ctx, before);
    const payload = await ctx.authority(before);
    if (continuation && decimal(payload.current_tick) < decimal(continuation.serverTick)) fail("outbox tick regression");
    if (!before.current) {
      before = await ctx.update(before, stored => ({ ...stored, lastTick: payload.current_tick }));
      return { before, payload, current: null };
    }
    const current = before.current;
    ctx.active(payload, current.certificate);
    const session = await ctx.signer(current.key);
    if (session.publicKeyHex !== ctx.metadata(current.certificate).sessionKey) fail("session key mismatch");
    before = await ctx.update(before, stored => ({ ...stored, lastTick: payload.current_tick }));
    if (inspectOnly) return { before, current, session, payload, continuation };
    let createNew = false;
    if (!before.outboxInitialized) {
      if (existingOnly) fail("existing outbox required");
      try {
        const outbox = await ctx.wait(() => openBrowserOrthogonalOutbox(partition), p => p.close());
        outbox.close();
      } catch { createNew = true; }
    }
    const recovery = await ctx.wait(() => executeBrowserIntent({ endpoint, timeoutMs: ctx.remaining(), partitionJson: partition,
      certificate: current.certificate, createNew }, master, session, ctx.lifecycle));
    if (!before.outboxInitialized) before = await ctx.update(before, stored => ({ ...stored, outboxInitialized: true }));
    return { before, payload, current, session, recovery };
  }
  function requireFirstTerms(info) {
    if (info.epoch !== 0 || info.scope !== FIRST_DELEGATION.scopeMask || info.quota !== FIRST_DELEGATION.maxQuotaSpend
      || decimal(info.expires) - decimal(info.issued) !== decimal(FIRST_DELEGATION.lifetimeTicks)) requireExisting("session_exists");
  }
  function firstCertificate(ctx, payload, certificate) {
    const info = ctx.active(payload, certificate);
    requireFirstTerms(info);
    if (decimal(payload.result.value.authority.cumulative_quota_spend) !== 0n) requireExisting("action_exists");
    return info;
  }
  async function register({ lifetimeTicks, scopeMask, maxQuotaSpend }, beforeSend) {
    const lifetime = decimal(lifetimeTicks), scope = decimal(scopeMask); decimal(maxQuotaSpend);
    if (!lifetime || !scope || (scope & ~7n)) fail("session certificate bounds");
    return operation(async ctx => {
      let before = await ctx.read();
      if (beforeSend) {
        if (before.pending?.kind === "revoke") requireExisting("revoke_pending");
        const existing = before.pending ?? before.current;
        if (existing) {
          // Never rotate or heal a missing outbox.
          if (before.pending && before.current) requireExisting("session_exists");
          if (before.outboxInitialized) {
            const { current, payload } = await recoverWith(ctx, { existingOnly: true, inspectOnly: true });
            firstCertificate(ctx, payload, current.certificate);
            return { registered: true, epoch: "0", existing: true };
          }
          const signed = await ctx.authority(before);
          if (signed.result.value.authority === null) {
            // A guard failure after the durable commit can precede the first POST.
            // Only explicit registration may resend the exact, still-valid original.
            if (!before.pending || signed.result.value.next_registration_epoch !== 0) requireExisting("session_exists");
            const info = ctx.metadata(existing.certificate), tick = decimal(signed.current_tick);
            requireFirstTerms(info);
            if (tick < decimal(info.issued) || tick > decimal(info.expires)) requireExisting("session_expiring");
            await finishPending(ctx, { ...before, lastTick: signed.current_tick });
            return { registered: true, epoch: "0", recovery: (await recoverWith(ctx)).recovery };
          }
          // A lost ACK with matching signed authority needs no registration POST.
          firstCertificate(ctx, signed, existing.certificate);
          if (before.pending) {
            if (!equal(existing.original, existing.certificate)) fail("session pending binding");
            await ctx.update(before, value => ({ ...value, lastTick: signed.current_tick,
              current: { key: existing.key, certificate: existing.certificate }, pending: null }));
          }
          return { registered: true, epoch: "0", recovery: (await recoverWith(ctx)).recovery };
        }
        if (before.outboxInitialized) requireExisting("session_missing");
      }
      if (before.pending?.kind === "delegate") {
        await finishPending(ctx, before);
        const recovered = await recoverWith(ctx);
        return { registered: true, recoveredOriginal: true,
          epoch: String(ctx.metadata(recovered.current.certificate).epoch), recovery: recovered.recovery };
      }
      if (before.pending) before = await finishPending(ctx, before);
      const payload = await ctx.authority(before), next = payload.result.value.next_registration_epoch;
      if (beforeSend && (next !== 0 || payload.result.value.authority !== null)) requireExisting("session_exists");
      if (!Number.isInteger(next) || next < 0 || next > 0xffffffff) fail("session epoch exhausted");
      const issued = decimal(payload.current_tick), expires = issued + lifetime;
      if (expires > 0xffffffffffffffffn) fail("session certificate expiry");
      if (beforeSend) await ctx.wait(() => beforeSend("delegate"));
      const scopeKey = `${partition}:session:${nonce()}`;
      const key = await ctx.wait(() => createBrowserSigningKey(scopeKey));
      const unsigned = ctx.bridge.prepare_certificate(key.publicKeyHex, next, issued.toString(), expires.toString(), scopeMask, maxQuotaSpend);
      const signed = await ctx.wait(() => master.sign(ctx.bridge.certificate_signing_bytes(unsigned)));
      const original = ctx.bridge.finish_certificate(unsigned, signed);
      before = await ctx.update(before, stored => ({ ...stored, lastTick: payload.current_tick,
        pending: { kind: "delegate", original, certificate: original, key } }));
      await finishPending(ctx, before);
      const recovered = await recoverWith(ctx);
      return { registered: true, epoch: String(ctx.metadata(recovered.current.certificate).epoch), recovery: recovered.recovery };
    }, beforeSend);
  }
  // Keep the local queue separate from the signed view. A session watermark
  // cannot acknowledge individual originals. Only explicit Continue reconciles.
  function inspectResources(agentId, beforeSend) {
    if (typeof beforeSend !== "function") fail("account guard required");
    return operation(async ctx => {
      const { before, current, session, continuation } = await recoverWith(ctx, { existingOnly: true, inspectOnly: true });
      const signer = new protocol.OrthogonalSigner(partition, current.certificate);
      try {
        const n = nonce();
        const signed = await ctx.wait(() => session.sign(signer.view_signing_bytes(agentId, n)));
        const request = signer.finish_view(agentId, n, signed);
        const response = await ctx.wait(() => ctx.call("view", request, current.certificate));
        const view = JSON.parse(signer.verify_view(request, response));
        if (decimal(view.commit_tick) < decimal(before.lastTick)) fail("session tick regression");
        await ctx.update(before, stored => ({ ...stored, lastTick: view.commit_tick }));
        return { view, continuation };
      } finally { signer.free(); }
    }, beforeSend);
  }
  return Object.freeze({
    register(options) { return register(options); },
    registerFirst(beforeSend) {
      if (typeof beforeSend !== "function") fail("account guard required");
      return register(FIRST_DELEGATION, beforeSend);
    },
    executeFirst(action, beforeSend) {
      if (typeof beforeSend !== "function") fail("account guard required");
      return operation(async ctx => {
        const { current, session, payload } = await recoverWith(ctx, { existingOnly: true, inspectOnly: true });
        const info = firstCertificate(ctx, payload, current.certificate);
        const expiry = decimal(payload.current_tick) + 20n;
        // Leave a signed recovery window for expired originals.
        if (expiry >= decimal(info.expires)) requireExisting("session_expiring");
        return ctx.wait(() => executeBrowserIntent({ endpoint, timeoutMs: ctx.remaining(), partitionJson: partition,
          certificate: current.certificate, action, maxTickExpiry: expiry.toString(), firstOnly: true },
          master, session, ctx.lifecycle));
      }, beforeSend);
    },
    inspectResources,
    async view(agentId, beforeSend) { return (await inspectResources(agentId, beforeSend)).view; },
    continueExisting(beforeSend) {
      if (typeof beforeSend !== "function") fail("account guard required");
      return operation(async ctx => (await recoverWith(ctx, { existingOnly: true })).recovery, beforeSend);
    },
    recover() { return operation(async ctx => {
      const result = await recoverWith(ctx);
      return { registered: result.current !== null, recovery: result.recovery ?? null };
    }); },
    execute(action, maxTickExpiry) { return operation(async ctx => {
      decimal(maxTickExpiry);
      const result = await recoverWith(ctx);
      if (!result.current || result.recovery.retained || result.recovery.oldEpochRequiresProof.length) fail("session recovery requires proofs");
      return ctx.wait(() => executeBrowserIntent({ endpoint, timeoutMs: ctx.remaining(), partitionJson: partition,
        certificate: result.current.certificate, action, maxTickExpiry }, master, result.session, ctx.lifecycle));
    }); },
    revoke() { return operation(async ctx => {
      let before = await ctx.read();
      if (before.pending?.kind === "revoke") {
        await finishPending(ctx, before);
        return { revoked: true, recoveredOriginal: true, originalsRetained: true };
      }
      if (before.pending) before = await finishPending(ctx, before);
      if (!before.current) fail("session has no certificate");
      const payload = await ctx.authority(before), info = ctx.active(payload, before.current.certificate, false);
      const nonce = payload.result.value.next_revocation_nonce;
      if (nonce === null) fail("session nonce exhausted");
      const unsigned = ctx.bridge.prepare_revocation(info.epoch, nonce);
      const signed = await ctx.wait(() => master.sign(ctx.bridge.revocation_signing_bytes(unsigned)));
      const original = ctx.bridge.finish_revocation(unsigned, signed);
      before = await ctx.update(before, stored => ({ ...stored, lastTick: payload.current_tick,
        pending: { kind: "revoke", original, certificate: stored.current.certificate, key: stored.current.key } }));
      await finishPending(ctx, before);
      return { revoked: true, originalsRetained: true };
    }); },
    close() { closed = true; db.close(); },
  });
}
