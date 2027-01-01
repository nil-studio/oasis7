import { For, Show } from "solid-js";
import { createKeyedActionStore } from "./domain_models/keyed_action_store.js";

const RESOURCE_LABELS_ZH = {
  data: "数据单元",
  repair_kit: "维修组件",
  iron_ingot: "精炼铁锭",
  iron_ore: "铁矿石",
  iron: "铁材",
  copper_wire: "铜导线",
  electricity: "电力",
  carbon_fuel: "碳燃料",
  smelter_slag: "冶炼炉渣",
};

const ACTION_LABELS_ZH = {
  service_micro_depot_repair: "微仓检修服务",
  reclaim_micro_depot: "回收微仓设施",
  replenish_micro_depot: "微仓补货调度",
};

const STATUS_LABELS_ZH = {
  active: "运行中",
  online: "在线",
  ready: "就绪",
  degraded: "降级受限",
  offline: "离线",
  paused: "已暂停",
};

function isRecord(value) {
  return value != null && typeof value === "object" && !Array.isArray(value);
}

function isZhLocale(locale) {
  return String(locale || "").trim().toLowerCase().startsWith("zh");
}

function displayableStrings(value) {
  return Array.isArray(value)
    ? value
      .filter((entry) => typeof entry === "string")
      .map((entry) => entry.trim())
      .filter(Boolean)
    : [];
}

function localizeResourceKind(kind, zh) {
  if (!zh) return kind;
  return RESOURCE_LABELS_ZH[kind] || kind;
}

function resourceSummary(resources, zh) {
  const entries = isRecord(resources) ? Object.entries(resources) : [];
  if (!entries.length) return "-";
  return entries
    .map(([kind, units]) => (zh ? `${localizeResourceKind(kind, true)} ×${units}` : `${kind}=${units}`))
    .join(" · ");
}

function hasInventory(resources) {
  return isRecord(resources) && Object.keys(resources).length > 0;
}

function shortHash(value) {
  const normalized = String(value || "").trim();
  if (normalized.length <= 18) return normalized || "-";
  return `${normalized.slice(0, 10)}…${normalized.slice(-6)}`;
}

function formatRadiusLabel(radiusCm, zh) {
  if (radiusCm == null || !Number.isFinite(Number(radiusCm))) return zh ? "未提供" : "-cm";
  const cm = Number(radiusCm);
  if (!zh) return `${cm}cm`;
  const meters = cm / 100;
  if (meters >= 1000) {
    const km = (meters / 1000).toFixed(1).replace(/\.0$/, "");
    return `${km} km`;
  }
  return `${Math.round(meters)} m`;
}

function formatLocationLabel(locationId, locations, zh) {
  const id = String(locationId || "").trim();
  if (!id) return "-";
  if (!zh) return id;
  const loc = isRecord(locations) ? locations[id] : null;
  const name = typeof loc?.name === "string" && loc.name.trim() && loc.name.trim() !== id ? loc.name.trim() : "";
  return name ? `${name} (${id})` : id;
}

function facilityStatusLabel(facility, locale, tr) {
  if (!facility.status) return tr(locale, "等待状态", "Waiting for status");
  if (!isZhLocale(locale)) return facility.status;
  const normalized = String(facility.status).trim().toLowerCase();
  return STATUS_LABELS_ZH[normalized] || facility.status;
}

function facilityStatusBadgeClass(facility) {
  const normalized = String(facility?.status || "").trim().toLowerCase();
  if (["active", "online", "ready"].includes(normalized)) return "badge badge--good";
  if (["degraded", "offline", "paused"].includes(normalized)) return "badge badge--warn";
  return "badge badge--accent";
}

function throughputPercent(facility) {
  const rem = Number(facility?.throughputRemainingUnits);
  const lim = Number(facility?.throughputLimitUnitsPerEpoch);
  if (!Number.isFinite(rem) || !Number.isFinite(lim) || lim <= 0) return null;
  return Math.max(0, Math.min(100, Math.round((rem / lim) * 100)));
}

