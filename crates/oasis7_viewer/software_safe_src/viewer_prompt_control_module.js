import { LEGACY_VIEWER_AUTH_BOOTSTRAP_SOURCE } from "./software_safe_constants.js";

export function canRegisterTrustedLocalPrompt(state) {
  return state.hostedAccess?.deployment_mode === "trusted_local_only"
    && state.auth?.available === true && state.auth.source === LEGACY_VIEWER_AUTH_BOOTSTRAP_SOURCE;
}

export function promptProtocolGate(state) {
  const protocol = state.viewerProtocol;
  if (protocol?.negotiated !== true) {
    return { code: "prompt_protocol_negotiating", reason: "Waiting for the current Viewer connection to confirm prompt support." };
  }
  if (!Number.isSafeInteger(protocol.version) || protocol.version < 2
    || !Array.isArray(protocol.capabilities) || !protocol.capabilities.includes("prompt_control_result_v1")) {
    return { code: "prompt_protocol_unsupported", reason: "Preview, Apply and Rollback require prompt results on the current Viewer connection." };
  }
  if (typeof protocol.authorityEpoch !== "string" || !protocol.authorityEpoch.trim()) {
    return { code: "prompt_authority_epoch_unavailable", reason: "Waiting for a runtime authority epoch on the current Viewer connection." };
  }
  return null;
}

const PROMPT_RESULT_STATUSES = new Set(["accepted", "applied", "stale", "rejected", "blocked"]);
const TERMINAL_PROMPT_STAGES = new Set(["applied", "stale", "rejected", "blocked"]);

