import { tr } from "./viewer_i18n.js";
import { cycleDensityMode, describeDensityModeBadge, normalizeDensityMode } from "./pixel_world_info_density.js";
import { resolveWorldDevelopmentStage } from "./pixel_world_stage_density.js";
import { describeZoomTierBadge, resolveSemanticZoomProfile } from "./pixel_world_zoom_lod.js";
import { createEffect, createSignal, For, Show } from "solid-js";
import { PixelWorldRadarVitalStrip } from "./pixel_world_objective_vitals.jsx";
import * as core from "./legacy_core.js";
import {
  isPixelWorldFacilityKind,
  pixelWorldReadableAgentLabel,
  pixelWorldReadableLocationLabel,
  pixelWorldReadableModuleLabel,
  pixelWorldSelectedEntityLabel,
  pixelWorldSelectionMatches,
} from "./pixel_world_identity.js";
import { pixelWorldHotspotKindLabel } from "./pixel_world_hotspot.jsx";
import { classifyFacilityVisualRole, describeFacilityRoleChip } from "./pixel_world_facility_hazards.js";
import { isDepotDegraded } from "./pixel_world_tactical_units.js";
import { isCinematicFocusModeActive } from "./pixel_world_cinematic_director.js";
import { computeRadarCameraViewport, computeRadarViewportFovLabel, computeUnifiedActiveAlertCount, filterNonRedundantVisualHotspots } from "./pixel_world_redundancy_hygiene.js";
import { resolveSubsurfaceDiscoverySummary } from "./outcome_dispatch_model.js";
import {
  describeSubsurfaceHoverBadge,
  resolveLocationSubsurfaceState,
  syncSubsurfaceStrataOverlay,
} from "./pixel_world_subsurface_strata.js";
import {
  describeSiteBeaconSummary,
  describeSpatialCrisisSummary,
  resolveEffectiveSiteBeacons,
  resolveEffectiveSpatialCrises,
  resolveOwnerRoverCallsign,
  syncGameplayBeaconsCrisesCallsign,
} from "./pixel_world_beacons_crises.js";
import { formatCallsignDisplay, formatEnglishMaterialLabel } from "./pixel_world_bilingual_labels.js";


export function clamp(v, min, max) {
  return Math.min(max, Math.max(min, v));
}

export const HOVER_RESOURCE_ZH = {
  electricity: "电力",
  iron_ingot: "精炼铁锭",
  refined_iron: "精炼铁锭",
  iron_ore: "铁矿石",
  water_ice: "水冰",
  rare_earth_oxide: "稀土矿",
  alloy_plate: "合金板",
  repair_kit: "维修组件",
  carbon_fuel: "碳燃料",
  hardware_part: "五金构件",
  sulfide_ore: "硫化物",
};

export function summarizeHoverCargo(resources, isZh) {
  if (!resources || typeof resources !== "object") return "";
  const entries = Object.entries(resources)
    .filter(([, amt]) => Number(amt) > 0)
    .slice(0, 2);
  if (entries.length === 0) return "";
  return entries
    .map(([kind, amt]) => {
      const label = isZh ? (HOVER_RESOURCE_ZH[kind] || kind) : formatEnglishMaterialLabel(kind);
      return `${label} ×${Number(amt)}`;
    })
    .join(" · ");
}

export function findLocationDepot(visualState, loc) {
  if (!loc) return null;
  const depots = visualState?.microDepotFacilities || [];
  return depots.find((d) => {
    const did = d?.location_id || d?.locationId;
    if (did && did === loc.id) return true;
    if (!d?.pos || !loc?.pos) return false;
    return Math.hypot(Number(d.pos.x_cm) - Number(loc.pos.x_cm), Number(d.pos.y_cm) - Number(loc.pos.y_cm)) < 50_000;
  }) || null;
}

