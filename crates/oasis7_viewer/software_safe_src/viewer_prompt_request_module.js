import { authConnectionGeneration } from "./viewer_auth_session_module.js";
import { promptProtocolGate } from "./viewer_prompt_control_module.js";
import { isHostedPublicJoinDeploymentMode } from "./software_safe_constants.js";
import { sendGuardedJson } from "./transport_session/guarded_ws_sender.js";

export function createViewerPromptRequestModule({
  state,
  getViewerPromptControlModule,
  semanticActionOverallTimeoutMs,
  selectedAgentId,
  selectedAgentPromptProfile,
  currentBoundAgentControlError,
  promptControlReadinessError,
  attachPromptControlIdentity,
  promptDraftValuesForRequest,
  nextRequestId,
  createSemanticFeedback,
  snapshotSemanticFeedback,
  enqueueSemanticCommand,
  ensureHostedPlayerAuthAvailable,
  assertPromptFeedbackActive,
  assertSemanticCapability,
  ensureRegisteredPlayerSession,
  requestHostedStrongAuthGrant,
  buildPromptControlAuthProof,
  sendJson,
  schedulePromptControlAckTimeout,
  acceptRuntimeAckIdentity,
  render,
}) {
  function promptPatchFromDraft(currentValue, draftValue) {
    const current = currentValue == null ? "" : String(currentValue);
    const draft = String(draftValue ?? "");
    if (draft === current) return { mode: "unchanged" };
    if (draft.length === 0) return currentValue == null ? { mode: "unchanged" } : { mode: "clear" };
    return { mode: "set", value: draft };
  }

  function buildPromptRequestFromDraft(agentId, draftOverrides) {
    const currentProfile = selectedAgentPromptProfile();
    if (!agentId || !currentProfile) throw new Error("select an agent before editing prompt overrides");
    return {
      agent_id: agentId,
      request_id: `pc-${String(nextRequestId()).padStart(8, "0")}`,
      player_id: state.auth.playerId,
      public_key: state.auth.publicKey,
      expected_version: Number(currentProfile.version || 0),
      updated_by: state.auth.playerId,
      system_prompt_override: promptPatchFromDraft(currentProfile.system_prompt_override, draftOverrides.systemPrompt),
      short_term_goal_override: promptPatchFromDraft(currentProfile.short_term_goal_override, draftOverrides.shortTermGoal),
      long_term_goal_override: promptPatchFromDraft(currentProfile.long_term_goal_override, draftOverrides.longTermGoal),
    };
  }

  function encodePromptRequestForJson(request) {
    const encodePatch = (patch) => {
      if (!patch || patch.mode === "unchanged") return undefined;
      if (patch.mode === "clear") return null;
      return patch.value;
    };
    return {
      agent_id: request.agent_id,
      player_id: request.player_id,
      request_id: request.request_id,
      session_epoch: request.session_epoch,
      binding_epoch: request.binding_epoch,
      expected_authority_epoch: request.expected_authority_epoch,
      public_key: request.public_key,
      expected_version: request.expected_version,
      updated_by: request.updated_by,
      system_prompt_override: encodePatch(request.system_prompt_override),
      short_term_goal_override: encodePatch(request.short_term_goal_override),
      long_term_goal_override: encodePatch(request.long_term_goal_override),
    };
  }

  function buildPromptRollbackRequest(agentId, toVersion) {
    const profile = selectedAgentPromptProfile();
    const targetVersion = Number(toVersion);
    if (!agentId || !profile) throw new Error("select an agent before rolling back prompt overrides");
    if (!Number.isInteger(targetVersion) || targetVersion < 0) {
      throw new Error("prompt rollback requires integer toVersion >= 0");
    }
    return {
      agent_id: agentId,
      request_id: `pc-${String(nextRequestId()).padStart(8, "0")}`,
      player_id: state.auth.playerId,
      public_key: state.auth.publicKey,
      to_version: targetVersion,
      expected_version: Number(profile.version || 0),
      updated_by: state.auth.playerId,
    };
  }

  function sendPromptControl(mode, payload = null) {
    const normalizedMode = String(mode || "").trim().toLowerCase();
    if (!["preview", "apply", "rollback"].includes(normalizedMode)) {
      return { ok: false, reason: "prompt control mode must be preview, apply, or rollback" };
    }
    const selectedId = selectedAgentId();
    const agentId = String(payload?.agentId || payload?.agent_id || selectedId || "");
    if (!agentId) return { ok: false, reason: "prompt control requires a selected agent or explicit agentId" };
    const controlError = currentBoundAgentControlError(agentId, "prompt_control");
    if (controlError) return { ok: false, reason: controlError };
    const protocolBlocker = promptProtocolGate(state);
    if (protocolBlocker) return { ok: false, reason: protocolBlocker.reason };
    const hostedAtSubmission = isHostedPublicJoinDeploymentMode(state.hostedAccess?.deployment_mode);
    const submissionGeneration = authConnectionGeneration();
    const submissionAuthority = state.viewerProtocol?.authorityEpoch;
    function assertCurrentProtocol() {
      const hosted = isHostedPublicJoinDeploymentMode(state.hostedAccess?.deployment_mode);
      const blocker = promptProtocolGate(state);
      if (blocker) throw new Error(blocker.reason);
      if (hostedAtSubmission !== hosted || submissionGeneration !== authConnectionGeneration()
        || submissionAuthority !== state.viewerProtocol?.authorityEpoch) {
        throw new Error("Prompt authority changed before the request was sent.");
      }
    }
    const protocolError = promptControlReadinessError(agentId, { allowTrustedLocalRegistration: true });
    if (protocolError) return { ok: false, reason: protocolError };
    let request;
    try {
      if (normalizedMode === "rollback") {
        const currentVersion = Number(state.promptDraft.currentVersion || selectedAgentPromptProfile()?.version || 0);
        const fallbackVersion = Math.max(0, currentVersion - 1);
        const toVersion = payload?.toVersion ?? payload?.to_version ?? fallbackVersion;
        request = buildPromptRollbackRequest(agentId, toVersion);
      } else {
        request = buildPromptRequestFromDraft(agentId, {
          systemPrompt: payload?.systemPrompt ?? payload?.system_prompt_override ?? state.promptDraft.systemPrompt,
          shortTermGoal: payload?.shortTermGoal ?? payload?.short_term_goal_override ?? state.promptDraft.shortTermGoal,
          longTermGoal: payload?.longTermGoal ?? payload?.long_term_goal_override ?? state.promptDraft.longTermGoal,
        });
      }
    } catch (error) {
      return { ok: false, reason: String(error) };
    }

    function assertCurrentBinding() {
      if (request.session_epoch !== state.auth.sessionEpoch || request.binding_epoch !== state.auth.bindingEpoch
        || request.agent_id !== state.auth.boundAgentId || request.player_id !== state.auth.playerId
        || request.public_key !== state.auth.publicKey) {
        throw new Error("Prompt Agent binding changed before the request was sent.");
      }
    }
    const createdFeedback = createSemanticFeedback("prompt", `prompt_${normalizedMode}`, agentId, {
      effect: "queued for signing and send",
      toVersion: request.to_version ?? null,
      requestId: request.request_id,
    });
    state.lastPromptFeedback = createdFeedback;
    const feedback = state.lastPromptFeedback;
    enqueueSemanticCommand({
      kind: "prompt",
      feedback,
      timeoutMs: semanticActionOverallTimeoutMs,
      execute: async () => {
        assertCurrentProtocol();
        await ensureHostedPlayerAuthAvailable();
        assertPromptFeedbackActive(feedback);
        assertCurrentProtocol();
        assertSemanticCapability("prompt_control");
        feedback.stage = "registering"; feedback.effect = "registering player session"; render();
        await ensureRegisteredPlayerSession(agentId, { requireBindingEpoch: true });
        assertPromptFeedbackActive(feedback);
        assertCurrentProtocol();
        attachPromptControlIdentity(request);
        let strongAuthGrant = null;
        if (isHostedPublicJoinDeploymentMode(state.hostedAccess?.deployment_mode)) {
          feedback.stage = "authorizing"; feedback.effect = "requesting backend strong-auth grant"; render();
          strongAuthGrant = await requestHostedStrongAuthGrant(
            `prompt_control_${normalizedMode}`,
            agentId,
          );
          assertPromptFeedbackActive(feedback);
          assertCurrentProtocol();
          if (!strongAuthGrant) throw new Error("Hosted Prompt requires a strong auth grant.");
        }
        assertCurrentBinding();
        feedback.stage = "signing"; feedback.effect = "building auth proof"; render();
        const commandRequest = normalizedMode === "rollback" ? { ...request } : encodePromptRequestForJson(request);
        commandRequest.auth = await buildPromptControlAuthProof(normalizedMode, request, state.auth);
        if (strongAuthGrant) commandRequest.strong_auth_grant = strongAuthGrant;
        assertPromptFeedbackActive(feedback);
        assertCurrentProtocol();
        assertCurrentBinding();
        feedback.stage = "sent";
        feedback.effect = `prompt ${normalizedMode} request sent; waiting for ack`;
        state.lastPromptFeedback = feedback;
        feedback.requestId = request.request_id;
        feedback.requestAuthNonce = commandRequest.auth?.nonce;
        feedback.submittedDraft = promptDraftValuesForRequest(request);
        sendGuardedJson(sendJson, { type: "prompt_control", command: { mode: normalizedMode, request: commandRequest } }, {
          onAfterSend: () => { schedulePromptControlAckTimeout(feedback); render(); },
        });
      },
    });
    render();
    return { ok: true, feedback: snapshotSemanticFeedback(feedback) };
  }

  function handlePromptControlAck(ack) {
    if (acceptRuntimeAckIdentity(ack)) getViewerPromptControlModule()?.handleAck(ack);
  }
  function handlePromptControlError(error) {
    getViewerPromptControlModule()?.handleError(error);
  }

  return {
    sendPromptControl,
    handlePromptControlAck,
    handlePromptControlError,
  };
}
