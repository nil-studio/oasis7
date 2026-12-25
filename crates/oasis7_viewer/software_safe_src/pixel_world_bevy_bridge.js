import { toCanvasPoint } from "./pixel_world_hotspot_projection.js";
import { drawCrisisHazardZones } from "./pixel_world_facility_hazards.js";
import { drawIndustrialExtractionAndPowerFlows } from "./pixel_world_industrial_telemetry.js";
import { computeAnchoredZoomCamera, drawCloseUpSubGridAndInspectionPlates, isCanvasEntityWithinVisibleStage, resolveSemanticZoomProfile, resolveSmartDoubleClickZoom, resolveVisibleStageCenter, seedDomHudPillObstacles } from "./pixel_world_zoom_lod.js";
import { drawSubsurfaceStrataOverlay } from "./pixel_world_subsurface_strata.js";
import { collectBeaconAndCrisisHitRegions, drawSiteExchangeBeacons, drawSpatialCrisisOverlays, resolveBeaconOrCrisisWorldPos } from "./pixel_world_beacons_crises.js";
import { drawSelectedBeaconFulfillmentRing, drawStormExposureTethers, drawSupplyConvoyPackets } from "./pixel_world_convoy_exposure.js";
import { resolveDeconflictedPillSlot, truncateCanvasPillText } from "./pixel_world_bilingual_labels.js";
import { drawBeveledTelemetryPill, drawDualRailCorridorGuide, drawPlanetaryAtmosphereAndContours, drawSegmentedDepotCapacityRing, drawSelectedEntityFocalReticle, seedSpriteBodyObstacles } from "./pixel_world_atmosphere_telemetry.js";
import { computeAutoFitWorldCamera, computeWorldProjectedRadiusPx, drawBlueprintTetherRangeCallouts, drawDepotRangeGraduations, drawMacroPlanetarySectorFrame, drawWorldLockedCartographicGrid, resolveDepotPerimeterGaugeAnchor } from "./pixel_world_zoom_cartography.js";
import { drawUnifiedEntityTelemetryPlaques, formatMacroIntegratedHubLabel, normalizeDensityMode, resolveZoomInformationDensityBudget } from "./pixel_world_info_density.js";
import {
  drawCrystallineOreFragment,
  drawHotspotMicroCallout,
  drawIndustrialFacilityModule,
  drawMineralAndFacilityTethers,
  drawSubsurfaceGeodeHalo,
  drawTacticalCoordinateAxes,
  drawTacticalScaleRuler,
  hitTestTacticalCorridor,
  landmarkStampPalette,
  resolveDeconflictedStampPosition,
} from "./pixel_world_canvas_topology.js";
import {
  pixelWorldReadableAgentLabel,
  pixelWorldReadableLocationLabel,
  pixelWorldReadableModuleLabel,
} from "./pixel_world_identity.js";
import {
  computeOffscreenTargetWayfinders,
  drawOffscreenTargetWayfinders,
  drawSlagSubgradeSleepers,
  drawTacticalAgentUnit,
  drawTacticalLocationHub,
  isLayerDimmedBySpotlight,
  resolveCanvasRightSafeLimit,
  resolveCorridorEndpointHealth,
  resolveLocationDepotRecord,
} from "./pixel_world_tactical_units.js";


function clamp(value, min, max) {
  return Math.min(max, Math.max(min, value));
}

function createInitialCameraState() {
  return { zoom: 1, pan_x_px: 0, pan_y_px: 0 };
}

const AMBIENT_FRAME_INTERVAL_MS = 1000 / 12;

function isZhRenderState(renderState) {
  const loc = String(renderState?.locale || globalThis.navigator?.language || "en").toLowerCase();
  return loc.startsWith("zh");
}

function formatWorldRouteDistance(fromPos, toPos) {
  if (!fromPos || !toPos) return "";
  const dx = Number(toPos.x_cm) - Number(fromPos.x_cm);
  const dy = Number(toPos.y_cm) - Number(fromPos.y_cm);
  if (!Number.isFinite(dx) || !Number.isFinite(dy)) return "";
  const meters = Math.hypot(dx, dy) / 100;
  if (meters < 1) return "";
  if (meters >= 1000) {
    return `${(meters / 1000).toFixed(1).replace(/\.0$/, "")} km`;
  }
  return `${Math.round(meters)} m`;
}

function fallbackPointForEntity(id, width, height, cameraState) {
  const baseX = 36 + ((Math.abs(id.length * 29) % Math.max(40, width - 72)));
  const baseY = 44 + ((Math.abs(id.length * 17) % Math.max(48, height - 88)));
  return toCanvasPoint(
    { x_cm: baseX, y_cm: baseY, z_cm: 0 },
    { width_cm: width, depth_cm: height },
    width,
    height,
    cameraState,
  );
}

function syncLogicalCanvasSize(canvas, context) {
  if (typeof context.setTransform !== "function") {
    return { width: canvas.width || 320, height: canvas.height || 180, dpr: 1 };
  }
  const rect = canvas.getBoundingClientRect?.();
  const cssW = rect?.width > 0 ? Math.round(rect.width) : (canvas.width || 960);
  const cssH = rect?.height > 0 ? Math.round(rect.height) : (canvas.height || 540);
  const dpr = clamp(Number(globalThis.devicePixelRatio) || 1, 1, 2);
  const targetW = Math.max(1, Math.round(cssW * dpr));
  const targetH = Math.max(1, Math.round(cssH * dpr));
  if (canvas.dataset) {
    canvas.dataset.logicalWidth = String(cssW);
    canvas.dataset.logicalHeight = String(cssH);
  }
  if (canvas.width !== targetW || canvas.height !== targetH) {
    canvas.width = targetW;
    canvas.height = targetH;
  }
  context.setTransform(dpr, 0, 0, dpr, 0, 0);
  return { width: cssW, height: cssH, dpr };
}



let activeFramePillRects = null;
let activeFrameDims = { width: 1440, height: 900 };
let activeFrameZoomProfile = resolveSemanticZoomProfile(null);
let activeFrameDensityBudget = resolveZoomInformationDensityBudget(null, "auto");

function drawPillLabel(context, text, centerX, topY, { borderColor = "rgba(148, 163, 184, 0.42)", textColor = "#e5efe8", bgColor = "rgba(8, 15, 13, 0.86)", compactSubPlate = false } = {}) {
  if (!text || typeof context.fillText !== "function") return;
  const label = truncateCanvasPillText(text, compactSubPlate ? 38 : activeFrameZoomProfile.pillMaxUnits);
  const fontPx = compactSubPlate ? 10 : activeFrameZoomProfile.pillFontPx;
  context.font = `600 ${fontPx}px 'Noto Sans SC', 'PingFang SC', 'Microsoft YaHei', system-ui, sans-serif`;
  const measured = typeof context.measureText === "function" ? context.measureText(label).width : label.length * (fontPx * 0.65);
  const boxW = Math.ceil(measured + (compactSubPlate ? 13 : activeFrameZoomProfile.pillPadX));
  const boxH = compactSubPlate ? 16.5 : activeFrameZoomProfile.pillBoxH;
  const slot = activeFramePillRects
    ? resolveDeconflictedPillSlot(centerX, topY, boxW, boxH, activeFramePillRects, activeFrameDims.width, activeFrameDims.height, resolveCanvasRightSafeLimit(activeFrameDims.width))
    : { centerX, left: Math.round(centerX - boxW / 2), top: Math.round(topY) };
  drawBeveledTelemetryPill(context, label, slot, boxW, boxH, { borderColor, textColor, bgColor });
  return slot;
}

