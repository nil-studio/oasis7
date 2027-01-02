import { For, Show, createSignal, createUniqueId } from "solid-js";
import { gameplayActionPendingFor } from "./viewer_gameplay_action_helpers.js";

const idOf = (action) => String(action?.actionId || action?.action_id || "").trim();
const disOf = (action) => action?.disabledReason ?? action?.disabled_reason ?? null;

const KIND_LABELS = {
  logistics_drone: ["物流无人机", "Logistics drone"],
  module_rack: ["模块机架", "Module rack"],
  slag: ["炉渣", "Slag"],
  iron_ingot: ["铁锭", "Iron ingot"],
  copper_wire: ["铜线", "Copper wire"],
  polymer_resin: ["聚合物树脂", "Polymer resin"],
  alloy_plate: ["合金板", "Alloy plate"],
  structural_frame: ["结构框架", "Structural frame"],
};

function localizeKindToken(rawKind, isZh) {
  const key = String(rawKind || "").trim();
  if (!key) return "";
  const hit = KIND_LABELS[key] || KIND_LABELS[key.toLowerCase()];
  if (hit) return isZh ? hit[0] : hit[1];
  return key.replace(/_/g, " ");
}

export function FactoryCapabilityBackpressureCard(props) {
  const uid = createUniqueId();
  const [pendingActionId, setPendingActionId] = createSignal("");
  const [dispatchRevision, setDispatchRevision] = createSignal(0);
  const loc = () => (typeof props.locale === "function" ? props.locale() : props.locale || "zh");
  const isZh = () => String(loc()).toLowerCase().startsWith("zh");
  const tx = (zh, en) => (props.tr ? props.tr(loc(), zh, en) : isZh() ? zh : en);
  const v = () => props.view || null;
  const acts = () => (Array.isArray(props.actions) ? props.actions : []);
  const mounts = () => acts().filter((a) => idOf(a).startsWith("commission_capability_"));
  const clears = () => acts().filter((a) => idOf(a).startsWith("clear_byproduct_to_sink"));
  const backfills = () =>
    acts().filter(
      (a) => idOf(a) === "build_factory_assembler_mk1_slag_backfill" || idOf(a).startsWith("backfill_slag_subgrade"),
    );
  const full = () =>
    Boolean(
      v()?.is_backpressured
        || clears().some((a) => String(a?.label || "").includes("[BACKPRESSURE]"))
        || acts().some((a) => String(disOf(a) || "").includes("OutputContainerFull")),
    );
  const slots = () => v()?.mounted_slots || [];
  const occ = () => v()?.occupancy || [];
  const cmp = () => v()?.clearance_comparisons?.[0] || null;
  const regionLabel = () => tx("终端能力挂载与副产背压出清", "Mounted Capabilities & Byproduct Backpressure");
  const observePending = () => {
    props.observeViewerStateRevision?.();
    dispatchRevision();
  };
  const isActionPending = (a) => {
    observePending();
    return (
      Boolean(props.actionPending)
      || Boolean(props.isActionPending?.(a))
      || gameplayActionPendingFor(a)
      || (Boolean(pendingActionId()) && pendingActionId() === (idOf(a) || "__pending__"))
    );
  };
  const cardActions = () => [...mounts(), ...clears(), ...backfills()];
  const anyPending = () => {
    observePending();
    return Boolean(props.actionPending) || Boolean(pendingActionId()) || cardActions().some((a) => isActionPending(a));
  };
  const triggerAction = (a) => {
    if (anyPending() || Boolean(disOf(a))) return;
    const aid = idOf(a) || "__pending__";
    const result = props.onAction?.(a);
    setDispatchRevision((n) => n + 1);
    if (result && typeof result.then === "function") {
      setPendingActionId(aid);
      Promise.resolve(result).finally(() => {
        setPendingActionId((cur) => (cur === aid ? "" : cur));
      });
    }
  };

  return (
    <Show when={Boolean(v() || mounts().length || clears().length || backfills().length || full())}>
      <div
        class="event-card"
        data-testid="viewer-factory-capability-backpressure-card"
        role="region"
        aria-label={regionLabel()}
      >
        <div class="event-card__title">
          <span>{regionLabel()}</span>
          <span class={full() ? "badge badge--warn" : "badge badge--good"} data-testid="capability-backpressure-status">
            {full() ? tx("输出容器满容背压", "Output Container Full") : tx("容器畅通", "Container Clear")}
          </span>
        </div>

        <Show when={v()}>
          {(f) => (
            <div class="event-card__meta" data-testid="capability-factory-slots-summary">
              {`${f().factory_id} · ${tx("并发槽位", "Concurrent slots")}: ${f().base_recipe_slots ?? 1} → ${f().effective_concurrent_job_slots ?? 1}`}
            </div>
          )}
        </Show>

        <Show when={slots().length > 0}>
          <div class="badge-row" data-testid="capability-mounted-slots">
            <For each={slots()}>
              {(s) => {
                const ret = s?.status?.state === "retired" || s?.remaining_service_units === 0;
                const life =
                  s?.remaining_service_units != null && s.remaining_service_units < 4294967295
                    ? ` · ${tx(`剩余次数 ${s.remaining_service_units}`, `Uses left ${s.remaining_service_units}`)}`
                    : "";
                return (
                  <span class={ret ? "badge badge--warn" : "badge badge--accent"}>
                    {`${localizeKindToken(s.kind, isZh())}${life} · ${ret ? tx("已退役", "Retired") : tx("生效中", "Active")}`}
                  </span>
                );
              }}
            </For>
          </div>
        </Show>

        <Show when={occ().length > 0}>
          <div class="feedback-detail" data-testid="capability-container-occupancy">
            {occ()
              .map(
                (o) =>
                  `${localizeKindToken(o.kind, isZh())}: ${
                    o.capacity_limit != null ? `${o.committed_total}/${o.capacity_limit}` : o.committed_total
                  }${o.saturated ? tx(" [已满]", " [Full]") : ""}`,
              )
              .join(" · ")}
          </div>
        </Show>

        <Show when={full()}>
          <div class="feedback-summary" role="alert" data-testid="capability-backpressure-alert">
            {tx(
              "输出容器已达上限（禁止无成本清空）：请选择耗电清运至站点回收池，或按 4:1 已结算炉渣回填同址地基（最多抵扣 2 个结构框架）。",
              "Output container is full (zero-cost purge disabled): clear byproducts to the site sink using power, or backfill settled slag 4:1 into subgrade (up to 2 structural frames offset).",
            )}
          </div>
        </Show>

        <Show when={mounts().length > 0}>
          <div class="stack" data-testid="capability-commission-actions">
            <For each={mounts()}>
              {(a, idx) => {
                const reasonId = () => (disOf(a) ? `capability-mount-reason-${uid}-${idx()}` : undefined);
                return (
                  <div>
                    <button
                      class="button button--secondary"
                      type="button"
                      aria-busy={isActionPending(a) ? "true" : undefined}
                      aria-describedby={reasonId()}
                      disabled={Boolean(disOf(a)) || anyPending()}
                      data-testid={`capability-action-${idOf(a)}`}
                      onClick={() => triggerAction(a)}
                    >
                      {a.label || idOf(a)}
                    </button>
                    <Show when={disOf(a)}>
                      <div id={reasonId()} class="feedback-detail">{disOf(a)}</div>
                    </Show>
                  </div>
                );
              }}
            </For>
          </div>
        </Show>

        <Show when={clears().length > 0 || backfills().length > 0 || cmp()}>
          <div class="summary-grid" data-testid="capability-dual-clearance-comparison">
            <div class="metric" data-testid="clearance-path-sink">
              <div class="metric__label">{tx("路径 A：耗电清运至回收池", "Path A: Power Sink Clearance")}</div>
              <div class="metric__value">
                {(cmp()?.clear_to_sink_quote
                  && tx(
                    `${localizeKindToken(cmp().byproduct_kind, true)} × ${cmp().available_amount} · 耗电 ${cmp().clear_to_sink_quote.electricity_cost}`,
                    `${localizeKindToken(cmp().byproduct_kind, false)} × ${cmp().available_amount} · Power ${cmp().clear_to_sink_quote.electricity_cost}`,
                  ))
                  || clears()[0]?.label
                  || tx("无待清运副产", "No settled byproduct")}
              </div>
              <For each={clears()}>
                {(a, idx) => {
                  const reasonId = () => (disOf(a) ? `capability-clear-reason-${uid}-${idx()}` : undefined);
                  return (
                    <>
                      <button
                        class="button button--secondary"
                        type="button"
                        aria-busy={isActionPending(a) ? "true" : undefined}
                        aria-describedby={reasonId()}
                        disabled={Boolean(disOf(a)) || anyPending()}
                        data-testid="capability-btn-clear-sink"
                        onClick={() => triggerAction(a)}
                      >
                        {a.label}
                      </button>
                      <Show when={disOf(a)}>
                        <div id={reasonId()} class="feedback-detail">{disOf(a)}</div>
                      </Show>
                    </>
                  );
                }}
              </For>
            </div>
            <div class="metric" data-testid="clearance-path-backfill">
              <div class="metric__label">
                {tx("路径 B：4:1 炉渣回填地基（≤2 框架抵扣）", "Path B: 4:1 Slag Subgrade Backfill (≤2 frames)")}
              </div>
              <div class="metric__value">
                {(cmp()?.slag_subgrade_backfill_quote
                  && tx(
                    `炉渣 × ${cmp().slag_subgrade_backfill_quote.slag_required} → 抵扣 ${cmp().slag_subgrade_backfill_quote.structural_frame_offset} 结构框架`,
                    `Slag × ${cmp().slag_subgrade_backfill_quote.slag_required} → -${cmp().slag_subgrade_backfill_quote.structural_frame_offset} structural frames`,
                  ))
                  || backfills()[0]?.label
                  || tx("需同址已结算炉渣 ≥ 4", "Requires co-located settled slag ≥ 4")}
              </div>
              <For each={backfills()}>
                {(a, idx) => {
                  const reasonId = () => (disOf(a) ? `capability-backfill-reason-${uid}-${idx()}` : undefined);
                  return (
                    <>
                      <button
                        class="button button--secondary"
                        type="button"
                        aria-busy={isActionPending(a) ? "true" : undefined}
                        aria-describedby={reasonId()}
                        disabled={Boolean(disOf(a)) || anyPending()}
                        data-testid="capability-btn-slag-backfill"
                        onClick={() => triggerAction(a)}
                      >
                        {a.label}
                      </button>
                      <Show when={disOf(a)}>
                        <div id={reasonId()} class="feedback-detail">{disOf(a)}</div>
                      </Show>
                    </>
                  );
                }}
              </For>
            </div>
          </div>
        </Show>
      </div>
    </Show>
  );
}
