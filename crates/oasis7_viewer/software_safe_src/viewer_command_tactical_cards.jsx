import { tr } from "./viewer_i18n.js";
import { For, Show } from "solid-js";
import * as core from "./domain_models/viewer_state_selectors.js";
import {
  pixelWorldReadableAgentLabel,
  pixelWorldReadableLocationLabel,
  pixelWorldReadableModuleLabel,
} from "./pixel_world_identity.js";
import { focusViewerPanel } from "./viewer_navigation.jsx";
import { formatBilingualResourceToken, formatEnglishFacilityKindLabel } from "./pixel_world_bilingual_labels.js";
import {
  FacilityConduitMiniDiagram,
  RoverCockpitTelemetryStrip,
  StationSchematicMiniDiagram,
  classifyResourceCategory,
  formatHumanizedModuleDomain,
} from "./command_schematic_telemetry.jsx";

const RESOURCE_LABELS_ZH = {
  electricity: "电力",
  power: "电力",
  data: "数据单元",
  repair_kit: "维修组件",
  iron_ingot: "精炼铁锭",
  iron_ore: "铁矿石",
  iron: "铁材",
  iron_nickel_alloy: "铁镍合金",
  alloy_plate: "合金板",
  copper_wire: "铜导线",
  water_ice: "水冰",
  carbon_fuel: "碳燃料",
  rare_earth_oxide: "稀土氧化物",
  sulfide_ore: "硫化矿",
  silicate_matrix: "硅酸盐基质",
  smelter_slag: "冶炼炉渣",
};

const VEIN_COMPOUND_LABELS_ZH = {
  silicate_matrix: ["硅酸盐矿", "Silicate"],
  iron_nickel_alloy: ["铁镍合金矿", "Fe-Ni Alloy"],
  water_ice: ["水冰矿", "Water Ice"],
  hydrated_mineral: ["含水矿物", "Hydrated Mineral"],
  carbonaceous_organic: ["碳质有机矿", "Carbonaceous"],
  sulfide_ore: ["硫化物矿", "Sulfide Ore"],
  rare_earth_oxide: ["稀土氧化物矿", "Rare-Earth"],
  uranium_bearing_ore: ["含铀矿脉", "Uranium Ore"],
  thorium_bearing_ore: ["含钍矿脉", "Thorium Ore"],
};

function selectTargetWithFallback(target, customHandler) {
  if (!target?.kind || !target?.id) return;
  if (typeof customHandler === "function") {
    customHandler(target);
  } else {
    core.applySelection?.(target);
  }
}

export function dispatchStagePanToTarget(target, customViewHandler = null) {
  if (!target?.kind || !target?.id) return;
  if (typeof window !== "undefined") {
    window.dispatchEvent(new CustomEvent("oasis7:pixel-world-pan-to-entity", { detail: target }));
  }
  const focusStage = customViewHandler && typeof customViewHandler === "object"
    ? customViewHandler.focusStage !== false
    : true;
  if (!focusStage) return;
  const inFocus = typeof document !== "undefined"
    && document.body?.classList?.contains?.("pixel-world-focus-active") === true;
  if (!inFocus) {
    if (typeof customViewHandler === "function") customViewHandler();
    else focusViewerPanel("viewer-stage-panel");
  }
}

const MODULE_KIND_ZH = {
  factory: "工业厂房",
  power: "能源阵列",
  radiation_power: "辐射发电阵列",
  relay: "通信中继",
  depot: "仓储微仓",
  beacon: "导航信标",
  artifact: "模块制品",
};


function formatAxisDistanceCm(cmValue) {
  const num = Number(cmValue);
  if (!Number.isFinite(num)) return null;
  const meters = num / 100;
  if (Math.abs(meters) >= 1000) {
    return `${(meters / 1000).toFixed(1).replace(/\.0$/, "")} km`;
  }
  return `${Math.round(meters)} m`;
}

export function formatEntity2dCoords(pos, locale) {
  if (!pos || typeof pos !== "object") return tr(locale, "坐标待同步", "Coords pending");
  const x = formatAxisDistanceCm(pos.x_cm ?? pos.xCm);
  const y = formatAxisDistanceCm(pos.y_cm ?? pos.yCm);
  if (!x || !y) return tr(locale, "坐标待同步", "Coords pending");
  return `${x}, ${y}`;
}

