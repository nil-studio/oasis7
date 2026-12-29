import { authCredentials, hasSigningIdentity } from "./viewer_auth_session_module.js";
import { HOSTED_QA_SESSION_STORAGE_PREFIX, LEGACY_VIEWER_AUTH_BOOTSTRAP_SOURCE, isHostedPublicJoinDeploymentMode } from "./software_safe_constants.js";
import { isHostedTestLoginOptedIn } from "./viewer_hosted_test_login_policy.js";

function buildDefaultAuthState(overrides = {}) {
  return {
    available: false,
    hostedAccountId: null,
    playerId: null,
    loginChannel: null,
    maskedLoginHint: null,
    deviceSessionId: null,
    publicKey: null,
    privateKey: null,
    releaseToken: null,
    error: null,
    revokeReason: null,
    revokedBy: null,
    source: "guest_only",
    registrationStatus: "guest",
    sessionEpoch: null,
    bindingEpoch: null,
    authorityEpoch: null,
    issuedAtUnixMs: null,
    recoveryErrorCode: null,
    recoveryErrorMessage: null,
    issueInFlight: false,
    syncInFlight: false,
    runtimeStatus: "guest",
    boundAgentId: null,
    controlLostAgentId: null,
    pendingRequestedAgentId: null,
    pendingForceRebind: false,
    rebindNotice: null,
    ...overrides,
  };
}

import { readSafeStorageItem, removeSafeStorageItem, writeSafeStorageItem } from "./runtime_primitives/safe_storage_primitive.js";

export function createViewerHostedAuthStateModule({
  deploymentMode,
  initialWsUrl,
  viewerAuthBootstrapObject,
  viewerAuthPrivateKey,
  viewerAuthPublicKey,
  viewerPlayerIdKey,
  windowRef,
}) {
  function resolveAuthBootstrap() {
    if (deploymentMode() !== "trusted_local_only") return buildDefaultAuthState();
    const raw = windowRef[viewerAuthBootstrapObject];
    if (!raw || typeof raw !== "object") {
      return buildDefaultAuthState({
        error: "viewer auth bootstrap is unavailable",
      });
    }
    const playerId = String(raw[viewerPlayerIdKey] || "").trim();
    const publicKey = String(raw[viewerAuthPublicKey] || "")
      .trim()
      .toLowerCase();
    const privateKey = String(raw[viewerAuthPrivateKey] || "")
      .trim()
      .toLowerCase();
    if (!playerId || !publicKey || !privateKey) {
      return buildDefaultAuthState({
        playerId: playerId || null,
        publicKey: publicKey || null,
        privateKey: privateKey || null,
        error: "viewer auth bootstrap is incomplete",
      });
    }
    return buildDefaultAuthState({
      available: true,
      playerId,
      publicKey,
      privateKey,
      source: LEGACY_VIEWER_AUTH_BOOTSTRAP_SOURCE,
      registrationStatus: "registered",
      sessionEpoch: 1,
      runtimeStatus: "legacy_preview",
      error: null,
    });
  }

  function isHostedQaSessionEnabled() {
    return isHostedPublicJoinDeploymentMode(deploymentMode()) && isHostedTestLoginOptedIn(windowRef.location);
  }

  function hostedPlayerSessionStorageKey() {
    return `${HOSTED_QA_SESSION_STORAGE_PREFIX}:${initialWsUrl()}`;
  }

  function persistHostedPlayerSession(auth) {
    if (!isHostedQaSessionEnabled() || !auth?.available || auth.loginChannel !== "test"
      || !["hosted_test_login", "hosted_browser_storage"].includes(auth.source)) return;
    const { releaseToken, registrationGrant } = authCredentials(auth);
    if (!auth.playerId || !auth.deviceSessionId || !releaseToken) return;
    writeSafeStorageItem(windowRef, hostedPlayerSessionStorageKey(), JSON.stringify({
      playerId: auth.playerId,
      loginChannel: "test",
      deviceSessionId: auth.deviceSessionId,
      releaseToken,
      registrationGrant: registrationGrant || null,
      issuedAtUnixMs: auth.issuedAtUnixMs ?? null,
      sessionEpoch: auth.sessionEpoch ?? null,
    }), "localStorage");
  }

  function clearHostedPlayerSession() {
    if (!isHostedQaSessionEnabled()) return;
    removeSafeStorageItem(windowRef, hostedPlayerSessionStorageKey(), "localStorage");
  }

  function resolveStoredHostedPlayerSession() {
    try {
      const raw = readSafeStorageItem(windowRef, hostedPlayerSessionStorageKey(), "localStorage");
      if (!raw) return null;
      const parsed = JSON.parse(raw);
      const text = value => typeof value === "string" ? value.trim() : "";
      const playerId = text(parsed?.playerId);
      const releaseToken = text(parsed?.releaseToken);
      const deviceSessionId = text(parsed?.deviceSessionId);
      if (parsed?.loginChannel !== "test" || !playerId || !deviceSessionId || !releaseToken) {
        clearHostedPlayerSession();
        return null;
      }
      return buildDefaultAuthState({
        available: true,
        playerId,
        loginChannel: "test",
        maskedLoginHint: "local test login",
        deviceSessionId,
        releaseToken,
        registrationGrant: text(parsed.registrationGrant) || null,
        source: "hosted_browser_storage",
        registrationStatus: "issued",
        sessionEpoch: Number.isFinite(parsed.sessionEpoch) ? parsed.sessionEpoch : null,
        issuedAtUnixMs: Number.isFinite(parsed.issuedAtUnixMs) ? parsed.issuedAtUnixMs : null,
        runtimeStatus: "issued",
      });
    } catch (_) {
      clearHostedPlayerSession();
      return null;
    }
  }

  function resolveViewerAuthState() {
    if (isHostedQaSessionEnabled()) return resolveStoredHostedPlayerSession() || buildDefaultAuthState();
    return resolveAuthBootstrap();
  }

  function authHasSigningKeyMaterial(auth) {
    return hasSigningIdentity(auth);
  }

  return {
    authHasSigningKeyMaterial,
    clearHostedPlayerSession,
    persistHostedPlayerSession,
    resolveAuthBootstrap,
    resolveViewerAuthState,
  };
}
