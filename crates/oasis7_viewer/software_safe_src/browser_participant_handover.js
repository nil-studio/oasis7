// Adapter #10349. Prepare only the existing World control proof. The
// trusted issuer must separately authenticate and countersign a takeover.
// No transport, issuer signature, automatic approval or gameplay permission.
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

export function createParticipantHandover({ codec, fields, scopeKey, storage, cryptoImpl, active, getOwner, issuer }) {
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
  return {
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
