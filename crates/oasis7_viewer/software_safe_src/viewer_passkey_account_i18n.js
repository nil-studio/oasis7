export function isEnglishAccountLocale(locale) {
  return String(locale || "").trim().toLowerCase().startsWith("en");
}

export function accountCopy(locale, zh, en) {
  return isEnglishAccountLocale(locale) ? en : zh;
}

const MESSAGES_ZH = {
  csrf_failed: "安全校验已失效，请刷新页面后重试。",
  origin_rejected: "当前页面来源不被账号服务接受，请从正式入口打开；若仍失败请联系维护者。",
  rate_limited: "请求过于频繁，请稍候再试。",
  invalid_request: "请求格式不符合账号服务要求，请检查输入或刷新页面。",
  clock_unhealthy: "账号服务时钟异常，请稍后重试并联系维护者。",
  ceremony_expired: "认证挑战已过期，请重新发起认证。",
  network_unavailable: "无法连接账号服务，请检查网络后重试。",
  account_response_invalid: "账号服务返回了无法解析的响应，请稍后重试并提供诊断信息。",
  session_expired: "登录会话已过期，请重新登录。",
  session_revoked: "登录会话已退出，请重新登录。",
  already_authenticated: "当前浏览器已有有效登录会话，不能覆盖现有会话创建新账号。请先重新确认当前会话；若需切换或注册新账号，请先退出当前账号。",
  account_frozen: "账号已冻结，请使用受支持的恢复或支持入口。",
  native_key_invalid: "请输入各 64 位十六进制的 Ed25519 公钥和私钥种子。",
  native_key_mismatch: "公钥与私钥不匹配，请检查输入。",
  native_key_unsupported: "当前环境或浏览器不支持导入密钥，请使用通行密钥。",
  native_challenge_invalid: "登录挑战与当前服务不一致或已过期，请刷新重试。",
  authentication_failed: "认证失败。请检查密钥是否已绑定且未撤销；未绑定的密钥不会创建账号。若服务端已重建身份存储导致原绑定不存在，可通过已登记的恢复入口找回或创建新账号。",
  credential_conflict: "这把公钥已登记，无法重复绑定或转移到其他账号。",
  NotAllowedError: "操作已取消或超时。账号不会因此丢失，请重新点击。",
  passkey_cancelled: "已取消本次通行密钥验证；需要时可重新点击按钮继续。",
  passkey_unsupported: "当前浏览器无法使用通行密钥，请使用支持的浏览器、外部安全密钥或邮箱入口。",
  last_credential_protected: "请用另一把已登记的公钥凭证确认移除，并至少保留一把有效公钥。",
  reauth_required: "请使用已登记的公钥凭证确认这次操作。",
  state_changed: "账号状态已经变化，请刷新后重新确认。",
  registration_closed: "当前暂不开放新账号；已有账号仍可登录。",
  recovery_not_ready: "恢复保护期尚未结束，或通知仍待确认。请核对申请状态与最早完成时间。",
  recovery_expired: "恢复申请已经到期，请重新验证已绑定邮箱。",
  email_unavailable: "邮箱服务暂时不可用；通行密钥登录仍可继续使用。",
  recovery_unavailable: "当前环境未开放邮箱恢复，请使用其他已登记的登录方式。",
  identity_store_unavailable: "账号服务暂时不可用，请稍后重试；服务故障不代表账号丢失，请勿清除浏览器数据。",
  world_recovery_scope_unavailable: "当前世界范围尚未完成权威同步，请等待原请求范围确认后继续。",
  world_recovery_context_changed: "世界或账号控制上下文已改变。请先核对原请求范围，不要用新请求重复原操作。",
  original_gameplay_outcome_pending: "原玩法请求的结果尚未确定。请等待原请求的权威结果，不要重复领取或更换控制身份。",
  world_recovery_pending_control: "原控制切换仍在核对中。请先确认原控制请求的结果，再提交玩法操作。",
  world_recovery_context_in_use: "原页面仍在使用此世界的恢复上下文。请返回原页面继续，或新开页面并明确确认控制；本页面不会自动接管。",
  world_recovery_unavailable: "无法安全恢复原世界控制上下文。请保留原页面；需要更换控制时，请重新确认会话并明确选择接管。",
};