function formatDistanceBetweenPos(a, b) {
  if (!a || !b) return null;
  const dx = Number(b.x_cm ?? b.xCm) - Number(a.x_cm ?? a.xCm);
  const dy = Number(b.y_cm ?? b.yCm) - Number(a.y_cm ?? a.yCm);
  if (!Number.isFinite(dx) || !Number.isFinite(dy)) return null;
  const meters = Math.hypot(dx, dy) / 100;
  if (meters >= 1000) {
    return `${(meters / 1000).toFixed(1).replace(/\.0$/, "")} km`;
  }
  return `${Math.round(meters)} m`;
}

function formatResourceList(resources, locale) {
  const zh = core.isLocaleZh(locale);
  const entries = resources && typeof resources === "object" && !Array.isArray(resources)
    ? Object.entries(resources).filter(([, count]) => Number(count) > 0)
    : [];
  return entries.map(([kind, count]) => {
    const meta = classifyResourceCategory(kind);
    return {
      kind,
      count,
      category: meta.category,
      glyph: meta.glyph,
      label: zh ? `${RESOURCE_LABELS_ZH[kind] || kind} ×${count}` : formatBilingualResourceToken(kind, count, false, false),
    };
  });
}

function lookupDepotForLocation(locationId) {
  if (!locationId) return null;
  const raw = core.state.snapshot?.player_gameplay?.micro_depot_facilities || [];
  const matched = Array.isArray(raw)
    ? raw.find((d) => String(d?.location_id || d?.locationId || "").trim() === String(locationId))
    : null;
  if (!matched) return null;
  const rem = Number(matched.throughput_remaining_units ?? matched.throughputRemainingUnits);
  const lim = Number(matched.throughput_limit_units_per_epoch ?? matched.throughputLimitUnitsPerEpoch);
  const pct = Number.isFinite(rem) && Number.isFinite(lim) && lim > 0
    ? Math.max(0, Math.min(100, Math.round((rem / lim) * 100)))
    : null;
  const unpaid = (matched.upkeep_paid ?? matched.upkeepPaid) === false;
  const degraded = String(matched.status || "").toLowerCase() === "degraded" || unpaid || (pct !== null && pct < 30);
  const serviceRadiusCm = Number(matched.service_radius_cm ?? matched.serviceRadiusCm) || null;
  return { rem, lim, pct, unpaid, degraded, serviceRadiusCm };
}