export function MicroDepotFacilitiesPanel(props) {
  const facilities = () => (Array.isArray(props.facilities) ? props.facilities : []).filter(isRecord);
  const locale = () => props.locale();
  const zh = () => isZhLocale(locale());
  const tr = props.tr;
  const actionStore = createKeyedActionStore();
  const actionKeyFor = (facilityId, action) => `${facilityId || "unknown"}:${action}`;
  const facilityErrorFor = (facilityId, actions) => {
    for (const action of actions) {
      const err = actionStore.getError(actionKeyFor(facilityId, action));
      if (err) return err;
    }
    return "";
  };
  return (
    <Show when={facilities().length > 0}>
      <section class="panel panel--nested" data-testid="micro-depot-facilities-panel" data-locale={zh() ? "zh" : "en"}>
        <div class="panel__header">
          <div class="stack stack--compact">
            <div class="panel__eyebrow">{tr(locale(), "区域设施", "Regional Facility")}</div>
            <div class="panel__title">{tr(locale(), "区域微仓（Micro Depot）", "Micro Depot")}</div>
            <div class="panel__meta-copy">
              {tr(locale(), "仅显示当前规范玩法快照已发布的状态、模块和回执证据；动作需由运行时另行发布。", "Shows only state, module, and receipt evidence published by the canonical gameplay snapshot; actions remain runtime-published.")}
            </div>
          </div>
        </div>
        <div class="panel__body stack">
          <For each={facilities()}>
            {(facility) => {
              const pct = () => throughputPercent(facility);
              const actions = () => displayableStrings(facility.availableActions);
              const facilityError = () => facilityErrorFor(facility.facilityId, actions());
              return (
                <div class="event-card" data-testid={`micro-depot-facility-${facility.facilityId || "unknown"}`}>
                  <div class="event-card__title">
                    <span>{facility.facilityId || tr(locale(), "未命名微仓", "Unnamed depot")}</span>
                    <span class={facilityStatusBadgeClass(facility)}>{facilityStatusLabel(facility, locale(), tr)}</span>
                  </div>
                  <div class="event-card__meta">
                    {zh()
                      ? `归属认领：${facility.ownerClaimId || "-"} · 所在地点：${formatLocationLabel(facility.locationId, props.locations, true)} · 覆盖半径：${formatRadiusLabel(facility.serviceRadiusCm, true)}`
                      : `claim=${facility.ownerClaimId || "-"} · location=${facility.locationId || "-"} · ${tr(locale(), "半径", "radius")}=${facility.serviceRadiusCm ?? "-"}cm`}
                  </div>
                  <div class="summary-grid micro-depot-facilities__metrics">
                    <div class="metric micro-depot-facilities__metric--primary">
                      <div class="metric__label">{tr(locale(), "库存", "Inventory")}</div>
                      <div class="metric__value">{resourceSummary(facility.availableUnitsByKind, zh())}</div>
                      <div class="feedback-detail">
                        {zh() ? `库存版本 v${facility.inventoryRevision ?? "-"}` : `${tr(locale(), "修订", "revision")}=${facility.inventoryRevision ?? "-"}`}
                      </div>
                      <Show when={!hasInventory(facility.availableUnitsByKind)}>
                        <div class="feedback-detail micro-depot-facilities__state-cue micro-depot-facilities__state-cue--empty">
                          {tr(locale(), "库存为空。", "Inventory is empty.")}
                        </div>
                      </Show>
                    </div>
                    <div class="metric micro-depot-facilities__metric--primary">
                      <div class="metric__label">{tr(locale(), "吞吐", "Throughput")}</div>
                      <div class="metric__value">{`${facility.throughputRemainingUnits ?? "-"}/${facility.throughputLimitUnitsPerEpoch ?? "-"}`}</div>
                      <Show when={pct() !== null}>
                        <div
                          class={`micro-depot-throughput-bar${pct() < 30 ? " micro-depot-throughput-bar--low" : ""}`}
                          role="progressbar"
                          aria-label={tr(locale(), "周期吞吐余量", "Epoch throughput remaining")}
                          aria-valuemin="0"
                          aria-valuemax="100"
                          aria-valuenow={pct()}
                        >
                          <div class="micro-depot-throughput-bar__fill" style={{ width: `${pct()}%` }} />
                        </div>
                      </Show>
                      <div class="feedback-detail">
                        {zh()
                          ? `周期 #${facility.throughputEpoch ?? "-"} · 维护费：${facility.upkeepPaid == null ? "-" : facility.upkeepPaid ? "已付" : "未付"}`
                          : `${tr(locale(), "周期", "epoch")}=${facility.throughputEpoch ?? "-"} · ${tr(locale(), "维护费", "upkeep")}=${facility.upkeepPaid == null ? "-" : facility.upkeepPaid ? tr(locale(), "已付", "paid") : tr(locale(), "未付", "unpaid")}`}
                      </div>
                      <Show when={facility.upkeepPaid === false}>
                        <div class="feedback-detail micro-depot-facilities__state-cue micro-depot-facilities__state-cue--unpaid">
                          {tr(locale(), "维护费未付；服务可用性可能受限。", "Upkeep is unpaid; service availability may be constrained.")}
                        </div>
                      </Show>
                    </div>
                  </div>
                  <Show when={displayableStrings(facility.supportedResourceKinds).length > 0}>
                    <div class="feedback-detail">
                      {`${tr(locale(), "支持资源", "Supported resources")}: ${displayableStrings(facility.supportedResourceKinds).map((kind) => localizeResourceKind(kind, zh())).join(zh() ? "、" : ", ")}`}
                    </div>
                  </Show>
                  <Show when={actions().length > 0} fallback={<div class="feedback-detail">{tr(locale(), "当前快照没有发布可用微仓动作。", "The current snapshot publishes no available depot actions.")}</div>}>
                    <div class="badge-row badge-row--spaced" role="group" aria-label={tr(locale(), "可用微仓动作", "Available depot actions")}>
                      <For each={actions()}>
                        {(action) => {
                          const key = () => actionKeyFor(facility.facilityId, action);
                          const busy = () => actionStore.isBusy(key());
                          return (
                          <Show
                            when={typeof props.onSubmitGameplayAction === "function"}
                            fallback={(
                              <span
                                class="badge micro-depot-facilities__availability-badge"
                                data-action-availability="published"
                                data-availability-prefix={tr(locale(), "已发布 · ", "published · ")}
                              >
                                {zh() ? ACTION_LABELS_ZH[action] || action : action}
                              </span>
                            )}
                          >
                            <button
                              type="button"
                              class="badge micro-depot-facilities__availability-badge"
                              data-action-availability="interactive"
                              data-availability-prefix={tr(locale(), "已发布 · ", "published · ")}
                              data-micro-depot-action={action}
                              disabled={busy()}
                              aria-busy={busy() ? "true" : undefined}
                              onClick={() => {
                                void actionStore.run(
                                  key(),
                                  () => props.onSubmitGameplayAction({
                                    action_id: `m4_micro_depot_service:${JSON.stringify({ kind: action, facility_id: facility.facilityId })}`,
                                    facility_id: facility.facilityId,
                                    action,
                                  }),
                                  {
                                    classifyResult: (res) => {
                                      if (isRecord(res) && (res.ok === false || res.accepted === false)) {
                                        return {
                                          ok: false,
                                          message: String(res.reason || res.effect || tr(locale(), "微仓服务请求未获受理。", "Depot service request was rejected.")),
                                        };
                                      }
                                      return { ok: true };
                                    },
                                  },
                                );
                              }}
                            >
                              {zh() ? ACTION_LABELS_ZH[action] || action : action}
                            </button>
                          </Show>
                          );
                        }}
                      </For>
                    </div>
                    <Show when={facilityError()}>
                      <div role="alert" class="feedback-detail" data-testid={`micro-depot-action-error-${facility.facilityId || "unknown"}`}>
                        {facilityError()}
                      </div>
                    </Show>
                  </Show>
                  <details class="micro-depot-facilities__technical-evidence" data-testid="micro-depot-technical-evidence">
                    <summary>{tr(locale(), "技术证据", "Technical evidence")}</summary>
                    <div class="summary-grid micro-depot-facilities__technical-grid">
                      <div class="metric">
                        <div class="metric__label">{tr(locale(), "模块证据", "Module Evidence")}</div>
                        <div class="metric__value">{facility.moduleId || "-"}</div>
                        <div class="feedback-detail">{`${facility.moduleVersion || "-"} · wasm=${shortHash(facility.wasmHash)}`}</div>
                      </div>
                      <div class="metric">
                        <div class="metric__label">{tr(locale(), "回执 / 提案", "Receipt / Proposal")}</div>
                        <div class="metric__value">{shortHash(facility.lastReceiptId)}</div>
                        <div class="feedback-detail">{zh() ? `提案哈希=${shortHash(facility.lastProposalHash)}` : `proposal=${shortHash(facility.lastProposalHash)}`}</div>
                      </div>
                    </div>
                  </details>
                </div>
              );
            }}
          </For>
        </div>
      </section>
    </Show>
  );
}
