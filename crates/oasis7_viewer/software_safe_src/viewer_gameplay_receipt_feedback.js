import { SHARED_GAMEPLAY_I18N_CATALOG } from "./shared_gameplay_i18n_catalog.js";
import { getGameplayRecoveryScope } from "./viewer_gameplay_recovery_scope.js";
import { normalizeStructuredGameplayCode } from "./viewer_gameplay_snapshot_i18n.js";

function extractStructuredCode(source) {
  if (!source || typeof source !== "object") return null;
  const raw = String(
    source.code
      || source.rejection_code
      || source.rejectionCode
      || source.reason_code
      || source.response?.rejection_code
      || source.response?.rejectionCode
      || source.response?.reason_code
      || source.response?.code
      || "",
  ).trim();
  if (raw) return normalizeStructuredGameplayCode(raw) || raw;
  return normalizeStructuredGameplayCode(source.reason || source.response?.message || source.effect || null);
}

function extractCorrelationId(source) {
  if (!source || typeof source !== "object") return null;
  const raw = source.correlation
    || source.response?.correlation
    || source.correlation_id
    || source.response?.correlation_id
    || null;
  return typeof raw === "string" && raw.trim() ? raw.trim() : null;
}

function extractRequestId(source) {
  if (!source || typeof source !== "object") return null;
  const raw = source.requestId
    || source.request_id
    || source.response?.request_id
    || extractCorrelationId(source)
    || null;
  if (typeof raw === "string" && raw.trim()) return raw.trim();
  const nonce = source.requestAuthNonce ?? source.request_auth_nonce ?? source.response?.request_auth_nonce ?? null;
  return nonce != null ? `nonce:${nonce}` : null;
}

export function settleGameplayOriginal(account, nonce, scope, state) {
  const auth = state.auth;
  return account.settleGameplayRequest(nonce, scope).catch(error => {
    if (state.auth === auth && JSON.stringify(getGameplayRecoveryScope(state)) === JSON.stringify(scope)) state.auth.error = String(error);
    return false;
  });
}
export function recoverGameplayFeedback(snapshot, state, account, scope, clearTimer) {
  account.restoreGameplayRequest(scope);
  const result = adoptRuntimeGameplayFeedback(snapshot, state.lastGameplayActionFeedback, clearTimer);
  if (result && ["committed", "applied", "completed_advanced", "rejected", "blocked", "expired"].includes(result.stage)) {
    settleGameplayOriginal(account, result.request_auth_nonce, scope, state);
  }
}

export function matchesGameplayReply(reply, feedback) {
  return reply?.action_id === feedback.action && reply?.target_agent_id === (feedback.targetAgentId || feedback.agentId)
    && (feedback.requestAuthNonce == null || reply.request_auth_nonce === feedback.requestAuthNonce);
}
const terminalResult = stage => ["committed", "applied", "completed_advanced", "rejected", "blocked", "expired"].includes(stage);
const admissionResult = stage => ["received", "pending", "queued", "submitted"].includes(stage);

export function adoptRuntimeGameplayFeedback(snapshot, feedback, clearTimer) {
  const authoritative = matchingRuntimeGameplayFeedback(snapshot?.player_gameplay, feedback);
  if (!authoritative) return;
  // An older admission snapshot cannot undo an authenticated disposition read.
  if (terminalResult(feedback.stage) && admissionResult(authoritative.stage)) return;
  clearTimer();
  feedback.stage = authoritative.stage;
  feedback.effect = authoritative.effect;
  feedback.reason = authoritative.reason || null;
  const code = extractStructuredCode(authoritative);
  if (code) feedback.code = code;
  const requestId = extractRequestId(authoritative);
  if (requestId) feedback.requestId = requestId;
  const correlation = extractCorrelationId(authoritative);
  if (correlation) feedback.correlation = correlation;
  if (authoritative.target_agent_id) feedback.targetAgentId = authoritative.target_agent_id;
  if (authoritative.hint) feedback.hint = authoritative.hint;
  feedback.ok = ["committed", "applied", "completed_advanced"].includes(authoritative.stage);
  feedback.accepted = feedback.ok;
  return authoritative;
}