export function buildFacilityTacticalModel(moduleEntity, locale, renderState = null) {
  if (!moduleEntity) return null;
  const zh = core.isLocaleZh(locale);
  const pos = moduleEntity.pos || moduleEntity.anchor?.data?.pos || null;
  const coords = formatEntity2dCoords(pos, locale);
  const rawKind = String(moduleEntity.kind || "artifact").trim().toLowerCase();
  const isSmelter = moduleEntity.active_smelter_hearth === true
    || rawKind === "factory"
    || String(moduleEntity.factory_kind || "").toLowerCase().includes("smelter");
  const statusBadge = isSmelter
    ? tr(locale, "🔥 热态冶炼中", "Active Smelter")
    : tr(locale, "● 在线运行", "Online");
  const domainShort = formatHumanizedModuleDomain(moduleEntity.module_id, zh);
  const kindLabel = zh
    ? `${MODULE_KIND_ZH[rawKind] || formatHumanizedModuleDomain(rawKind, true)} · ${domainShort}`
    : `${formatEnglishFacilityKindLabel(rawKind)} · ${domainShort}`;

  const locations = Object.values(core.state.snapshot?.model?.locations || {});
  const explicitLocId = moduleEntity.location_id || moduleEntity.anchor?.data?.location_id || null;
  let associatedLoc = explicitLocId ? locations.find((l) => l?.id === explicitLocId) : null;
  let hubDistance = associatedLoc?.pos && pos ? formatDistanceBetweenPos(pos, associatedLoc.pos) : null;
  if (!associatedLoc && pos && locations.length > 0) {
    let bestCm = Infinity;
    for (const loc of locations) {
      if (!loc?.pos) continue;
      const dx = Number(loc.pos.x_cm) - Number(pos.x_cm);
      const dy = Number(loc.pos.y_cm) - Number(pos.y_cm);
      if (!Number.isFinite(dx) || !Number.isFinite(dy)) continue;
      const dist = Math.hypot(dx, dy);
      if (dist < bestCm) {
        bestCm = dist;
        associatedLoc = loc;
      }
    }
    if (associatedLoc?.pos) {
      hubDistance = formatDistanceBetweenPos(pos, associatedLoc.pos);
    }
  }

  const hubLabel = associatedLoc
    ? pixelWorldReadableLocationLabel(associatedLoc, associatedLoc.id, zh)
    : tr(locale, "未关联站点", "No linked hub");
  const depot = associatedLoc ? lookupDepotForLocation(associatedLoc.id) : null;
  const hubResources = associatedLoc ? formatResourceList(associatedLoc.resources, locale) : [];
  const hubResourceSummary = hubResources.length > 0
    ? hubResources.map((r) => r.label).join(" · ")
    : tr(locale, "暂无站点储备", "No local stockpile");
  const depotSummary = depot && depot.pct !== null
    ? tr(
      locale,
      `${depot.degraded ? "⚠ 微仓限流" : "微仓储运"} ${depot.rem}/${depot.lim} (${depot.pct}%)${depot.unpaid ? " · 欠费" : ""}`,
      `${depot.degraded ? "Degraded" : "Depot"} ${depot.rem}/${depot.lim} (${depot.pct}%)${depot.unpaid ? " · unpaid" : ""}`,
    )
    : tr(locale, "未部署区域微仓", "No micro-depot");

  const visibleAgents = Object.values(core.state.snapshot?.model?.agents || {})
    .filter((a) => a?.id && core.isAgentVisibleToCurrentSession(a.id))
    .sort((a, b) => String(a.id).localeCompare(String(b.id)));
  const nearbyAgents = (associatedLoc
    ? visibleAgents.filter((a) => a.location_id === associatedLoc.id)
    : []
  );
  const dispatchAgents = (nearbyAgents.length > 0 ? nearbyAgents : visibleAgents.slice(0, 2)).map((a) => ({
    id: a.id,
    label: pixelWorldReadableAgentLabel(a, a.id, zh),
  }));

  let nearestVeinSummary = null;
  let nearestVeinShort = null;
  let nearestVeinDist = null;
  const fragments = Array.isArray(renderState?.fragment_terrain) ? renderState.fragment_terrain : [];
  if (pos && fragments.length > 0) {
    let bestFrag = null;
    let bestFragCm = Infinity;
    for (const frag of fragments) {
      if (!frag?.pos) continue;
      const dx = Number(frag.pos.x_cm) - Number(pos.x_cm);
      const dy = Number(frag.pos.y_cm) - Number(pos.y_cm);
      if (!Number.isFinite(dx) || !Number.isFinite(dy)) continue;
      const d = Math.hypot(dx, dy);
      if (d < bestFragCm) {
        bestFragCm = d;
        bestFrag = frag;
      }
    }
    if (bestFrag) {
      const pair = VEIN_COMPOUND_LABELS_ZH[bestFrag.dominant_compound];
      const veinName = pair
        ? (zh ? pair[0] : pair[1])
        : formatHumanizedModuleDomain(bestFrag.dominant_compound || bestFrag.id, zh);
      const dist = formatDistanceBetweenPos(pos, bestFrag.pos);
      nearestVeinShort = veinName;
      nearestVeinDist = dist;
      nearestVeinSummary = dist
        ? tr(locale, `${veinName} · 距此 ${dist}`, `${veinName} · ${dist}`)
        : veinName;
    }
  }

  return {
    label: pixelWorldReadableModuleLabel(moduleEntity, moduleEntity.id, zh),
    coords,
    isSmelter,
    statusBadge,
    domainShort,
    kindLabel,
    hubId: associatedLoc?.id || null,
    hubLabel,
    hubDistance,
    depot,
    depotSummary,
    hubResourceSummary,
    nearestVeinSummary,
    nearestVeinShort,
    nearestVeinDist,
    dispatchAgents,
  };
}

