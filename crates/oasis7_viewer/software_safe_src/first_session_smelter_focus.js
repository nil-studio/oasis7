import { createSignal } from "solid-js";
import { firstSessionWorkspaceState } from "./browser_first_session_facts.js";
import { extractCommittedRecipeJobId as extractOriginalCommittedJobId } from "./browser_game_permit.js";
export { extractOriginalCommittedJobId };

const [smelterFocusSourceRevision, setSmelterFocusSourceRevision] = createSignal(0);
let activeSmelterFocusSourceGetter = null;

export function registerFirstSessionSmelterFocusSource(getter) {
 activeSmelterFocusSourceGetter = typeof getter === "function" ? getter : null;
 setSmelterFocusSourceRevision((n) => n + 1);
 return () => {
  if (activeSmelterFocusSourceGetter === getter) {
   activeSmelterFocusSourceGetter = null;
   setSmelterFocusSourceRevision((n) => n + 1);
  }
 };
}

export function notifyFirstSessionSmelterFocusChanged() {
 setSmelterFocusSourceRevision((n) => n + 1);
}

export function readFirstSessionSmelterFocusSource() {
 smelterFocusSourceRevision();
 return typeof activeSmelterFocusSourceGetter === "function" ? activeSmelterFocusSourceGetter() : null;
}

function isPreviewExpired(pending, tick) {
 try {
  return pending?.context?.valid_until_tick !== undefined
   && Number.isSafeInteger(tick)
   && BigInt(tick) > BigInt(pending.context.valid_until_tick);
 } catch {
  return false;
 }
}

function isRejectedCleanup(pending) {
 return Boolean(
  pending?.hasOriginal
   && pending.originalStates?.length > 0
   && pending.originalStates.every((value) => ["rejected", "expired"].includes(value)),
 );
}

export function doesModuleMatchFirstSessionSmelter(moduleEntity, facts, state = null) {
 const claim = facts?.claim;
 if (!moduleEntity || !claim || !claim.factory_id || !claim.agent_id) return false;
 const fenceAgentId = String(state?.fence?.agent_id || "").trim();
 if (fenceAgentId && fenceAgentId !== claim.agent_id) return false;

 const anchorData = moduleEntity.anchor?.data && typeof moduleEntity.anchor.data === "object"
  ? moduleEntity.anchor.data
  : null;
 const modBuilder = String(moduleEntity.builder_agent_id || anchorData?.builder_agent_id || "").trim();
 if (modBuilder && modBuilder !== claim.agent_id) return false;
 const modOwnerAgent = String(moduleEntity.owner_agent_id || anchorData?.owner_agent_id || "").trim();
 if (modOwnerAgent && modOwnerAgent !== claim.agent_id) return false;
 const modOwnerBinding = String(moduleEntity.owner_binding || anchorData?.owner_binding || "").trim();
 if (modOwnerBinding && claim.owner_binding && modOwnerBinding !== claim.owner_binding) return false;

 const explicitFactoryKind = String(moduleEntity.factory_kind || anchorData?.factory_kind || "").trim().toLowerCase();
 if (explicitFactoryKind && !explicitFactoryKind.includes("smelter")) return false;

 const explicitFactoryId = String(moduleEntity.factory_id || anchorData?.factory_id || "").trim();
 if (explicitFactoryId) return explicitFactoryId === claim.factory_id;

 const rawId = String(moduleEntity.id || moduleEntity.entity_id || "").trim().replace(/^factory:/, "");
 if (rawId) return rawId === claim.factory_id;

 const siteId = String(moduleEntity.site_id || anchorData?.site_id || "").trim();
 const moduleDomain = String(moduleEntity.module_id || "").trim().toLowerCase();
 const smelterVisualOnly = moduleEntity.active_smelter_hearth === true
  || explicitFactoryKind.includes("smelter")
  || moduleDomain.includes("smelter");
 if (siteId && claim.site_id && siteId === claim.site_id && smelterVisualOnly) {
  return true;
 }
 return false;
}

function validStacks(items) {
 return Array.isArray(items)
  && items.every((item) => typeof item?.kind === "string" && item.kind.trim() && Number.isSafeInteger(item?.amount) && item.amount >= 0)
  ? items.map((item) => ({ kind: item.kind, amount: item.amount }))
  : null;
}

