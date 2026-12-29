import { tr } from "./viewer_i18n.js";
import { For, Show, createSignal } from "solid-js";
import * as core from "./domain_models/viewer_state_selectors.js";
import { Badge, EmptyState } from "./viewer_ui_primitives.jsx";
import { CalloutCard, EntityListPendingState } from "./viewer_ui_cards.jsx";
import { TargetListWindow, createTargetListProjection } from "./target_list_window.jsx";
import { AgentActivitySurface } from "./agent_activity_surface.jsx";
import { AgentCallsignEditor, AgentServiceRecordBadges } from "./agent_service_record_badges.jsx";
import { resolveAgentServiceRecordView } from "./agent_service_record_model.js";
import { focusViewerPanel } from "./viewer_navigation.jsx";
import {
  pixelWorldReadableModuleLabel,
  pixelWorldSelectedEntityLabel,
} from "./pixel_world_identity.js";
import { formatWorldAxisDistance } from "./pixel_world_radar_minimap.jsx";
import { classifyAgentChassisRole, formatAgentChassisRoleLabel } from "./pixel_world_tactical_units.js";
import { dispatchStagePanToTarget } from "./viewer_command_tactical_cards.jsx";
import { deriveSettledLandmarkStampBits, SETTLED_LANDMARK_STAMP_BITS } from "./pixel_world_settled_landmark_stamps.js";
import { describeSiteBeaconSummary, describeSpatialCrisisSummary } from "./pixel_world_beacons_crises.js";
import { formatBilingualResourceToken, formatEnglishFacilityKindLabel } from "./pixel_world_bilingual_labels.js";
import { TargetsBeaconsCrisesSection } from "./targets_beacons_crises_section.jsx";
import {
  gameplayActionButtonBusyAttrs,
  gameplayActionButtonClass,
  gameplayActionButtonDisabled,
  gameplayActionDisabledReason,
  gameplayActionDisplayLabel,
} from "./viewer_gameplay_action_helpers.js";

const TARGET_RESOURCE_LABELS_ZH = {
  electricity: "电力",
  repair_kit: "维修组件",
  iron_ingot: "精炼铁锭",
  iron_ore: "铁矿石",
  iron: "铁材",
  water_ice: "水冰",
  water: "水资源",
  alloy_plate: "合金板",
  alloy: "合金",
  carbon_fuel: "碳燃料",
  rare_earth_oxide: "稀土氧化物",
  sulfide_ore: "硫化物矿",
  copper_wire: "铜导线",
  data: "数据单元",
  slag: "冶炼炉渣",
  smelter_slag: "冶炼炉渣",
  structural_frame: "结构框架",
  polymer_resin: "聚合物树脂",
  ore: "原矿",
};

const MODULE_KIND_LABELS_ZH = {
  factory: "工业厂房",
  relay: "通信中继",
  depot: "仓储设施",
  beacon: "信标",
  artifact: "模块设施",
};

function uiLocale() { return core.state.uiLocale; }

export function formatLocalizedTargetResources(resources, locale, fallbackRenderer) {
  if (!core.isLocaleZh(locale)) {
    return typeof fallbackRenderer === "function" ? fallbackRenderer(resources) : "-";
  }
  const entries = resources && typeof resources === "object" ? Object.entries(resources) : [];
  const nonZero = entries.filter(([, value]) => value !== null && value !== undefined);
  if (!nonZero.length) return "暂无库存";
  return nonZero
    .map(([kind, value]) => {
      const label = TARGET_RESOURCE_LABELS_ZH[kind] || kind;
      if (value && typeof value === "object") return `${label} ${JSON.stringify(value)}`;
      return `${label} ×${value}`;
    })
    .join(" · ");
}

function formatReadableCardResources(resources, locale, fallbackRenderer) {
  if (core.isLocaleZh(locale)) {
    return formatLocalizedTargetResources(resources, locale, fallbackRenderer);
  }
  const entries = resources && typeof resources === "object" ? Object.entries(resources) : [];
  const nonZero = entries.filter(([, value]) => value !== null && value !== undefined);
  if (!nonZero.length) {
    return typeof fallbackRenderer === "function" ? fallbackRenderer(resources) : "None";
  }
  return nonZero
    .map(([kind, value]) => (value && typeof value === "object"
      ? `${formatBilingualResourceToken(kind, NaN, false)} ${JSON.stringify(value)}`
      : formatBilingualResourceToken(kind, value, false, false)))
    .join(" · ");
}

function formatEntityPositionTag(pos) {
  if (!pos || typeof pos !== "object") return "";
  const xDist = formatWorldAxisDistance(pos.x_cm ?? pos.xCm);
  const yDist = formatWorldAxisDistance(pos.y_cm ?? pos.yCm);
  return xDist && yDist ? `${xDist}, ${yDist}` : "";
}

function locationLandmarkTags(loc, locale) {
  const tags = [];
  const bits = deriveSettledLandmarkStampBits(loc);
  if ((bits & SETTLED_LANDMARK_STAMP_BITS.active_smelter_hearth) !== 0 || loc?.active_smelter_hearth) {
    tags.push(tr(locale, "⌂ 热态炉口", "⌂ Active Hearth"));
  }
  if ((bits & SETTLED_LANDMARK_STAMP_BITS.slag_subgrade_backfilled) !== 0 || loc?.slag_subgrade_backfilled) {
    tags.push(tr(locale, "▦ 炉渣路基", "▦ Slag Subgrade"));
  }
  if ((bits & SETTLED_LANDMARK_STAMP_BITS.critical_durability_wear) !== 0) {
    tags.push(tr(locale, "△ 临界磨损(<20%)", "△ Critical Wear (<20%)"));
  } else if (loc?.meteor_crater_rimmed) {
    tags.push(tr(locale, "△ 陨坑环壁", "△ Crater Rim"));
  }
  if ((bits & SETTLED_LANDMARK_STAMP_BITS.subsurface_pocket_revealed) !== 0 || loc?.subsurface_pocket_revealed) {
    tags.push(tr(locale, "⬡ 富矿袋已揭晓", "⬡ Rich Pocket Revealed"));
  }
  return tags;
}

