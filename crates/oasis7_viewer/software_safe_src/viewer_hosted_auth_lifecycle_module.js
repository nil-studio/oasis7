import { sendGuardedJson } from "./transport_session/guarded_ws_sender.js";

export function createViewerHostedAuthLifecycleModule({
  state,
  windowRef = window,
  LEGACY_VIEWER_AUTH_BOOTSTRAP_SOURCE,
  HOSTED_STRONG_AUTH_GRANT_ROUTE,
  HOSTED_PLAYER_SESSION_RELEASE_ROUTE,
  isHostedPublicJoinDeploymentMode,
  initialWsUrl,
  resolveStoredLocalTestPlayerSession,
  installSession,
  generateEphemeralEd25519Keypair,
  getAuthNonceCounter,
  persistLocalTestPlayerSession,
  maybeRecoverLocalTestStarterBindingFromSnapshot,
  ensureHostedAuthSigningKey,
  authCredentials,
  scheduleHostedRuntimeSyncTimeout,
  sendJson,
  clone,
  render,
}) {
  let localTestPlayerSessionInFlight = null;

  function canAutoIssueHostedPlayerSession() {
    return isHostedPublicJoinDeploymentMode(state.hostedAccess?.deployment_mode)
      && state.auth.source !== LEGACY_VIEWER_AUTH_BOOTSTRAP_SOURCE;
  }

  function isLoopbackHostname(raw) {
    const value = String(raw || "").trim().toLowerCase();
    return value === "localhost" || value === "127.0.0.1" || value === "::1" || value === "[::1]" || value === "";
  }

  function hostnameFromUrl(raw, base = windowRef.location.href) {
    const value = String(raw || "").trim();
    if (!value) return null;
    try {
      return new URL(value, base).hostname || null;
    } catch (_) {
      return null;
    }
  }

  function canAutoIssueLocalTestPlayerSession() {
    if (state.auth.available || isHostedPublicJoinDeploymentMode(state.hostedAccess?.deployment_mode)) return false;
    const pageHost = String(windowRef.location.hostname || "").trim();
    const wsHost = hostnameFromUrl(state.wsUrl || initialWsUrl());
    return isLoopbackHostname(pageHost) && isLoopbackHostname(wsHost);
  }

  async function issueLocalTestPlayerSession(expectedAuth) {
    const stored = resolveStoredLocalTestPlayerSession();
    let installed;
    try {
      if (stored) {
        installed = await installSession(state, stored, expectedAuth);
      } else {
        const keypair = await generateEphemeralEd25519Keypair();
        if (state.auth !== expectedAuth || state.auth.available) return state.auth;
        const playerId = `local-test-player-${Date.now().toString(36)}-${getAuthNonceCounter() + 1}`;
        installed = await installSession(state, {
          available: true, hostedAccountId: null, playerId, loginChannel: null, maskedLoginHint: null,
          deviceSessionId: playerId, publicKey: keypair.publicKey, privateKey: keypair.privateKey,
          releaseToken: null, error: null, revokeReason: null, revokedBy: null,
          source: "local_test_api_ephemeral", registrationStatus: "issued", sessionEpoch: null,
          issuedAtUnixMs: Date.now(), recoveryErrorCode: null, recoveryErrorMessage: null,
          issueInFlight: false, syncInFlight: false, runtimeStatus: "issued",
          boundAgentId: null, controlLostAgentId: null, pendingRequestedAgentId: null,
          pendingForceRebind: false, rebindNotice: null,
        }, expectedAuth);
      }
    } catch (error) {
      if (state.auth !== expectedAuth) return state.auth;
      throw error;
    }
    if (state.auth !== installed) return state.auth;
    if (!stored) {
      if (__OASIS7_VISUAL_TEST__ === true) windowRef.__OASIS7_PIXEL_WORLD_VISUAL_FIXTURE_AUTH_ALIGNMENT__?.();
      persistLocalTestPlayerSession(state.auth);
    }
    render();
    maybeRecoverLocalTestStarterBindingFromSnapshot(state.snapshot);
    return state.auth;
  }

  async function ensureHostedPlayerAuthAvailable() {
    if (canAutoIssueLocalTestPlayerSession()) {
      const expectedAuth = state.auth;
      if (localTestPlayerSessionInFlight?.auth !== expectedAuth) {
        const pending = { auth: expectedAuth, promise: null };
        pending.promise = issueLocalTestPlayerSession(expectedAuth).finally(() => {
          if (localTestPlayerSessionInFlight === pending) localTestPlayerSessionInFlight = null;
        });
        localTestPlayerSessionInFlight = pending;
      }
      return localTestPlayerSessionInFlight.promise;
    }
    return state.auth;
  }

  async function requestHostedStrongAuthGrant(actionId, agentId) {
    const auth = await ensureHostedAuthSigningKey(state.auth);
    const playerId = String(auth.playerId || "").trim();
    const publicKey = String(auth.publicKey || "").trim();
    const releaseToken = String(authCredentials(state.auth).releaseToken || "").trim();
    const approvalCode = String(state.strongAuth.approvalCode || "").trim();
    if (!playerId || !publicKey || !releaseToken) {
      throw new Error("hosted strong-auth grant requires an active player_session with release token and browser session signing key");
    }
    if (!approvalCode) {
      throw new Error("backend approval code is required before hosted strong auth can be granted");
    }
    const query = new URLSearchParams({
      player_id: playerId, public_key: publicKey, release_token: releaseToken,
      agent_id: String(agentId || "").trim(), action_id: String(actionId || "").trim(), approval_code: approvalCode,
    });
    const response = await fetch(`${HOSTED_STRONG_AUTH_GRANT_ROUTE}?${query.toString()}`, {
      method: "GET", cache: "no-store", headers: { Accept: "application/json" },
    });
    const payload = await response.json();
    if (payload?.admission) state.hostedAdmission = clone(payload.admission);
    if (!response.ok || !payload?.ok || !payload?.grant) {
      state.strongAuth.lastGrantError = payload?.error || payload?.error_code || `hosted strong-auth grant failed with HTTP ${response.status}`;
      throw new Error(state.strongAuth.lastGrantError);
    }
    state.strongAuth.lastGrantActionId = String(payload.grant.action_id || "").trim() || actionId;
    state.strongAuth.lastGrantExpiresAtUnixMs = payload?.grant?.expires_at_unix_ms == null ? null : Number(payload.grant.expires_at_unix_ms);
    state.strongAuth.lastGrantError = null;
    return payload.grant;
  }

  let reconnectSyncInFlight = null;

  async function sendReconnectSync() {
    if (
      !state.auth.available
      || state.auth.source === LEGACY_VIEWER_AUTH_BOOTSTRAP_SOURCE
      || state.connectionStatus === "disconnected"
      || state.auth.syncInFlight
    ) return;
    const expectedAuth = state.auth;
    const expectedPlayerId = state.auth.playerId;
    const expectedPublicKey = state.auth.publicKey;
    if (
      reconnectSyncInFlight
      && reconnectSyncInFlight.auth === expectedAuth
      && reconnectSyncInFlight.playerId === expectedPlayerId
    ) {
      return reconnectSyncInFlight.promise;
    }
    const pending = { auth: expectedAuth, playerId: expectedPlayerId, promise: null };
    pending.promise = (async () => {
      const auth = await ensureHostedAuthSigningKey(expectedAuth);
      if (
        !state.auth?.available
        || state.auth.source === LEGACY_VIEWER_AUTH_BOOTSTRAP_SOURCE
        || state.auth !== auth
        || !state.auth.publicKey
        || state.auth.syncInFlight
        || (expectedPlayerId && state.auth.playerId !== expectedPlayerId)
        || (auth === expectedAuth && expectedPublicKey && state.auth.publicKey !== expectedPublicKey)
        || state.connectionStatus === "disconnected"
      ) return;
      const prevSyncInFlight = state.auth.syncInFlight;
      const prevRegistrationStatus = state.auth.registrationStatus;
      const prevRuntimeStatus = state.auth.runtimeStatus;
      const prevRecoveryErrorCode = state.auth.recoveryErrorCode;
      const prevRecoveryErrorMessage = state.auth.recoveryErrorMessage;
      sendGuardedJson(
        sendJson,
        {
          type: "authoritative_recovery",
          command: { mode: "reconnect_sync", request: { player_id: auth.playerId, session_pubkey: auth.publicKey } },
        },
        {
          onBeforeSend: () => {
            state.auth.syncInFlight = true;
            state.auth.registrationStatus = "registering";
            state.auth.runtimeStatus = "probing";
            state.auth.recoveryErrorCode = null;
            state.auth.recoveryErrorMessage = null;
          },
          onRollback: () => {
            state.auth.syncInFlight = prevSyncInFlight;
            state.auth.registrationStatus = prevRegistrationStatus;
            state.auth.runtimeStatus = prevRuntimeStatus;
            state.auth.recoveryErrorCode = prevRecoveryErrorCode;
            state.auth.recoveryErrorMessage = prevRecoveryErrorMessage;
          },
        },
      );
      if (state.auth.syncInFlight) scheduleHostedRuntimeSyncTimeout();
    })().finally(() => {
      if (reconnectSyncInFlight === pending) reconnectSyncInFlight = null;
    });
    reconnectSyncInFlight = pending;
    return pending.promise;
  }

  function probeHostedRuntimeSession() {
    if (
      !state.auth.available
      || state.auth.source === LEGACY_VIEWER_AUTH_BOOTSTRAP_SOURCE
      || state.connectionStatus !== "connected"
      || state.auth.registrationStatus !== "registered"
      || state.auth.syncInFlight
    ) return;
    const prevRuntimeStatus = state.auth.runtimeStatus;
    sendGuardedJson(
      sendJson,
      {
        type: "authoritative_recovery",
        command: { mode: "reconnect_sync", request: { player_id: state.auth.playerId, session_pubkey: state.auth.publicKey } },
      },
      {
        onBeforeSend: () => {
          state.auth.syncInFlight = true;
          state.auth.runtimeStatus = "probing";
        },
        onRollback: () => {
          state.auth.syncInFlight = false;
          state.auth.runtimeStatus = prevRuntimeStatus;
        },
      },
    );
    if (state.auth.syncInFlight) scheduleHostedRuntimeSyncTimeout();
  }

  async function releaseHostedPlayerSlot() {
    const playerId = String(state.auth.playerId || "").trim();
    const releaseToken = String(authCredentials(state.auth).releaseToken || "").trim();
    if (!playerId || !releaseToken || state.auth.source === LEGACY_VIEWER_AUTH_BOOTSTRAP_SOURCE) {
      return { ok: false, skipped: true };
    }
    const query = `player_id=${encodeURIComponent(playerId)}&release_token=${encodeURIComponent(releaseToken)}`;
    const response = await fetch(`${HOSTED_PLAYER_SESSION_RELEASE_ROUTE}?${query}`, {
      method: "POST", cache: "no-store", headers: { Accept: "application/json" },
    });
    const payload = await response.json();
    if (!response.ok || !payload?.ok) {
      if (payload?.admission) state.hostedAdmission = clone(payload.admission);
      throw new Error(payload?.error || payload?.error_code || `hosted player-session release failed with HTTP ${response.status}`);
    }
    state.hostedAdmission = payload?.admission ? clone(payload.admission) : state.hostedAdmission;
    return payload;
  }

  return {
    canAutoIssueHostedPlayerSession, isLoopbackHostname, hostnameFromUrl,
    canAutoIssueLocalTestPlayerSession, issueLocalTestPlayerSession, ensureHostedPlayerAuthAvailable,
    requestHostedStrongAuthGrant, sendReconnectSync, probeHostedRuntimeSession, releaseHostedPlayerSlot,
  };
}
