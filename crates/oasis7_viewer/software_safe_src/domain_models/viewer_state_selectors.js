// @ts-check
import * as legacyCore from "../legacy_core.js";
import { createScopedTimerRegistry } from "../runtime_primitives/scoped_timers_primitive.js";

/**
 * Explicit L2 -> L3 surface contract from `legacy_core.js`.
 * Wildcard `export * from "../legacy_core.js"` is prohibited by
 * `viewer-layer-boundary-audit.mjs` (`l2-wildcard-legacy-core-reexport`) so
 * internal mutations, test-only fault/quote injectors (`*ForTest`, `inject*`),
 * and control-plane plumbing never leak across the L2 domain facade into L3 JSX.
 */
export {
  acceptScopeSnapshot,
  applySelection,
  buildAuthSurfaceModel,
  buildGameplaySummary,
  buildHostedActionMatrixView,
  buildHostedRecoveryHint,
  buildTargetSyncProgress,
  buildWorldScaleSurface,
  clearSelection,
  clone,
  connectionBadgeClass,
  describePromptVersionState,
  describeSemanticFeedback,
  disableLegacyHostedSession,
  entityCollections,
  focus,
  focusModuleFromEvent,
  formatPhysicalDistanceCm,
  formatWorldPositionCm,
  getSelectedSearch,
  getState,
  hostedActionPolicy,
  initializeSoftwareSafeCore,
  invalidateHostedAccountSession,
  isAgentChatInFlight,
  isAgentVisibleToCurrentSession,
  isLocaleZh,
  joinHostedAccountWorld,
  logoutHostedPlayerSession,
  modelLists,
  readWorldViewTransportStatistics,
  refreshPromptControlBinding,
  reloadWorldFeedFromAuthoritativeSnapshot,
  reportFatalError,
  requestFragmentRefillPreview,
  requestGovernanceVoteQuote,
  requestMarketQuoteDecision,
  requestPowerSaleQuote,
  requestPowerSurvivalQuote,
  requestProductValidationQuote,
  requestRefineQuote,
  requestRender,
  requestScheduleRecipeQuote,
  requestScopeSnapshot,
  requestTransferMaterialQuote,
  requestWarDeclarationQuote,
  requestWorldFeed,
  requestWorldView,
  resourceSummary,
  select,
  selectedAgentBindingInfo,
  selectedAgentExecutionDebugContext,
  selectedAgentId,
  sendAgencyControl,
  sendAgentChat,
  sendControl,
  sendGameplayAction,
  sendPromptControl,
  setPromptOverridesVisible,
  setRenderHook,
  setSelectedSearch,
  setViewerLocale,
  snapshotSemanticFeedback,
  startHostedTestLogin,
  state,
  subscribeRenderHook,
  summarizeEventTitle,
  syncAgentInteractionDrafts,
  togglePromptOverridesVisible,
  toggleViewerLocale,
  updatePixelWorldRuntimeMeta,
} from "../legacy_core.js";

/**
 * @typedef {Record<string, any>} ViewerCoreContainer
 */

/**
 * @param {ViewerCoreContainer | null | undefined} [coreOverride]
 * @returns {Record<string, any> | null}
 */
function resolveStateContainer(coreOverride = legacyCore) {
  const candidate = coreOverride && typeof coreOverride === "object" ? coreOverride : legacyCore;
  return candidate?.state && typeof candidate.state === "object" ? candidate.state : null;
}

/**
 * @param {ViewerCoreContainer} [coreOverride]
 * @returns {Record<string, any> | null}
 */
export function selectViewerState(coreOverride = legacyCore) {
  return resolveStateContainer(coreOverride);
}

/**
 * @param {ViewerCoreContainer} [coreOverride]
 * @returns {Record<string, any> | null}
 */
export function selectViewerSnapshot(coreOverride = legacyCore) {
  return resolveStateContainer(coreOverride)?.snapshot || null;
}

/**
 * @param {ViewerCoreContainer} [coreOverride]
 * @returns {Record<string, any> | null}
 */
export function selectPlayerGameplay(coreOverride = legacyCore) {
  return selectViewerSnapshot(coreOverride)?.player_gameplay || null;
}

/**
 * @param {ViewerCoreContainer} [coreOverride]
 * @returns {Record<string, any> | null}
 */
export function selectViewerAuth(coreOverride = legacyCore) {
  return resolveStateContainer(coreOverride)?.auth || null;
}

/**
 * @param {ViewerCoreContainer} [coreOverride]
 * @returns {Record<string, any> | null}
 */
export function selectHostedLoginState(coreOverride = legacyCore) {
  return resolveStateContainer(coreOverride)?.hostedLogin || null;
}