export function buildStarterOutcomeProfileFromFirstSession(facts, projectedProfile = null) {
 const claim = facts?.claim;
 const first = facts?.first;
 if (!claim || !first) return null;
 if (
  first.factory_id !== claim.factory_id
  || (first.site_id && claim.site_id && first.site_id !== claim.site_id)
  || first.agent_id !== claim.agent_id
  || first.owner_binding !== claim.owner_binding
  || first.recipe_id !== claim.recipe_id
  || (first.profile_id && claim.profile_id && first.profile_id !== claim.profile_id)
  || (Number.isSafeInteger(first.profile_revision) && Number.isSafeInteger(claim.profile_revision) && first.profile_revision !== claim.profile_revision)
  || !Number.isSafeInteger(first.job_id)
 ) {
  return null;
 }
 const consume = validStacks(first.consume);
 const produce = validStacks(first.produce);
 const byproducts = validStacks(first.byproducts);
 if (!consume || !produce || produce.length === 0 || !produce.some((item) => item.amount > 0) || !Number.isSafeInteger(first.power_required)) {
  return null;
 }

 const projectedMatches = Boolean(
  projectedProfile?.settled
   && projectedProfile.settled.owner === first.agent_id
   && projectedProfile.settled.jobId === first.job_id,
 );
 if (projectedMatches) {
  return {
   ...projectedProfile,
   settled: {
    ...projectedProfile.settled,
    ...(byproducts ? { byproducts } : {}),
   },
  };
 }
 return {
  profileId: first.profile_id || claim.profile_id,
  profileRevision: Number.isSafeInteger(first.profile_revision) ? first.profile_revision : claim.profile_revision,
  candidateAvailable: false,
  progressionEffect: null,
  settled: {
   jobId: first.job_id,
   settledAt: Number.isSafeInteger(first.settled_at) ? first.settled_at : null,
   owner: first.agent_id,
   acceptedBatches: Number.isSafeInteger(first.accepted_batches) && first.accepted_batches > 0 ? first.accepted_batches : 1,
   consume,
   produce,
   ...(byproducts ? { byproducts } : {}),
   powerRequired: first.power_required,
  },
  energyLoop: null,
 };
}

function isMatchingSchedulePreview(item, factoryId) {
 const sel = item?.selection;
 if (!sel || !factoryId) return false;
 if (sel.kind === "first_production") return sel.factory === factoryId;
 if (sel.kind === "schedule") return sel.selection?.factory === factoryId;
 return false;
}

function resolveBatchRequirement({ stagedQuote, latestOriginal, first }) {
 const quoteSel = stagedQuote?.selection;
 if (quoteSel?.kind === "first_production" && quoteSel.batches === 1 && validStacks(quoteSel.maxConsume) && Number.isSafeInteger(quoteSel.maxElectricity)) {
  return { consume: validStacks(quoteSel.maxConsume), powerRequired: quoteSel.maxElectricity, source: "quote" };
 }
 const origSel = latestOriginal?.selection;
 if (origSel?.kind === "first_production" && origSel.batches === 1 && validStacks(origSel.maxConsume) && Number.isSafeInteger(origSel.maxElectricity)) {
  return { consume: validStacks(origSel.maxConsume), powerRequired: origSel.maxElectricity, source: "original_permit" };
 }
 if (first && (first.accepted_batches === undefined || first.accepted_batches === 1)
  && validStacks(first.consume) && Number.isSafeInteger(first.power_required)) {
  return { consume: validStacks(first.consume), powerRequired: first.power_required, source: "settled_receipt" };
 }
 return null;
}