const MESSAGES_EN = {
  csrf_failed: "Security check expired. Refresh the page and try again.",
  origin_rejected: "This page origin is rejected by the account service. Open the canonical entry URL or contact the maintainer.",
  rate_limited: "Too many requests. Please wait a moment and try again.",
  invalid_request: "The request format was rejected by the account service. Check your input or refresh the page.",
  clock_unhealthy: "Account service clock is unhealthy. Try again later and contact the maintainer.",
  ceremony_expired: "Authentication challenge expired. Start the authentication again.",
  network_unavailable: "Cannot reach the account service. Check your network connection and retry.",
  account_response_invalid: "The account service returned an unreadable response. Try again later with diagnostics.",
  session_expired: "Sign-in session expired. Please sign in again.",
  session_revoked: "Sign-in session was signed out. Please sign in again.",
  already_authenticated: "An active sign-in session already exists in this browser and cannot be overwritten by a new account. Re-verify the current session first, or sign out before switching or registering.",
  account_frozen: "This account is frozen. Use a supported recovery or support channel.",
  native_key_invalid: "Enter 64-character hexadecimal values for both the Ed25519 public key and private key seed.",
  native_key_mismatch: "Public key and private key seed do not match. Check your input.",
  native_key_unsupported: "Imported keys are not supported in this browser or environment. Use a passkey instead.",
  native_challenge_invalid: "The sign-in challenge does not match this service or has expired. Refresh and try again.",
  authentication_failed: "Authentication failed. Verify that the key is linked and active; unlinked keys never create a new account. If the server rebuilt its identity store, recover via a linked method or create a new account.",
  credential_conflict: "This public key is already registered and cannot be linked again or transferred to another account.",
  NotAllowedError: "Operation was cancelled or timed out. Your account is safe; click again to retry.",
  passkey_cancelled: "Passkey verification was cancelled. Click the button again whenever you are ready to continue.",
  passkey_unsupported: "Passkeys are unavailable in this browser. Use a supported browser, hardware security key, or email sign-in.",
  last_credential_protected: "Confirm removal with another registered public-key credential and keep at least one active public key.",
  reauth_required: "Confirm this action with a registered public-key credential.",
  state_changed: "Account state changed. Refresh and verify again.",
  registration_closed: "New account registration is currently closed; existing accounts can still sign in.",
  recovery_not_ready: "Recovery hold period has not finished or notifications are still pending. Check the request status and earliest completion time.",
  recovery_expired: "Recovery request expired. Re-verify your linked email address.",
  email_unavailable: "Email service is temporarily unavailable; passkey sign-in remains available.",
  recovery_unavailable: "Email recovery is not enabled in this environment. Use another linked sign-in method.",
  identity_store_unavailable: "Account service is temporarily unavailable. Try again shortly; service outages do not erase your account—do not clear browser data.",
  world_recovery_scope_unavailable: "Authoritative world scope sync is still pending. Wait for the original request scope to settle before continuing.",
  world_recovery_context_changed: "World or account control context changed. Check the original request scope first instead of repeating the action.",
  original_gameplay_outcome_pending: "The original gameplay request outcome is still pending. Wait for the authoritative result without repeating claims or switching identities.",
  world_recovery_pending_control: "Original control handover is still being verified. Confirm its outcome before submitting gameplay actions.",
  world_recovery_context_in_use: "Another page is still using this world recovery context. Return to that page or explicitly confirm control takeover.",
  world_recovery_unavailable: "Cannot safely restore the original world control context. Keep the original page open, or re-verify your session and explicitly choose takeover.",
};