export function matchingRuntimeGameplayFeedback(gameplay, localFeedback) {
  const feedback = gameplay?.recent_feedback;
  if (!feedback || !localFeedback) return null;
  const nonceMatch = localFeedback.requestAuthNonce != null && feedback.request_auth_nonce === localFeedback.requestAuthNonce;
  const requestIdMatch = localFeedback.requestAuthNonce == null && Boolean(localFeedback.requestId)
    && (feedback.request_id === localFeedback.requestId || feedback.correlation === localFeedback.requestId);
  if (!nonceMatch && !requestIdMatch) return null;
  const targetMatch = !feedback.target_agent_id || feedback.target_agent_id === (localFeedback.targetAgentId || localFeedback.agentId);
  const actionMatch = feedback.action === `gameplay_action:${localFeedback.action}`
    || feedback.action === localFeedback.action
    || feedback.action === "world_service_intent";
  return targetMatch && actionMatch ? feedback : null;
}

export function projectGameplayReceiptFeedback(gameplay, localFeedback, intentTarget) {
    const rawRuntime = gameplay?.recent_feedback && typeof gameplay.recent_feedback === "object" ? gameplay.recent_feedback : null;
    const runtimeTargetAgentId = rawRuntime?.target_agent_id || intentTarget || null;
    const runtimeRecentFeedback = rawRuntime
      ? {
          source: "runtime",
          agentId: runtimeTargetAgentId,
          targetAgentId: runtimeTargetAgentId,
          action: rawRuntime.action || null,
          stage: rawRuntime.stage || null,
          effect: rawRuntime.effect || null,
          reason: rawRuntime.reason || null,
          code: extractStructuredCode(rawRuntime),
          requestId: extractRequestId(rawRuntime),
          correlation: extractCorrelationId(rawRuntime),
          requestAuthNonce: rawRuntime.request_auth_nonce ?? null,
          hint: rawRuntime.hint || null,
          deltaLogicalTime: Number(rawRuntime.delta_logical_time || 0),
          deltaEventSeq: Number(rawRuntime.delta_event_seq || 0),
        }
      : null;
    const localTargetAgentId = localFeedback?.kind === "gameplay_action"
      ? (Object.hasOwn(localFeedback, "agentId") ? localFeedback.agentId : localFeedback.targetAgentId ?? null)
      : null;
    const localGameplayFeedback = localFeedback?.kind === "gameplay_action"
      ? {
          source: "local_gameplay_action",
          agentId: localTargetAgentId,
          targetAgentId: localFeedback.targetAgentId ?? localTargetAgentId,
          action: localFeedback.action || null,
          stage: localFeedback.stage || null,
          effect: localFeedback.effect || null,
          reason: localFeedback.reason || null,
          code: extractStructuredCode(localFeedback),
          requestId: extractRequestId(localFeedback),
          correlation: extractCorrelationId(localFeedback),
          requestAuthNonce: localFeedback.requestAuthNonce ?? localFeedback.response?.request_auth_nonce ?? null,
          hint: localFeedback.hint || localFeedback.response?.hint || null,
          deltaLogicalTime: Number(localFeedback.deltaLogicalTime || 0),
          deltaEventSeq: Number(localFeedback.deltaEventSeq || 0),
        }
      : null;
    const sameRequest = matchingRuntimeGameplayFeedback(gameplay, localFeedback);
    const preserveTerminal = terminalResult(localFeedback?.stage) && admissionResult(runtimeRecentFeedback?.stage);
    const recentFeedback = sameRequest && runtimeRecentFeedback && !preserveTerminal
      ? {
          ...runtimeRecentFeedback,
          action: runtimeRecentFeedback.action === "world_service_intent" && localGameplayFeedback?.action
            ? localGameplayFeedback.action
            : runtimeRecentFeedback.action,
          targetAgentId: runtimeRecentFeedback.targetAgentId || localGameplayFeedback?.targetAgentId || null,
          agentId: runtimeRecentFeedback.agentId || localGameplayFeedback?.agentId || null,
          code: runtimeRecentFeedback.code || localGameplayFeedback?.code || null,
          requestId: runtimeRecentFeedback.requestId || localGameplayFeedback?.requestId || null,
          correlation: runtimeRecentFeedback.correlation || localGameplayFeedback?.correlation || null,
          requestAuthNonce: runtimeRecentFeedback.requestAuthNonce ?? localGameplayFeedback?.requestAuthNonce ?? null,
        }
      : localGameplayFeedback || runtimeRecentFeedback;
  return {runtimeRecentFeedback,localGameplayFeedback,recentFeedback};
}