export function FacilityTacticalCard(props) {
  const model = () => buildFacilityTacticalModel(props.module(), props.locale(), props.renderState?.());
  const handleViewMap = () => (typeof props.onViewMap === "function" ? props.onViewMap() : focusViewerPanel("viewer-stage-panel"));
  return (
    <Show when={model()}>
      {(info) => (
        <section
          class="command-location-tactical-card command-facility-tactical-card"
          data-testid="command-facility-tactical-card"
          aria-label={tr(props.locale(), "设施战术态势摘要", "Facility tactical overview")}
        >
          <div class="command-location-tactical-card__header">
            <div class="command-tactical-card__title-group">
              <span class="command-location-tactical-card__eyebrow">
                {tr(props.locale(), "设施战术态势", "Facility Telemetry")}
              </span>
              <span class={`command-tactical-card__status-pill${info().isSmelter ? " command-tactical-card__status-pill--smelter" : ""}`}>
                {info().statusBadge}
              </span>
            </div>
            <div class="command-tactical-card__header-actions">
              <span class="target-card__coords-pill">{info().coords}</span>
              <button
                type="button"
                class="route-handoff-btn command-tactical-card__pan-btn"
                data-testid="command-facility-pan-stage"
                onClick={() => {
                  const mod = props.module?.();
                  const id = mod?.id || mod?.entity_id;
                  if (id) dispatchStagePanToTarget({ kind: "module_visual", id });
                }}
              >
                {tr(props.locale(), "⊕ 视野居中", "⊕ Center")}
              </button>
              <button
                type="button"
                class="route-handoff-btn command-tactical-card__map-btn"
                data-testid="command-facility-view-map"
                onClick={handleViewMap}
              >
                {tr(props.locale(), "查看地图", "View Map")}
              </button>
            </div>
          </div>

          <FacilityConduitMiniDiagram
            locale={props.locale}
            info={info}
            onSelectTarget={(target) => selectTargetWithFallback(target, props.onSelectTarget)}
          />

          <div class="command-location-tactical-card__grid">
            <div class="command-location-tactical-card__cell">
              <span class="metric__label">{tr(props.locale(), "设施类型与模块", "Facility & Module")}</span>
              <strong>{info().label}</strong>
              <em>{info().kindLabel}</em>
              <Show when={info().nearestVeinSummary}>
                <em>{tr(props.locale(), `邻近矿脉: ${info().nearestVeinSummary}`, `Vein: ${info().nearestVeinSummary}`)}</em>
              </Show>
            </div>
            <div class="command-location-tactical-card__cell">
              <span class="metric__label">{tr(props.locale(), "供能关联站点", "Associated Hub")}</span>
              <strong>{info().hubLabel}</strong>
              <div class="command-tactical-card__inline-row">
                <Show when={info().hubDistance}>
                  <em>{tr(props.locale(), `距此 ${info().hubDistance}`, `${info().hubDistance} away`)}</em>
                </Show>
                <Show when={info().hubId}>
                  <button
                    type="button"
                    class="command-tactical-card__link-chip"
                    data-testid="command-facility-jump-location"
                    onClick={() => selectTargetWithFallback({ kind: "location", id: info().hubId }, props.onSelectTarget)}
                  >
                    {tr(props.locale(), "核查站点 →", "Inspect Hub →")}
                  </button>
                </Show>
              </div>
            </div>
            <div class={`command-location-tactical-card__cell command-location-tactical-card__cell--wide${info().depot?.degraded ? " command-location-tactical-card__cell--warn" : ""}`}>
              <span class="metric__label">{tr(props.locale(), "关联微仓与原料储备", "Linked Depot & Feedstock")}</span>
              <strong>{`${info().depotSummary} · ${info().hubResourceSummary}`}</strong>
              <Show when={info().depot?.pct !== null && info().depot?.pct !== undefined}>
                <div class="command-location-tactical-card__bar" aria-hidden="true">
                  <div
                    class={`command-location-tactical-card__bar-fill${info().depot?.degraded ? " command-location-tactical-card__bar-fill--warn" : ""}`}
                    style={{ width: `${info().depot.pct}%` }}
                  />
                </div>
              </Show>
            </div>
          </div>

          <Show when={info().dispatchAgents.length > 0}>
            <div class="command-location-tactical-card__agents">
              <span class="metric__label">
                {tr(props.locale(), "邻近可调度行动体", "Nearby Controllable Agents")}
              </span>
              <div class="command-location-tactical-card__agent-btns">
                <For each={info().dispatchAgents}>
                  {(ag) => (
                    <button
                      type="button"
                      class="route-handoff-btn route-handoff-btn--primary"
                      data-testid={`command-facility-jump-agent-${ag.id}`}
                      onClick={() => selectTargetWithFallback({ kind: "agent", id: ag.id }, props.onSelectTarget)}
                    >
                      {tr(props.locale(), `指挥 ${ag.label} →`, `Command ${ag.label} →`)}
                    </button>
                  )}
                </For>
              </div>
            </div>
          </Show>
        </section>
      )}
    </Show>
  );
}