function isDepotDegradedRecord(depot) {
  if (!depot) return false;
  if (String(depot.status || "").toLowerCase() === "degraded") return true;
  if ((depot.upkeep_paid ?? depot.upkeepPaid) === false) return true;
  const rem = Number(depot.throughput_remaining_units ?? depot.throughputRemainingUnits);
  const lim = Number(depot.throughput_limit_units_per_epoch ?? depot.throughputLimitUnitsPerEpoch);
  if (Number.isFinite(rem) && Number.isFinite(lim) && lim > 0 && (rem / lim) < 0.3) return true;
  return false;
}

export function TargetsPanel(props) {
  const { lists, filterKey, scopeKey } = createTargetListProjection(core, props.observeViewerStateRevision);
  const locale = () => uiLocale();
  const gameplaySummary = () => core.buildGameplaySummary(locale());
  const participantEntry = () => gameplaySummary()?.participantEntry || null;
  const firstAgentClaimAction = () =>
    participantEntry()?.active
      ? null
      : (gameplaySummary()?.availableActions || []).find((action) => action.actionId === "claim_first_agent");
  const firstAgentClaimWaiting = () => Boolean(gameplayActionDisabledReason(firstAgentClaimAction(), gameplaySummary(), locale()));
  const hasSnapshot = () => Boolean(core.state.snapshot);
  const hasActiveFilter = () => String(filterKey() || "").trim().length > 0;
  const clearTargetFilter = () => {
    core.setSelectedSearch("");
    document.getElementById("entity-search")?.focus();
  };
  const [activeCategory, setActiveCategory] = createSignal("all");
  const [callsignEditorOpen, setCallsignEditorOpen] = createSignal(false);
  const [showAllDepots, setShowAllDepots] = createSignal(false);

  const allModules = () => {
    props.observeViewerStateRevision();
    return core.entityCollections?.().moduleVisualEntities || [];
  };
  const filteredModules = () => {
    const kw = String(filterKey() || "").trim().toLowerCase();
    const items = allModules();
    if (!kw) return items;
    return items.filter((mod) => {
      const readable = pixelWorldReadableModuleLabel(mod, mod.id, core.isLocaleZh(locale()));
      return `${mod.id} ${mod.kind} ${mod.module_id || ""} ${readable}`.toLowerCase().includes(kw);
    });
  };
  const hasPublishedModules = () => allModules().length > 0;
  const allBeacons = () => {
    props.observeViewerStateRevision();
    return core.entityCollections?.().siteBeacons || [];
  };
  const allCrises = () => {
    props.observeViewerStateRevision();
    return core.entityCollections?.().spatialCrises || [];
  };
  const filteredBeacons = () => {
    const kw = String(filterKey() || "").trim().toLowerCase();
    const items = allBeacons();
    if (!kw) return items;
    const zh = core.isLocaleZh(locale());
    return items.filter((b) => {
      const sum = describeSiteBeaconSummary(b, zh);
      return `${b.id} ${b.label || ""} ${b.material_kind || ""} ${sum.chip} ${sum.detail}`.toLowerCase().includes(kw);
    });
  };
  const filteredCrises = () => {
    const kw = String(filterKey() || "").trim().toLowerCase();
    const items = allCrises();
    if (!kw) return items;
    const zh = core.isLocaleZh(locale());
    return items.filter((c) => {
      const meta = describeSpatialCrisisSummary(c, zh);
      return `${c.id} ${c.label || ""} ${c.kind || ""} ${meta.name} ${meta.chip}`.toLowerCase().includes(kw);
    });
  };
  const hasPublishedBeacons = () => allBeacons().length > 0;
  const hasPublishedCrises = () => allCrises().length > 0;
  const totalFilteredCount = () =>
    lists().agents.length
    + lists().locations.length
    + (hasPublishedModules() ? filteredModules().length : 0)
    + filteredBeacons().length
    + filteredCrises().length;

  const resolveLocationLabel = (locationId) => {
    const id = String(locationId || "").trim();
    if (!id) return "-";
    const loc = core.state.snapshot?.model?.locations?.[id];
    return loc?.name || loc?.label || id;
  };
  const stationedAgentCount = (locationId) =>
    lists().agents.filter((agent) => agent.location_id === locationId).length;
  const depotForLocation = (locationId) => {
    const raw = core.state.snapshot?.player_gameplay?.micro_depot_facilities
      || gameplaySummary()?.microDepotFacilities
      || [];
    return raw.find((d) => (d.location_id || d.locationId) === locationId) || null;
  };
  const isAnomalyLocation = (loc) => {
    if (!loc?.id) return false;
    if (isDepotDegradedRecord(depotForLocation(loc.id))) return true;
    const bits = deriveSettledLandmarkStampBits(loc);
    return (bits & SETTLED_LANDMARK_STAMP_BITS.critical_durability_wear) !== 0;
  };
  const anomalyLocationIds = () => new Set((lists().locations || []).filter(isAnomalyLocation).map((l) => l.id));
  const isAnomalyAgent = (agent) => {
    if (!agent?.id) return false;
    if (agent.location_id && anomalyLocationIds().has(agent.location_id)) return true;
    const bits = deriveSettledLandmarkStampBits(agent);
    return (bits & SETTLED_LANDMARK_STAMP_BITS.critical_durability_wear) !== 0;
  };
  const resolveNearestHubForMod = (mod) => {
    const locs = lists().locations || [];
    const explicitId = mod?.location_id || mod?.anchor?.data?.location_id || "";
    if (explicitId) return locs.find((l) => l.id === explicitId) || null;
    const p = mod?.pos || mod?.anchor?.data?.pos;
    if (!p) return null;
    let best = null;
    let bestCm = Infinity;
    for (const loc of locs) {
      if (!loc?.pos) continue;
      const d = Math.hypot(Number(loc.pos.x_cm) - Number(p.x_cm), Number(loc.pos.y_cm) - Number(p.y_cm));
      if (d < bestCm) { bestCm = d; best = loc; }
    }
    return bestCm <= 3_500_000 ? best : null;
  };
  const isAnomalyModule = (mod) => {
    if (!mod?.id) return false;
    const bits = deriveSettledLandmarkStampBits(mod);
    if ((bits & SETTLED_LANDMARK_STAMP_BITS.critical_durability_wear) !== 0) return true;
    const hub = resolveNearestHubForMod(mod);
    return Boolean(hub && anomalyLocationIds().has(hub.id));
  };
  const displayedAgents = () => (activeCategory() === "alerts" ? lists().agents.filter(isAnomalyAgent) : lists().agents);
  const displayedLocations = () => (activeCategory() === "alerts" ? lists().locations.filter(isAnomalyLocation) : lists().locations);
  const displayedModules = () => (activeCategory() === "alerts" ? filteredModules().filter(isAnomalyModule) : filteredModules());
  const totalAnomalyCount = () =>
    lists().agents.filter(isAnomalyAgent).length
    + lists().locations.filter(isAnomalyLocation).length
    + (hasPublishedModules() ? filteredModules().filter(isAnomalyModule).length : 0)
    + filteredCrises().length;
  const myBoundAgentId = () => {
    props.observeViewerStateRevision();
    const id = String(core.state.auth?.boundAgentId || "").trim();
    if (!id || !core.state.snapshot?.model?.agents?.[id] || !core.isAgentVisibleToCurrentSession(id)) {
      return null;
    }
    return id;
  };
  const isMyAgentSelected = () => {
    const boundId = myBoundAgentId();
    return Boolean(boundId && isSelectedTarget("agent", boundId));
  };
  const selectMyBoundAgent = () => {
    const boundId = myBoundAgentId();
    if (!boundId) return;
    if (activeCategory() !== "all" && activeCategory() !== "agent") {
      setActiveCategory("all");
    }
    if (hasActiveFilter() && !lists().agents.some((agent) => agent.id === boundId)) {
      core.setSelectedSearch("");
    }
    core.applySelection({ kind: "agent", id: boundId });
  };
  const selectedLabel = () => {
    props.observeViewerStateRevision();
    if (!core.state.selectedKind || !core.state.selectedId) return null;
    if (core.state.selectedKind === "agent" && !core.isAgentVisibleToCurrentSession(core.state.selectedId)) {
      return null;
    }
    return pixelWorldSelectedEntityLabel(
      core.entityCollections(),
      { kind: core.state.selectedKind, id: core.state.selectedId },
      core.isLocaleZh(locale()),
    );
  };
  const isSelectedTarget = (kind, id) => {
    props.observeViewerStateRevision();
    return core.state.selectedKind === kind && core.state.selectedId === id;
  };

  return (
    <div class="stack">
      <Show
        when={selectedLabel()}
        fallback={
          <EmptyState>
            {tr(
              locale(),
              "先在「目标」中锁定一个行动体或地点，再回到世界查看局势；指挥面板只处理当前选中的目标。",
              "Lock onto an agent or location in Targets first, then read the world; the command surface handles only the selected target.",
            )}
          </EmptyState>
        }
      >
        {(selected) => (
          <div class="badge-row target-lock-bar">
            <div class="target-lock-bar__identity">
              <Badge class="badge badge--accent">{tr(locale(), "已锁定目标", "Locked Target")}</Badge>
              <Badge>{selected()}</Badge>
              <Show when={core.state.selectedKind === "agent"}>
                <AgentServiceRecordBadges
                  view={resolveAgentServiceRecordView(
                    core.state.snapshot?.player_gameplay?.agent_service_record?.agent_id === core.state.selectedId
                      ? core.state.snapshot.player_gameplay
                      : null,
                    locale(),
                  )}
                  locale={locale()}
                />
                <Show when={isMyAgentSelected()}>
                  <button
                    type="button"
                    class="route-handoff-btn targets-callsign-toggle-btn"
                    data-testid="targets-toggle-callsign-editor"
                    aria-expanded={callsignEditorOpen() ? "true" : "false"}
                    onClick={() => setCallsignEditorOpen((v) => !v)}
                  >
                    {callsignEditorOpen() ? tr(locale(), "收起代号", "Hide Callsign") : tr(locale(), "✎ 代号", "✎ Callsign")}
                  </button>
                </Show>
              </Show>
            </div>
            <div class="target-lock-bar__actions">
              <button
                type="button"
                class="route-handoff-btn command-tactical-card__pan-btn"
                data-testid="viewer-targets-pan-locked"
                onClick={() => {
                  if (core.state.selectedKind && core.state.selectedId) {
                    dispatchStagePanToTarget({ kind: core.state.selectedKind, id: core.state.selectedId });
                  }
                }}
              >
                {tr(locale(), "⊕ 视野居中", "⊕ Center")}
              </button>
              <button
                type="button"
                class="route-handoff-btn route-handoff-btn--primary"
                data-testid="viewer-targets-open-command"
                onClick={() => focusViewerPanel("viewer-details-panel")}
              >
                {tr(locale(), "进入指令 →", "Open Command →")}
              </button>
            </div>
            <Show when={core.state.selectedKind === "agent" && isMyAgentSelected() && callsignEditorOpen()}>
              <div class="target-lock-bar__callsign-drawer">
                <AgentCallsignEditor
                  core={core}
                  agentId={core.state.selectedId}
                  currentCallsign={core.state.snapshot?.player_gameplay?.agent_service_record?.visible_custom_callsign || ""}
                  locale={locale()}
                />
              </div>
            </Show>
          </div>
        )}
      </Show>
      <Show when={participantEntry()?.active}>
        <div data-testid="targets-canonical-participant-entry-card" data-participant-entry-state={participantEntry().state}>
          <CalloutCard
            title={tr(locale(), "正式参与者入场与归属恢复", "Canonical Participant Entry & Recovery")}
            badge={participantEntry().label}
            badgeClass={participantEntry().state === "rejected" ? "badge badge--warn" : "badge badge--accent"}
            variant={participantEntry().state === "rejected" ? "warn" : null}
          >
            <div class="feedback-summary">{participantEntry().summary}</div>
            <div class="feedback-detail">{participantEntry().nextStep}</div>
            <div class="toolbar">
              <button
                type="button"
                class="route-handoff-btn route-handoff-btn--primary"
                data-testid="targets-open-canonical-entry"
                onClick={() => {
                  focusViewerPanel("viewer-details-panel");
                  if (typeof document !== "undefined") {
                    document.getElementById("viewer-canonical-participant-entry")?.scrollIntoView?.({ block: "nearest" });
                  }
                }}
              >
                {participantEntry().ctaLabel}
              </button>
            </div>
          </CalloutCard>
        </div>
      </Show>
      <Show when={firstAgentClaimAction()}>
        {(action) => (
          <CalloutCard
            title={tr(locale(), "认领第一个 Agent", "Claim Your First Agent")}
            badge={firstAgentClaimWaiting() ? "waiting" : "ready"}
            badgeClass={firstAgentClaimWaiting() ? "badge badge--accent" : "badge badge--good"}
            variant={firstAgentClaimWaiting() ? "warn" : null}
          >
            <div class="feedback-summary">
              {gameplayActionDisabledReason(action(), gameplaySummary(), locale())
                || tr(
                  locale(),
                  "当前账户尚未绑定个人 Agent；可使用已发布的认领入口，提交并同步后核对个人归属。",
                  "This account has no bound personal Agent. Use the published claim action, then verify personal ownership after submission and sync.",
                )}
            </div>
            <Show when={firstAgentClaimWaiting()}>
              <props.StarterOcOnboardingPanel
                gameplay={gameplaySummary()}
                locale={locale()}
                waitingForFirstAgent={true}
              />
            </Show>
            <div class="toolbar">
              <button
                class={gameplayActionButtonClass(action())}
                aria-busy={gameplayActionButtonBusyAttrs(action())}
                disabled={gameplayActionButtonDisabled(action(), gameplaySummary(), locale())}
                onClick={() => props.renderGameplayAction(action())}
              >
                {gameplayActionDisplayLabel(action(), locale())}
              </button>
            </div>
          </CalloutCard>
        )}
      </Show>
      <div class="field">
        <div class="search-label-row">
          <label for="entity-search">{tr(locale(), "筛选目标", "Filter targets")}</label>
          <span class="search-shortcut-hint" aria-hidden="true">
            <kbd class="search-shortcut-kbd">/</kbd>
            <span>{tr(locale(), "快速定位", "Quick filter")}</span>
          </span>
        </div>
        <div class="search-input-row">
          <input
            id="entity-search"
            type="search"
            aria-keyshortcuts="/"
            placeholder={(hasPublishedBeacons() || hasPublishedCrises())
              ? tr(locale(), "搜索行动体、地点、设施、信标或危机", "Search agents, locations, facilities, beacons, or crises")
              : tr(locale(), "搜索行动体、地点或设施", "Search agents, locations, or facilities")}
            value={filterKey()}
            onInput={(event) => core.setSelectedSearch(event.currentTarget.value)}
            onKeyDown={(event) => {
              if (
                event.key === "Escape"
                && !event.isComposing
                && event.keyCode !== 229
                && hasActiveFilter()
              ) {
                event.preventDefault();
                core.setSelectedSearch("");
              }
            }}
          />
          <Show when={hasActiveFilter()}>
            <button
              type="button"
              class="search-clear-btn"
              data-testid="viewer-clear-entity-search"
              aria-label={tr(locale(), "清空目标筛选", "Clear target filter")}
              onClick={clearTargetFilter}
            >
              {tr(locale(), "清空", "Clear")}
            </button>
          </Show>
        </div>
      </div>
      <div class="targets-category-tabs" data-testid="viewer-targets-category-tabs" role="group" aria-label={tr(locale(), "目标分类筛选", "Target category filter")}>
        <button
          type="button"
          class={activeCategory() === "all" ? "targets-category-tab targets-category-tab--active" : "targets-category-tab"}
          data-testid="viewer-targets-tab-all"
          aria-pressed={activeCategory() === "all" ? "true" : "false"}
          onClick={() => setActiveCategory("all")}
        >
          {`${tr(locale(), "全部", "All")} (${totalFilteredCount()})`}
        </button>
        <button
          type="button"
          class={activeCategory() === "agent" ? "targets-category-tab targets-category-tab--active" : "targets-category-tab"}
          data-testid="viewer-targets-tab-agent"
          aria-pressed={activeCategory() === "agent" ? "true" : "false"}
          onClick={() => setActiveCategory("agent")}
        >
          {`${tr(locale(), "行动体", "Agents")} (${lists().agents.length})`}
        </button>
        <button
          type="button"
          class={activeCategory() === "location" ? "targets-category-tab targets-category-tab--active" : "targets-category-tab"}
          data-testid="viewer-targets-tab-location"
          aria-pressed={activeCategory() === "location" ? "true" : "false"}
          onClick={() => setActiveCategory("location")}
        >
          {`${tr(locale(), "地点", "Locations")} (${lists().locations.length})`}
        </button>
        <Show when={hasPublishedModules()}>
          <button
            type="button"
            class={activeCategory() === "facility" ? "targets-category-tab targets-category-tab--active" : "targets-category-tab"}
            data-testid="viewer-targets-tab-facility"
            aria-pressed={activeCategory() === "facility" ? "true" : "false"}
            onClick={() => setActiveCategory("facility")}
          >
            {`${tr(locale(), "设施", "Facilities")} (${filteredModules().length})`}
          </button>
        </Show>
        <Show when={hasPublishedBeacons()}>
          <button
            type="button"
            class={activeCategory() === "beacon" ? "targets-category-tab targets-category-tab--active" : "targets-category-tab"}
            data-testid="viewer-targets-tab-beacon"
            aria-pressed={activeCategory() === "beacon" ? "true" : "false"}
            onClick={() => setActiveCategory(activeCategory() === "beacon" ? "all" : "beacon")}
          >
            {`${tr(locale(), "◈ 信标", "◈ Beacons")} (${filteredBeacons().length})`}
          </button>
        </Show>
        <Show when={totalAnomalyCount() > 0 || activeCategory() === "alerts"}>
          <button
            type="button"
            class={`targets-category-tab targets-category-tab--alerts${activeCategory() === "alerts" ? " targets-category-tab--active" : ""}`}
            data-testid="viewer-targets-tab-alerts"
            aria-pressed={activeCategory() === "alerts" ? "true" : "false"}
            onClick={() => setActiveCategory(activeCategory() === "alerts" ? "all" : "alerts")}
          >
            {`${tr(locale(), "⚠ 异常", "! Alerts")} (${totalAnomalyCount()})`}
          </button>
        </Show>
        <Show when={myBoundAgentId()}>
          <button
            type="button"
            class={isMyAgentSelected() ? "targets-my-agent-btn targets-my-agent-btn--active" : "targets-my-agent-btn"}
            data-testid="viewer-targets-select-my-agent"
            aria-pressed={isMyAgentSelected() ? "true" : "false"}
            onClick={selectMyBoundAgent}
          >
            {isMyAgentSelected()
              ? tr(locale(), "已锁定我的 Agent", "My Agent Locked")
              : tr(locale(), "定位我的 Agent", "Select My Agent")}
          </button>
        </Show>
      </div>
      <Show when={(() => {
        const cat = activeCategory();
        if (cat === "agent" || cat === "facility" || cat === "beacon") return null;
        const items = (displayedLocations() || []).map((loc) => {
          const d = depotForLocation(loc.id);
          if (!d) return null;
          const rem = Number(d.throughput_remaining_units ?? d.throughputRemainingUnits);
          const lim = Number(d.throughput_limit_units_per_epoch ?? d.throughputLimitUnitsPerEpoch);
          const pct = Number.isFinite(rem) && Number.isFinite(lim) && lim > 0
            ? Math.max(0, Math.min(100, Math.round((rem / lim) * 100)))
            : null;
          if (pct === null) return null;
          const unpaid = (d.upkeep_paid ?? d.upkeepPaid) === false;
          const degraded = isDepotDegradedRecord(d);
          return { id: loc.id, name: loc.name || loc.label || loc.id, pct, unpaid, degraded };
        }).filter(Boolean).sort((a, b) => (Number(b.degraded) - Number(a.degraded)) || (Number(b.unpaid) - Number(a.unpaid)) || (a.pct - b.pct));
        return items.length > 0 ? items : null;
      })()}>
        {(depots) => {
          const cap = () => (activeCategory() === "all" && !showAllDepots() ? 4 : depots().length);
          const visibleDepots = () => depots().slice(0, cap());
          const hiddenCount = () => Math.max(0, depots().length - visibleDepots().length);
          return (
          <div class="targets-depot-overview" data-testid="targets-depot-overview-strip" role="group" aria-label={tr(locale(), "微仓吞吐态势快览", "Micro-depot throughput overview")}>
            <div class="targets-depot-overview__header">
              <span class="targets-depot-overview__eyebrow">{tr(locale(), "微仓吞吐重点", "Priority Depot Load")}</span>
              <Show when={activeCategory() === "all" && depots().length > 4} fallback={<span class="targets-depot-overview__hint">{tr(locale(), "点击锁定并居中", "Click to lock & center")}</span>}>
                <button
                  type="button"
                  class="targets-depot-overview__more-btn"
                  data-testid="targets-depot-overview-expand"
                  onClick={() => setShowAllDepots((v) => !v)}
                >
                  {showAllDepots()
                    ? tr(locale(), "收起正常站点", "Collapse healthy")
                    : tr(locale(), `+${hiddenCount()} 正常站点`, `+${hiddenCount()} healthy`)}
                </button>
              </Show>
            </div>
            <div class="targets-depot-overview__grid">
              <For each={visibleDepots()}>
                {(item) => (
                  <button
                    type="button"
                    class={`targets-depot-overview__card${item.degraded ? " targets-depot-overview__card--warn" : ""}${isSelectedTarget("location", item.id) ? " targets-depot-overview__card--selected" : ""}`}
                    data-testid={`targets-depot-quick-${item.id}`}
                    onClick={() => {
                      core.applySelection({ kind: "location", id: item.id });
                      if (typeof window !== "undefined") {
                        window.dispatchEvent(new CustomEvent("oasis7:pixel-world-pan-to-entity", { detail: { kind: "location", id: item.id } }));
                      }
                    }}
                  >
                    <div class="targets-depot-overview__top">
                      <span class="targets-depot-overview__name">{item.degraded ? `⚠ ${item.name}` : item.name}</span>
                      <span class="targets-depot-overview__pct">
                        {`${item.pct}%${item.unpaid ? tr(locale(), " · 欠费", " · unpaid") : ""}`}
                      </span>
                    </div>
                    <div class="target-location-depot-meter" aria-hidden="true">
                      <div
                        class={`target-location-depot-meter__fill${item.degraded ? " target-location-depot-meter__fill--warn" : ""}`}
                        style={{ width: `${item.pct}%` }}
                      />
                    </div>
                  </button>
                )}
              </For>
            </div>
          </div>
          );
        }}
      </Show>
      <TargetsBeaconsCrisesSection
        locale={locale}
        activeCategory={activeCategory}
        hasBeacons={hasPublishedBeacons}
        hasCrises={hasPublishedCrises}
        displayedBeacons={filteredBeacons}
        displayedCrises={filteredCrises}
        resolveLocationLabel={resolveLocationLabel}
        isSelectedTarget={isSelectedTarget}
        onClearFilter={clearTargetFilter}
      />
      <Show when={activeCategory() === "all" || activeCategory() === "agent" || (activeCategory() === "alerts" && displayedAgents().length > 0)}>
        <div>
          <div class={activeCategory() === "agent" ? "panel__title panel__title--spaced sr-only" : "panel__title panel__title--spaced"}>{tr(locale(), "行动体", "Agents")}</div>
          <div class="list">
            <Show
              when={displayedAgents().length > 0}
              fallback={
                !hasSnapshot()
                  ? <EntityListPendingState locale={locale()} label={tr(locale(), "行动体", "agents")} />
                  : hasActiveFilter()
                    ? (
                      <EmptyState class="filter-empty-state">
                        <span>{tr(locale(), "没有匹配当前筛选条件的行动体。", "No agents match the current filter.")}</span>
                        <button
                          type="button"
                          class="route-handoff-btn"
                          data-testid="viewer-clear-agents-filter"
                          onClick={clearTargetFilter}
                        >
                          {tr(locale(), "清空筛选", "Clear filter")}
                        </button>
                      </EmptyState>
                    )
                    : <EmptyState>{tr(locale(), "当前快照里没有行动体。", "No agents in current snapshot.")}</EmptyState>
              }
            >
              <TargetListWindow items={displayedAgents()} filterKey={filterKey()} scopeKey={scopeKey()} locale={locale()} kind="agent">
                {(agent, index) => {
                  const status = () => props.describeAgentSessionStatus(agent().id, locale());
                  const displayName = () => agent().name || agent().label || agent().id;
                  const coords = () => formatEntityPositionTag(agent().pos);
                  return (
                    <button
                      class="list-item"
                      data-testid={index() === 0 ? "viewer-playthrough-select-agent" : `viewer-select-agent-${agent().id}`}
                      data-select-kind="agent"
                      data-select-id={agent().id}
                      data-agent-session-status={status().kind}
                      data-selected={isSelectedTarget("agent", agent().id)}
                      aria-pressed={isSelectedTarget("agent", agent().id) ? "true" : "false"}
                      onClick={() => core.applySelection({ kind: "agent", id: agent().id })}
                      onDblClick={() => { core.applySelection({ kind: "agent", id: agent().id }); focusViewerPanel("viewer-details-panel"); }}
                      onKeyDown={(e) => { if (e.key === "Enter" && isSelectedTarget("agent", agent().id)) { e.preventDefault(); focusViewerPanel("viewer-details-panel"); } }}
                    >
                      <div class="list-item__header">
                        <div class="list-item__title">{displayName()}</div>
                        <div class="target-card__header-pills">
                          <Show when={coords()}>
                            <span class="target-card__coords-pill" data-testid="target-card-coords">{coords()}</span>
                          </Show>
                          <Show when={isSelectedTarget("agent", agent().id)}>
                            <span class="list-item__selected-label">{tr(locale(), "已选中", "Selected")}</span>
                            <span class="list-item__quick-command" data-testid="target-card-open-command" onClick={(e) => { e.stopPropagation(); focusViewerPanel("viewer-details-panel"); }}>{tr(locale(), "指令 →", "Command →")}</span>
                          </Show>
                        </div>
                      </div>
                      <div class="badge-row">
                        <span class={displayName() !== agent().id ? "entity-id sr-only" : "entity-id"}>{agent().id}</span>
                        {(() => {
                          const activeId = gameplaySummary()?.activeAgentId || core.state.auth?.boundAgentId || null;
                          const role = classifyAgentChassisRole(agent(), { commercial_surface: { active_agent_id: activeId } });
                          const roleLabel = formatAgentChassisRoleLabel(role, core.isLocaleZh(locale()), agent().id === activeId);
                          return (
                            <span
                              class={`target-agent-chassis-pill target-agent-chassis-pill--${role}`}
                              data-testid="target-agent-chassis-role"
                            >
                              {roleLabel}
                            </span>
                          );
                        })()}
                        <Badge class={status().badgeClass}>{status().badge}</Badge>
                        <Show when={agent().location_id && anomalyLocationIds().has(agent().location_id)}>
                          <Badge class="badge badge--warn">{tr(locale(), "⚠ 驻留降级站点", "! Degraded Hub")}</Badge>
                        </Show>
                        <Show when={status().binding.playerId && status().kind === "other_bound"}>
                          <Badge>{`${tr(locale(), "归属账号", "Owner")}: ${status().binding.playerId}`}</Badge>
                        </Show>
                      </div>
                      <div class="list-item__meta">
                        {`${tr(locale(), "地点", "Location")}: ${resolveLocationLabel(agent().location_id)} · ${tr(locale(), "资源", "Resources")}: ${formatReadableCardResources(agent().resources, locale(), props.renderResourceSummary)}`}
                      </div>
                      <AgentActivitySurface activity={agent().activity} locale={locale()} />
                      <Show when={!status().isCurrentSessionAgent && status().kind !== "current" && status().kind !== "bound_current" && status().detail}><div class={isSelectedTarget("agent", agent().id) ? "list-item__meta" : "list-item__meta sr-only"}>{status().detail}</div></Show>
                    </button>
                  );
                }}
              </TargetListWindow>
            </Show>
          </div>
        </div>
      </Show>
      <Show when={activeCategory() === "all" || activeCategory() === "location" || (activeCategory() === "alerts" && displayedLocations().length > 0)}>
        <div>
          <div class={activeCategory() === "location" ? "panel__title panel__title--spaced sr-only" : "panel__title panel__title--spaced"}>{tr(locale(), "地点", "Locations")}</div>
          <div class="list">
            <Show
              when={displayedLocations().length > 0}
              fallback={
                !hasSnapshot()
                  ? <EntityListPendingState locale={locale()} label={tr(locale(), "地点", "locations")} />
                  : hasActiveFilter()
                    ? (
                      <EmptyState class="filter-empty-state">
                        <span>{tr(locale(), "没有匹配当前筛选条件的地点。", "No locations match the current filter.")}</span>
                        <button
                          type="button"
                          class="route-handoff-btn"
                          data-testid="viewer-clear-locations-filter"
                          onClick={clearTargetFilter}
                        >
                          {tr(locale(), "清空筛选", "Clear filter")}
                        </button>
                      </EmptyState>
                    )
                    : <EmptyState>{tr(locale(), "当前快照里没有地点。", "No locations in current snapshot.")}</EmptyState>
              }
            >
              <TargetListWindow items={displayedLocations()} filterKey={filterKey()} scopeKey={scopeKey()} locale={locale()} kind="location">
                {(location) => {
                  const coords = () => formatEntityPositionTag(location().pos);
                  const stationed = () => stationedAgentCount(location().id);
                  const depot = () => depotForLocation(location().id);
                  const landmarks = () => locationLandmarkTags(location(), locale());
                  const depotDegraded = () => isDepotDegradedRecord(depot());
                  const depotBadge = () => {
                    const d = depot();
                    if (!d) return "";
                    const rem = d.throughput_remaining_units ?? d.throughputRemainingUnits;
                    const lim = d.throughput_limit_units_per_epoch ?? d.throughputLimitUnitsPerEpoch;
                    const unpaid = (d.upkeep_paid ?? d.upkeepPaid) === false;
                    const degraded = depotDegraded();
                    return tr(
                      locale(),
                      `${degraded ? "⚠ 微仓降级" : "微仓储运"} ${rem ?? "-"}/${lim ?? "-"}${unpaid ? " · 欠费" : ""}`,
                      `${degraded ? "! Depot degraded" : "Depot"} ${rem ?? "-"}/${lim ?? "-"}${unpaid ? " · unpaid" : ""}`,
                    );
                  };
                  return (
                    <button
                      class="list-item"
                      data-testid={`viewer-select-location-${location().id}`}
                      data-select-kind="location"
                      data-select-id={location().id}
                      data-selected={isSelectedTarget("location", location().id)}
                      aria-pressed={isSelectedTarget("location", location().id) ? "true" : "false"}
                      onClick={() => core.applySelection({ kind: "location", id: location().id })}
                      onDblClick={() => { core.applySelection({ kind: "location", id: location().id }); focusViewerPanel("viewer-details-panel"); }}
                      onKeyDown={(e) => { if (e.key === "Enter" && isSelectedTarget("location", location().id)) { e.preventDefault(); focusViewerPanel("viewer-details-panel"); } }}
                    >
                      <div class="list-item__header">
                        <div class="list-item__title">{location().name || location().id}</div>
                        <div class="target-card__header-pills">
                          <Show when={coords()}>
                            <span class="target-card__coords-pill" data-testid="target-card-coords">{coords()}</span>
                          </Show>
                          <Show when={isSelectedTarget("location", location().id)}>
                            <span class="list-item__selected-label">{tr(locale(), "已选中", "Selected")}</span>
                            <span class="list-item__quick-command" data-testid="target-card-open-command" onClick={(e) => { e.stopPropagation(); focusViewerPanel("viewer-details-panel"); }}>{tr(locale(), "核查 →", "Inspect →")}</span>
                          </Show>
                        </div>
                      </div>
                      <div class="badge-row">
                        <span class={(location().name && location().name !== location().id) ? "entity-id sr-only" : "entity-id"}>{location().id}</span>
                        <Show when={stationed() > 0}>
                          <Badge class="badge badge--accent">
                            {tr(locale(), `驻留 ${stationed()} 行动体`, `${stationed()} stationed`)}
                          </Badge>
                        </Show>
                        <Show when={depotBadge()}>
                          <Badge class={depotDegraded() ? "badge badge--warn" : "badge badge--good"}>
                            {depotBadge()}
                          </Badge>
                        </Show>
                        <For each={landmarks()}>
                          {(tag) => <Badge>{tag}</Badge>}
                        </For>
                      </div>
                      <Show when={(() => {
                        const d = depot();
                        if (!d) return null;
                        const rem = Number(d.throughput_remaining_units ?? d.throughputRemainingUnits);
                        const lim = Number(d.throughput_limit_units_per_epoch ?? d.throughputLimitUnitsPerEpoch);
                        return Number.isFinite(rem) && Number.isFinite(lim) && lim > 0
                          ? Math.max(0, Math.min(100, Math.round((rem / lim) * 100)))
                          : null;
                      })()}>
                        {(pct) => (
                          <div class="target-location-depot-meter" data-testid="target-location-depot-bar" aria-hidden="true">
                            <div
                              class={`target-location-depot-meter__fill${depotDegraded() ? " target-location-depot-meter__fill--warn" : ""}`}
                              style={{ width: `${pct()}%` }}
                            />
                          </div>
                        )}
                      </Show>
                      <div class="list-item__meta">
                        {`${tr(locale(), "半径", "Radius")}: ${
                          core.formatPhysicalDistanceCm(location().profile?.radius_cm ?? depot()?.service_radius_cm ?? depot()?.serviceRadiusCm, locale()) || "-"
                        } · ${tr(locale(), "资源", "Resources")}: ${formatReadableCardResources(location().resources, locale(), props.renderResourceSummary)}`}
                      </div>
                    </button>
                  );
                }}
              </TargetListWindow>
            </Show>
          </div>
        </div>
      </Show>
      <Show when={hasPublishedModules() && (activeCategory() === "all" || activeCategory() === "facility" || (activeCategory() === "alerts" && displayedModules().length > 0))}>
        <div>
          <div class={activeCategory() === "facility" ? "panel__title panel__title--spaced sr-only" : "panel__title panel__title--spaced"}>{tr(locale(), "设施", "Facilities")}</div>
          <div class="list">
            <Show
              when={displayedModules().length > 0}
              fallback={(
                <EmptyState class="filter-empty-state">
                  <span>{tr(locale(), "没有匹配当前筛选条件的设施。", "No facilities match the current filter.")}</span>
                  <button
                    type="button"
                    class="route-handoff-btn"
                    data-testid="viewer-clear-facilities-filter"
                    onClick={clearTargetFilter}
                  >
                    {tr(locale(), "清空筛选", "Clear filter")}
                  </button>
                </EmptyState>
              )}
            >
              <For each={displayedModules()}>
                {(mod) => {
                  const pos = () => mod.pos || mod.anchor?.data?.pos;
                  const coords = () => formatEntityPositionTag(pos());
                  const readableName = () => pixelWorldReadableModuleLabel(mod, mod.id, core.isLocaleZh(locale()));
                  const kindCopy = () => (core.isLocaleZh(locale())
                    ? (MODULE_KIND_LABELS_ZH[mod.kind] || mod.kind || "设施")
                    : formatEnglishFacilityKindLabel(mod.kind));
                  const isSmelter = () => mod.active_smelter_hearth === true
                    || mod.kind === "factory"
                    || String(mod.factory_kind || "").toLowerCase().includes("smelter");
                  const hubMeta = () => {
                    const p = pos();
                    const locs = lists().locations || [];
                    const explicitId = mod.location_id || mod.anchor?.data?.location_id || "";
                    let best = explicitId ? locs.find((l) => l.id === explicitId) : null;
                    let bestCm = best?.pos && p ? Math.hypot(Number(best.pos.x_cm) - Number(p.x_cm), Number(best.pos.y_cm) - Number(p.y_cm)) : Infinity;
                    if (!best && p) {
                      for (const loc of locs) {
                        if (!loc?.pos) continue;
                        const d = Math.hypot(Number(loc.pos.x_cm) - Number(p.x_cm), Number(loc.pos.y_cm) - Number(p.y_cm));
                        if (d < bestCm) { bestCm = d; best = loc; }
                      }
                    }
                    if (!best || bestCm > 3_500_000) return "";
                    const dist = Number.isFinite(bestCm) ? formatWorldAxisDistance(bestCm) : "";
                    const hubName = best.name || best.label || best.id;
                    return tr(locale(), `供能站点: ${hubName}${dist ? ` · 距此 ${dist}` : ""}`, `Hub: ${hubName}${dist ? ` · ${dist}` : ""}`);
                  };
                  return (
                    <button
                      type="button"
                      class="list-item"
                      data-testid={`viewer-select-module-${mod.id}`}
                      data-select-kind="module_visual"
                      data-select-id={mod.id}
                      data-selected={isSelectedTarget("module_visual", mod.id)}
                      aria-pressed={isSelectedTarget("module_visual", mod.id) ? "true" : "false"}
                      onClick={() => core.applySelection({ kind: "module_visual", id: mod.id })}
                      onDblClick={() => { core.applySelection({ kind: "module_visual", id: mod.id }); focusViewerPanel("viewer-details-panel"); }}
                      onKeyDown={(e) => { if (e.key === "Enter" && isSelectedTarget("module_visual", mod.id)) { e.preventDefault(); focusViewerPanel("viewer-details-panel"); } }}
                    >
                      <div class="list-item__header">
                        <div class="list-item__title">{readableName()}</div>
                        <div class="target-card__header-pills">
                          <Show when={coords()}>
                            <span class="target-card__coords-pill" data-testid="target-card-coords">{coords()}</span>
                          </Show>
                          <Show when={isSelectedTarget("module_visual", mod.id)}>
                            <span class="list-item__selected-label">{tr(locale(), "已选中", "Selected")}</span>
                            <span class="list-item__quick-command" data-testid="target-card-open-command" onClick={(e) => { e.stopPropagation(); focusViewerPanel("viewer-details-panel"); }}>{tr(locale(), "核查 →", "Inspect →")}</span>
                          </Show>
                        </div>
                      </div>
                      <div class="badge-row">
                        <span class={readableName() !== mod.id ? "entity-id sr-only" : "entity-id"}>{mod.id}</span>
                        <Badge class="badge badge--accent">{kindCopy()}</Badge>
                        <Show when={isSmelter()}>
                          <Badge class="badge badge--good">{tr(locale(), "🔥 热态冶炼中", "Active Smelter")}</Badge>
                        </Show>
                      </div>
                      <Show when={hubMeta()}>
                        <div class="list-item__meta">{hubMeta()}</div>
                      </Show>
                    </button>
                  );
                }}
              </For>
            </Show>
          </div>
        </div>
      </Show>
    </div>
  );
}
