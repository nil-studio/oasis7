import { For, Show } from "solid-js";

const FALLBACK_LABELS = {
  safe_wait: ["等待", "Wait"],
  repair_now: ["修复", "Repair"],
  reroute_now: ["改道", "Reroute"],
  rebuild_now: ["重建", "Rebuild"],
  reconcile_now: ["原单对账", "Reconcile"],
  reconcile_original_request: ["原单对账", "Reconcile Original Request"],
  select_new_goal: ["选择新目标", "Select New Goal"],
  goal_selection: ["目标重选", "Goal Selection"],
  reprioritize: ["重排目标优先级", "Reprioritize Goal"],
  reprioritize_goal: ["重排目标优先级", "Reprioritize Goal"],
  claim_starter_oc: ["领取初始 OC", "Claim Starter OC"],
  claim_first_agent: ["认领首个行动体", "Claim First Agent"],
  request_snapshot: ["刷新世界快照", "Refresh Snapshot"],
  clear_byproduct_to_sink: ["出清副产物", "Clear Byproducts"],
  pause_standing_policy: ["暂停常驻策略", "Pause Standing Policy"],
  resume_standing_policy: ["恢复常驻策略", "Resume Standing Policy"],
  renew_delegation_grant: ["续期委托授权", "Renew Delegation Grant"],
  escalate_operator: ["交由人工裁决", "Escalate to Operator"],
  manual_intervention: ["人工介入裁决", "Manual Intervention"],
  wait_or_fund_first: ["等待或先行补资", "Wait or Fund First"],
  switch_recipe_substitution: ["切换替代配方", "Switch Substitute Recipe"],
  abandon_branch: ["放弃当前分支", "Abandon Current Branch"],
};

function humanize(value) {
  return String(value || "")
    .trim()
    .replace(/[_-]+/g, " ")
    .replace(/\b\w/g, (letter) => letter.toUpperCase()) || "—";
}

function isZhLocale(locale, tr) {
  const tag = String(locale || "").trim().toLowerCase();
  if (tag.startsWith("zh")) return true;
  if (tag.startsWith("en")) return false;
  return typeof tr === "function" && tr(locale, "zh", "en") === "zh";
}

function localizeFallbackToken(value, locale, tr, unknownZhPrefix) {
  const key = String(value || "").trim();
  if (!key) return "—";
  const labels = FALLBACK_LABELS[key] || FALLBACK_LABELS[key.toLowerCase()];
  if (labels) {
    return isZhLocale(locale, tr) ? labels[0] : labels[1];
  }
  if (isZhLocale(locale, tr)) {
    return `${unknownZhPrefix}（${key.replace(/[_-]+/g, " ")}）`;
  }
  return humanize(key);
}

function Detail(props) {
  return (
    <div class="fallback-tradeoff__detail">
      <dt>{props.label}</dt>
      <dd>{props.value || "—"}</dd>
    </div>
  );
}

export function FallbackTradeoffPanel(props) {
  const options = () => props.options || [];
  const handoff = () => props.noSafeFallbackHandoff || null;
  const text = (zh, en) => (isZhLocale(props.locale, props.tr) ? zh : en);
  const requiredNextDecision = () => {
    const value = handoff()?.requiredNextDecisionActionId || handoff()?.requiredNextDecisionClass;
    return value ? localizeFallbackToken(value, props.locale, props.tr, "待裁决动作") : null;
  };

  return (
    <Show when={options().length > 0 || handoff()}>
      <section class="fallback-tradeoff" aria-labelledby="fallback-tradeoff-heading" data-testid="viewer-fallback-tradeoff">
        <div class="fallback-tradeoff__heading">
          <h3 id="fallback-tradeoff-heading">{text("恢复选项", "Recovery choices")}</h3>
          <span>{text("比较后再执行推荐动作", "Compare before using the recommended action")}</span>
        </div>
        <div class="summary-grid" role="list">
          <For each={options()}>
            {(option) => (
              <article
                class={`event-card recovery-option-card${option.recommended ? " metric--claim-primary" : ""}`}
                data-testid="viewer-fallback-tradeoff-option"
                data-fallback-value-class={option.valueClass || "unknown"}
                role="listitem"
              >
                <div class="event-card__title">
                  <h4>{localizeFallbackToken(option.valueClass, props.locale, props.tr, "恢复方案")}</h4>
                  <div class="badge-row">
                    <span class={option.available ? "badge badge--good" : "badge badge--warn"}>
                      {option.available ? text("可用", "Available") : text("不可用", "Unavailable")}
                    </span>
                    <Show when={option.recommended}>
                      <span class="badge badge--accent">{text("推荐", "Recommended")}</span>
                    </Show>
                  </div>
                </div>
                <dl class="fallback-tradeoff__details">
                  <Detail label={text("原因", "Reason")} value={option.reason} />
                  <Detail label={text("保留", "Keeps")} value={option.progressKept} />
                  <Detail label={text("成本", "Cost")} value={option.cost} />
                  <Detail label={text("机会成本", "Opportunity cost")} value={option.opportunityCost} />
                </dl>
              </article>
            )}
          </For>
        </div>
        <Show when={handoff()}>
          <aside class="event-card fallback-tradeoff__handoff" data-testid="viewer-no-safe-fallback-handoff">
            <div class="event-card__title">
              <h4>{text("没有安全恢复选项", "No safe fallback")}</h4>
              <span class="badge badge--warn">{text("需要新的决定", "New decision required")}</span>
            </div>
            <dl class="fallback-tradeoff__details">
              <Detail label={text("原因", "Reason")} value={handoff().reason} />
              <Show when={requiredNextDecision()}>
                <Detail label={text("所需下一决定", "Required next decision")} value={requiredNextDecision()} />
              </Show>
            </dl>
          </aside>
        </Show>
      </section>
    </Show>
  );
}