export function buildAgentTacticalLoadoutModel(agentId, locale) {
  if (!agentId) return null;
  const agent = core.state.snapshot?.model?.agents?.[agentId];
  if (!agent) return null;
  const zh = core.isLocaleZh(locale);
  const coords = formatEntity2dCoords(agent.pos, locale);
  const locId = String(agent.location_id || "").trim() || null;
  const locObj = locId ? core.state.snapshot?.model?.locations?.[locId] : null;
  const locationLabel = locObj
    ? pixelWorldReadableLocationLabel(locObj, locId, zh)
    : (locId || tr(locale, "野外机动中", "In transit"));
  const depot = locId ? lookupDepotForLocation(locId) : null;
  const depotBadge = depot && depot.pct !== null
    ? tr(
      locale,
      `${depot.degraded ? "⚠ 微仓" : "微仓"} ${depot.pct}%`,
      `${depot.degraded ? "! Depot" : "Depot"} ${depot.pct}%`,
    )
    : null;
  const cargoItems = formatResourceList(agent.resources, locale);
  return {
    agentId,
    coords,
    locId,
    locationLabel,
    depotDegraded: Boolean(depot?.degraded),
    depotBadge,
    cargoItems,
  };
}

export function AgentTacticalLoadoutCard(props) {
  const model = () => buildAgentTacticalLoadoutModel(props.agentId(), props.locale());
  return (
    <Show when={model()}>
      {(info) => (
        <section
          class="command-agent-tactical-card"
          data-testid="command-agent-tactical-card"
          aria-label={tr(props.locale(), "行动体实时态势与物资载荷", "Agent live position and cargo loadout")}
        >
          <div class="command-agent-tactical-card__top">
            <div class="command-tactical-card__title-group">
              <span class="command-location-tactical-card__eyebrow">
                {tr(props.locale(), "行动体实时态势", "Live Agent Telemetry")}
              </span>
              <span class="target-card__coords-pill">{info().coords}</span>
            </div>
            <div class="command-tactical-card__header-actions">
              <Show when={info().locId}>
                <button
                  type="button"
                  class="command-tactical-card__link-chip"
                  data-testid="command-agent-jump-location"
                  onClick={() => selectTargetWithFallback({ kind: "location", id: info().locId }, props.onSelectTarget)}
                >
                  {tr(props.locale(), `驻留: ${info().locationLabel} →`, `Hub: ${info().locationLabel} →`)}
                </button>
              </Show>
              <Show when={info().depotBadge}>
                <span class={`command-agent-tactical-card__depot-pill${info().depotDegraded ? " command-agent-tactical-card__depot-pill--warn" : ""}`}>
                  {info().depotBadge}
                </span>
              </Show>
              <button
                type="button"
                class="route-handoff-btn command-tactical-card__pan-btn"
                data-testid="command-agent-pan-stage"
                onClick={() => dispatchStagePanToTarget({ kind: "agent", id: info().agentId })}
              >
                {tr(props.locale(), "⊕ 视野居中", "⊕ Center")}
              </button>
              <Show when={typeof props.onViewMap === "function"}>
                <button
                  type="button"
                  class="route-handoff-btn command-tactical-card__map-btn"
                  data-testid="command-agent-view-map"
                  onClick={() => props.onViewMap()}
                >
                  {tr(props.locale(), "查看地图", "View Map")}
                </button>
              </Show>
            </div>
          </div>

          <RoverCockpitTelemetryStrip
            locale={props.locale}
            agent={() => core.state.snapshot?.model?.agents?.[info().agentId]}
          />

          <div class="command-agent-tactical-card__cargo">
            <span class="metric__label">{tr(props.locale(), "随身载荷", "Cargo")}</span>
            <Show
              when={info().cargoItems.length > 0}
              fallback={<span class="command-agent-tactical-card__cargo-empty">{tr(props.locale(), "暂无随身物资", "Empty loadout")}</span>}
            >
              <div class="command-agent-tactical-card__cargo-pills">
                <For each={info().cargoItems}>
                  {(item) => (
                    <span class={`command-agent-tactical-card__cargo-pill command-agent-tactical-card__cargo-pill--${item.category}`}>
                      <span aria-hidden="true">{`${item.glyph} `}</span>
                      {item.label}
                    </span>
                  )}
                </For>
              </div>
            </Show>
          </div>
        </section>
      )}
    </Show>
  );
}