export function describeDepotChip(depot, locale) {
  if (!depot) return null;
  const rem = Number(depot.throughput_remaining_units ?? depot.throughputRemainingUnits);
  const lim = Number(depot.throughput_limit_units_per_epoch ?? depot.throughputLimitUnitsPerEpoch);
  const pct = Number.isFinite(rem) && Number.isFinite(lim) && lim > 0
    ? clamp(Math.round((rem / lim) * 100), 0, 100)
    : null;
  const unpaid = (depot.upkeep_paid ?? depot.upkeepPaid) === false;
  const degraded = String(depot.status || "").toLowerCase() === "degraded" || unpaid || (pct !== null && pct < 30);
  if (pct === null && !degraded) return null;
  const pctText = pct !== null ? ` ${pct}%` : "";
  return {
    chip: tr(
      locale,
      `${degraded ? "⚠ 微仓" : "微仓"}${pctText}${unpaid ? "·欠费" : ""}`,
      `${degraded ? "! Depot" : "Depot"}${pctText}${unpaid ? "·unpaid" : ""}`,
    ),
    tone: degraded ? "warn" : "good",
    degraded,
  };
}

export function formatWorldAxisDistance(cmValue) {
  const num = Number(cmValue);
  if (!Number.isFinite(num)) return null;
  const meters = num / 100;
  if (Math.abs(meters) >= 1000) {
    return `${(meters / 1000).toFixed(1).replace(/\.0$/, "")} km`;
  }
  return `${Math.round(meters)} m`;
}

export function formatPixelWorldEntitySpatialTag(visualState, targetRef, isZh = false) {
  if (!visualState || !targetRef?.kind || !targetRef?.id) return "";
  const locations = visualState.locations || [];
  if (targetRef.kind === "agent") {
    const agent = (visualState.agents || []).find((a) => a.id === targetRef.id);
    if (!agent) return "";
    const loc = agent.location_id ? locations.find((l) => l.id === agent.location_id) : null;
    const locName = loc ? pixelWorldReadableLocationLabel(loc, loc.id, isZh) : "";
    const xDist = formatWorldAxisDistance(agent.pos?.x_cm);
    const yDist = formatWorldAxisDistance(agent.pos?.y_cm);
    const coords = xDist && yDist ? `${xDist}, ${yDist}` : "";
    return [locName, coords].filter(Boolean).join(" · ");
  }
  if (targetRef.kind === "location") {
    const loc = locations.find((l) => l.id === targetRef.id);
    const xDist = formatWorldAxisDistance(loc?.pos?.x_cm);
    const yDist = formatWorldAxisDistance(loc?.pos?.y_cm);
    return xDist && yDist ? `${xDist}, ${yDist}` : "";
  }
  if (isPixelWorldFacilityKind(targetRef.kind)) {
    const modules = visualState.moduleVisualEntities || visualState.module_visual_entities || [];
    const mod = modules.find((m) => (m?.id || m?.entity_id) === targetRef.id);
    const pos = mod?.pos || mod?.anchor?.data?.pos;
    const xDist = formatWorldAxisDistance(pos?.x_cm);
    const yDist = formatWorldAxisDistance(pos?.y_cm);
    return xDist && yDist ? `${xDist}, ${yDist}` : "";
  }
  if (targetRef.kind === "industry_aggregate") {
    const agg = (visualState.industryAggregates || visualState.industry_aggregates || []).find((a) => (a?.id || a?.aggregate_id) === targetRef.id);
    const countCopy = agg?.member_count ? (isZh ? `${agg.member_count} 对象` : `${agg.member_count} objects`) : "";
    const xDist = formatWorldAxisDistance(agg?.pos?.x_cm), yDist = formatWorldAxisDistance(agg?.pos?.y_cm);
    return [countCopy, xDist && yDist ? `${xDist}, ${yDist}` : ""].filter(Boolean).join(" · ");
  }
  if (targetRef.kind === "world_event") {
    const ev = (visualState.worldEvents || visualState.world_events || []).find((e) => (e?.id || e?.event_id) === targetRef.id);
    const xDist = formatWorldAxisDistance(ev?.pos?.x_cm), yDist = formatWorldAxisDistance(ev?.pos?.y_cm);
    return xDist && yDist ? `${xDist}, ${yDist}` : "";
  }
  if (targetRef.kind === "site_beacon") {
    const pool = [...(visualState.siteBeacons || []), ...resolveEffectiveSiteBeacons(visualState)];
    const bcn = pool.find((b) => (b?.id || b?.beacon_id) === targetRef.id);
    if (!bcn) return "";
    const summary = describeSiteBeaconSummary(bcn, isZh);
    const xDist = formatWorldAxisDistance(bcn.pos?.x_cm);
    const yDist = formatWorldAxisDistance(bcn.pos?.y_cm);
    const coords = xDist && yDist ? `${xDist}, ${yDist}` : "";
    return [summary.chip, coords].filter(Boolean).join(" · ");
  }
  if (targetRef.kind === "spatial_crisis") {
    const pool = [...(visualState.spatialCrises || []), ...resolveEffectiveSpatialCrises(visualState)];
    const crisis = pool.find((c) => (c?.id || c?.crisis_id) === targetRef.id);
    if (!crisis) return "";
    const meta = describeSpatialCrisisSummary(crisis, isZh);
    const xDist = formatWorldAxisDistance(crisis.pos?.x_cm);
    const yDist = formatWorldAxisDistance(crisis.pos?.y_cm);
    const coords = xDist && yDist ? `${xDist}, ${yDist}` : "";
    return [meta.chip, coords].filter(Boolean).join(" · ");
  }
  if (targetRef.kind === "hotspot") {
    const hs = (visualState.visualHotspots || []).find((h) => h.id === targetRef.id);
    if (!hs) return "";
    const xDist = formatWorldAxisDistance(hs.pos?.x_cm);
    const yDist = formatWorldAxisDistance(hs.pos?.y_cm);
    return xDist && yDist ? `${xDist}, ${yDist}` : "";
  }
  return "";
}

