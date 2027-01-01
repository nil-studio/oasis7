import { browserGameDiagnostic, gatewayFailureDiagnostic } from "./browser_game_diagnostics.js";
import { createBrowserGameDatabase, browserIdentityScope } from "./browser_game_identity.js";
import { deliveryPhases, operationObservation, terminalDisposition } from "./browser_operation_lifecycle.js";
import { readBoundedUtf8Stream } from "./runtime_primitives/bounded_stream_primitive.js";

export class BrowserParticipantError extends Error {
  constructor(code, diagnostic) { const safe = browserGameDiagnostic({ code, diagnostic }, "participant"); super(code); this.name = "BrowserParticipantError"; this.code = code; this.diagnostic = safe; }
}
const fail = (code, diagnostic) => { throw new BrowserParticipantError(code, diagnostic); };
const json = JSON.stringify;
const clone = (value) => JSON.parse(json(value));
const hex = (bytes) => Array.from(bytes, (value) => value.toString(16).padStart(2, "0")).join("");
const DOMAIN = "game_participant_register_v1";
const FORMAL_LOOKUP = "/v1/world/formal-participant-lookup";
const OWNER_VIEW = "/v1/world/participant-owner-view";
const VIEW = "/v1/world/view-json";
const routes = new Set(["/participant/device-control", "/participant/binding", "/participant/reservation", "/participant/authorize", "/participant/submit", "/participant/lookup",
  "/participant/owner-view", "/entry-owner/control", "/entry-executor/control"]);

function boundedText(response, maximum) {
  return readBoundedUtf8Stream(response?.body, {
    maxBytes: maximum,
    createInvalidStreamError: () => new BrowserParticipantError("participant_response_invalid"),
    createLimitError: () => new BrowserParticipantError("participant_response_limit"),
  });
}

// Responses remain raw JSON until Rust has verified their signed numeric values.
function participantRequest({ config, fetchImpl = globalThis.fetch, signal }) {
  if (config?.endpoint !== "/api/public/hosted-account/v2") fail("participant_configuration_invalid");
  return async function request(path, options = {}, deadline = Date.now() + 30000, callSignal) {
    const stage = ({ "/entry/discovery": "participant_discovery", "/session": "participant_session", "/participant/binding": "participant_binding", "/participant/reservation": "participant_reservation", "/participant/authorize": "participant_authorize", "/participant/owner-view": "participant_owner_view", "/participant/submit": "participant_submit", "/participant/lookup": "participant_lookup", "/entry-owner/control": "owner_control", "/entry-executor/control": "executor_control" })[path];
    const signals = [signal, callSignal].filter(Boolean);
    if (signals.some((item) => item.aborted)) fail("participant_stopped");
    if (Date.now() >= deadline) fail("participant_request_timeout");
    const controller = new AbortController();
    let timer; const removers = [];
    const stopped = () => { if (signals.some((item) => item.aborted) || controller.signal.aborted) fail("participant_stopped"); };
    try {
      const maximum = path === "/entry-executor/control" ? 4 * 1024 * 1024 : 65536;
      if (options.body !== undefined && (typeof options.body !== "string"
        || new TextEncoder().encode(options.body).byteLength > maximum)) fail("participant_request_limit");
      const cancelled = new Promise((_resolve, reject) => {
        timer = setTimeout(() => { controller.abort(); reject(new BrowserParticipantError("participant_request_timeout")); }, Math.max(0, deadline - Date.now()));
        for (const parent of signals) {
          const abort = () => { controller.abort(); reject(new BrowserParticipantError("participant_stopped")); };
          parent.addEventListener("abort", abort, { once: true });
          removers.push(() => parent.removeEventListener("abort", abort));
          if (parent.aborted) abort();
        }
      });
      const operation = (async () => {
        stopped();
        const { beforeSend, ...fetchOptions } = options;
        if (beforeSend) { await beforeSend(); stopped(); }
        if (Date.now() >= deadline) fail("participant_request_timeout");
        let response;
        try { response = await fetchImpl(`${config.endpoint}${path}`, { credentials: "same-origin", mode: "same-origin",
          cache: "no-store", redirect: "error", referrerPolicy: "no-referrer", ...fetchOptions, signal: controller.signal }); }
        catch { stopped(); fail("participant_network_failed", { stage }); }
        stopped();
        if (!response.ok) {
          let value;
          try { value = JSON.parse(await boundedText(response, 4096)); } catch { /* Only status survives malformed or oversized errors. */ }
          stopped(); fail("participant_request_failed", gatewayFailureDiagnostic(value, response.status, stage));
        }
        const parsedBody = options.body !== undefined ? (() => { try { return JSON.parse(options.body); } catch { return null; } })() : null;
        const responseLimit = path === "/entry-owner/control" && ["formal_goal_snapshot", "formal_context_prepare", "formal_context_lookup", "formal_task_read"].includes(parsedBody?.operation?.kind)
          ? 4 * 1024 * 1024
          : path === "/participant/owner-view" && parsedBody?.response_profile === "owner_industry_v1"
            ? 262144 : maximum;
        const declared = response.headers?.get?.("content-length");
        if (declared !== null && declared !== undefined && (!/^[0-9]+$/.test(declared) || Number(declared) > responseLimit)) fail("participant_response_limit");
        const raw = await boundedText(response, responseLimit);
        stopped();
        const status = JSON.parse(raw);
        if (status.api_version !== 2 || status.ok !== true) fail("participant_request_failed", gatewayFailureDiagnostic(status, response.status, stage));
        return raw;
      })();
      return await Promise.race([operation, cancelled]);
    } catch (error) { if (error instanceof BrowserParticipantError) { if (error.diagnostic.stage === "participant") error.diagnostic = browserGameDiagnostic({ code: error.code, diagnostic: { ...error.diagnostic, stage } }); throw error; } fail("participant_response_unknown", { stage }); }
    finally { clearTimeout(timer); for (const remove of removers) remove(); }
  };
}

