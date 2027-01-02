import { createSignal, createUniqueId, Show } from "solid-js";
import { gameplayActionPendingFor } from "./viewer_gameplay_action_helpers.js";

const FAILURE_TOKEN_LABELS = {
  iron_ore: ["铁矿石", "Iron ore"],
  copper_ore: ["铜矿石", "Copper ore"],
  copper_wire: ["铜导线", "Copper wire"],
  silicate_ore: ["硅酸盐矿", "Silicate ore"],
  carbon_fuel: ["碳燃料", "Carbon fuel"],
  iron_ingot: ["铁锭", "Iron ingot"],
  slag: ["炉渣", "Slag"],
  smelter_slag: ["冶炼炉渣", "Smelter slag"],
  structural_frame: ["结构框架", "Structural frame"],
  heat_coil: ["加热线圈", "Heat coil"],
  maintenance_part: ["维护部件", "Maintenance part"],
  refractory_brick: ["耐火砖", "Refractory brick"],
  alloy_plate: ["合金板", "Alloy plate"],
  polymer_resin: ["聚合物树脂", "Polymer resin"],
  repair_kit: ["维修组件", "Repair kit"],
  water_ice: ["水冰", "Water ice"],
  insufficient_power: ["供电不足", "Insufficient power"],
  powershortfall: ["供电缺口", "Power shortfall"],
  insufficient_material: ["原料不足", "Insufficient material"],
  materialshortage: ["原料短缺", "Material shortage"],
  output_backpressure: ["输出容器满容", "Output backpressure"],
  rejected: ["已拒绝", "Rejected"],
  aborted: ["已中止", "Aborted"],
  rolled_back: ["已回滚", "Rolled back"],
};

function formatFailureToken(raw, locale) {
  const key = String(raw || "").trim();
  if (!key) return "";
  const isZh = String(locale || "en").toLowerCase().startsWith("zh");
  const hit = FAILURE_TOKEN_LABELS[key] || FAILURE_TOKEN_LABELS[key.toLowerCase()];
  if (hit) return isZh ? hit[0] : hit[1];
  return key.includes("_") ? key.replace(/_/g, " ") : key;
}

function formatInputs(inputs, locale, localeText) {
  if (!Array.isArray(inputs) || inputs.length === 0) {
    return localeText(locale, "未记录", "None recorded");
  }
  return inputs.map((input) => {
    const kind = input?.kind
      ? formatFailureToken(input.kind, locale)
      : localeText(locale, "未知物料", "Unknown material");
    return input?.amount == null ? kind : `${kind} × ${input.amount}`;
  }).join(", ");
}

function formatPower(value, locale, localeText) {
  return value == null ? localeText(locale, "未记录", "Not recorded") : String(value);
}