function resolveNearestHubForModule(mod, locations) {
  const explicitId = mod?.location_id || mod?.anchor?.data?.location_id || null;
  if (explicitId) {
    return locations.find((l) => l?.id === explicitId) || null;
  }
  const modPos = mod?.pos || mod?.anchor?.data?.pos;
  if (!modPos) return null;
  let best = null;
  let bestCm = Infinity;
  for (const loc of locations) {
    if (!loc?.pos) continue;
    const dx = Number(loc.pos.x_cm) - Number(modPos.x_cm);
    const dy = Number(loc.pos.y_cm) - Number(modPos.y_cm);
    if (!Number.isFinite(dx) || !Number.isFinite(dy)) continue;
    const dist = Math.hypot(dx, dy);
    if (dist < bestCm) {
      bestCm = dist;
      best = loc;
    }
  }
  return bestCm <= 3_500_000 ? best : null;
}

export function buildStationTopologyLinks(locationObj, locale) {
  if (!locationObj?.id) return { linkedFacilities: [], neighborHubs: [] };
  const zh = core.isLocaleZh(locale);
  const locations = Object.values(core.state.snapshot?.model?.locations || {});
  const rawModules = core.entityCollections?.().moduleVisualEntities
    || Object.entries(core.state.snapshot?.model?.module_visual_entities || {}).map(([id, m]) => ({
      ...m,
      id: m?.entity_id || m?.id || id,
    }));

  const linkedFacilities = [];
  for (const mod of rawModules) {
    if (!mod?.id) continue;
    const hub = resolveNearestHubForModule(mod, locations);
    if (hub?.id !== locationObj.id) continue;
    const modPos = mod.pos || mod.anchor?.data?.pos;
    const distance = locationObj.pos && modPos ? formatDistanceBetweenPos(locationObj.pos, modPos) : null;
    const isSmelter = mod.active_smelter_hearth === true
      || String(mod.kind || "").toLowerCase() === "factory"
      || String(mod.factory_kind || "").toLowerCase().includes("smelter");
    linkedFacilities.push({
      id: mod.id,
      label: pixelWorldReadableModuleLabel(mod, mod.id, zh),
      isSmelter,
      distance,
      statusTag: isSmelter ? tr(locale, "🔥 热态", "Smelter") : tr(locale, "在线", "Online"),
    });
  }

  const neighborHubs = [];
  for (const other of locations) {
    if (!other?.id || other.id === locationObj.id) continue;
    const dx = Number(other.pos?.x_cm) - Number(locationObj.pos?.x_cm);
    const dy = Number(other.pos?.y_cm) - Number(locationObj.pos?.y_cm);
    const distCm = Number.isFinite(dx) && Number.isFinite(dy) ? Math.hypot(dx, dy) : Infinity;
    const distance = Number.isFinite(distCm) ? formatDistanceBetweenPos(locationObj.pos, other.pos) : null;
    const depot = lookupDepotForLocation(other.id);
    const depotNote = depot && depot.pct !== null
      ? (depot.degraded
        ? tr(locale, `⚠ 微仓 ${depot.pct}%`, `! ${depot.pct}%`)
        : tr(locale, `微仓 ${depot.pct}%`, `${depot.pct}%`))
      : null;
    neighborHubs.push({
      id: other.id,
      label: pixelWorldReadableLocationLabel(other, other.id, zh),
      distCm,
      distance,
      degraded: Boolean(depot?.degraded),
      depotNote,
    });
  }
  neighborHubs.sort((a, b) => a.distCm - b.distCm);

  return {
    linkedFacilities: linkedFacilities.slice(0, 4),
    neighborHubs: neighborHubs.slice(0, 3),
  };
}

