// Pure JS Round 34 De-Redundancy & Anti-Staleness Hygiene Engine:
// 1. Authoritative vs Legacy Hotspot Deduplication (`filterNonRedundantVisualHotspots`):
//    Suppresses legacy Phase-1 `visual_hotspots` whenever an active authoritative
//    `spatial_crisis` or `site_beacon` already occupies the same world vicinity
//    or hub anchor, while keeping standalone `visual_hotspots` 100% intact.
// 2. Unified Active Anomaly Counter (`computeUnifiedActiveAlertCount`):
//    Counts live spatial crises, non-redundant blocker hotspots, and distinct
//    degraded depots without inflating benign goal markers or terminal history.
// 3. Tactical Radar Field-of-View Telemetry (`computeRadarViewportFovLabel`):
//    Replaces duplicate zoom-% echoes in the radar viewport box with physical
//    world horizontal span (`视域 71 km` / `FOV 71 km`).
// 4. Non-Redundant Cinema Slate Narrative Telemetry (`formatNonRedundantCinemaSlateLabel`):
//    Replaces duplicate stage/zoom text under the Vernier Scale HUD with live
//    protagonist-to-target narrative shot direction.
// 5. Orphaned Selection Staleness Detection (`isSelectionStaleAgainstWorld`):
//    Detects selections whose underlying beacon, crisis, module, agent, or hub
//    has expired, resolved, or vanished from the live world state.

import {
  describeSpatialCrisisSummary,
  isTerminalSiteBeacon,
  isTerminalSpatialCrisis,
  resolveEffectiveSiteBeacons,
  resolveEffectiveSpatialCrises,
} from "./pixel_world_beacons_crises.js";
import {
  pixelWorldReadableAgentLabel,
  pixelWorldReadableLocationLabel,
  pixelWorldReadableModuleLabel,
} from "./pixel_world_identity.js";
import { isDepotDegraded } from "./pixel_world_tactical_units.js";

export { isTerminalSiteBeacon, isTerminalSpatialCrisis };

const SLATE_COMPOUND_LABELS = {
  silicate_matrix: ["硅酸盐矿脉", "Silicate Vein"],
  iron_nickel_alloy: ["铁镍合金矿", "Fe-Ni Vein"],
  water_ice: ["水冰富矿", "Water Ice Vein"],
  hydrated_mineral: ["含水矿物带", "Hydrated Vein"],
  carbonaceous_organic: ["碳质有机矿", "Carbon Vein"],
  sulfide_ore: ["硫化物富矿", "Sulfide Vein"],
  rare_earth_oxide: ["稀土富矿", "Rare-Earth Vein"],
  uranium_bearing_ore: ["含铀矿脉", "Uranium Vein"],
  thorium_bearing_ore: ["含钍矿脉", "Thorium Vein"],
};

function clamp(v, lo, hi) {
  return Math.max(lo, Math.min(hi, v));
}

function worldDistanceCm(posA, posB) {
  if (!posA || !posB) return Number.POSITIVE_INFINITY;
  const ax = Number(posA.x_cm ?? posA.xCm);
  const ay = Number(posA.y_cm ?? posA.yCm);
  const bx = Number(posB.x_cm ?? posB.xCm);
  const by = Number(posB.y_cm ?? posB.yCm);
  if (!Number.isFinite(ax) || !Number.isFinite(ay) || !Number.isFinite(bx) || !Number.isFinite(by)) {
    return Number.POSITIVE_INFINITY;
  }
  return Math.hypot(ax - bx, ay - by);
}

function clipText(text, maxChars = 22) {
  const clean = String(text || "").trim();
  if (clean.length <= maxChars) return clean;
  return `${clean.slice(0, Math.max(4, maxChars - 1)).trimEnd()}…`;
}

