// Optional admission step for the canonical participant entry. This owns only
// the applicant. Owner keys, signed originals, delivery and world verification
// stay in their existing stores. Merely reading a binding cannot allocate keys.
import { createParticipantHandover } from "./browser_participant_handover.js";
import { createBrowserGameDatabase, createBrowserOwnerIdentity, createBrowserSigningKey,
  validateBrowserSigningKey } from "./browser_game_identity.js";
import { BrowserParticipantError, createBrowserParticipantEntry, createBrowserParticipantGateway, discoverBrowserParticipant, isParticipantFormalAnchor } from "./browser_participant_entry.js";

const fail = code => { throw new BrowserParticipantError(code); };
const hex = bytes => Array.from(bytes, byte => byte.toString(16).padStart(2, "0")).join("");
const hex32 = value => typeof value === "string" && /^[a-f0-9]{64}$/.test(value);
const decimal = value => typeof value === "string" && /^(0|[1-9][0-9]{0,19})$/.test(value)
  && BigInt(value) <= 18446744073709551615n;
const positive = value => decimal(value) && value !== "0";
const next = value => String(BigInt(value) + 1n);

export function createBrowserFirstOwner(options = {}) {
  const { accountId, codec, signal, isCurrent = () => true, cryptoImpl = globalThis.crypto,
    locks = globalThis.navigator?.locks, indexedDB, fetchImpl } = options;
  const config = { ...options.config, world: { ...options.config?.world }, identity: { ...options.config?.identity } };
  const { world, identity } = config;
  const fields = [identity.service_id, identity.environment_id, identity.instance_epoch, accountId, world.world_id, world.genesis_digest];
  if (fields.some(v => typeof v !== "string" || !v.trim() || v.length > 512) || !decimal(identity.instance_epoch)
    || !hex32(config.servicePublicKey) || !hex32(config.participantIssuerPublicKey)) fail("participant_configuration_invalid");
  const scope = { worldId: world.world_id, genesisDigest: world.genesis_digest, accountId };
  const scopeKey = JSON.stringify([...fields, config.servicePublicKey, config.participantIssuerPublicKey]);
  const key = "first-owner:" + scopeKey;
  const storage = options.storage ?? createBrowserGameDatabase(indexedDB, { strict: true });
  const owners = createBrowserOwnerIdentity({ storage, cryptoImpl });
  const transport = createBrowserParticipantGateway({ config, accountId, fetchImpl, signal });
  const active = () => {
    if (signal?.aborted || !isCurrent()) fail("participant_stopped");
    const current = options.config;
    if (current.endpoint !== config.endpoint || current.identity?.service_id !== identity.service_id
      || current.identity?.environment_id !== identity.environment_id || current.identity?.instance_epoch !== identity.instance_epoch
      || current.world?.world_id !== world.world_id || current.world?.genesis_digest !== world.genesis_digest
      || current.servicePublicKey !== config.servicePublicKey || current.participantIssuerPublicKey !== config.participantIssuerPublicKey
      || options.accountId !== accountId) fail("participant_account_changed");
  };
  async function call(path, body, phase) {
    active();
    const result = JSON.parse(await transport.gatewayCall(path, body, { beforeSend: active }));
    active();
    const ns = result.identity_namespace;
    if (result.phase !== phase || result.account_id !== accountId || result.world?.world_id !== world.world_id
      || result.world?.genesis_digest !== world.genesis_digest || ns?.service_id !== identity.service_id
      || ns?.environment_id !== identity.environment_id || ns?.instance_epoch !== identity.instance_epoch) fail("participant_response_unknown");
    return result;
  }
  async function read() {
    active();
    const discovery = await discoverBrowserParticipant(transport, config);
    const result = await call("/participant/binding", {}, "participant_binding");
    const { state, reservation_generation: generation } = result;
    if (result.can_create_owner !== false || !["unknown", "pending", "bound"].includes(state?.status)
      || (generation !== undefined && (state.status !== "unknown" || !positive(generation)))
      || (state.status === "pending" && (typeof state.client_operation_id !== "string" || !state.client_operation_id))
      || (state.status === "bound" && (typeof state.agent_id !== "string" || !state.agent_id
        || !/^blake3:[a-f0-9]{64}$/.test(state.owner_key_digest) || !positive(state.owner_generation)
        || !decimal(state.control_generation)))) fail("participant_response_unknown");
    const { participant_control: control, participant_formal_publication: publication } = result;
    if (state.status !== "bound" || control === undefined) {
      if (control !== undefined || (state.status === "bound" && state.control_generation !== "0")) fail("participant_response_unknown");
      return { state, generation };
    }
    // The launcher compares two independently qualified projections. Even
    // an expended or revoked grant must retain the nonzero generation.
    const id = v => typeof v === "string" && !!v && v.trim() === v && v.length <= 256 && !/[\u0000-\u001f\u007f-\u009f]/.test(v);
    if (discovery.phase_capabilities.formal_participant_lookup !== true
      || !isParticipantFormalAnchor(publication?.anchor) || !hex32(publication.checkpoint_digest)
      || !hex32(publication.authority_context) || control?.generation !== state.control_generation
      || !decimal(control.logical_tick)
      || result.next_action !== (state.control_generation === "0" ? "verify_original_owner" : "verify_control_device"))
      fail("participant_response_unknown");
    const current = control.current;
    if (current !== null && (state.control_generation === "0" || !hex32(current?.device_fingerprint) || current.device_fingerprint === "0".repeat(64)
      || !positive(current.remaining_batches) || !id(current.task_id) || !id(current.grant_id)
      || !decimal(current.valid_until_tick) || BigInt(current.valid_until_tick) < BigInt(control.logical_tick)))
      fail("participant_response_unknown");
    handover.check({ state, control, publication });
    return { state, control, publication, ...(discovery.phase_capabilities.formal_device_control === true
      && discovery.phase_capabilities.formal_handover === true ? { deviceControl: true } : {}) };
  }
  function check(row) {
    if (row === undefined) return;
    if (row?.schema !== 1 || row.scopeKey !== scopeKey || !hex32(row.operation) || !positive(row.generation)
      || !["prepared", "reserved", "cancelling", "cancelled", "completing"].includes(row.phase)
      || (row.phase !== "cancelled" && !hex32(row.applicant?.publicKeyHex))
      || (row.phase === "completing" && (!hex32(row.owner) || typeof row.originalRequired !== "boolean"))) fail("participant_storage_corrupt");
    return row;
  }
  async function persist(original, value) {
    active();
    await storage.update(key, stored => {
      active();
      const current = check(stored);
      if (current?.operation !== original?.operation || current?.phase !== original?.phase
        || current?.generation !== original?.generation || current?.applicant?.publicKeyHex !== original?.applicant?.publicKeyHex) {
        fail("participant_original_conflict");
      }
      return value;
    });
    active();
    const row = check(await storage.get(key));
    if (!row || row.operation !== value.operation || row.phase !== value.phase || row.generation !== value.generation
      || row.applicant?.publicKeyHex !== value.applicant?.publicKeyHex || row.owner !== value.owner || row.originalRequired !== value.originalRequired) fail("participant_storage_failed");
    return row;
  }
  async function proof(row, action) {
    const signer = await validateBrowserSigningKey(row.applicant, scopeKey, "participant-applicant", cryptoImpl);
    const bytes = new TextEncoder().encode(JSON.stringify(["oasis7.first-owner.v1", action, ...fields,
      row.operation, row.generation, signer.publicKeyHex, action === "complete" ? row.owner : ""]));
    return { action, operation_id: row.operation, generation: row.generation, applicant_public_key: signer.publicKeyHex,
      signature_hex: hex(await signer.sign(Uint8Array.from(bytes))) };
  }
  async function transition(row, action) {
    const result = await call("/participant/reservation", await proof(row, action), "participant_reservation");
    const cancel = action === "cancel";
    if (result.operation_id !== row.operation || !positive(result.generation)
      || result.generation !== (cancel ? next(row.generation) : row.generation)
      || result.status !== (cancel ? "cancelled" : "reserved") || result.can_create_owner !== !cancel) fail("participant_response_unknown");
  }
  // Web Locks serialize the entire local decision. The issuer's transaction
  // serializes distinct browsers, delayed packets, and lost responses.
  async function locked(consent, action) {
    if (consent !== true) fail("participant_consent_required");
    if (typeof locks?.request !== "function") fail("participant_locks_unavailable");
    return locks.request("oasis7:" + key, { mode: "exclusive" }, async () => {
      const binding = await read();
      const row = binding.state.status === "bound" ? undefined : check(await storage.get(key));
      active();
      return action(binding, row);
    });
  }
  async function acquire({ state, generation }, row) {
    let action;
    if (state.status === "pending") {
      if (!row || row.operation !== state.client_operation_id) fail("participant_original_missing");
      if (row.phase === "completing") return row;
      if (!["prepared", "reserved"].includes(row.phase)) fail("participant_original_conflict");
      action = "resume";
    } else {
      if (state.status !== "unknown" || !generation) fail("participant_binding_unverified");
      // Another device can win and cancel multiple times before this tab
      // returns. Only a newer open generation retires a losing preparation.
      if (!row || (["prepared", "cancelled"].includes(row.phase) && BigInt(generation) > BigInt(row.generation))) {
        const applicant = await createBrowserSigningKey(scopeKey, cryptoImpl);
        const operation = hex(cryptoImpl.getRandomValues(new Uint8Array(32)));
        row = await persist(row, { schema: 1, scopeKey, operation, generation, applicant, phase: "prepared" });
      }
      if (row.phase !== "prepared" || row.generation !== generation) fail("participant_original_conflict");
      action = "reserve";
    }
    await transition(row, action);
    return persist(row, { ...row, phase: "reserved" });
  }
  async function cancel({ state, generation }, row) {
    if (!row || !["prepared", "reserved", "cancelling"].includes(row.phase)) fail("participant_original_missing");
    if (state.status === "pending" && state.client_operation_id === row.operation) {
      row = await persist(row, { ...row, phase: "cancelling" });
      await transition(row, "cancel");
    } else if (row.phase !== "cancelling" || state.status !== "unknown" || !generation || BigInt(generation) <= BigInt(row.generation)) {
      fail("participant_original_conflict");
    }
    // An advanced generation recovers a lost cancellation receipt. Retain the
    // fence, discard the applicant, and require fresh consent before reserve.
    await persist(row, { schema: 1, scopeKey, operation: row.operation, generation: row.generation, phase: "cancelled" });
    return { status: "cancelled" };
  }
  async function open(binding, row) {
    let ownerSigner, firstOwner;
    if (binding.state.status === "bound") {
      // A transferred binding cannot be reopened through the Owner-only
      // API, including callers that skip the map admission component.
      if (binding.state.control_generation !== "0") fail("control_elsewhere");
      // Only the original key can recover. The issuer checks its digest and
      // the participant codec verifies the signed world result.
      ownerSigner = await owners.getExisting(scope);
    } else {
      row = await acquire(binding, row);
      active();
      if (row.phase === "completing") {
        ownerSigner = await owners.getExisting(scope);
        if (ownerSigner.publicKeyHex !== row.owner) fail("participant_owner_mismatch");
      } else {
        ownerSigner = await owners.getOrCreate(scope);
        row = await persist(row, { ...row, phase: "completing", owner: ownerSigner.publicKeyHex, originalRequired: false });
      }
      async function original() {
        active();
        const current = check(await storage.get(key));
        if (current?.phase !== "completing" || current.operation !== row.operation || current.owner !== row.owner
          || current.generation !== row.generation || current.applicant.publicKeyHex !== row.applicant.publicKeyHex) fail("participant_original_conflict");
        return current;
      }
      firstOwner = { operation: row.operation,
        async checkCreation() {
          if ((await original()).originalRequired) fail("participant_original_missing");
        },
        async authorization(owner) {
          const current = await original();
          if (owner.request.client_operation_id !== row.operation || owner.request.owner_public_key !== row.owner) fail("participant_original_conflict");
          // ensureOwner persisted the original. A partial database loss
          // hereafter cannot turn a possible submission into a new send.
          if (!current.originalRequired) await persist(current, { ...current, originalRequired: true });
          const reservation = await proof(current, "complete");
          active();
          return { owner, reservation };
        },
      };
    }
    active();
    const participant = createBrowserParticipantEntry({ config, accountId, codec, storage, ownerSigner, firstOwner, locks,
      agentId: binding.state.status === "bound" ? binding.state.agent_id : undefined,
      recoveryOnly: binding.state.status === "bound", signal, cryptoImpl, fetchImpl, isCurrent: () => { active(); return true; } });
    return { participant, ownerSigner, operation: firstOwner?.operation };
  }
  const handover = createParticipantHandover({ codec, fields, scopeKey, storage, cryptoImpl, active,
    getOwner: () => owners.getExisting(scope), issuer: config.participantIssuerPublicKey,
    send: async body => (await call("/participant/device-control", body, "participant_device")).result,
    installed: options.deviceInstalled });
  return {
    // Never infer consent from login or first binding. Only a new explicit
    // confirmation, with a re-read under the account lock, creates a proof.
    // The formal writer and fresh admission are independent prerequisites.
    deviceAction: (consent, action) => locked(consent, b => handover.action(b, action)),
    prepareControlDevice: consent => locked(consent, b => handover.target(b)),
    previewControl: (consent, choice) => locked(consent, b => handover.preview(b, choice)),
    confirmControl: (consent, view) => locked(consent, b => handover.confirm(b, view)),
    matchesControlDevice: seen => handover.matches(seen),
    async read() {
      const binding = await read();
      if (binding.state.status === "bound") return binding;
      const row = check(await storage.get(key));
      active();
      if (row && row.phase !== "cancelled") binding.local = { operation: row.operation, phase: row.phase };
      return binding;
    },
    reserve: consent => locked(consent, async (binding, row) => {
      const saved = await acquire(binding, row);
      return { status: saved.phase, operation: saved.operation };
    }),
    // Bind confirmation to the operation shown by the caller. A delayed
    // cancel or continuation must not act on a replacement reservation.
    cancel: (consent, operation) => locked(consent, (binding, row) => {
      if (!hex32(operation) || row?.operation !== operation) fail("participant_original_conflict");
      return cancel(binding, row);
    }),
    resume: (consent, operation) => locked(consent, (binding, row) => {
      if (!hex32(operation) || row?.operation !== operation || binding.state.status !== "pending"
        || binding.state.client_operation_id !== operation) fail("participant_original_conflict");
      return open(binding, row);
    }),
    // The map gate never converts a stale read (including a cancelled
    // reservation) into consent for a different applicant or operation.
    openObserved: (consent, seen) => locked(consent, (binding, row) => {
      const { state, generation } = binding;
      if (!seen?.state || state.status !== seen.state.status || generation !== seen.generation)
        fail("participant_original_conflict");
      if (state.status === "bound") {
        for (const name of ["agent_id", "owner_key_digest", "owner_generation", "control_generation"]) {
          if (state[name] !== seen.state[name]) fail("participant_original_conflict");
        }
      } else {
        const local = row?.phase === "cancelled" ? undefined : row;
        if (local?.operation !== seen.local?.operation || local?.phase !== seen.local?.phase ||
          (state.status === "pending" && state.client_operation_id !== seen.state.client_operation_id))
          fail("participant_original_conflict");
      }
      return open(binding, row);
    }),
    open: consent => locked(consent, open),
    close() { if (!options.storage) storage.close(); },
  };
}