function drawCornerBrackets(context, cx, cy, half, len, color, lineWidth = 2) {
  context.strokeStyle = color;
  context.lineWidth = lineWidth;
  for (const [sx, sy] of [[-1, -1], [1, -1], [-1, 1], [1, 1]]) {
    const x = cx + sx * half;
    const y = cy + sy * half;
    context.beginPath();
    context.moveTo(x - sx * len, y);
    context.lineTo(x, y);
    context.lineTo(x, y - sy * len);
    context.stroke();
  }
}

function drawTerrainFragments(context, renderState, width, height, cameraState, hoverSelection, isZh) {
  const bounds = renderState.world_bounds;
  if (!bounds) return;
  const zoom = clamp(Number(cameraState?.zoom) || 1, 0.5, 3.5);
  const fragments = (renderState.fragment_terrain || []).slice(0, 96);
  const showCompoundTag = !activeFrameDensityBudget.useUnifiedPlaques && !activeFrameDensityBudget.isClean && activeFrameZoomProfile.showMineralPills && (fragments.length <= 12 || zoom >= 1.25);
  const sel = renderState.selection;
  for (const [idx, patch] of fragments.entries()) {
    const pt = toCanvasPoint(patch.pos, bounds, width, height, cameraState);
    if (!pt) continue;
    const isHovered = hoverSelection?.kind === "fragment" && hoverSelection.id === patch.id;
    const isOwnerSelected = sel?.kind === "location" && Boolean(patch.location_id) && sel.id === patch.location_id;
    drawCrystallineOreFragment(
      context, patch, pt, idx, zoom, isHovered, isOwnerSelected, isZh, showCompoundTag, drawPillLabel, drawCornerBrackets, width, height,
    );
  }
}

function drawMicroDepotHalos(context, renderState, width, height, cameraState, animationMs, isZh) {
  const bounds = renderState.world_bounds;
  if (!bounds || typeof context.arc !== "function") return;
  const focusActive = typeof document !== "undefined" && document.body?.classList?.contains?.("pixel-world-focus-active") === true;
  for (const [idx, depot] of (renderState.micro_depot_facilities || []).entries()) {
    const pt = toCanvasPoint(depot.pos, bounds, width, height, cameraState);
    if (!pt) continue;
    const radiusCm = Number(depot.service_radius_cm ?? depot.serviceRadiusCm) || 600000;
    const radiusPx = computeWorldProjectedRadiusPx(depot.pos, radiusCm, bounds, width, height, cameraState);
    const rem = Number(depot.throughput_remaining_units ?? depot.throughputRemainingUnits);
    const lim = Number(depot.throughput_limit_units_per_epoch ?? depot.throughputLimitUnitsPerEpoch);
    const pct = Number.isFinite(rem) && Number.isFinite(lim) && lim > 0
      ? clamp(Math.round((rem / lim) * 100), 0, 100)
      : null;
    const unpaid = (depot.upkeep_paid ?? depot.upkeepPaid) === false;
    const degraded = String(depot.status || "").toLowerCase() === "degraded" || unpaid || (pct !== null && pct < 30);
    if (typeof context.save === "function") context.save();
    if (typeof context.setLineDash === "function") context.setLineDash([5, 4]);
    context.beginPath();
    context.arc(pt.x, pt.y, radiusPx, 0, Math.PI * 2);
    context.fillStyle = degraded ? "rgba(245, 158, 11, 0.065)" : "rgba(52, 211, 153, 0.055)";
    if (typeof context.fill === "function") context.fill();
    context.strokeStyle = degraded ? "rgba(251, 146, 60, 0.48)" : "rgba(110, 231, 183, 0.36)";
    context.lineWidth = 1.3;
    context.stroke();
    if (typeof context.restore === "function") context.restore();
    drawDepotRangeGraduations(context, pt, radiusPx, degraded, activeFrameZoomProfile);

    // Subtle radar scan arc along service perimeter
    const sweepAngle = (((animationMs / 4200) + idx * 0.45) % 1) * Math.PI * 2 - Math.PI * 0.65;
    context.beginPath();
    context.arc(pt.x, pt.y, radiusPx, sweepAngle, sweepAngle + 0.52);
    context.strokeStyle = degraded ? "rgba(251, 191, 36, 0.72)" : "rgba(110, 231, 183, 0.68)";
    context.lineWidth = 2.1;
    context.stroke();

    // Industrial throughput & upkeep capacity gauge docked on halo crest or visible perimeter arc
    const rightLimit = resolveCanvasRightSafeLimit(width);
    const gaugeAnchor = resolveDepotPerimeterGaugeAnchor(pt, radiusPx, width, height, rightLimit, focusActive ? 132 : 104);
    const showHaloCapPill = !activeFrameDensityBudget.integrateMacroHubVitals && (degraded || activeFrameDensityBudget.showNominalDepotCapPills);
    if (pct !== null && gaugeAnchor && showHaloCapPill && isCanvasEntityWithinVisibleStage(pt, width, height, rightLimit)) {
      const radiusKm = ((radiusCm / 100_000)).toFixed(1).replace(/\.0$/, "");
      const rangeSuffix = activeFrameZoomProfile.isCloseUp ? ` · R ${radiusKm} km` : "";
      const capText = isZh
        ? `${degraded ? "⚠ " : ""}储运 ${pct}%${unpaid ? "·欠费" : ""}${rangeSuffix}`
        : `${degraded ? "! " : ""}Cap ${pct}%${unpaid ? "·unpaid" : ""}${rangeSuffix}`;
      const capSlot = drawPillLabel(context, capText, gaugeAnchor.x, gaugeAnchor.y, {
        borderColor: degraded ? "rgba(251, 146, 60, 0.75)" : "rgba(52, 211, 153, 0.62)",
        textColor: degraded ? "#fed7aa" : "#a7f3d0",
        bgColor: degraded ? "rgba(42, 20, 10, 0.9)" : "rgba(8, 26, 22, 0.88)",
      });
      const barW = 46;
      const barLeft = Math.round((capSlot?.centerX ?? gaugeAnchor.x) - barW / 2);
      const barTop = Math.round((capSlot?.top ?? gaugeAnchor.y) + activeFrameZoomProfile.pillBoxH + 1.5);
      context.fillStyle = "rgba(15, 23, 30, 0.9)";
      context.fillRect(barLeft, barTop, barW, 3.5);
      context.fillStyle = degraded ? "#fb923c" : "#34d399";
      context.fillRect(barLeft, barTop, Math.max(3, Math.round((barW * pct) / 100)), 3.5);
    }
  }
}

