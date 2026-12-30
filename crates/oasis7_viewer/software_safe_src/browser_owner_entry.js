import { atBrowserGameStage } from "./browser_game_diagnostics.js";
import { createBrowserParticipantEntry, BrowserParticipantError } from "./browser_participant_entry.js";
import { createBrowserGameDatabase } from "./browser_game_identity.js";
import { deliveryPhases, operationObservation, terminalDisposition } from "./browser_operation_lifecycle.js";
const fail = (code, diagnostic) => { throw new BrowserParticipantError(code, diagnostic); };
const hex = (bytes) => Array.from(bytes, (value) => value.toString(16).padStart(2, "0")).join("");
const FORMAL_LOOKUP = "/v1/world/formal-owner-lookup";
const SUBMIT = "/v1/world/submit", LOOKUP = "/v1/world/lookup", GOAL = "/v1/world/private-goal/prepare";

export const goalContentBytes = goal => new TextEncoder().encode(JSON.stringify({ goal_text: goal.trim(), soft_constraints: [] })).byteLength;

// Explicit account entry is separate from credentials and executor activation.
export function createBrowserOwnerEntry({ config, codec, accountId, ownerSigner, indexedDB, storage,
 locks = globalThis.navigator?.locks, fetchImpl = globalThis.fetch, cryptoImpl = globalThis.crypto,
 signal, isCurrent = () => true } = {}) {
 let disposed = false;
 const participant = createBrowserParticipantEntry({ config, codec, accountId, ownerSigner, indexedDB, storage, locks, fetchImpl, cryptoImpl, signal, isCurrent: () => !disposed && isCurrent() });
 const database = storage ?? createBrowserGameDatabase(indexedDB);
 const key = `owner-entry:${JSON.stringify([config.world, accountId, ownerSigner.publicKeyHex])}`;
 const active = () => { if (disposed || signal?.aborted || !isCurrent()) fail("participant_stopped"); };
 const build = (kind, input) => { try { return codec.build(kind, typeof input === "string" ? input : JSON.stringify(input)); } catch { fail("owner_proof_invalid", { stage: ({ task_create: "owner_task_build", goal_prepare: "owner_goal_build", goal_publish: "owner_goal_build" })[kind] || "owner_proof_build" }); } };
 const field = (raw, path) => build("field", { json: raw, path });
 const decoded = JSON.parse;
 const freshId = (name) => `browser-${name}-${hex(cryptoImpl.getRandomValues(new Uint8Array(16)))}`;
 function check(record) {
  if (record === undefined) return { schema: 2, key };
  if (![1, 2].includes(record?.schema) || record.key !== key || JSON.stringify(record).length > 262144) fail("owner_storage_corrupt");
  for (const slot of ["taskRaw", "publishRaw", "goalPrepareRaw"]) {
   if (record[`${slot}Phase`] !== undefined && !deliveryPhases.has(record[`${slot}Phase`])) fail("owner_storage_corrupt");
  }
  for (const slot of ["taskRaw", "publishRaw"]) {
   const formal = record[`${slot}FormalLookup`];
   if (formal !== undefined && (typeof formal !== "string" || !formal || !record[slot] || !record[`${slot}TerminalReply`])) fail("owner_storage_corrupt");
   if (record.schema !== 2) continue;
   const phase = record[`${slot}SendState`];
   if (phase !== undefined && (!record[slot] || !["not_sent", "may_have_sent"].includes(phase)
    || (phase === "not_sent" && (record[`${slot}Receipt`] || record[`${slot}TerminalReply`]
      || (record[`${slot}Phase`] !== undefined && record[`${slot}Phase`] !== "prepared_unsent"))))) fail("owner_storage_corrupt");
  }
  if (record.formalTask !== undefined && (record.formalTask !== true || record.schema !== 2 || !record.taskRaw
    || record.taskRawReceipt || (record.taskRawTerminalReply && !record.taskRawFormalLookup))) fail("owner_storage_corrupt");
  if (record.formalGoal !== undefined && (record.formalGoal !== true || record.schema !== 2 || (record.publishRaw && !record.goalReceiptRaw)
    || !record.goalPrepareRaw || !record.goalPrepareScope || record.publishRawReceipt
    || (record.publishRawTerminalReply && !record.publishRawFormalLookup))) fail("owner_storage_corrupt");
  return record;
 }
 async function load() { try { return check(await database.get(key)); } catch (error) { if (error instanceof BrowserParticipantError) throw error; fail("owner_storage_failed"); } }
 async function update(mutate) {
  if (!locks?.request) fail("participant_locks_unavailable");
  try { return await locks.request(`oasis7:${key}`, { mode: "exclusive" }, () => database.update(key, (record) => check(mutate(check(record))))); }
  catch (error) { if (error instanceof BrowserParticipantError) throw error; fail("owner_storage_failed"); }
 }
 async function signed(domain, requestRaw) {
  active(); let signature;
  try { signature = hex(await ownerSigner.sign(codec.signingBytes(domain, requestRaw))); }
  catch { fail("participant_signing_failed"); }
  active(); return `{"request":${requestRaw},"subject_public_key":${JSON.stringify(ownerSigner.publicKeyHex)},"signature_hex":${JSON.stringify(signature)}}`;
 }
 async function access(lookup, creating, writingGoal) {
  active(); const proofs = await participant.getParticipantProofs(); active();
  // Formal creation and ordinary submission must never fall back to each other.
  const read = proofs.access.read.request;
  if (read.formal_anchor) {
   const publication = proofs.ownerLookupPublication;
   if (writingGoal) {
    if (!proofs.formalGoalPublish || !publication) fail("game_protocol_unavailable");
    return { raw: JSON.stringify(proofs.access), controlRaw: proofs.ownerControl.rawJson };
   }
   if (creating && publication && proofs.formalTaskCreate) {
    if (field(proofs.ownerControl.rawJson, ["view", "game_task_control"]) !== "null") fail("owner_original_scope_changed");
    return { raw: JSON.stringify(proofs.access), controlRaw: proofs.ownerControl.rawJson };
   }
   if (!lookup || !publication) fail("game_protocol_unavailable", { stage: "owner_control" });
   const historyRead = await signed("/v1/world/view", JSON.stringify(read));
   const formal = `{"schema_version":1,"publication":${JSON.stringify(publication)},"lookup":${lookup},"read":${historyRead}}`;
   return { raw: JSON.stringify(proofs.access), formal };
  }
  if (creating || writingGoal) fail("participant_discovery_mismatch");
  return { raw: JSON.stringify(proofs.access), controlRaw: proofs.ownerControl.rawJson };
 }
 const ownerCall = (kind, requestRaw, mutation = false, beforeDispatch) => atBrowserGameStage(kind === "prepare_goal" || kind === "formal_goal_prepare" ? "owner_goal_prepare" : "owner_control", () => callOwner(kind, requestRaw, mutation, beforeDispatch));
 async function callOwner(kind, requestRaw, mutation = false, beforeDispatch) {
  const accessView = await access(kind === "lookup" ? requestRaw : null, kind === "formal_task_create",
    kind === "formal_goal_prepare" || kind === "formal_goal_publish"); active();
  const accessRaw = accessView.raw;
  if (accessView.formal) { kind = "formal_lookup"; requestRaw = accessView.formal; }
  const rawBody = `{"access":${accessRaw},"operation":{"kind":${JSON.stringify(kind)},"request":${requestRaw}}}`;
  const reply = await participant.gatewayCall("/entry-owner/control", null, { rawBody, signal, beforeSend: mutation ? async () => { active(); await beforeDispatch?.(accessView.controlRaw); active(); } : active });
  return mutation ? reply : { reply, formal: accessView.formal };
 }
 function verify(domain, requestRaw, reply, kind, validationRequest = requestRaw) {
  try { const raw = codec.verifyGatewayResponse(domain, requestRaw, reply, config.servicePublicKey); return codec.validate(kind, validationRequest, raw); }
  catch { fail("owner_response_unknown", { stage: kind === "goal_prepared" ? "owner_goal_prepare" : "owner_response_verify" }); }
 }
 function lookupMaterial(originalRaw, slot) {
  if (decoded(field(originalRaw, ["signed_payload", "kind"])) !== ({ taskRaw: "game_task_create", publishRaw: "game_goal_publish" })[slot]) fail("owner_original_conflict");
  const payload = field(originalRaw, ["signed_payload"]), correlation = field(originalRaw, ["correlation"]);
  const expected = build("correlation", { world: config.world, payload_json: payload });
  if (field(expected, []) !== field(correlation, [])) fail("owner_original_conflict");
  const request = `{"request":{"contract_version":1,"key":${field(correlation, ["key"])}},"original":${payload}}`;
  return { request, correlation };
 }
 function checkedLookup({ request, correlation }, reply, formal) {
  if (!formal) return verify(LOOKUP, request, reply, "lookup", correlation);
  if (field(formal, ["lookup"]) !== field(request, [])) fail("owner_original_conflict");
  const raw = verify(FORMAL_LOOKUP, formal, reply, "lookup", correlation);
  const result = decoded(raw);
  if (result.formal_profile?.name !== "controlled_single_authority" || result.formal_profile.version !== 1
    || result.execution_evidence_scope != null || result.terminal_recovery_authority != null
    || !["committed", "rejected"].includes(result.outcome?.status)) fail("owner_response_unknown");
  return raw;
 }
 function terminalStatus(slot, record) {
  if (!record[`${slot}TerminalReply`]) return "unknown";
  const raw = checkedLookup(lookupMaterial(record[slot], slot), record[`${slot}TerminalReply`], record[`${slot}FormalLookup`]);
  const status = decoded(field(raw, ["outcome", "status"]));
  if (!terminalDisposition(status)) fail("owner_storage_corrupt");
  return status;
 }
 const lookup = (originalRaw, slot) => atBrowserGameStage(slot === "taskRaw" ? "owner_task_lookup" : "owner_goal_lookup", () => lookupOriginal(originalRaw, slot));
 async function lookupOriginal(originalRaw, slot) {
  const material = lookupMaterial(originalRaw, slot);
  // The formal verifier reconstructs only the original no-deadline envelope.
  if (field(originalRaw, ["contract_version"]) !== "1" || field(originalRaw, ["deadline_unix_ms"]) !== "null") fail("owner_original_conflict");
  const terminal = `${slot}TerminalReply`, proof = `${slot}FormalLookup`;
  const cached = await load();
  active();
  if (cached[slot] === originalRaw && cached[terminal]) {
   const accessView = await access(material.request, false, false);
   active();
   const formal = Boolean(accessView.formal);
   if (!formal && (cached[proof] || (slot === "taskRaw" ? cached.formalTask : cached.formalGoal))) fail("participant_discovery_mismatch");
   if (!formal || cached[proof]) {
    const raw = checkedLookup(material, cached[terminal], cached[proof]);
    const state = decoded(field(raw, ["outcome", "status"]));
    if (!terminalDisposition(state)) fail("owner_storage_corrupt");
    if (state !== "committed") {
     if (["rejected", "expired"].includes(state)) fail(state === "expired" ? "owner_operation_expired" : "owner_operation_rejected");
     fail("owner_storage_corrupt");
    }
    return raw;
   }
  }
  const { reply, formal } = await ownerCall("lookup", material.request);
  const candidate = checkedLookup(material, reply, formal);
  const winner = await update((current) => {
   active();
   if (current[slot] !== originalRaw) fail("owner_original_conflict");
   if (!formal && (current[proof] || (slot === "taskRaw" ? current.formalTask : current.formalGoal))) fail("participant_discovery_mismatch");
   let raw = candidate;
   let save = !current[terminal];
   if (!save) {
    const old = checkedLookup(material, current[terminal], current[proof]);
    const state = decoded(field(old, ["outcome", "status"]));
    if (!terminalDisposition(state)) fail("owner_storage_corrupt");
    if (formal && !current[proof]) {
     if (state !== decoded(field(candidate, ["outcome", "status"]))
       || (state === "committed" && field(old, ["outcome", "receipt"]) !== field(candidate, ["outcome", "receipt"]))) fail("owner_original_conflict");
     save = true;
    } else raw = old;
   }
   const state = decoded(field(raw, ["outcome", "status"]));
   if (save && terminalDisposition(state)) {
    current[terminal] = reply;
    if (formal) current[proof] = formal;
   }
   current[`${slot}Observation`] = operationObservation({ phase: current[`${slot}Phase`], status: state, verified: true });
   return current;
  });
  const raw = winner[terminal] ? checkedLookup(material, winner[terminal], winner[proof]) : candidate;
  const state = decoded(field(raw, ["outcome", "status"]));
  if (state !== "committed") {
   if (["rejected", "expired"].includes(state)) fail(state === "expired" ? "owner_operation_expired" : "owner_operation_rejected");
   fail("owner_operation_pending", { outcome: state });
  }
  return raw;
 }
 function scopeStamp(slot, controlRaw) {
  const owner = ["agent_id", "player_id", "public_key", "world_id", "reorg_epoch", "canonical_authority"]
   .map((name) => field(controlRaw, ["view", "canonical_agent_owner", name]));
  return JSON.stringify([owner, field(controlRaw, ["view", "game_task_control"])]);
 }
 async function originalIntent(slot, domain, kind, requestRaw, controlRaw, formalTask = false) {
  let record = await load();
  if (record[slot]) return { raw: record[slot], fresh: false };
  const proof = await signed(domain, requestRaw), payload = `{"kind":${JSON.stringify(kind)},"payload":${proof}}`;
  const correlation = build("correlation", { world: config.world, payload_json: payload });
  const raw = `{"contract_version":1,"correlation":${correlation},"deadline_unix_ms":null,"signed_payload":${payload}}`;
  let fresh = false;
  record = await update((current) => {
   if (!current[slot]) { active(); current.schema = 2; current[slot] = raw; current[`${slot}SendState`] = "not_sent"; current[`${slot}Phase`] = "prepared_unsent"; current[`${slot}Scope`] = scopeStamp(slot, controlRaw); if (formalTask) current.formalTask = true; fresh = true; }
   return current;
  });
  if (record[slot] !== raw) fail("owner_original_conflict");
  return { raw, fresh };
 }
 async function claimDispatch(slot, original, controlRaw, replay = false) {
  active();
  await update((record) => {
   if (record.formalGoal && slot !== "taskRaw" && record.goalPrepareScope !== scopeStamp(slot, controlRaw)) fail("owner_original_scope_changed");
   if (replay) {
    const expected = build("goal_prepare", { task_json: field(controlRaw, ["view", "game_task_control"]),
     client_operation_id: decoded(field(original, ["request", "client_operation_id"])),
     client_nonce: decoded(field(original, ["request", "client_nonce"])), content: decoded(field(original, ["request", "content"])) });
    if (field(expected, []) !== field(original, ["request"])) fail("owner_original_scope_changed");
   } else if (record[`${slot}Scope`] !== scopeStamp(slot, controlRaw)) fail("owner_original_scope_changed");
   if (record[slot] !== original || record[`${slot}TerminalReply`] || (!replay && !isUnsent(record, slot))) fail("owner_original_conflict");
   if (!replay) record[`${slot}SendState`] = "may_have_sent";
   record[`${slot}Phase`] = "dispatch_may_have_started"; return record;
  });
  active();
 }
 const isUnsent = (record, slot) => record.schema === 2 && record[`${slot}SendState`] === "not_sent"
  && record[`${slot}Phase`] === "prepared_unsent" && typeof record[`${slot}Scope`] === "string" && !record[`${slot}TerminalReply`];
 const unsentStatus = (record, slot) => ({ state: "unsent", code: "owner_original_not_sent", continuation: slot,
  operation: pendingOperation(record), ...(slot === "taskRaw" && record.formalTask ? { formalTask: true } : {}),
  ...(record.goalPrepareRaw ? { goal: decoded(field(record.goalPrepareRaw, ["request", "content", "goal_text"])) } : {}) });
 async function settleIntent(slot, original, send) {
  const record = await load();
  if (typeof original !== "string" || record[slot] !== original) fail("owner_original_conflict");
  lookupMaterial(original, slot);
  const terminal = terminalStatus(slot, record);
  if ((slot === "taskRaw" ? record.formalTask : record.formalGoal) && terminal === "rejected") fail("owner_operation_rejected");
  const advice = operationObservation({ phase: record[`${slot}Phase`], status: terminal, verified: terminalDisposition(terminal),
   intent: send ? "continue_authorized_entry" : "query_only", writeAllowed: isUnsent(record, slot) });
  if (advice.nextAction === "continue_original") {
   const kind = slot === "taskRaw" && record.formalTask ? "formal_task_create"
    : slot === "publishRaw" && record.formalGoal ? "formal_goal_publish" : "submit";
   try { verify(SUBMIT, original, await ownerCall(kind, original, true,
    (controlRaw) => claimDispatch(slot, original, controlRaw)), "intent", field(original, ["correlation"])); }
   catch (error) {
    if (error.code === "owner_original_scope_changed") throw error;
    /* The exact persisted original and durable dispatch marker own uncertainty. */
   }
  }
  active(); const current = await load();
  if (current[slot] !== original) fail("owner_original_conflict");
  if (isUnsent(current, slot)) fail("owner_original_not_sent");
  // The signed terminal reply already retains its payload. Avoid keeping a
  // second full receipt copy within the unchanged bounded owner record.
  return lookup(original, slot);
 }
 async function reconcile() {
  const record = await load();
  for (const slot of ["taskRaw", "publishRaw"]) if (record[slot] && !settled(slot, record)) await settleIntent(slot, record[slot], false);
 }
 function settled(slot, record) { return !!record[`${slot}Receipt`] || terminalStatus(slot, record) === "committed"; }
 function pendingOperation(record) {
  for (const slot of ["taskRaw", "publishRaw"]) if (record[slot] && !settled(slot, record)) {
   return { cacheSlot: slot, logicalOperation: decoded(field(record[slot], ["signed_payload", "payload", "request", "client_operation_id"])), originalKind: decoded(field(record[slot], ["signed_payload", "kind"])), correlation: decoded(field(record[slot], ["correlation"])),
    ...(record[`${slot}Observation`] ?? operationObservation({ phase: record[`${slot}Phase`] })) };
  }
  return null;
 }
 async function inspect() {
  active(); const binding = await participant.inspect(); active();
  if (binding.state !== "bound") return binding;
  const local = await load();
  for (const slot of ["taskRaw", "publishRaw"]) if (local[slot] && !settled(slot, local) && isUnsent(local, slot)) {
   if (slot === "publishRaw" && local.formalGoal) {
    if (!binding.formalGoalPublish) return { state: "formal_goal_held", formalTask: true, agentId: binding.agentId };
    return { agentId: binding.agentId, ...unsentStatus(local, slot), formalTask: true, formalGoal: true };
   }
   if (slot === "taskRaw" && local.formalTask && binding.formalTaskCreate !== true) {
    return { state: "formal_task_held", formalTask: true, agentId: binding.agentId };
   }
   return { agentId: binding.agentId, ...unsentStatus(local, slot) };
  }
  try { await reconcile(); }
  catch (error) {
   if (local.formalGoal && error.code === "owner_operation_rejected") {
    return { state: "formal_goal_rejected", formalTask: true, agentId: binding.agentId, code: error.code };
   }
   if (local.formalTask && error.code === "owner_operation_rejected") {
    return { state: "formal_task_rejected", formalTask: true, agentId: binding.agentId, code: error.code };
   }
   if (!["owner_operation_pending", "owner_response_unknown"].includes(error.code) && !((local.formalTask || local.formalGoal) && lookupUnavailable(error))) throw error;
   return { state: "pending", code: error.code, diagnostic: error.diagnostic, agentId: binding.agentId,
    operation: pendingOperation(await load()), ...(local.formalTask || local.formalGoal ? { formalTask: true } : {}) };
  }
  const refreshed = await participant.getParticipantProofs(); active();
  const formal = !!refreshed.access.read.request.formal_anchor;
  if ((local.formalTask || local.formalGoal) && !formal) fail("participant_discovery_mismatch");
  // Rollback may close new admissions while retaining qualified original lookup.
  if (formal && !refreshed.formalSetup && !refreshed.formalTaskCreate && !refreshed.formalGoalPublish && !((local.formalTask || local.formalGoal) && refreshed.ownerLookupPublication)) {
   fail("game_protocol_unavailable", { stage: "owner_control" });
  }
  const controlRaw = refreshed.ownerControl.rawJson;
  const taskRaw = field(controlRaw, ["view", "game_task_control"]), task = decoded(taskRaw);
  const base = { agentId: binding.agentId, ownerControl: refreshed.ownerControl };
  if (formal) {
   if (task) {
    if (local.formalTask && task.created_operation_id !== decoded(field(local.taskRaw, ["signed_payload", "payload", "request", "client_operation_id"]))) fail("owner_original_conflict");
    const current = await load();
    const view = { ...base, formalTask: true, taskId: task.task_id,
     formalInspection: Boolean(refreshed.formalIndustry && refreshed.ownerLookupPublication && task.active_goal_reference) };
    const setup = refreshed.formalSetup && task.active_goal_reference && task.active_goal_revision !== "0"
      && (task.executor_binding || (task.task_status === "suspended" && task.executor_epoch === "0" && !task.executor_id));
    if (current.formalGoal && current.publishRaw) {
     if (!settled("publishRaw", current) || !task.active_goal_reference) return { ...view, state: "pending", code: "owner_operation_pending" };
     const signed = decoded(field(current.publishRaw, ["signed_payload", "payload", "request"]));
     if (task.task_id !== signed.task_id || task.active_goal_reference.publish_operation_id !== signed.client_operation_id
       || task.active_goal_reference.goal_ref !== signed.goal_ref || task.active_goal_revision !== signed.goal_revision) fail("owner_original_conflict");
     return { ...view, state: setup ? "formal_executor_setup" : "formal_goal_published" };
    }
    if (current.formalGoal && current.goalPrepareScope !== scopeStamp("publishRaw", controlRaw)) fail("owner_original_scope_changed");
    if (refreshed.formalGoalPublish && !current.publishRaw && (!current.goalPrepareRaw || current.formalGoal)
      && task.task_status === "suspended" && task.executor_epoch === "0" && !task.executor_id && !task.executor_binding
      && task.latest_goal_revision === "0" && task.active_goal_revision === "0" && !task.active_goal_reference) {
     return { ...view, formalGoal: true, state: "formal_goal_offer",
      ...(current.formalGoal ? { goal: decoded(field(current.goalPrepareRaw, ["request", "content", "goal_text"])) } : {}) };
    }
    if (setup) return { ...view, state: "formal_executor_setup" };
    return { ...view, state: "formal_task_readonly" };
   }
   // A committed original can precede the next owner projection. Never replace it.
   if (local.formalTask || local.formalGoal || (await load()).taskRaw) return { ...base, formalTask: true, state: "pending", code: "owner_operation_pending" };
   if (!refreshed.formalTaskCreate) fail("game_protocol_unavailable");
   return { ...base, formalTask: true, state: "formal_task_offer" };
  }
  if (!task) return { ...base, state: "needs_task" };
  const fence = decoded(build("fence", taskRaw));
  return { ...base, taskId: task.task_id, fence, state: task.active_goal_reference && task.active_goal_revision !== "0" ? "ready" : "needs_goal" };
 }
 const lookupUnavailable = error => (error.code === "participant_request_failed" && error.diagnostic?.category !== "permission")
  || ["participant_response_unknown", "participant_network_failed", "participant_request_timeout", "owner_response_unknown", "owner_operation_pending"].includes(error.code);
 async function createTask({ approved, consent } = {}) {
  if (consent !== true || !approved?.formalTask || !["formal_task_offer", "unsent"].includes(approved.state)) fail("owner_consent_required");
  if (!locks?.request) fail("participant_locks_unavailable");
  return locks.request(`oasis7:prepare:${key}`, { mode: "exclusive" }, async () => {
   active(); const status = await inspect();
   if (!status.formalTask || status.agentId !== approved.agentId) fail("owner_original_scope_changed");
   if (status.state !== approved.state) return status;
   let raw;
   if (status.state === "unsent") {
    if (status.continuation !== "taskRaw" || status.operation.logicalOperation !== approved.operation?.logicalOperation) fail("owner_original_conflict");
    raw = (await load()).taskRaw;
   } else {
    const control = status.ownerControl.rawJson;
    if (scopeStamp("taskRaw", approved.ownerControl.rawJson) !== scopeStamp("taskRaw", control)) fail("owner_original_scope_changed");
    const request = build("task_create", { owner_control_json: control, client_operation_id: freshId("task") });
    const original = await originalIntent("taskRaw", "game_task_create", "game_task_create", request, control, true);
    if (!original.fresh) fail("owner_original_conflict");
    raw = original.raw;
   }
   try {
    await settleIntent("taskRaw", raw, true);
    return await inspect();
   } catch (error) {
    const record = await load();
    // The capability may have closed after consent but before dispatch.
    if (error.code === "owner_original_not_sent" && isUnsent(record, "taskRaw")) return inspect();
    if (error.code === "owner_operation_rejected") return { state: "formal_task_rejected", formalTask: true, agentId: status.agentId, code: error.code };
    if (!lookupUnavailable(error)) throw error;
    return { formalTask: true, state: "pending", code: error.code, diagnostic: error.diagnostic, agentId: status.agentId, operation: pendingOperation(record) };
   }
  });
 }
 async function publishGoal(status, goal, formal) {
   let record = await load(), original = record.goalPrepareRaw;
   if (original && Boolean(record.formalGoal) !== formal) fail("owner_original_conflict");
   const content = { goal_text: goal.trim(), soft_constraints: [] };
   if (original && field(original, ["request", "content"]) !== JSON.stringify(content)) {
    const old = decoded(field(original, ["request", "content"]));
    if (old.goal_text !== content.goal_text || JSON.stringify(old.soft_constraints) !== "[]") fail("owner_goal_original_conflict");
   }
   if (!original) {
    const taskRaw = field(status.ownerControl.rawJson, ["view", "game_task_control"]);
    const request = build("goal_prepare", { task_json: taskRaw, client_operation_id: freshId("goal"), client_nonce: hex(cryptoImpl.getRandomValues(new Uint8Array(32))), content });
    original = await signed("game_goal_prepare_private/v1", request);
    record = await update((current) => { if (!current.goalPrepareRaw) { current.goalPrepareRaw = original; current.goalPrepareRawPhase = "prepared_unsent";
      if (formal) { current.schema = 2; current.formalGoal = true; current.goalPrepareScope = scopeStamp("publishRaw", status.ownerControl.rawJson); } } return current; });
    if (record.goalPrepareRaw !== original) fail("owner_original_conflict");
   }
   if (!record.goalReceiptRaw) {
    // Private preparation is replayed only with its identical persisted proof.
    const advice = operationObservation({ phase: record.goalPrepareRawPhase, policy: "private_preparation_replay",
     intent: "continue_authorized_entry", writeAllowed: true });
    if (advice.nextAction !== "continue_original") fail("owner_original_retained");
    const receipt = verify(GOAL, original, await ownerCall(formal ? "formal_goal_prepare" : "prepare_goal", original, true,
     (controlRaw) => claimDispatch("goalPrepareRaw", original, controlRaw, true)), "goal_prepared", original);
    record = await update((current) => { if (current.goalPrepareRaw !== original) fail("owner_original_conflict"); current.goalReceiptRaw = receipt; return current; });
   }
   const publication = build("goal_publish", { original_json: original, receipt_json: record.goalReceiptRaw, client_operation_id: freshId("publish") });
   const publish = await originalIntent("publishRaw", "game_goal_publish/v1", "game_goal_publish", publication, status.ownerControl.rawJson);
   await settleIntent("publishRaw", publish.raw, publish.fresh);
 }
 async function publishFirstGoal({ approved, goal, consent } = {}) {
  if (consent !== true || !approved?.formalGoal || !["formal_goal_offer", "unsent"].includes(approved.state)) fail("owner_consent_required");
  if (typeof goal !== "string" || !goal.trim() || goalContentBytes(goal) > 4096) fail("owner_goal_invalid");
  if (!locks?.request) fail("participant_locks_unavailable");
  return locks.request(`oasis7:prepare:${key}`, { mode: "exclusive" }, async () => {
   active(); const status = await inspect();
   if (status.state !== approved.state || !status.formalGoal) return status;
   if (status.agentId !== approved.agentId || (status.goal && goal.trim() !== status.goal)) fail("owner_original_scope_changed");
   try {
    if (status.state === "unsent") {
     if (status.continuation !== "publishRaw" || status.operation.logicalOperation !== approved.operation?.logicalOperation) fail("owner_original_conflict");
     // Re-bind the displayed private original and its validated receipt
     // to every field of the retained public request before dispatch.
     const record = await load();
     const content = decoded(field(record.goalPrepareRaw, ["request", "content"]));
     const expected = build("goal_publish", { original_json: record.goalPrepareRaw,
      receipt_json: record.goalReceiptRaw, client_operation_id: status.operation.logicalOperation });
     if (content.goal_text !== goal.trim() || JSON.stringify(content.soft_constraints) !== "[]"
       || field(expected, []) !== field(record.publishRaw, ["signed_payload", "payload", "request"])) fail("owner_original_conflict");
     await settleIntent("publishRaw", record.publishRaw, true);
    } else {
     if (scopeStamp("publishRaw", approved.ownerControl.rawJson) !== scopeStamp("publishRaw", status.ownerControl.rawJson)) fail("owner_original_scope_changed");
     await publishGoal(status, goal, true);
    }
   } catch (error) {
    if (!lookupUnavailable(error) && !["owner_operation_rejected", "owner_original_not_sent"].includes(error.code)) throw error;
    // A lost private receipt can only be retried with renewed consent.
    // A possibly sent public original is always lookup-only.
    if (!(await load()).publishRaw && lookupUnavailable(error)) throw error;
   }
   return inspect();
  });
 }
 async function prepare({ goal, consent } = {}, continueUnsent = false) {
  if (consent !== true) fail("owner_consent_required");
  if ((!continueUnsent || goal !== undefined) && (typeof goal !== "string" || !goal.trim() || new TextEncoder().encode(goal).byteLength > 8192)) fail("owner_goal_invalid");
  if (!locks?.request) fail("participant_locks_unavailable");
  return locks.request(`oasis7:prepare:${key}`, { mode: "exclusive" }, async () => {
   active(); let status = await inspect();
   if (status.formalTask || status.state === "ready" || status.state === "pending" || (continueUnsent && status.state !== "unsent")) return status;
   if (status.state === "unsent") {
    if (!continueUnsent) return status;
    if (status.continuation === "participant") await participant.continueOriginal(true);
    else {
     const record = await load(), slot = status.continuation;
     if (!["taskRaw", "publishRaw"].includes(slot)) fail("owner_original_conflict");
     if (status.goal && goal !== undefined && status.goal !== goal.trim()) fail("owner_goal_original_conflict");
     await settleIntent(slot, record[slot], true);
    }
    status = await inspect();
    if (goal === undefined) return status;
   }
   if (status.state === "needs_participant") {
    try { await participant.registerParticipant(true); }
    catch (error) { if (error.code === "participant_original_not_sent") return { state: "unsent", code: error.code, continuation: "participant" };
     if (["participant_registration_pending", "participant_response_unknown", "participant_network_failed"].includes(error.code)) return { state: "pending", code: error.code, diagnostic: error.diagnostic }; throw error; }
    status = await inspect();
   }
   if (status.state === "needs_task") {
    const request = build("task_create", { owner_control_json: status.ownerControl.rawJson, client_operation_id: freshId("task") });
    const original = await originalIntent("taskRaw", "game_task_create", "game_task_create", request, status.ownerControl.rawJson);
    await settleIntent("taskRaw", original.raw, original.fresh); status = await inspect();
   }
   if (status.state !== "needs_goal") return status;
   await publishGoal(status, goal, false);
   active(); return inspect();
  }).catch(async (error) => {
   if (error.code === "participant_original_not_sent") return { state: "unsent", code: error.code, continuation: "participant" };
   if (error.code === "owner_original_not_sent") {
    const record = await load();
    for (const slot of ["taskRaw", "publishRaw"]) if (record[slot] && isUnsent(record, slot)) return unsentStatus(record, slot);
   }
   if (["owner_operation_pending", "owner_response_unknown", "participant_response_unknown", "participant_network_failed"].includes(error.code)) return { state: "pending", code: error.code, diagnostic: error.diagnostic, operation: pendingOperation(await load()) };
   throw error;
  });
 }
 async function verifyFirstDelegation(approved) {
  const fresh = await inspect();
  if (approved?.state !== "ready" || fresh.state !== "ready" || approved.agentId !== fresh.agentId
   || scopeStamp("taskRaw", approved.ownerControl.rawJson) !== scopeStamp("taskRaw", fresh.ownerControl.rawJson)) {
   fail("owner_original_scope_changed");
  }
  // Use the signed player's binding. Compare the original decimal generation,
  // epoch and Task through the protocol codec, not lossy JS numbers.
  const owner = name => decoded(field(fresh.ownerControl.rawJson, ["view", "canonical_agent_owner", name]));
  const playerId = owner("player_id");
  if (owner("agent_id") !== approved.agentId || owner("public_key") !== ownerSigner.publicKeyHex
    || owner("world_id") !== config.world.world_id || typeof playerId !== "string" || !playerId.trim()) fail("owner_mismatch");
  return playerId;
 }
 return { inspect, createTask, publishFirstGoal, verifyFirstDelegation, prepare: (options) => prepare(options), continueOriginal: (options) => prepare(options, true), recover: inspect, dispose: () => { disposed = true; } };
}