export function resolveFirstSessionSmelterFocusModel({
 moduleEntity = null,
 source = null,
 projectedProfile = null,
} = {}) {
 const facts = source?.facts || null;
 const state = source?.state || null;
 if (!doesModuleMatchFirstSessionSmelter(moduleEntity, facts, state)) return null;

 const claim = facts.claim;
 const preview = source?.preview || null;
 const error = String(source?.error || "");
 const workspace = source?.workspace || firstSessionWorkspaceState({
  facts,
  state,
  formalOnly: Boolean(source?.formalOnly),
  preview,
  error,
 });
 const setupOnly = state?.phase === "formal_bound";
 const executorUnready = !state?.ready && !setupOnly;

 const matchingOriginals = (facts.actionOriginals ?? []).filter((item) =>
  item?.selection?.kind === "first_production"
  && item.selection.factory === claim.factory_id
  && item.selection.recipe === claim.recipe_id);
 const latestOriginal = matchingOriginals.at(-1) || null;
 const firstSettledJobId = Number.isSafeInteger(facts.first?.job_id) && facts.first.job_id >= 0
  ? facts.first.job_id
  : null;
 const firstCommittedOriginal = firstSettledJobId !== null
  ? (matchingOriginals.find((item) => extractOriginalCommittedJobId(item) === firstSettledJobId) || null)
  : null;
 const latestCommittedOriginal = [...matchingOriginals].reverse().find((item) => item.state === "committed") || null;
 const matchingOpenPreview = (facts.openPreviews ?? []).find((item) => isMatchingSchedulePreview(item, claim.factory_id)) || null;
 const stagedQuote = (!setupOnly && !executorUnready && preview?.selection?.kind === "first_production"
  && preview.selection.factory === claim.factory_id)
  ? preview
  : null;

 const latestOriginalUnresolved = Boolean(
  latestOriginal && !["committed", "rejected", "expired"].includes(latestOriginal.state),
 );
 const openPreviewUnresolved = Boolean(matchingOpenPreview?.hasOriginal && !isRejectedCleanup(matchingOpenPreview));
 const hasUnknown = workspace.blockerKind === "unknown_or_pending_original"
  || latestOriginalUnresolved
  || openPreviewUnresolved;

 const rejectedPreviewCleanup = Boolean(matchingOpenPreview && isRejectedCleanup(matchingOpenPreview));
 const rejectedCheckWindowActive = Boolean(
  (rejectedPreviewCleanup && !isPreviewExpired(matchingOpenPreview, facts.tick))
   || workspace.blockerKind === "prior_check_window_active"
   || error === "context_not_expired",
 );
 const latestOriginalFailed = Boolean(
  latestOriginal
   && ["rejected", "expired"].includes(latestOriginal.state)
   && (!facts.first || latestOriginal !== firstCommittedOriginal),
 );
 const quoteOnlyRejected = Boolean(
  !latestOriginalFailed
   && ((Boolean(facts.factory) && ["quote_rejected", "context_rejected"].includes(error))
    || rejectedPreviewCleanup),
 );
 const hasLiveStagedQuote = Boolean(!hasUnknown && stagedQuote && workspace.blockerKind === "awaiting_quote_confirmation");
 const hasOpenConditionCheck = Boolean(
  !hasUnknown
   && !hasLiveStagedQuote
   && !quoteOnlyRejected
   && ((matchingOpenPreview && !isRejectedCleanup(matchingOpenPreview))
    || ["condition_check_open", "condition_check_expired"].includes(workspace.blockerKind)),
 );
 const checkExpired = Boolean(
  (matchingOpenPreview && isPreviewExpired(matchingOpenPreview, facts.tick))
   || workspace.blockerKind === "condition_check_expired",
 );
 const hasActivePendingJob = Boolean(facts.pendingRecipe || (!facts.first && workspace.supply.batchAdmitted));
 const hasExplicitRejection = Boolean(
  !hasUnknown
   && !hasLiveStagedQuote
   && !hasOpenConditionCheck
   && !hasActivePendingJob
   && (quoteOnlyRejected || latestOriginalFailed),
 );

 let phase = "awaiting_batch";
 if (hasUnknown) phase = "unknown";
 else if (hasLiveStagedQuote) phase = "quoted";
 else if (hasOpenConditionCheck) phase = "checking";
 else if (hasExplicitRejection) phase = "rejected";
 else if (hasActivePendingJob) phase = "admitted";
 else if (facts.first) phase = "settled";

 const pendingJobId = Number.isSafeInteger(facts.pendingRecipe?.job_id) && facts.pendingRecipe.job_id >= 0
  ? facts.pendingRecipe.job_id
  : null;
 const admittedOriginal = pendingJobId !== null
  ? ([...matchingOriginals].reverse().find((item) => extractOriginalCommittedJobId(item) === pendingJobId)
   || [...matchingOriginals].reverse().find((item) => item?.state === "committed" && extractOriginalCommittedJobId(item) === null && item !== firstCommittedOriginal)
   || null)
  : (latestOriginal || latestCommittedOriginal);

 const preSubmissionPhase = phase === "quoted"
  || phase === "checking"
  || (phase === "rejected" && quoteOnlyRejected);
 const activeOriginal = preSubmissionPhase
  ? null
  : phase === "settled"
   ? firstCommittedOriginal
   : phase === "admitted"
    ? admittedOriginal
    : (latestOriginal || latestCommittedOriginal);
 const sessionMatchesOriginal = Boolean(
  !preSubmissionPhase
   && phase !== "settled"
   && state?.originalOperationId
   && (!activeOriginal || activeOriginal.operationId === state.originalOperationId),
 );
 const hasActionOriginal = Boolean(activeOriginal || sessionMatchesOriginal);
 let actorMode = "unrecorded";
 if (activeOriginal) {
  actorMode = (activeOriginal.modelInvoked || activeOriginal.mode === "agent") ? "agent" : "player";
 } else if (sessionMatchesOriginal && typeof state?.agentDelegated === "boolean") {
  actorMode = state.agentDelegated ? "agent" : "player";
 }
 const rawModelNote = typeof state?.modelNote === "string" && state.modelNote.trim() ? state.modelNote.trim() : null;
 const modelNote = (
  rawModelNote
  && actorMode === "agent"
  && (!activeOriginal || !state?.originalOperationId || activeOriginal.operationId === state.originalOperationId)
 )
  ? rawModelNote
  : null;

 const rawQuotePreview = stagedQuote?.quote?.quote?.preview || null;
 const quoteEstimate = phase === "quoted" && stagedQuote
  ? {
   contextOperationId: stagedQuote.contextOperationId || null,
   validUntilTick: stagedQuote.contextValidUntilTick ?? matchingOpenPreview?.context?.valid_until_tick ?? null,
   maxConsume: validStacks(stagedQuote.selection?.maxConsume) || [],
   maxElectricity: Number.isSafeInteger(stagedQuote.selection?.maxElectricity) ? stagedQuote.selection.maxElectricity : null,
   estimatedProduce: validStacks(rawQuotePreview?.produce),
   estimatedByproducts: validStacks(rawQuotePreview?.byproducts),
  }
  : null;

 const outcomeProfile = buildStarterOutcomeProfileFromFirstSession(facts, projectedProfile);
 const settledReceipt = outcomeProfile?.settled
  ? {
   jobId: facts.first.job_id,
   settledAt: Number.isSafeInteger(facts.first.settled_at) ? facts.first.settled_at : null,
   acceptedBatches: Number.isSafeInteger(facts.first.accepted_batches) && facts.first.accepted_batches > 0 ? facts.first.accepted_batches : 1,
   produce: validStacks(facts.first.produce) || [],
   byproducts: validStacks(facts.first.byproducts) || [],
   consume: validStacks(facts.first.consume) || [],
   powerRequired: facts.first.power_required,
   outputLedger: typeof facts.first.output_ledger === "string" && facts.first.output_ledger ? facts.first.output_ledger : null,
   ownerAgentId: facts.first.agent_id,
   matchedOperationId: firstCommittedOriginal?.operationId || null,
  }
  : null;

 const batchRequirement = resolveBatchRequirement({ stagedQuote, latestOriginal, first: facts.first });
 const missingInputs = batchRequirement && facts.factory
  ? batchRequirement.consume
   .map(({ kind, amount }) => {
    const inFactory = Number(facts.inputMaterials?.[kind] ?? 0);
    const heldByAgent = Number(facts.agentMaterials?.[kind] ?? 0);
    return {
     kind,
     required: amount,
     inFactory,
     heldByAgent,
     deficit: Math.max(0, amount - inFactory),
    };
   })
   .filter((entry) => entry.deficit > 0)
  : [];
 const electricityKnown = Number.isSafeInteger(facts.electricity);
 const electricitySufficient = Boolean(batchRequirement && electricityKnown && facts.electricity >= batchRequirement.powerRequired);
 const stockSufficient = Boolean(
  facts.factory
   && batchRequirement
   && missingInputs.length === 0
   && electricitySufficient,
 );

 const scheduleAuthority = workspace.authority.schedule;
 const requiredScheduleUnits = batchRequirement?.powerRequired ?? scheduleAuthority.requiredUnits ?? 8;
 const scheduleGrantActive = scheduleAuthority.state === "active" && scheduleAuthority.remainingUnits >= requiredScheduleUnits;
 const sessionReady = Boolean(state?.ready && !setupOnly && !["running", "direct_running", "preparing"].includes(state?.phase));

 let stopReason = "not_started";
 if (phase === "unknown") stopReason = "unknown_original_locked";
 else if (phase === "admitted") stopReason = "awaiting_world_settlement";
 else if (phase === "checking") stopReason = checkExpired ? "condition_check_expired" : "condition_check_open";
 else if (phase === "quoted") stopReason = "awaiting_explicit_quote_consent";
 else if (phase === "rejected") stopReason = rejectedCheckWindowActive ? "prior_check_window_active" : "prior_submission_rejected";
 else if (settledReceipt) stopReason = "delegation_one_batch_completed";

 const canRequestNextQuote = Boolean(
  settledReceipt
   && sessionReady
   && (phase === "settled" || (phase === "rejected" && !rejectedCheckWindowActive))
   && !facts.pendingRecipe
   && stockSufficient
   && scheduleGrantActive
   && typeof source?.requestNextBatchQuote === "function",
 );
 const canConfirmNextQuote = Boolean(
  settledReceipt
   && sessionReady
   && phase === "quoted"
   && stagedQuote
   && !facts.pendingRecipe
   && stockSufficient
   && scheduleGrantActive
   && typeof source?.confirmStagedNextBatchDirect === "function",
 );
 const canEndConditionCheck = Boolean(
  sessionReady
   && (phase === "checking" || phase === "rejected")
   && matchingOpenPreview
   && !matchingOpenPreview.hasOriginal
   && matchingOpenPreview.mode !== "direct"
   && typeof source?.endConditionCheck === "function",
 );

 return {
  phase,
  factoryId: claim.factory_id,
  siteId: claim.site_id,
  recipeId: claim.recipe_id,
  factoryBuilt: Boolean(facts.factory),
  pendingBuild: Boolean(facts.pendingBuild),
  tick: facts.tick,
  electricity: facts.electricity,
  inputMaterials: facts.inputMaterials ?? {},
  agentMaterials: facts.agentMaterials ?? {},
  delegationRecord: {
   actorMode,
   hasActionOriginal,
   batches: 1,
   operationId: activeOriginal?.operationId
    || (sessionMatchesOriginal ? state?.originalOperationId : null)
    || stagedQuote?.contextOperationId
    || matchingOpenPreview?.contextOperationId
    || null,
   originalState: activeOriginal?.state || (hasActionOriginal ? workspace.effectiveSubmissionState : null) || null,
   modelNote,
   pendingJobId: Number.isSafeInteger(facts.pendingRecipe?.job_id) ? facts.pendingRecipe.job_id : null,
   pendingReadyAtTick: Number.isSafeInteger(facts.pendingRecipe?.ready_at) ? facts.pendingRecipe.ready_at : null,
  },
  conditionCheck: matchingOpenPreview
   ? {
    contextOperationId: matchingOpenPreview.contextOperationId,
    permitId: matchingOpenPreview.permitId,
    validUntilTick: matchingOpenPreview.context?.valid_until_tick ?? null,
    expired: checkExpired,
    rejectedCleanup: rejectedPreviewCleanup,
    windowActive: rejectedCheckWindowActive,
   }
   : null,
  rejectionState: phase === "rejected"
   ? {
    code: error || activeOriginal?.state || "rejected",
    windowActive: rejectedCheckWindowActive,
    quoteOnly: quoteOnlyRejected,
   }
   : null,
  quoteEstimate,
  settledReceipt,
  outcomeProfile,
  continuation: {
   quotaKnown: Boolean(batchRequirement),
   requiredConsume: batchRequirement?.consume || null,
   requiredPower: batchRequirement?.powerRequired ?? null,
   missingInputs,
   electricityKnown,
   electricitySufficient,
   stockSufficient,
   scheduleAuthority,
   scheduleGrantActive,
   continuationPermitted: false,
   stopReason,
   canRequestNextQuote,
   canConfirmNextQuote,
   canEndConditionCheck,
  },
 };
}