/**
 * @param {ViewerCoreContainer} [coreOverride]
 * @returns {{ kind: string | null, id: string | null, object: any }}
 */
export function selectSelectedTarget(coreOverride = legacyCore) {
  const st = resolveStateContainer(coreOverride);
  if (!st) return { kind: null, id: null, object: null };
  return {
    kind: st.selectedKind ?? null,
    id: st.selectedId ?? null,
    object: st.selectedObject ?? null,
  };
}

/**
 * @param {ViewerCoreContainer} [coreOverride]
 * @returns {Record<string, any>}
 */
export function selectChatDraft(coreOverride = legacyCore) {
  const st = resolveStateContainer(coreOverride);
  return st?.chatDraft && typeof st.chatDraft === "object"
    ? st.chatDraft
    : { message: "", dirty: false, riskPosture: null, candidateGuardrails: null };
}

/**
 * @param {ViewerCoreContainer} [coreOverride]
 * @returns {Record<string, any>}
 */
export function selectPromptDraft(coreOverride = legacyCore) {
  const st = resolveStateContainer(coreOverride);
  return st?.promptDraft && typeof st.promptDraft === "object"
    ? st.promptDraft
    : {
        dirty: false,
        systemPrompt: "",
        shortTermGoal: "",
        longTermGoal: "",
        rollbackTargetVersion: 0,
      };
}

/**
 * @param {string | null | undefined} agentId
 * @param {ViewerCoreContainer} [coreOverride]
 * @returns {Record<string, any> | null}
 */
export function selectAgentPromptProfile(agentId, coreOverride = legacyCore) {
  if (!agentId) return null;
  return selectViewerSnapshot(coreOverride)?.model?.agent_prompt_profiles?.[agentId] || null;
}

/**
 * @param {ViewerCoreContainer} [coreOverride]
 * @returns {number | string | null}
 */
export function selectAuthorityEpoch(coreOverride = legacyCore) {
  return resolveStateContainer(coreOverride)?.viewerProtocol?.authorityEpoch ?? null;
}

/**
 * @param {ViewerCoreContainer} [coreOverride]
 * @returns {Record<string, any> | null}
 */
export function selectSafeAlternativeState(coreOverride = legacyCore) {
  return resolveStateContainer(coreOverride)?.safeAlternative || null;
}

/**
 * @param {ViewerCoreContainer} [coreOverride]
 * @returns {{ goal: string, waypoints: string, arrival: string }}
 */
export function selectSafeAlternativeDraft(coreOverride = legacyCore) {
  const st = resolveStateContainer(coreOverride);
  if (!st) return { goal: "", waypoints: "", arrival: "" };
  if (!st.safeAlternativeDraft || typeof st.safeAlternativeDraft !== "object") {
    st.safeAlternativeDraft = { goal: "", waypoints: "", arrival: "" };
  }
  return st.safeAlternativeDraft;
}

/**
 * Explicit L2 intent dispatchers replacing ad-hoc `core.state.* = ...` property
 * mutations inside L3 (`.jsx`) view components.
 *
 * @param {Record<string, any>} [patch]
 * @param {ViewerCoreContainer} [coreOverride]
 * @returns {Record<string, any> | null}
 */
export function updateChatDraftIntent(patch = {}, coreOverride = legacyCore) {
  const st = resolveStateContainer(coreOverride);
  if (!st || !patch || typeof patch !== "object") return null;
  if (!st.chatDraft || typeof st.chatDraft !== "object") {
    st.chatDraft = { message: "", dirty: false };
  }
  if ("agentId" in patch) {
    st.chatDraft.agentId = patch.agentId;
  }
  if ("message" in patch) {
    st.chatDraft.message = String(patch.message ?? "");
    if (!("dirty" in patch)) {
      st.chatDraft.dirty = Boolean(st.chatDraft.message);
    }
  }
  if ("dirty" in patch) {
    st.chatDraft.dirty = Boolean(patch.dirty);
  }
  if ("riskPosture" in patch && patch.riskPosture !== undefined) {
    st.chatDraft.riskPosture = patch.riskPosture;
  }
  if ("candidateGuardrails" in patch) {
    st.chatDraft.candidateGuardrails = patch.candidateGuardrails ?? null;
  }
  return st.chatDraft;
}

/**
 * @param {Record<string, any>} [patch]
 * @param {ViewerCoreContainer} [coreOverride]
 * @returns {Record<string, any> | null}
 */
