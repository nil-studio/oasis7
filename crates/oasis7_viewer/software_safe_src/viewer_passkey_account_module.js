import { createOwnerSetupPanel } from "./viewer_custody_owner_setup_panel.js";
import { renderAccountEmailRecovery } from "./viewer_account_email_recovery.js";
import { renderImportedKey } from "./viewer_imported_key.js";
import { createFirstBind, firstBindNotice, renderProtection } from "./viewer_first_bind.js";
import { accountCopy, formatAccountErrorNotice } from "./viewer_passkey_account_i18n.js";
import { createPasskeyPromptGuard } from "./viewer_passkey_prompt_guard.js";
const API = "/api/public/hosted-account/v2";

export function decodePasskeyBytes(encoded) {
  if (typeof encoded !== "string" || !/^[A-Za-z0-9_-]*$/.test(encoded)) throw new Error("invalid_passkey_encoding");
  const binary = atob(encoded.replace(/-/g, "+").replace(/_/g, "/"));
  return Uint8Array.from(binary, (character) => character.charCodeAt(0));
}

export function encodePasskeyBytes(bytes) {
  return btoa(String.fromCharCode(...new Uint8Array(bytes))).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

export function browserPasskeyOptions(options) {
  const result = structuredClone(options);
  const key = result.publicKey;
  if (!key) throw new Error("invalid_passkey_options");
  key.challenge = decodePasskeyBytes(key.challenge);
  if (key.user) key.user.id = decodePasskeyBytes(key.user.id);
  for (const list of [key.excludeCredentials, key.allowCredentials]) {
    for (const credential of list || []) credential.id = decodePasskeyBytes(credential.id);
  }
  return result;
}

export function serializePasskey(credential) {
  const response = { clientDataJSON: encodePasskeyBytes(credential.response.clientDataJSON) };
  if (credential.response.attestationObject) {
    response.attestationObject = encodePasskeyBytes(credential.response.attestationObject);
    if (typeof credential.response.getTransports === "function") response.transports = credential.response.getTransports();
  } else {
    response.authenticatorData = encodePasskeyBytes(credential.response.authenticatorData);
    response.signature = encodePasskeyBytes(credential.response.signature);
    response.userHandle = credential.response.userHandle ? encodePasskeyBytes(credential.response.userHandle) : null;
  }
  return { id: credential.id, rawId: encodePasskeyBytes(credential.rawId), type: credential.type,
    response, extensions: credential.getClientExtensionResults?.() || {} };
}

export function createPasskeyAccountClient({ fetch: fetchImpl = globalThis.fetch,
  credentials = globalThis.navigator?.credentials, localIdentity, passkeyPromptTimeoutMs } = {}) {
  let csrf = null;
  let importedSigner = null;
  let signerGeneration = 0;
  let recoveryOperation = null;
  let recoveryCancelOperation = null;
  const { awaitPasskeyCredential, cancelActivePasskeyPrompt, onPasskeyPromptStateChange } = createPasskeyPromptGuard({
    credentials, browserPasskeyOptions, passkeyPromptTimeoutMs,
  });
  function clearRecoveryCache() { recoveryOperation = null; recoveryCancelOperation = null; }
  function clearImportedKey() { importedSigner = null; signerGeneration += 1; pendingActions.clear(); }
  const pendingCeremonies = new Map();
  const pendingActions = new Map();
  async function request(path, body, method = body === undefined ? "GET" : "POST", checkWrite, pinnedCsrf) {
    let writeCapabilities = null;
    if (body !== undefined && pinnedCsrf === undefined) { writeCapabilities = await request("/capabilities"); checkWrite?.(writeCapabilities); csrf = writeCapabilities.csrf_token; }
    const usedCsrf = body !== undefined ? ((pinnedCsrf !== undefined ? pinnedCsrf : csrf) || "") : null;
    const headers = { Accept: "application/json" };
    if (body !== undefined) { headers["Content-Type"] = "application/json"; headers["X-Oasis7-CSRF"] = usedCsrf; }
    let response;
    try { response = await fetchImpl(`${API}${path}`, { method, headers, credentials: "same-origin", cache: "no-store",
      ...(body === undefined ? {} : { body: JSON.stringify(body) }) }); }
    catch { throw Object.assign(new Error("network_unavailable"), { code: "network_unavailable", endpoint: path }); }
    let result;
    try { result = await response.json(); }
    catch { throw Object.assign(new Error("account_response_invalid"), { code: "account_response_invalid", status: response.status, endpoint: path }); }
    if (!result || typeof result !== "object" || Array.isArray(result)) throw Object.assign(new Error("account_response_invalid"), { code: "account_response_invalid", status: response.status, endpoint: path });
    if (result.phase === "enrollment_retry_available" && response.status !== 200) {
      throw Object.assign(new Error("account_response_invalid"), { code: "account_response_invalid", status: response.status, endpoint: path });
    }
    if (!response.ok || result.ok === false || result.phase === "operation_pending" || result.error_code === "operation_pending") {
      const error = new Error(result.error_code || "account_request_failed");
      error.code = result.error_code || (result.phase === "operation_pending" ? "operation_pending" : undefined);
      if (usedCsrf) error.request_csrf = usedCsrf;
      if (writeCapabilities) error.request_capabilities = writeCapabilities;
      error.payload = result; error.status = response.status; error.endpoint = path; error.diagnostic_id = result.diagnostic_id; throw error;
    }
    return result;
  }
  async function ceremony(path, body, kind) {
    if (!credentials?.[kind]) throw new Error("passkey_unsupported");
    const key = `${path}:${JSON.stringify(body)}`;
    let pending = pendingCeremonies.get(key);
    if (!pending) {
      pending = { started: await request(`${path}/options`, body), response: null };
      pendingCeremonies.set(key, pending);
    }
    const started = pending.started;
    if (!pending.response) {
      try {
        const credential = await awaitPasskeyCredential(kind, started.options);
        if (!credential) throw new Error("passkey_cancelled");
        pending.response = serializePasskey(credential);
      } catch (error) {
        error.stage = "系统通行密钥验证";
        // Explicit cancellation is authority-confirmed before discarding state.
        // A lost cancellation response leaves the original ceremony available.
        try {
          const cancelled = await request(`/ceremonies/${encodeURIComponent(started.ceremony_id)}/cancel`, {});
          if (["cancelled", "expired", "exhausted"].includes(cancelled.phase)) pendingCeremonies.delete(key);
          else { error.pending_operation_id = started.operation_id || started.ceremony_id; error.next_action = "check_original_operation"; }
        }
        catch { /* Preserve pending state; never start a second registration. */ }
        throw error;
      }
    }
    pending.payload ||= { ceremony_id: started.ceremony_id,
      response: pending.response, operation_id: started.operation_id || started.ceremony_id, ...body };
    return finishCeremony(path, key, pending);
  }
  async function finishCeremony(path, key, pending) {
    const started = pending.started;
    try {
      const result = await request(`${path}/complete`, pending.payload);
      pendingCeremonies.delete(key);
      return { ...result, operation_id: result.operation_id || started.operation_id || started.ceremony_id };
    } catch (error) {
      const operationId = started.operation_id || started.ceremony_id;
      if ([400, 401, 403, 409, 410].includes(error.status)) {
        try {
          const status = await request(`/operations/${encodeURIComponent(operationId)}`);
          if (["consumed", "committed", "operation_committed"].includes(status.phase || status.state)) {
            pendingCeremonies.delete(key);
            return { ...status, operation_id: operationId, phase: "operation_committed", account_retained: true, next_action: "fresh_authentication" };
          }
          if (["expired", "cancelled", "exhausted"].includes(status.phase || status.state)) pendingCeremonies.delete(key);
          else if (status.phase === "pending" && ([400, 401].includes(error.status) || ["already_authenticated", "registration_closed", "session_expired", "csrf_failed", "origin_rejected"].includes(error.code))) {
            const preCommitRefusal = ["already_authenticated", "registration_closed", "session_expired", "csrf_failed", "origin_rejected"].includes(error.code);
            // Cancel atomically after a failed proof or pre-commit session/policy/CSRF refusal.
            // A concurrent successful completion must return its committed receipt instead of a new key.
            try {
              const cancelled = await request(`/ceremonies/${encodeURIComponent(started.ceremony_id)}/cancel`, {});
              if (["consumed", "committed", "operation_committed"].includes(cancelled.phase || cancelled.state)) {
                pendingCeremonies.delete(key);
                return { ...cancelled, operation_id: operationId, phase: "operation_committed", account_retained: true, next_action: "fresh_authentication" };
              }
              if (["cancelled", "ceremony_cancelled"].includes(cancelled.phase || cancelled.state)) pendingCeremonies.delete(key);
            } catch {
              if (preCommitRefusal) pendingCeremonies.delete(key);
            }
            if (preCommitRefusal) pendingCeremonies.delete(key);
          }
        } catch { /* Unknown authority outcome: retain the original response. */ }
      }
      if (pendingCeremonies.has(key)) {
        error.pending_operation_id = operationId;
        error.next_action = "check_original_operation";
      }
      throw error;
    }
  }
  async function authorize(actionType, target, extra = {}) {
    const key = JSON.stringify({ actionType, target, extra });
    let action = pendingActions.get(key);
    if (!action) { action = await request("/actions", { action_type: actionType, target, ...extra }); pendingActions.set(key, action); }
    if (!action.authorized) {
      if (importedSigner) await nativeCeremony(importedSigner, "reauth", action.action_id);
      else await ceremony(`/actions/${encodeURIComponent(action.action_id)}/reauth`, {}, "get");
      action.authorized = true;
    }
    return action.action_id;
  }
  async function nativeCeremony(signer, intent, action_id) {
    const capability = (await request("/capabilities")).native_key;
    if (!capability?.available) throw new Error("native_key_unsupported");
    const key = `native:${intent}:${signer.publicKey}:${action_id || ""}`;
    let pending = pendingCeremonies.get(key);
    if (pending && !pending.payload) {
      // A lost cancellation must be reconciled before signing or allocating again.
      try {
        const status = await request(`/operations/${encodeURIComponent(pending.started.operation_id || pending.started.ceremony_id)}`);
        if (["consumed", "committed", "operation_committed"].includes(status.phase || status.state)) {
          pendingCeremonies.delete(key);
          return { ...status, operation_id: pending.started.operation_id || pending.started.ceremony_id, phase: "operation_committed", next_action: "fresh_authentication" };
        }
        if (["cancelled", "expired", "exhausted"].includes(status.phase || status.state)) {
          pendingCeremonies.delete(key); pending = null;
        } else {
          const result = await cancelUnsigned();
          if (["consumed", "committed", "operation_committed"].includes(result.phase || result.state)) {
            return { ...result, operation_id: pending.started.operation_id || pending.started.ceremony_id, phase: "operation_committed", next_action: "fresh_authentication" };
          }
        }
      } catch (error) {
        if (!pendingCeremonies.has(key)) throw error;
        throw unresolved(error);
      }
      if (pendingCeremonies.has(key)) throw unresolved(new Error("operation_pending"));
      pending = null;
    }
    function unresolved(error) {
      error.pending_operation_id = pending.started.operation_id || pending.started.ceremony_id;
      error.next_action = "check_original_operation";
      error.stage = "核对原登录挑战";
      error.recovery_window_expired = Number.isSafeInteger(pending.started.expires_at) && Date.now() >= pending.started.expires_at + 600_000;
      return error;
    }
    async function cancelUnsigned() {
      const result = await request(`/ceremonies/${encodeURIComponent(pending.started.ceremony_id)}/cancel`, {});
      const phase = result.phase || result.state;
      if (["cancelled", "expired", "exhausted", "consumed", "committed", "operation_committed"].includes(phase)) pendingCeremonies.delete(key);
      return result;
    }
    if (!pending) {
      const started = await request("/native-key/options", { intent, public_key: signer.publicKey, action_id });
      pending = { started, payload: null };
      pendingCeremonies.set(key, pending);
      try {
        const signature = await signer.signChallenge(started, capability, intent);
        pending.payload = { ceremony_id: started.ceremony_id, operation_id: started.operation_id, signature };
      } catch (error) {
        error.stage = "本地密钥签名";
        try {
          const result = await cancelUnsigned();
          if (["consumed", "committed", "operation_committed"].includes(result.phase || result.state)) {
            return { ...result, operation_id: pending.started.operation_id || pending.started.ceremony_id, phase: "operation_committed", next_action: "fresh_authentication" };
          }
        } catch { /* Keep the original challenge when cancellation is unknown. */ }
        if (pendingCeremonies.has(key)) throw unresolved(error);
        throw error;
      }
    }
    return finishCeremony("/native-key", key, pending);
  }
  function forgetAction(actionId) {
    for (const [key, action] of pendingActions) if (action.action_id === actionId) pendingActions.delete(key);
  }
  async function mutation(path, body) {
    try { return await request(path, body); }
    catch (error) {
      const id = body.operation_id;
      if (!id) throw error;
      try {
        const result = await request(`/operations/${encodeURIComponent(id)}`);
        if (["committed", "consumed", "operation_committed"].includes(result.phase || result.state)) return { ...result, operation_id: id, phase: "operation_committed" };
      } catch { /* Keep the original operation available for reconciliation. */ }
      if (!error.status || error.status >= 500 || error.status === 202 || error.status === 401) {
        error.pending_operation_id = id;
        error.next_action = "check_original_operation";
      }
      throw error;
    }
  }
  async function listAll(path, field) {
    const items = [];
    const seen = new Set();
    let cursor = null;
    let summary;
    for (let page = 0; page < 500; page += 1) {
      const result = await request(`${path}${cursor ? `?cursor=${encodeURIComponent(cursor)}` : ""}`);
      summary ||= result;
      if (!Array.isArray(result[field]) || items.length + result[field].length > 50_000) throw new Error("account_list_limit");
      items.push(...result[field]);
      cursor = result.next_cursor;
      if (!cursor) return { ...summary, [field]: items, next_cursor: null };
      if (typeof cursor !== "string" || seen.has(cursor)) throw new Error("account_list_limit");
      seen.add(cursor);
    }
    throw new Error("account_list_limit");
  }
  return {
    cancelActivePasskeyPrompt,
    onPasskeyPromptStateChange,
    clearImportedKey,
    clearRecoveryCache,
    firstBind: createFirstBind({ request, credentials, browserPasskeyOptions, serializePasskey, localIdentity }),
    async capabilities() { const result = await request("/capabilities"); csrf = result.csrf_token; return result; },
    localOptions: (body, guard) => request("/local-identity/options", body, "POST", guard),
    localComplete: (body, guard) => request("/local-identity/complete", body, "POST", guard),
    session: () => request("/session"),
    operation: (id) => request(`/operations/${encodeURIComponent(id)}`),
    async cancelCeremony(id) {
      const result = await request(`/ceremonies/${encodeURIComponent(id)}/cancel`, {});
      if (["cancelled", "ceremony_cancelled", "expired", "exhausted", "consumed", "committed", "operation_committed"].includes(result.phase || result.state)) {
        for (const [k, v] of pendingCeremonies) {
          if ((v?.started?.operation_id || v?.started?.ceremony_id) === id) pendingCeremonies.delete(k);
        }
      }
      return result;
    },
    credentials: () => listAll("/credentials", "credentials"),
    sessions: () => listAll("/sessions", "sessions"),
    register: () => ceremony("/passkeys/registration", { intent: "new_account" }, "create"),
    login: () => { clearImportedKey(); clearRecoveryCache(); pendingActions.clear(); return ceremony("/passkeys/authentication", {}, "get"); },
    async addCredential() { const actionId = await authorize("bind");
      const result = await ceremony("/passkeys/registration", { intent: "bind", action_id: actionId }, "create");
      forgetAction(actionId); return result; },
    async revokeCredential(credential) { const actionId = await authorize("revoke_credential", credential.id);
      const result = await mutation(`/credentials/${encodeURIComponent(credential.id)}/revoke`,
        { action_id: actionId, expected_version: credential.version, operation_id: actionId }); forgetAction(actionId); return result; },
    async revokeSession(session) { const actionId = session.current ? undefined : await authorize("revoke_session", session.id);
      const result = await mutation(`/sessions/${encodeURIComponent(session.id)}/revoke`, { action_id: actionId, operation_id: actionId || session.id }); forgetAction(actionId); return result; },
    async loginImportedKey(key) { const generation = signerGeneration; const result = await nativeCeremony(key, "login"); if (generation === signerGeneration) importedSigner = key; return result; },
    async bindImportedKey(key) { const generation = signerGeneration; const action = await authorize("bind"); const result = await nativeCeremony(key, "bind", action); forgetAction(action); if (generation === signerGeneration) importedSigner = key; return result; },
    useImportedKey(key) { clearImportedKey(); importedSigner = key; },
    async logout(options = {}) {
      clearImportedKey(); clearRecoveryCache(); pendingActions.clear();
      const pinned = typeof options?.expectedCsrf === "string" && options.expectedCsrf ? options.expectedCsrf : undefined;
      return request("/logout", {}, "POST", undefined, pinned);
    },
    joinWorld: (payload) => request("/world/join", payload),
    refreshWorld: (payload) => request("/world/refresh", payload),
    releaseWorld: (payload) => request("/world/release", payload),
    emailOptions: (email) => request("/email/login/options", { email }),
    emailComplete: (otp, code) => request("/email/login/complete", { otp_id: otp.otp_id, otp_code: code, operation_id: otp.operation_id || otp.otp_id }),
    async emailBindingOptions(email) { const action_id = await authorize("bind_email", undefined, { email });
      return { ...(await request("/email/binding/options", { email, action_id })), action_id }; },
    async emailBindingComplete(otp, code) { const result = await mutation("/email/binding/complete", { otp_id: otp.otp_id, otp_code: code, action_id: otp.action_id, operation_id: otp.operation_id || otp.otp_id });
      forgetAction(otp.action_id); return result; },
    async unbindEmail(credential) { const action_id = await authorize("unbind_email", credential.id);
      const result = await mutation("/email/unbind", { credential_id: credential.id, expected_version: credential.version, action_id, operation_id: action_id }); forgetAction(action_id); return result; },
    async upgradeEmailOptions() { const action = await request("/actions", { action_type: "bind" });
      return { ...(await request(`/actions/${encodeURIComponent(action.action_id)}/email/options`, {})), action_id: action.action_id }; },
    async upgradeEmailComplete(otp, code) {
      if (!otp.authorized) {
        await request(`/actions/${encodeURIComponent(otp.action_id)}/email/complete`, { otp_id: otp.otp_id, otp_code: code }); otp.authorized = true;
      }
      return ceremony("/passkeys/registration", { intent: "bind", action_id: otp.action_id }, "create");
    },
    recoveryEmailOptions: (email, recovery_id) => request("/recovery/eligibility/options", { email, recovery_id }),
    async recoveryEligibility(otp, code, recovery_id) {
      const result = await request("/recovery/eligibility", { otp_id: otp.otp_id, otp_code: code, recovery_id });
      recoveryCancelOperation = result.cancel_operation_id || null;
      return result;
    },
    async createRecovery() {
      if (!recoveryOperation) {
        const candidate = await ceremony("/recovery/candidate", {}, "create");
        if (typeof candidate.operation_id !== "string" || candidate.operation_id.length !== 43) throw new Error("invalid_recovery_operation");
        recoveryOperation = candidate.operation_id;
      }
      const created = await request("/recovery", { operation_id: recoveryOperation });
      recoveryOperation = null;
      return created;
    },
    recoveryStatus: (id) => request(`/recovery/${encodeURIComponent(id)}`),
    async recoveryDecision(recovery, decision, authenticated) {
      const action_id = authenticated ? await authorize(`recovery_${decision}`, `${recovery.recovery_id}:${recovery.candidate_digest}:${recovery.version}`) : undefined;
      const operation_id = authenticated ? action_id : recoveryCancelOperation;
      if (!operation_id) throw new Error("recovery_reverification_required");
      const result = await request(`/recovery/${encodeURIComponent(recovery.recovery_id)}/${decision}`, { action_id, expected_version: recovery.version, operation_id }); forgetAction(action_id); return result;
    },
    recoveryCompletionOptions: (id) => request(`/recovery/${encodeURIComponent(id)}/completion/options`, {}),
    async recoveryComplete(id, started, code) {
      const key = `recovery-complete:${id}:${started.ceremony_id}`;
      let pending = pendingCeremonies.get(key);
      if (!pending) {
        pending = { started, response: null };
        pendingCeremonies.set(key, pending);
      }
      if (!pending.response) {
        const credential = await awaitPasskeyCredential("get", started.options);
        if (!credential) throw new Error("passkey_cancelled");
        pending.response = serializePasskey(credential);
        pending.payload = { ceremony_id: started.ceremony_id, otp_id: started.otp_id, otp_code: code,
          response: pending.response, operation_id: started.operation_id || started.ceremony_id };
      }
      return finishCeremony(`/recovery/${encodeURIComponent(id)}`, key, pending);
    },
  };
}

export function accountErrorNotice(error, stage = "账号请求", locale) {
  return formatAccountErrorNotice(error, stage, locale);
}
export const isInvalidAccountSession = error => ["session_expired", "session_revoked", "authentication_failed", "account_frozen"].includes(error.code);

/** No authenticator UI is opened until an explicit button click. No bearer is persisted. */
export function mountPasskeyAccount(root, { client = createPasskeyAccountClient(), onAuthenticated = () => {},
  gateLocale, locale, existingOnly = false, onJoinWorld, onSessionInvalidated = () => {}, onAccountState = () => {} } = {}) {
  let disposed = false;
  let busy = false;
  let awaitingPasskeyPrompt = false;
  let generation = 0;
  let account = null;
  let capabilities = {};
  let authentication = null;
  const inGateDialog = Boolean(gateLocale);
  let currentLocale = locale ?? gateLocale;
  const label = (zh, en) => accountCopy(currentLocale, zh, en);
  const custody = createOwnerSetupPanel({ browserPasskeyOptions, serializePasskey, locale: currentLocale });
  let credentialList = [];
  let sessionList = [];
  let notice = "";
  let noticeBuilder = null;
  const setNotice = (builder) => { noticeBuilder = builder; notice = builder ? builder() : ""; };
  let awaitingLogin = false;
  let managementErrors = {};
  let credentialsLoaded = false;
  let takeover = null;
  let pendingOperation = null;
  let checkingProtection = false;
  let staleSession = false;
  let staleCsrf = null;
  let sessionReverifyNeeded = false;
  let loginCredentialMissing = false;
  let importedKeyDisclosure = null;
  const emailRecoveryState = {};
  const unsubscribePromptState = client.onPasskeyPromptStateChange?.((active) => {
    const next = Boolean(active);
    if (awaitingPasskeyPrompt === next) return;
    awaitingPasskeyPrompt = next;
    if (!disposed) render();
  });
  const staleSessionGuidance = () => label(
    "上次登录已失效（检测到浏览器残留旧会话 Cookie，会话过期不代表账号已删除）。若服务端账号仍保留，可直接使用原通行密钥或已绑定密钥登录；若需创建新账号或清除残留会话，请点击「清理失效会话」。",
    "Previous sign-in expired (a residual session cookie was detected; session expiry does not mean your account was deleted). If your account is retained on the server, sign in with your linked passkey or key; to create a new account or clear the residual session, click 'Clear expired session'.",
  );
  function element(tag, text) { const node = document.createElement(tag); if (text) node.textContent = text; if (tag === "p") node.style.overflowWrap = "anywhere"; return node; }
  function button(text, action, disabled = false) {
    const node = element("button", text); node.type = "button"; node.disabled = busy || disabled;
    node.addEventListener("click", () => run(action)); return node;
  }
  async function clearStaleSession() {
    let pinnedCsrf = staleCsrf;
    if (!pinnedCsrf) {
      const freshCaps = await client.capabilities();
      capabilities = freshCaps || capabilities;
      try {
        const current = await client.session();
        if (current?.account) {
          await refresh(true);
          setNotice(() => label(
            "检测到当前浏览器已有有效登录会话，已同步当前账号，未执行旧会话清理。",
            "An active sign-in session already exists in this browser. Synced the current account without clearing it.",
          ));
          return "refreshed";
        }
      } catch (sessionError) {
        if (!isInvalidAccountSession(sessionError)) throw sessionError;
      }
      if (freshCaps?.local_identity?.session_cookie_present !== true) {
        await refresh(false);
        setNotice(() => label(
          "失效会话已清理。若原账号仍在服务端，可使用原凭据登录；也可创建新账号。",
          "Expired session cleared. Sign in with your existing credentials if your account is retained, or create a new account.",
        ));
        return "refreshed";
      }
      pinnedCsrf = typeof freshCaps.csrf_token === "string" && freshCaps.csrf_token ? freshCaps.csrf_token : null;
    }
    try {
      await client.logout(pinnedCsrf ? { expectedCsrf: pinnedCsrf } : {});
      staleSession = false;
      staleCsrf = null;
      sessionReverifyNeeded = false;
      loginCredentialMissing = false;
      await refresh(false);
      if (!account && !staleSession) {
        setNotice(() => label(
          "失效会话已清理。若原账号仍在服务端，可使用原凭据登录；也可创建新账号。",
          "Expired session cleared. Sign in with your existing credentials if your account is retained, or create a new account.",
        ));
      }
      return "refreshed";
    } catch (error) {
      if (error.code === "csrf_failed" || error.code === "state_changed") {
        let syncError = null;
        try { await refresh(true); }
        catch (refreshError) { syncError = refreshError; }
        if (account) {
          setNotice(() => label(
            "其他标签页已完成新登录，已停止旧会话清理并同步当前账号。",
            "Another tab completed a new sign-in. Stopped the stale cleanup and synced the active account.",
          ));
        } else {
          sessionReverifyNeeded = Boolean(syncError);
          setNotice(() => {
            const base = label(
              "会话状态或安全校验已变化，已停止旧清理请求并刷新当前界面；请确认状态后再继续。",
              "Session state or security token changed. Stopped the stale cleanup request and refreshed the view.",
            );
            return syncError ? `${base} ${accountErrorNotice(syncError, "会话确认", currentLocale)}` : base;
          });
        }
        return "refreshed";
      }
      throw error;
    }
  }
  async function run(action) {
    if (busy || disposed) return;
    busy = true; awaitingLogin = false; setNotice(null); render();
    try {
      const outcome = await action();
      if (outcome !== "refreshed") await refresh();
    } catch (error) {
      if (error.code === "already_authenticated") {
        let verifyError = null;
        try { await refresh(true); }
        catch (refreshFailure) { verifyError = refreshFailure; }
        if (account) {
          sessionReverifyNeeded = false;
          pendingOperation = null;
          setNotice(() => onJoinWorld
            ? label(
              "检测到当前浏览器已有有效登录会话，已同步当前账号，未创建新账号；请点击下方按钮进入世界完成角色绑定。",
              "An active sign-in session already exists in this browser. Synced the current account; click below to enter the world.",
            )
            : label(
              "检测到当前浏览器已有有效登录会话，已同步当前账号，未创建新账号。",
              "An active sign-in session already exists in this browser. Synced the current account without creating a new one.",
            ));
        } else {
          sessionReverifyNeeded = true;
          setNotice(() => {
            const base = accountErrorNotice(error, undefined, currentLocale);
            return verifyError ? `${base} ${accountErrorNotice(verifyError, "会话确认", currentLocale)}` : base;
          });
        }
      } else {
        if (["session_expired", "session_revoked", "account_frozen"].includes(error.code)) invalidate();
        if (["session_expired", "session_revoked"].includes(error.code)) {
          if (error.request_capabilities || error.request_csrf) {
            if (error.request_capabilities) capabilities = error.request_capabilities;
            const cookiePresent = error.request_capabilities
              ? error.request_capabilities.local_identity?.session_cookie_present === true
              : (capabilities.local_identity?.session_cookie_present === true || Boolean(error.request_csrf));
            staleSession = !account && cookiePresent;
            staleCsrf = staleSession ? (error.request_csrf || staleCsrf) : null;
          } else {
            try {
              const latest = await client.capabilities();
              if (!disposed && latest) {
                let activeNow = null;
                if (latest.local_identity?.session_cookie_present === true) {
                  try { activeNow = (await client.session())?.account || null; }
                  catch (recheckErr) { if (!isInvalidAccountSession(recheckErr)) activeNow = undefined; }
                }
                if (!disposed) {
                  capabilities = latest;
                  if (activeNow) {
                    await refresh(true);
                    setNotice(() => label(
                      "检测到其他标签页已完成新登录，已同步当前账号。",
                      "Detected a new sign-in from another tab and synced the active account.",
                    ));
                    return;
                  }
                  staleSession = !account && activeNow === null && latest.local_identity?.session_cookie_present === true;
                  staleCsrf = staleSession && typeof latest.csrf_token === "string" ? latest.csrf_token : null;
                }
              }
            } catch { /* Preserve original session error diagnostic. */ }
          }
        }
        if (error.code === "authentication_failed" && ["/passkeys/authentication/complete", "/native-key/complete", "/email/login/complete"].includes(error.endpoint)) {
          loginCredentialMissing = true;
        }
        if (error.code === "control_elsewhere") {
          takeover = error.payload;
          setNotice(() => {
            const base = label(
              "此世界已有控制会话，可能来自原页面、其他标签页或设备。你可以保留原会话控制，或明确选择在此页面继续。",
              "This world already has an active control session from another tab or device. You can keep control on the original session or explicitly continue here.",
            );
            return pendingOperation ? `${base} ${accountErrorNotice(error, undefined, currentLocale)}` : base;
          });
        } else if (error.next_action === "check_original_operation" || error.payload?.next_action === "check_original_operation" || error.code === "operation_pending") {
          pendingOperation = error.pending_operation_id || error.payload?.operation_id;
          setNotice(() => {
            const base = label(
              "原操作结果尚未确定，请核对原操作进度；不要重新创建账号或更换恢复候选。",
              "The outcome of the original operation is undetermined. Check its progress instead of creating a new account or replacing the recovery candidate.",
            );
            return pendingOperation ? `${base} ${accountErrorNotice(error, undefined, currentLocale)}` : base;
          });
        } else {
          setNotice(() => accountErrorNotice(error, undefined, currentLocale));
        }
      }
    }
    finally { busy = false; render(); }
  }
  async function protect(intent) {
    const id = account.account_id, revision = generation;
    const current = () => !disposed && revision === generation && account?.account_id === id;
    const result = await client.firstBind(intent, id, current);
    if (!current()) return;
    checkingProtection = ["pending", "sign_in", "cleanup"].includes(result);
    awaitingLogin = checkingProtection;
    setNotice(() => firstBindNotice(result, label));
  }
  function render() {
    if (disposed) return;
    root.replaceChildren(); root.setAttribute("aria-busy", String(busy));
    if (account || !inGateDialog) {
      root.append(element("h2", account ? label("账号与安全", "Account & Security") : label("进入 Oasis7", "Enter Oasis7")));
    }
    const signInCopy = existingOnly
      ? label("请使用账号已绑定的通行密钥登录。", "Use a passkey linked to your account.")
      : label("使用通行密钥，通过指纹、面容或设备解锁创建账号，无需填写邮箱。", "Use your fingerprint, face or device unlock. No email required.");
    const staleCopy = staleSessionGuidance();
    const defaultCopy = account
      ? label(
        "账号已登录。进入世界后才会申请玩家资格和控制会话。",
        "Account signed in. Player eligibility and control session are requested when entering the world.",
      )
      : (staleSession ? staleCopy : signInCopy);
    const promptWaitingCopy = (busy && awaitingPasskeyPrompt)
      ? label(
        "正在等待浏览器或设备确认通行密钥… 若未弹出系统验证窗口，可点击「取消通行密钥等待」改用其他方式。",
        "Waiting for your browser or device to confirm the passkey… If no system prompt appeared, click 'Cancel passkey prompt' to choose another method.",
      )
      : null;
    const status = element("p", promptWaitingCopy || notice || defaultCopy);
    status.setAttribute("role", "status"); root.append(status);
    if (busy && awaitingPasskeyPrompt && typeof client.cancelActivePasskeyPrompt === "function") {
      const cancelPromptButton = element("button", label("取消通行密钥等待", "Cancel passkey prompt"));
      cancelPromptButton.type = "button";
      cancelPromptButton.dataset.testid = "passkey-prompt-cancel";
      cancelPromptButton.addEventListener("click", () => { client.cancelActivePasskeyPrompt("passkey_cancelled"); });
      root.append(cancelPromptButton);
    }
    if (!account && staleSession) {
      if (notice && !notice.includes("上次登录已失效") && !notice.includes("Previous sign-in expired")) {
        root.append(element("p", staleCopy));
      }
      root.append(button(label("清理失效会话", "Clear expired session"), clearStaleSession));
    }
    if (!account && sessionReverifyNeeded && !pendingOperation) {
      root.append(button(label("重新确认当前登录会话", "Re-check current sign-in session"), async () => {
        await refresh(true);
        sessionReverifyNeeded = false;
        return "refreshed";
      }));
    }
    if (pendingOperation) {
      root.append(element("p", label(`待核对操作：${pendingOperation}`, `Pending operation: ${pendingOperation}`)));
      root.append(button(label("重新确认当前登录会话", "Re-check current sign-in session"), () => refresh(true)));
      root.append(button(label("核对原操作进度", "Check original operation progress"), async () => {
        const result = await client.operation(pendingOperation);
        if (["consumed", "committed", "operation_committed"].includes(result.phase || result.state)) {
          pendingOperation = null;
          setNotice(() => label(
            "原操作已完成。若当前没有登录会话，请使用已登记的登录方式重新登录。",
            "Original operation completed. If no active session exists yet, sign in with a registered method.",
          ));
        } else if (["cancelled", "expired", "exhausted"].includes(result.phase || result.state)) {
          pendingOperation = null;
          setNotice(() => label(
            "原操作已结束，可以重新发起认证。",
            "Original operation has ended. You can start authentication again.",
          ));
        } else {
          setNotice(() => label(
            "原操作仍在等待确认，尚未提交。可继续核对，或点击「取消待定操作并重试」释放挑战后重新发起。",
            "The original operation is still awaiting confirmation and has not committed. Check again, or click 'Cancel pending operation & retry' to release the challenge.",
          ));
          return "refreshed";
        }
      }));
      if (typeof client.cancelCeremony === "function") {
        root.append(button(label("取消待定操作并重试", "Cancel pending operation & retry"), async () => {
          const cancelled = await client.cancelCeremony(pendingOperation);
          if (["consumed", "committed", "operation_committed"].includes(cancelled.phase || cancelled.state)) {
            pendingOperation = null;
            setNotice(() => label(
              "原操作在取消前已完成。若当前没有登录会话，请使用已登记的登录方式重新登录。",
              "The original operation completed before cancellation. If no active session exists yet, sign in with a registered method.",
            ));
          } else if (["cancelled", "ceremony_cancelled", "expired", "exhausted"].includes(cancelled.phase || cancelled.state)) {
            pendingOperation = null;
            setNotice(() => label(
              "已取消原待定操作，可以重新发起认证。",
              "Cancelled the pending operation. You can start authentication again.",
            ));
          }
          await refresh(true);
          return "refreshed";
        }));
      }
    }
    if (!account) {
      const registerButton = button(label("免邮箱创建账号", "Create account without email"), async () => {
        const result = await client.register();
        if (result.next_action === "fresh_authentication" || result.phase === "operation_committed") {
          awaitingLogin = true; pendingOperation = null;
          setNotice(() => label(
            "账号已创建。请使用刚登记的通行密钥重新登录，再申请进入世界。",
            "Account created. Sign in with your newly registered passkey before entering the world.",
          ));
        }
        await refresh(true);
      }, !capabilities.registration_enabled || !capabilities.passkey?.available);
      const loginButton = button(label("使用通行密钥登录", "Sign in with passkey"), async () => {
        const result = await client.login();
        if (result.next_action === "fresh_authentication" || result.phase === "operation_committed") {
          awaitingLogin = true; pendingOperation = null;
          setNotice(() => label(
            "原登录操作已完成，但当前浏览器没有登录会话。请重新进行通行密钥认证。",
            "Original sign-in completed, but this browser has no active session. Authenticate with your passkey again.",
          ));
        }
        await refresh(true);
      }, !capabilities.passkey?.available);
      if (existingOnly && !loginCredentialMissing) {
        root.append(loginButton);
        if (capabilities.registration_enabled && capabilities.passkey?.available) {
          root.append(button(label("原通行密钥已丢失或节点已重建？显示创建新账号入口", "Lost passkey or server rebuilt? Show new account creation"), () => {
            loginCredentialMissing = true;
            render();
            return "refreshed";
          }));
        }
      } else if (existingOnly || awaitingLogin) root.append(loginButton, registerButton);
      else root.append(registerButton, loginButton);
      if (capabilities.native_key?.available) {
        if (importedKeyDisclosure && importedKeyDisclosure.dataset?.importedKeyMode !== "login") {
          importedKeyDisclosure.__clearImportedKeyInputs?.();
          importedKeyDisclosure = null;
        }
        importedKeyDisclosure = renderImportedKey(root, {
          account, busy, client, locale: currentLocale, run, isActive: () => !disposed,
          onAuthenticated: () => refresh(true), reuseDisclosure: importedKeyDisclosure,
        });
      }
      renderAccountEmailRecovery(root, { state: emailRecoveryState, account, credentials: credentialList, capabilities, client, locale: currentLocale, run, render });
      return;
    }
    root.append(element("p", account.display_name || label("玩家", "Player")));
    if (onJoinWorld) root.append(button(existingOnly ? label("继续游戏", "Continue playing") : label("进入世界", "Enter World"), () => onJoinWorld(account)));
    if (takeover && onJoinWorld) {
      root.append(button(label("确认在此设备继续，替换原世界控制", "Continue on this device and replace previous control"), async () => {
        await onJoinWorld(account, { takeover: true, expectedEpoch: takeover.world_session_epoch ?? takeover.expected_epoch }); takeover = null;
      }));
      root.append(button(label("保持原设备控制", "Keep control on original device"), () => { takeover = null; }));
    }
    async function performLogout() {
      importedKeyDisclosure?.__clearImportedKeyInputs?.(); importedKeyDisclosure = null;
      custody.clear();
      clearEmailRecoveryState();
      client.clearRecoveryCache?.();
      await client.logout();
      staleSession = false; staleCsrf = null; sessionReverifyNeeded = false;
      loginCredentialMissing = false; pendingOperation = null; takeover = null;
      invalidate();
    }
    if (renderProtection(root, { account, authentication, capabilities, label, element, button, protect,
      pending: !!pendingOperation, checking: checkingProtection, logout: performLogout })) return;
    for (const [field, error] of Object.entries(managementErrors)) {
      root.append(element("p", accountErrorNotice(error, field === "credentials" ? "登录方式加载" : "会话列表加载", currentLocale)));
      root.append(button(
        field === "credentials" ? label("重试加载登录方式", "Retry loading sign-in methods") : label("重试加载会话列表", "Retry loading active sessions"),
        () => loadManagement(generation, [field]),
      ));
    }
    root.append(element("h3", label("登录方式", "Sign-in Methods")));
    root.append(element("p", label(
      "一个通行密钥可能同步到多个设备；下方账号会话才表示各次登录。",
      "A single passkey may sync across multiple devices; active sessions below reflect individual sign-ins.",
    )));
    for (const credential of credentialList) {
      const row = element("div"); row.append(element("span", credential.label || label("通行密钥", "Passkey")));
      row.append(button(label("移除", "Remove"), () => credential.type === "email" ? client.unbindEmail(credential) : client.revokeCredential(credential))); root.append(row);
    }
    if (credentialList.some((key) => key.state === "active" && ["passkey", "native_key"].includes(key.type))) {
      root.append(button(label("添加备用通行密钥", "Add backup passkey"), () => client.addCredential()));
    }
    if (capabilities.native_key?.available) {
      if (importedKeyDisclosure && importedKeyDisclosure.dataset?.importedKeyMode !== "account") {
        importedKeyDisclosure.__clearImportedKeyInputs?.();
        importedKeyDisclosure = null;
      }
      importedKeyDisclosure = renderImportedKey(root, {
        account, busy, client, locale: currentLocale, run, isActive: () => !disposed,
        reuseDisclosure: importedKeyDisclosure,
      });
      if (credentialList.some(key => key.state === "active" && key.type === "passkey")) {
        root.append(button(label("改用通行密钥确认安全操作", "Use passkey for security confirmation"), () => client.clearImportedKey()));
      }
    }
    if (credentialsLoaded) {
      renderAccountEmailRecovery(root, { state: emailRecoveryState, account, credentials: credentialList, capabilities, client, locale: currentLocale, run, render });
    }
    custody.update(account, authentication, capabilities.custody_management);
    custody.renderInto(root);
    root.append(element("h3", label("已登录会话", "Active Sessions")));
    for (const session of sessionList) {
      const row = element("div");
      row.append(element("span", session.current ? label("当前会话", "Current session") : (session.device_label || label("未知设备", "Unknown device"))));
      row.append(button(
        session.current ? label("退出当前会话", "Sign out current session") : label("退出该会话", "Revoke session"),
        () => { if (session.current) custody.clear(); return client.revokeSession(session); },
      ));
      root.append(row);
    }
    root.append(button(label("退出登录", "Sign out"), performLogout));
  }
  function clearEmailRecoveryState() {
    for (const k of Object.keys(emailRecoveryState)) delete emailRecoveryState[k];
  }
  function invalidate() {
    const hadAccount = account;
    importedKeyDisclosure?.__clearImportedKeyInputs?.(); importedKeyDisclosure = null;
    custody.clear(); authentication = null; checkingProtection = false;
    account = null; credentialList = []; sessionList = []; managementErrors = {}; credentialsLoaded = false;
    client.clearImportedKey?.();
    if (hadAccount) {
      clearEmailRecoveryState();
      client.clearRecoveryCache?.();
    }
    onAccountState({ signedIn: false });
    if (hadAccount) onSessionInvalidated();
  }
  async function loadManagement(revision, fields = ["credentials", "sessions"]) {
    await Promise.all(fields.map(async field => {
      try {
        const result = await client[field]();
        if (disposed || revision !== generation || !account) return;
        if (field === "credentials") { credentialList = result.credentials || []; credentialsLoaded = true; }
        else sessionList = result.sessions || [];
        delete managementErrors[field];
      } catch (error) {
        if (disposed || revision !== generation || !account) return;
        if (isInvalidAccountSession(error)) { invalidate(); setNotice(() => accountErrorNotice(error, undefined, currentLocale)); }
        else {
          if (field === "credentials") { credentialList = []; credentialsLoaded = false; } else sessionList = [];
          managementErrors[field] = error;
        }
      }
      render();
    }));
  }
  async function refresh(notifyAuthenticated = false) {
    const revision = ++generation;
    // Capability failures cannot hide an otherwise valid session.
    const capabilityResult = client.capabilities().then(value => ({ value }), error => ({ error }));
    let nextAccount;
    try { const session = await client.session(); nextAccount = session.account || null;
      if (!disposed && revision === generation) { authentication = session.authentication || null; custody.update(nextAccount, authentication, capabilities.custody_management); } }
    catch (error) {
      if (!isInvalidAccountSession(error)) throw error;
      nextAccount = null;
      const anonymous = !account && (awaitingLogin || (!notifyAuthenticated && revision === 1)) &&
        error.code === "session_expired" && error.status === 401 && error.endpoint === "/session";
      if (!disposed && revision === generation && !anonymous && !checkingProtection) {
        setNotice(() => accountErrorNotice(error, "会话确认", currentLocale));
      }
    }
    if (disposed || revision !== generation) return;
    if (nextAccount?.account_id !== account?.account_id) {
      checkingProtection = false;
      clearEmailRecoveryState();
      client.clearRecoveryCache?.();
      importedKeyDisclosure?.__clearImportedKeyInputs?.();
      importedKeyDisclosure = null;
    }
    if (!nextAccount) invalidate();
    else {
      account = nextAccount;
      staleSession = false;
      staleCsrf = null;
      sessionReverifyNeeded = false;
      loginCredentialMissing = false;
      onAccountState({ signedIn: true, accountId: account.account_id });
      credentialList = []; sessionList = []; managementErrors = {}; credentialsLoaded = false;
    }
    render();
    if (notifyAuthenticated && account) onAuthenticated(account);
    if (account && account.protection !== "local_only" && authentication?.method !== "browser_local") void loadManagement(revision);
    const result = await capabilityResult;
    if (disposed || revision !== generation) return;
    if (result.value) {
      capabilities = result.value;
      let confirmedUnauthenticated = !account;
      if (!account && capabilities.local_identity?.session_cookie_present === true) {
        try {
          const rechecked = await client.session();
          if (disposed || revision !== generation) return;
          if (rechecked?.account) {
            clearEmailRecoveryState();
            client.clearRecoveryCache?.();
            account = rechecked.account;
            authentication = rechecked.authentication || null;
            staleSession = false;
            staleCsrf = null;
            sessionReverifyNeeded = false;
            loginCredentialMissing = false;
            setNotice(null);
            custody.update(account, authentication, capabilities.custody_management);
            onAccountState({ signedIn: true, accountId: account.account_id });
            if (notifyAuthenticated) onAuthenticated(account);
            if (account.protection !== "local_only" && authentication?.method !== "browser_local") void loadManagement(revision);
            confirmedUnauthenticated = false;
          }
        } catch (recheckError) {
          if (disposed || revision !== generation) return;
          if (!isInvalidAccountSession(recheckError)) confirmedUnauthenticated = false;
        }
      }
      staleSession = confirmedUnauthenticated && !account && capabilities.local_identity?.session_cookie_present === true;
      staleCsrf = staleSession && typeof capabilities.csrf_token === "string" ? capabilities.csrf_token : null;
      if (account && client.firstBind && capabilities.local_identity?.available === true) {
        const active = () => !disposed && revision === generation;
        const state = await client.firstBind("inspect", account.account_id, active, capabilities);
        if (!active()) return;
        if (state === "pending") checkingProtection = true;
      }
    } else setNotice(() => accountErrorNotice(result.error, "能力检查", currentLocale));
    render();
  }
  function setLocale(nextLocale) {
    if (disposed || currentLocale === nextLocale) return;
    currentLocale = nextLocale;
    custody.setLocale?.(currentLocale);
    if (noticeBuilder) notice = noticeBuilder();
    render();
  }
  render();
  refresh().catch(error => { if (!disposed) { setNotice(() => accountErrorNotice(error, "会话确认", currentLocale)); render(); } });
  return {
    refresh,
    setLocale,
    dispose() {
      unsubscribePromptState?.();
      client.cancelActivePasskeyPrompt?.();
      importedKeyDisclosure?.__clearImportedKeyInputs?.();
      importedKeyDisclosure = null;
      custody.dispose();
      client.clearImportedKey?.();
      disposed = true;
      ++generation;
      root.replaceChildren();
    },
  };
}
