import * as legacyCore from "../legacy_core.js";
import { createScopedTimerRegistry } from "../runtime_primitives/scoped_timers_primitive.js";

// Re-export legacy_core capabilities through the L2 domain facade so L3 (.jsx)
// views never couple directly to `./legacy_core.js` while Vitest mocks on
// `./legacy_core.js` continue to intercept cleanly.
export * from "../legacy_core.js";

function resolveStateContainer(coreOverride = legacyCore) {
  const candidate = coreOverride && typeof coreOverride === "object" ? coreOverride : legacyCore;
  return candidate?.state && typeof candidate.state === "object" ? candidate.state : null;
}

export function selectViewerState(coreOverride = legacyCore) {
  return resolveStateContainer(coreOverride);
}

export function selectViewerSnapshot(coreOverride = legacyCore) {
  return resolveStateContainer(coreOverride)?.snapshot || null;
}

export function selectPlayerGameplay(coreOverride = legacyCore) {
  return selectViewerSnapshot(coreOverride)?.player_gameplay || null;
}

export function selectViewerAuth(coreOverride = legacyCore) {
  return resolveStateContainer(coreOverride)?.auth || null;
}

export function selectHostedLoginState(coreOverride = legacyCore) {
  return resolveStateContainer(coreOverride)?.hostedLogin || null;
}

export function selectSelectedTarget(coreOverride = legacyCore) {
  const st = resolveStateContainer(coreOverride);
  if (!st) return { kind: null, id: null, object: null };
  return {
    kind: st.selectedKind ?? null,
    id: st.selectedId ?? null,
    object: st.selectedObject ?? null,
  };
}

export function selectChatDraft(coreOverride = legacyCore) {
  const st = resolveStateContainer(coreOverride);
  return st?.chatDraft && typeof st.chatDraft === "object"
    ? st.chatDraft
    : { message: "", dirty: false, riskPosture: null, candidateGuardrails: null };
}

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

export function selectAgentPromptProfile(agentId, coreOverride = legacyCore) {
  if (!agentId) return null;
  return selectViewerSnapshot(coreOverride)?.model?.agent_prompt_profiles?.[agentId] || null;
}

export function selectAuthorityEpoch(coreOverride = legacyCore) {
  return resolveStateContainer(coreOverride)?.viewerProtocol?.authorityEpoch ?? null;
}

export function selectSafeAlternativeState(coreOverride = legacyCore) {
  return resolveStateContainer(coreOverride)?.safeAlternative || null;
}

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

export function updateStrongAuthApprovalCodeIntent(approvalCode, coreOverride = legacyCore) {
  const st = resolveStateContainer(coreOverride);
  if (!st) return "";
  if (!st.strongAuth || typeof st.strongAuth !== "object") {
    st.strongAuth = { approvalCode: "" };
  }
  st.strongAuth.approvalCode = String(approvalCode ?? "");
  return st.strongAuth.approvalCode;
}

export function syncHostedAccountSignInIntent(accountState, coreOverride = legacyCore) {
  const st = resolveStateContainer(coreOverride);
  if (!st?.hostedLogin || typeof st.hostedLogin !== "object") return null;
  st.hostedLogin.accountSignedIn = Boolean(accountState?.signedIn);
  st.hostedLogin.accountId = accountState?.accountId || null;
  return st.hostedLogin;
}

export function clearLastAgencyControlResponseIntent(coreOverride = legacyCore) {
  const st = resolveStateContainer(coreOverride);
  if (!st) return;
  st.lastAgencyControlResponse = null;
}

export function updateSafeAlternativeDraftIntent(patch = {}, coreOverride = legacyCore) {
  const draft = selectSafeAlternativeDraft(coreOverride);
  if (!patch || typeof patch !== "object") return draft;
  if ("goal" in patch) draft.goal = String(patch.goal ?? "");
  if ("waypoints" in patch) draft.waypoints = String(patch.waypoints ?? "");
  if ("arrival" in patch) draft.arrival = String(patch.arrival ?? "");
  return draft;
}

const uiFocusHandoffTimers = createScopedTimerRegistry();

export function cancelChatComposerFocusHandoffIntent() {
  return uiFocusHandoffTimers.clearNamed("focusChatComposer");
}

/**
 * Schedules a cross-surface focus handoff into the Agent Chat composer owned by
 * the L2 domain coordinator so unmounting the originating inspector card
 * (`site_beacon` / `spatial_crisis` -> `agent`) does not cancel the handoff,
 * while abandoning focus if selection moves away from the target agent before firing.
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
    document.querySelector(selector)?.focus?.();
  }, delayMs);
}