export function firstClaimAwaitingOutcome(feedback) {
  return String(feedback?.action || "").replace(/^gameplay_action:/, "") === "claim_first_agent"
    && ["received", "pending", "unknown", "committed", "accepted", "submitted", "queued", "ack", "registering", "signing", "sent"].includes(feedback.stage);
}
export function gameplayExecutionStateLabel(state, locale, localeText) {
  const labels = {
    received: ["已收到请求", "Received"], pending: ["等待权威结果", "Pending"], unknown: ["结果待确认", "Result unknown"],
    accepted: ["已接受", "Accepted"], blocked: ["已阻塞", "Blocked"], completed: ["已完成", "Completed"],
    rejected: ["已拒绝", "Rejected"], expired: ["已过期", "Expired"], executing: ["执行中", "Executing"],
  };
  return localeText(locale, ...(labels[state] || labels.executing));
}

export function isClaimAction(action) {
  const norm = String(action || "").replace(/^gameplay_action:/, "");
  return norm === "claim_first_agent" || norm === "claim_starter_oc";
}

export function claimActionAwaitingSync(fb) {
  if (!fb || !isClaimAction(fb.action)) return false;
  const stage = String(fb.stage || "").trim().toLowerCase();
  return ["accepted", "submitted", "queued", "ack", "registering", "signing", "sent", "committed", "received", "pending", "unknown"].includes(stage);
}

export function resolveGameplayExecutionCause(executionState, pendingEmptyWorldClaimSync, emptyEntityBlocker, gameplay, locale, localeText) {
  const executionCauseKind = ["received", "pending", "unknown"].includes(executionState)
    ? "outcome_unconfirmed"
    : pendingEmptyWorldClaimSync
    ? "queued_for_execution"
    : emptyEntityBlocker
    ? "world_constraint"
    : gameplay?.causality_kind
    || (() => {
      if (executionState === "accepted") return "queued_for_execution";
      if (executionState === "rejected") return "request_rejected";
      if (executionState === "blocked") return "world_constraint";
      if (executionState === "completed") return "goal_progressed";
      return null;
    })();

  const causalityPair = executionCauseKind
    ? SHARED_GAMEPLAY_I18N_CATALOG.causalityLabels[executionCauseKind]
    : null;
  const executionCauseLabel = causalityPair
    ? localeText(locale, causalityPair[0], causalityPair[1])
    : null;

  return { executionCauseKind, executionCauseLabel };
}

