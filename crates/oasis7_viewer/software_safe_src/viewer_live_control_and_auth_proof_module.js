import { currentCanonicalReorgEpoch } from "./viewer_canonical_owner_read_module.js";
import { executeSignedQuoteRequest, sendGuardedJson, sendGuardedJsonWithAck } from "./transport_session/index.js";
import { quoteDependencyFingerprint } from "./viewer_quote_dependencies.js";
import { buildAuthEnvelope, hasInstalledSigningIdentity, signAuthPayload } from "./viewer_auth_crypto.js";

export function createViewerLiveControlAndAuthProofModule({
  state, getSocket, getViewerPromptControlModule, viewerAgentChatAuthModule,
  pendingControlFeedback, liveControlState,
  nextRequestId, nextAuthNonce, parseStepCount, snapshotControlFeedback,
  normalizedGameplayActions, gameplayProtocolAction,
  sendJson, render, clone,
  ensureHostedPlayerAuthAvailable, ensureRegisteredPlayerSession,
}) {
  let refineQuoteRequestGeneration = 0;

  function gameplayActionByProtocolAction(protocolAction) {
    return normalizedGameplayActions().find((action) => gameplayProtocolAction(action) === protocolAction) || null;
  }

  function viewerControlGate(normalizedAction) {
    const protocolAction = state.controlProfile === "live"
      ? normalizedAction === "play" ? "live_control.play" : normalizedAction === "step" ? "live_control.step" : null
      : null;
    if (!protocolAction) return null;
    const gameplayAction = gameplayActionByProtocolAction(protocolAction);
    const disabledReason = String(gameplayAction?.disabled_reason || gameplayAction?.disabledReason || "").trim();
    if (!disabledReason) return null;
    return {
      reason: disabledReason,
      effect: `control blocked by gameplay gate: ${disabledReason}`,
      hint: state.snapshot?.player_gameplay?.next_step_hint || null,
    };
  }

  function sendViewerControl(action, payload) {
    const normalized = String(action || "").trim().toLowerCase();
    const currentRequestId = nextRequestId();
    const feedback = {
      id: currentRequestId, action: normalized, accepted: false, stage: "rejected",
      reason: null, hint: null, effect: null,
      baselineLogicalTime: state.logicalTime, baselineEventSeq: state.eventSeq,
      deltaLogicalTime: 0, deltaEventSeq: 0, deltaTraceCount: 0, requestId: currentRequestId,
    };
    let mode = null;
    if (normalized === "play") {
      mode = { mode: "play" };
    } else if (normalized === "pause") {
      mode = { mode: "pause" };
    } else if (normalized === "step") {
      const count = parseStepCount(payload);
      if (!count) {
        feedback.reason = "step requires numeric payload.count >= 1";
        feedback.effect = "request rejected before send";
        state.lastControlFeedback = feedback; render();
        return snapshotControlFeedback(feedback);
      }
      mode = { mode: "step", count };
    } else {
      feedback.reason = `unsupported action: ${normalized}`;
      feedback.effect = "request rejected before send";
      state.lastControlFeedback = feedback; render();
      return snapshotControlFeedback(feedback);
    }

    const gate = viewerControlGate(normalized);
    if (gate) {
      feedback.stage = "blocked"; feedback.reason = gate.reason; feedback.hint = gate.hint; feedback.effect = gate.effect;
      state.lastControlFeedback = feedback; render();
      return snapshotControlFeedback(feedback);
    }

    const type = state.controlProfile === "live" ? "live_control"
      : state.controlProfile === "playback" ? "playback_control" : null;
    if (!type) {
      feedback.reason = `unsupported control profile: ${state.controlProfile || "unknown"}`;
      feedback.effect = "request rejected before send";
      state.lastControlFeedback = feedback; render();
      return snapshotControlFeedback(feedback);
    }

    try {
      sendGuardedJson(sendJson, { type, mode, request_id: currentRequestId }, {
        onAfterSend: () => {
          feedback.accepted = true; feedback.stage = "queued";
          feedback.effect = "queued, check getState().lastControlFeedback for world delta";
          pendingControlFeedback.set(currentRequestId, feedback);
          liveControlState.sent(feedback);
          state.lastControlFeedback = feedback; render();
        },
      });
      return snapshotControlFeedback(feedback);
    } catch (error) {
      feedback.reason = String(error); feedback.effect = "request send failed";
      state.lastControlFeedback = feedback; render();
      return snapshotControlFeedback(feedback);
    }
  }

  function sendControl(action, payload = null) { return sendViewerControl(action, payload); }

  function runSteps(payload) {
    const count = parseStepCount(payload);
    if (!count) return { ok: false, reason: "payload must be non-empty step string or count" };
    const feedback = sendControl("step", { count });
    return { ok: Boolean(feedback?.accepted), count, feedback };
  }

  function setMode() { return { ok: false, reason: "viewer does not expose 2d/3d camera modes" }; }

  async function buildAgentChatAuthProof(request, auth) {
    return viewerAgentChatAuthModule.buildAuthProof(request, auth);
  }

  async function buildPromptControlAuthProof(mode, request, auth) {
    return getViewerPromptControlModule().buildAuthProof(mode, request, auth);
  }

  async function buildSessionRegisterAuthProof(request, auth) {
    const nonce = nextAuthNonce();
    const payload = { operation: "session_register", player_id: auth.playerId, public_key: auth.publicKey, nonce };
    if (request.requested_agent_id != null) payload.requested_agent_id = request.requested_agent_id;
    payload.force_rebind = request.force_rebind === true;
    const signingPayload = buildAuthEnvelope(payload);
    return { scheme: "ed25519", player_id: auth.playerId, public_key: auth.publicKey, nonce, signature: await signAuthPayload(signingPayload, auth) };
  }

  async function buildGameplayActionAuthProof(request, auth) {
    const nonce = nextAuthNonce();
    const payload = { operation: "gameplay_action", action_id: request.action_id, target_agent_id: request.target_agent_id };
    if (request.actor_agent_id != null) payload.actor_agent_id = request.actor_agent_id;
    payload.player_id = auth.playerId; payload.public_key = auth.publicKey; payload.nonce = nonce;
    const signingPayload = buildAuthEnvelope(payload);
    return { scheme: "ed25519", player_id: auth.playerId, public_key: auth.publicKey, nonce, signature: await signAuthPayload(signingPayload, auth) };
  }

  function requestRefineQuote(compoundMassG) {
    return executeSignedQuoteRequest({
      state, getSocket, sendJson, clone, buildAuthEnvelope, nextAuthNonce, signAuthPayload,
      ensureHostedPlayerAuthAvailable, ensureRegisteredPlayerSession,
      getGeneration: () => refineQuoteRequestGeneration,
      bumpGeneration: () => ++refineQuoteRequestGeneration,
      bumpBeforeValidation: true,
      getRequestState: () => state.refineQuoteRequest,
      setRequestState: (next) => { state.refineQuoteRequest = next; },
      clearQuote: () => { state.refineQuotePreflight = null; },
      disconnectedReason: "refine quote requires a connected viewer websocket",
      disconnectedErrorCode: "connection_unavailable",
      supersededReason: "refine quote inputs changed during signing",
      validateInput: () => {
        const compoundMassGNumber = Number(compoundMassG);
        if (!Number.isSafeInteger(compoundMassGNumber) || compoundMassGNumber <= 0) {
          return { ok: false, errorCode: "invalid_amount", reason: "refine quote requires a positive whole-number compound mass in grams" };
        }
        return { ok: true, data: { compoundMassGNumber } };
      },
      resolveSessionAgent: (s) => {
        if (!s.auth.available) {
          return { ok: false, errorCode: "player_session_required", reason: s.auth.error || "refine quote requires an active player session" };
        }
        const boundAgentId = String(s.auth.boundAgentId || "").trim();
        if (!boundAgentId) {
          return { ok: false, errorCode: "player_agent_binding_required", reason: "refine quote requires a bound player Agent" };
        }
        return { ok: true, agentId: boundAgentId };
      },
      actionId: "quote_refine_compound",
      messageType: "quote_refine_compound",
      buildRequestAndSigningTarget: ({ data, state: s }) => ({
        requestFields: { compound_mass_g: data.compoundMassGNumber },
        signingTarget: `compound_mass_g:${data.compoundMassGNumber}`,
        dependencyFingerprint: quoteDependencyFingerprint(s, "refine"),
        requestSocket: getSocket(),
      }),
      verifyPostSign: ({ state: s, preSignContext, latestSocket }) => {
        if (
          latestSocket !== preSignContext.requestSocket
          || preSignContext.requestSocket?.readyState !== WebSocket.OPEN
          || preSignContext.dependencyFingerprint !== quoteDependencyFingerprint(s, "refine")
        ) {
          return { ok: false, reason: "refine quote inputs changed during signing" };
        }
        return { ok: true };
      },
      buildPendingExtras: ({ preSignContext }) => ({
        dependencyFingerprint: preSignContext.dependencyFingerprint,
        dependencyInputs: {},
      }),
      formatCatchReason: (error) => `refine quote request failed: ${String(error)}`,
      catchErrorCode: "session_sync_failed",
    });
  }

  const sortJsonKeys = (v) => Array.isArray(v) ? v.map(sortJsonKeys) : (v && typeof v === "object")
    ? Object.fromEntries(Object.keys(v).sort().map((k) => [k, sortJsonKeys(v[k])]).filter(([, x]) => x !== undefined && x !== null)) : v;

  const inFlightAgencyDispatches = new Set();

  async function sendAgencyControl(agentId, command, requestIdOverride = null, opts = null) {
    const sock = getSocket();
    if (!sock || sock.readyState !== WebSocket.OPEN) throw new Error("viewer websocket is not connected");
    const explicitAgentId = String(agentId || "").trim();
    const initialAuth = state.auth;
    const initialAuthAvailable = Boolean(initialAuth?.available);
    const initialPlayerId = initialAuthAvailable ? initialAuth.playerId : null;
    const initialPublicKey = initialAuthAvailable ? initialAuth.publicKey : null;
    const initialHadKey = Boolean(initialPublicKey && hasInstalledSigningIdentity(initialAuth));
    const initialBoundAgentId = String(initialAuth?.boundAgentId || "").trim();
    const sortedCommand = sortJsonKeys(command);
    const provisionalTarget = explicitAgentId || initialBoundAgentId;
    const explicitReqId = requestIdOverride ? String(requestIdOverride) : "";
    const dedupeKey = explicitReqId
      ? `req:${initialPlayerId || ""}::${explicitReqId}`
      : `cmd:${initialPlayerId || ""}::${provisionalTarget}::${JSON.stringify(sortedCommand)}`;
    if (inFlightAgencyDispatches.has(dedupeKey)) {
      throw new Error("agency control dispatch is already in flight");
    }
    inFlightAgencyDispatches.add(dedupeKey);
    try {
      await ensureHostedPlayerAuthAvailable();
      const hostedKeyChangedUnexpectedly = initialAuthAvailable
        && (initialHadKey || (state.auth === initialAuth && Boolean(initialPublicKey)))
        && state.auth?.publicKey !== initialPublicKey;
      if (
        getSocket() !== sock
        || sock.readyState !== WebSocket.OPEN
        || (initialAuthAvailable && state.auth?.playerId !== initialPlayerId)
        || hostedKeyChangedUnexpectedly
        || (!explicitAgentId && initialBoundAgentId && String(state.auth?.boundAgentId || "").trim() !== initialBoundAgentId)
      ) {
        throw new Error("world authority changed during agency control signing");
      }
      const targetAgentId = explicitAgentId || String(state.auth?.boundAgentId || "").trim();
      if (!state.auth?.available || !targetAgentId) throw new Error("agency control requires an authenticated bound Agent session");
      const preRegisterAuth = state.auth;
      const preRegisterPlayerId = preRegisterAuth.playerId;
      const preRegisterPublicKey = preRegisterAuth.publicKey;
      const preRegisterHadKey = Boolean(preRegisterPublicKey && hasInstalledSigningIdentity(preRegisterAuth));
      await ensureRegisteredPlayerSession(targetAgentId);
      const registerKeyChangedUnexpectedly = (preRegisterHadKey || (state.auth === preRegisterAuth && Boolean(preRegisterPublicKey)))
        && state.auth?.publicKey !== preRegisterPublicKey;
      if (
        getSocket() !== sock
        || sock.readyState !== WebSocket.OPEN
        || !state.auth?.available
        || state.auth.playerId !== preRegisterPlayerId
        || registerKeyChangedUnexpectedly
        || (!explicitAgentId && String(state.auth?.boundAgentId || "").trim() !== targetAgentId)
      ) {
        throw new Error("world authority changed during agency control signing");
      }
      const signerPlayerId = state.auth.playerId, signerPublicKey = state.auth.publicKey;
      if (!signerPlayerId || !signerPublicKey) throw new Error("agency control requires an authenticated bound Agent session");
      const feed = state.worldFeed, worldId = String(feed?.worldId || "").trim(), reorgEpoch = currentCanonicalReorgEpoch(state);
      if (!["ready", "replay", "empty"].includes(feed?.status) || !worldId || reorgEpoch == null || feed?.stale === true) throw new Error("agency control requires current worldFeed authority");
      const reqId = String(explicitReqId || (globalThis.crypto?.randomUUID ? `sp-${globalThis.crypto.randomUUID()}` : `sp-${Date.now()}-${nextRequestId()}`));
      const nonce = nextAuthNonce();
      const signature = await signAuthPayload(new TextEncoder().encode(JSON.stringify({ domain: "oasis7.viewer.agency-control.v1", version: 1, operation_request_id: reqId, player_id: signerPlayerId, public_key: signerPublicKey, agent_id: targetAgentId, world_id: worldId, reorg_epoch: reorgEpoch, nonce, command: sortedCommand })), state.auth);
      if (
        getSocket() !== sock
        || sock.readyState !== WebSocket.OPEN
        || state.auth?.playerId !== signerPlayerId
        || state.auth?.publicKey !== signerPublicKey
        || (!explicitAgentId && String(state.auth?.boundAgentId || "").trim() !== targetAgentId)
        || !["ready", "replay", "empty"].includes(state.worldFeed?.status)
        || state.worldFeed?.stale === true
        || currentCanonicalReorgEpoch(state) !== reorgEpoch
        || String(state.worldFeed?.worldId || "").trim() !== worldId
      ) {
        throw new Error("world authority changed during agency control signing");
      }
      const frame = { type: "agency_control_request", request_id: reqId, player_id: signerPlayerId, public_key: signerPublicKey, agent_id: targetAgentId, world_id: worldId, reorg_epoch: reorgEpoch, command: sortedCommand, auth: { scheme: "ed25519", player_id: signerPlayerId, public_key: signerPublicKey, nonce, signature } };
      if (!opts?.awaitAck) { sendGuardedJson(sendJson, frame); return { ok: true, frame }; }
      if (!state.pendingAgencyAcks) state.pendingAgencyAcks = new Map();
      const ackPromise = sendGuardedJsonWithAck(sendJson, frame, {
        ackMap: state.pendingAgencyAcks,
        requestId: reqId,
        timeoutMs: 10000,
        createTimeoutResponse: () => ({ status: "error", error: { message: "agency control timed out" } }),
      });
      const response = await ackPromise;
      return response?.status === "ok" ? { ok: true, frame, response } : { ok: false, frame, response, reason: String(response?.error?.message || response?.error?.code || "agency control rejected") };
    } finally {
      inFlightAgencyDispatches.delete(dedupeKey);
    }
  }

  return {
    sendControl, runSteps, setMode, sendAgencyControl,
    buildAgentChatAuthProof, buildPromptControlAuthProof,
    buildSessionRegisterAuthProof, buildGameplayActionAuthProof, requestRefineQuote,
  };
}
