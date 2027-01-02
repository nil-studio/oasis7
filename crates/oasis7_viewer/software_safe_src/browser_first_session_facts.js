import { assertDirectTransferLocation } from "./browser_game_permit.js";
const fail = () => { throw Object.assign(new Error("game_response_invalid"), { code: "game_response_invalid" }); };
export function firstSessionFacts(observation, agentId) {
 const owner = observation?.owner, view = owner?.view;
 if (!view || view.canonical_agent_owner?.agent_id !== agentId) fail();
 const starter = view.ordinary_starter;
 if (!starter || !Number.isSafeInteger(owner.logical_tick)) fail();
 const state = observation.world?.view?.state ?? observation.world?.view?.observation?.state ?? null;
 const claim = starter.claim;
 if (claim && (claim.agent_id !== agentId || claim.owner_binding !== starter.owner_binding)) fail();
 const factory = claim && state?.factories?.[claim.factory_id];
 if (factory && (factory.builder_agent_id !== agentId || factory.site_id !== claim.site_id)) fail();
 const first = claim?.first_production;
 if (first && (first.agent_id !== agentId || first.owner_binding !== claim.owner_binding
  || first.factory_id !== claim.factory_id || first.site_id !== claim.site_id
  || first.recipe_id !== claim.recipe_id || first.profile_id !== claim.profile_id
  || first.profile_revision !== claim.profile_revision || !Number.isSafeInteger(first.job_id))) fail();
 const amounts = state?.agents?.[agentId]?.state?.resources?.amounts;
 const agentMaterials = state?.material_ledgers?.[`agent:${agentId}`] ?? {};
 const inputMaterials = factory ? state?.material_ledgers?.[factory.input_ledger] ?? {} : {};
 let canTransfer = false;
 if (factory && factory.input_ledger === `site:${claim.site_id}` && factory.site_location_id === claim.location_id) {
  try { assertDirectTransferLocation({ type: "TransferMaterial", data: { requester_agent_id: agentId, to_ledger: factory.input_ledger, distance_km: 0 } }, state); canTransfer = true; } catch { /* Missing or changed current authority stays blocked. */ }
 }
 const allGrants = (view.native_delegation_authorizations ?? []).filter((authorization) => {
  const grant = authorization.grant;
  return grant?.agent_id === agentId && grant.source_id === view.native_delegation_source_id
   && [grant.revision, grant.valid_from_tick, grant.valid_until_tick, grant.limit_units, authorization.spent_units,
    authorization.remaining_units].every(Number.isSafeInteger)
   && authorization.spent_units >= 0 && authorization.remaining_units >= 0
   && authorization.spent_units + authorization.remaining_units === grant.limit_units;
 });
 const grants = allGrants.filter(({ grant }) => !grant.revoked && grant.valid_from_tick <= owner.logical_tick && owner.logical_tick <= grant.valid_until_tick);
 return { starter, claim, factory: factory || null, first: first || null, agentMaterials, inputMaterials,
  electricity: Number.isSafeInteger(amounts?.electricity) ? amounts.electricity
   : amounts && typeof amounts === "object" && !Array.isArray(amounts) && !Object.hasOwn(amounts, "electricity") ? 0 : null,
  tick: owner.logical_tick, grants, allGrants, state, canTransfer, openPreviews: observation.openPreviews ?? [], actionOriginals: observation.actionOriginals ?? [],
  hasGrant: (object, action, minimum = 0) => grants.some((authorization) => authorization.grant.object_id === object
   && authorization.grant.action_kinds.includes(action) && authorization.remaining_units >= minimum),
  pendingBuild: claim && Object.values(state?.pending_factory_builds ?? {}).find((job) => job.factory_id === claim.factory_id || job.spec?.factory_id === claim.factory_id),
  pendingRecipe: claim && Object.values(state?.pending_recipe_jobs ?? {}).find((job) =>
   job.factory_id === claim.factory_id
   && (!job.requester_agent_id || job.requester_agent_id === agentId)
   && (!job.recipe_id || job.recipe_id === claim.recipe_id)),
  committedFirstBatch: Boolean(claim && (observation.actionOriginals ?? []).some((item) =>
   item?.state === "committed"
   && item.selection?.kind === "first_production"
   && item.selection.factory === claim.factory_id
   && item.selection.recipe === claim.recipe_id)),
 };
}

export function firstSessionGrantDraft({ digest, fence, tick, objectId, action, limit, priorAuthorities = [] }) {
 if (!Number.isSafeInteger(tick) || tick < 0 || !Number.isSafeInteger(tick + 12000)
  || !Number.isSafeInteger(limit) || limit < 1) fail();
 const grantId = digest("first-session-native-grant", { fence, objectId, action, tick, priorAuthorities });
 return { permitId: grantId, confirmedFence: fence, operation: { operation: "install", grant_id: grantId,
  object_id: objectId, action_kinds: [action], period_id: `first-session:${grantId}`,
  valid_from_tick: String(tick), valid_until_tick: String(tick + 12000), limit_units: String(limit) } };
}