function drawSupplyRoutes(context, renderState, width, height, cameraState, animationMs, hoverSelection, isZh) {
  const bounds = renderState.world_bounds;
  if (!bounds) return;
  const sel = renderState.selection;
  const activeRef = hoverSelection || sel;
  for (const [idx, link] of (renderState.links || []).slice(0, 16).entries()) {
    const fromPt = toCanvasPoint(link.from, bounds, width, height, cameraState);
    const toPt = toCanvasPoint(link.to, bounds, width, height, cameraState);
    if (!fromPt || !toPt) continue;
    const matchesRef = (ref) => Boolean(
      ref && (
        (ref.kind === "agent" && (link.agent_id === ref.id || link.source_agent_id === ref.id || link.target_agent_id === ref.id))
        || (ref.kind === "location" && (link.source_location_id === ref.id || link.target_location_id === ref.id || link.location_id === ref.id))
      ),
    );
    const isRouteHovered = hoverSelection?.kind === "route" && hoverSelection.id === link.id;
    const associated = isRouteHovered || matchesRef(sel) || matchesRef(activeRef);
    const status = String(link.status || "").toLowerCase();
    const blocked = status === "blocked";
    const endpointHealth = resolveCorridorEndpointHealth(link, renderState);
    const degraded = status === "degraded" || (!blocked && endpointHealth.endpointDegraded);

    if (endpointHealth.slagSubgrade) {
      drawSlagSubgradeSleepers(context, fromPt, toPt, associated, degraded, blocked);
    }
    drawDualRailCorridorGuide(context, fromPt, toPt, { blocked, degraded, associated, animationMs, spriteScale: activeFrameZoomProfile.spriteScale });

    // Soft corridor glow
    context.beginPath();
    context.moveTo(fromPt.x, fromPt.y);
    context.lineTo(toPt.x, toPt.y);
    context.strokeStyle = blocked
      ? "rgba(248, 113, 113, 0.24)"
      : degraded
        ? "rgba(251, 146, 60, 0.24)"
        : (associated ? "rgba(244, 193, 93, 0.24)" : "rgba(110, 231, 183, 0.14)");
    context.lineWidth = associated || blocked || degraded ? 6.5 : 4;
    context.stroke();

    // Dashed tactical corridor line
    if (typeof context.save === "function") context.save();
    if (typeof context.setLineDash === "function") {
      context.setLineDash(blocked ? [4, 5] : [7, 5]);
      if (!blocked && typeof context.lineDashOffset === "number") {
        context.lineDashOffset = -((animationMs / (degraded ? 95 : 55)) % 12);
      }
    }
    context.beginPath();
    context.moveTo(fromPt.x, fromPt.y);
    context.lineTo(toPt.x, toPt.y);
    context.strokeStyle = blocked
      ? "rgba(248, 113, 113, 0.9)"
      : degraded
        ? "rgba(251, 146, 60, 0.9)"
        : (associated ? "rgba(250, 204, 21, 0.9)" : "rgba(110, 231, 183, 0.7)");
    context.lineWidth = associated || blocked || degraded ? 2.2 : 1.6;
    context.stroke();
    if (typeof context.restore === "function") context.restore();


    // Directional midpoint chevron
    const midX = (fromPt.x + toPt.x) / 2;
    const midY = (fromPt.y + toPt.y) / 2;
    const angle = Math.atan2(toPt.y - fromPt.y, toPt.x - fromPt.x);
    const cos = Math.cos(angle);
    const sin = Math.sin(angle);
    const size = 6;
    context.strokeStyle = blocked ? "#fecaca" : degraded ? "#fed7aa" : (associated ? "#fef08a" : "#a7f3d0");
    context.lineWidth = 2;
    context.beginPath();
    context.moveTo(midX - cos * size - sin * (size * 0.7), midY - sin * size + cos * (size * 0.7));
    context.lineTo(midX + cos * 2, midY + sin * 2);
    context.lineTo(midX - cos * size + sin * (size * 0.7), midY - sin * size - cos * (size * 0.7));
    context.stroke();

    // Route haul distance & throughput status callout
    const showNominalCorridorPill = activeFrameDensityBudget.showNominalCorridorPills && (renderState.links || []).length <= 4 && Math.hypot(toPt.x - fromPt.x, toPt.y - fromPt.y) >= 135;
    if (blocked || degraded || (associated && activeFrameDensityBudget.showNominalCorridorPills) || showNominalCorridorPill) {
      const distText = formatWorldRouteDistance(link.from, link.to);
      const pctSegment = endpointHealth.worstPct !== null ? `${endpointHealth.worstPct}%` : "";
      const hazardPrefix = blocked
        ? (isZh ? "⚠ 阻塞" : "! Blocked")
        : degraded
          ? (isZh ? "⚠ 限流" : "! Degraded")
          : (showNominalCorridorPill && !associated ? (isZh ? "✓ 畅通" : "✓ Flow") : "");
      const callout = [hazardPrefix, pctSegment, distText].filter(Boolean).join(" · ");
      const rightLimit = resolveCanvasRightSafeLimit(width);
      if (callout && isCanvasEntityWithinVisibleStage({ x: midX, y: midY }, width, height, rightLimit)) {
        let pillY = midY - 24;
        for (const agent of renderState.agents || []) {
          const apt = toCanvasPoint(agent.pos, bounds, width, height, cameraState);
          if (apt && Math.abs(apt.x - midX) < 82 && Math.abs((apt.y - 28) - pillY) < 20) {
            pillY = Math.min(pillY, apt.y - 50);
          }
        }
        const estHalfW = Math.ceil(callout.length * (isZh ? 5.6 : 4.2) + 12);
        const safeMidX = clamp(midX, estHalfW + 10, Math.max(estHalfW + 10, resolveCanvasRightSafeLimit(width) - estHalfW - 4));
        drawPillLabel(context, callout, safeMidX, pillY, {
          borderColor: blocked
            ? "rgba(248, 113, 113, 0.82)"
            : degraded
              ? "rgba(251, 146, 60, 0.82)"
              : (associated ? "rgba(250, 204, 21, 0.7)" : "rgba(52, 211, 153, 0.68)"),
          textColor: blocked ? "#fecaca" : degraded ? "#fed7aa" : (associated ? "#fef3c7" : "#a7f3d0"),
          bgColor: blocked ? "rgba(54, 14, 18, 0.92)" : degraded ? "rgba(45, 21, 10, 0.92)" : (associated ? "rgba(24, 26, 14, 0.92)" : "rgba(7, 26, 22, 0.9)"),
        });
      }
    }
  }
}

function drawAgentAssignmentTethers(context, renderState, width, height, cameraState, hoverSelection) {
  const bounds = renderState.world_bounds;
  if (!bounds) return;
  const locations = renderState.locations || [];
  const sel = renderState.selection;
  for (const agent of renderState.agents || []) {
    if (!agent.location_id) continue;
    const focusMatch = (sel?.kind === "agent" && sel.id === agent.id)
      || (hoverSelection?.kind === "agent" && hoverSelection.id === agent.id)
      || (sel?.kind === "location" && sel.id === agent.location_id)
      || (hoverSelection?.kind === "location" && hoverSelection.id === agent.location_id);
    if (!focusMatch) continue;
    const home = locations.find((loc) => loc.id === agent.location_id);
    if (!home?.pos) continue;
    const agentPt = toCanvasPoint(agent.pos, bounds, width, height, cameraState);
    const homePt = toCanvasPoint(home.pos, bounds, width, height, cameraState);
    if (!agentPt || !homePt) continue;
    const distPx = Math.hypot(agentPt.x - homePt.x, agentPt.y - homePt.y);
    if (distPx < 14) continue;
    const isAgentSel = sel?.kind === "agent" && sel.id === agent.id;
    if (typeof context.save === "function") context.save();
    if (typeof context.setLineDash === "function") context.setLineDash([3, 4]);
    context.beginPath();
    context.moveTo(homePt.x, homePt.y);
    context.lineTo(agentPt.x, agentPt.y);
    context.strokeStyle = isAgentSel ? "rgba(251, 191, 36, 0.56)" : "rgba(125, 211, 252, 0.56)";
    context.lineWidth = 1.4;
    context.stroke();
    if (typeof context.restore === "function") context.restore();
    const midX = (homePt.x + agentPt.x) / 2;
    const midY = (homePt.y + agentPt.y) / 2;
    context.fillStyle = isAgentSel ? "#fde68a" : "#7dd3fc";
    context.fillRect(midX - 2, midY - 2, 4, 4);
  }
}