export function filterNonRedundantVisualHotspots(renderState, dedupRadiusCm = 520_000) {
  const rawHotspots = Array.isArray(renderState?.visual_hotspots)
    ? renderState.visual_hotspots
    : (Array.isArray(renderState?.visualHotspots) ? renderState.visualHotspots : []);
  if (rawHotspots.length === 0) return [];

  const activeCrises = resolveEffectiveSpatialCrises(renderState);
  const activeBeacons = resolveEffectiveSiteBeacons(renderState);
  if (activeCrises.length === 0 && activeBeacons.length === 0) {
    return rawHotspots;
  }

  return rawHotspots.filter((hs) => {
    if (!hs || typeof hs !== "object") return false;
    const isBlocker = String(hs.kind || "").trim().toLowerCase() === "blocker";
    const hsLocId = String(hs.location_id || hs.locationId || "").trim();
    const hsPos = hs.pos || hs.position || null;

    if (isBlocker) {
      const shadowedByCrisis = activeCrises.some((crisis) => {
        const crisisLocId = String(crisis?.location_id || crisis?.locationId || "").trim();
        if (hsLocId && crisisLocId && hsLocId === crisisLocId) return true;
        return worldDistanceCm(hsPos, crisis?.pos) <= dedupRadiusCm;
      });
      return !shadowedByCrisis;
    }

    const shadowedByBeacon = activeBeacons.some((beacon) => {
      const bcnLocId = String(beacon?.location_id || beacon?.site_id || beacon?.locationId || "").trim();
      if (hsLocId && bcnLocId && hsLocId === bcnLocId) return true;
      return worldDistanceCm(hsPos, beacon?.pos) <= dedupRadiusCm;
    });
    if (shadowedByBeacon) return false;

    const shadowedByCrisis = activeCrises.some((crisis) => worldDistanceCm(hsPos, crisis?.pos) <= dedupRadiusCm * 0.75);
    return !shadowedByCrisis;
  });
}

export function computeUnifiedActiveAlertCount(renderState) {
  if (!renderState || typeof renderState !== "object") return 0;
  const activeCrises = resolveEffectiveSpatialCrises(renderState);
  const nonRedundantHotspots = filterNonRedundantVisualHotspots(renderState);
  const blockerHotspots = nonRedundantHotspots.filter(
    (hs) => String(hs?.kind || "").trim().toLowerCase() === "blocker",
  );

  const coveredLocIds = new Set();
  for (const crisis of activeCrises) {
    const lid = String(crisis?.location_id || crisis?.locationId || "").trim();
    if (lid) coveredLocIds.add(lid);
  }
  for (const hs of blockerHotspots) {
    const lid = String(hs?.location_id || hs?.locationId || "").trim();
    if (lid) coveredLocIds.add(lid);
  }

  const depots = Array.isArray(renderState.micro_depot_facilities)
    ? renderState.micro_depot_facilities
    : (Array.isArray(renderState.microDepotFacilities) ? renderState.microDepotFacilities : []);
  let distinctDegradedDepots = 0;
  for (const depot of depots) {
    if (!isDepotDegraded(depot)) continue;
    const lid = String(depot?.location_id || depot?.locationId || "").trim();
    if (lid && coveredLocIds.has(lid)) continue;
    const nearCoveredCrisis = activeCrises.some((c) => worldDistanceCm(depot?.pos, c?.pos) <= 560_000);
    if (nearCoveredCrisis) continue;
    if (lid) coveredLocIds.add(lid);
    distinctDegradedDepots += 1;
  }

  const authoritativeAlerts = activeCrises.length + blockerHotspots.length + distinctDegradedDepots;
  if (authoritativeAlerts > 0) return authoritativeAlerts;

  // Legacy compatibility: when no spatial crises or degraded depots exist, preserve
  // standalone non-redundant hotspot count for Phase-1 single-hotspot radar fixtures.
  return nonRedundantHotspots.length;
}

