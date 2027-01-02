// @ts-check
import { hasInstalledSigningIdentity } from "../viewer_auth_crypto.js";
import { isOpenViewerSocket, isSameLiveSocket } from "./epoch_action_guard.js";
import { sendGuardedJson } from "./guarded_ws_sender.js";

export async function executeSignedQuoteRequest({
  state,
  getSocket,
  sendJson,
  clone,
  buildAuthEnvelope,
  nextAuthNonce,
  signAuthPayload,
  ensureHostedPlayerAuthAvailable,
  ensureRegisteredPlayerSession,
  getGeneration,
  bumpGeneration,
  bumpBeforeValidation = false,
  getRequestState,
  setRequestState,
  clearQuote,
  rejectWhenPendingReason = null,
  validateInput,
  disconnectedReason,
  disconnectedErrorCode = null,
  supersededReason,
  resolveSessionAgent,
  actionId,
  messageType,
  buildRequestAndSigningTarget,
  verifyPostSign = null,
  buildPendingExtras = null,
  formatCatchReason = (error) => String(error),
  catchErrorCode = null,
}) {
  if (rejectWhenPendingReason && getRequestState()?.status === "pending") {
    return { ok: false, reason: rejectWhenPendingReason };
  }

  let generation = bumpBeforeValidation ? bumpGeneration() : null;
  const validated = validateInput();
  if (!validated.ok) {
    setRequestState({
      status: "error",
      ...(validated.errorCode ? { errorCode: validated.errorCode } : {}),
      error: validated.reason,
    });
    return { ok: false, reason: validated.reason };
  }

  const initialSocket = getSocket();
  if (!isOpenViewerSocket(initialSocket)) {
    setRequestState({
      status: "error",
      ...(disconnectedErrorCode ? { errorCode: disconnectedErrorCode } : {}),
      error: disconnectedReason,
    });
    return { ok: false, reason: disconnectedReason };
  }

  if (generation === null) {
    generation = bumpGeneration();
  }
  const isCurrentGeneration = () => generation === getGeneration();
  const initialAuth = state.auth;
  const initialAuthAvailable = Boolean(initialAuth?.available);
  const initialPlayerId = initialAuthAvailable ? initialAuth.playerId : null;
  const initialPublicKey = initialAuthAvailable ? initialAuth.publicKey : null;
  const initialHadKey = Boolean(initialPublicKey && hasInstalledSigningIdentity(initialAuth));

  try {
    await ensureHostedPlayerAuthAvailable();
    const hostedKeyChangedUnexpectedly = initialAuthAvailable
      && (initialHadKey || (state.auth === initialAuth && Boolean(initialPublicKey)))
      && state.auth?.publicKey !== initialPublicKey;
    if (
      !isCurrentGeneration()
      || (initialAuthAvailable && state.auth?.playerId !== initialPlayerId)
      || hostedKeyChangedUnexpectedly
    ) {
      return { ok: false, reason: supersededReason };
    }

    const sessionCheck = resolveSessionAgent(state, validated.data);
    if (!sessionCheck.ok) {
      setRequestState({
        status: "error",
        ...(sessionCheck.errorCode ? { errorCode: sessionCheck.errorCode } : {}),
        error: sessionCheck.reason,
      });
      return { ok: false, reason: sessionCheck.reason };
    }

    const preRegisterAuth = state.auth;
    const preRegisterPlayerId = preRegisterAuth?.playerId;
    const preRegisterPublicKey = preRegisterAuth?.publicKey;
    const preRegisterHadKey = Boolean(preRegisterPublicKey && hasInstalledSigningIdentity(preRegisterAuth));
    await ensureRegisteredPlayerSession(sessionCheck.agentId);
    const registerKeyChangedUnexpectedly = (preRegisterHadKey || (state.auth === preRegisterAuth && Boolean(preRegisterPublicKey)))
      && state.auth?.publicKey !== preRegisterPublicKey;
    if (
      !isCurrentGeneration()
      || state.auth?.playerId !== preRegisterPlayerId
      || registerKeyChangedUnexpectedly
    ) {
      return { ok: false, reason: supersededReason };
    }
    const postRegisterSessionCheck = resolveSessionAgent(state, validated.data);
    if (!postRegisterSessionCheck.ok || postRegisterSessionCheck.agentId !== sessionCheck.agentId) {
      return { ok: false, reason: supersededReason };
    }

    const signerAuth = state.auth;
    const signerPlayerId = signerAuth?.playerId;
    const signerPublicKey = signerAuth?.publicKey;
    const preSignContext = buildRequestAndSigningTarget({
      data: validated.data,
      auth: signerAuth,
      agentId: sessionCheck.agentId,
      state,
    });
    const request = {
      ...preSignContext.requestFields,
      player_id: signerPlayerId,
      public_key: signerPublicKey,
    };
    const nonce = nextAuthNonce();
    const signingPayload = buildAuthEnvelope({
      operation: "gameplay_action",
      action_id: actionId,
      target_agent_id: preSignContext.signingTarget,
      player_id: signerPlayerId,
      public_key: signerPublicKey,
      nonce,
    });
    const signature = await signAuthPayload(signingPayload, signerAuth);
    request.auth = {
      scheme: "ed25519",
      player_id: signerPlayerId,
      public_key: signerPublicKey,
      nonce,
      signature,
    };

    if (!isCurrentGeneration()) {
      return { ok: false, reason: supersededReason };
    }
    const postSignSessionCheck = resolveSessionAgent(state, validated.data);
    if (
      !state.auth?.available
      || state.auth.playerId !== signerPlayerId
      || state.auth.publicKey !== signerPublicKey
      || !postSignSessionCheck.ok
      || postSignSessionCheck.agentId !== sessionCheck.agentId
    ) {
      return { ok: false, reason: supersededReason };
    }

    const latestSocket = getSocket();
    const socketValid = isSameLiveSocket(initialSocket, latestSocket);
    if (verifyPostSign) {
      const postCheck = verifyPostSign({
        state,
        data: validated.data,
        preSignContext,
        socketValid,
        initialSocket,
        latestSocket,
      });
      if (!postCheck.ok) {
        if (postCheck.nextState) {
          setRequestState(postCheck.nextState);
        }
        return { ok: false, reason: postCheck.reason };
      }
    }
    if (!socketValid) {
      setRequestState({
        status: "error",
        ...(disconnectedErrorCode ? { errorCode: disconnectedErrorCode } : {}),
        error: disconnectedReason,
      });
      return { ok: false, reason: disconnectedReason };
    }

    const extraPending = buildPendingExtras
      ? buildPendingExtras({ data: validated.data, preSignContext, nonce, request })
      : {};
    sendGuardedJson(
      sendJson,
      { type: messageType, request },
      {
        onBeforeSend: () => {
          clearQuote();
          setRequestState({
            status: "pending",
            error: null,
            ...extraPending,
            requestAuthNonce: nonce,
          });
        },
      },
    );
    return { ok: true, request: clone(request) };
  } catch (error) {
    if (!isCurrentGeneration()) {
      return { ok: false, reason: supersededReason };
    }
    const reason = formatCatchReason(error);
    setRequestState({
      status: "error",
      ...(catchErrorCode ? { errorCode: catchErrorCode } : {}),
      error: reason,
    });
    return { ok: false, reason };
  }
}