export function FactoryProductionFailureDispositionCard(props) {
  const locale = () => props.locale;
  const disposition = () => props.disposition || null;
  const recoveryAction = () => disposition()?.recoveryAction || null;
  const text = (zh, en) => props.localeText(locale(), zh, en);
  const disabledReasonId = createUniqueId();
  const [submitting, setSubmitting] = createSignal(false);
  const [dispatchRevision, setDispatchRevision] = createSignal(0);
  const isBusy = () => {
    props.observeViewerStateRevision?.();
    dispatchRevision();
    const act = recoveryAction();
    return (
      Boolean(props.actionPending)
      || Boolean(props.isActionPending?.(act))
      || submitting()
      || Boolean(act && gameplayActionPendingFor(act))
    );
  };

  const handleRecoveryClick = (action) => {
    if (action.disabledReason || isBusy()) return;
    setSubmitting(true);
    try {
      const maybePromise = props.onAction?.(action);
      setDispatchRevision((n) => n + 1);
      if (maybePromise && typeof maybePromise.finally === "function") {
        maybePromise.finally(() => setSubmitting(false));
      } else {
        setSubmitting(false);
      }
    } catch (err) {
      setSubmitting(false);
      throw err;
    }
  };

  return (
    <Show when={disposition()}>
      <div
        class="event-card event-card--factory-failure"
        data-testid="viewer-factory-production-failure-disposition"
        role="status"
        aria-live="polite"
        aria-atomic="false"
      >
        <div class="event-card__title">
          <span>{text("生产结果未通过验证", "Production result failed validation")}</span>
          <span class="badge badge--warn">
            {disposition().dispositionKind
              ? formatFailureToken(disposition().dispositionKind, locale())
              : text("已记录", "Recorded")}
          </span>
        </div>
        <div class="event-card__meta">
          {`${text("工厂", "Factory")}: ${disposition().factoryId || text("未知", "unknown")} · ${text("配方", "Recipe")}: ${disposition().recipeId || text("未知", "unknown")}`}
        </div>
        <div
          class="feedback-summary"
          data-testid="factory-failure-blocker-summary"
        >
          {`${text("阻塞", "Blocker")}: ${
            disposition().blockerKind
              ? formatFailureToken(disposition().blockerKind, locale())
              : text("生产受阻", "Production blocked")
          }`}
        </div>
        <Show when={disposition().blockerDetail}>
          <div class="feedback-detail">{`${text("详情", "Detail")}: ${disposition().blockerDetail}`}</div>
        </Show>
        <Show when={disposition().actionId || disposition().requesterAgentId}>
          <div class="feedback-detail">
            {[
              disposition().actionId ? `${text("动作", "Action")}: ${disposition().actionId}` : null,
              disposition().requesterAgentId ? `${text("请求者", "Requester")}: ${disposition().requesterAgentId}` : null,
            ].filter(Boolean).join(" · ")}
          </div>
        </Show>
        <div class="summary-grid">
          {[
            ["已消费投入", "Consumed inputs", formatInputs(disposition().consumedInputs, locale(), props.localeText)],
            ["已损失投入", "Lost inputs", formatInputs(disposition().lostInputs, locale(), props.localeText)],
            ["已消费电力", "Consumed power", formatPower(disposition().consumedPower, locale(), props.localeText)],
            ["已损失电力", "Lost power", formatPower(disposition().lostPower, locale(), props.localeText)],
          ].map(([zh, en, value]) => (
            <div class="metric">
              <div class="metric__label">{text(zh, en)}</div>
              <div class="metric__value">{value}</div>
            </div>
          ))}
        </div>
        <div class="badge-row badge-row--spaced"><span class="badge badge--accent">{text("下一动作", "Next action")}</span></div>
        <div class="feedback-summary">{disposition().nextAction || text("按已发布的下一步处理", "Follow the published next step")}</div>
        <Show when={recoveryAction()}>
          {(action) => (
            <>
              <div class="feedback-detail" data-testid="factory-failure-recovery-action-id">
                {`${text("恢复动作", "Recovery action")}: ${action().actionId}`}
              </div>
              <Show when={action().disabledReason}>
                <div
                  id={disabledReasonId}
                  class="feedback-detail"
                  data-testid="factory-failure-recovery-disabled-reason"
                >
                  {`${text("暂不可用", "Unavailable")}: ${action().disabledReason}`}
                </div>
              </Show>
              <Show when={action().executeKind !== "none"}>
                <button
                  class="button button--secondary"
                  type="button"
                  data-testid="factory-failure-recovery-action"
                  disabled={Boolean(action().disabledReason) || isBusy()}
                  aria-busy={isBusy() ? "true" : undefined}
                  aria-describedby={action().disabledReason ? disabledReasonId : undefined}
                  onClick={() => handleRecoveryClick(action())}
                >
                  {action().label}
                </button>
              </Show>
            </>
          )}
        </Show>
        <div class="feedback-detail" data-testid="factory-failure-next-recheck">
          {`${text("下一次复查", "Next recheck")}: ${disposition().nextRecheckBoundary || text("下一次已确认快照", "next committed snapshot")}`}
        </div>
      </div>
    </Show>
  );
}