export const HOVER_COMPOUND_LABELS = {
  silicate_matrix: ["硅酸盐矿床", "Silicate Deposit"],
  iron_nickel_alloy: ["铁镍合金矿", "Fe-Ni Alloy Vein"],
  water_ice: ["水冰富集带", "Water Ice Deposit"],
  hydrated_mineral: ["含水矿物带", "Hydrated Mineral"],
  carbonaceous_organic: ["碳质有机矿", "Carbonaceous Vein"],
  sulfide_ore: ["硫化物富矿", "Sulfide Ore Vein"],
  rare_earth_oxide: ["稀土氧化物矿", "Rare Earth Vein"],
  uranium_bearing_ore: ["含铀矿脉", "Uranium-Bearing Ore"],
  thorium_bearing_ore: ["含钍矿脉", "Thorium-Bearing Ore"],
};

export function formatRouteHoverDistance(fromPos, toPos) {
  if (!fromPos || !toPos) return "";
  const dx = Number(toPos.x_cm ?? toPos.xCm) - Number(fromPos.x_cm ?? fromPos.xCm);
  const dy = Number(toPos.y_cm ?? toPos.yCm) - Number(fromPos.y_cm ?? fromPos.yCm);
  if (!Number.isFinite(dx) || !Number.isFinite(dy)) return "";
  return formatWorldAxisDistance(Math.hypot(dx, dy)) || "";
}