export function firstSessionSupplySummary(facts) {
 const claimedKinds = Object.keys(facts?.claim?.materials ?? {});
 const heldStarterKinds = claimedKinds.filter((kind) => (facts?.agentMaterials?.[kind] ?? 0) > 0);
 const unstockedHeldKinds = facts?.factory
  ? heldStarterKinds.filter((kind) => (facts?.inputMaterials?.[kind] ?? 0) <= 0)
  : heldStarterKinds;
 const hasFactoryStock = Object.values(facts?.inputMaterials ?? {}).some((value) => Number(value) > 0);
 const batchAdmitted = Boolean(!facts?.first && (facts?.pendingRecipe || facts?.committedFirstBatch));
 const supplied = Boolean(facts?.first || batchAdmitted || (facts?.factory && hasFactoryStock && unstockedHeldKinds.length === 0));
 return {
  claimedKinds,
  heldStarterKinds,
  unstockedHeldKinds,
  hasFactoryStock,
  batchAdmitted,
  supplied,
  suggestedTransferKind: unstockedHeldKinds[0] || heldStarterKinds[0] || "",
 };
}

const UNKNOWN_ORIGINAL_CODES = new Set([
 "operation_unknown",
 "operation_pending",
 "original_action_requires_recovery",
 "original_result_requires_recovery",
 "native_grant_not_committed",
 "native_grant_readback_required",
 "recovery_required",
]);

const CONDITION_CHECK_CODES = new Set([
 "context_expired",
 "quote_expired",
 "context_not_expired",
 "quote_rejected",
 "context_rejected",
]);

function authoritySlot(facts, objectId, action, requiredUnits = 1) {
 if (!facts || !objectId) {
  return { objectId: objectId || null, action, requiredUnits, state: "unavailable", remainingUnits: 0, limitUnits: 0 };
 }
 const active = facts.grants.find(({ grant, remaining_units }) =>
  grant.object_id === objectId && grant.action_kinds.includes(action) && remaining_units >= requiredUnits);
 if (active) {
  return {
   objectId,
   action,
   requiredUnits,
   state: "active",
   remainingUnits: active.remaining_units,
   limitUnits: active.grant.limit_units,
  };
 }
 const reserved = facts.allGrants.find(({ grant }) =>
  !grant.revoked && grant.object_id === objectId && grant.action_kinds.includes(action));
 if (reserved) {
  return {
   objectId,
   action,
   requiredUnits,
   state: "revoke_required",
   remainingUnits: reserved.remaining_units,
   limitUnits: reserved.grant.limit_units,
  };
 }
 return { objectId, action, requiredUnits, state: "missing", remainingUnits: 0, limitUnits: 0 };
}

function isPreviewExpired(pending, tick) {
 try {
  return pending?.context?.valid_until_tick !== undefined && BigInt(tick) > BigInt(pending.context.valid_until_tick);
 } catch {
  return false;
 }
}

function isRejectedCleanup(pending) {
 return Boolean(pending?.hasOriginal && pending.originalStates?.length > 0
  && pending.originalStates.every((value) => ["rejected", "expired"].includes(value)));
}

const isTerminalOriginalState = (value) => ["committed", "rejected", "expired"].includes(value);
const isUnresolvedOriginalState = (value) => Boolean(value && !isTerminalOriginalState(value));

export function sortStarterOfferEntries(offersMap) {
 return Object.entries(offersMap || {}).sort(([a], [b]) =>
  String(a).localeCompare(String(b), undefined, { numeric: true }),
 );
}