export function createViewerPromptControlModule({
  assertPromptFeedbackActive,
  buildAuthEnvelope,
  buildPromptControlSigningPayload,
  clearPendingPromptControlAckTimer,
  clearPendingSessionRegisterWaiter,
  clone,
  createSemanticFeedback,
  ensureHostedPlayerAuthAvailable,
  ensureRegisteredPlayerSession,
  nextAuthNonce,
  onControlLost,
  render,
  requestSnapshotSafe,
  selectedAgentId,
  selectedAgentPromptProfile,
  signAuthPayload,
  state,
}) {
  let pendingAuthoritativeRefresh = null;

  function resetForConnection() {
    pendingAuthoritativeRefresh = null;
    state.viewerProtocol = {
      negotiated: false,
      version: null,
      capabilities: [],
      authorityEpoch: null,
    };
    state.auth.authorityEpoch = null;
    state.auth.bindingEpoch = null;
    state.auth.sessionEpoch = null;
  }

  function handleHelloAck(message) {
    state.viewerProtocol.negotiated = true;
    state.viewerProtocol.version = Number.isSafeInteger(message.version) ? message.version : 1;
    state.viewerProtocol.capabilities = Array.isArray(message.capabilities)
      ? message.capabilities.filter((value) => typeof value === "string" && value.length > 0)
      : [];
    state.viewerProtocol.authorityEpoch = state.viewerProtocol.capabilities.includes("prompt_control_result_v1")
      && typeof message.authority_epoch === "string"
      ? message.authority_epoch.trim() || null : null;
    state.auth.authorityEpoch = state.viewerProtocol.authorityEpoch;
  }

  function readinessError(agentId, { allowTrustedLocalRegistration = false } = {}) {
    const gate = promptProtocolGate(state);
    if (gate) return gate.reason;
    if (!(allowTrustedLocalRegistration && canRegisterTrustedLocalPrompt(state))) {
      if (state.auth.registrationStatus !== "registered" || !Number.isSafeInteger(state.auth.sessionEpoch)) {
        return "prompt control is waiting for a current registered player session";
      }
      if (String(state.auth.boundAgentId || "").trim() !== String(agentId || "").trim() || !Number.isSafeInteger(state.auth.bindingEpoch)) {
        return "prompt control is waiting for a current Agent binding recovery ack";
      }
    }
    if (!Number.isSafeInteger(Number(selectedAgentPromptProfile()?.version))) {
      return "prompt control is waiting for the authorized prompt version";
    }
    return null;
  }

  function attachIdentity(request) {
    const error = readinessError(request.agent_id);
    if (error) throw new Error(error);
    request.session_epoch = Number(state.auth.sessionEpoch);
    request.binding_epoch = Number(state.auth.bindingEpoch);
    request.expected_authority_epoch = String(state.viewerProtocol.authorityEpoch || "").trim();
    return request;
  }

  async function buildAuthProof(mode, request, auth) {
    const nonce = nextAuthNonce();
    request.nonce = nonce;
    const payload = buildPromptControlSigningPayload(mode, request, auth);
    const signingPayload = buildAuthEnvelope(payload);
    return {
      scheme: "ed25519",
      player_id: auth.playerId,
      public_key: auth.publicKey,
      nonce,
      signature: await signAuthPayload(signingPayload, auth),
    };
  }

  function draftValuesForRequest(request) {
    const valueForPatch = (patch, fallback) => patch?.mode === "clear"
      ? ""
      : patch?.mode === "set" ? String(patch.value || "") : String(fallback || "");
    return {
      agentId: String(request?.agent_id || "").trim(),
      systemPrompt: valueForPatch(request?.system_prompt_override, state.promptDraft.systemPrompt),
      shortTermGoal: valueForPatch(request?.short_term_goal_override, state.promptDraft.shortTermGoal),
      longTermGoal: valueForPatch(request?.long_term_goal_override, state.promptDraft.longTermGoal),
    };
  }

  function reconcilePendingAuthoritativeRefresh(snapshot) {
    const pending = pendingAuthoritativeRefresh;
    if (!pending) return false;
    const profile = snapshot?.model?.agent_prompt_profiles?.[pending.agentId];
    const version = Number(profile?.version);
    if (!Number.isFinite(version) || version < pending.version) return false;
    pendingAuthoritativeRefresh = null;
    if (selectedAgentId() !== pending.agentId) return false;
    const submitted = pending.submittedDraft;
    const draftChangedAfterSubmit = state.promptDraft.dirty && submitted && (
      String(state.promptDraft.systemPrompt || "") !== String(submitted.systemPrompt || "")
      || String(state.promptDraft.shortTermGoal || "") !== String(submitted.shortTermGoal || "")
      || String(state.promptDraft.longTermGoal || "") !== String(submitted.longTermGoal || "")
    );
    return !draftChangedAfterSubmit;
  }

  async function refreshBinding() {
    const agentId = String(state.auth.boundAgentId || selectedAgentId() || "").trim();
    if (!agentId) return { ok: false, reason: "prompt control recovery requires a selected Agent" };
    await ensureHostedPlayerAuthAvailable();
    if (!state.auth.available) {
      return { ok: false, reason: state.auth.error || "player session auth is unavailable" };
    }
    pendingAuthoritativeRefresh = null;
    state.auth.sessionEpoch = null;
    state.auth.bindingEpoch = null;
    state.auth.registrationStatus = "issued";
    state.auth.runtimeStatus = "recovery_pending_binding";
    state.auth.syncInFlight = false;
    state.auth.recoveryErrorCode = null;
    state.auth.recoveryErrorMessage = null;
    state.auth.error = null;
    state.auth.pendingRequestedAgentId = agentId;
    render();
    try {
      await ensureRegisteredPlayerSession(agentId);
      requestSnapshotSafe();
      render();
      return { ok: true, agentId, sessionEpoch: state.auth.sessionEpoch, bindingEpoch: state.auth.bindingEpoch };
    } catch (error) {
      state.auth.recoveryErrorCode = "prompt_binding_refresh_failed";
      state.auth.recoveryErrorMessage = String(error);
      state.auth.error = String(error);
      render();
      return { ok: false, agentId, reason: String(error) };
    }
  }

  // Duplicate or late results for an already settled request must not re-enter
  // the ack/error path: an applied request may not trigger a second snapshot
  // refresh, version advance or visible feedback rewrite. A locally timed-out
  // request is different: it carries no authoritative response yet, so its
  // correlated server ack/error must still be allowed to settle the feedback.
  function settledRequest(pending, requestId) {
    return TERMINAL_PROMPT_STAGES.has(String(pending?.stage || ""))
      && requestId != null
      && requestId === pending?.requestId
      && pending?.response != null;
  }

  function handleAck(ack) {
    const feedback = state.lastPromptFeedback;
    const resultStatus = String(ack?.status || "").trim().toLowerCase();
    if (!feedback?.requestId || ack?.request_id !== feedback.requestId
      || feedback.requestAuthNonce == null || ack.request_auth_nonce !== feedback.requestAuthNonce
      || ack.agent_id !== feedback.agentId || !PROMPT_RESULT_STATUSES.has(resultStatus)
      || settledRequest(feedback, ack.request_id)) return;
    if (feedback.action === "prompt_preview" && (ack.preview !== true || ack.operation !== "apply"
      || resultStatus !== "accepted" || promptProtocolGate(state)
      || ack.authority_epoch !== state.viewerProtocol.authorityEpoch
      || ack.session_epoch !== state.auth.sessionEpoch || ack.binding_epoch !== state.auth.bindingEpoch)) return;
    clearPendingPromptControlAckTimer();
    feedback.stage = resultStatus;
    feedback.ok = resultStatus === "accepted" || resultStatus === "applied";
    feedback.accepted = feedback.ok;
    feedback.reason = ack.reason_code || null;
    feedback.effect = `prompt ${resultStatus}; request=${ack.request_id}`;
    feedback.response = clone(ack);
    if (resultStatus === "applied" && !ack.preview) {
      const version = Number(ack?.version);
      if (Number.isFinite(version)) {
        pendingAuthoritativeRefresh = {
          agentId: String(ack?.agent_id || feedback.agentId || "").trim(),
          requestId: ack?.request_id || feedback.requestId || null,
          version,
          submittedDraft: feedback.submittedDraft || null,
        };
        requestSnapshotSafe();
      }
    }
  }

  function handleError(error) {
    const pending = state.lastPromptFeedback;
    if (!pending || (pending.requestAuthNonce != null && error?.request_auth_nonce !== pending.requestAuthNonce)
      || (error?.agent_id != null && error.agent_id !== pending.agentId)
      || (pending.requestId != null && error?.request_id !== pending.requestId)) return;
    if (settledRequest(pending, error?.request_id)) return;
    clearPendingPromptControlAckTimer();
    const controlLost = String(error?.code || error?.reason_code || "").trim().toLowerCase() === "agent_control_forbidden"
      || String(error?.code || error?.reason_code || "").trim().toLowerCase() === "control_lost";
    const feedback = state.lastPromptFeedback || createSemanticFeedback("prompt", "prompt_error", error?.agent_id || selectedAgentId());
    const status = String(error?.status || "").trim().toLowerCase();
    const reasonCode = String(error?.reason_code || error?.code || "").trim().toLowerCase();
    const hidden = String(error?.value_visibility || "").trim().toLowerCase() === "hidden";
    const enhanced = !!status || !!error?.request_id || !!error?.reason_code || hidden;
    const normalizedStatus = PROMPT_RESULT_STATUSES.has(status)
      ? status
      : reasonCode === "version_conflict"
        ? "stale"
      : reasonCode === "request_id_conflict"
        ? "rejected"
        : controlLost || (enhanced && hidden) ? "blocked" : "error";
    feedback.stage = normalizedStatus;
    feedback.ok = normalizedStatus === "accepted" || normalizedStatus === "applied";
    feedback.accepted = feedback.ok;
    feedback.reason = error?.reason_code || error?.code || error?.message || "prompt control failed";
    feedback.effect = enhanced ? `prompt ${normalizedStatus}` : error?.code || "prompt control error";
    if (error?.request_id) feedback.requestId = error.request_id;
    feedback.response = controlLost && onControlLost
      ? onControlLost(error?.agent_id || feedback.agentId || selectedAgentId())
      : clone(error);
    if (feedback.response && !feedback.response.status && ["stale", "rejected"].includes(normalizedStatus)) {
      feedback.response.status = normalizedStatus;
    }
    state.lastPromptFeedback = feedback;
  }

  return {
    attachIdentity,
    buildAuthProof,
    draftValuesForRequest,
    handleAck,
    handleError,
    handleHelloAck,
    readinessError,
    reconcilePendingAuthoritativeRefresh,
    refreshBinding,
    resetForConnection,
    clearPendingAuthoritativeRefresh() {
      pendingAuthoritativeRefresh = null;
    },
  };
}