export function formatPixelWorldHoverLabel(visualState, hoverRef, locale) {
  if (!visualState || !hoverRef?.kind || !hoverRef?.id) return null;
  const isZh = core.isLocaleZh(locale);
  let name = "";
  let kindBadge = "";
  let statusChip = null;
  let statusTone = null;
  let extraSpatial = "";

  if (hoverRef.kind === "agent") {
    const agent = (visualState.agents || []).find((a) => a.id === hoverRef.id);
    const callsign = resolveOwnerRoverCallsign(hoverRef.id);
    const baseName = pixelWorldReadableAgentLabel(agent, hoverRef.id, isZh);
    name = callsign ? `${baseName} · ${formatCallsignDisplay(callsign, isZh)}` : baseName;
    kindBadge = tr(locale, "行动体", "Agent");
    const loc = agent?.location_id ? (visualState.locations || []).find((l) => l.id === agent.location_id) : null;
    const depotMeta = describeDepotChip(findLocationDepot(visualState, loc), locale);
    const isActiveCmd = Boolean(agent?.id && agent.id === visualState?.commercialSurface?.active_agent_id);
    if (depotMeta?.degraded) {
      statusChip = tr(locale, "⚠ 驻留降级微仓", "! Degraded Hub");
      statusTone = "warn";
    } else if (isActiveCmd) {
      statusChip = tr(locale, "★ 当前调度", "★ Active");
      statusTone = "good";
    }
    extraSpatial = summarizeHoverCargo(agent?.resources, isZh);
  } else if (hoverRef.kind === "location") {
    const loc = (visualState.locations || []).find((l) => l.id === hoverRef.id);
    name = pixelWorldReadableLocationLabel(loc, hoverRef.id, isZh);
    kindBadge = tr(locale, "地点", "Location");
    const stationedCount = (visualState.agents || []).filter((a) => a.location_id === hoverRef.id).length;
    const stationedCopy = stationedCount > 0 ? tr(locale, ` · 驻留 ${stationedCount}`, ` · ${stationedCount} stationed`) : "";
    const depotMeta = describeDepotChip(findLocationDepot(visualState, loc), locale);
    const subBadge = describeSubsurfaceHoverBadge(resolveLocationSubsurfaceState(loc, visualState), isZh);
    if (depotMeta) {
      statusChip = `${depotMeta.chip}${subBadge ? ` · ${subBadge.chip}` : ""}${stationedCopy}`;
      statusTone = depotMeta.tone;
    } else if (subBadge) {
      statusChip = `${subBadge.chip}${stationedCopy}`;
      statusTone = subBadge.tone;
    }
  } else if (hoverRef.kind === "industry_aggregate") {
    const agg = (visualState.industryAggregates || visualState.industry_aggregates || []).find((a) => (a?.id || a?.aggregate_id) === hoverRef.id);
    name = String(agg?.label || "").trim() || hoverRef.id;
    kindBadge = tr(locale, "工业区", "Industry Zone");
  } else if (hoverRef.kind === "world_event") {
    const ev = (visualState.worldEvents || visualState.world_events || []).find((e) => (e?.id || e?.event_id) === hoverRef.id);
    name = String(ev?.label || "").trim() || hoverRef.id;
    kindBadge = tr(locale, "空间事件", "Spatial Event");
    if (ev?.historical) { statusChip = tr(locale, "历史锚点", "Historical"); statusTone = "accent"; }
  } else if (isPixelWorldFacilityKind(hoverRef.kind)) {
    const mod = (visualState.moduleVisualEntities || visualState.module_visual_entities || []).find((m) => (m?.id || m?.entity_id) === hoverRef.id);
    name = pixelWorldReadableModuleLabel(mod, hoverRef.id, isZh);
    kindBadge = tr(locale, "设施", "Facility");
    if (mod) {
      const roleChip = describeFacilityRoleChip(mod, isZh);
      statusChip = roleChip.chip;
      statusTone = roleChip.tone;
    }
    const modPos = mod?.pos || mod?.anchor?.data?.pos;
    const hub = (mod?.location_id && (visualState.locations || []).find((l) => l.id === mod.location_id))
      || (modPos
        ? (visualState.locations || []).reduce((best, loc) => {
          if (!loc?.pos) return best;
          const d = Math.hypot(Number(loc.pos.x_cm) - Number(modPos.x_cm), Number(loc.pos.y_cm) - Number(modPos.y_cm));
          return !best || d < best.d ? { loc, d } : best;
        }, null)?.loc
        : null);
    if (hub) {
      extraSpatial = tr(
        locale,
        `供能: ${pixelWorldReadableLocationLabel(hub, hub.id, isZh)}`,
        `Hub: ${pixelWorldReadableLocationLabel(hub, hub.id, isZh)}`,
      );
    }
  } else if (hoverRef.kind === "site_beacon") {
    const bcn = resolveEffectiveSiteBeacons(visualState).find((b) => b.id === hoverRef.id);
    if (!bcn) return null;
    const sum = describeSiteBeaconSummary(bcn, isZh);
    const hostId = bcn.location_id || bcn.site_id;
    const host = hostId ? (visualState.locations || []).find((l) => l.id === hostId) : null;
    const hostLabel = host ? pixelWorldReadableLocationLabel(host, host.id, isZh) : "";
    name = (bcn.label && bcn.label !== bcn.material_kind) ? bcn.label : (hostLabel || hoverRef.id);
    kindBadge = tr(locale, "信标挂单", "Trade Beacon");
    statusChip = sum.chip;
    statusTone = sum.tone;
    extraSpatial = sum.detail;
  } else if (hoverRef.kind === "spatial_crisis") {
    const crisis = resolveEffectiveSpatialCrises(visualState).find((c) => c.id === hoverRef.id);
    if (!crisis) return null;
    const meta = describeSpatialCrisisSummary(crisis, isZh);
    name = meta.name;
    kindBadge = tr(locale, "空间危机", "Spatial Crisis");
    statusChip = meta.chip;
    statusTone = meta.tone;
    extraSpatial = meta.detail;
  } else if (hoverRef.kind === "hotspot") {
    const hs = (visualState.visualHotspots || []).find((h) => h.id === hoverRef.id);
    name = hs?.label || hoverRef.id;
    kindBadge = pixelWorldHotspotKindLabel(locale, hs?.kind);
  } else if (hoverRef.kind === "wayfinder") {
    const inner = hoverRef.targetRef
      ? formatPixelWorldHoverLabel(visualState, hoverRef.targetRef, locale)
      : null;
    return {
      kindBadge: tr(locale, "屏外导航", "Wayfinder"),
      name: inner?.name || String(hoverRef.id || ""),
      spatial: tr(locale, "点击立即居中并锁定该屏外目标", "Click to center camera on target"),
    };
  } else if (hoverRef.kind === "fragment") {
    const frag = (visualState.fragmentTerrain || []).find((f) => f.id === hoverRef.id);
    if (!frag) return null;
    const pair = HOVER_COMPOUND_LABELS[frag.dominant_compound];
    name = pair ? (isZh ? pair[0] : pair[1]) : (frag.dominant_compound || hoverRef.id);
    kindBadge = tr(locale, "矿脉", "Mineral Vein");
    const hub = frag.location_id ? (visualState.locations || []).find((l) => l.id === frag.location_id) : null;
    const hubLabel = hub ? pixelWorldReadableLocationLabel(hub, hub.id, isZh) : "";
    const footprint = formatWorldAxisDistance(frag.footprint_cm);
    const footprintCopy = footprint ? tr(locale, `矿带 ${footprint}`, `Span ${footprint}`) : "";
    const xDist = formatWorldAxisDistance(frag.pos?.x_cm);
    const yDist = formatWorldAxisDistance(frag.pos?.y_cm);
    const coords = xDist && yDist ? `${xDist}, ${yDist}` : "";
    const spatial = [hubLabel, footprintCopy, coords].filter(Boolean).join(" · ");
    return { kindBadge, name, spatial };
  } else if (hoverRef.kind === "route") {
    const link = (visualState.links || []).find((l) => l.id === hoverRef.id);
    if (!link) return null;
    const locs = visualState.locations || [];
    const fromId = link.source_location_id || link.from_location_id || link.location_id || "";
    const toId = link.target_location_id || link.to_location_id || "";
    const fromLoc = fromId ? locs.find((l) => l.id === fromId) : null;
    const toLoc = toId ? locs.find((l) => l.id === toId) : null;
    const fromLabel = fromId ? pixelWorldReadableLocationLabel(fromLoc, fromId, isZh) : tr(locale, "起点", "Origin");
    const toLabel = toId ? pixelWorldReadableLocationLabel(toLoc, toId, isZh) : tr(locale, "终点", "Target");
    name = `${fromLabel} → ${toLabel}`;
    kindBadge = tr(locale, "补给走廊", "Corridor");
    const statusRaw = String(link.status || "active").toLowerCase();
    const fromDepot = describeDepotChip(findLocationDepot(visualState, fromLoc), locale);
    const toDepot = describeDepotChip(findLocationDepot(visualState, toLoc), locale);
    const endpointDegraded = Boolean(fromDepot?.degraded || toDepot?.degraded);
    const isDegraded = statusRaw === "degraded" || (statusRaw !== "blocked" && endpointDegraded);
    const statusCopy = statusRaw === "blocked"
      ? tr(locale, "✕ 航线阻塞", "! Blocked")
      : isDegraded
        ? tr(locale, "⚠ 降级限流", "! Degraded")
        : tr(locale, "● 正常输运", "Active");
    const dist = formatRouteHoverDistance(link.from, link.to);
    const spatial = [statusCopy, dist].filter(Boolean).join(" · ");
    return { kindBadge, name, spatial };
  } else {
    return null;
  }

  const baseSpatial = formatPixelWorldEntitySpatialTag(visualState, hoverRef, isZh);
  const spatial = [extraSpatial, baseSpatial].filter(Boolean).join(" · ");
  const out = { kindBadge, name, spatial };
  if (statusChip) {
    out.statusChip = statusChip;
    out.statusTone = statusTone || "accent";
  }
  return out;
}

