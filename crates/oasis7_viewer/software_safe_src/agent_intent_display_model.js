export const PLAYER_SAFE_COPY_SCHEMA_VERSION = 1;

export const INTENT_STATUS_LABELS = {
  proposed: ["已提出", "Proposed"],
  submitted: ["已提交", "Submitted"],
  accepted: ["已接受", "Accepted"],
  blocked: ["受阻", "Blocked"],
  completed: ["已完成", "Completed"],
  rejected: ["已拒绝", "Rejected"],
  expired: ["已过期", "Expired"],
  cancelled: ["已取消", "Cancelled"],
  superseded: ["已替换", "Replaced"],
};

export const AGENT_INTENT_SUMMARIES = Object.freeze({
  proposed: "Agent guidance is proposed and not yet accepted.",
  submitted: "Agent guidance was submitted and awaits runtime acceptance.",
  accepted: "Agent guidance accepted; the Agent will evaluate its next world action.",
  blocked: "Agent guidance is blocked pending a runtime recheck.",
  completed: "Agent guidance completed with a confirmed world receipt.",
  rejected: "Agent guidance was rejected by runtime authority.",
  expired: "Agent guidance expired before execution.",
  cancelled: "Agent guidance was cancelled before completion.",
  superseded: "Agent guidance was replaced by newer guidance.",
});

const REASON_ALLOWLIST = Object.freeze({
  insufficient_power: "Restore power to continue",
  policy_denied: "This instruction is not permitted",
  provider_unavailable: "Agent service is temporarily unavailable",
  provider_rejected: "Agent service rejected this instruction",
  missing_material: "World prerequisites changed before execution.",
  material_shortage: "World prerequisites changed before execution.",
  permission_changed: "The requested operation is no longer authorized.",
  ownership_changed: "The controlling session changed before completion.",
  world_precondition_changed: "The world position changed before execution.",
  precondition_changed: "The world position changed before execution.",
  agent_unavailable: "The Agent is not available for this intent.",
  duplicate_request: "The duplicate request was already recorded.",
  superseded_by_replacement: "A newer intent has taken over.",
});

const NEXT_STEP_ALLOWLIST = Object.freeze({
  unavailable: "Stop and refresh the world snapshot before retrying.",
  missing_receipt: "Wait for a committed world receipt, then refresh.",
  stale: "Refresh the world state before acting.",
  conflict: "Review the latest world state and reselect an intent.",
  reconnecting: "Wait for the runtime connection to recover.",
  control_lost: "Reselect the Agent after control is restored.",
  read_only: "Reselect the Agent in a controllable session.",
  unauthorized: "Request access before viewing this intent.",
  blocked: "Recheck runtime state before resuming.",
  rejected: "Review the latest world state before retrying.",
});

const NEXT_STEP_ALLOWLIST_ZH = Object.freeze({
  unavailable: "请先刷新世界快照后再重试。",
  missing_receipt: "等待世界提交回执后再刷新。",
  stale: "执行动作前请先刷新最新世界状态。",
  conflict: "请核对最新世界状态后重新选择意图。",
  reconnecting: "等待运行时连接恢复。",
  control_lost: "恢复控制权后重新选择该行动体。",
  read_only: "请在可控制的玩家会话中重新选择行动体。",
  unauthorized: "查看该意图前请先申请控制权限。",
  blocked: "继续推进前请先复核运行时状态。",
  rejected: "重试前请先核查最新世界状态。",
});

const AGENT_INTENT_SUMMARIES_ZH = Object.freeze({
  proposed: "行动体指引已提出，尚未获运行时受理。",
  submitted: "行动体指引已提交，正在等待运行时受理。",
  accepted: "行动体指引已受理，将在下一节拍评估世界动作。",
  blocked: "行动体指引暂时受阻，等待运行时复核。",
  completed: "行动体指引已完成并附带已确认世界回执。",
  rejected: "行动体指引已被运行时权限拒绝。",
  expired: "行动体指引在执行前已过期。",
  cancelled: "行动体指引在完成前已取消。",
  superseded: "行动体指引已由更新的指引接替。",
});