export function firstSessionWorkspaceState({
 facts = null,
 state = null,
 formalOnly = false,
 offerId = "",
 slotId = "",
 transferKind = "",
 draft = null,
 preview = null,
 error = "",
} = {}) {
 const setupOnly = state?.phase === "formal_bound";
 const executorUnready = !state?.ready && !setupOnly;
 const agentId = state?.fence?.agent_id || "";
 const offers = sortStarterOfferEntries(facts?.starter?.offers).map(([, entry]) => entry);
 const selectedOffer = facts?.starter?.offers?.[offerId] || null;
 const slotAvailable = Boolean(selectedOffer && Array.isArray(selectedOffer.available_slots)
  && selectedOffer.available_slots.includes(slotId));
 const selectedSlot = slotAvailable ? selectedOffer?.offer?.slots?.[slotId] || null : null;
 const claim = facts?.claim || null;
 const claimOfferSlot = claim ? facts?.starter?.offers?.[claim.offer_id]?.offer?.slots?.[claim.slot_id] || null : null;
 const requiredBuildPower = Math.max(
  1,
  (claim ? claimOfferSlot?.construction_electricity : selectedSlot?.construction_electricity) ?? 1,
 );
 const supply = firstSessionSupplySummary(facts);
 const effectiveTransferKind = transferKind && supply.heldStarterKinds.includes(transferKind)
  ? transferKind
  : supply.suggestedTransferKind;
 const transferObjectId = facts?.factory && agentId && effectiveTransferKind
  ? `agent:${agentId}->${facts.factory.input_ledger}:${effectiveTransferKind}`
  : "";

 const authority = {
  claim: authoritySlot(facts, claim?.offer_id || offerId, "WorldRule", 1),
  build: authoritySlot(facts, claim?.factory_id || selectedSlot?.factory_id || "", "BuildFactory", requiredBuildPower),
  transfer: authoritySlot(facts, transferObjectId, "TransferMaterial", 1),
  schedule: authoritySlot(facts, claim?.factory_id || selectedSlot?.factory_id || "", "ScheduleRecipe", 8),
 };

 const starterEligible = Boolean(facts?.starter?.eligible && !facts?.starter?.blocker);
 const anyEligibleSite = Boolean(
  starterEligible
  && offers.some((entry) => !entry?.blocker && (entry?.available_slots ?? []).some((id) => entry?.offer?.slots?.[id])),
 );
 const eligibleSite = Boolean(starterEligible && selectedOffer && !selectedOffer.blocker && selectedSlot);

 let stage = "claim_starter";
 if (setupOnly) stage = "formal_setup";
 else if (executorUnready) stage = "executor_setup";
 else if (!facts) stage = "loading_facts";
 else if (!claim) stage = anyEligibleSite ? "claim_starter" : "no_eligible_site";
 else if (!facts.factory) stage = facts.pendingBuild ? "build_admitted" : "build_smelter";
 else if (!facts.first) stage = supply.batchAdmitted ? "batch_admitted" : supply.supplied ? "ready_first_batch" : "supply_inputs";
 else stage = "first_settled";

 const anchor = {
  stage,
  preparationMode: setupOnly ? "formal_setup" : executorUnready ? "executor_setup" : null,
  offerId: claim?.offer_id || offerId || null,
  slotId: claim?.slot_id || (selectedSlot ? slotId : null),
  siteId: claim?.site_id || selectedSlot?.site_id || null,
  factoryId: claim?.factory_id || selectedSlot?.factory_id || null,
  inputLedger: facts?.factory?.input_ledger || null,
  jobId: facts?.first?.job_id ?? null,
  requiredBuildPower,
  effectiveTransferKind,
 };

 const openPreviews = facts?.openPreviews ?? [];
 const unresolvedPreview = openPreviews.find((item) => item.hasOriginal && !isRejectedCleanup(item));
 const activePreviewLock = openPreviews[0] || null;
 const actionOriginals = facts?.actionOriginals ?? [];
 const unresolvedActionOriginal = actionOriginals.find((item) => isUnresolvedOriginalState(item?.state));
 const trackedOriginal = state?.originalOperationId
  ? actionOriginals.find((item) => item.operationId === state.originalOperationId) || null
  : null;
 const recoveredSessionClear = Boolean(
  facts
  && !unresolvedActionOriginal
  && !unresolvedPreview
  && ["ready", "formal_bound", "inspected"].includes(state?.phase)
  && !state?.code,
 );
 const effectiveSubmissionState = trackedOriginal?.state
  ?? (recoveredSessionClear && isUnresolvedOriginalState(state?.submissionState)
   ? null
   : state?.submissionState ?? null);
 const hasUnknownOriginal = UNKNOWN_ORIGINAL_CODES.has(error)
  || UNKNOWN_ORIGINAL_CODES.has(state?.code)
  || isUnresolvedOriginalState(effectiveSubmissionState)
  || Boolean(unresolvedActionOriginal)
  || Boolean(unresolvedPreview);
 const ownStagedPreview = Boolean(
  !setupOnly
  && !executorUnready
  && !draft
  && preview
  && !CONDITION_CHECK_CODES.has(error)
  && (openPreviews.length === 0 || (
   openPreviews.length === 1
   && !activePreviewLock.hasOriginal
   && !isRejectedCleanup(activePreviewLock)
   && !isPreviewExpired(activePreviewLock, facts?.tick)
   && preview.contextOperationId
   && activePreviewLock.contextOperationId === preview.contextOperationId
  )),
 );
 let blockerKind = "none";
 let nextKind = "none";

 if (hasUnknownOriginal && !executorUnready) {
  blockerKind = "unknown_or_pending_original";
  nextKind = "lookup_original_readonly";
 } else if (setupOnly) {
  if (draft && draft.type === "grant") {
   blockerKind = "awaiting_player_confirmation";
   nextKind = draft.value?.operation?.operation === "revoke" ? "confirm_grant_revoke" : "confirm_grant_install";
  } else {
   blockerKind = "formal_setup_only";
   nextKind = state?.formalNative && !claim && (authority.claim.state !== "missing" || eligibleSite)
    ? "formal_review_claim_grant"
    : "formal_read_world_records";
  }
 } else if (executorUnready) {
  blockerKind = formalOnly ? "formal_executor_unverified" : "executor_unverified";
  nextKind = formalOnly ? "inspect_formal_task" : "register_browser_executor";
 } else if (ownStagedPreview) {
  blockerKind = "awaiting_quote_confirmation";
  nextKind = preview.selection?.kind === "first_production" ? "confirm_production_quote" : "confirm_build_quote";
 } else if (activePreviewLock || CONDITION_CHECK_CODES.has(error)) {
  if (activePreviewLock && isRejectedCleanup(activePreviewLock)) {
   const expired = isPreviewExpired(activePreviewLock, facts?.tick);
   blockerKind = expired ? "prior_check_ended" : "prior_check_window_active";
   nextKind = expired ? "explicit_recheck_conditions" : "wait_original_deadline";
  } else {
   blockerKind = activePreviewLock && isPreviewExpired(activePreviewLock, facts?.tick)
    ? "condition_check_expired"
    : "condition_check_open";
   nextKind = activePreviewLock && activePreviewLock.mode !== "direct" ? "end_condition_check" : "lookup_and_refresh";
  }
 } else if (draft) {
  blockerKind = "awaiting_player_confirmation";
  if (draft.type === "grant") {
   nextKind = draft.value?.operation?.operation === "revoke" ? "confirm_grant_revoke" : "confirm_grant_install";
  } else {
   nextKind = draft.value?.selection?.action?.type === "TransferMaterial" ? "confirm_transfer_submit" : "confirm_claim_submit";
  }
 } else if (!facts) {
  blockerKind = error ? "world_facts_read_failed" : "world_facts_loading";
  nextKind = "read_resources_and_jobs";
 } else if (!claim) {
  if (!anyEligibleSite) {
   blockerKind = "no_eligible_site";
   nextKind = "read_resources_and_jobs";
  } else if (!eligibleSite) {
   blockerKind = "selected_offer_unavailable";
   nextKind = "select_available_offer";
  } else if (authority.claim.state !== "active") {
   blockerKind = authority.claim.state === "revoke_required" ? "claim_grant_revoke_required" : "claim_grant_missing";
   nextKind = "prepare_claim_authority";
  } else {
   blockerKind = "starter_not_claimed";
   nextKind = "review_starter_claim";
  }
 } else if (!facts.factory) {
  if (facts.pendingBuild) {
   blockerKind = "build_admitted_pending_settlement";
   nextKind = "wait_build_settlement";
  } else if (authority.build.state !== "active") {
   blockerKind = authority.build.state === "revoke_required" ? "build_grant_revoke_required" : "build_grant_missing";
   nextKind = "review_build_authority";
  } else {
   blockerKind = "smelter_not_built";
   nextKind = "review_build_quote";
  }
 } else if (!facts.first) {
  if (supply.batchAdmitted) {
   blockerKind = "batch_admitted_pending_settlement";
   nextKind = "wait_first_batch_settlement";
  } else if (supply.unstockedHeldKinds.length > 0) {
   if (!facts.canTransfer) {
    blockerKind = "supply_location_unmatched";
    nextKind = "read_resources_and_jobs";
   } else if (authority.transfer.state !== "active") {
    blockerKind = authority.transfer.state === "revoke_required" ? "transfer_grant_revoke_required" : "transfer_grant_missing";
    nextKind = "prepare_transfer_authority";
   } else {
    blockerKind = "factory_inputs_unstocked";
    nextKind = "review_material_transfer";
   }
  } else if (!supply.hasFactoryStock) {
   blockerKind = "factory_inputs_empty";
   nextKind = "read_resources_and_jobs";
  } else if (authority.schedule.state !== "active") {
   blockerKind = authority.schedule.state === "revoke_required" ? "schedule_grant_revoke_required" : "schedule_grant_missing";
   nextKind = "review_schedule_authority";
  } else {
   blockerKind = "first_batch_not_submitted";
   nextKind = "review_first_batch_quote";
  }
 } else {
  blockerKind = "none";
  nextKind = "choose_post_settlement_step";
 }

 return { anchor, supply, authority, anyEligibleSite, eligibleSite, effectiveSubmissionState, blockerKind, nextKind };
}