export function StationTopologyLinks(props) {
  const topology = () => buildStationTopologyLinks(props.locationObj?.(), props.locale());
  const hasAny = () => topology().linkedFacilities.length > 0 || topology().neighborHubs.length > 0;
  return (
    <Show when={hasAny()}>
      <div class="command-station-topology" data-testid="command-station-topology">
        <StationSchematicMiniDiagram
          locale={props.locale}
          hubName={() => {
            const locObj = props.locationObj?.();
            return pixelWorldReadableLocationLabel(locObj, locObj?.id, core.isLocaleZh(props.locale()));
          }}
          depot={() => lookupDepotForLocation(props.locationObj?.()?.id)}
          facilities={() => topology().linkedFacilities}
          neighbors={() => topology().neighborHubs}
          onSelectTarget={(target) => selectTargetWithFallback(target, props.onSelectTarget)}
        />
        <Show when={topology().linkedFacilities.length > 0}>
          <div class="command-station-topology__row">
            <span class="metric__label">{tr(props.locale(), "供能关联设施", "Linked Facilities")}</span>
            <div class="command-station-topology__chips">
              <For each={topology().linkedFacilities}>
                {(fac) => (
                  <button
                    type="button"
                    class="command-tactical-card__link-chip command-tactical-card__link-chip--facility"
                    data-testid={`command-location-jump-facility-${fac.id}`}
                    onClick={() => selectTargetWithFallback({ kind: "module_visual", id: fac.id }, props.onSelectTarget)}
                  >
                    {`⚙ ${fac.label} (${[fac.statusTag, fac.distance].filter(Boolean).join(" · ")}) →`}
                  </button>
                )}
              </For>
            </div>
          </div>
        </Show>
        <Show when={topology().neighborHubs.length > 0}>
          <div class="command-station-topology__row">
            <span class="metric__label">{tr(props.locale(), "连通邻近站点", "Connected Hubs")}</span>
            <div class="command-station-topology__chips">
              <For each={topology().neighborHubs}>
                {(hub) => (
                  <button
                    type="button"
                    class={`command-tactical-card__link-chip${hub.degraded ? " command-tactical-card__link-chip--warn" : ""}`}
                    data-testid={`command-location-jump-neighbor-${hub.id}`}
                    onClick={() => selectTargetWithFallback({ kind: "location", id: hub.id }, props.onSelectTarget)}
                  >
                    {`${hub.label}${hub.distance ? ` · ${hub.distance}` : ""}${hub.depotNote ? ` · ${hub.depotNote}` : ""} →`}
                  </button>
                )}
              </For>
            </div>
          </div>
        </Show>
      </div>
    </Show>
  );
}