export function buildParticipantEntryRouting({
  auth,
  hostedAccess,
  runtimeConfig,
  modelAgents,
  availableActions,
  recentFeedback,
  recentStructuredReason,
  recentStage,
  recentFeedbackRejectedOrExpired,
  recentFeedbackPendingOrUnknown,
  locale,
  localeText,
}) {
  const canonicalEntryConfigured = Boolean(runtimeConfig?.browserGameClient);
  const canonicalParticipantMode = Boolean(
    canonicalEntryConfigured
    || runtimeConfig?.deploymentMode === "hosted_public_join"
    || hostedAccess?.deployment_mode === "hosted_public_join"
    || auth?.source === "hosted_account_cookie",
  );
  const hostAdvertisesClaimFirstAgent = availableActions.some((action) => action.actionId === "claim_first_agent" && !action.disabledReason);
  const isAuthenticatedUnbound = Boolean(
    auth?.available
    && !auth?.boundAgentId
    && (auth?.runtimeStatus === "registered_unbound" || canonicalParticipantMode),
  );
  // Only suppress legacy starter-agent-0 claim in canonical/hosted deployments.
  // Noncanonical local worlds explicitly support binding an existing unclaimed starter-agent-0.
  const suppressLegacyStarterClaim = Boolean(
    !auth?.boundAgentId && canonicalParticipantMode,
  );
  const filteredActions = suppressLegacyStarterClaim
    ? availableActions.filter((action) => !(
      action.actionId === "claim_first_agent"
      && (!action.targetAgentId || action.targetAgentId === "starter-agent-0")
    ))
    : availableActions;
  const participantEntryState = (() => {
    if (auth?.available && auth?.boundAgentId && auth?.runtimeStatus === "registered" && !auth?.controlLostAgentId && !auth?.revokeReason) {
      return "bound";
    }
    if (recentFeedbackRejectedOrExpired && (
      isClaimAction(recentFeedback?.action)
      || ["agent_already_exists", "participant_entry_required", "world_service_intent_expired", "action_rejected"].includes(recentStructuredReason?.code || recentFeedback?.code)
    )) {
      return "rejected";
    }
    if (recentFeedbackPendingOrUnknown || auth?.registrationStatus === "registering" || auth?.syncInFlight === true) {
      return "pending";
    }
    if (isAuthenticatedUnbound || Boolean(auth?.controlLostAgentId || auth?.revokeReason)) {
      return "recovery_required";
    }
    return null;
  })();
  const active = Boolean(
    participantEntryState
    && participantEntryState !== "bound"
    && (canonicalParticipantMode || (isAuthenticatedUnbound && !hostAdvertisesClaimFirstAgent)),
  );
  const participantEntry = participantEntryState
    ? {
        active,
        state: participantEntryState,
        canonicalSurfaceId: "viewer-canonical-participant-entry",
        boundAgentId: auth?.boundAgentId || null,
        label: ({
          pending: localeText(locale, "参与者入场待确认", "Participant Entry Pending"),
          bound: localeText(locale, "参与者已绑定", "Participant Bound"),
          recovery_required: localeText(locale, "需要参与者入场或归属恢复", "Participant Entry / Recovery Required"),
          rejected: localeText(locale, "旧入场或认领被拒绝", "Entry / Claim Rejected"),
        })[participantEntryState],
        summary: ({
          pending: localeText(locale, "正在核对参与者登记或权威归属结果；请等待权威回执，不要把未知结果当作新请求重发。", "Participant admission or authoritative ownership lookup is pending; wait for the authoritative result and do not resend as a fresh request."),
          bound: localeText(locale, `权威绑定已恢复：当前可控个人 Agent 为 ${auth?.boundAgentId || "-"}。`, `Authoritative binding confirmed: personal Agent ${auth?.boundAgentId || "-"} is ready to command.`),
          recovery_required: localeText(locale, "请通过正式参与者入口核对账号身份：新账号将获取独立 participant:<id>，已有账号将恢复原归属绑定。", "Use the canonical participant entry to verify your account: new accounts obtain an independent participant:<id> and returning accounts recover their existing binding."),
          rejected: recentStructuredReason?.message || localeText(locale, "旧首次认领已被权威运行时拒绝；请改用正式参与者入口获取独立 participant:<id> 或恢复已有绑定。", "Legacy first-agent claim was rejected by the authoritative runtime; use canonical participant entry to obtain an independent participant:<id> or recover your existing binding."),
        })[participantEntryState],
        nextStep: ({
          pending: localeText(locale, "等待并核对原参与者登记/玩法请求的权威结果；切勿重复提交。", "Wait for and inspect the original participant admission or gameplay request's authoritative outcome; do not resubmit."),
          bound: localeText(locale, `已恢复个人 Agent ${auth?.boundAgentId || ""}，可以直接进入指挥面板。`, `Personal Agent ${auth?.boundAgentId || ""} is bound; proceed to the command surface.`),
          recovery_required: localeText(locale, "前往「正式参与者入场与归属恢复」核对账号身份：新账号自动分配独立 participant:<id>，已有账号恢复原绑定。", "Open Canonical Participant Entry & Ownership Recovery to verify your account: new accounts get an independent participant:<id> and returning accounts recover their existing binding."),
          rejected: recentStructuredReason?.hint || localeText(locale, "前往「正式参与者入场与归属恢复」完成入场登记或归属恢复，不要再提交 starter-agent-0 首次认领。", "Open Canonical Participant Entry & Ownership Recovery to complete admission or recover your binding instead of submitting legacy starter-agent-0 claim."),
        })[participantEntryState],
        ctaLabel: ({
          pending: localeText(locale, "查看参与者入场与回执状态 →", "Inspect Participant Entry & Receipt →"),
          bound: localeText(locale, "进入指挥面板 →", "Open Command Surface →"),
          recovery_required: localeText(locale, "进入参与者入场 / 归属恢复 →", "Open Participant Entry / Recovery →"),
          rejected: localeText(locale, "改用正式参与者入口 →", "Use Canonical Participant Entry →"),
        })[participantEntryState],
      }
    : null;
  return { availableActions: filteredActions, participantEntry };
}