// Only read public discovery before enrollment. Existing players, recovery
// requests and sign-in must remain independent of new-player availability.
export async function canStartHostedMap(config, signal) {
  const request = participantRequest({ config, signal });
  const info = await discoverBrowserParticipant({ discover: () => request("/entry/discovery") }, config);
  const policy = info.participant_policy;
  const phases = info.phase_capabilities;
  const matches = (actual, expected) => Object.entries(expected).every(([key, value]) => actual?.[key] === value);
  return policy.authority_source === "governed" && policy.available === true
    && matches(policy, config.world) && matches(policy.policy, config.world)
    && matches(policy.policy.identity_namespace, config.identity)
    && policy.policy.enabled === true && policy.policy.registry_complete === true
    && ["formal_participant_lookup", "formal_owner_view", "formal_owner_lookup", "formal_device_control",
      "formal_first_factory", "formal_handover", "formal_task_create", "formal_goal_publish", "complete_cold_entry",
      "participant_registration"].every(name => phases[name] === true);
}

export function createBrowserParticipantGateway({ config, accountId, fetchImpl, signal } = {}) {
  if (typeof accountId !== "string" || !accountId) fail("participant_configuration_invalid");
  const request = participantRequest({ config, fetchImpl, signal });
  return {
    discover: () => request("/entry/discovery"),
    async gatewayCall(path, body, { rawBody, beforeSend, signal: callSignal } = {}) {
      const deadline = Date.now() + 30000;
      if (!routes.has(path)) fail("participant_route_forbidden");
      if (signal?.aborted || callSignal?.aborted) fail("participant_stopped");
      if (beforeSend !== undefined && typeof beforeSend !== "function") fail("participant_request_invalid");
      let encodedBody;
      try { encodedBody = rawBody ?? json(body); } catch { fail("participant_request_invalid"); }
      if (typeof encodedBody !== "string") fail("participant_request_invalid");
      const maximum = path === "/entry-executor/control" ? 4 * 1024 * 1024 : 65536;
      if (new TextEncoder().encode(encodedBody).byteLength > maximum) fail("participant_request_limit");
      if (rawBody !== undefined && typeof rawBody !== "string") fail("participant_request_invalid");
      let beforeSendRan = false;
      const runBeforeSend = beforeSend
        ? async () => {
          if (!beforeSendRan) {
            beforeSendRan = true;
            await beforeSend();
          }
        }
        : undefined;
      for (let attempt = 0; attempt < 2; attempt += 1) {
        const session = JSON.parse(await request("/session", {}, deadline, callSignal));
        if (session.account?.account_id !== accountId || session.authentication?.state !== "authenticated"
          || !/^[0-9a-fA-F]{64}$/.test(session.csrf_token ?? "")) fail("participant_account_changed");
        try {
          return await request(path, { method: "POST", headers: { "Content-Type": "application/json", "X-Oasis7-CSRF": session.csrf_token },
            body: encodedBody, beforeSend: runBeforeSend }, deadline, callSignal);
        } catch (error) {
          if (attempt === 0 && error?.code === "participant_request_failed"
            && error.diagnostic?.httpStatus === 403 && error.diagnostic?.serverCode === "csrf_failed") {
            continue;
          }
          throw error;
        }
      }
      fail("participant_request_failed", { stage: "participant_session", httpStatus: 403, serverCode: "csrf_failed" });
    },
  };
}

