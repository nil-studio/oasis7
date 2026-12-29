import { toCanvasPoint } from "./pixel_world_hotspot_projection.js";
import { drawCrisisHazardZones } from "./pixel_world_facility_hazards.js";
import { drawIndustrialExtractionAndPowerFlows } from "./pixel_world_industrial_telemetry.js";
import { computeAnchoredZoomCamera, drawCloseUpSubGridAndInspectionPlates, resolveSemanticZoomProfile, resolveSmartDoubleClickZoom, resolveVisibleStageCenter, seedDomHudPillObstacles } from "./pixel_world_zoom_lod.js";
import { drawSubsurfaceStrataOverlay } from "./pixel_world_subsurface_strata.js";
import { collectBeaconAndCrisisHitRegions, drawSiteExchangeBeacons, drawSpatialCrisisOverlays, resolveBeaconOrCrisisWorldPos } from "./pixel_world_beacons_crises.js";
import { filterNonRedundantVisualHotspots } from "./pixel_world_redundancy_hygiene.js";
import { drawSelectedBeaconFulfillmentRing, drawStormExposureTethers, drawSupplyConvoyPackets } from "./pixel_world_convoy_exposure.js";
import { resolveDeconflictedPillSlot, truncateCanvasPillText } from "./pixel_world_bilingual_labels.js";
import { drawBeveledTelemetryPill, drawPlanetaryAtmosphereAndContours, drawSegmentedDepotCapacityRing, drawSelectedEntityFocalReticle, seedSpriteBodyObstacles } from "./pixel_world_atmosphere_telemetry.js";
import { computeAutoFitWorldCamera, drawBlueprintTetherRangeCallouts, drawMacroPlanetarySectorFrame, drawWorldLockedCartographicGrid } from "./pixel_world_zoom_cartography.js";
import { drawUnifiedEntityTelemetryPlaques, formatMacroIntegratedHubLabel, normalizeDensityMode } from "./pixel_world_info_density.js";
import {
  computeMetropolisAgentSquadrons,
  drawFoldedSquadronWingmanPip,
  drawStageAwareMicroDepotHalos,
  drawStageAwareSupplyRoutes,
  formatSquadronLeadLabel,
  isEntityInFocalSpotlight,
  resolveStageAwareDensityPlan,
  shouldCondenseMacroSatelliteHub,
  shouldSilenceMacroSatellitePatrolPill,
} from "./pixel_world_stage_density.js";
import {
  drawBlueprintHubApronHolodeck,
  drawLuminousResourceAndPowerConduits,
  drawSquadronFormationHalo,
  drawStormIsobarShockwaveField,
} from "./pixel_world_blueprint_holodeck.js";
import {
  shouldShowEngineeringAxesInView,
  drawCinematicAnamorphicScopeOverlay,
  drawCinematicNarrativeCommandArc,
  drawCinematicStarlightAndChiaroscuro,
  resolveCinematicCrisisOrGoalTarget,
  resolveCinematicHeroTarget,
} from "./pixel_world_cinematic_director.js";
import {
  drawOrbitalSatelliteVitalChip,
  drawPioneerPolarSurveyRose,
} from "./pixel_world_visual_craft.js";
import {
  drawCrystallineOreFragment,
  drawHotspotMicroCallout,
  drawIndustrialFacilityModule,
  drawMineralAndFacilityTethers,
  drawTacticalCoordinateAxes,
  drawTacticalScaleRuler,
  hitTestTacticalCorridor,
  landmarkStampPalette,
  resolveDeconflictedStampPosition,
} from "./pixel_world_canvas_topology.js";
import { isPixelWorldFacilityKind, pixelWorldSelectionMatches, pixelWorldReadableAgentLabel,
  pixelWorldReadableLocationLabel,
  pixelWorldReadableModuleLabel, } from "./pixel_world_identity.js";
