import { isZhLocale } from "./viewer_i18n.js";

const CJK_RE = /[\u3400-\u9fff]/;

const ACTION_NAME_ZH = {
  prompt_control: "提示词控制",
  prompt_control_apply: "提示词控制",
  agent_chat: "对话指令",
  main_token_transfer: "主代币转账",
  gameplay_action: "玩法动作",
  live_control: "实时推进控制",
};

const TIER_NAME_ZH = {
  guest_session: "访客只读会话",
  player_session: "玩家会话",
  strong_auth: "强认证",
};

function actionLabelZh(actionId) {
  const key = String(actionId || "").trim();
  return ACTION_NAME_ZH[key] || key || "该操作";
}

function tierLabelZh(tierId) {
  const key = String(tierId || "").trim();
  return TIER_NAME_ZH[key] || key || "对应权限";
}

const CAPABILITY_CODE_REASON_ZH = {
  prompt_protocol_negotiating: "正在确认当前连接是否支持提示词操作。",
  prompt_protocol_unsupported: "当前连接未协商提示词结果，暂时无法预览、应用或回滚。",
  prompt_authority_epoch_unavailable: "正在等待运行时确认当前授权版本。",
  prompt_session_not_ready: "提示词控制正在等待当前已注册的玩家会话就绪。",
  prompt_binding_not_ready: "提示词控制正在等待当前 Agent 绑定恢复确认。",
  prompt_version_unavailable: "提示词控制正在等待当前获准的提示词版本号。",
  canonical_owner_not_ready: "正在核对你对该 Agent 的控制资格。请等待同步；若未恢复，请刷新玩法快照。",
};

const EXACT_AUTH_REASON_ZH = new Map([
  ["guest session has already been superseded by the current preview player auth lane", "访客会话已被当前本地预览玩家认证通道接替。"],
  ["guest session has already been superseded by a hosted-issued player identity", "访客会话已被托管签发的玩家身份接替。"],
  ["this browser is still guest-only; hosted public join must complete hosted account login before low-risk interaction unlocks", "当前浏览器仍为只读访客；公开托管入口需先完成托管账号登录才能解锁基础交互。"],
  ["viewer auth bootstrap is unavailable, so the browser cannot leave guest session", "观察器认证引导不可用，当前浏览器暂无法退出访客会话。"],
  ["viewer auth bootstrap is unavailable", "观察器认证引导不可用。"],
  ["player interaction is currently unlocked through legacy viewer auth bootstrap in trusted preview mode", "当前处于受信任本地预览模式，已通过本地预览认证引导解锁玩家交互。"],
  ["player interaction is unlocked through hosted-issued player_id + browser device session plus an in-memory browser-generated ed25519 session key", "已通过托管签发的玩家身份、浏览器设备会话与内存会话密钥解锁玩家交互。"],
  ["player interaction is unlocked through hosted-issued player_id", "已通过托管签发的玩家身份解锁玩家交互。"],
  ["browser device session is ready; runtime player-session registration is still in progress", "浏览器设备会话已就绪，正在向运行时注册玩家会话。"],
  ["hosted player identity exists, but runtime registration still needs recovery", "已获取托管玩家身份，但运行时会话注册仍待恢复。"],
  ["player session upgrade/login is still pending hosted account verification", "玩家会话登录与升级仍在等待托管账号验证完成。"],
  ["viewer auth bootstrap is missing or incomplete", "观察器认证引导缺失或不完整。"],
  ["strong auth remains a separate upgrade plane; viewer already supports hosted player-session issue/reconnect/release, but backend reauth stays preview-only for prompt_control and still does not unlock hosted access ready asset/governance proofs", "强认证属于独立升级平面；当前观察器已支持托管玩家会话签发、重连与释放，但提示词后端重认证仍处于预览阶段，尚未开放托管资产与治理证明。"],
  ["hosted preview backend reauth is available on this join lane after the browser acquires a player_session", "获取玩家会话后，可在此接入通道按需发起托管预览后端重认证。"],
  ["hosted preview backend reauth is available after the browser device-session-backed player_session has completed runtime registration for prompt_control", "基于浏览器设备会话的玩家会话完成运行时注册后，可使用提示词托管预览重认证。"],
  ["hosted preview backend reauth stays pending until the browser device-session-backed player_session finishes runtime registration", "需等待浏览器设备会话对应的玩家会话完成运行时注册后，才能启用托管预览重认证。"],
  ["trusted_local_preview keeps prompt_control on the legacy local preview lane; hosted/public strong_auth still remains outside this window", "受信任本地预览通过本地预览通道保留提示词控制；公开托管强认证仍在此范围之外。"],
  ["trusted local preview currently allows this strong-auth-marked action through preview bootstrap", "受信任本地预览当前允许通过预览引导执行该强认证动作。"],
  ["prompt_control stays enabled only in trusted_local_preview via legacy viewer auth bootstrap; hosted/public strong_auth remains pending", "提示词控制仅在受信任本地预览模式下启用；公开托管强认证仍待开放。"],
  ["player_session is active via legacy viewer auth bootstrap preview", "玩家会话已通过本地预览认证引导激活。"],
  ["prompt control is waiting for a current registered player session", "提示词控制正在等待当前已注册的玩家会话就绪。"],
  ["prompt control is waiting for a current agent binding recovery ack", "提示词控制正在等待当前 Agent 绑定恢复确认。"],
  ["prompt control is waiting for the authorized prompt version", "提示词控制正在等待当前获准的提示词版本号。"],
]);

