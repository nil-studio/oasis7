// Adapter #10349. The browser signs only its own proof. The
// trusted issuer must separately authenticate and countersign a takeover.
// Persist signed originals before send. Recover through read-only lookup.
import { BrowserParticipantError } from "./browser_participant_entry.js";
import { createBrowserSigningKey, validateBrowserSigningKey } from "./browser_game_identity.js";

const json = JSON.stringify;
const hex = bytes => Array.from(bytes, n => n.toString(16).padStart(2, "0")).join("");
const fail = code => { throw new BrowserParticipantError(code); };
const invalid = () => fail("participant_control_mismatch");
const key = v => typeof v === "string" && /^[0-9a-f]{64}$/.test(v) && v !== "0".repeat(64);
const id = v => typeof v === "string" && !!v && v.trim() === v && v.length <= 256 && !/[\u0000-\u001f\u007f-\u009f]/.test(v);
const digest = v => typeof v === "string" && /^blake3:[0-9a-f]{64}$/.test(v);
function integer(value) {
  if (typeof value !== "string" || !/^(0|[1-9][0-9]{0,19})$/.test(value) || !Number.isSafeInteger(Number(value))) invalid();
  return Number(value);
}
function fingerprint(codec, pub) {
  if (!key(pub)) invalid();
  const result = JSON.parse(codec.build("participant_device_fingerprint", json(pub)));
  if (!key(result)) invalid();
  return result;
}

function bindingKey(seen) {
  const { state, control, publication } = seen;
  if (state?.status !== "bound" || !control || !publication) invalid();
  return json([state.agent_id, state.owner_key_digest, state.owner_generation, control.account_key,
    control.binding_digest, control.policy_digest, control.branch_id, control.reorg_epoch]);
}