export function radarCoord(pos, bounds, w = 200, h = 106) {
  if (!pos || !bounds) return null;
  const bw = Math.max(1, Number(bounds.width_cm ?? bounds.widthCm) || 1);
  const bd = Math.max(1, Number(bounds.depth_cm ?? bounds.depthCm) || 1);
  return {
    x: Number((12 + clamp(Number(pos.x_cm) / bw, 0, 1) * (w - 24)).toFixed(1)),
    y: Number((12 + clamp(Number(pos.y_cm) / bd, 0, 1) * (h - 24)).toFixed(1)),
  };
}

export function radarHexPoints(cx, cy, r) {
  const pts = [];
  for (let i = 0; i < 6; i += 1) {
    const a = -Math.PI / 2 + (i * Math.PI) / 3;
    pts.push(`${(cx + Math.cos(a) * r).toFixed(1)},${(cy + Math.sin(a) * r).toFixed(1)}`);
  }
  return pts.join(" ");
}

export function computeRadarSquadronLayout(agentList, worldBounds, activeAgentId, sel) {
  const items = (agentList || []).slice(0, 20).map((ag, idx) => ({
    ag,
    idx,
    pt: radarCoord(ag?.pos, worldBounds),
  }));
  const map = new Map();
  const used = new Set();
  const score = (it) => {
    if (sel?.kind === "agent" && sel?.id === it.ag?.id) return 1000 - it.idx;
    if (activeAgentId && activeAgentId === it.ag?.id) return 600 - it.idx;
    return 100 - it.idx;
  };
  const sorted = [...items].sort((a, b) => score(b) - score(a));
  for (const lead of sorted) {
    if (!lead.pt || used.has(lead.ag.id)) continue;
    used.add(lead.ag.id);
    const wingmen = [];
    for (const cand of sorted) {
      if (!cand.pt || used.has(cand.ag.id)) continue;
      if (sel?.kind === "agent" && sel?.id === cand.ag.id) continue;
      const sameHub = Boolean(lead.ag.location_id && cand.ag.location_id && lead.ag.location_id === cand.ag.location_id);
      const d = Math.hypot(cand.pt.x - lead.pt.x, cand.pt.y - lead.pt.y);
      if (d <= (sameHub ? 11.5 : 7.5)) {
        used.add(cand.ag.id);
        wingmen.push(cand);
      }
    }
    map.set(lead.ag.id, {
      x: lead.pt.x,
      y: lead.pt.y,
      isWingman: false,
      wingmanCount: wingmen.length,
    });
    wingmen.forEach((w, wIdx) => {
      const d = Math.hypot(w.pt.x - lead.pt.x, w.pt.y - lead.pt.y);
      const angle = d >= 3.2
        ? Math.atan2(w.pt.y - lead.pt.y, w.pt.x - lead.pt.x)
        : (-Math.PI * 0.35 + (wIdx * Math.PI * 2) / Math.max(2, wingmen.length));
      const rOrbit = Math.max(4.8, Math.min(6.4, d));
      map.set(w.ag.id, {
        x: clamp(lead.pt.x + Math.cos(angle) * rOrbit, 8, 192),
        y: clamp(lead.pt.y + Math.sin(angle) * rOrbit, 8, 98),
        isWingman: true,
        wingmanCount: 0,
      });
    });
  }
  return map;
}
