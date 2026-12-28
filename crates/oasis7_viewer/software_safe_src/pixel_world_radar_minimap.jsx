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
import { computeRadarViewportFovLabel, computeUnifiedActiveAlertCount, filterNonRedundantVisualHotspots } from "./pixel_world_redundancy_hygiene.js";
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


function clamp(v, min, max) {
  return Math.min(max, Math.max(min, v));
}

const HOVER_RESOURCE_ZH = {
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

function summarizeHoverCargo(resources, isZh) {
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

function findLocationDepot(visualState, loc) {
  if (!loc) return null;
  const depots = visualState?.microDepotFacilities || [];
  return depots.find((d) => {
    const did = d?.location_id || d?.locationId;
    if (did && did === loc.id) return true;
    if (!d?.pos || !loc?.pos) return false;
    return Math.hypot(Number(d.pos.x_cm) - Number(loc.pos.x_cm), Number(d.pos.y_cm) - Number(loc.pos.y_cm)) < 50_000;
  }) || null;
}

function describeDepotChip(depot, locale) {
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

const HOVER_COMPOUND_LABELS = {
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

function formatRouteHoverDistance(fromPos, toPos) {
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

function radarCoord(pos, bounds, w = 200, h = 106) {
  if (!pos || !bounds) return null;
  const bw = Math.max(1, Number(bounds.width_cm ?? bounds.widthCm) || 1);
  const bd = Math.max(1, Number(bounds.depth_cm ?? bounds.depthCm) || 1);
  return {
    x: Number((12 + clamp(Number(pos.x_cm) / bw, 0, 1) * (w - 24)).toFixed(1)),
    y: Number((12 + clamp(Number(pos.y_cm) / bd, 0, 1) * (h - 24)).toFixed(1)),
  };
}

function computeRadarCameraViewport(camera, w = 200, h = 106) {
  if (!camera) return null;
  const zoom = clamp(Number(camera.zoom) || 1, 0.5, 3.5);
  const panX = Number(camera.pan_x_px) || 0;
  const panY = Number(camera.pan_y_px) || 0;
  if (Math.abs(zoom - 1) <= 0.02 && Math.hypot(panX, panY) <= 4) return null;
  const isMacro = zoom < 0.82;
  const isCloseUp = zoom >= 1.55;
  const innerW = w - 24;
  const innerH = h - 24;
  const maxW = zoom < 0.96 ? w - 8 : innerW;
  const maxH = zoom < 0.96 ? h - 8 : innerH;
  const boxW = clamp(innerW / zoom, 22, maxW);
  const boxH = clamp(innerH / zoom, 16, maxH);
  const centerX = 12 + innerW * clamp(0.5 - panX / (1120 * zoom), 0.06, 0.94);
  const centerY = 12 + innerH * clamp(0.5 - panY / (680 * zoom), 0.08, 0.92);
  return {
    x: Number(clamp(centerX - boxW / 2, 4, w - 4 - boxW).toFixed(1)),
    y: Number(clamp(centerY - boxH / 2, 4, h - 4 - boxH).toFixed(1)),
    width: Number(boxW.toFixed(1)),
    height: Number(boxH.toFixed(1)),
    isMacro,
    isCloseUp,
    zoomLabel: `${Math.round(zoom * 100)}%`,
  };
}

function radarHexPoints(cx, cy, r) {
  const pts = [];
  for (let i = 0; i < 6; i += 1) {
    const a = -Math.PI / 2 + (i * Math.PI) / 3;
    pts.push(`${(cx + Math.cos(a) * r).toFixed(1)},${(cy + Math.sin(a) * r).toFixed(1)}`);
  }
  return pts.join(" ");
}

function computeRadarSquadronLayout(agentList, worldBounds, activeAgentId, sel) {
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

export function PixelWorldRadarSvg(props) {
  const rs = () => props.renderState?.() || {};
  const isZh = () => core.isLocaleZh(props.locale());
  const stageInfo = () => resolveWorldDevelopmentStage(rs(), isZh());
  const bounds = () => rs().world_bounds || rs().worldBounds || { width_cm: 10000000, depth_cm: 5000000 };
  const locations = () => rs().locations || [];
  const agents = () => rs().agents || [];
  const links = () => rs().links || [];
  const fragments = () => rs().fragment_terrain || rs().fragmentTerrain || [];
  const modules = () => rs().module_visual_entities || rs().moduleVisualEntities || [];
  const hotspots = () => filterNonRedundantVisualHotspots(rs());
  const depots = () => rs().micro_depot_facilities || rs().microDepotFacilities || [];
  const selection = () => props.selection?.() || rs().selection;
  const depotForLoc = (loc) => {
    if (!loc) return null;
    return depots().find((d) => {
      const did = d?.location_id || d?.locationId;
      if (did && did === loc.id) return true;
      if (!d?.pos || !loc?.pos) return false;
      return Math.hypot(Number(d.pos.x_cm) - Number(loc.pos.x_cm), Number(d.pos.y_cm) - Number(loc.pos.y_cm)) < 50_000;
    }) || null;
  };
  const viewportBox = () => computeRadarCameraViewport(props.cameraState?.());

  const panToWorldPos = (pos) => {
    if (!pos || typeof props.onPanToRatio !== "function") return;
    const bw = Math.max(1, Number(bounds().width_cm ?? bounds().widthCm) || 1);
    const bd = Math.max(1, Number(bounds().depth_cm ?? bounds().depthCm) || 1);
    props.onPanToRatio(clamp(Number(pos.x_cm) / bw, 0, 1), clamp(Number(pos.y_cm) / bd, 0, 1));
  };

  let radarDragging = false;
  const panFromSvgPointer = (event, svg) => {
    if (typeof props.onPanToRatio !== "function" || !svg) return;
    const rect = svg.getBoundingClientRect?.();
    const width = rect?.width > 0 ? rect.width : 200;
    const height = rect?.height > 0 ? rect.height : 106;
    const svgX = ((event.clientX - (rect?.left || 0)) / width) * 200;
    const svgY = ((event.clientY - (rect?.top || 0)) / height) * 106;
    props.onPanToRatio(clamp((svgX - 12) / (200 - 24), 0, 1), clamp((svgY - 12) / (106 - 24), 0, 1));
  };
  const handleBackdropClick = (event) => panFromSvgPointer(event, event.currentTarget);
  const handleRadarWheel = (event) => {
    if (typeof props.onSetZoom !== "function") return;
    event.preventDefault();
    const cur = clamp(Number(props.cameraState?.()?.zoom) || 1, 0.5, 3.5);
    props.onSetZoom(Number(clamp(cur * (event.deltaY < 0 ? 1.15 : 0.87), 0.5, 3.5).toFixed(3)));
  };

  return (
    <svg
      class={`pixel-world-radar-svg${props.onPanToRatio ? " pixel-world-radar-svg--interactive" : ""}`}
      data-testid={props.testId || "focus-minimap-radar"}
      viewBox="0 0 200 106"
      role="img"
      aria-label={tr(props.locale(), "世界战术雷达缩略图（点击任意扇区可快速平移视角）", "World tactical radar overview (click any sector to pan view)")}
      onClick={handleBackdropClick}
      onPointerDown={(e) => { if (!e.target?.closest?.('.pixel-world-radar-svg__node')) { radarDragging = true; e.currentTarget.setPointerCapture?.(e.pointerId); panFromSvgPointer(e, e.currentTarget); } }}
      onPointerMove={(e) => { if (radarDragging) panFromSvgPointer(e, e.currentTarget); }}
      onPointerUp={() => { radarDragging = false; }}
      onPointerCancel={() => { radarDragging = false; }}
      onWheel={handleRadarWheel}
      onMouseLeave={() => { radarDragging = false; props.onHoverNode?.(null); }}
    >
      <rect x="1" y="1" width="198" height="104" rx="6" fill="rgba(5, 13, 20, 0.94)" stroke="rgba(110, 231, 183, 0.32)" stroke-width="1" />
      <path d="M 6 13 L 6 6 L 13 6 M 187 6 L 194 6 L 194 13 M 6 93 L 6 100 L 13 100 M 187 100 L 194 100 L 194 93" fill="none" stroke="rgba(94, 234, 212, 0.36)" stroke-width="1" />
      <circle cx="100" cy="53" r="21" fill="none" stroke="rgba(94, 234, 212, 0.11)" stroke-width="0.8" stroke-dasharray="2 2.5" />
      <circle cx="100" cy="53" r="40" fill="none" stroke="rgba(56, 189, 248, 0.1)" stroke-width="0.8" stroke-dasharray="3 3" />
      <line x1="100" y1="6" x2="100" y2="100" stroke="rgba(99, 179, 255, 0.14)" stroke-dasharray="2 3" />
      <line x1="8" y1="53" x2="192" y2="53" stroke="rgba(99, 179, 255, 0.14)" stroke-dasharray="2 3" />
      <Show when={stageInfo().stage === "pioneer" && locations()[0]?.pos}>
        {(_) => {
          const hubPt = () => radarCoord(locations()[0]?.pos, bounds());
          const bw = () => Math.max(1, Number(bounds().width_cm ?? bounds().widthCm) || 10_000_000);
          const reconR = () => clamp((1_150_000 / bw()) * 176, 16, 42);
          return hubPt() ? (
            <g pointer-events="none" data-testid="radar-pioneer-recon-ring">
              <circle cx={hubPt().x} cy={hubPt().y} r={reconR() * 0.45} fill="none" stroke="rgba(56, 189, 248, 0.2)" stroke-width="0.75" stroke-dasharray="1.5 2.5" />
              <circle cx={hubPt().x} cy={hubPt().y} r={reconR()} fill="rgba(56, 189, 248, 0.04)" stroke="rgba(94, 234, 212, 0.34)" stroke-width="0.9" stroke-dasharray="3 2.5" />
            </g>
          ) : null;
        }}
      </Show>
      <For each={fragments().slice(0, 24)}>
        {(patch) => {
          const pt = radarCoord(patch.pos, bounds());
          const rgb = Array.isArray(patch.color) && patch.color.length >= 3 ? patch.color : [148, 163, 184];
          return pt ? (
            <polygon
              points={`${pt.x},${pt.y - 2.9} ${pt.x + 2.9},${pt.y} ${pt.x},${pt.y + 2.9} ${pt.x - 2.9},${pt.y}`}
              fill={`rgba(${rgb[0]}, ${rgb[1]}, ${rgb[2]}, 0.48)`}
              stroke={`rgba(${Math.min(255, rgb[0] + 55)}, ${Math.min(255, rgb[1] + 55)}, ${Math.min(255, rgb[2] + 55)}, 0.8)`}
              stroke-width="0.65"
            />
          ) : null;
        }}
      </For>
      <For each={links().slice(0, 16)}>
        {(link) => {
          const from = radarCoord(link.from, bounds());
          const to = radarCoord(link.to, bounds());
          const status = String(link.status || "").toLowerCase();
          const srcLoc = locations().find((l) => l.id === link.source_location_id);
          const dstLoc = locations().find((l) => l.id === (link.target_location_id || link.location_id));
          const endpointDeg = isDepotDegraded(depotForLoc(srcLoc)) || isDepotDegraded(depotForLoc(dstLoc));
          const isHazard = status === "blocked" || status === "degraded" || endpointDeg;
          const isArterial = stageInfo().stage !== "metropolis"
            || isHazard
            || (Number(link.emphasis) || 0) >= 0.84
            || (srcLoc?.marker_role === "primary_hub" && dstLoc?.marker_role === "primary_hub");
          const glowStroke = status === "blocked"
            ? "rgba(248, 113, 113, 0.24)"
            : (status === "degraded" || endpointDeg)
              ? "rgba(251, 146, 60, 0.26)"
              : "rgba(56, 189, 248, 0.2)";
          const stroke = status === "blocked"
            ? "rgba(248, 113, 113, 0.9)"
            : (status === "degraded" || endpointDeg)
              ? "rgba(251, 146, 60, 0.92)"
              : isArterial
                ? "rgba(110, 231, 183, 0.82)"
                : "rgba(110, 231, 183, 0.36)";
          return from && to ? (
            <g data-radar-route-tier={isArterial ? "arterial" : "feeder"}>
              <Show when={isArterial}>
                <line x1={from.x} y1={from.y} x2={to.x} y2={to.y} stroke={glowStroke} stroke-width="3.2" />
              </Show>
              <line
                x1={from.x}
                y1={from.y}
                x2={to.x}
                y2={to.y}
                stroke={stroke}
                stroke-width={isHazard ? "1.8" : isArterial ? "1.5" : "0.95"}
                stroke-dasharray={isArterial ? "3 2" : "1.8 2.6"}
              />
            </g>
          ) : null;
        }}
      </For>
      <For each={modules().slice(0, 12)}>
        {(mod) => {
          const pos = mod.pos || mod.anchor?.data?.pos;
          const pt = radarCoord(pos, bounds());
          const isSel = () => pixelWorldSelectionMatches(selection(), "module_visual", mod.id);
          const facRole = classifyFacilityVisualRole(mod);
          const fill = () => (isSel() ? "#fde68a" : facRole === "beacon_relay" ? "#34d399" : facRole === "power_array" ? "#38bdf8" : "#d97706");
          const hoverMeta = () => describeFacilityRoleChip(mod, isZh());
          return pt ? (
            <g
              class="pixel-world-radar-svg__node"
              data-radar-target={`module_visual:${mod.id}`}
              data-radar-facility-role={facRole}
              onMouseOver={() => props.onHoverNode?.({
                badge: hoverMeta().chip,
                label: pixelWorldReadableModuleLabel(mod, mod.id, isZh()),
                tone: hoverMeta().tone,
              })}
              onClick={(e) => {
                e.stopPropagation();
                props.onSelect?.({ kind: "module_visual", id: mod.id });
              }}
              onDblClick={(e) => {
                e.stopPropagation();
                props.onSelect?.({ kind: "module_visual", id: mod.id });
                panToWorldPos(pos);
              }}
            >
              <rect x={pt.x - 3.5} y={pt.y - 3} width="7" height="6" rx="1" fill={fill()} stroke="#fef3c7" stroke-width="0.9" />
              <Show when={isSel()}>
                <circle cx={pt.x} cy={pt.y} r="7.5" fill="none" stroke="#fbbf24" stroke-width="1.3" />
              </Show>
            </g>
          ) : null;
        }}
      </For>
      <For each={locations().slice(0, 16)}>
        {(loc) => {
          const pt = radarCoord(loc.pos, bounds());
          const isSel = () => selection()?.kind === "location" && selection()?.id === loc.id;
          const depotMeta = () => describeDepotChip(depotForLoc(loc), props.locale());
          const isDeg = () => Boolean(depotMeta()?.degraded);
          const subState = () => resolveLocationSubsurfaceState(loc, rs());
          const subBadge = () => describeSubsurfaceHoverBadge(subState(), isZh());
          return pt ? (
            <g
              class="pixel-world-radar-svg__node"
              data-radar-target={`location:${loc.id}`}
              data-radar-degraded={isDeg() ? "true" : undefined}
              data-radar-subsurface={subState().mode !== "none" ? subState().mode : undefined}
              onMouseOver={() => props.onHoverNode?.({
                badge: depotMeta()?.chip
                  ? (subBadge() ? `${depotMeta().chip} · ${subBadge().chip}` : depotMeta().chip)
                  : (subBadge()?.chip || tr(props.locale(), "地点", "Hub")),
                label: pixelWorldReadableLocationLabel(loc, loc.id, isZh()),
                tone: isDeg() ? "warn" : (subBadge()?.tone || "good"),
              })}
              onClick={(e) => {
                e.stopPropagation();
                props.onSelect?.({ kind: "location", id: loc.id });
              }}
              onDblClick={(e) => {
                e.stopPropagation();
                props.onSelect?.({ kind: "location", id: loc.id });
                panToWorldPos(loc.pos);
              }}
            >
              <Show when={subState().mode === "revealed"}>
                <circle cx={pt.x} cy={pt.y} r="8.2" fill="rgba(192, 132, 252, 0.22)" stroke="#c084fc" stroke-width="1.15" />
              </Show>
              <Show when={subState().mode === "masked"}>
                <circle cx={pt.x} cy={pt.y} r="8" fill="rgba(56, 189, 248, 0.14)" stroke="#38bdf8" stroke-width="1.05" stroke-dasharray="2.5 1.8" />
              </Show>
              <Show when={isDeg()}>
                <circle cx={pt.x} cy={pt.y} r="7.2" fill="rgba(251, 146, 60, 0.2)" stroke="rgba(251, 146, 60, 0.7)" stroke-width="0.95" />
              </Show>
              <Show
                when={loc.marker_role === "primary_hub" || locations().length === 1}
                fallback={
                  <rect
                    data-radar-hub-tier="satellite"
                    x={pt.x - 3.1}
                    y={pt.y - 3.1}
                    width="6.2"
                    height="6.2"
                    rx="1.2"
                    fill={isSel() ? "#fbbf24" : (isDeg() ? "#fb923c" : "#34d399")}
                    stroke="#071318"
                    stroke-width="0.95"
                  />
                }
              >
                <polygon
                  data-radar-hub-tier="primary"
                  points={radarHexPoints(pt.x, pt.y, 5.4)}
                  fill={isSel() ? "#fbbf24" : (isDeg() ? "#fb923c" : "#10b981")}
                  stroke="#ecfdf5"
                  stroke-width="1.05"
                />
                <circle cx={pt.x} cy={pt.y} r="1.45" fill="#fef3c7" />
              </Show>
              <Show when={isSel()}>
                <circle cx={pt.x} cy={pt.y} r="8.4" fill="none" stroke="#fde68a" stroke-width="1.3" />
              </Show>
            </g>
          ) : null;
        }}
      </For>
      <For each={hotspots().slice(0, 10)}>
        {(hs) => {
          const pt = radarCoord(hs.pos, bounds());
          const isBlocker = hs.kind === "blocker";
          return pt ? (
            <g
              class="pixel-world-radar-svg__node"
              data-radar-hotspot={hs.id}
              onMouseOver={() => props.onHoverNode?.({
                badge: pixelWorldHotspotKindLabel(props.locale(), hs.kind),
                label: hs.label || hs.id,
                tone: isBlocker ? "danger" : "warn",
              })}
              onClick={(e) => {
                e.stopPropagation();
                panToWorldPos(hs.pos);
              }}
            >
              <Show when={isBlocker}>
                <circle cx={pt.x} cy={pt.y} r="10.5" fill="rgba(239, 68, 68, 0.15)" stroke="rgba(248, 113, 113, 0.36)" stroke-width="0.8" stroke-dasharray="2 2" />
              </Show>
              <circle cx={pt.x} cy={pt.y} r="6.2" fill="rgba(0,0,0,0.01)" stroke={isBlocker ? "rgba(248, 113, 113, 0.58)" : "rgba(251, 191, 36, 0.52)"} stroke-width="0.95" />
              <polygon
                points={`${pt.x},${pt.y - 3.8} ${pt.x + 3.8},${pt.y} ${pt.x},${pt.y + 3.8} ${pt.x - 3.8},${pt.y}`}
                fill={isBlocker ? "#ef4444" : "#f59e0b"}
                stroke="#fffbeb"
                stroke-width="0.75"
              />
            </g>
          ) : null;
        }}
      </For>
      <For each={(() => resolveEffectiveSpatialCrises(rs()).slice(0, 10))()}>
        {(crisis) => {
          const pt = radarCoord(crisis.pos, bounds());
          const meta = () => describeSpatialCrisisSummary(crisis, isZh());
          return pt ? (
            <g
              class="pixel-world-radar-svg__node"
              data-radar-target={`spatial_crisis:${crisis.id}`}
              onMouseOver={() => props.onHoverNode?.({ badge: meta().chip, label: meta().name, tone: meta().tone })}
              onClick={(e) => { e.stopPropagation(); props.onSelect?.({ kind: "spatial_crisis", id: crisis.id }); }}
              onDblClick={(e) => { e.stopPropagation(); props.onSelect?.({ kind: "spatial_crisis", id: crisis.id }); panToWorldPos(crisis.pos); }}
            >
              <circle cx={pt.x} cy={pt.y} r="8.5" fill={meta().isForecast ? "rgba(245, 158, 11, 0.16)" : "rgba(239, 68, 68, 0.18)"} stroke={meta().isForecast ? "#fbbf24" : "#f87171"} stroke-width="0.95" stroke-dasharray="2.5 1.8" />
              <rect x={pt.x - 2.6} y={pt.y - 2.6} width="5.2" height="5.2" fill={meta().isForecast ? "#f59e0b" : "#ef4444"} stroke="#fffbeb" stroke-width="0.7" />
            </g>
          ) : null;
        }}
      </For>
      <For each={(() => resolveEffectiveSiteBeacons(rs()).slice(0, 14))()}>
        {(bcn) => {
          const pt = radarCoord(bcn.pos, bounds());
          const sum = () => describeSiteBeaconSummary(bcn, isZh());
          return pt ? (
            <g
              class="pixel-world-radar-svg__node"
              data-radar-target={`site_beacon:${bcn.id}`}
              onMouseOver={() => props.onHoverNode?.({ badge: sum().chip, label: (bcn.label && bcn.label !== bcn.material_kind) ? bcn.label : bcn.id, tone: sum().tone })}
              onClick={(e) => { e.stopPropagation(); props.onSelect?.({ kind: "site_beacon", id: bcn.id }); }}
              onDblClick={(e) => { e.stopPropagation(); props.onSelect?.({ kind: "site_beacon", id: bcn.id }); panToWorldPos(bcn.pos); }}
            >
              <polygon
                points={`${pt.x},${pt.y - 4.2} ${pt.x + 4.2},${pt.y} ${pt.x},${pt.y + 4.2} ${pt.x - 4.2},${pt.y}`}
                fill={sum().isBuy ? "#10b981" : "#f59e0b"}
                stroke="#ecfdf5"
                stroke-width="0.8"
              />
            </g>
          ) : null;
        }}
      </For>
      <For each={agents().slice(0, 20)}>
        {(agent) => {
          const sqMap = () => computeRadarSquadronLayout(
            agents(),
            bounds(),
            rs().commercial_surface?.active_agent_id,
            selection(),
          );
          const sq = () => sqMap().get(agent.id);
          const pt = () => sq() || radarCoord(agent.pos, bounds());
          const isSel = () => selection()?.kind === "agent" && selection()?.id === agent.id;
          const isWingman = () => Boolean(sq()?.isWingman) && !isSel();
          const wingCount = () => Number(sq()?.wingmanCount) || 0;
          return pt() ? (
            <g
              class="pixel-world-radar-svg__node"
              data-radar-target={`agent:${agent.id}`}
              data-radar-squadron-size={wingCount() > 0 ? String(1 + wingCount()) : undefined}
              onMouseOver={() => props.onHoverNode?.({
                badge: wingCount() > 0
                  ? tr(props.locale(), `编队 ×${1 + wingCount()}`, `Fleet ×${1 + wingCount()}`)
                  : tr(props.locale(), "行动体", "Agent"),
                label: pixelWorldReadableAgentLabel(agent, agent.id, isZh()),
                tone: "accent",
              })}
              onClick={(e) => {
                e.stopPropagation();
                props.onSelect?.({ kind: "agent", id: agent.id });
              }}
              onDblClick={(e) => {
                e.stopPropagation();
                props.onSelect?.({ kind: "agent", id: agent.id });
                panToWorldPos(agent.pos);
              }}
            >
              <Show when={wingCount() > 0}>
                <circle
                  cx={pt().x}
                  cy={pt().y}
                  r="6.8"
                  fill="rgba(56, 189, 248, 0.1)"
                  stroke="rgba(56, 189, 248, 0.72)"
                  stroke-width="0.95"
                  stroke-dasharray="2.8 1.6"
                />
              </Show>
              <circle
                cx={pt().x}
                cy={pt().y}
                r={isSel() ? "4" : isWingman() ? "1.95" : "3.1"}
                fill={isSel() ? "#f59e0b" : isWingman() ? "#38bdf8" : "#60a5fa"}
                stroke="#fffbeb"
                stroke-width={isWingman() ? "0.65" : "0.9"}
              />
              <Show when={isSel()}>
                <circle cx={pt().x} cy={pt().y} r="8.5" fill="none" stroke="#fbbf24" stroke-width="1.4" stroke-dasharray="3 2" />
              </Show>
            </g>
          ) : null;
        }}
      </For>
      <Show when={viewportBox()}>
        {(box) => {
          const stroke = () => (box().isCloseUp ? "#fbbf24" : box().isMacro ? "#a78bfa" : "#38bdf8");
          const x0 = () => box().x;
          const y0 = () => box().y;
          const x1 = () => box().x + box().width;
          const y1 = () => box().y + box().height;
          return (
            <g pointer-events="none">
              <rect
                data-testid="radar-camera-viewport"
                x={x0()}
                y={y0()}
                width={box().width}
                height={box().height}
                rx="2"
                fill={box().isCloseUp ? "rgba(251, 191, 36, 0.09)" : "rgba(56, 189, 248, 0.08)"}
                stroke={stroke()}
                stroke-width="1.15"
                stroke-dasharray="3 2"
              />
              <path
                d={`M ${x0()} ${y0() + 5} L ${x0()} ${y0()} L ${x0() + 5} ${y0()} M ${x1() - 5} ${y0()} L ${x1()} ${y0()} L ${x1()} ${y0() + 5} M ${x0()} ${y1() - 5} L ${x0()} ${y1()} L ${x0() + 5} ${y1()} M ${x1() - 5} ${y1()} L ${x1()} ${y1()} L ${x1()} ${y1() - 5}`}
                fill="none"
                stroke={stroke()}
                stroke-width="1.7"
              />
              <path
                data-testid="radar-viewport-crosshair"
                d={`M ${(x0() + x1()) / 2 - 2.6} ${(y0() + y1()) / 2} L ${(x0() + x1()) / 2 + 2.6} ${(y0() + y1()) / 2} M ${(x0() + x1()) / 2} ${(y0() + y1()) / 2 - 2.6} L ${(x0() + x1()) / 2} ${(y0() + y1()) / 2 + 2.6}`}
                fill="none"
                stroke={stroke()}
                stroke-width="0.95"
                opacity="0.78"
              />
              <rect x="136" y="5" width="58" height="13" rx="3" fill="rgba(5, 13, 20, 0.92)" stroke={stroke()} stroke-width="0.8" />
              <text x="165" y="14" text-anchor="middle" fill="#f8fafc" font-size="7.1" font-weight="700" data-testid="radar-viewport-fov-label">
                {computeRadarViewportFovLabel(props.cameraState?.(), bounds(), isZh())}
              </text>
            </g>
          );
        }}
      </Show>
    </svg>
  );
}

export function PixelWorldTacticalRadar(props) {
  const [collapsed, setCollapsed] = createSignal(false);
  const [radarHover, setRadarHover] = createSignal(null);
  const rs = () => props.renderState?.();
  createEffect(() => {
    core.state.revision;
    const gp = core.state.snapshot?.player_gameplay;
    const sub = resolveSubsurfaceDiscoverySummary(gp, props.locale?.() || "en");
    syncSubsurfaceStrataOverlay({ reveals: sub.items, maskedSiteIds: sub.maskedSiteIds });
    const rec = gp?.agent_service_record;
    syncGameplayBeaconsCrisesCallsign({
      siteBeacons: gp?.readable_site_beacons || [],
      spatialCrises: gp?.visible_spatial_crises || [],
      ownerAgentId: rec?.agent_id || core.state.auth?.boundAgentId || "",
      ownerCustomCallsign: rec?.visible_custom_callsign || "",
    });
  });
  const hasEntities = () => Boolean((rs()?.locations?.length || 0) + (rs()?.agents?.length || 0) > 0);
  const alertCount = () => computeUnifiedActiveAlertCount(rs());
  return (
    <Show when={rs() && hasEntities()}>
      <aside
        class={`pixel-world-tactical-radar${collapsed() ? " pixel-world-tactical-radar--collapsed" : ""}`}
        data-testid="pixel-world-tactical-radar"
        aria-label={tr(props.locale(), "战术小地图雷达", "Tactical radar minimap")}
      >
        <div class="pixel-world-tactical-radar__head">
          <span class="pixel-world-tactical-radar__title">{tr(props.locale(), "战术雷达", "Tactical Radar")}</span>
          <Show when={!collapsed() && alertCount() > 0}>
            <span class="pixel-world-tactical-radar__alert-pill" data-testid="tactical-radar-hotspot-count">
              {tr(props.locale(), `${alertCount()} 热点`, `${alertCount()} alerts`)}
            </span>
          </Show>
          <button
            type="button"
            class="pixel-world-tactical-radar__toggle"
            data-testid="pixel-world-tactical-radar-toggle"
            aria-expanded={collapsed() ? "false" : "true"}
            onClick={() => setCollapsed(!collapsed())}
          >
            {collapsed() ? tr(props.locale(), "展开", "Show") : tr(props.locale(), "收起", "Hide")}
          </button>
        </div>
        <Show when={!collapsed()}>
          <PixelWorldRadarSvg
            locale={props.locale}
            renderState={props.renderState}
            selection={props.selection}
            cameraState={props.cameraState}
            onPanToRatio={props.onPanToRatio}
            onSetZoom={props.onSetZoom}
            onSelect={props.onSelect}
            onHoverNode={setRadarHover}
            testId="tactical-radar-svg"
          />
          <Show when={radarHover()}>
            {(info) => (
              <div
                class={`pixel-world-tactical-radar__hover pixel-world-tactical-radar__hover--${info().tone || "accent"}`}
                data-testid="tactical-radar-hover-readout"
              >
                <span class="pixel-world-tactical-radar__hover-badge">{info().badge}</span>
                <strong>{info().label}</strong>
              </div>
            )}
          </Show>
          <PixelWorldRadarVitalStrip locale={props.locale} renderState={props.renderState} />
          <div class="pixel-world-tactical-radar__meta">
            {(() => {
              const st = () => resolveWorldDevelopmentStage(rs(), core.isLocaleZh(props.locale()));
              return (
                <span
                  class={`pixel-world-stage-badge pixel-world-stage-badge--${st().stage}`}
                  data-testid="pixel-world-stage-badge"
                  data-world-stage={st().stage}
                >
                  {st().label}
                </span>
              );
            })()}
            <span class="sr-only">{tr(props.locale(), `${rs().locations?.length || 0} 地点`, `${rs().locations?.length || 0} locs`)}</span>
            <span class={Boolean(props.focusMode?.() ?? isCinematicFocusModeActive(rs())) ? undefined : "sr-only"}>{tr(props.locale(), `${rs().agents?.length || 0} 行动体`, `${rs().agents?.length || 0} agents`)}</span>
            <span class="sr-only">{tr(props.locale(), `${rs().links?.length || 0} 路线`, `${rs().links?.length || 0} routes`)}</span>
            <span>{tr(props.locale(), `${rs().fragment_terrain?.length || 0} 矿脉`, `${rs().fragment_terrain?.length || 0} ores`)}</span>
          </div>
        </Show>
      </aside>
    </Show>
  );
}

export function PixelWorldFocusRail(props) {
  const surface = () => props.renderState().commercial_surface;
  const selected = () => props.renderState().selection;
  const activeAgent = () => surface()?.active_agent_id || props.renderState().agents[0]?.id || null;
  const activeAgentEntity = () => props.renderState().agents.find((agent) => agent.id === activeAgent());
  const activeAgentName = () => pixelWorldReadableAgentLabel(activeAgentEntity(), activeAgent(), core.isLocaleZh(props.locale()));
  const selectedName = () => pixelWorldSelectedEntityLabel(props.renderState(), selected(), core.isLocaleZh(props.locale()));
  const routeCount = () => props.renderState().links.length;
  const hasFocusItems = () => Boolean(activeAgent() || selected() || routeCount() > 0);
  return (
    <Show when={surface() && hasFocusItems()}>
      <div class="pixel-world-focus-rail" data-focus-rail="true">
        <div class="pixel-world-focus-rail__label">{tr(props.locale(), "焦点", "Focus")}</div>
        <Show when={surface()?.blocker?.label}>
          <div class="pixel-world-focus-rail__item pixel-world-focus-rail__item--blocker" data-focus-priority="blocker">
            <span>{tr(props.locale(), "阻塞", "Blocker")}</span>
            <strong>{surface()?.blocker?.label}</strong>
          </div>
        </Show>
        <Show when={activeAgent()}>
          <div class="pixel-world-focus-rail__item">
            <span>{tr(props.locale(), "行动体", "Agent")}</span>
            <strong>{activeAgentName()}</strong>
          </div>
        </Show>
        <Show when={selected()}>
          <div class={`pixel-world-focus-rail__item${selected()?.kind === "agent" && selected()?.id === activeAgent() ? " sr-only" : ""}`}>
            <span>{tr(props.locale(), "选中", "Selected")}</span>
            <strong>{selectedName()}</strong>
          </div>
        </Show>
        <Show when={routeCount() > 0}>
          <div class="pixel-world-focus-rail__item">
            <span>{tr(props.locale(), "路线", "Routes")}</span>
            <strong>{routeCount()}</strong>
          </div>
        </Show>
      </div>
    </Show>
  );
}

export function PixelWorldFocusMinimapCard(props) {
  const surface = () => props.renderState().commercial_surface;
  const selected = () => props.renderState().selection;
  const isZh = () => core.isLocaleZh(props.locale());
  const activeAgent = () => surface()?.active_agent_id || props.renderState().agents[0]?.id || null;
  const activeAgentEntity = () => props.renderState().agents.find((agent) => agent.id === activeAgent());
  const activeAgentName = () => pixelWorldReadableAgentLabel(activeAgentEntity(), activeAgent(), isZh());
  const selectedName = () => pixelWorldSelectedEntityLabel(props.renderState(), selected(), isZh());
  const primaryLocation = () => props.renderState().locations[0] || null;
  return (
    <Show when={surface()}>
      <div class="pixel-world-focus-minimap" data-focus-minimap="true">
        <div class="pixel-world-focus-minimap__label">{tr(props.locale(), "任务地图", "Mission Map")}</div>
        <Show when={primaryLocation()}>
          <span class="sr-only">{`${tr(props.locale(), "参照", "Reference")}: ${primaryLocation().label || primaryLocation().id}`}</span>
        </Show>
        <div class="pixel-world-focus-minimap__grid" />
        <div class="pixel-world-focus-minimap__radar-wrap">
          <PixelWorldRadarSvg
            locale={props.locale}
            renderState={props.renderState}
            selection={selected}
            cameraState={props.cameraState}
            onPanToRatio={props.onPanToRatio}
            onSelect={props.onSelect}
            testId="focus-minimap-radar"
          />
        </div>
        <div class="pixel-world-focus-minimap__route" data-routes={props.renderState().links.length} />
        <div class="pixel-world-focus-minimap__node pixel-world-focus-minimap__node--target sr-only">
          <span>{tr(props.locale(), "目标", "Target")}</span>
          <strong>{surface().next_action.label}</strong>
        </div>
        <div class="pixel-world-focus-minimap__node pixel-world-focus-minimap__node--agent sr-only">
          <span>{tr(props.locale(), "行动体", "Agent")}</span>
          <strong>{activeAgent() ? activeAgentName() : tr(props.locale(), "待分配", "Unassigned")}</strong>
        </div>
        <Show when={selected()}>
          <div class={`pixel-world-focus-minimap__node pixel-world-focus-minimap__node--selected${selected()?.kind === "agent" && selected()?.id === activeAgent() ? " sr-only" : ""}`} data-selected="true">
            <span>{tr(props.locale(), "选中", "Selected")}</span>
            <strong>{selectedName()}</strong>
          </div>
        </Show>
        <div class="pixel-world-focus-minimap__meta" aria-label={tr(props.locale(), "世界摘要", "World summary")}>
          <span>{isZh() ? `行动体 ${props.renderState().agents.length}` : `agents=${props.renderState().agents.length}`}</span>
          <span>{isZh() ? `地点 ${props.renderState().locations.length}` : `targets=${props.renderState().locations.length}`}</span>
          <span>{isZh() ? `路线 ${props.renderState().links.length}` : `routes=${props.renderState().links.length}`}</span>
          <span>{isZh() ? `矿脉 ${props.renderState().fragment_terrain.length}` : `fragments=${props.renderState().fragment_terrain.length}`}</span>
        </div>
      </div>
    </Show>
  );
}

export function PixelWorldZoomTierControls(props) {
  const [localDensity, setLocalDensity] = createSignal("auto");
  const densityMode = () => normalizeDensityMode(props.densityMode?.() ?? localDensity());
  const isZh = () => core.isLocaleZh(props.locale?.());
  const profile = () => resolveSemanticZoomProfile(props.cameraState?.());
  const badge = () => describeZoomTierBadge(props.cameraState?.(), isZh());
  const stageInfo = () => props.renderState?.() ? resolveWorldDevelopmentStage(props.renderState(), isZh()) : null;
  const densityBadge = () => describeDensityModeBadge(densityMode(), isZh(), stageInfo());
  const handleCycleDensity = () => {
    const next = cycleDensityMode(densityMode());
    setLocalDensity(next);
    props.onChangeDensityMode?.(next);
    if (typeof window !== "undefined") {
      window.dispatchEvent(new CustomEvent("oasis7:pixel-world-density-mode", { detail: { mode: next } }));
    }
  };
  return (
    <Show when={typeof props.onSetZoom === "function"}>
      <span
        class={`pixel-world-zoom-tier-badge pixel-world-zoom-tier-badge--${badge().tier}`}
        data-testid="pixel-world-zoom-tier-badge"
        data-zoom-tier={badge().tier}
      >
        {badge().label}
      </span>
      <button
        type="button"
        class={`pixel-world-zoom-preset-btn${profile().isMacro ? " pixel-world-zoom-preset-btn--active" : ""}`}
        data-testid="pixel-world-zoom-preset-macro"
        title={isZh() ? "切换至广角全域战略视角 (52%)" : "Switch to Wide Macro overview (52%)"}
        onClick={() => props.onSetZoom(0.52)}
      >
        0.5×
      </button>
      <button
        type="button"
        class={`pixel-world-zoom-preset-btn${profile().tier === "closeup" ? " pixel-world-zoom-preset-btn--active" : ""}`}
        data-testid="pixel-world-zoom-preset-closeup"
        title={isZh() ? "切换至近距详查视角 (200%)" : "Switch to Close-Up inspection (200%)"}
        onClick={() => props.onSetZoom(2)}
      >
        2×
      </button>
      <button
        type="button"
        class={`pixel-world-zoom-preset-btn${profile().isBlueprint ? " pixel-world-zoom-preset-btn--active" : ""}`}
        data-testid="pixel-world-zoom-preset-blueprint"
        title={isZh() ? "切换至深距工业蓝图视角 (280%)" : "Switch to Deep Blueprint view (280%)"}
        onClick={() => props.onSetZoom(2.8)}
      >
        3×
      </button>
      <Show when={typeof props.onFitWorld === "function"}>
        <button
          type="button"
          class="pixel-world-zoom-preset-btn pixel-world-zoom-preset-btn--fit"
          data-testid="pixel-world-zoom-fit-all"
          aria-keyshortcuts="f F"
          title={isZh() ? "自动缩放适配全部场上目标 (F)" : "Auto-fit all world entities into view (F)"}
          onClick={() => props.onFitWorld()}
        >
          {isZh() ? "全景" : "Fit"}
        </button>
      </Show>
      <button
        type="button"
        class={`pixel-world-zoom-preset-btn pixel-world-zoom-preset-btn--density pixel-world-zoom-preset-btn--density-${densityBadge().mode}`}
        data-testid="pixel-world-density-cycle"
        data-density-mode={densityBadge().mode}
        title={densityBadge().title}
        onClick={handleCycleDensity}
      >
        {densityBadge().label}
      </button>
      <Show when={props.focusMode?.()}>
        <span class="pixel-world-director-sep" aria-hidden="true" />
        <Show when={typeof props.onDirectorShot === "function"}>
          <button
            type="button"
            class="pixel-world-zoom-preset-btn pixel-world-director-btn"
            data-testid="cinematic-director-shot-hero"
            title={isZh() ? "导演镜头：聚焦主角行动体 (1.72×)" : "Director Shot: Focus Hero Rover (1.72×)"}
            onClick={() => props.onDirectorShot("hero")}
          >
            {isZh() ? "★ 主角" : "★ Hero"}
          </button>
          <button
            type="button"
            class="pixel-world-zoom-preset-btn pixel-world-director-btn pixel-world-director-btn--crisis"
            data-testid="cinematic-director-shot-crisis"
            title={isZh() ? "导演镜头：切入关键危机或前沿目标 (1.48×)" : "Director Shot: Cut to Crisis / Frontier Goal (1.48×)"}
            onClick={() => props.onDirectorShot("crisis")}
          >
            {(() => {
              const rsVal = props.renderState?.() || {};
              const hasCrisis = resolveEffectiveSpatialCrises(rsVal).length > 0
                || (rsVal.visual_hotspots || []).some((h) => h?.kind === "blocker")
                || (rsVal.micro_depot_facilities || []).some((d) => isDepotDegraded(d));
              return hasCrisis
                ? (isZh() ? "⚡ 危机" : "⚡ Crisis")
                : (isZh() ? "◎ 勘探" : "◎ Frontier");
            })()}
          </button>
        </Show>
        <Show when={typeof props.onTogglePureTheater === "function"}>
          <button
            id="viewer-focus-maximize"
            type="button"
            class={`pixel-world-zoom-preset-btn pixel-world-director-btn${props.maximized?.() ? " pixel-world-director-btn--pure-active" : ""}`}
            data-testid="cinematic-director-pure-toggle"
            aria-pressed={props.maximized?.() ? "true" : "false"}
            title={isZh() ? "切换纯净剧场画幅（收起侧栏与雷达）" : "Toggle Pure Theater Frame (hide radar & side chrome)"}
            onClick={() => props.onTogglePureTheater()}
          >
            {props.maximized?.()
              ? (isZh() ? "✦ 退出纯净" : "✦ Exit Pure")
              : (isZh() ? "✦ 纯净" : "✦ Pure")}
          </button>
        </Show>
      </Show>
    </Show>
  );
}