const EXACT_AUTH_NOTICE_ZH = new Map([
  ["reload recovery is unavailable in this browser; keep this page open or explicitly confirm control again after reload.", "当前浏览器不支持刷新自动恢复；请保持本页开启，或在刷新后重新确认控制权。"],
  ["reload recovery is unavailable in this browser. continuing in this page requires the current control context.", "当前浏览器不支持刷新自动恢复；继续在本页操作需要保持当前控制上下文。"],
  ["original request outcome unknown; waiting for its authoritative result", "原请求执行结果待确认；正在等待权威结果。"],
  ["authentication session was invalidated", "登录认证会话已失效。"],
  ["hosted browser session is unavailable", "托管浏览器会话不可用。"],
  ["hosted player session released locally", "已在本地释放托管玩家会话。"],
  ["hosted player session refresh failed; retry to recover this browser session", "托管玩家会话刷新失败；请重试以恢复当前浏览器会话。"],
  ["legacy preview player session was revoked", "本地预览玩家会话已被回收。"],
  ["hosted player session was revoked", "托管玩家会话已被回收。"],
  ["hosted player session failed", "托管玩家会话异常中断。"],
  ["hosted authorization expired", "托管授权已过期。"],
  ["sign-in required", "需要登录账号。"],
  ["missing", "未配置"],
]);

export function localizeAuthNoticeText(value, locale) {
  const raw = typeof value === "string" ? value.trim() : "";
  if (!raw || !isZhLocale(locale) || CJK_RE.test(raw)) {
    return value;
  }
  const lower = raw.toLowerCase();
  const exactNotice = EXACT_AUTH_NOTICE_ZH.get(lower) || EXACT_AUTH_REASON_ZH.get(lower);
  if (exactNotice) {
    return exactNotice;
  }
  const switchedMatch = raw.match(/^Player session switched to (.+)\.$/i);
  if (switchedMatch) {
    const target = switchedMatch[1].trim() === "requested agent" ? "目标 Agent" : switchedMatch[1].trim();
    return `玩家会话已切换至 ${target}。`;
  }
  const switchingMatch = raw.match(/^Switching player session to (.+?)\.\.\.$/i);
  if (switchingMatch) {
    const target = switchingMatch[1].trim() === "requested agent" ? "目标 Agent" : switchingMatch[1].trim();
    return `正在将玩家会话切换至 ${target}…`;
  }
  const rebindMatch = raw.match(/^Requested agent (.+) needs explicit rebind; retrying now\.$/i);
  if (rebindMatch) {
    return `目标 Agent ${rebindMatch[1].trim()} 需要显式重新绑定，正在自动重试。`;
  }
  const takeoverMatch = raw.match(/^Local test player is taking over (.+) from an earlier local test session\.$/i);
  if (takeoverMatch) {
    return `本地测试玩家正在从先前的本地测试会话接管 ${takeoverMatch[1].trim()}。`;
  }
  return value;
}