const ENDPOINTS_ZH = {
  "/capabilities": "能力检查",
  "/session": "会话确认",
  "/credentials": "登录方式加载",
  "/sessions": "会话列表加载",
  "/logout": "清理登录会话",
  "/actions": "创建安全操作授权",
  "/native-key/options": "创建密钥挑战",
  "/native-key/complete": "提交密钥认证",
  "/passkeys/registration/options": "创建通行密钥注册挑战",
  "/passkeys/registration/complete": "提交通行密钥注册",
  "/passkeys/authentication/options": "创建通行密钥挑战",
  "/passkeys/authentication/complete": "提交通行密钥认证",
  "/local-identity/options": "创建本机身份挑战",
  "/local-identity/complete": "提交本机身份验证",
  "/email/login/options": "发送邮箱登录验证码",
  "/email/login/complete": "提交邮箱登录验证",
  "/email/binding/options": "发送邮箱绑定验证码",
  "/email/binding/complete": "提交邮箱绑定验证",
  "/email/unbind": "解绑登录邮箱",
  "/world/join": "申请进入世界",
  "/world/refresh": "续期世界控制会话",
  "/world/release": "释放世界控制会话",
};

const ENDPOINTS_EN = {
  "/capabilities": "Capability check",
  "/session": "Session check",
  "/credentials": "Sign-in methods load",
  "/sessions": "Active sessions load",
  "/logout": "Clear sign-in session",
  "/actions": "Create security action authorization",
  "/native-key/options": "Create key challenge",
  "/native-key/complete": "Submit key authentication",
  "/passkeys/registration/options": "Create passkey registration challenge",
  "/passkeys/registration/complete": "Submit passkey registration",
  "/passkeys/authentication/options": "Create passkey challenge",
  "/passkeys/authentication/complete": "Submit passkey authentication",
  "/local-identity/options": "Create local identity challenge",
  "/local-identity/complete": "Submit local identity verification",
  "/email/login/options": "Send email sign-in code",
  "/email/login/complete": "Submit email sign-in verification",
  "/email/binding/options": "Send email binding code",
  "/email/binding/complete": "Submit email binding verification",
  "/email/unbind": "Unlink sign-in email",
  "/world/join": "Request world entry",
  "/world/refresh": "Renew world control session",
  "/world/release": "Release world control session",
};

const STAGES_EN = {
  "账号请求": "Account request",
  "能力检查": "Capability check",
  "会话确认": "Session check",
  "登录方式加载": "Sign-in methods load",
  "会话列表加载": "Active sessions load",
  "系统通行密钥验证": "System passkey verification",
  "核对原登录挑战": "Original sign-in challenge check",
  "本地密钥签名": "Local key signing",
  "本地密钥导入": "Local key import",
  "创建安全操作授权": "Create security action authorization",
  "创建本机身份挑战": "Create local identity challenge",
  "提交本机身份验证": "Submit local identity verification",
  "发送邮箱登录验证码": "Send email sign-in code",
  "提交邮箱登录验证": "Submit email sign-in verification",
  "发送邮箱绑定验证码": "Send email binding code",
  "提交邮箱绑定验证": "Submit email binding verification",
  "解绑登录邮箱": "Unlink sign-in email",
  "申请进入世界": "Request world entry",
  "续期世界控制会话": "Renew world control session",
  "释放世界控制会话": "Release world control session",
  "邮箱账号恢复": "Email account recovery",
  "验证安全操作身份": "Verify security action identity",
  "取消认证挑战": "Cancel authentication challenge",
  "查询操作进度": "Check operation progress",
  "移除登录凭证": "Remove sign-in credential",
  "撤销登录会话": "Revoke sign-in session",
};

