const STATUS_EN = {
  idle: "Ready to compare",
  awaiting_confirmation: "Awaiting your confirmation",
  no_safe_alternative: "No safe alternative",
  evaluation_unavailable: "Evaluation unavailable",
  confirmed: "Confirmed; ready to execute",
  execution_bound: "Execution reserved",
  applied: "Movement applied",
  rejected: "Request rejected",
  declined: "Declined or cancelled",
  expired: "Expired",
  superseded: "Replaced by a new comparison",
  unknown: "Result unconfirmed; recover the original command",
};

const STATUS_ZH = {
  idle: "就绪，可发起对比",
  awaiting_confirmation: "等待你的确认",
  no_safe_alternative: "无安全替代方案",
  evaluation_unavailable: "当前无法评估",
  confirmed: "已确认，可执行",
  execution_bound: "执行权限已预留",
  applied: "移动已生效",
  rejected: "请求已拒绝",
  declined: "已拒绝或已取消",
  expired: "已过期",
  superseded: "已被新对比替代",
  unknown: "结果未确认，请先恢复原命令",
};

function isZh(locale) {
  return String(locale || "").trim().toLowerCase().startsWith("zh");
}

export const alternativeStatusLabel = (value, locale = "en") => {
  if (isZh(locale)) {
    return STATUS_ZH[value] || "请检查当前请求状态";
  }
  return STATUS_EN[value] || "Check current request state";
};

export const alternativePosition = (value, locale = "en") => {
  if (value && [value.x_cm, value.y_cm, value.z_cm].every(Number.isFinite)) {
    return `(${value.x_cm}, ${value.y_cm}, ${value.z_cm}) cm`;
  }
  return isZh(locale) ? "坐标不可用" : "Position unavailable";
};

export const alternativeScopeLabel = (scope, locale = "en") => {
  if (scope && typeof scope.agent_id === "string") {
    return isZh(locale)
      ? `行动体 ${scope.agent_id}：单次直达移动，从 ${alternativePosition(scope.from, locale)} 前往 ${alternativePosition(scope.to, locale)}`
      : `Agent ${scope.agent_id}: one direct move from ${alternativePosition(scope.from, locale)} to ${alternativePosition(scope.to, locale)}`;
  }
  return isZh(locale) ? "作用范围不可用" : "Scope unavailable";
};

export const alternativeRiskLabel = (value, locale = "en") => {
  if (value === "position_change") {
    return isZh(locale) ? "执行后位置将立即变更" : "Position changes immediately";
  }
  return isZh(locale) ? "请先审阅候选方案后果" : "Review the candidate consequences";
};

export const alternativeAuthorityLabel = (value, locale = "en") => {
  if (value === "current_agent_owner") {
    return isZh(locale) ? "当前行动体所有者" : "Current Agent owner";
  }
  return isZh(locale) ? "需校验当前操作权限" : "Current authority must be verified";
};

export const alternativeOutcomeLabel = (outcome, locale = "en") => {
  if (!outcome) {
    return isZh(locale) ? "暂无执行结果" : "No execution result yet";
  }
  if (isZh(locale)) {
    return `${alternativeStatusLabel(outcome.status, locale)}${outcome.action_id != null ? `；动作 ${outcome.action_id}` : ""}${outcome.event_id != null ? `；事件 ${outcome.event_id}` : ""}${outcome.reason ? "；再次尝试前请先核查当前限制" : ""}`;
  }
  return `${alternativeStatusLabel(outcome.status, locale)}${outcome.action_id != null ? `; action ${outcome.action_id}` : ""}${outcome.event_id != null ? `; event ${outcome.event_id}` : ""}${outcome.reason ? "; review current restrictions before another attempt" : ""}`;
};

export const alternativeBlockerLabel = (value, locale = "en") => {
  if (value === "module_evaluation_unavailable") {
    return isZh(locale)
      ? "活跃世界模块可能改变移动消耗或后果，当前无法生成安全对比；尚未执行任何动作。"
      : "Active world modules may change movement costs or consequences. A safe comparison is unavailable; nothing has been executed.";
  }
  if (value) {
    return isZh(locale)
      ? "当前无法完成安全评估，继续前请先重读最新状态。"
      : "Safe evaluation is unavailable. Read the current state before proceeding.";
  }
  return "";
};