export function localizeAuthSurfaceReason(reason, locale, code = null) {
  if (!isZhLocale(locale)) {
    return reason;
  }
  if (code && CAPABILITY_CODE_REASON_ZH[code]) {
    return CAPABILITY_CODE_REASON_ZH[code];
  }
  const raw = typeof reason === "string" ? reason.trim() : "";
  if (!raw || CJK_RE.test(raw)) {
    return reason;
  }
  const exact = EXACT_AUTH_REASON_ZH.get(raw.toLowerCase());
  if (exact) {
    return exact;
  }

  const backendReauthAvail = raw.match(/^([A-Za-z0-9_.-]+) is available through browser-local player auth plus backend re-authorization$/i);
  if (backendReauthAvail) {
    return `${actionLabelZh(backendReauthAvail[1])}可通过浏览器本地玩家认证配合后端重认证执行。`;
  }
  const requiresPlayerBeforeUpgrade = raw.match(/^([A-Za-z0-9_.-]+) requires player_session before backend re-authorization can upgrade it to strong_auth$/i);
  if (requiresPlayerBeforeUpgrade) {
    return `${actionLabelZh(requiresPlayerBeforeUpgrade[1])}需要先获取玩家会话，随后才能通过后端重认证升级为强认证。`;
  }
  const requiresTierGuest = raw.match(/^([A-Za-z0-9_.-]+) requires ([A-Za-z0-9_.-]+); current browser remains guest_session only$/i);
  if (requiresTierGuest) {
    return `${actionLabelZh(requiresTierGuest[1])}需要${tierLabelZh(requiresTierGuest[2])}，当前浏览器仍处于只读访客会话。`;
  }
  const allowedLane = raw.match(/^([A-Za-z0-9_.-]+) is allowed on the ([A-Za-z0-9_.-]+) lane$/i);
  if (allowedLane) {
    return `${actionLabelZh(allowedLane[1])}已在${tierLabelZh(allowedLane[2])}通道开放。`;
  }
  const stillStrongHosted = raw.match(/^([A-Za-z0-9_.-]+) still requires strong_auth on the hosted public join path;/i);
  if (stillStrongHosted) {
    return `公开托管入口下的${actionLabelZh(stillStrongHosted[1])}仍需强认证；当前仅为本地预览会话，请完成后端重认证或改用私有操作平面。`;
  }
  const strongHosted = raw.match(/^([A-Za-z0-9_.-]+) requires strong_auth on the hosted public join path;/i);
  if (strongHosted) {
    return `公开托管入口下的${actionLabelZh(strongHosted[1])}需要强认证；请先获取玩家会话并完成托管重认证。`;
  }
  const strongerCustody = raw.match(/stronger hosted custody lane/i);
  if (strongerCustody) {
    return "高敏资产与主代币转账走独立强托管认证通道；当前页面仅开放正式玩法所需的最小动作面。";
  }
  const blockedRemoteBootstrap = raw.match(/^([A-Za-z0-9_.-]+) is blocked on remote-origin legacy bootstrap;/i);
  if (blockedRemoteBootstrap) {
    return `远端来源的传统预览引导已拦截${actionLabelZh(blockedRemoteBootstrap[1])}；请升级至强认证或使用私有操作平面。`;
  }
  const guestPublicJoin = raw.match(/^([A-Za-z0-9_.-]+) requires player_session; this browser is still guest_session only on the hosted public join path$/i);
  if (guestPublicJoin) {
    return `${actionLabelZh(guestPublicJoin[1])}需要玩家会话；当前浏览器在公开托管入口下仍为只读访客。`;
  }
  const missingBootstrap = raw.match(/^([A-Za-z0-9_.-]+) requires viewer auth bootstrap; current status:\s*(.+)$/i);
  if (missingBootstrap) {
    return `${actionLabelZh(missingBootstrap[1])}需要观察器认证引导（当前状态：${localizeAuthNoticeText(missingBootstrap[2], locale)}）。`;
  }
  return localizeAuthNoticeText(reason, locale);
}

export function localizeAuthReconnectCopy(reconnect, locale) {
  const raw = typeof reconnect === "string" ? reconnect.trim() : "";
  if (!raw || !isZhLocale(locale) || CJK_RE.test(raw)) {
    return reconnect;
  }
  if (/reconnect still depends on the current preview bootstrap/i.test(raw)) {
    return "当前重连仍依赖本地预览引导；切换至正式托管账号会话后才可使用托管重连与会话释放。";
  }
  if (/mint a fresh browser session key/i.test(raw) || /^reconnect_sync$/i.test(raw)) {
    return "页面重载将复用托管设备会话、自动签发新的浏览器会话密钥并优先执行重连同步。";
  }
  if (/runtime player-session restore is still pending/i.test(raw)) {
    return "托管设备会话已保存在本地，正在等待本次页面加载完成运行时玩家会话恢复。";
  }
  if (/hosted public join recovers by acquiring a player_session first/i.test(raw)) {
    return "公开托管入口需先获取玩家会话，随后通过重连同步恢复绑定状态。";
  }
  if (/page reload is possible once viewer auth bootstrap or hosted account login succeeds/i.test(raw)) {
    return "完成观察器认证引导或托管账号登录后，即可支持页面刷新自动恢复会话。";
  }
  return localizeAuthNoticeText(reconnect, locale);
}

export function localizeRendererFatalMessage(fatal, locale) {
  if (!fatal || typeof fatal !== "object") {
    return "";
  }
  const code = String(fatal.code || "renderer_fatal").trim();
  const message = String(fatal.message || "").trim();
  if (!isZhLocale(locale)) {
    return message ? `${code}: ${message}` : code;
  }
  if (CJK_RE.test(message)) {
    return `${code}：${message}`;
  }
  if (code === "pixel_world_context_lost") {
    return `${code}：世界图形上下文已丢失，请重新加载页面以重建图形画面。`;
  }
  if (code === "pixel_world_scope_changed" || code === "pixel_world_scope_snapshot_failed") {
    return `${code}：显示授权范围已变更，正在等待新的获准世界快照。`;
  }
  return message ? `${code}：${message}` : code;
}