const REASON_ALLOWLIST_ZH = Object.freeze({
  insufficient_power: "需先恢复电力供应才可继续。",
  policy_denied: "当前策略不允许执行该指令。",
  provider_unavailable: "行动体推理服务暂时不可用。",
  provider_rejected: "行动体推理服务拒绝了该指令。",
  missing_material: "世界前置原料条件在执行前发生变化。",
  material_shortage: "世界前置原料条件在执行前发生变化。",
  permission_changed: "所请求的操作已不再具备授权。",
  ownership_changed: "控制会话在完成前已发生变更。",
  world_precondition_changed: "世界空间状态在执行前已变化。",
  precondition_changed: "世界空间状态在执行前已变化。",
  agent_unavailable: "该行动体当前无法执行此意图。",
  duplicate_request: "重复请求已被记录合并。",
  superseded_by_replacement: "较新的意图已接管当前执行。",
});

function localizeNextStepByKey(locale, key) {
  const zh = String(locale || "").toLowerCase().startsWith("zh");
  return (zh ? NEXT_STEP_ALLOWLIST_ZH[key] : null) || NEXT_STEP_ALLOWLIST[key] || "";
}

const ALLOWED_CONTROL_STATES = new Set(["controllable", "read_only", "control_lost", "unauthorized", "unavailable"]);
const ALLOWED_FRESHNESS = new Set(["current", "stale", "reconnecting", "conflict"]);
const TERMINAL_INTENT_STATUSES = new Set(["completed", "rejected", "expired", "cancelled", "superseded"]);
const COPY_KEY_FIELDS = ["copy_schema_version", "summary_schema_version", "player_copy_schema_version"];
const MAX_PLAYER_SAFE_COPY_CHARS = 160;
const SENSITIVE_INTERNAL_COPY = /system[_ ]?prompt|provider(?:[_ ]?rationale)?|chain[_ ]?of[_ ]?thought|memory\s*:|trace\s*:|debug\s*:|auth(?:[_ ]?(?:token|secret|proof)|\s*:)|cost[_ ]?cents/i;

function textValue(value) {
  return typeof value === "string" ? value.trim() : "";
}

export function boundedSafeText(value) {
  const normalized = textValue(value)
    .split(/\r?\n/)
    .filter((line) => !SENSITIVE_INTERNAL_COPY.test(line))
    .join(" ")
    .replace(/\s+/g, " ")
    .trim();
  if (!normalized) return "";
  const chars = Array.from(normalized);
  return chars.length <= MAX_PLAYER_SAFE_COPY_CHARS
    ? normalized
    : `${chars.slice(0, MAX_PLAYER_SAFE_COPY_CHARS - 1).join("")}…`;
}

function counterIdentity(value) {
  if (typeof value === "number") return Number.isSafeInteger(value) && value >= 0 ? String(value) : null;
  const raw = textValue(value);
  if (!/^\d+$/.test(raw)) return null;
  try { return BigInt(raw).toString(); } catch (_error) { return null; }
}

function hasAuthoritativePosition(intent) {
  return textValue(intent.agent_id).length > 0
    && textValue(intent.world_id).length > 0
    && counterIdentity(intent.reorg_epoch) !== null
    && counterIdentity(intent.logical_time) !== null
    && counterIdentity(intent.event_seq) !== null
    && counterIdentity(intent.updated_at) !== null;
}

export function hasReceiptReference(receiptRef, intent) {
  if (!receiptRef || typeof receiptRef !== "object") return false;
  const receiptIdentity = textValue(receiptRef.receipt_id);
  const receiptEventId = receiptIdentity.startsWith("world-event:")
    ? counterIdentity(receiptIdentity.slice("world-event:".length))
    : null;
  if (textValue(receiptRef.intent_id) !== textValue(intent?.intent_id)
    || textValue(receiptRef.world_id) !== textValue(intent?.world_id)
    || receiptEventId === null
    || receiptEventId === "0") return false;
  return counterIdentity(receiptRef.reorg_epoch) === counterIdentity(intent?.reorg_epoch)
    && counterIdentity(receiptRef.logical_time) === counterIdentity(intent?.logical_time)
    && counterIdentity(receiptRef.event_seq) === counterIdentity(intent?.event_seq);
}

