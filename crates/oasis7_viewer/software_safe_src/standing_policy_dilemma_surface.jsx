import { InlineHelpTip } from "./viewer_ui_cards.jsx";
import { getPhase4MidgameHelpUnit } from "./viewer_phase4_playability_escort.js";
import { For, Show, createEffect, createSignal } from "solid-js";
import { formatEnglishMaterialLabel } from "./pixel_world_bilingual_labels.js";
import { createKeyedActionStore } from "./domain_models/keyed_action_store.js";
import { clearLastAgencyControlResponseIntent } from "./domain_models/viewer_state_selectors.js";

const RECOVERY_POWER_ACTIONS = ["build_factory_radiation_power_mk1", "build_factory_thermal_power_mk1", "schedule_recipe_miner_extract_carbon_fuel"];
const DELEGABLE_KINDS = ["MoveAgent", "TransferMaterial", "ScheduleRecipe"];

const PRIORITY_ZH = {
  prior_outcome_unknown: "前序结果待对账",
  grant_or_budget_exhausted: "委托配额耗尽",
  output_container_or_durability_blocked: "容器或耐久受阻",
  guardrail_breached: "护栏阈值触发",
  immediate_halt: "紧急停机保护",
};

const STAGE_ZH = {
  queued: "排队中",
  executing: "执行中",
  output_ready: "产出就绪",
  blocked: "已受阻",
  settled: "已结算",
};

const RESOURCE_ZH = {
  iron_ingot: "精炼铁锭",
  copper_wire: "铜导线",
  iron_ore: "铁矿石",
  smelter_slag: "冶炼炉渣",
  carbon_fuel: "碳燃料",
  repair_kit: "维修组件",
  electricity: "电力",
  data: "数据单元",
};

const BLOCKER_ZH = {
  low_power: "电力不足",
  material_shortage: "原料短缺",
  output_full: "产出仓满",
  durability_low: "耐久偏低",
};

const requireMethod = (core, name) => {
  if (typeof core?.[name] !== "function") throw new Error(`${name} is unavailable on viewer core`);
  return (...a) => core[name](...a);
};
const checkResult = (r) => {
  if (!r || r.ok === false || r.accepted === false) throw new Error(String(r?.reason || r?.effect || "dilemma action rejected"));
  return r;
};
const updatedGuardrails = (g, c) => {
  if (!g || c?.observed_value == null) return null;
  const v = Number(c.observed_value), t = c.trigger_kind;
  return t === "electricity_floor_breached" ? { ...g, electricity_floor: v }
    : t === "durability_below_threshold" ? { ...g, min_durability_ppm: v }
      : t === "batch_per_job_exceeded" ? { ...g, max_batch_per_job: Math.max(1, v) }
        : t === "transit_loss_exceeded" ? { ...g, max_transit_loss_bps: Math.min(10000, v) } : null;
};
const parseBackpressure = (id) => {
  if (!id.startsWith("m4_capability_backpressure:")) return null;
  try { return JSON.parse(id.slice(27)); } catch { return null; }
};

function matchesFactoryRecovery(a, tid, cause) {
  if (!tid || !a) return false;
  const id = String(a.action_id || ""), cmd = parseBackpressure(id), parts = id.split(":"), fid = a.factory_id || a.target_factory_id;
  if (!(fid ? fid === tid : cmd ? cmd.factory_id === tid : parts.slice(1).includes(tid))) return false;
  const op = String(cmd?.op || parts[0] || "").toLowerCase(), trig = String(cause?.trigger_kind || "").toLowerCase();
  if (/durability|wear|maint|repair/.test(trig)) return /(repair|maintain)/.test(op);
  if (/material_shortage|power|product_validation|module_failure|industrial_terminal/.test(trig)) return false;
  const healthyDur = cause?.observed_value != null && cause?.threshold_value != null && Number(cause.observed_value) > Number(cause.threshold_value);
  return healthyDur || /output|container|backpressure|byproduct|capacity|sink|slag|scrap|clear|transfer|full/.test(trig) ? /(clear|transfer)/.test(op) : /(clear|transfer|repair|maintain)/.test(op);
}

