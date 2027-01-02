const KNOWN_ACTIVITY_STATUSES = new Set(["idle", "executing", "blocked", "waiting", "unavailable"]);

const OPERATION_ZH = {
  recipe: "配方",
  route: "路线",
  resource_recovery: "资源恢复",
  move: "机动",
  mine: "采掘",
  build: "建造",
  transfer: "转运",
  survey: "勘探",
};

const REASON_ZH = {
  insufficient_electricity: "电力不足",
  insufficient_materials: "材料不足",
  quota_exhausted: "配额耗尽",
  unauthorized: "未获授权",
  route_blocked: "路线受阻",
};

function textValue(value) {
  if (value === null || value === undefined) {
    return "";
  }
  return String(value).trim();
}

function normalizeTokenKey(value) {
  return textValue(value)
    .toLowerCase()
    .replace(/[\s:-]+/g, "_")
    .replace(/_+/g, "_")
    .replace(/^_+|_+$/g, "");
}

function titleCaseIdentifier(value) {
  const text = textValue(value)
    .replace(/[_:-]+/g, " ")
    .replace(/\s+/g, " ")
    .trim();
  if (!text || /^\d+$/.test(text) || /^(?:0x|sha256|uuid)\b/i.test(text)) {
    return "";
  }
  return text.replace(/\b\w/g, (letter) => letter.toUpperCase());
}

function humanizedActivityValue(value, fallback = "", zhMap = null) {
  if (zhMap) {
    const key = normalizeTokenKey(value);
    if (key && zhMap[key]) {
      return zhMap[key];
    }
  }
  return titleCaseIdentifier(value) || fallback;
}

export function activityCopy(locale, key) {
  const zh = String(locale || "").toLowerCase().startsWith("zh");
  const copy = {
    currentActivity: ["当前活动", "Current Activity"],
    unavailable: ["活动不可用", "Activity unavailable"],
    idle: ["空闲", "Idle"],
    executing: ["执行中", "Executing"],
    blocked: ["受阻", "Blocked"],
    waiting: ["等待中", "Waiting"],
    target: ["目标", "Target"],
    reason: ["原因", "Reason"],
    operation: ["操作", "Operation"],
    targetUnavailable: ["目标信息暂不可用", "Target unavailable"],
  }[key];
  return copy ? copy[zh ? 0 : 1] : key;
}

export function describeAgentActivity(activity, locale = "en") {
  const isZh = String(locale || "").toLowerCase().startsWith("zh");
  if (!activity || typeof activity !== "object") {
    return {
      kind: "unavailable",
      label: activityCopy(locale, "unavailable"),
      operation: "",
      targetLabel: "",
      reason: "",
    };
  }

  const status = textValue(activity.status).toLowerCase();
  if (!KNOWN_ACTIVITY_STATUSES.has(status)) {
    return {
      kind: "unavailable",
      label: activityCopy(locale, "unavailable"),
      operation: "",
      targetLabel: "",
      reason: "",
    };
  }

  if (status === "idle" || status === "unavailable") {
    return {
      kind: status,
      label: activityCopy(locale, status),
      operation: "",
      targetLabel: "",
      reason: "",
    };
  }

  const operation = humanizedActivityValue(activity.operation, "", isZh ? OPERATION_ZH : null);
  const targetLabel = humanizedActivityValue(activity.target, activity.target_label || activity.targetLabel || "");
  const reason = humanizedActivityValue(activity.reason, "", isZh ? REASON_ZH : null);
  const statusLabel = activityCopy(locale, status);
  return {
    kind: status,
    label: (status === "executing" || status === "waiting") && operation
      ? `${statusLabel} ${operation}`
      : statusLabel,
    operation,
    targetLabel,
    reason,
  };
}