export function updatePromptDraftIntent(patch = {}, coreOverride = legacyCore) {
  const st = resolveStateContainer(coreOverride);
  if (!st || !patch || typeof patch !== "object") return null;
  if (!st.promptDraft || typeof st.promptDraft !== "object") {
    st.promptDraft = {
      dirty: false,
      systemPrompt: "",
      shortTermGoal: "",
      longTermGoal: "",
      rollbackTargetVersion: 0,
    };
  }
  if ("systemPrompt" in patch) {
    st.promptDraft.systemPrompt = String(patch.systemPrompt ?? "");
  }
  if ("shortTermGoal" in patch) {
    st.promptDraft.shortTermGoal = String(patch.shortTermGoal ?? "");
  }
  if ("longTermGoal" in patch) {
    st.promptDraft.longTermGoal = String(patch.longTermGoal ?? "");
  }
  if ("rollbackTargetVersion" in patch) {
    const numeric = Number(patch.rollbackTargetVersion || 0);
    st.promptDraft.rollbackTargetVersion = Math.max(
      0,
      Math.floor(Number.isFinite(numeric) ? numeric : 0),
    );
  }
  if ("dirty" in patch) {
    st.promptDraft.dirty = Boolean(patch.dirty);
  }
  return st.promptDraft;
}

/**
 * @param {string | number | null | undefined} approvalCode
 * @param {ViewerCoreContainer} [coreOverride]
 * @returns {string}
 */
export function updateStrongAuthApprovalCodeIntent(approvalCode, coreOverride = legacyCore) {
  const st = resolveStateContainer(coreOverride);
  if (!st) return "";
  if (!st.strongAuth || typeof st.strongAuth !== "object") {
    st.strongAuth = { approvalCode: "" };
  }
  st.strongAuth.approvalCode = String(approvalCode ?? "");
  return st.strongAuth.approvalCode;
}

/**
 * @param {{ signedIn?: boolean, accountId?: string | null } | null | undefined} accountState
 * @param {ViewerCoreContainer} [coreOverride]
 * @returns {Record<string, any> | null}
 */
export function syncHostedAccountSignInIntent(accountState, coreOverride = legacyCore) {
  const st = resolveStateContainer(coreOverride);
  if (!st?.hostedLogin || typeof st.hostedLogin !== "object") return null;
  st.hostedLogin.accountSignedIn = Boolean(accountState?.signedIn);
  st.hostedLogin.accountId = accountState?.accountId || null;
  return st.hostedLogin;
}

/**
 * @param {ViewerCoreContainer} [coreOverride]
 */
export function clearLastAgencyControlResponseIntent(coreOverride = legacyCore) {
  const st = resolveStateContainer(coreOverride);
  if (!st) return;
  st.lastAgencyControlResponse = null;
}

/**
 * @param {{ goal?: string, waypoints?: string, arrival?: string }} [patch]
 * @param {ViewerCoreContainer} [coreOverride]
 * @returns {{ goal: string, waypoints: string, arrival: string }}
 */
export function updateSafeAlternativeDraftIntent(patch = {}, coreOverride = legacyCore) {
  const draft = selectSafeAlternativeDraft(coreOverride);
  if (!patch || typeof patch !== "object") return draft;
  if ("goal" in patch) draft.goal = String(patch.goal ?? "");
  if ("waypoints" in patch) draft.waypoints = String(patch.waypoints ?? "");
  if ("arrival" in patch) draft.arrival = String(patch.arrival ?? "");
  return draft;
}

const uiFocusHandoffTimers = createScopedTimerRegistry();

/**
 * @returns {boolean}
 */
export function cancelChatComposerFocusHandoffIntent() {
  return uiFocusHandoffTimers.clearNamed("focusChatComposer");
}

/**
 * Schedules a cross-surface focus handoff into the Agent Chat composer owned by
 * the L2 domain coordinator so unmounting the originating inspector card
 * (`site_beacon` / `spatial_crisis` -> `agent`) does not cancel the handoff,
 * while abandoning focus if selection moves away from the target agent before firing.
 *
 * @param {{ agentId?: string | null, delayMs?: number, selector?: string }} [options]
 * @param {ViewerCoreContainer} [coreOverride]
 */
export function scheduleChatComposerFocusHandoffIntent(
  {
    agentId = null,
    delayMs = 30,
    selector = "#viewer-focus-command-drawer #agent-chat-message, #viewer-details-panel #agent-chat-message",
  } = {},
  coreOverride = legacyCore,
) {
  return uiFocusHandoffTimers.setNamedTimeout("focusChatComposer", () => {
    const st = resolveStateContainer(coreOverride);
    if (st?.selectedKind && st.selectedKind !== "agent") return;
    if (agentId && st?.selectedId && st.selectedId !== agentId) return;
    if (typeof document === "undefined") return;
    const target = /** @type {HTMLElement | null} */ (document.querySelector(selector));
    target?.focus?.();
  }, delayMs);
}