export function createParticipantHandover({ codec, fields, scopeKey, storage, cryptoImpl, active, getOwner, issuer, send, installed }) {
  const controlKey = seen => "control-device:" + json([scopeKey, bindingKey(seen)]);
  const random = () => hex(cryptoImpl.getRandomValues(new Uint8Array(32)));

  // This key is neither the canonical Owner nor the Viewer transport key.
  // Never generate a replacement during a read or lost-response recovery.
  async function device(seen, create = false) {
    const name = controlKey(seen);
    let row = await storage.get(name);
    active();
    if (create && row === undefined) {
      const candidate = await createBrowserSigningKey(name, cryptoImpl);
      active();
      row = await storage.update(name, value => {
        active();
        return value === undefined ? candidate : value;
      });
      active();
      const stored = await storage.get(name);
      if (row?.publicKeyHex !== stored?.publicKeyHex) fail("participant_storage_failed");
      row = stored;
    }
    if (row === undefined) return null;
    const signer = await validateBrowserSigningKey(row, name, "control-device", cryptoImpl);
    active();
    if (signer.publicKeyHex === issuer || codec.requestDigest("participant-owner-public-key-v1",
      json(signer.publicKeyHex)) === seen.state.owner_key_digest) invalid();
    return { signer, fingerprint: fingerprint(codec, signer.publicKeyHex), operation: row.targetGeneration === seen.control.generation ? row.handoverId : undefined };
  }

  function check(seen) {
    bindingKey(seen);
    const { control: c, state } = seen;
    const [service, environment, , account, world, genesis] = fields;
    if (c.account_key !== codec.requestDigest("participant-account-world", json([service, environment, account, world, genesis]))
      || !digest(c.binding_digest) || !digest(c.policy_digest) || !digest(c.account_key) || !id(c.branch_id)
      || c.generation !== state.control_generation) invalid();
  }

  async function plan(seen, choice) {
    check(seen);
    const { control: c } = seen;
    const tick = integer(c.logical_tick);
    const until = integer(c.proof_until_tick);
    if (until < tick || until - tick > 16) invalid();
    let operation = random(), change, domain, signer;
    if (choice.kind === "accept") {
      const offer = c.offer;
      const target = await device(seen);
      if (!target || !offer || !id(offer.grant_id) || !id(offer.task_id) || integer(offer.remaining_batches) < 1
        || integer(offer.valid_until_tick) < tick || c.current?.device_fingerprint === target.fingerprint) invalid();
      if (offer.device_fingerprint !== null || offer.handover_id !== null) {
        if (offer.device_fingerprint !== target.fingerprint || !key(offer.handover_id) || offer.handover_id !== target.operation) invalid();
        operation = offer.handover_id;
      }
      signer = target.signer;
      domain = "participant_control_device_accept_v1";
      change = { handover: { grant_id: offer.grant_id, device: bytes(target.fingerprint) } };
    } else {
      signer = await getOwner();
      active();
      if (signer.publicKeyHex === issuer || codec.requestDigest("participant-owner-public-key-v1",
        json(signer.publicKeyHex)) !== seen.state.owner_key_digest) invalid();
      if (choice.kind === "revoke") {
        // The offer is the latest proposal, not a complete inventory.
        // The original Owner may revoke any exact prior grant by its
        // saved ID. Only the World can determine whether it still exists.
        if (!id(choice.grant_id)) invalid();
        domain = "participant_control_owner_revoke_v1";
        change = { revoke: { grant_id: choice.grant_id } };
      } else {
        const count = integer(choice.max_batches), end = integer(choice.valid_until_tick);
        if (!id(choice.task_id) || !count || end < tick) invalid();
        let approval;
        if (choice.kind === "single" && key(choice.handover_id) && key(choice.device_fingerprint)) {
          approval = { single: { device: bytes(choice.device_fingerprint), handover_id: choice.handover_id } };
        } else if (choice.kind === "preauthorize" && choice.device_fingerprint === undefined && choice.handover_id === undefined) {
          approval = "authenticated_device";
        } else invalid();
        domain = "participant_control_owner_grant_v1";
        change = { grant: { approval, task_id: choice.task_id, max_batches: count, valid_from: tick, valid_until: end } };
      }
    }
    const request = { account_key: c.account_key, binding_digest: c.binding_digest, policy_digest: c.policy_digest,
      branch_id: c.branch_id, reorg_epoch: integer(c.reorg_epoch), operation_id: operation,
      expected_generation: integer(c.generation), valid_from_tick: tick, valid_until_tick: until, change };
    return { request, domain, signer };
  }
  function bytes(s) { return s.match(/../g).map(v => parseInt(v, 16)); }

  // Preview and confirmation use the same adapter instance. No caller can
  // supply the bytes to be signed or mutate the approved action in place.
  let pending;
  const operationKey = seen => "device-operation:" + json([scopeKey, bindingKey(seen)]);
  const vector = v => Array.isArray(v) && v.length === 32 && v.every(n => Number.isInteger(n) && n >= 0 && n < 256);
  const identity = c => ({ account_key: c.account_key, binding_digest: c.binding_digest, policy_digest: c.policy_digest,
    branch_id: c.branch_id, reorg_epoch: integer(c.reorg_epoch), valid_from_tick: integer(c.logical_tick),
    valid_until_tick: integer(c.proof_until_tick) });

  async function proof(signer, domain, request) {
    active();
    const signature_hex = hex(await signer.sign(codec.signingBytes(domain, json(request))));
    active();
    return { request, signature_hex, subject_public_key: signer.publicKeyHex };
  }

  async function probe(seen, asDevice) {
    const c = seen.control;
    const signer = asDevice ? (await device(seen))?.signer : await getOwner();
    if (!signer) invalid();
    const signed = await proof(signer, "participant_control_device_probe_v1", {
      ...identity(c), generation: integer(c.generation) });
    const scope = await send({ mode: "probe", signer: signed });
    if (scope?.status !== "scope" || scope.agent_id !== seen.state.agent_id || !id(scope.task_id)
      || !vector(scope.task_fence_digest) || !Array.isArray(scope.factories) || scope.factories.length > 64
      || !scope.factories.every(id) || (asDevice && scope.task_id !== c.current?.task_id)) invalid();
    return scope;
  }

  async function eligibility() {
    const v = await send({ mode: "eligibility" });
    if (v?.status !== "eligible" || !Number.isSafeInteger(v.expected_epoch) || v.expected_epoch < 0) invalid();
    return v.expected_epoch;
  }

  let approved;
  async function prepare(seen, choice, api) {
    approved = null;
    let view;
    if (choice.kind === "produce") {
      const c = seen.control;
      const target = await device(seen);
      if (!target || target.fingerprint !== c.current?.device_fingerprint || installed?.(seen) !== true) invalid();
      const scope = await probe(seen, true);
      if (!scope.factories.includes(choice.factory_id) || !id(choice.recipe_id)) invalid();
      const request = {
        control: { ...identity(c), operation_id: random(), expected_generation: integer(c.generation),
          change: { consume: { device: bytes(target.fingerprint), grant_id: c.current.grant_id,
            task_id: c.current.task_id, batches: 1 } } },
        agent_id: seen.state.agent_id, factory_id: choice.factory_id, recipe_id: choice.recipe_id,
        task_fence_digest: scope.task_fence_digest, quote_digest: Array(32).fill(0),
      };
      const quote = await send({ mode: "quote", signer: await proof(target.signer,
        "participant_control_device_production_quote_v1", request) });
      if (quote?.status !== "quote" || !vector(quote.quote_digest) || !quote.quote_digest.some(Boolean)
        || typeof quote.start !== "string" || quote.start.length > 32768 || !quote.summary) invalid();
      request.quote_digest = quote.quote_digest;
      view = { kind: "produce", request, start: quote.start, summary: quote.summary, world: fields[4], genesis: fields[5] };
    } else {
      const epoch = choice.kind === "accept" ? await eligibility() : undefined;
      view = await api.preview(seen, choice);
      if (epoch !== undefined) view.expected_epoch = epoch;
    }
    approved = { view: json(view), binding: bindingKey(seen), current: json(seen.control.current),
      publication: seen.publication };
    return view;
  }

  async function confirm(seen, view, api) {
    const approval = approved;
    approved = null;
    if (!approval || approval.view !== json(view) || approval.binding !== bindingKey(seen)) invalid();
    if (view.kind === "produce") {
      const target = await device(seen);
      const intent = view.request.control;
      const before = approval.publication, after = seen.publication;
      if (!target || installed?.(seen) !== true || target.fingerprint !== seen.control.current?.device_fingerprint
        || approval.current !== json(seen.control.current) || integer(seen.control.generation) !== intent.expected_generation
        || integer(seen.control.logical_tick) < intent.valid_from_tick || integer(seen.control.logical_tick) > intent.valid_until_tick
        || after.anchor.position < before.anchor.position
        || (after.anchor.position === before.anchor.position && json(after) !== json(before))
        || after.authority_context !== before.authority_context || after.anchor.active_authority_id !== before.anchor.active_authority_id) invalid();
      return { signer: await proof(target.signer, "participant_control_device_production_v1", view.request), start: view.start };
    }
    const { expected_epoch, ...original } = view;
    const { signer, requires_fresh_admission } = await api.confirm(seen, original);
    if (requires_fresh_admission !== (expected_epoch !== undefined)) invalid();
    return { signer, ...(requires_fresh_admission ? { expected_epoch } : {}) };
  }

  async function action(seen, input) {
    check(seen);
    if (seen.deviceControl !== true) invalid();
    const cmd = structuredClone(input);
    const name = operationKey(seen);
    const saved = await storage.get(name);
    active();
    if (cmd.kind === "status") {
      const current = await this.matches(seen);
      return { pending: saved?.pending === true, current, installed: current && installed?.(seen) === true,
        operation: saved?.operation, control: seen.control, agent: seen.state.agent_id,
        world: fields[4], genesis: fields[5] };
    }
    if (cmd.kind === "scope") return probe(seen, await this.matches(seen));
    if (cmd.kind === "resume") {
      if (!await this.matches(seen)) invalid();
      return { expectedEpoch: await eligibility(), generation: seen.control.generation,
        fingerprint: seen.control.current.device_fingerprint, agentId: seen.state.agent_id };
    }
    if (cmd.kind === "target") return this.target(seen);
    if (cmd.kind === "lookup") {
      if (!saved || !key(saved.operation) || cmd.operation !== saved.operation) invalid();
      const { signer, start } = saved.body;
      const result = await send({ mode: "lookup", signer, start });
      if (result?.operation_id !== saved.operation || !["committed", "unconfirmed", "expired"].includes(result.status)) invalid();
      if (result.status === "committed") {
        integer(result.generation);
        integer(result.committed_tick);
        if (start && !["settled", "unconfirmed"].includes(result.delivery?.status)) invalid();
      }
      const terminal = result.status === "expired" || (result.status === "committed" && (!start || result.delivery.status === "settled"));
      if (terminal) await storage.update(name, prev => {
        active();
        if (prev?.operation !== saved.operation || json(prev.body) !== json(saved.body)) invalid();
        return { ...prev, pending: false };
      });
      return result;
    }
    if (saved?.pending !== false && saved !== undefined) fail("participant_original_conflict");
    if (cmd.kind === "preview") return prepare(seen, cmd.choice, this);
    if (cmd.kind !== "confirm") invalid();
    const body = await confirm(seen, cmd.view, this);
    if (body.start && installed?.(seen) !== true) invalid();
    const request = body.signer.request;
    const operation = (request.control ?? request).operation_id;
    const original = { operation, body, pending: true };
    active();
    await storage.update(name, prev => {
      active();
      if (json(prev) !== json(saved)) invalid();
      return original;
    });
    if (json(await storage.get(name)) !== json(original)) fail("participant_storage_failed");
    active();
    if (body.start && installed?.(seen) !== true) invalid();
    const result = await send({ mode: "submit", ...body });
    if (result?.operation_id !== operation || !["received", "committed"].includes(result.status)) invalid();
    // Received is volatile. Even a replay must be recovered through both nodes.
    return { status: "received", operation };
  }

  return {
    action,
    check,
    async target(seen) {
      check(seen);
      const target = await device(seen, true);
      const name = controlKey(seen);
      const operation = random();
      const row = await storage.update(name, stored => {
        active();
        if (stored?.publicKeyHex !== target.signer.publicKeyHex) invalid();
        if (stored.targetGeneration === seen.control.generation && key(stored.handoverId)) return stored;
        return { ...stored, targetGeneration: seen.control.generation, handoverId: operation };
      });
      active();
      return { device_fingerprint: target.fingerprint, handover_id: row.handoverId };
    },
    async matches(seen) {
      check(seen);
      const target = await device(seen);
      return Boolean(target && target.fingerprint === seen.control.current?.device_fingerprint);
    },
    async preview(seen, choice) {
      pending = null;
      choice = structuredClone(choice);
      const { request, domain, signer } = await plan(seen, choice);
      active();
      const view = json({ kind: choice.kind, agent_id: seen.state.agent_id, owner_key_digest: seen.state.owner_key_digest,
        world: fields[4], genesis: fields[5], request, offer: choice.kind === "accept" ? seen.control.offer : undefined });
      pending = { view, request, domain, signer, key: bindingKey(seen), publication: seen.publication,
        current: json(seen.control.current), offer: json(seen.control.offer) };
      return JSON.parse(view);
    },
    async confirm(seen, view) {
      check(seen);
      const p = pending;
      pending = null;
      if (!p || p.view !== json(view) || p.key !== bindingKey(seen) ||
        p.current !== json(seen.control.current) || p.offer !== json(seen.control.offer) ||
        p.request.expected_generation !== integer(seen.control.generation)) invalid();
      const tick = integer(seen.control.logical_tick);
      const before = p.publication, after = seen.publication;
      if (tick < p.request.valid_from_tick || tick > p.request.valid_until_tick
        || (p.request.change.grant && p.request.change.grant.valid_until < tick)
        || after.anchor.position < before.anchor.position
        || (after.anchor.position === before.anchor.position && (json(after) !== json(before) || tick !== p.request.valid_from_tick))
        || after.authority_context !== before.authority_context || after.anchor.active_authority_id !== before.anchor.active_authority_id) invalid();
      const held = p.request.change.handover ? (await device(seen))?.signer : await getOwner();
      active();
      if (!held || held.publicKeyHex !== p.signer.publicKeyHex) invalid();
      const signature = await held.sign(codec.signingBytes(p.domain, json(p.request)));
      active();
      const signer = { request: p.request, subject_public_key: held.publicKeyHex, signature_hex: hex(signature) };
      // A device signature alone is deliberately not a complete ControlProofV1.
      return { signer, requires_fresh_admission: Boolean(p.request.change.handover) };
    },
  };
}