import {
  computeOffscreenTargetWayfinders,
  drawOffscreenTargetWayfinders,
  drawTacticalAgentUnit,
  drawTacticalLocationHub,
  isLayerDimmedBySpotlight,
  resolveCanvasRightSafeLimit,
  resolveLocationDepotRecord,
} from "./pixel_world_tactical_units.js";

export function clamp(value, min, max) {
  return Math.min(max, Math.max(min, value));
}

export function createInitialCameraState() {
  return { zoom: 1, pan_x_px: 0, pan_y_px: 0 };
}

export const AMBIENT_FRAME_INTERVAL_MS = 1000 / 12;

export function isZhRenderState(renderState) {
  const loc = String(renderState?.locale || globalThis.navigator?.language || "en").toLowerCase();
  return loc.startsWith("zh");
}

export function fallbackPointForEntity(id, width, height, cameraState) {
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

export function syncLogicalCanvasSize(canvas, context) {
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

export const bridgeFrameState = {
  pillRects: null,
  dims: { width: 1440, height: 900 },
  zoomProfile: resolveSemanticZoomProfile(null),
  densityBudget: resolveStageAwareDensityPlan(null, null, "auto", false),
};

export function drawPillLabel(
  context,
  text,
  centerX,
  topY,
  {
    borderColor = "rgba(148, 163, 184, 0.42)",
    textColor = "#e5efe8",
    bgColor = "rgba(8, 15, 13, 0.86)",
    compactSubPlate = false,
  } = {},
) {
  if (!text || typeof context.fillText !== "function") return;
  const label = truncateCanvasPillText(text, compactSubPlate ? 38 : bridgeFrameState.zoomProfile.pillMaxUnits);
  const fontPx = compactSubPlate ? 10 : bridgeFrameState.zoomProfile.pillFontPx;
  context.font = `600 ${fontPx}px 'Noto Sans SC', 'PingFang SC', 'Microsoft YaHei', system-ui, sans-serif`;
  const measured = typeof context.measureText === "function"
    ? context.measureText(label).width
    : label.length * (fontPx * 0.65);
  const boxW = Math.ceil(measured + (compactSubPlate ? 13 : bridgeFrameState.zoomProfile.pillPadX));
  const boxH = compactSubPlate ? 16.5 : bridgeFrameState.zoomProfile.pillBoxH;
  const slot = bridgeFrameState.pillRects
    ? resolveDeconflictedPillSlot(
      centerX,
      topY,
      boxW,
      boxH,
      bridgeFrameState.pillRects,
      bridgeFrameState.dims.width,
      bridgeFrameState.dims.height,
      resolveCanvasRightSafeLimit(bridgeFrameState.dims.width),
    )
    : { centerX, left: Math.round(centerX - boxW / 2), top: Math.round(topY) };
  drawBeveledTelemetryPill(context, label, slot, boxW, boxH, { borderColor, textColor, bgColor });
  return slot;
}

export function drawCornerBrackets(context, cx, cy, half, len, color, lineWidth = 2) {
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

export function drawTerrainFragments(context, renderState, width, height, cameraState, hoverSelection, isZh, spotlightFilter = null) {
  const bounds = renderState.world_bounds;
  if (!bounds) return;
  const zoom = clamp(Number(cameraState?.zoom) || 1, 0.5, 3.5);
  const fragments = (renderState.fragment_terrain || []).slice(0, 96);
  const calmMineralPills = bridgeFrameState.densityBudget.calmUnselectedSecondaryPills && spotlightFilter !== "resource";
  const showCompoundBase = !bridgeFrameState.densityBudget.useUnifiedPlaques
    && !bridgeFrameState.densityBudget.isClean
    && bridgeFrameState.zoomProfile.showMineralPills
    && (fragments.length <= 12 || zoom >= 1.25);
  const sel = renderState.selection;
  for (const [idx, patch] of fragments.entries()) {
    const pt = toCanvasPoint(patch.pos, bounds, width, height, cameraState);
    if (!pt) continue;
    const isHovered = hoverSelection?.kind === "fragment" && hoverSelection.id === patch.id;
    const isOwnerSelected = sel?.kind === "location" && Boolean(patch.location_id) && sel.id === patch.location_id;
    const showCompoundTag = showCompoundBase && (!calmMineralPills || isHovered);
    drawCrystallineOreFragment(
      context, patch, pt, idx, zoom, isHovered, isOwnerSelected, isZh, showCompoundTag, drawPillLabel, drawCornerBrackets, width, height,
    );
  }
}

export function drawAgentAssignmentTethers(context, renderState, width, height, cameraState, hoverSelection) {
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

export function deriveLandmarkStamps(renderState) {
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

export function drawModulesAndStamps(context, renderState, width, height, cameraState, hoverSelection, isZh, animationMs, spotlightFilter = null) {
  const bounds = renderState.world_bounds;
  if (!bounds) return;
  const calmFacilityPills = bridgeFrameState.densityBudget.calmUnselectedSecondaryPills && spotlightFilter !== "facility";
  for (const [idx, mod] of (renderState.module_visual_entities || []).slice(0, 24).entries()) {
    const pos = mod.pos || mod.anchor?.data?.pos;
    const pt = toCanvasPoint(pos, bounds, width, height, cameraState);
    if (!pt) continue;
    const isSelected = pixelWorldSelectionMatches(renderState.selection, "module_visual", mod.id);
    const isHovered = pixelWorldSelectionMatches(hoverSelection, "module_visual", mod.id);
    const label = pixelWorldReadableModuleLabel(mod, mod.id, isZh);
    const hideSecondary = calmFacilityPills && !isSelected && !isHovered;
    const isModFocal = isEntityInFocalSpotlight("module_visual", mod.id, renderState, hoverSelection, bridgeFrameState.densityBudget);
    const facPillFn = (bridgeFrameState.densityBudget.useUnifiedPlaques || bridgeFrameState.densityBudget.isClean || hideSecondary || isModFocal)
      ? null
      : drawPillLabel;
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

export function drawHotspotBeacons(context, renderState, width, height, cameraState, animationMs, isZh, hoverSelection, spotlightFilter = null) {
  const bounds = renderState.world_bounds;
  if (!bounds || typeof context.fill !== "function") return;
  for (const [idx, hs] of filterNonRedundantVisualHotspots(renderState).slice(0, 12).entries()) {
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


export function findEntityWorldPosInState(hit, renderState) {
  if (!hit || !renderState) return null;
  if (hit.kind === "location") {
    return (renderState.locations || []).find((l) => l.id === hit.id)?.pos || null;
  }
  if (hit.kind === "agent") {
    return (renderState.agents || []).find((a) => a.id === hit.id)?.pos || null;
  }
  if (isPixelWorldFacilityKind(hit.kind)) {
    const mod = (renderState.module_visual_entities || []).find((m) => m.id === hit.id);
    return mod?.pos || mod?.anchor?.data?.pos || null;
  }
  if (hit.kind === "industry_aggregate") return (renderState.industry_aggregates || []).find((a) => a.id === hit.id)?.pos || null;
  if (hit.kind === "world_event") return (renderState.world_events || []).find((e) => e.id === hit.id)?.pos || null;
  const overlayPos = resolveBeaconOrCrisisWorldPos(hit, renderState);
  if (overlayPos) return overlayPos;
  return null;
}

export function collectBridgeHitRegions(renderState, width, height, cameraState, activeDensityMode) {
  const nextRegions = [];
  const zoom = clamp(Number(cameraState?.zoom) || 1, 0.5, 3.5);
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
  for (const hs of filterNonRedundantVisualHotspots(renderState).slice(0, 12)) {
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

  const wfBudget = resolveStageAwareDensityPlan(renderState, cameraState, activeDensityMode, isZhRenderState(renderState));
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

  return nextRegions;
}