export async function discoverBrowserParticipant(transport, config) {
  const namespace = config.identity;
  const discovery = JSON.parse(await transport.discover());
  if (discovery.schema_revision !== 1 || discovery.world?.world_id !== config.world.world_id
    || discovery.world?.genesis_digest !== config.world.genesis_digest
    || discovery.world_service_public_key !== config.servicePublicKey
    || discovery.identity?.service_id !== namespace.service_id || discovery.identity?.environment_id !== namespace.environment_id
    || discovery.identity?.instance_epoch !== namespace.instance_epoch
    || discovery.participant_policy?.policy?.issuer_public_key !== config.participantIssuerPublicKey
    || discovery.phase_capabilities?.participant_recovery !== true
    || (discovery.phase_capabilities.formal_participant_lookup === true) !== (discovery.phase_capabilities.formal_owner_view === true)) fail("participant_discovery_mismatch");
  return discovery;
}

const hash32 = value => typeof value === "string" && /^[0-9a-f]{64}$/.test(value);
export function isParticipantFormalAnchor(anchor) {
  return Number.isSafeInteger(anchor?.position) && anchor.position > 0
    && hash32(anchor.record_id) && hash32(anchor.active_authority_id);
}

export function createBrowserParticipantEntry({ config, codec, ownerSigner, accountId, agentId, firstOwner, recoveryOnly = false,
  indexedDB, storage, locks = globalThis.navigator?.locks, fetchImpl = globalThis.fetch,
  cryptoImpl = globalThis.crypto, signal, isCurrent = () => true } = {}) {
  const namespace = config?.identity;
  if (!config?.world?.world_id || !config?.world?.genesis_digest
    || !/^[0-9a-f]{64}$/.test(config?.servicePublicKey ?? "")
    || !namespace?.service_id || !namespace?.environment_id || !/^[0-9]+$/.test(namespace?.instance_epoch ?? "")
    || !/^[0-9a-f]{64}$/.test(config?.participantIssuerPublicKey ?? "")
    || !/^[0-9a-f]{64}$/.test(ownerSigner?.publicKeyHex ?? "") || typeof ownerSigner?.sign !== "function"
    || typeof codec?.verifyGatewayResponse !== "function") fail("participant_configuration_invalid");
  const scopeKey = browserIdentityScope({ worldId: config.world.world_id, genesisDigest: config.world.genesis_digest, accountId, agentId: "participant-account" });
  const key = `participant:${scopeKey}:${ownerSigner.publicKeyHex}`;
  let canonicalAgentId = agentId;
  const active = () => { if (signal?.aborted || !isCurrent()) fail("participant_stopped"); };
  const database = storage ?? createBrowserGameDatabase(indexedDB);
  const transport = createBrowserParticipantGateway({ config, accountId, fetchImpl, signal });
  const decoded = (value) => typeof value === "string" ? JSON.parse(value) : value;
  function build(kind, value) {
    try { return codec.build(kind, json(value)); } catch { fail("participant_proof_invalid"); }
  }
  function field(raw, path) { return build("field", { json: raw, path }); }
  function validate(kind, request, raw) {
    try { return codec.validate(kind, typeof request === "string" ? request : json(request), raw); }
    catch { fail("participant_proof_invalid"); }
  }
  function check(record) {
    if (record === undefined) return null;
    if (![1, 2].includes(record?.schema) || record.scopeKey !== scopeKey || record.ownerPublicKey !== ownerSigner.publicKeyHex
      || !record.owner || typeof record.sent !== "boolean") fail("participant_storage_corrupt");
    if (record.schema === 2 && record.registrationSendState !== undefined) {
      if (!record.registrationRaw || !["not_sent", "may_have_sent"].includes(record.registrationSendState)
        || (record.registrationSendState === "not_sent") !== (record.sent === false)
        || (record.registrationSendState === "not_sent" && (record.receiptRaw || record.registrationTerminalReply
          || (record.registrationPhase !== undefined && record.registrationPhase !== "prepared_unsent")))) fail("participant_storage_corrupt");
    }
    const r = record.owner.request;
    if ((firstOwner && r?.client_operation_id !== firstOwner.operation) || r?.account_id !== accountId || r.owner_public_key !== ownerSigner.publicKeyHex
      || r.world_id !== config.world.world_id || r.genesis_digest !== config.world.genesis_digest
      || r.identity_namespace?.service_id !== namespace.service_id || r.identity_namespace?.environment_id !== namespace.environment_id
      || r.identity_namespace?.instance_epoch !== namespace.instance_epoch
      || record.owner.subject_public_key !== ownerSigner.publicKeyHex) fail("participant_storage_corrupt");
    if (record.registrationPhase !== undefined && !deliveryPhases.has(record.registrationPhase)) fail("participant_storage_corrupt");
    return record;
  }
  async function update(mutate, creating = false) {
    if (typeof locks?.request !== "function") fail("participant_locks_unavailable");
    try { return await locks.request(`oasis7:${key}`, { mode: "exclusive" }, async () => {
      if (creating && firstOwner) {
        // A tab can wait behind the first dispatch. Verify retention inside
        // the same Web Lock, before opening a synchronous IDB transaction.
        const original = await load();
        if (original) return original;
        await firstOwner.checkCreation();
        active();
      }
      return database.update(key, (stored) => mutate(check(stored)));
    }); }
    catch (error) { if (error instanceof BrowserParticipantError) throw error; fail("participant_storage_failed"); }
  }
  async function load() {
    try { return check(await database.get(key)); }
    catch (error) { if (error instanceof BrowserParticipantError) throw error; fail("participant_storage_failed"); }
  }
  const discover = () => discoverBrowserParticipant(transport, config);
  async function authorize(owner, discovery) {
    active();
    const body = firstOwner ? await firstOwner.authorization(owner) : owner;
    const raw = await transport.gatewayCall("/participant/authorize", body, { beforeSend: active });
    const reply = JSON.parse(raw);
    if (reply.phase !== "participant_authorized") fail("participant_authorization_failed");
    const admissionRaw = field(raw, ["admission"]);
    validate("participant_admission", { owner, namespace, issuerPublicKey: config.participantIssuerPublicKey }, admissionRaw);
    const formal = discovery.phase_capabilities.formal_participant_lookup === true;
    const anchor = reply.participant_formal_anchor;
    if (formal ? !isParticipantFormalAnchor(anchor) : anchor != null) fail("participant_discovery_mismatch");
    const publication = reply.owner_lookup_publication;
    if (discovery.phase_capabilities.formal_owner_lookup === true) {
      if (!formal || !isParticipantFormalAnchor(publication?.anchor)
        || publication.anchor.position !== anchor.position || publication.anchor.record_id !== anchor.record_id
        || publication.anchor.active_authority_id !== anchor.active_authority_id
        || !hash32(publication.checkpoint_digest) || !hash32(publication.authority_context)) fail("participant_discovery_mismatch");
    } else if (publication != null) fail("participant_discovery_mismatch");
    const formalTaskCreate = discovery.phase_capabilities.formal_task_create === true;
    const formalGoalPublish = discovery.phase_capabilities.formal_goal_publish === true;
    const phases = discovery.phase_capabilities;
    const formalIndustry = phases.formal_owner_industry === true;
    const formalSetup = formalIndustry && phases.formal_delegation === true && phases.formal_executor_bind === true;
    const formalSnapshot = formalSetup && phases.formal_goal_snapshot === true;
    const formalContextLookup = formal && !!publication && phases.formal_context_lookup === true;
    const formalContextPrepare = formalSnapshot && formalContextLookup && phases.formal_context_prepare === true;
    const formalNative = formalSetup && phases.formal_native_delegation === true;
    const formalFactory = formalNative && formalContextPrepare && phases.formal_first_factory === true;
    if ((formalTaskCreate || formalGoalPublish || formalSetup) && !publication) fail("participant_discovery_mismatch");
    return { admission: decoded(admissionRaw), anchor, publication, formalTaskCreate, formalGoalPublish, formalIndustry, formalSetup, formalSnapshot, formalContextLookup, formalContextPrepare, formalNative, formalFactory, registrationEnabled: reply.new_registration_enabled === true };
  }
  function formalReadRequired(row) {
    return row.formalRegistration || row.registrationFormalLookup || row.ownerRead?.read?.request?.formal_anchor;
  }
  async function proofs(record, authorized, includeAccess = false) {
    if (!canonicalAgentId || (recoveryOnly && agentId && canonicalAgentId !== agentId)) fail("participant_binding_required");
    const readRequest = { contract_version: 1, observation_nonce: hex(cryptoImpl.getRandomValues(new Uint8Array(32))),
      world: clone(config.world), scope_id: `agent:${canonicalAgentId}`, min_commit: null,
      fixed_commit: null, deadline_unix_ms: null };
    const anchor = authorized.anchor;
    if (!anchor && formalReadRequired(record)) {
      fail("participant_discovery_mismatch");
    }
    if (anchor) readRequest.formal_anchor = clone(anchor);
    active(); let read;
    try { read = { request: readRequest, subject_public_key: ownerSigner.publicKeyHex,
      signature_hex: hex(await ownerSigner.sign(codec.signingBytes(VIEW, json(readRequest)))) }; }
    catch { fail("participant_signing_failed"); }
    active(); const access = { owner: record.owner, admission: authorized.admission, read, response_profile: "owner_control_v1" };
    // Persist local proof material before the read. This is not a registration
    // submission or a settlement receipt; it grants no new participant binding.
    await update((current) => {
      active();
      if (!current || json(current.owner) !== json(record.owner)) fail("participant_original_conflict");
      if (!anchor && formalReadRequired(current)) fail("participant_discovery_mismatch");
      const previous = current.ownerRead?.read?.request?.formal_anchor;
      if (previous && (!isParticipantFormalAnchor(previous) || previous.position > anchor.position
        || (previous.position === anchor.position && (previous.record_id !== anchor.record_id
          || previous.active_authority_id !== anchor.active_authority_id)))) fail("participant_original_conflict");
      delete current.ownerControlRaw;
      current.admission = clone(authorized.admission); current.ownerRead = clone(access); return current;
    });
    let reply;
    try { reply = await transport.gatewayCall("/participant/owner-view", access, { beforeSend: active }); }
    catch (error) {
      if (error?.code === "participant_request_failed" && error.diagnostic?.httpStatus === 403
        && error.diagnostic?.serverCode === "participant_owner_mismatch") fail("participant_owner_mismatch", error.diagnostic);
      throw error;
    }
    let raw;
    try { raw = codec.verifyGatewayResponse(OWNER_VIEW, json(access), reply, config.servicePublicKey); }
    catch { fail("participant_binding_required"); }
    if (anchor) validate("formal_owner_control", { access, anchor }, raw);
    else validate("owner_control", access, raw);
    active();
    if (decoded(field(raw, ["view", "canonical_agent_owner", "agent_id"])) !== canonicalAgentId
      || decoded(field(raw, ["view", "canonical_agent_owner", "public_key"])) !== ownerSigner.publicKeyHex) fail("participant_binding_required");
    await update((current) => {
      active();
      if (!current || json(current.owner) !== json(record.owner)) fail("participant_original_conflict");
      if (json(current.ownerRead) !== json(access)) fail("participant_original_conflict");
      current.ownerControlRaw = raw; current.agentId = canonicalAgentId; return current;
    });
    return { owner: clone(record.owner), admission: authorized.admission, ownerControl: { rawJson: raw },
      ...(authorized.anchor ? { formalTaskCreate: authorized.formalTaskCreate, formalGoalPublish: authorized.formalGoalPublish,
        formalIndustry: authorized.formalIndustry, formalSetup: authorized.formalSetup, formalNative: authorized.formalNative, formalSnapshot: authorized.formalSnapshot,
        formalContextLookup: authorized.formalContextLookup, formalContextPrepare: authorized.formalContextPrepare, formalFactory: authorized.formalFactory } : {}),
      ...(includeAccess ? { access, ownerLookupPublication: authorized.publication } : {}) };
  }
  async function ensureOwner() {
      let record = await load();
      if (!record) {
        const operation = firstOwner?.operation ?? `browser-participant-${hex(cryptoImpl.getRandomValues(new Uint8Array(16)))}`;
        const request = { api_rev: 1, client_operation_id: operation, identity_namespace: clone(namespace), account_id: accountId,
          world_id: config.world.world_id, genesis_digest: config.world.genesis_digest, owner_public_key: ownerSigner.publicKeyHex, owner_key_version: "1" };
        let owner;
        try { owner = { request, subject_public_key: ownerSigner.publicKeyHex,
          signature_hex: hex(await ownerSigner.sign(codec.signingBytes(DOMAIN, json(request)))) }; }
        catch { fail("participant_signing_failed"); }
        active(); record = await update((current) => current ?? { schema: 1, scopeKey, ownerPublicKey: ownerSigner.publicKeyHex, owner, sent: false }, true);
      }
    if (!canonicalAgentId) {
      try { canonicalAgentId = decoded(codec.build("participant_agent_id", json(record.owner.request))); }
      catch { fail("participant_proof_invalid"); }
    }
    return record;
  }
  function verified(domain, requestRaw, responseRaw, kind, validationRequest) {
    let raw;
    try { raw = codec.verifyGatewayResponse(domain, requestRaw, responseRaw, config.servicePublicKey); }
    catch { fail("participant_response_unknown"); }
    return validate(kind, validationRequest, raw);
  }
  const isUnsent = (record) => record?.schema === 2 && record.registrationSendState === "not_sent"
    && record.sent === false && record.registrationPhase === "prepared_unsent" && !record.registrationTerminalReply;
  function registrationMaterial(record) {
    const originalRaw = record.registrationRaw;
    if (!originalRaw) fail("participant_original_missing");
    const payloadRaw = field(originalRaw, ["signed_payload"]);
    if (decoded(field(payloadRaw, ["kind"])) !== "game_participant_register") fail("participant_original_conflict");
    const correlationRaw = build("correlation", { world: config.world, payload_json: payloadRaw });
    if (field(correlationRaw, []) !== field(originalRaw, ["correlation"])) fail("participant_original_conflict");
    const keyRaw = field(correlationRaw, ["key"]);
    const lookupRaw = `{"request":{"contract_version":1,"key":${keyRaw}},"original":${payloadRaw}}`;
    return { originalRaw, correlationRaw, lookupRaw };
  }
  async function formalRequest(lookupRaw) {
    const binding = JSON.parse(await transport.gatewayCall("/participant/binding", {}));
    active();
    const { state, participant_formal_publication: publication } = binding;
    if (binding.phase !== "participant_binding" || binding.account_id !== accountId
      || binding.world?.world_id !== config.world.world_id || binding.world?.genesis_digest !== config.world.genesis_digest
      || binding.identity_namespace?.service_id !== namespace.service_id || binding.identity_namespace?.environment_id !== namespace.environment_id
      || binding.identity_namespace?.instance_epoch !== namespace.instance_epoch) fail("participant_response_unknown");
    if (["pending", "unknown"].includes(state?.status)) fail("participant_registration_pending", { stage: "participant_lookup" });
    const anchor = publication?.anchor;
    if (state?.status !== "bound" || typeof state.agent_id !== "string" || !state.agent_id || state.agent_id.length > 256
      || !isParticipantFormalAnchor(anchor) || !hash32(publication.checkpoint_digest)
      || !hash32(publication.authority_context)) fail("participant_proof_invalid");
    const request = { contract_version: 1, world: clone(config.world), scope_id: `agent:${state.agent_id}`,
      observation_nonce: hex(cryptoImpl.getRandomValues(new Uint8Array(32))), formal_anchor: anchor,
      min_commit: null, fixed_commit: null, deadline_unix_ms: null };
    let signature;
    try { signature = hex(await ownerSigner.sign(codec.signingBytes("/v1/world/view", json(request)))); }
    catch { fail("participant_signing_failed"); }
    active();
    const read = { request, subject_public_key: ownerSigner.publicKeyHex, signature_hex: signature };
    return `{"schema_version":1,"publication":${json(publication)},"lookup":${lookupRaw},"read":${json(read)}}`;
  }
  function checkedLookup({ lookupRaw, correlationRaw }, response, formalRaw) {
    if (!formalRaw) return verified("/v1/world/lookup", lookupRaw, response, "lookup", correlationRaw);
    if (field(formalRaw, ["lookup"]) !== field(lookupRaw, [])) fail("participant_original_conflict");
    const raw = verified(FORMAL_LOOKUP, formalRaw, response, "lookup", correlationRaw);
    const result = decoded(raw);
    if (result.formal_profile?.name !== "controlled_single_authority" || result.formal_profile.version !== 1
      || !["committed", "rejected"].includes(result.outcome?.status)) fail("participant_proof_invalid");
    return raw;
  }
  function terminalStatus(record) {
    if (!record.registrationTerminalReply) return "unknown";
    const raw = checkedLookup(registrationMaterial(record), record.registrationTerminalReply, record.registrationFormalLookup);
    const status = decoded(field(raw, ["outcome", "status"]));
    if (!terminalDisposition(status)) fail("participant_storage_corrupt");
    return status;
  }
  async function registrationLookup(record, discovery) {
    const material = registrationMaterial(record);
    const { originalRaw, correlationRaw, lookupRaw } = material;
    const formal = discovery.phase_capabilities.formal_participant_lookup === true;
    if (!formal && (record.formalRegistration || record.registrationFormalLookup)) fail("participant_discovery_mismatch");
    if (!formal && record.registrationTerminalReply) {
      const raw = checkedLookup(material, record.registrationTerminalReply, record.registrationFormalLookup);
      const state = decoded(field(raw, ["outcome", "status"]));
      if (!terminalDisposition(state)) fail("participant_storage_corrupt");
      if (state !== "committed") {
        if (["rejected", "expired"].includes(state)) fail(state === "expired" ? "participant_registration_expired" : "participant_registration_rejected");
        fail("participant_storage_corrupt");
      }
      validate("participant_receipt", record.owner.request, raw);
      const receipt = decoded(field(raw, ["outcome", "receipt"]));
      if (receipt.owner_public_key !== ownerSigner.publicKeyHex || receipt.account_id !== accountId) fail("participant_owner_mismatch");
      canonicalAgentId = receipt.agent_id;
      return receipt;
    }
    const formalRaw = formal ? await formalRequest(lookupRaw) : undefined;
    let response;
    try { response = await transport.gatewayCall("/participant/lookup", null, { rawBody: formalRaw ?? lookupRaw, beforeSend: active }); }
    catch (error) {
      if (error?.code === "participant_request_failed" && error.diagnostic?.httpStatus === 403
        && error.diagnostic?.serverCode === "participant_owner_mismatch") fail("participant_owner_mismatch", error.diagnostic);
      throw error;
    }
    const candidate = checkedLookup(material, response, formalRaw);
    // Keep the first verified terminal result. A formal query may promote
    // a legacy receipt only for the exact same original and business result.
    // A late ordinary tab cannot overwrite a completed promotion.
    const winner = await update((current) => {
      active();
      if (!current || current.registrationRaw !== originalRaw) fail("participant_original_conflict");
      if (!formal && (current.formalRegistration || current.registrationFormalLookup)) fail("participant_discovery_mismatch");
      let raw = candidate;
      let save = !current.registrationTerminalReply;
      if (!save) {
        const old = checkedLookup(material, current.registrationTerminalReply, current.registrationFormalLookup);
        const status = decoded(field(old, ["outcome", "status"]));
        if (!terminalDisposition(status)) fail("participant_storage_corrupt");
        if (formal && !current.registrationFormalLookup) {
          if (status !== decoded(field(candidate, ["outcome", "status"]))
            || (status === "committed" && field(old, ["outcome", "receipt"]) !== field(candidate, ["outcome", "receipt"]))) {
            fail("participant_original_conflict");
          }
          save = true;
        } else raw = old;
      }
      const state = decoded(field(raw, ["outcome", "status"]));
      if (state === "committed") {
        validate("participant_receipt", current.owner.request, raw);
        const receipt = decoded(field(raw, ["outcome", "receipt"]));
        if (receipt.owner_public_key !== ownerSigner.publicKeyHex || receipt.account_id !== accountId) fail("participant_owner_mismatch");
        current.receiptRaw = raw;
        current.agentId = receipt.agent_id;
      }
      if (save && terminalDisposition(state)) {
        current.registrationTerminalReply = response;
        if (formal) current.registrationFormalLookup = formalRaw;
      }
      current.registrationObservation = { logicalOperation: current.owner.request.client_operation_id, originalKind: "participant_registration",
        correlation: decoded(correlationRaw), ...operationObservation({ phase: current.registrationPhase, status: state, verified: true }) };
      return current;
    });
    const state = winner.registrationTerminalReply ? terminalStatus(winner) : decoded(field(candidate, ["outcome", "status"]));
    if (state !== "committed") {
      if (["rejected", "expired"].includes(state)) fail(state === "expired" ? "participant_registration_expired" : "participant_registration_rejected");
      fail("participant_registration_pending", { outcome: state, stage: "participant_lookup" });
    }
    canonicalAgentId = winner.agentId;
    return decoded(field(winner.receiptRaw, ["outcome", "receipt"]));
  }
  async function inspect() {
    active(); const discovery = await discover(); active(); const record = await ensureOwner();
    if (record.agentId) canonicalAgentId = record.agentId;
    if (record.registrationRaw) {
      if (isUnsent(record) && recoveryOnly) fail("participant_original_conflict");
      if (isUnsent(record)) return { state: "unsent", code: "participant_original_not_sent", continuation: "participant",
        operation: { ...operationObservation({ phase: record.registrationPhase }), originalKind: "participant_registration" } };
      try { await registrationLookup(record, discovery); }
      catch (error) { if (error.code === "participant_registration_pending") return { state: "pending", code: error.code, diagnostic: error.diagnostic, operation: (await load())?.registrationObservation }; throw error; }
    }
    try {
      const result = await proofs(record, await authorize(record.owner, discovery));
      return { state: "bound", agentId: canonicalAgentId, ...result };
    } catch (error) {
      // Formal registration starts only from a verified slot reservation.
      // A failed owner read must not authorize the legacy account-entry path.
      if (recoveryOnly || discovery.phase_capabilities.formal_owner_view === true || formalReadRequired(record)) throw error;
      if (error.code === "participant_binding_required" || error.code === "participant_request_failed" || error.code === "participant_response_unknown" || error.code === "participant_network_failed") return { state: "needs_participant", code: error.code === "participant_binding_required" ? "participant_binding_unverified" : error.code, diagnostic: error.diagnostic };
      throw error;
    }
  }
  async function registerParticipant(consent, { continueOriginal = false } = {}) {
    if (consent !== true) fail("participant_consent_required");
    active(); const discovery = await discover();
    // A continuation never synthesizes a replacement owner/original after deletion.
    let record = continueOriginal ? await load() : await ensureOwner(); active();
    if (continueOriginal && !record?.registrationRaw) fail("participant_original_missing");
    if (recoveryOnly && (!record?.registrationRaw || isUnsent(record))) fail("participant_original_conflict");
    let created = false;
    if (!record.registrationRaw) {
      const authorized = await authorize(record.owner, discovery);
      const payload = { kind: "game_participant_register", payload: { owner: record.owner, admission: authorized.admission } };
      const correlationRaw = build("correlation", { world: config.world, payload });
      const raw = `{"contract_version":1,"correlation":${correlationRaw},"deadline_unix_ms":null,"signed_payload":${json(payload)}}`;
      record = await update((current) => {
        if (current.registrationRaw) return current;
        if (discovery.phase_capabilities.formal_participant_lookup === true) current.formalRegistration = true;
        created = true; current.schema = 2; current.registrationRaw = raw; current.sent = false;
        current.registrationSendState = "not_sent";
        current.registrationPhase = "prepared_unsent"; return current;
      });
    }
    registrationMaterial(record);
    if (record.formalRegistration && discovery.phase_capabilities.formal_participant_lookup !== true) fail("participant_discovery_mismatch");
    const terminal = terminalStatus(record);
    const advice = operationObservation({ phase: record.registrationPhase, status: terminal, verified: terminalDisposition(terminal),
      intent: created || continueOriginal ? "continue_authorized_entry" : "query_only", writeAllowed: isUnsent(record) });
    if (advice.nextAction === "continue_original") {
      if (!created) await authorize(record.owner, discovery);
      try {
        const originalRaw = record.registrationRaw;
        const response = await transport.gatewayCall("/participant/submit", null, { rawBody: originalRaw,
          beforeSend: async () => {
            active();
            await update((current) => {
              if (!current || current.registrationRaw !== originalRaw || !isUnsent(current)) fail("participant_original_conflict");
              current.registrationSendState = "may_have_sent"; current.sent = true;
              current.registrationPhase = "dispatch_may_have_started"; return current;
            });
            active();
          } });
        verified("/v1/world/submit", originalRaw, response, "intent", field(originalRaw, ["correlation"]));
      } catch { /* Durable phase and original are retained; recovery only queries. */ }
    }
    active(); record = await load();
    if (!record?.registrationRaw) fail("participant_original_missing");
    if (isUnsent(record)) fail("participant_original_not_sent");
    await registrationLookup(record, discovery); active();
    return proofs(await load(), await authorize(record.owner, discovery));
  }
  return {
    discover, inspect,
    registerParticipant,
    continueOriginal: (consent) => registerParticipant(consent, { continueOriginal: true }),
    gatewayCall: transport.gatewayCall,
    async prepare({ existingOnly = true, consent } = {}) {
      // The existing-only Game Client consumer cannot create a participant.
      // Account entry explicitly opts into canonical registration and consent.
      if (!existingOnly) return registerParticipant(consent);
      const discovery = await discover();
      const record = await ensureOwner();
      const authorized = await authorize(record.owner, discovery);
      return proofs(record, authorized);
    },
    async getParticipantProofs() {
      const discovery = await discover(); const record = await load();
      if (record?.agentId) canonicalAgentId = record.agentId;
      if (!record?.owner) fail("participant_prepare_required");
      return proofs(record, await authorize(record.owner, discovery), true);
    },
  };
}