function resolveEndpointStage(path, en) {
  if (typeof path !== "string") return null;
  const clean = path.split("?")[0];
  const table = en ? ENDPOINTS_EN : ENDPOINTS_ZH;
  if (table[clean]) return table[clean];
  if (/^\/recovery(\/|$)/.test(clean)) return en ? "Email account recovery" : "邮箱账号恢复";
  if (/^\/actions\/[^/]+\/(reauth|email)\//.test(clean)) return en ? "Verify security action identity" : "验证安全操作身份";
  if (/^\/ceremonies\/[^/]+\/cancel$/.test(clean)) return en ? "Cancel authentication challenge" : "取消认证挑战";
  if (/^\/operations\/[^/]+$/.test(clean)) return en ? "Check operation progress" : "查询操作进度";
  if (/^\/credentials\/[^/]+\/revoke$/.test(clean)) return en ? "Remove sign-in credential" : "移除登录凭证";
  if (/^\/sessions\/[^/]+\/revoke$/.test(clean)) return en ? "Revoke sign-in session" : "撤销登录会话";
  return null;
}

export function formatAccountErrorNotice(error, stage = "账号请求", locale) {
  const en = isEnglishAccountLocale(locale);
  const code = error.code || error.message;
  const cleanPath = typeof error.endpoint === "string" ? error.endpoint.split("?")[0] : null;
  const registrationStale = code === "session_expired"
    && ["/passkeys/registration/options", "/passkeys/registration/complete", "/local-identity/options", "/local-identity/complete"].includes(cleanPath);
  const dict = en ? MESSAGES_EN : MESSAGES_ZH;
  const fallback = en
    ? "Operation did not complete. Retry or choose another registered sign-in method."
    : "操作未完成，请重试或选择其他已登记的登录方式。";
  const staleMsg = en
    ? "Previous sign-in expired and the browser still carries a stale session cookie, so no registration challenge was created yet. Session expiry does not delete your account: sign in with your existing credentials if retained, or click 'Clear expired session' first to create a new account."
    : "上次登录已失效，浏览器仍携带旧会话 Cookie，暂未创建注册挑战。会话过期不代表账号已删除：若原账号仍保留，可直接使用原凭据登录；若需创建新账号，请先点击「清理失效会话」。";
  const message = registrationStale ? staleMsg : (dict[code] || dict[error.name] || fallback);
  const safe = (value) => (typeof value === "string" && /^[A-Za-z0-9_-]{1,96}$/.test(value) ? value : null);
  // Never render raw exception/response text, request bodies, query strings or tokens.
  const endpoint = resolveEndpointStage(cleanPath, en);
  const safePath = endpoint && cleanPath && /^\/[A-Za-z0-9/_-]+$/.test(cleanPath) ? cleanPath : null;
  const STAGES_ZH = Object.fromEntries(Object.entries(STAGES_EN).map(([zhLabel, enLabel]) => [enLabel, zhLabel]));
  const rawStage = error.stage || endpoint || stage;
  const resolvedStage = en ? (STAGES_EN[rawStage] || rawStage) : (STAGES_ZH[rawStage] || rawStage);
  const hasKnownMessage = registrationStale || Boolean(dict[code] || dict[error.name]);
  const hasServerDiagnosticContext = Number.isInteger(error.status) || Boolean(safe(error.diagnostic_id));
  const details = [
    (!hasKnownMessage || hasServerDiagnosticContext) ? safe(code) : null,
    Number.isInteger(error.status) ? `HTTP ${error.status}` : null,
    safe(error.diagnostic_id)
      ? (en ? `Diagnostic ID ${error.diagnostic_id}` : `诊断编号 ${error.diagnostic_id}`)
      : null,
  ].filter(Boolean);
  const recovery = error.recovery_window_expired
    ? (en
      ? " The original operation exceeded the status retention window and its outcome remains undetermined. Refresh the page and check your active session first; if signed out, re-authenticate with a registered method. Refreshing will not undo an already committed operation."
      : " 原操作已超出查询保留窗口，结果仍未确定。请刷新页面，先确认当前会话；若未登录，再使用已登记方式重新认证。刷新不会撤销可能已提交的原操作。")
    : "";
  if (en) {
    return `${resolvedStage}: ${message}${safePath ? ` (${safePath})` : ""}${details.length ? ` [${details.join("; ")}]` : ""}${recovery}`;
  }
  return `${resolvedStage}：${message}${safePath ? `（${safePath}）` : ""}${details.length ? ` [${details.join("；")}]` : ""}${recovery}`;
}

const SURFACE_COPY = {
  probing_status: [
    "正在检查当前登录状态与可用账号入口，请稍候…",
    "Checking current sign-in status and available account entry…",
  ],
  stale_session_guidance: [
    "上次登录已失效（检测到浏览器残留旧会话 Cookie，会话过期不代表账号已删除）。若服务端账号仍保留，可直接使用原通行密钥或已绑定密钥登录；若需创建新账号或清除残留会话，请点击「清理失效会话」。",
    "Previous sign-in expired (a residual session cookie was detected; session expiry does not mean your account was deleted). If your account is retained on the server, sign in with your linked passkey or key; to create a new account or clear the residual session, click 'Clear expired session'.",
  ],
  stale_cleanup_active_synced: [
    "检测到当前浏览器已有有效登录会话，已同步当前账号，未执行旧会话清理。",
    "An active sign-in session already exists in this browser. Synced the current account without clearing it.",
  ],
  stale_session_cleared: [
    "失效会话已清理。若原账号仍在服务端，可使用原凭据登录；也可创建新账号。",
    "Expired session cleared. Sign in with your existing credentials if your account is retained, or create a new account.",
  ],
  stale_cleanup_tab_synced: [
    "其他标签页已完成新登录，已停止旧会话清理并同步当前账号。",
    "Another tab completed a new sign-in. Stopped the stale cleanup and synced the active account.",
  ],
  stale_cleanup_state_changed: [
    "会话状态或安全校验已变化，已停止旧清理请求并刷新当前界面；请确认状态后再继续。",
    "Session state or security token changed. Stopped the stale cleanup request and refreshed the view.",
  ],
  already_authed_join: [
    "检测到当前浏览器已有有效登录会话，已同步当前账号，未创建新账号；请点击下方按钮进入世界完成角色绑定。",
    "An active sign-in session already exists in this browser. Synced the current account; click below to enter the world.",
  ],
  already_authed_sync: [
    "检测到当前浏览器已有有效登录会话，已同步当前账号，未创建新账号。",
    "An active sign-in session already exists in this browser. Synced the current account without creating a new one.",
  ],
  prompt_waiting: [
    "正在等待浏览器或设备确认通行密钥… 若未弹出系统验证窗口，可点击「取消通行密钥等待」改用其他方式。",
    "Waiting for your browser or device to confirm the passkey… If no system prompt appeared, click 'Cancel passkey prompt' to choose another method.",
  ],
  op_completed: [
    "原操作已完成。若当前没有登录会话，请使用已登记的登录方式重新登录。",
    "Original operation completed. If no active session exists yet, sign in with a registered method.",
  ],
  op_ended: [
    "原操作已结束，可以重新发起认证。",
    "Original operation has ended. You can start authentication again.",
  ],
  op_still_waiting: [
    "原操作仍在等待确认，尚未提交。可继续核对，或点击「取消待定操作并重试」释放挑战后重新发起。",
    "The original operation is still awaiting confirmation and has not committed. Check again, or click 'Cancel pending operation & retry' to release the challenge.",
  ],
  op_completed_before_cancel: [
    "原操作在取消前已完成。若当前没有登录会话，请使用已登记的登录方式重新登录。",
    "The original operation completed before cancellation. If no active session exists yet, sign in with a registered method.",
  ],
  op_cancelled: [
    "已取消原待定操作，可以重新发起认证。",
    "Cancelled the pending operation. You can start authentication again.",
  ],
};

export function passkeySurfaceCopy(key, locale) {
  const pair = SURFACE_COPY[key];
  return pair ? accountCopy(locale, pair[0], pair[1]) : "";
}