export function buildRecentIntentReceipt({
  isGoalAffectingRecentFeedback,
  recentFeedback,
  recentStage,
  recentFeedbackRejectedOrExpired,
  recentFeedbackPendingOrUnknown,
  recentStructuredReason,
}) {
  if (!isGoalAffectingRecentFeedback || !(recentFeedbackRejectedOrExpired || recentFeedbackPendingOrUnknown || ["accepted", "ack", "committed"].includes(recentStage))) {
    return null;
  }
  return {
    action: recentFeedback.action || null,
    targetAgentId: recentFeedback.targetAgentId || recentFeedback.agentId || null,
    requestId: recentFeedback.requestId || null,
    correlation: recentFeedback.correlation || null,
    requestAuthNonce: recentFeedback.requestAuthNonce ?? null,
    stage: recentStage,
    code: recentStructuredReason?.code || recentFeedback.code || null,
    reason: recentStructuredReason?.message || recentFeedback.reason || null,
    effect: recentFeedback.effect || null,
    hint: recentFeedback.hint || recentStructuredReason?.hint || null,
  };
}

export function resolveGameplayBlockerLabel(resolvedBlockerKind, locale, localeText, localizeStructuredGameplayReason) {
  const structuredBlocker = localizeStructuredGameplayReason(resolvedBlockerKind, locale);
  if (structuredBlocker) return structuredBlocker.label;
  const labels = {
    material_shortage: ["缺料", "Missing Material"],
    power_shortage: ["缺电", "Missing Power"],
    governance_gate: ["治理限制", "Governance Restriction"],
    no_progress: ["没有前进", "No Forward Progress"],
    llm_required: ["缺少玩法能力", "Missing Gameplay Capability"],
    runtime_sync_unavailable: ["运行时同步不可用", "Runtime Sync Unavailable"],
    execution_world_not_ready: ["执行世界未就绪", "Execution World Not Ready"],
    runtime_snapshot_empty_entities: ["认领第一个 Agent", "Claim the first Agent"],
    gameplay_request_pending: ["等待权威回执", "Awaiting Authoritative Receipt"],
    outcome_unconfirmed: ["结果待确认", "Result Unconfirmed"],
    industrial_termination: ["工业作业已终止", "Industrial job terminated"],
    industrial_terminal: ["工业产出终端受阻", "Industrial output terminal blocked"],
    product_validation: ["产品验证失败", "Product validation failed"],
    product_validation_rejected: ["产品验证失败", "Product validation failed"],
  };
  if (labels[resolvedBlockerKind]) return localeText(locale, ...labels[resolvedBlockerKind]);
  return resolvedBlockerKind ? localeText(locale, "当前阻塞", "Current blocker") : null;
}