export function computeRadarCameraViewport(camera, w = 200, h = 106, maxZoom = 3.5) {
  if (!camera) return null;
  const cap = Number.isFinite(Number(maxZoom)) && Number(maxZoom) > 3.5 ? Number(maxZoom) : 3.5;
  const zoom = clamp(Number(camera.zoom) || 1, 0.5, cap);
  const panX = Number(camera.pan_x_px) || 0;
  const panY = Number(camera.pan_y_px) || 0;
  if (Math.abs(zoom - 1) <= 0.02 && Math.hypot(panX, panY) <= 4) return null;
  const isMacro = zoom < 0.82;
  const isCloseUp = zoom >= 1.55;
  const innerW = w - 24;
  const innerH = h - 24;
  const maxW = zoom < 0.96 ? w - 8 : innerW;
  const maxH = zoom < 0.96 ? h - 8 : innerH;
  const boxW = clamp(innerW / zoom, zoom > 4 ? 10 : 22, maxW);
  const boxH = clamp(innerH / zoom, zoom > 4 ? 8 : 16, maxH);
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

export function computeRadarViewportFovLabel(cameraState, worldBounds, isZh = false, maxZoom = 3.5) {
  const cap = Number.isFinite(Number(maxZoom)) && Number(maxZoom) > 3.5 ? Number(maxZoom) : 3.5;
  const zoom = clamp(Number(cameraState?.zoom) || 1, 0.5, cap);
  const widthCm = Math.max(
    100_000,
    Number(worldBounds?.width_cm ?? worldBounds?.widthCm) || 10_000_000,
  );
  const spanMeters = (widthCm / 100) / zoom;
  if (spanMeters >= 1000) {
    const km = spanMeters / 1000;
    const formatted = km >= 12 ? `${Math.round(km)} km` : `${km.toFixed(1).replace(/\.0$/, "")} km`;
    return isZh ? `视域 ${formatted}` : `FOV ${formatted}`;
  }
  return isZh ? `视域 ${Math.round(spanMeters)} m` : `FOV ${Math.round(spanMeters)} m`;
}

function resolveReadableDramaTargetName(renderState, target, isZh) {
  if (!target?.kind) return "";
  if (target.kind === "spatial_crisis") {
    const crisis = resolveEffectiveSpatialCrises(renderState).find((c) => c.id === target.id);
    if (crisis) return describeSpatialCrisisSummary(crisis, isZh).name;
  }
  if (target.kind === "location") {
    const loc = (renderState?.locations || []).find((l) => l?.id === target.id);
    return pixelWorldReadableLocationLabel(loc, target.id, isZh);
  }
  if (target.kind === "hotspot") {
    const hs = (renderState?.visual_hotspots || []).find((h) => h?.id === target.id);
    return String(hs?.label || target.id || "").trim();
  }
  if (target.kind === "fragment") {
    const frag = (renderState?.fragment_terrain || []).find((f) => f?.id === target.id);
    const pair = SLATE_COMPOUND_LABELS[frag?.dominant_compound];
    if (pair) return isZh ? pair[0] : pair[1];
    return isZh ? "前沿富矿带" : "Frontier Ore Vein";
  }
  if (target.kind === "depot") {
    return isZh ? "受限微仓扇区" : "Throttled Depot";
  }
  return "";
}

export function formatNonRedundantCinemaSlateLabel(
  renderState,
  pureTheater = false,
  isZh = false,
  hero = null,
  dramaTarget = null,
) {
  const prefix = pureTheater
    ? (isZh ? "● 纯净剧场" : "● PURE THEATER")
    : (isZh ? "● 电影画幅" : "● CINEMA SCOPE");

  let heroLabel = "";
  if (hero?.kind === "agent") {
    heroLabel = pixelWorldReadableAgentLabel(hero.entity, hero.id, isZh);
  } else if (hero?.kind === "location") {
    heroLabel = pixelWorldReadableLocationLabel(hero.entity, hero.id, isZh);
  }

  const targetLabel = resolveReadableDramaTargetName(renderState, dramaTarget, isZh);
  if (heroLabel && targetLabel && heroLabel !== targetLabel) {
    return `${prefix} · ${clipText(heroLabel, isZh ? 11 : 18)} → ${clipText(targetLabel, isZh ? 12 : 22)}`;
  }
  if (heroLabel) {
    return isZh
      ? `${prefix} · 主角锁定 ${clipText(heroLabel, 14)}`
      : `${prefix} · Tracking ${clipText(heroLabel, 22)}`;
  }
  return isZh ? `${prefix} · 叙事跟拍就绪` : `${prefix} · Director Tracking`;
}

export function isSelectionStaleAgainstWorld(selection, renderState) {
  if (!selection?.kind || !selection?.id || !renderState || typeof renderState !== "object") {
    return false;
  }
  const locations = renderState.locations || [];
  const agents = renderState.agents || [];
  const modules = renderState.module_visual_entities || renderState.moduleVisualEntities || [];
  const worldPopulated = (locations.length + agents.length + modules.length) > 0;
  if (!worldPopulated) return false;

  const kind = String(selection.kind).trim().toLowerCase();
  const id = String(selection.id).trim();
  if (kind === "site_beacon") {
    return !resolveEffectiveSiteBeacons(renderState).some((b) => b.id === id);
  }
  if (kind === "spatial_crisis") {
    return !resolveEffectiveSpatialCrises(renderState).some((c) => c.id === id);
  }
  if (kind === "module_visual" || kind === "factory") {
    return !modules.some((m) => (m?.id || m?.entity_id) === id);
  }
  if (kind === "agent") {
    return !agents.some((a) => a?.id === id);
  }
  if (kind === "location") {
    return !locations.some((l) => l?.id === id);
  }
  return false;
}