export function FocusLocationTacticalCard(props) {
  const loc = () => props.locationObj?.();
  const locale = () => props.locale();
  const info = () => {
    const locationObj = loc();
    if (!locationObj) return null;
    const zh = core.isLocaleZh(locale());
    const coords = formatEntity2dCoords(locationObj.pos, locale());
    const depot = lookupDepotForLocation(locationObj.id);
    const rawRadiusCm = locationObj.profile?.radius_cm ?? depot?.serviceRadiusCm;
    const radius = core.formatPhysicalDistanceCm?.(rawRadiusCm, locale()) || formatAxisDistanceCm(rawRadiusCm) || "-";
    const resItems = formatResourceList(locationObj.resources, locale());
    const resources = resItems.length > 0
      ? resItems.map((r) => r.label).join(" · ")
      : tr(locale(), "暂无库存", "Empty stockpile");
    const depotSummary = depot && depot.pct !== null
      ? tr(
        locale(),
        `${depot.degraded ? "降级受限" : "运行中"} · 周期吞吐 ${depot.rem}/${depot.lim} (${depot.pct}%)${depot.unpaid ? " · 维护费未付" : ""}`,
        `${depot.degraded ? "Degraded" : "Active"} · ${depot.rem}/${depot.lim} (${depot.pct}%)${depot.unpaid ? " · unpaid" : ""}`,
      )
      : tr(locale(), "未部署区域微仓", "No micro-depot deployed");
    const landmarks = [];
    if (locationObj.active_smelter_hearth) landmarks.push(tr(locale(), "⌂ 热态精炼炉口", "⌂ Active Hearth"));
    if (locationObj.slag_subgrade_backfilled) landmarks.push(tr(locale(), "▦ 炉渣回填路基", "▦ Slag Subgrade"));
    if (locationObj.subsurface_pocket_revealed) landmarks.push(tr(locale(), "⬡ 富矿袋已揭晓", "⬡ Rich Pocket"));
    const landmarkSummary = landmarks.length > 0
      ? landmarks.join(" · ")
      : tr(locale(), "标准工业锚点", "Standard industrial anchor");
    const rawAgents = Object.values(core.state.snapshot?.model?.agents || {});
    const stationedAgents = rawAgents
      .filter((a) => a?.id && a.location_id === locationObj.id && core.isAgentVisibleToCurrentSession(a.id))
      .map((a) => ({ id: a.id, label: pixelWorldReadableAgentLabel(a, a.id, zh) }));
    return {
      coords,
      radius,
      resItems,
      resources,
      depot,
      depotSummary,
      landmarkSummary,
      stationedAgents,
    };
  };
  return (
    <Show when={info()}>
      {(locInfo) => (
        <section
          class="command-location-tactical-card"
          data-testid="focus-location-tactical-card"
          aria-label={tr(locale(), "地点战术态势摘要", "Location tactical overview")}
        >
          <div class="command-location-tactical-card__header">
            <span class="command-location-tactical-card__eyebrow">
              {tr(locale(), "站点战术态势", "Station Telemetry")}
            </span>
            <div class="command-tactical-card__header-actions">
              <span class="target-card__coords-pill">{locInfo().coords}</span>
              <button
                type="button"
                class="route-handoff-btn command-tactical-card__pan-btn"
                data-testid="focus-location-pan-stage"
                onClick={() => {
                  const id = loc()?.id;
                  if (id) dispatchStagePanToTarget({ kind: "location", id });
                }}
              >
                {tr(locale(), "⊕ 视野居中", "⊕ Center")}
              </button>
              <Show when={typeof props.onViewMap === "function"}>
                <button
                  type="button"
                  class="route-handoff-btn command-tactical-card__map-btn"
                  data-testid="focus-location-view-map"
                  onClick={() => props.onViewMap()}
                >
                  {tr(locale(), "查看地图", "View Map")}
                </button>
              </Show>
            </div>
          </div>
          <div class="command-location-tactical-card__grid">
            <div class="command-location-tactical-card__cell">
              <span class="metric__label">{tr(locale(), "覆盖半径", "Service Radius")}</span>
              <strong>{locInfo().radius}</strong>
              <em>{locInfo().landmarkSummary}</em>
            </div>
            <div class={`command-location-tactical-card__cell${locInfo().depot?.degraded ? " command-location-tactical-card__cell--warn" : ""}`}>
              <span class="metric__label">{tr(locale(), "区域微仓负载", "Micro-Depot Load")}</span>
              <strong>{locInfo().depotSummary}</strong>
              <Show when={locInfo().depot?.pct !== null && locInfo().depot?.pct !== undefined}>
                <div class="command-location-tactical-card__bar" aria-hidden="true">
                  <div
                    class={`command-location-tactical-card__bar-fill${locInfo().depot?.degraded ? " command-location-tactical-card__bar-fill--warn" : ""}`}
                    style={{ width: `${locInfo().depot.pct}%` }}
                  />
                </div>
              </Show>
            </div>
            <div class="command-location-tactical-card__cell command-location-tactical-card__cell--wide">
              <span class="metric__label">{tr(locale(), "站点资源储备", "Local Stockpile")}</span>
              <Show when={locInfo().resItems.length > 0} fallback={<strong>{locInfo().resources}</strong>}>
                <div class="command-agent-tactical-card__cargo-pills">
                  <For each={locInfo().resItems}>
                    {(item) => (
                      <span class={`command-agent-tactical-card__cargo-pill command-agent-tactical-card__cargo-pill--${item.category}`}>
                        <span aria-hidden="true">{`${item.glyph} `}</span>
                        {item.label}
                      </span>
                    )}
                  </For>
                </div>
              </Show>
            </div>
          </div>
          <StationTopologyLinks locationObj={loc} locale={locale} onSelectTarget={props.onSelectTarget} />
          <Show when={locInfo().stationedAgents.length > 0}>
            <div class="command-location-tactical-card__agents">
              <span class="metric__label">
                {tr(locale(), `驻留行动体 (${locInfo().stationedAgents.length})`, `Stationed Agents (${locInfo().stationedAgents.length})`)}
              </span>
              <div class="command-location-tactical-card__agent-btns">
                <For each={locInfo().stationedAgents}>
                  {(stationed) => (
                    <button
                      type="button"
                      class="route-handoff-btn route-handoff-btn--primary"
                      data-testid={`focus-location-jump-agent-${stationed.id}`}
                      onClick={() => selectTargetWithFallback({ kind: "agent", id: stationed.id }, props.onSelectTarget)}
                    >
                      {tr(locale(), `指挥 ${stationed.label} →`, `Command ${stationed.label} →`)}
                    </button>
                  )}
                </For>
              </div>
            </div>
          </Show>
        </section>
      )}
    </Show>
  );
}