export function resolveGameplayExecutionSummary(executionState, executionCauseKind, recentStructuredReason, locale, localeText) {
  if (executionCauseKind === "agent_override") {
    return localeText(locale, "本次目标已推动世界继续前进，但执行它的 Agent 最终采用了另一条被允许的计划。", "This goal still advanced the world, but the acting agent finished it through a different allowed plan.");
  }
  if (executionState === "expired") {
    return recentStructuredReason?.message || localeText(locale, "最新玩法意图已过期，未在有效期内提交生效；请刷新快照核对状态后再决定下一步。", "The latest gameplay intent expired before commit; refresh the snapshot and verify state before taking the next step.");
  }
  if (executionState === "rejected") {
    return recentStructuredReason?.message || localeText(locale, "最新请求在执行前被拒绝，需要先修正请求本身或权限/模式前提。", "The latest request was rejected before execution; fix the request itself or its permission/mode prerequisites first.");
  }
  const map = {
    received: ["请求结果尚未确认；请回读原请求的权威结果，不要重复提交。", "The original request outcome is unconfirmed; read its authoritative result before submitting again."],
    pending: ["请求结果尚未确认；请回读原请求的权威结果，不要重复提交。", "The original request outcome is unconfirmed; read its authoritative result before submitting again."],
    unknown: ["请求结果尚未确认；请回读原请求的权威结果，不要重复提交。", "The original request outcome is unconfirmed; read its authoritative result before submitting again."],
    accepted: ["最新一条目标相关指令已经入队，正在等待已确认世界变化或后续回执。", "The latest goal-affecting command is queued and waiting for committed world delta or follow-up feedback."],
    blocked: ["当前目标没有继续推进，主要原因已经被归入可修复的阻塞分类。", "The current goal is not moving forward; the primary reason is now grouped into a repairable blocker taxonomy."],
    completed: ["当前目标最近一次执行已经产生世界级结果，可以决定是继续放大、恢复，还是切到下一条主线。", "The current goal's latest execution already produced a world-level result; you can now amplify it, recover it, or pivot to the next line."],
  };
  return localeText(locale, ...(map[executionState] || ["当前目标正在执行中，先盯住状态机、主因果和下一步，再决定是否继续推进。", "The current goal is executing; read the state machine, primary causality, and next step before pushing again."]));
}

export function resolveControlProofSummary(matchingReceipt, receipt, recentIntentReceipt, locale, localeText) {
  if (recentIntentReceipt && ["rejected", "error"].includes(recentIntentReceipt.stage)) {
    return recentIntentReceipt.reason || localeText(locale, "最近玩法意图在执行前被权威运行时拒绝；请核对拒绝原因与恢复路径。", "Latest gameplay intent was rejected by the authoritative runtime before execution; review the reason and recovery path.");
  }
  if (recentIntentReceipt && recentIntentReceipt.stage === "expired") {
    return recentIntentReceipt.reason || localeText(locale, "最近玩法意图已过期，未在有效期内提交生效。", "Latest gameplay intent expired before commit.");
  }
  if (recentIntentReceipt && ["pending", "received", "unknown", "sent", "queued", "submitted"].includes(recentIntentReceipt.stage)) {
    return recentIntentReceipt.effect || localeText(locale, "已记录最近玩法意图，正在等待权威结果回执；请勿重复提交。", "Latest gameplay intent recorded and awaiting authoritative outcome; do not resubmit.");
  }
  if (matchingReceipt && receipt.disposition === "applied" && Array.isArray(receipt.domain_event_refs) && receipt.domain_event_refs.some((ref) => Number.isSafeInteger(ref) && ref >= 0)) {
    return localeText(locale, "权威回执已提交世界效果；Agent 预测仍需与实际结果核对。", "An authoritative receipt committed a world effect; compare the Agent prediction with the actual result.");
  }
  if (matchingReceipt && receipt.disposition === "not_applied") {
    return localeText(locale, "权威回执记录世界效果未生效；请读取原因与下一步。", "An authoritative receipt records no applied world effect; read the reason and next step.");
  }
  if (recentIntentReceipt) {
    return recentIntentReceipt.effect || localeText(locale, "已记录最近玩法意图，正在等待权威结果回执；请勿重复提交。", "Latest gameplay intent recorded and awaiting authoritative outcome; do not resubmit.");
  }
  return localeText(locale, "详细因果回执尚不可用；接受意图或 Agent 预测不证明世界效果。", "Detailed causal receipt unavailable; accepted intent or Agent prediction does not prove a world effect.");
}