function deriveLandmarkStamps(renderState) {
  const explicit = Array.isArray(renderState.settled_landmark_stamps) ? renderState.settled_landmark_stamps : [];
  if (explicit.length > 0) return explicit;
  const derived = [];
  for (const loc of renderState.locations || []) {
    if (!loc?.pos) continue;
    const glyph = loc.active_smelter_hearth
      ? "⌂"
      : loc.slag_subgrade_backfilled
        ? "▦"
        : loc.meteor_crater_rimmed
          ? "△"
          : loc.subsurface_pocket_revealed
            ? "⬡"
            : null;
    if (glyph) {
      derived.push({ id: loc.id, pos: loc.pos, outline_glyph: glyph });
    }
  }
  return derived;
}

function drawModulesAndStamps(context, renderState, width, height, cameraState, hoverSelection, isZh, animationMs) {
  const bounds = renderState.world_bounds;
  if (!bounds) return;
  for (const [idx, mod] of (renderState.module_visual_entities || []).slice(0, 24).entries()) {
    const pos = mod.pos || mod.anchor?.data?.pos;
    const pt = toCanvasPoint(pos, bounds, width, height, cameraState);
    if (!pt) continue;
    const isSelected = renderState.selection?.kind === "module_visual" && renderState.selection?.id === mod.id;
    const isHovered = hoverSelection?.kind === "module_visual" && hoverSelection?.id === mod.id;
    const label = pixelWorldReadableModuleLabel(mod, mod.id, isZh);
    const facPillFn = (activeFrameDensityBudget.useUnifiedPlaques || activeFrameDensityBudget.isClean) ? null : drawPillLabel;
    drawIndustrialFacilityModule(
      context, mod, pt, idx, isSelected, isHovered, isZh, animationMs, label, facPillFn, drawCornerBrackets, width, height, cameraState,
    );
  }

  for (const stamp of deriveLandmarkStamps(renderState).slice(0, 16)) {
    const pt = toCanvasPoint(stamp.pos, bounds, width, height, cameraState);
    if (!pt || !stamp.outline_glyph) continue;
    const { bx, by } = resolveDeconflictedStampPosition(pt, renderState, width, height, cameraState);
    const pal = landmarkStampPalette(stamp.outline_glyph);
    context.fillStyle = pal.bg;
    context.fillRect(bx - 8, by - 8, 16, 16);
    context.strokeStyle = pal.border;
    context.lineWidth = 1.2;
    context.strokeRect(bx - 8, by - 8, 16, 16);
    if (typeof context.fillText === "function") {
      context.font = "700 10px 'Noto Sans SC', system-ui, sans-serif";
      context.fillStyle = pal.glyph;
      context.textAlign = "center";
      context.textBaseline = "middle";
      context.fillText(String(stamp.outline_glyph), bx, by + 0.5);
    }
  }
}

function drawHotspotBeacons(context, renderState, width, height, cameraState, animationMs, isZh, hoverSelection, spotlightFilter = null) {
  const bounds = renderState.world_bounds;
  if (!bounds || typeof context.fill !== "function") return;
  for (const [idx, hs] of (renderState.visual_hotspots || []).slice(0, 12).entries()) {
    const pt = toCanvasPoint(hs.pos, bounds, width, height, cameraState);
    if (!pt) continue;
    const isBlocker = hs.kind === "blocker";
    context.globalAlpha = isLayerDimmedBySpotlight(spotlightFilter, isBlocker ? "blocker" : "goal") ? 0.22 : 1;
    const isHovered = hoverSelection?.kind === "hotspot" && hoverSelection?.id === hs.id;
    if (typeof context.arc === "function") {
      const wave = (((animationMs / 1600) + 0.35 + idx * 0.4) % 1);
      const outerR = 11 + wave * 11;
      context.beginPath();
      context.arc(pt.x, pt.y, outerR, 0, Math.PI * 2);
      context.strokeStyle = isBlocker
        ? `rgba(248, 113, 113, ${(0.52 * (1 - wave * 0.65)).toFixed(2)})`
        : `rgba(251, 191, 36, ${(0.48 * (1 - wave * 0.65)).toFixed(2)})`;
      context.lineWidth = 1.3;
      context.stroke();
    }
    const r = isHovered ? 10 : 8.5;
    context.beginPath();
    context.moveTo(pt.x, pt.y - r);
    context.lineTo(pt.x + r, pt.y);
    context.lineTo(pt.x, pt.y + r);
    context.lineTo(pt.x - r, pt.y);
    if (typeof context.closePath === "function") context.closePath();
    context.fillStyle = isBlocker ? "rgba(239, 68, 68, 0.94)" : "rgba(245, 158, 11, 0.94)";
    context.fill();
    context.strokeStyle = isHovered ? "#38bdf8" : (isBlocker ? "#fecaca" : "#fef3c7");
    context.lineWidth = isHovered ? 2 : 1.5;
    context.stroke();
    if (isHovered) {
      drawCornerBrackets(context, pt.x, pt.y, 14, 4, "#7dd3fc", 1.8);
    }
    if (typeof context.fillText === "function") {
      context.font = "800 10px system-ui, sans-serif";
      context.fillStyle = "#090d0b";
      context.textAlign = "center";
      context.textBaseline = "middle";
      context.fillText(isBlocker ? "!" : "◆", pt.x, pt.y + 0.5);
    }
    drawHotspotMicroCallout(context, hs, pt, renderState, width, height, cameraState, isZh, drawPillLabel, isHovered);
  }
  context.globalAlpha = 1;
}

