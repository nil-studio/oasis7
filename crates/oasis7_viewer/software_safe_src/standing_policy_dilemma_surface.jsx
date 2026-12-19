import { For, Show, createSignal } from "solid-js";

function dispatchDilemmaOption(core, agentId, card, opt, policies) {
  const pid = card?.escalation_cause?.policy_id;
  const pol = (policies || []).find((p) => p.policy_id === pid);
  if (opt.kind === "reconcile_original_request") {
    const reqId = card?.escalation_cause?.blocking_request_id || pol?.last_submitted_request?.request_id || "unknown_request";
    return core.sendAgencyControl?.(agentId, { operation: "reconcile_original_request", policy_id: pid || "unknown_policy", request_id: reqId });
  }
  if (pid && pol && opt.action_ref?.startsWith("standing_policy:pause:")) {
    return core.sendAgencyControl?.(agentId, { operation: "pause_standing_policy", policy_id: pid, expected_policy_revision: pol.revision });
  }
  if (pid && pol && opt.action_ref?.startsWith("standing_policy:resume:")) {
    return core.sendAgencyControl?.(agentId, { operation: "resume_standing_policy", policy_id: pid, expected_policy_revision: pol.revision, blocker_cleared_ack: true });
  }
  if (opt.action_ref?.startsWith("gameplay:")) {
    return core.sendGameplayAction?.(opt.action_ref.split(":")[1]);
  }
  return null;
}

export function StandingPolicyDilemmaSurface(props) {
  const [openStage, setOpenStage] = createSignal(null);
  const [err, setErr] = createSignal("");
  const zh = () => String(props.locale || "en").startsWith("zh");
  const gp = () => props.core?.state?.snapshot?.player_gameplay;
  const inbox = () => gp()?.dilemma_inbox;
  const folding = () => gp()?.starter_cognitive_folding;
  const policies = () => gp()?.standing_policies || [];
  const visibleOptions = (card) => card?.escalation_cause?.priority_class === "prior_outcome_unknown"
    ? (card.verified_options || []).filter((o) => o.kind === "reconcile_original_request" && !o.creates_new_request_identity).slice(0, 1)
    : (card?.verified_options || []).slice(0, 3);
  const runOpt = async (card, opt) => {
    try { setErr(""); await dispatchDilemmaOption(props.core, props.agentId, card, opt, policies()); }
    catch (e) { setErr(String(e?.message || e)); }
  };

  return <Show when={inbox()?.cards?.length || folding()}>
    <section class="standing-policy-dilemma-surface" data-dilemma-inbox-surface aria-live="polite">
      <Show when={inbox()?.window_completeness === "snapshot_fallback_with_gap"}>
        <p class="badge badge--warn" data-dilemma-window-gap="1" role="status">
          {zh() ? "事件日志存在截断缺口：仅展示当前权威余额快照，不合成离线产出。" : "Event window gap detected: showing current authoritative snapshot balances without synthesizing offline output."}
        </p>
      </Show>
      <For each={(inbox()?.cards || []).slice(0, 2)}>{(card) => (
        <article class="card" data-dilemma-card={card.card_id} data-dilemma-priority={card.escalation_cause?.priority_class}>
          <div class="badge-row">
            <span class="badge badge--warn">{card.escalation_cause?.priority_class}</span>
            <Show when={card.escalation_cause?.policy_id}><span class="badge">{`policy=${card.escalation_cause.policy_id}`}</span></Show>
          </div>
          <p>{card.escalation_cause?.summary}</p>
          <Show when={(card.settled_progress_summary?.settled_output_stacks || []).length > 0}>
            <p data-dilemma-settled-outputs>
              {zh() ? "已结算净产出: " : "Settled net output: "}
              {card.settled_progress_summary.settled_output_stacks.map((s) => `${s.kind}×${s.amount}`).join(", ")}
            </p>
          </Show>
          <div class="toolbar">
            <For each={visibleOptions(card)}>{(opt) => (
              <button type="button" disabled={!opt.allowed}
                data-dilemma-option={opt.kind}
                data-dilemma-reconcile-only={card.escalation_cause?.priority_class === "prior_outcome_unknown" ? "1" : undefined}
                onClick={() => void runOpt(card, opt)}>
                {opt.label}
              </button>
            )}</For>
          </div>
        </article>
      )}</For>
      <Show when={err()}><p role="status" data-dilemma-error>{err()}</p></Show>
      <Show when={folding()}>{(f) => (
        <div data-starter-cognitive-folding>
          <div class="badge-row" data-foreground-resources>
            <span class="badge badge--good">{`${zh() ? "电力" : "Electricity"}=${f().owner_electricity}`}</span>
            <For each={f().foreground_materials || []}>{(mat) => (
              <span class={mat.is_byproduct ? "badge badge--warn" : "badge"} data-byproduct-material={mat.is_byproduct ? "1" : undefined}>
                {`${mat.label}: ${mat.amount}${mat.is_byproduct ? (zh() ? " (副产物)" : " (byproduct)") : ""}`}
              </span>
            )}</For>
          </div>
          <div class="badge-row" data-four-state-pipeline>
            <For each={f().pipeline_summary?.stages || []}>{(st) => (
              <button type="button" class="badge" data-pipeline-stage={st.stage}
                onClick={() => setOpenStage(openStage() === st.stage ? null : st.stage)}>
                {`${st.stage}: ${st.count}`}
              </button>
            )}</For>
          </div>
          <Show when={(f().pipeline_summary?.stages || []).find((s) => s.stage === openStage())}>{(stage) => (
            <ul data-pipeline-stage-entries={stage().stage}>
              <For each={stage().entries || []}>{(entry) => (
                <li data-m4-bucket={entry.bucket}>
                  {entry.summary}{entry.receipt_id ? ` [${entry.receipt_id}]` : ""}{entry.blocker_code ? ` (${entry.blocker_code})` : ""}
                </li>
              )}</For>
            </ul>
          )}</Show>
          <details data-starter-secondary-drawer open={!f().secondary_drawer_default_collapsed}>
            <summary>{zh() ? "次级治理与预算指标" : "Secondary Governance & Budget Metrics"}</summary>
            <ul>
              <For each={f().secondary_metrics || []}>{(m) => (
                <li data-secondary-metric={m.metric_id} data-attention-elevated={m.attention_elevation ? "1" : "0"}>
                  {`${m.label}: ${m.current_value}${m.limit_or_cap != null ? `/${m.limit_or_cap}` : ""}${m.elevation_reason ? ` — ${m.elevation_reason}` : ""}`}
                </li>
              )}</For>
            </ul>
          </details>
        </div>
      )}</Show>
    </section>
  </Show>;
}