async function renewGrantAndMaybeResume(sendAgency, core, gp, pol, origGrant, limitHint, candidateGuardrails = null) {
  const now = Number(core?.state?.logicalTime ?? core?.state?.snapshot?.time ?? 0), objId = origGrant?.object_id || pol?.target_scope?.object_id, actionKinds = origGrant?.action_kinds?.length ? origGrant.action_kinds : (pol?.target_scope?.allowed_action_kinds || []);
  if (!objId || !actionKinds.length || actionKinds.some((k) => !DELEGABLE_KINDS.includes(k))) throw new Error("original delegation grant scope unavailable; refresh snapshot");
  const srcId = origGrant?.source_id || pol?.grant_source, grants = (gp?.delegation_authorizations || gp?.primary_intent?.agency_read_model?.delegation_authorizations || []).map((a) => a?.grant || a);
  for (const g of grants.filter((g) => g && !g.revoked && g.object_id === objId && (!srcId || !g.source_id || g.source_id === srcId) && (g.action_kinds || []).some((k) => actionKinds.includes(k)))) checkResult(await sendAgency({ operation: "revoke_delegation", grant_id: g.grant_id, expected_revision: g.revision }));
  const grantId = `grant-${objId}-${now}-${Date.now()}`, res = checkResult(await sendAgency({ operation: "install_delegation", grant_id: grantId, object_id: objId, action_kinds: actionKinds, period_id: `period-${now}-${Date.now()}`, valid_from_tick: now, valid_until_tick: now + 1000, limit_units: Math.max(100, Number(limitHint || origGrant?.limit_units || 50) * 2) }));
  return pol ? checkResult(await sendAgency({ operation: "resume_standing_policy", policy_id: pol.policy_id, expected_policy_revision: pol.revision, updated_bound_grant_id: grantId, expected_grant_revision: Number(res?.response?.data?.authorization?.grant?.revision || 1), ...(candidateGuardrails ? { updated_guardrails: candidateGuardrails } : {}), blocker_cleared_ack: false })) : res;
}