function drawBridgeFrame(
  canvas,
  renderState,
  cameraState,
  animationMs,
  hoverSelection = null,
  pointerPoint = null,
  spotlightFilter = null,
  densityMode = "auto",
) {
  const context = canvas.getContext("2d");
  if (!context) {
    throw new Error("2d canvas context unavailable");
  }

  const { width, height } = syncLogicalCanvasSize(canvas, context);
  activeFrameDims = { width, height };
  activeFrameZoomProfile = resolveSemanticZoomProfile(cameraState);
  activeFrameDensityBudget = resolveZoomInformationDensityBudget(cameraState, densityMode);
  activeFramePillRects = seedDomHudPillObstacles(seedSpriteBodyObstacles(renderState, width, height, cameraState), canvas, width, height);
  const isZh = isZhRenderState(renderState);
  const alphaFor = (layer) => (isLayerDimmedBySpotlight(spotlightFilter, layer) ? 0.22 : 1);
  context.clearRect(0, 0, width, height);

  drawPlanetaryAtmosphereAndContours(context, renderState, width, height, cameraState);
  drawWorldLockedCartographicGrid(context, renderState, width, height, cameraState);
  drawMacroPlanetarySectorFrame(context, renderState, width, height, cameraState, isZh);
  drawTacticalCoordinateAxes(context, renderState, width, height, cameraState, pointerPoint, hoverSelection, activeFramePillRects);

  context.globalAlpha = alphaFor("location");
  drawMicroDepotHalos(context, renderState, width, height, cameraState, animationMs, isZh);

  context.globalAlpha = alphaFor("blocker");
  drawCrisisHazardZones(context, renderState, width, height, cameraState, animationMs);
  drawSpatialCrisisOverlays(context, renderState, width, height, cameraState, hoverSelection, isZh, animationMs, drawPillLabel, drawCornerBrackets);
  drawStormExposureTethers(context, renderState, width, height, cameraState, hoverSelection, isZh, animationMs, drawPillLabel);

  context.globalAlpha = spotlightFilter ? 0.32 : 1;
  drawMineralAndFacilityTethers(context, renderState, width, height, cameraState, hoverSelection, animationMs, drawPillLabel);
  drawIndustrialExtractionAndPowerFlows(context, renderState, width, height, cameraState, animationMs);

  context.globalAlpha = alphaFor("resource");
  drawTerrainFragments(context, renderState, width, height, cameraState, hoverSelection, isZh);

  context.globalAlpha = alphaFor("route");
  drawSupplyRoutes(context, renderState, width, height, cameraState, animationMs, hoverSelection, isZh);
  drawSupplyConvoyPackets(context, renderState, width, height, cameraState, animationMs);

  context.globalAlpha = alphaFor("agent");
  drawAgentAssignmentTethers(context, renderState, width, height, cameraState, hoverSelection);

  context.globalAlpha = alphaFor("facility");
  drawModulesAndStamps(context, renderState, width, height, cameraState, hoverSelection, isZh, animationMs);
  context.globalAlpha = spotlightFilter === "facility" ? 1 : alphaFor("beacon");
  drawSelectedBeaconFulfillmentRing(context, renderState, width, height, cameraState, hoverSelection, animationMs, isZh);
  drawSiteExchangeBeacons(context, renderState, width, height, cameraState, hoverSelection, isZh, animationMs, drawPillLabel, drawCornerBrackets);

  context.globalAlpha = alphaFor("location");
  for (const location of renderState.locations || []) {
    const point = toCanvasPoint(location.pos, renderState.world_bounds, width, height, cameraState);
    if (!point) continue;
    const isSelected = renderState.selection?.kind === "location" && renderState.selection?.id === location.id;
    const isHovered = hoverSelection?.kind === "location" && hoverSelection?.id === location.id;
    const baseLocLabel = pixelWorldReadableLocationLabel(location, location.id, isZh);
    const locLabel = activeFrameDensityBudget.integrateMacroHubVitals
      ? formatMacroIntegratedHubLabel(location, baseLocLabel, renderState, isZh)
      : baseLocLabel;
    const strataPillFn = (activeFrameDensityBudget.useUnifiedPlaques || activeFrameDensityBudget.isClean) ? null : drawPillLabel;
    const hubPillFn = (activeFrameDensityBudget.useUnifiedPlaques || (activeFrameDensityBudget.isClean && (isSelected || isHovered))) ? null : drawPillLabel;
    drawSubsurfaceStrataOverlay(context, location, point, renderState, isSelected, isHovered, isZh, animationMs, width, strataPillFn, height, cameraState);
    drawSegmentedDepotCapacityRing(context, point, resolveLocationDepotRecord(location, renderState), location.marker_role === "primary_hub", animationMs, activeFrameZoomProfile.spriteScale);
    drawTacticalLocationHub(
      context, location, point, renderState, isSelected, isHovered, isZh, animationMs, locLabel, width, hubPillFn, drawCornerBrackets, height, cameraState,
    );
  }

  drawHotspotBeacons(context, renderState, width, height, cameraState, animationMs, isZh, hoverSelection, spotlightFilter);

  context.globalAlpha = alphaFor("agent");
  for (const [index, agent] of (renderState.agents || []).entries()) {
    const point = toCanvasPoint(agent.pos, renderState.world_bounds, width, height, cameraState)
      || fallbackPointForEntity(agent.id, width, height, cameraState);
    const isSelected = renderState.selection?.kind === "agent" && renderState.selection?.id === agent.id;
    const isHovered = hoverSelection?.kind === "agent" && hoverSelection?.id === agent.id;
    const agentLabel = pixelWorldReadableAgentLabel(agent, agent.id, isZh);
    const agentPillFn = (activeFrameDensityBudget.useUnifiedPlaques || activeFrameDensityBudget.isClean) ? null : drawPillLabel;
    drawTacticalAgentUnit(
      context, agent, point, index, renderState, isSelected, isHovered, isZh, animationMs, agentLabel, agentPillFn, drawCornerBrackets, width, height, cameraState,
    );
  }

  context.globalAlpha = 1;
  drawSelectedEntityFocalReticle(context, renderState, width, height, cameraState, animationMs);
  drawUnifiedEntityTelemetryPlaques(context, renderState, width, height, cameraState, hoverSelection, isZh, activeFramePillRects, densityMode);
  if (!activeFrameDensityBudget.isClean) {
    drawBlueprintTetherRangeCallouts(context, renderState, width, height, cameraState, isZh, drawPillLabel, {
      suppressVisibleEndpoints: activeFrameDensityBudget.suppressVisibleEndpointTetherPills,
    });
  }
  if (!activeFrameDensityBudget.useUnifiedPlaques && !activeFrameDensityBudget.isClean) {
    drawCloseUpSubGridAndInspectionPlates(context, renderState, width, height, cameraState, isZh, drawPillLabel, "plates");
  }
  drawOffscreenTargetWayfinders(context, renderState, width, height, cameraState, isZh, hoverSelection, drawPillLabel, {
    maxBeacons: activeFrameDensityBudget.maxOffscreenWayfinders,
    onlySelected: activeFrameDensityBudget.onlySelectedWayfinder,
  });
  activeFramePillRects = null;
  drawTacticalScaleRuler(context, renderState, width, height, cameraState, isZh, pointerPoint, hoverSelection);
}