export function agentIntentCopy(locale, key) {
  const zh = String(locale || "").toLowerCase().startsWith("zh");
  const values = {
    heading: ["当前意图", "Current Intent"],
    unavailable: ["意图不可用", "Intent unavailable"],
    hiddenControlLost: ["意图已隐藏 — 控制权丢失", "Intent hidden — control lost"],
    hiddenReadOnly: ["意图已隐藏 — 只读观察", "Intent hidden — read-only"],
    hiddenUnauthorized: ["意图已隐藏 — 未获授权", "Intent hidden — unauthorized"],
    stale: ["陈旧意图", "Stale intent"],
    current: ["当前", "Current"],
    reconnecting: ["重新连接中", "Reconnecting"],
    offline: ["意图不可用 — 世界连接已断开", "Intent unavailable — world connection lost"],
    needsConfirmation: ["需要确认", "Needs confirmation"],
    reason: ["原因", "Reason"],
    reasonUnavailable: ["原因暂不可用", "Reason unavailable"],
    nextStep: ["下一步", "Next step"],
    receipt: ["世界回执已确认", "World receipt confirmed"],
    receiptMissing: ["等待世界回执", "World receipt missing"],
    replayed: ["重复请求已合并；没有创建新的意图。", "Duplicate request coalesced; no new intent was created."],
    replaced: ["这条意图已由较新的意图接管。", "This intent was replaced by a newer intent."],
  }[key];
  return values ? values[zh ? 0 : 1] : key;
}

function statusLabel(locale, status) {
  const values = INTENT_STATUS_LABELS[status];
  return values ? values[String(locale || "").toLowerCase().startsWith("zh") ? 0 : 1] : "";
}

function unavailable(locale, nextStepKey = "unavailable", extra = {}) {
  const resolved = Object.prototype.hasOwnProperty.call(NEXT_STEP_ALLOWLIST, nextStepKey)
    ? localizeNextStepByKey(locale, nextStepKey)
    : nextStepKey;
  return { kind: "unavailable", label: agentIntentCopy(locale, "unavailable"), nextStep: resolved, receiptState: "not_applicable", ...extra };
}

function copyVersion(intent) {
  const explicit = COPY_KEY_FIELDS.map((field) => intent[field]).find((value) => value !== undefined && value !== null);
  return explicit === undefined ? PLAYER_SAFE_COPY_SCHEMA_VERSION : explicit;
}

function allowlistedIntentCopy(intent, status) {
  if (copyVersion(intent) !== PLAYER_SAFE_COPY_SCHEMA_VERSION) return { valid: false, value: "" };
  const expected = AGENT_INTENT_SUMMARIES[status];
  const key = textValue(intent.summary_key || intent.summaryKey);
  if (key && key !== status) return { valid: false, value: "" };
  const supplied = textValue(intent.summary ?? intent.message);
  if (!supplied || supplied !== expected) return { valid: false, value: "" };
  return { valid: true, value: expected };
}

function allowlistedReason(intent, status) {
  const key = textValue(intent.reason_code || intent.reason_key || intent.reasonKey).toLowerCase();
  const supplied = textValue(intent.reason_summary);
  if (!key) return supplied ? { valid: false, label: "", summary: "" } : { valid: true, label: "", summary: "" };
  if (!Object.prototype.hasOwnProperty.call(REASON_ALLOWLIST, key)) return { valid: false, label: "", summary: "" };
  const declaredKey = textValue(intent.reason_key || intent.reasonKey).toLowerCase();
  if (declaredKey && declaredKey !== key) return { valid: false, label: "", summary: "" };
  if (supplied && supplied !== REASON_ALLOWLIST[key]) return { valid: false, label: "", summary: "" };
  if (!TERMINAL_INTENT_STATUSES.has(status) && status !== "blocked") return { valid: true, label: "", summary: "" };
  return { valid: true, label: key, summary: REASON_ALLOWLIST[key] };
}

function allowlistedNextStep(intent, status, stateKind) {
  const declared = textValue(intent.next_step_key || intent.nextStepKey).toLowerCase();
  if (declared && !Object.prototype.hasOwnProperty.call(NEXT_STEP_ALLOWLIST, declared)) return { valid: false, value: "" };
  const fallbackKey = stateKind === "current" && (status === "blocked" || status === "rejected") ? status : stateKind;
  const resolvedKey = declared || fallbackKey;
  const expected = NEXT_STEP_ALLOWLIST[resolvedKey] || "";
  const supplied = textValue(intent.next_step || intent.next_step_hint);
  if (supplied && supplied !== expected) return { valid: false, key: "", value: "" };
  return { valid: true, key: resolvedKey, value: expected };
}