async function dispatchDilemmaOption(core, agentId, card, opt, gp, candidateGuardrails = null) {
  const cause = card?.escalation_cause || {}, policies = gp?.standing_policies || [], pid = cause.policy_id, pol = policies.find((p) => p.policy_id === pid), ref = String(opt?.action_ref || ""), sendAgency = (cmd) => requireMethod(core, "sendAgencyControl")(agentId, cmd, null, { awaitAck: true }), auths = gp?.delegation_authorizations || gp?.primary_intent?.agency_read_model?.delegation_authorizations || [];
  if (opt.kind === "reconcile_original_request") return checkResult(await sendAgency({ operation: "reconcile_original_request", policy_id: pid || ref.split(":")[2] || "unknown_policy", request_id: cause.blocking_request_id || pol?.last_submitted_request?.request_id || ref.split(":")[3] || "unknown_request" }));
  if (opt.kind === "create_standing_policy" || ref.startsWith("standing_policy:create:")) return checkResult(await sendAgency({ operation: "create_standing_policy", ...(opt?.payload || {}), ...(candidateGuardrails ? { guardrails: candidateGuardrails } : {}) }));
  if (ref.startsWith("standing_policy:pause:")) { if (!pol) throw new Error("standing policy snapshot missing; refresh before pausing"); return checkResult(await sendAgency({ operation: "pause_standing_policy", policy_id: pol.policy_id, expected_policy_revision: pol.revision })); }
  if (ref.startsWith("standing_policy:resume:")) { if (!pol) throw new Error("standing policy snapshot missing; refresh before resuming"); const ug = updatedGuardrails(pol.guardrails, cause) || candidateGuardrails; return checkResult(await sendAgency({ operation: "resume_standing_policy", policy_id: pol.policy_id, expected_policy_revision: pol.revision, ...(ug ? { updated_guardrails: ug } : {}), blocker_cleared_ack: true })); }
  if (ref.startsWith("standing_policy:renew_grant:") || ref.startsWith("agency_control:install_delegation:")) { const optId = String(opt?.option_id || ""), gid = pol?.bound_grant_id || (optId.startsWith("renew_grant:") ? optId.slice(12) : cause.grant_id || ""), objHint = cause.target_object_id || ref.slice(ref.lastIndexOf(":") + 1), grants = auths.map((a) => a?.grant || a).filter(Boolean), byObj = !gid && objHint ? grants.filter((g) => !g.revoked && g.object_id === objHint) : []; return renewGrantAndMaybeResume(sendAgency, core, gp, ref.startsWith("standing_policy:renew_grant:") ? pol : null, (gid ? grants.find((g) => g.grant_id === gid) : null) || (byObj.length === 1 ? byObj[0] : null), cause.threshold_value, candidateGuardrails); }
  if (ref.startsWith("agency_control:interrupt_intent:")) { const id = ref.slice("agency_control:interrupt_intent:".length) || cause.intent_id, pi = gp?.primary_intent; if (!id || pi?.intent_id !== id || !pi?.request_digest) throw new Error("pending intent digest unavailable; refresh snapshot before interrupting"); return checkResult(await sendAgency({ operation: "interrupt_pending_intent", control_id: `hold-${id}-${Date.now()}`, intent_id: id, request_digest: pi.request_digest })); }
  if (ref.startsWith("gameplay:hold_factory:")) { const tid = ref.slice("gameplay:hold_factory:".length) || cause.target_object_id, pi = gp?.primary_intent, ap = policies.find((p) => p.target_scope?.object_id === tid && !["paused_by_owner", "revoked", "completed"].includes(p.status?.status)); if (ap) return checkResult(await sendAgency({ operation: "pause_standing_policy", policy_id: ap.policy_id, expected_policy_revision: ap.revision })); if (pi?.intent_id && pi?.request_digest && ["accepted", "blocked"].includes(pi?.status) && pi?.target_id === tid) return checkResult(await sendAgency({ operation: "interrupt_pending_intent", control_id: `hold-${pi.intent_id}-${Date.now()}`, intent_id: pi.intent_id, request_digest: pi.request_digest })); throw new Error(`No active standing policy or targeted pending intent to hold on ${tid}`); }
  if (ref.startsWith("gameplay:prepare_recovery:")) { const tid = (ref.slice("gameplay:prepare_recovery:".length) || cause.target_object_id || "").trim(), trig = String(cause.trigger_kind || "").toLowerCase(), cands = /durability|wear|maint|repair/.test(trig) ? (gp?.available_actions || []).filter((a) => matchesFactoryRecovery(a, tid, cause)) : (!trig || /electricity|power/.test(trig)) ? (gp?.available_actions || []).filter((a) => RECOVERY_POWER_ACTIONS.includes(a?.action_id)) : [], act = cands.find((a) => !a?.disabled_reason); if (act) return checkResult(requireMethod(core, "sendGameplayAction")(act)); throw new Error(cands[0]?.disabled_reason || `Targeted recovery preparation unavailable for ${tid || "factory"}`); }
  if (ref.startsWith("gameplay:clear_or_repair:")) { const tid = (ref.slice("gameplay:clear_or_repair:".length) || cause.target_object_id || "").trim(), cands = (gp?.available_actions || []).filter((a) => matchesFactoryRecovery(a, tid, cause)), act = cands.find((a) => !a?.disabled_reason); if (act) return checkResult(requireMethod(core, "sendGameplayAction")(act)); throw new Error(cands[0]?.disabled_reason || `Targeted recovery action unavailable for ${tid || "factory"}`); }
  return checkResult(requireMethod(core, "sendGameplayAction")(ref.startsWith("gameplay:") ? ref.slice(9) : ref));
}