export function createPixelWorldBevyBridge({ onEvent, onFatal } = {}) {
  let mountedCanvas = null;
  let lastRenderState = null;
  let hitRegions = [];
  let cameraState = createInitialCameraState();
  let boundPointerDown = null;
  let boundPointerMove = null;
  let boundPointerUp = null;
  let boundWheel = null;
  let boundClick = null;
  let boundDblClick = null;
  let boundLegendFilter = null;
  let boundDensityListener = null;
  let activeSpotlightFilter = null;
  let activeDensityMode = "auto";
  let lastHoverId = null;
  let currentHoverSelection = null;
  let currentPointerPoint = null;
  let dragState = null;
  let suppressNextClick = false;
  let animationFrameId = null;
  let lastAnimationMs = 0;
  let lastAmbientDrawMs = Number.NEGATIVE_INFINITY;
  let documentVisible = true;
  let canvasVisible = true;
  let reducedMotion = false;
  let visibilityObserver = null;
  let removeLifecycleListeners = () => {};
  let animationGeneration = 0;

  function logicalDimensions(canvas) {
    const lw = Number(canvas?.dataset?.logicalWidth);
    const lh = Number(canvas?.dataset?.logicalHeight);
    return {
      width: lw > 0 ? lw : (canvas?.width || 320),
      height: lh > 0 ? lh : (canvas?.height || 180),
    };
  }

  function hasAmbientAnimation() {
    return (lastRenderState?.locations?.length || 0) > 0
      || (lastRenderState?.agents?.length || 0) > 0
      || (lastRenderState?.module_visual_entities?.length || 0) > 0;
  }

  function emit(event) {
    onEvent?.(event);
  }

  function emitCameraState() {
    emit({
      type: "camera_state_changed",
      camera: {
        zoom: Number(cameraState.zoom.toFixed(3)),
        pan_x_px: Math.round(cameraState.pan_x_px),
        pan_y_px: Math.round(cameraState.pan_y_px),
      },
    });
  }

  function applyTargetZoom(targetZoom, anchorPoint = null) {
    if (!mountedCanvas) return;
    const { width, height } = logicalDimensions(mountedCanvas);
    const nextCam = computeAnchoredZoomCamera(cameraState, targetZoom, width, height, anchorPoint, resolveCanvasRightSafeLimit(width));
    if (Math.abs(nextCam.zoom - cameraState.zoom) < 0.001 && nextCam.pan_x_px === cameraState.pan_x_px && nextCam.pan_y_px === cameraState.pan_y_px) return;
    cameraState = nextCam;
    renderCurrentFrame();
    emitCameraState();
  }
  function stepZoom(factor, anchorPoint = null) {
    applyTargetZoom(cameraState.zoom * factor, anchorPoint);
  }

  function findEntityWorldPos(hit) {
    if (!hit || !lastRenderState) return null;
    if (hit.kind === "location") {
      return (lastRenderState.locations || []).find((l) => l.id === hit.id)?.pos || null;
    }
    if (hit.kind === "agent") {
      return (lastRenderState.agents || []).find((a) => a.id === hit.id)?.pos || null;
    }
    if (hit.kind === "module_visual") {
      const mod = (lastRenderState.module_visual_entities || []).find((m) => m.id === hit.id);
      return mod?.pos || mod?.anchor?.data?.pos || null;
    }
    const overlayPos = resolveBeaconOrCrisisWorldPos(hit, lastRenderState);
    if (overlayPos) return overlayPos;
    return null;
  }

  function centerCameraOnWorldPos(pos) {
    if (!mountedCanvas || !lastRenderState?.world_bounds || !pos) return false;
    const { width, height } = logicalDimensions(mountedCanvas);
    const unpanned = toCanvasPoint(
      pos,
      lastRenderState.world_bounds,
      width,
      height,
      { zoom: cameraState.zoom, pan_x_px: 0, pan_y_px: 0 },
    );
    if (!unpanned) return false;
    const stageCenter = resolveVisibleStageCenter(width, height, resolveCanvasRightSafeLimit(width));
    cameraState = {
      ...cameraState,
      pan_x_px: Math.round(stageCenter.x - unpanned.x),
      pan_y_px: Math.round(stageCenter.y - unpanned.y),
    };
    renderCurrentFrame();
    emitCameraState();
    return true;
  }

  function centerCameraOnSelection(hit) {
    return centerCameraOnWorldPos(findEntityWorldPos(hit));
  }

  function fatal(error) {
    const normalized = {
      code: "pixel_world_renderer_fatal",
      message: error instanceof Error ? error.message : String(error || "renderer fatal"),
    };
    onFatal?.(normalized);
    return normalized;
  }

  function rebuildHitRegions(canvas, renderState) {
    const { width, height } = logicalDimensions(canvas);
    const nextRegions = [];

    const zoom = clamp(Number(cameraState?.zoom) || 1, 0.5, 3.5);
    const sHit = resolveSemanticZoomProfile(cameraState).spriteScale;
    for (const patch of (renderState.fragment_terrain || []).slice(0, 96)) {
      if (!patch?.id) continue;
      const point = toCanvasPoint(patch.pos, renderState.world_bounds, width, height, cameraState);
      if (!point) continue;
      const half = (clamp((Number(patch.footprint_cm) || 320000) / 18000, 15, 34) * Math.sqrt(zoom)) / 2 + 4;
      nextRegions.push({
        kind: "fragment",
        id: patch.id,
        selectLocationId: patch.location_id || null,
        left: point.x - half,
        top: point.y - half,
        right: point.x + half,
        bottom: point.y + half + 18,
      });
    }

    nextRegions.push(...collectBeaconAndCrisisHitRegions(renderState, width, height, cameraState));
    for (const hs of (renderState.visual_hotspots || []).slice(0, 12)) {
      const point = toCanvasPoint(hs.pos, renderState.world_bounds, width, height, cameraState);
      if (!point) continue;
      nextRegions.push({
        kind: "hotspot",
        id: hs.id,
        left: point.x - 13,
        top: point.y - 13,
        right: point.x + 13,
        bottom: point.y + 13,
      });
    }

    for (const location of renderState.locations || []) {
      const point = toCanvasPoint(location.pos, renderState.world_bounds, width, height, cameraState);
      if (!point) continue;
      nextRegions.push({
        kind: "location",
        id: location.id,
        left: point.x - 16,
        top: point.y - 16,
        right: point.x + 16,
        bottom: point.y + 16,
      });
    }

    for (const mod of renderState.module_visual_entities || []) {
      const pos = mod.pos || mod.anchor?.data?.pos;
      const point = toCanvasPoint(pos, renderState.world_bounds, width, height, cameraState);
      if (!point) continue;
      nextRegions.push({
        kind: "module_visual",
        id: mod.id,
        left: point.x - 14,
        top: point.y - 13,
        right: point.x + 14,
        bottom: point.y + 13,
      });
    }

    for (const agent of renderState.agents || []) {
      const point = toCanvasPoint(agent.pos, renderState.world_bounds, width, height, cameraState)
        || fallbackPointForEntity(agent.id, width, height, cameraState);
      nextRegions.push({
        kind: "agent",
        id: agent.id,
        left: point.x - 13,
        top: point.y - 13,
        right: point.x + 13,
        bottom: point.y + 15,
      });
    }

    const wfBudget = resolveZoomInformationDensityBudget(cameraState, activeDensityMode);
    for (const wf of computeOffscreenTargetWayfinders(renderState, width, height, cameraState, isZhRenderState(renderState), { maxBeacons: wfBudget.maxOffscreenWayfinders, onlySelected: wfBudget.onlySelectedWayfinder })) {
      nextRegions.push({
        kind: "wayfinder",
        id: wf.id,
        targetRef: wf.targetRef || null,
        targetPos: wf.targetPos || null,
        left: wf.x - wf.width / 2,
        top: wf.y - 12,
        right: wf.x + wf.width / 2,
        bottom: wf.y + 12,
      });
    }

    hitRegions = nextRegions;
  }

  function renderCurrentFrame(animationMs = lastAnimationMs) {
    if (!mountedCanvas || !lastRenderState) return;
    lastAnimationMs = animationMs;
    const activeFilter = activeSpotlightFilter || lastRenderState?.active_legend_filter || null;
    drawBridgeFrame(mountedCanvas, lastRenderState, cameraState, animationMs, currentHoverSelection, currentPointerPoint, activeFilter, activeDensityMode);
    rebuildHitRegions(mountedCanvas, lastRenderState);
  }

  function canRender() {
    return documentVisible && canvasVisible;
  }

  function stopAnimationLoop() {
    animationGeneration += 1;
    if (animationFrameId !== null) {
      cancelAnimationFrame(animationFrameId);
      animationFrameId = null;
    }
  }

  function scheduleAnimationLoop() {
    stopAnimationLoop();
    if (reducedMotion || !canRender() || !hasAmbientAnimation()) return;
    const generation = animationGeneration;
    const animate = (animationMs) => {
      animationFrameId = null;
      if (generation !== animationGeneration || !canRender() || !hasAmbientAnimation()) return;
      try {
        if (animationMs - lastAmbientDrawMs >= AMBIENT_FRAME_INTERVAL_MS) {
          renderCurrentFrame(animationMs);
          lastAmbientDrawMs = animationMs;
        }
        if (generation === animationGeneration && canRender() && hasAmbientAnimation()) animationFrameId = requestAnimationFrame(animate);
      } catch (error) {
        stopAnimationLoop();
        fatal(error);
      }
    };
    animationFrameId = requestAnimationFrame(animate);
  }

  function syncAfterResume() {
    if (!canRender() || !mountedCanvas) return;
    try {
      renderCurrentFrame();
      lastAmbientDrawMs = lastAnimationMs;
      scheduleAnimationLoop();
    } catch (error) {
      fatal(error);
    }
  }

  function attachLifecycleHooks(canvas) {
    removeLifecycleListeners();
    reducedMotion = globalThis.matchMedia?.("(prefers-reduced-motion: reduce)")?.matches === true;
    const mediaQuery = globalThis.matchMedia?.("(prefers-reduced-motion: reduce)");
    const onMotionChange = (event) => {
      reducedMotion = event.matches === true;
      if (reducedMotion) stopAnimationLoop(); else syncAfterResume();
    };
    mediaQuery?.addEventListener?.("change", onMotionChange);
    documentVisible = document.hidden !== true;
    canvasVisible = true;
    const onVisibilityChange = () => {
      documentVisible = document.hidden !== true;
      if (documentVisible) syncAfterResume(); else stopAnimationLoop();
    };
    document.addEventListener("visibilitychange", onVisibilityChange);
    const disposers = [
      () => document.removeEventListener("visibilitychange", onVisibilityChange),
      () => mediaQuery?.removeEventListener?.("change", onMotionChange),
    ];
    if (globalThis.IntersectionObserver) {
      visibilityObserver = new IntersectionObserver((entries) => {
        canvasVisible = entries.some((entry) => entry.isIntersecting);
        if (canvasVisible) syncAfterResume(); else stopAnimationLoop();
      });
      visibilityObserver.observe(canvas);
      disposers.push(() => visibilityObserver?.disconnect());
    }
    removeLifecycleListeners = () => {
      for (const dispose of disposers.splice(0)) dispose();
      visibilityObserver = null;
    };
  }

  function eventPoint(canvas, event) {
    const rect = canvas.getBoundingClientRect();
    if (!rect.width || !rect.height) return null;
    const { width, height } = logicalDimensions(canvas);
    return {
      x: (event.clientX - rect.left) * (width / rect.width),
      y: (event.clientY - rect.top) * (height / rect.height),
    };
  }

  function hitTest(point) {
    if (!point) return null;
    for (let index = hitRegions.length - 1; index >= 0; index -= 1) {
      const region = hitRegions[index];
      if (
        point.x >= region.left
        && point.x <= region.right
        && point.y >= region.top
        && point.y <= region.bottom
      ) {
        if (region.kind === "wayfinder") {
          return { kind: "wayfinder", id: region.id, targetRef: region.targetRef, targetPos: region.targetPos };
        }
        return region.selectLocationId
          ? { kind: region.kind, id: region.id, selectLocationId: region.selectLocationId }
          : { kind: region.kind, id: region.id };
      }
    }
    if (mountedCanvas && lastRenderState) {
      const { width, height } = logicalDimensions(mountedCanvas);
      return hitTestTacticalCorridor(point, lastRenderState, width, height, cameraState);
    }
    return null;
  }

  function resolveSelectableTarget(hit) {
    if (!hit || hit.kind === "hotspot") return null;
    if (hit.kind === "fragment" || hit.kind === "route") {
      const locId = hit.selectLocationId;
      if (locId && (lastRenderState?.locations || []).some((l) => l.id === locId)) {
        return { kind: "location", id: locId };
      }
      return null;
    }
    return { kind: hit.kind, id: hit.id };
  }

  function detachCanvasEvents() {
    if (!mountedCanvas) return;
    if (boundPointerDown) mountedCanvas.removeEventListener("pointerdown", boundPointerDown);
    if (boundPointerMove) {
      mountedCanvas.removeEventListener("pointermove", boundPointerMove);
      mountedCanvas.removeEventListener("pointerleave", boundPointerMove);
    }
    if (boundPointerUp) {
      mountedCanvas.removeEventListener("pointerup", boundPointerUp);
      mountedCanvas.removeEventListener("pointercancel", boundPointerUp);
    }
    if (boundWheel) mountedCanvas.removeEventListener("wheel", boundWheel);
    if (boundClick) mountedCanvas.removeEventListener("click", boundClick);
    if (boundDblClick) mountedCanvas.removeEventListener("dblclick", boundDblClick);
    if (boundLegendFilter && typeof window !== "undefined") {
      window.removeEventListener("oasis7:pixel-world-legend-filter", boundLegendFilter);
    }
    if (boundDensityListener && typeof window !== "undefined") {
      window.removeEventListener("oasis7:pixel-world-density-mode", boundDensityListener);
    }
    boundLegendFilter = null;
    boundDensityListener = null;
    activeSpotlightFilter = null;
    dragState = null;
    suppressNextClick = false;
    mountedCanvas.style.cursor = "default";
    boundPointerDown = null;
    boundPointerMove = null;
    boundPointerUp = null;
    boundWheel = null;
    boundClick = null;
    boundDblClick = null;
    lastHoverId = null;
    currentHoverSelection = null;
    currentPointerPoint = null;
  }

  function attachCanvasEvents(canvas) {
    detachCanvasEvents();
    boundPointerDown = (event) => {
      dragState = {
        pointerId: event.pointerId,
        startClientX: event.clientX,
        startClientY: event.clientY,
        startPanX: cameraState.pan_x_px,
        startPanY: cameraState.pan_y_px,
        moved: false,
      };
      suppressNextClick = false;
      canvas.style.cursor = "grabbing";
      canvas.setPointerCapture?.(event.pointerId);
    };
    boundPointerMove = (event) => {
      if (dragState && event.pointerId === dragState.pointerId) {
        const deltaX = event.clientX - dragState.startClientX;
        const deltaY = event.clientY - dragState.startClientY;
        if (Math.abs(deltaX) > 1 || Math.abs(deltaY) > 1) dragState.moved = true;
        cameraState = {
          ...cameraState,
          pan_x_px: dragState.startPanX + deltaX,
          pan_y_px: dragState.startPanY + deltaY,
        };
        renderCurrentFrame();
        emitCameraState();
        return;
      }
      if (event.type === "pointerleave") {
        const hadPointer = currentPointerPoint !== null;
        currentPointerPoint = null;
        if (lastHoverId !== null) {
          lastHoverId = null;
          currentHoverSelection = null;
          renderCurrentFrame();
          emit({ type: "hover_entity", selection: null });
        } else if (hadPointer) {
          renderCurrentFrame();
        }
        canvas.style.cursor = "default";
        return;
      }
      const pt = eventPoint(canvas, event);
      const prevPt = currentPointerPoint;
      const pointerShifted = !prevPt || (pt && Math.hypot(pt.x - prevPt.x, pt.y - prevPt.y) >= 3);
      currentPointerPoint = pt;
      const hit = hitTest(pt);
      const hoverKey = hit ? `${hit.kind}/${hit.id}` : null;
      if (hoverKey === lastHoverId) {
        if (pointerShifted) renderCurrentFrame();
        return;
      }
      lastHoverId = hoverKey;
      currentHoverSelection = hit;
      canvas.style.cursor = hit ? "pointer" : "grab";
      renderCurrentFrame();
      emit({ type: "hover_entity", selection: hit });
    };
    boundPointerUp = (event) => {
      if (dragState && event.pointerId === dragState.pointerId) {
        canvas.releasePointerCapture?.(event.pointerId);
        const moved = dragState.moved;
        suppressNextClick = event.type === "pointerup" && moved;
        dragState = null;
        canvas.style.cursor = moved ? "grab" : (lastHoverId ? "pointer" : "default");
      }
    };
    boundWheel = (event) => {
      event.preventDefault();
      stepZoom(event.deltaY < 0 ? 1.12 : 0.89, eventPoint(canvas, event));
    };
    boundClick = (event) => {
      if (suppressNextClick) {
        suppressNextClick = false;
        return;
      }
      const hit = hitTest(eventPoint(canvas, event));
      if (hit?.kind === "wayfinder") {
        if (hit.targetPos) centerCameraOnWorldPos(hit.targetPos);
        if (hit.targetRef) emit({ type: "select_entity", selection: hit.targetRef });
        return;
      }
      const target = resolveSelectableTarget(hit);
      if (!target) return;
      emit({ type: "select_entity", selection: target });
    };
    boundDblClick = (event) => {
      const target = resolveSelectableTarget(hitTest(eventPoint(canvas, event)));
      if (!target) return;
      event.preventDefault();
      emit({ type: "select_entity", selection: target });
      cameraState = { ...cameraState, zoom: resolveSmartDoubleClickZoom(cameraState.zoom) };
      centerCameraOnSelection(target);
    };
    canvas.style.cursor = "grab";
    canvas.addEventListener("pointerdown", boundPointerDown);
    canvas.addEventListener("pointermove", boundPointerMove);
    canvas.addEventListener("pointerleave", boundPointerMove);
    canvas.addEventListener("pointerup", boundPointerUp);
    canvas.addEventListener("pointercancel", boundPointerUp);
    canvas.addEventListener("wheel", boundWheel, { passive: false });
    canvas.addEventListener("click", boundClick);
    canvas.addEventListener("dblclick", boundDblClick);
    if (typeof window !== "undefined") {
      boundLegendFilter = (ev) => {
        activeSpotlightFilter = ev?.detail?.layer || null;
        renderCurrentFrame();
      };
      boundDensityListener = (ev) => {
        activeDensityMode = normalizeDensityMode(ev?.detail?.mode);
        renderCurrentFrame();
      };
      window.addEventListener("oasis7:pixel-world-legend-filter", boundLegendFilter);
      window.addEventListener("oasis7:pixel-world-density-mode", boundDensityListener);
    }
  }

  return {
    mount(canvas, initialRenderState) {
      if (!(canvas instanceof HTMLCanvasElement)) {
        throw new Error("pixel world bridge mount requires a canvas element");
      }
      mountedCanvas = canvas;
      lastRenderState = initialRenderState;
      cameraState = createInitialCameraState();
      try {
        attachCanvasEvents(canvas);
        attachLifecycleHooks(canvas);
        renderCurrentFrame(0);
        scheduleAnimationLoop();
      } catch (error) {
        return { status: "unavailable", fatal: fatal(error) };
      }
      emit({ type: "canvas_ready" });
      emitCameraState();
      return { status: "ready" };
    },
    update(nextRenderState) {
      lastRenderState = nextRenderState;
      hitRegions = [];
      if (!mountedCanvas) return { status: "detached" };
      try {
        renderCurrentFrame();
        lastAmbientDrawMs = lastAnimationMs;
        scheduleAnimationLoop();
      } catch (error) {
        return { status: "unavailable", fatal: fatal(error) };
      }
      return { status: "ready" };
    },
    unmount() {
      stopAnimationLoop();
      removeLifecycleListeners();
      detachCanvasEvents();
      mountedCanvas = null;
      lastRenderState = null;
      hitRegions = [];
      cameraState = createInitialCameraState();
      suppressNextClick = false;
      return { status: "detached" };
    },
    zoomIn() {
      stepZoom(1.12);
    },
    zoomOut() {
      stepZoom(0.89);
    },
    setZoom(targetZoom) {
      applyTargetZoom(targetZoom);
    },
    resetCamera() {
      if (!mountedCanvas) return;
      cameraState = createInitialCameraState();
      renderCurrentFrame();
      emitCameraState();
    },
    centerOnSelection(selection) {
      return centerCameraOnSelection(selection || lastRenderState?.selection);
    },
    zoomInspectSelection(selection) {
      const target = selection || lastRenderState?.selection;
      if (!mountedCanvas || !target) return false;
      cameraState = { ...cameraState, zoom: resolveSmartDoubleClickZoom(cameraState.zoom) };
      return centerCameraOnSelection(target);
    },
    fitWorldBounds() {
      if (!mountedCanvas || !lastRenderState) return false;
      const { width, height } = logicalDimensions(mountedCanvas);
      cameraState = computeAutoFitWorldCamera(lastRenderState, width, height, resolveCanvasRightSafeLimit(width));
      renderCurrentFrame();
      emitCameraState();
      return true;
    },
    panToRatio(ratioX, ratioY) {
      if (!mountedCanvas) return;
      const rx = clamp(Number(ratioX) || 0.5, 0, 1);
      const ry = clamp(Number(ratioY) || 0.5, 0, 1);
      const { width, height } = logicalDimensions(mountedCanvas);
      const zoom = Math.max(0.5, Number(cameraState.zoom) || 1);
      const unpannedX = width / 2 + (20 + rx * Math.max(1, width - 40) - width / 2) * zoom;
      const unpannedY = height / 2 + (20 + ry * Math.max(1, height - 40) - height / 2) * zoom;
      cameraState = {
        ...cameraState,
        pan_x_px: Math.round((width / 2) - unpannedX),
        pan_y_px: Math.round((height / 2) - unpannedY),
      };
      renderCurrentFrame();
      emitCameraState();
    },
    setDensityMode(mode) {
      activeDensityMode = normalizeDensityMode(mode);
      if (mountedCanvas) renderCurrentFrame();
      return activeDensityMode;
    },
    getDensityMode() {
      return activeDensityMode;
    },
    getLastRenderState() {
      return lastRenderState;
    },
  };
}