export function describeAgentIntent(intent, locale = "en", connectionStatus = "connected") {
  if (!intent || typeof intent !== "object") return unavailable(locale);
  if (intent.schema_version !== 2 || textValue(intent.source_class) !== "runtime_projection") return unavailable(locale);

  const zh = String(locale || "").toLowerCase().startsWith("zh");
  const connection = textValue(connectionStatus).toLowerCase();
  if (connection === "connecting" || connection === "reconnecting") return { kind: "reconnecting", label: agentIntentCopy(locale, "reconnecting"), nextStep: localizeNextStepByKey(locale, "reconnecting"), receiptState: "not_applicable" };
  if (connection && connection !== "connected") return unavailable(locale, "unavailable", { label: agentIntentCopy(locale, "offline") });

  const controlState = textValue(intent.control_state).toLowerCase();
  if (!ALLOWED_CONTROL_STATES.has(controlState)) return unavailable(locale);
  if (controlState === "control_lost") return { kind: controlState, label: agentIntentCopy(locale, "hiddenControlLost"), nextStep: localizeNextStepByKey(locale, "control_lost"), receiptState: "hidden" };
  if (controlState === "read_only") return { kind: controlState, label: agentIntentCopy(locale, "hiddenReadOnly"), nextStep: localizeNextStepByKey(locale, "read_only"), receiptState: "hidden" };
  if (controlState === "unauthorized") return { kind: controlState, label: agentIntentCopy(locale, "hiddenUnauthorized"), nextStep: localizeNextStepByKey(locale, "unauthorized"), receiptState: "hidden" };
  if (controlState === "unavailable" || !textValue(intent.intent_id) || !hasAuthoritativePosition(intent)) return unavailable(locale);

  const status = textValue(intent.status).toLowerCase();
  if (!statusLabel(locale, status)) return unavailable(locale);
  const freshness = textValue(intent.freshness).toLowerCase();
  if (!ALLOWED_FRESHNESS.has(freshness)) return unavailable(locale);

  const receiptState = status === "completed"
    ? (hasReceiptReference(intent.receipt_ref, intent) ? "confirmed" : "missing")
    : "not_applicable";
  const receiptLabel = receiptState === "confirmed" ? agentIntentCopy(locale, "receipt") : receiptState === "missing" ? agentIntentCopy(locale, "receiptMissing") : "";
  if (receiptState === "missing") return unavailable(locale, "missing_receipt", { receiptState, receiptLabel });

  const safeCopy = allowlistedIntentCopy(intent, status);
  if (!safeCopy.valid) return unavailable(locale, "unavailable", { receiptState });
  const reason = allowlistedReason(intent, status);
  if (!reason.valid) return unavailable(locale, "unavailable", { receiptState });

  const stateKind = freshness === "stale" ? "stale" : freshness === "reconnecting" ? "reconnecting" : freshness === "conflict" ? "conflict" : "current";
  const nextStep = allowlistedNextStep(intent, status, stateKind);
  if (!nextStep.valid) return unavailable(locale, "unavailable", { receiptState });
  const lifecycleNote = intent.duplicate === true || intent.replayed === true || intent.replay === true
    ? agentIntentCopy(locale, "replayed")
    : textValue(intent.replaced_by) ? agentIntentCopy(locale, "replaced") : "";
  const base = {
    kind: stateKind,
    label: stateKind === "stale" ? agentIntentCopy(locale, "stale") : stateKind === "conflict" ? agentIntentCopy(locale, "needsConfirmation") : stateKind === "reconnecting" ? agentIntentCopy(locale, "reconnecting") : agentIntentCopy(locale, "current"),
    statusLabel: stateKind === "stale" ? "" : statusLabel(locale, status),
    message: (zh ? AGENT_INTENT_SUMMARIES_ZH[status] : null) || safeCopy.value,
    receiptState,
    receiptLabel,
    reasonLabel: reason.label,
    reasonSummary: reason.label ? ((zh ? REASON_ALLOWLIST_ZH[reason.label] : null) || reason.summary) : reason.summary,
    lifecycleNote,
    nextStep: nextStep.key ? localizeNextStepByKey(locale, nextStep.key) : nextStep.value,
  };
  return base;
}