export function StandingPolicyDilemmaSurface(props) {
  const [openStage, setOpenStage] = createSignal(null);
  const [confirmRevokeId, setConfirmRevokeId] = createSignal(null);
  const actionStore = createKeyedActionStore();
  let lastAgentId;
  let sectionRef;
  const focusPolicyButton = (attr, policyId) => {
    queueMicrotask(() => {
      if (!sectionRef?.isConnected) return;
      const target = [...sectionRef.querySelectorAll(`button[${attr}]`)]
        .find((el) => el.getAttribute(attr) === String(policyId) && !el.disabled);
      target?.focus?.();
    });
  };
  createEffect(() => {
    const nextAgentId = props.agentId;
    if (lastAgentId !== undefined && nextAgentId !== lastAgentId) {
      actionStore.resetScope();
      setConfirmRevokeId(null);
    }
    lastAgentId = nextAgentId;
  });
  const zh = () => String(props.locale || "en").toLowerCase().startsWith("zh");
  const gp = () => props.core?.state?.snapshot?.player_gameplay;
  const inbox = () => gp()?.dilemma_inbox;
  const folding = () => gp()?.starter_cognitive_folding;
  const pausedPolicies = () => (gp()?.standing_policies || []).filter((p) => p?.status?.status === "paused_by_owner");
  const serverErr = () => props.core?.state?.lastAgencyControlResponse?.status === "error"
    ? String(props.core.state.lastAgencyControlResponse.error?.message || props.core.state.lastAgencyControlResponse.error?.code || "agency control rejected")
    : "";
  const visibleOptions = (c) => c?.escalation_cause?.priority_class === "prior_outcome_unknown"
    ? (c.verified_options || []).filter((o) => o.kind === "reconcile_original_request" && !o.creates_new_request_identity).slice(0, 1)
    : (c?.verified_options || []).slice(0, 3);
  const STAGE_EN = { queued: "Queued", executing: "Executing", output_ready: "Output Ready", blocked: "Blocked", settled: "Settled" };
  const PRIORITY_EN = { prior_outcome_unknown: "Prior Outcome Unknown", grant_or_budget_exhausted: "Grant / Budget Exhausted", output_container_or_durability_blocked: "Output / Durability Blocked", guardrail_breached: "Guardrail Breached", immediate_halt: "Immediate Halt" };
  const BLOCKER_EN = { low_power: "Low power", material_shortage: "Material shortage", output_full: "Output full", durability_low: "Low durability" };
  const humanizeFallbackCode = (raw) => String(raw || "").replace(/_/g, " ").trim();
  const priorityText = (code) => (zh() ? PRIORITY_ZH[code] || humanizeFallbackCode(code) : (PRIORITY_EN[code] || humanizeFallbackCode(code)));
  const stageText = (stage) => (zh() ? STAGE_ZH[stage] || humanizeFallbackCode(stage) : (STAGE_EN[stage] || humanizeFallbackCode(stage)));
  const resourceText = (kind) => (zh() ? RESOURCE_ZH[kind] || humanizeFallbackCode(kind) : formatEnglishMaterialLabel(kind));
  const blockerText = (code) => (zh() ? BLOCKER_ZH[code] || humanizeFallbackCode(code) : (BLOCKER_EN[code] || humanizeFallbackCode(code)));
  const isBusyKey = (key) => actionStore.isBusy(key);
  const runSafe = (key, fn) =>
    actionStore.run(key, () => {
      clearLastAgencyControlResponseIntent(props.core);
      return fn();
    });
  const resumePaused = async (pol) => {
    const sendAgency = (cmd) => requireMethod(props.core, "sendAgencyControl")(props.agentId, cmd, null, { awaitAck: true });
    const now = Number(props.core?.state?.logicalTime ?? props.core?.state?.snapshot?.time ?? 0);
    const auth = (gp()?.delegation_authorizations || []).find((a) => (a?.grant || a)?.grant_id === pol.bound_grant_id);
    const g = auth?.grant || auth;
    return g && !g.revoked && now >= Number(g.valid_from_tick ?? 0) && now <= Number(g.valid_until_tick ?? Infinity) && Number(auth?.remaining_units ?? 1) > 0
      ? checkResult(await sendAgency({ operation: "resume_standing_policy", policy_id: pol.policy_id, expected_policy_revision: pol.revision, ...(props.candidateGuardrails ? { updated_guardrails: props.candidateGuardrails } : {}), blocker_cleared_ack: true }))
      : renewGrantAndMaybeResume(sendAgency, props.core, gp(), pol, g, g?.limit_units, props.candidateGuardrails || null);
  };

  return <Show when={inbox()?.cards?.length || pausedPolicies().length || folding()}>
    <section ref={sectionRef} class="standing-policy-dilemma-surface stack" data-dilemma-inbox-surface>
      <div class="dilemma-console__header">
        <span class="dilemma-console__eyebrow">{zh() ? "委托策略与产线态势" : "Standing Policy & Pipeline"}</span>
        {(() => { const h = getPhase4MidgameHelpUnit("H09", props.locale); return <InlineHelpTip id={h.id} locale={props.locale} label={h.label} title={h.title} lines={h.lines} />; })()}
        <Show when={(inbox()?.cards || []).length > 0}>
          <span class="badge badge--warn">{zh() ? `${(inbox()?.cards || []).length} 项待裁决` : `${(inbox()?.cards || []).length} pending`}</span>
        </Show>
      </div>
      <Show when={inbox()?.window_completeness === "snapshot_fallback_with_gap"}>
        <p class="dilemma-console__gap" data-dilemma-window-gap="1" role="status">
          {zh() ? "事件日志存在截断缺口：仅展示当前权威余额快照，不合成离线产出。" : "Event window gap detected: showing current authoritative snapshot balances without synthesizing offline output."}
        </p>
      </Show>
      <For each={(inbox()?.cards || []).slice(0, 2)}>
        {(card) => (
          <article class="event-card dilemma-card" data-dilemma-card={card.card_id} data-dilemma-priority={card.escalation_cause?.priority_class}>
            <div class="badge-row">
              <span class="badge badge--warn">{priorityText(card.escalation_cause?.priority_class)}</span>
              <Show when={card.escalation_cause?.policy_id}>
                <span class="badge">{zh() ? `策略 ${card.escalation_cause.policy_id}` : `Policy ${card.escalation_cause.policy_id}`}</span>
              </Show>
            </div>
            <p class="dilemma-card__summary">{card.escalation_cause?.summary}</p>
            <Show when={(card.settled_progress_summary?.settled_output_stacks || []).length > 0}>
              <div class="dilemma-card__settled" data-dilemma-settled-outputs>
                <span class="dilemma-card__settled-label">{zh() ? "已结算净产出：" : "Settled net output: "}</span>
                <span>{card.settled_progress_summary.settled_output_stacks.map((s) => `${resourceText(s.kind)}×${s.amount}`).join(" · ")}</span>
              </div>
            </Show>
            <div class="toolbar dilemma-card__actions">
              <For each={visibleOptions(card)}>
                {(opt, idx) => {
                  const busyKey = () => `card:${card.card_id}:${opt.kind}`;
                  const reasonId = `dilemma-opt-reason-${card.card_id}-${opt.kind}`;
                  return (
                    <button
                      type="button"
                      class={idx() === 0 ? "button button--primary" : "button button--secondary"}
                      disabled={!opt.allowed || isBusyKey(busyKey())}
                      aria-busy={isBusyKey(busyKey()) ? "true" : undefined}
                      aria-describedby={!opt.allowed ? reasonId : undefined}
                      data-dilemma-option={opt.kind}
                      data-dilemma-reconcile-only={card.escalation_cause?.priority_class === "prior_outcome_unknown" ? "1" : undefined}
                      onClick={() => void runSafe(busyKey(), () => dispatchDilemmaOption(props.core, props.agentId, card, opt, gp(), props.candidateGuardrails || null))}
                    >
                      {opt.label}
                    </button>
                  );
                }}
              </For>
            </div>
            <For each={visibleOptions(card).filter((opt) => !opt.allowed)}>
              {(opt) => (
                <p
                  id={`dilemma-opt-reason-${card.card_id}-${opt.kind}`}
                  class="feedback-detail"
                  data-testid={`dilemma-option-blocked-reason-${opt.kind}`}
                >
                  {`${opt.label}: ${opt.disabled_reason || opt.blocked_reason || opt.reason || (zh() ? "当前世界条件或权限尚未满足此裁决选项。" : "Current world state or authority does not permit this option.")}`}
                </p>
              )}
            </For>
          </article>
        )}
      </For>
      <Show when={(inbox()?.total_suppressed_count || 0) > 0 || (inbox()?.suppressed_fleet_dilemma_digest || []).length > 0}>
        <footer class="dilemma-fleet-digest" data-fleet-dilemma-digest role="group" aria-label={zh() ? "其余车队待裁决摘要" : "Suppressed fleet dilemma digest"}>
          <span class="badge" data-fleet-suppressed-count={inbox()?.total_suppressed_count ?? (inbox()?.suppressed_fleet_dilemma_digest || []).reduce((acc, item) => acc + Number(item?.count || 0), 0)}>
            {zh()
              ? `其余 ${inbox()?.total_suppressed_count ?? (inbox()?.suppressed_fleet_dilemma_digest || []).reduce((acc, item) => acc + Number(item?.count || 0), 0)} 项已折叠`
              : `${inbox()?.total_suppressed_count ?? (inbox()?.suppressed_fleet_dilemma_digest || []).reduce((acc, item) => acc + Number(item?.count || 0), 0)} more suppressed`}
          </span>
          <For each={inbox()?.suppressed_fleet_dilemma_digest || []}>
            {(item) => (
              <span
                class={item.near_idle_reclaim ? "badge badge--warn" : "badge"}
                data-fleet-digest-item={item.agent_id}
                data-near-idle-reclaim={item.near_idle_reclaim ? "1" : "0"}
              >
                {`${item.display_callsign_or_id || item.agent_id}×${item.count}${item.near_idle_reclaim ? (zh() ? "（闲置回收预警）" : " (idle reclaim)") : ""}`}
              </span>
            )}
          </For>
        </footer>
      </Show>
      <For each={pausedPolicies()}>
        {(pol) => {
          const isInFlightLocked = () => ["pending", "outcome_unknown"].includes(pol?.last_submitted_request?.disposition?.state);
          return (
            <div class="dilemma-paused-bar" data-paused-standing-policy={pol.policy_id}>
              <div class="dilemma-paused-bar__info">
                <span class="badge badge--warn">{zh() ? "策略已暂停" : "Policy paused"}</span>
                <strong class="dilemma-paused-bar__id">{pol.policy_id}</strong>
              </div>
              <Show when={isInFlightLocked()}>
                <p id={`policy-locked-reason-${pol.policy_id}`} class="feedback-detail" data-testid={`policy-locked-reason-${pol.policy_id}`} role="status">
                  {zh()
                    ? "前序策略请求仍待确认或需对账，请先完成原单对账后再恢复或撤销。"
                    : "A prior policy request is still pending or unconfirmed; reconcile the original request before resuming or revoking."}
                </p>
              </Show>
              <div class="dilemma-paused-bar__actions">
                <button
                  type="button"
                  class="button button--primary"
                  data-resume-standing-policy={pol.policy_id}
                  aria-busy={isBusyKey(`policy:${pol.policy_id}`) ? "true" : undefined}
                  aria-describedby={isInFlightLocked() ? `policy-locked-reason-${pol.policy_id}` : undefined}
                  disabled={isBusyKey(`policy:${pol.policy_id}`) || isInFlightLocked()}
                  onClick={() => void runSafe(`policy:${pol.policy_id}`, () => resumePaused(pol))}
                >
                  {zh() ? "恢复策略" : "Resume policy"}
                </button>
                <Show
                  when={confirmRevokeId() === pol.policy_id}
                  fallback={
                    <button
                      type="button"
                      class="button button--secondary"
                      data-revoke-standing-policy={pol.policy_id}
                      aria-busy={isBusyKey(`policy:${pol.policy_id}`) ? "true" : undefined}
                      aria-describedby={isInFlightLocked() ? `policy-locked-reason-${pol.policy_id}` : undefined}
                      disabled={isBusyKey(`policy:${pol.policy_id}`) || isInFlightLocked()}
                      onClick={() => {
                        setConfirmRevokeId(pol.policy_id);
                        focusPolicyButton("data-cancel-revoke-standing-policy", pol.policy_id);
                      }}
                    >
                      {zh() ? "撤销" : "Revoke"}
                    </button>
                  }
                >
                  <button
                    type="button"
                    class="button button--secondary"
                    data-confirm-revoke-standing-policy={pol.policy_id}
                    aria-busy={isBusyKey(`policy:${pol.policy_id}`) ? "true" : undefined}
                    aria-describedby={isInFlightLocked() ? `policy-locked-reason-${pol.policy_id}` : undefined}
                    disabled={isBusyKey(`policy:${pol.policy_id}`) || isInFlightLocked()}
                    onClick={() => {
                      setConfirmRevokeId(null);
                      void runSafe(`policy:${pol.policy_id}`, async () => checkResult(await requireMethod(props.core, "sendAgencyControl")(props.agentId, { operation: "revoke_standing_policy", policy_id: pol.policy_id, expected_policy_revision: pol.revision }, null, { awaitAck: true })));
                    }}
                  >
                    {zh() ? "确认撤销" : "Confirm revoke"}
                  </button>
                  <button
                    type="button"
                    class="button button--secondary"
                    data-cancel-revoke-standing-policy={pol.policy_id}
                    disabled={isBusyKey(`policy:${pol.policy_id}`)}
                    onClick={() => {
                      setConfirmRevokeId(null);
                      focusPolicyButton("data-revoke-standing-policy", pol.policy_id);
                    }}
                  >
                    {zh() ? "取消" : "Cancel"}
                  </button>
                </Show>
              </div>
            </div>
          );
        }}
      </For>
      <Show when={actionStore.lastError() || serverErr()}>
        <p class="dilemma-console__error" role="alert" data-dilemma-error>{actionStore.lastError() || serverErr()}</p>
      </Show>
      <Show when={folding()}>
        {(f) => (
          <div class="dilemma-folding-card stack" data-starter-cognitive-folding>
            <div class="badge-row" data-foreground-resources>
              <span class="badge badge--good">{zh() ? `电力 ${f().owner_electricity}` : `Electricity: ${f().owner_electricity}`}</span>
              <For each={f().foreground_materials || []}>
                {(mat) => (
                  <span class={mat.is_byproduct ? "badge badge--warn" : "badge"} data-byproduct-material={mat.is_byproduct ? "1" : undefined}>
                    {`${mat.label}: ${mat.amount}${mat.is_byproduct ? (zh() ? "（副产物）" : " (byproduct)") : ""}`}
                  </span>
                )}
              </For>
            </div>
            <div class="dilemma-pipeline-pills" data-four-state-pipeline role="group" aria-label={zh() ? "四态产线管线" : "Pipeline stages"}>
              <For each={f().pipeline_summary?.stages || []}>
                {(st) => (
                  <button
                    type="button"
                    class={`dilemma-stage-pill${openStage() === st.stage ? " dilemma-stage-pill--active" : ""}${st.stage === "blocked" && st.count > 0 ? " dilemma-stage-pill--blocked" : ""}`}
                    aria-pressed={openStage() === st.stage ? "true" : "false"}
                    data-pipeline-stage={st.stage}
                    onClick={() => setOpenStage(openStage() === st.stage ? null : st.stage)}
                  >
                    <span>{stageText(st.stage)}</span>
                    <span class="dilemma-stage-pill__count">{st.count}</span>
                  </button>
                )}
              </For>
            </div>
            <Show when={(f().pipeline_summary?.stages || []).find((s) => s.stage === openStage())}>
              {(stage) => (
                <ul class="dilemma-stage-list" data-pipeline-stage-entries={stage().stage}>
                  <For each={stage().entries || []}>
                    {(e) => (
                      <li class="dilemma-stage-list__item" data-m4-bucket={e.bucket}>
                        <span class="dilemma-stage-list__summary">{e.summary}</span>
                        <Show when={e.receipt_id}>
                          <span class="badge dilemma-stage-list__meta">{zh() ? `回执 ${e.receipt_id}` : `[${e.receipt_id}]`}</span>
                        </Show>
                        <Show when={e.blocker_code}>
                          <span class="badge badge--warn dilemma-stage-list__meta">{zh() ? `阻塞：${blockerText(e.blocker_code)}` : `Blocked: ${blockerText(e.blocker_code)}`}</span>
                        </Show>
                      </li>
                    )}
                  </For>
                </ul>
              )}
            </Show>
            <details class="diagnostic dilemma-secondary-drawer" data-starter-secondary-drawer open={!f().secondary_drawer_default_collapsed}>
              <summary class="dilemma-secondary-drawer__summary">
                <span>{zh() ? "次级治理与预算指标" : "Secondary Governance & Budget Metrics"}</span>
                <Show when={(f().secondary_metrics || []).some((m) => m.attention_elevation)}>
                  <span class="badge badge--warn">{zh() ? "含预警项" : "Elevated"}</span>
                </Show>
              </summary>
              <ul class="dilemma-secondary-list">
                <For each={f().secondary_metrics || []}>
                  {(m) => (
                    <li
                      class={`dilemma-secondary-list__item${m.attention_elevation ? " dilemma-secondary-list__item--elevated" : ""}`}
                      data-secondary-metric={m.metric_id}
                      data-attention-elevated={m.attention_elevation ? "1" : "0"}
                    >
                      <div class="dilemma-secondary-list__head">
                        <span>{m.label}</span>
                        <strong>{`${m.current_value}${m.limit_or_cap != null ? ` / ${m.limit_or_cap}` : ""}`}</strong>
                      </div>
                      <Show when={m.elevation_reason}>
                        <div class="dilemma-secondary-list__reason">{m.elevation_reason}</div>
                      </Show>
                    </li>
                  )}
                </For>
              </ul>
            </details>
          </div>
        )}
      </Show>
    </section>
  </Show>;
}
