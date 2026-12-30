import { toCanvasPoint } from "./pixel_world_hotspot_projection.js";
import { PIXEL_WORLD_DRAG_THRESHOLD_PX, clampCameraPan, computeCanvasViewportBounds, computeWheelZoomFactor, isNonPrimaryMousePointer, parsePanRatio } from "./pixel_world_camera_gesture.js";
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

import {
  AMBIENT_FRAME_INTERVAL_MS,
  bridgeFrameState,
  clamp,
  collectBridgeHitRegions,
  createInitialCameraState,
  deriveLandmarkStamps,
  drawAgentAssignmentTethers,
  drawCornerBrackets,
  drawHotspotBeacons,
  drawModulesAndStamps,
  drawPillLabel,
  drawTerrainFragments,
  fallbackPointForEntity,
  findEntityWorldPosInState,
  isZhRenderState,
  syncLogicalCanvasSize,
} from "./pixel_world_bevy_bridge_layers.js";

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
  const isZh = isZhRenderState(renderState);
  bridgeFrameState.dims = { width, height };
  bridgeFrameState.zoomProfile = resolveSemanticZoomProfile(cameraState);
  bridgeFrameState.densityBudget = resolveStageAwareDensityPlan(renderState, cameraState, densityMode, isZh);
  bridgeFrameState.pillRects = seedDomHudPillObstacles(
    seedSpriteBodyObstacles(renderState, width, height, cameraState),
    canvas,
    width,
    height,
  );
  const squadrons = computeMetropolisAgentSquadrons(
    renderState,
    width,
    height,
    cameraState,
    hoverSelection,
    {
      foldActive: bridgeFrameState.densityBudget.foldCoLocatedSquadrons,
      compactWingmanActive: bridgeFrameState.densityBudget.compactWingmanPlaques,
    },
  );
  const alphaFor = (layer) => (isLayerDimmedBySpotlight(spotlightFilter, layer) ? 0.22 : 1);
  context.clearRect(0, 0, width, height);

  drawPlanetaryAtmosphereAndContours(context, renderState, width, height, cameraState);
  drawCinematicStarlightAndChiaroscuro(context, renderState, width, height, cameraState, animationMs);
  drawWorldLockedCartographicGrid(context, renderState, width, height, cameraState);
  drawMacroPlanetarySectorFrame(context, renderState, width, height, cameraState, isZh);
  drawTacticalCoordinateAxes(context, renderState, width, height, cameraState, pointerPoint, hoverSelection, bridgeFrameState.pillRects);
  if (bridgeFrameState.densityBudget.showPioneerPolarSurveyRose) {
    drawPioneerPolarSurveyRose(context, renderState, width, height, cameraState, animationMs, isZh);
  }

  context.globalAlpha = alphaFor("location");
  drawStageAwareMicroDepotHalos(context, renderState, width, height, cameraState, animationMs, isZh, bridgeFrameState.zoomProfile, bridgeFrameState.densityBudget, drawPillLabel, hoverSelection);

  context.globalAlpha = alphaFor("location");
  drawBlueprintHubApronHolodeck(context, renderState, width, height, cameraState, animationMs, isZh, bridgeFrameState.pillRects);

  context.globalAlpha = alphaFor("blocker");
  drawCrisisHazardZones(context, renderState, width, height, cameraState, animationMs);
  drawStormIsobarShockwaveField(context, renderState, width, height, cameraState, animationMs);
  drawSpatialCrisisOverlays(context, renderState, width, height, cameraState, hoverSelection, isZh, animationMs, drawPillLabel, drawCornerBrackets);
  drawStormExposureTethers(context, renderState, width, height, cameraState, hoverSelection, isZh, animationMs, drawPillLabel, {
    suppressUnselectedMidpointPills: bridgeFrameState.densityBudget.calmStormExposureMidpointPills,
  });

  context.globalAlpha = spotlightFilter ? 0.32 : 1;
  drawLuminousResourceAndPowerConduits(context, renderState, width, height, cameraState, animationMs, hoverSelection);
  drawMineralAndFacilityTethers(context, renderState, width, height, cameraState, hoverSelection, animationMs, drawPillLabel);
  drawIndustrialExtractionAndPowerFlows(context, renderState, width, height, cameraState, animationMs);

  context.globalAlpha = alphaFor("resource");
  drawTerrainFragments(context, renderState, width, height, cameraState, hoverSelection, isZh, spotlightFilter);

  context.globalAlpha = alphaFor("route");
  drawStageAwareSupplyRoutes(context, renderState, width, height, cameraState, animationMs, hoverSelection, isZh, bridgeFrameState.zoomProfile, bridgeFrameState.densityBudget, drawPillLabel);
  drawSupplyConvoyPackets(context, renderState, width, height, cameraState, animationMs);

  context.globalAlpha = alphaFor("agent");
  drawAgentAssignmentTethers(context, renderState, width, height, cameraState, hoverSelection);

  context.globalAlpha = alphaFor("facility");
  drawModulesAndStamps(context, renderState, width, height, cameraState, hoverSelection, isZh, animationMs, spotlightFilter);
  context.globalAlpha = spotlightFilter === "facility" ? 1 : alphaFor("beacon");
  drawSelectedBeaconFulfillmentRing(context, renderState, width, height, cameraState, hoverSelection, animationMs, isZh);
  drawSiteExchangeBeacons(context, renderState, width, height, cameraState, hoverSelection, isZh, animationMs, drawPillLabel, drawCornerBrackets);

  context.globalAlpha = alphaFor("location");
  for (const location of renderState.locations || []) {
    const point = toCanvasPoint(location.pos, renderState.world_bounds, width, height, cameraState);
    if (!point) continue;
    const isSelected = renderState.selection?.kind === "location" && renderState.selection?.id === location.id;
    const isHovered = hoverSelection?.kind === "location" && hoverSelection?.id === location.id;
    const depotRec = resolveLocationDepotRecord(location, renderState);
    const baseLocLabel = pixelWorldReadableLocationLabel(location, location.id, isZh);
    const haloAlreadyDisplaysDegradedCap = Boolean(
      depotRec?.degraded && !bridgeFrameState.zoomProfile.isMacro && !bridgeFrameState.densityBudget.isClean,
    );
    const locLabel = (bridgeFrameState.densityBudget.integrateMacroHubVitals && !haloAlreadyDisplaysDegradedCap)
      ? formatMacroIntegratedHubLabel(location, baseLocLabel, renderState, isZh)
      : baseLocLabel;
    const isHubFocal = isEntityInFocalSpotlight("location", location.id, renderState, hoverSelection, bridgeFrameState.densityBudget);
    const condenseSatelliteChip = shouldCondenseMacroSatelliteHub(location, renderState, hoverSelection, bridgeFrameState.densityBudget, depotRec);
    const hideCalmStrataPill = bridgeFrameState.densityBudget.calmUnselectedSecondaryPills && !isHovered;
    const strataPillFn = (bridgeFrameState.densityBudget.useUnifiedPlaques || bridgeFrameState.densityBudget.isClean || hideCalmStrataPill || isHubFocal)
      ? null
      : drawPillLabel;
    const hubPillFn = (bridgeFrameState.densityBudget.useUnifiedPlaques || isHubFocal || condenseSatelliteChip || (bridgeFrameState.densityBudget.isClean && (isSelected || isHovered)))
      ? null
      : drawPillLabel;
    drawSubsurfaceStrataOverlay(context, location, point, renderState, isSelected, isHovered, isZh, animationMs, width, strataPillFn, height, cameraState);
    drawSegmentedDepotCapacityRing(context, point, depotRec, location.marker_role === "primary_hub", animationMs, bridgeFrameState.zoomProfile.spriteScale);
    drawTacticalLocationHub(
      context, location, point, renderState, isSelected, isHovered, isZh, animationMs, locLabel, width, hubPillFn, drawCornerBrackets, height, cameraState,
    );
    if (condenseSatelliteChip && depotRec?.pct !== null) {
      drawOrbitalSatelliteVitalChip(
        context,
        `${depotRec.pct}%`,
        point,
        Math.round(point.y + 13 * bridgeFrameState.zoomProfile.spriteScale + 4),
        {},
        bridgeFrameState.pillRects,
        width,
        height,
      );
    }
  }

  drawHotspotBeacons(context, renderState, width, height, cameraState, animationMs, isZh, hoverSelection, spotlightFilter);

  context.globalAlpha = alphaFor("agent");
  for (const [index, agent] of (renderState.agents || []).entries()) {
    const point = toCanvasPoint(agent.pos, renderState.world_bounds, width, height, cameraState)
      || fallbackPointForEntity(agent.id, width, height, cameraState);
    const sqEntry = squadrons.byAgentId.get(agent.id);
    if (sqEntry?.isFoldedWingman) {
      drawFoldedSquadronWingmanPip(context, agent, point, sqEntry.leadPoint, renderState);
      continue;
    }
    const isSelected = renderState.selection?.kind === "agent" && renderState.selection?.id === agent.id;
    const isHovered = hoverSelection?.kind === "agent" && hoverSelection?.id === agent.id;
    if ((sqEntry?.wingmanCount || 0) > 0) {
      drawSquadronFormationHalo(context, agent, point, sqEntry.wingmanCount, renderState, isSelected || isHovered, animationMs);
    }
    const isAgentFocal = isEntityInFocalSpotlight("agent", agent.id, renderState, hoverSelection, bridgeFrameState.densityBudget);
    const silenceMacroPatrol = shouldSilenceMacroSatellitePatrolPill(agent, sqEntry, renderState, hoverSelection, bridgeFrameState.densityBudget);
    const baseAgentLabel = pixelWorldReadableAgentLabel(agent, agent.id, isZh);
    const agentLabel = formatSquadronLeadLabel(baseAgentLabel, sqEntry?.wingmanCount || 0, isZh);
    const agentPillFn = (bridgeFrameState.densityBudget.useUnifiedPlaques || bridgeFrameState.densityBudget.isClean || isAgentFocal || silenceMacroPatrol)
      ? null
      : drawPillLabel;
    drawTacticalAgentUnit(
      context, agent, point, index, renderState, isSelected, isHovered, isZh, animationMs, agentLabel, agentPillFn, drawCornerBrackets, width, height, cameraState,
    );
  }

  context.globalAlpha = 1;
  drawCinematicNarrativeCommandArc(context, renderState, width, height, cameraState, animationMs, isZh);
  drawSelectedEntityFocalReticle(context, renderState, width, height, cameraState, animationMs);
  drawUnifiedEntityTelemetryPlaques(
    context,
    renderState,
    width,
    height,
    cameraState,
    hoverSelection,
    isZh,
    bridgeFrameState.pillRects,
    densityMode,
    {
      stagePlan: bridgeFrameState.densityBudget,
      squadrons,
      alphaFor: spotlightFilter ? alphaFor : null,
      isFocalSpotlight: (kind, id) => isEntityInFocalSpotlight(kind, id, renderState, hoverSelection, bridgeFrameState.densityBudget),
    },
  );
  if (!bridgeFrameState.densityBudget.isClean) {
    drawBlueprintTetherRangeCallouts(context, renderState, width, height, cameraState, isZh, drawPillLabel, {
      suppressVisibleEndpoints: bridgeFrameState.densityBudget.suppressVisibleEndpointTetherPills,
    });
  }
  if (!bridgeFrameState.densityBudget.useUnifiedPlaques && !bridgeFrameState.densityBudget.isClean) {
    drawCloseUpSubGridAndInspectionPlates(context, renderState, width, height, cameraState, isZh, drawPillLabel, "plates");
  }
  drawOffscreenTargetWayfinders(context, renderState, width, height, cameraState, isZh, hoverSelection, drawPillLabel, {
    maxBeacons: bridgeFrameState.densityBudget.maxOffscreenWayfinders,
    onlySelected: bridgeFrameState.densityBudget.onlySelectedWayfinder,
  });
  bridgeFrameState.pillRects = null;
  drawCinematicAnamorphicScopeOverlay(context, renderState, width, height, cameraState, bridgeFrameState.densityBudget.stageInfo, isZh, pointerPoint, hoverSelection);
  const isFocusViewActive = typeof document !== "undefined" && Boolean(document.body?.classList?.contains("pixel-world-focus-active"));
  drawTacticalScaleRuler(context, renderState, width, height, cameraState, isZh, pointerPoint, hoverSelection, {
    suppressLockedCoord: !shouldShowEngineeringAxesInView(renderState, pointerPoint, hoverSelection)
      || (!isFocusViewActive && Boolean(renderState?.selection) && !pointerPoint && !hoverSelection),
  });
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
  let boundCinematicListener = null;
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

  const activePointers = new Map();

  function emitCameraState(options = {}) {
    const dims = mountedCanvas ? logicalDimensions(mountedCanvas) : { width: 960, height: 540 };
    const viewportBounds = computeCanvasViewportBounds(lastRenderState?.world_bounds, dims.width, dims.height, cameraState);
    const camera = {
      zoom: Number(cameraState.zoom.toFixed(3)),
      pan_x_px: Math.round(cameraState.pan_x_px),
      pan_y_px: Math.round(cameraState.pan_y_px),
      ...(viewportBounds ? { viewport_bounds: viewportBounds } : {}),
      ...(options.manualInteraction ? { manual_interaction: true } : {}),
    };
    if (typeof window !== "undefined" && typeof window.dispatchEvent === "function") {
      window.dispatchEvent(new CustomEvent("oasis7:pixel-world-camera-state", { detail: camera }));
    }
    emit({ type: "camera_state_changed", camera });
  }

  function applyTargetZoom(targetZoom, anchorPoint = null) {
    if (!mountedCanvas) return;
    const { width, height } = logicalDimensions(mountedCanvas);
    const nextCam = computeAnchoredZoomCamera(cameraState, targetZoom, width, height, anchorPoint, resolveCanvasRightSafeLimit(width), lastRenderState?.exploration_mode ? 65536 : 3.5);
    if (Math.abs(nextCam.zoom - cameraState.zoom) < 0.001 && nextCam.pan_x_px === cameraState.pan_x_px && nextCam.pan_y_px === cameraState.pan_y_px) return;
    cameraState = nextCam;
    renderCurrentFrame();
    emitCameraState();
  }
  function stepZoom(factor, anchorPoint = null) {
    applyTargetZoom(cameraState.zoom * factor, anchorPoint);
  }

  function findEntityWorldPos(hit) {
    return findEntityWorldPosInState(hit, lastRenderState);
  }

  function centerCameraOnWorldPos(pos, options = {}) {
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
    const clamped = clampCameraPan(stageCenter.x - unpanned.x, stageCenter.y - unpanned.y, width, height, cameraState.zoom);
    cameraState = {
      ...cameraState,
      pan_x_px: Math.round(clamped.pan_x_px),
      pan_y_px: Math.round(clamped.pan_y_px),
    };
    renderCurrentFrame();
    emitCameraState(options);
    return true;
  }

  function centerCameraOnSelection(hit, options = {}) {
    return centerCameraOnWorldPos(findEntityWorldPos(hit), options);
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
    hitRegions = collectBridgeHitRegions(renderState, width, height, cameraState, activeDensityMode);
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
      mountedCanvas.removeEventListener("lostpointercapture", boundPointerUp);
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
    if (boundCinematicListener && typeof window !== "undefined") {
      window.removeEventListener("oasis7:pixel-world-cinematic-state", boundCinematicListener);
    }
    boundLegendFilter = null;
    boundDensityListener = null;
    boundCinematicListener = null;
    activeSpotlightFilter = null;
    activePointers.clear();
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
      if (isNonPrimaryMousePointer(event)) return;
      const pid = event.pointerId ?? 1;
      activePointers.set(pid, { clientX: event.clientX, clientY: event.clientY });
      canvas.style.cursor = "grabbing";
      try { canvas.setPointerCapture?.(pid); } catch {}
      if (activePointers.size >= 2) {
        const [p0, p1] = [...activePointers.values()];
        dragState = {
          mode: "pinch",
          startMidX: (p0.clientX + p1.clientX) / 2,
          startMidY: (p0.clientY + p1.clientY) / 2,
          startDist: Math.max(8, Math.hypot(p1.clientX - p0.clientX, p1.clientY - p0.clientY)),
          startZoom: cameraState.zoom,
          startPanX: cameraState.pan_x_px,
          startPanY: cameraState.pan_y_px,
          moved: true,
        };
        suppressNextClick = true;
        return;
      }
      dragState = {
        mode: "pan",
        pointerId: pid,
        startClientX: event.clientX,
        startClientY: event.clientY,
        startPanX: cameraState.pan_x_px,
        startPanY: cameraState.pan_y_px,
        moved: false,
      };
      suppressNextClick = false;
    };
    boundPointerMove = (event) => {
      const pid = event.pointerId ?? 1;
      if (activePointers.has(pid) && event.type !== "pointerleave") {
        activePointers.set(pid, { clientX: event.clientX, clientY: event.clientY });
        const rect = canvas.getBoundingClientRect();
        const { width, height } = logicalDimensions(canvas);
        const scaleX = rect.width > 0 ? width / rect.width : 1;
        const scaleY = rect.height > 0 ? height / rect.height : 1;
        if (dragState?.mode === "pinch" && activePointers.size >= 2) {
          const [p0, p1] = [...activePointers.values()];
          const midX = (p0.clientX + p1.clientX) / 2;
          const midY = (p0.clientY + p1.clientY) / 2;
          const dist = Math.max(8, Math.hypot(p1.clientX - p0.clientX, p1.clientY - p0.clientY));
          const anchor = { x: (midX - (rect.left || 0)) * scaleX, y: (midY - (rect.top || 0)) * scaleY };
          const baseCam = {
            zoom: dragState.startZoom,
            pan_x_px: dragState.startPanX + (midX - dragState.startMidX) * scaleX,
            pan_y_px: dragState.startPanY + (midY - dragState.startMidY) * scaleY,
          };
          const zoomed = computeAnchoredZoomCamera(baseCam, dragState.startZoom * (dist / dragState.startDist), width, height, anchor, resolveCanvasRightSafeLimit(width), lastRenderState?.exploration_mode ? 65536 : 3.5);
          cameraState = { ...zoomed, ...clampCameraPan(zoomed.pan_x_px, zoomed.pan_y_px, width, height, zoomed.zoom) };
          renderCurrentFrame();
          emitCameraState({ manualInteraction: true });
          return;
        }
        if (dragState?.mode === "pan" && dragState.pointerId === pid) {
          const rawDx = event.clientX - dragState.startClientX;
          const rawDy = event.clientY - dragState.startClientY;
          if (!dragState.moved && Math.hypot(rawDx, rawDy) <= PIXEL_WORLD_DRAG_THRESHOLD_PX) return;
          dragState.moved = true;
          const clamped = clampCameraPan(dragState.startPanX + rawDx * scaleX, dragState.startPanY + rawDy * scaleY, width, height, cameraState.zoom);
          cameraState = { ...cameraState, ...clamped };
          renderCurrentFrame();
          emitCameraState();
          return;
        }
      }
      if (event.type === "pointerleave") {
        if (activePointers.size > 0) return;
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
      const pid = event.pointerId ?? dragState?.pointerId ?? 1;
      if (!activePointers.has(pid) && !dragState) return;
      const wasMoved = Boolean(dragState?.moved);
      activePointers.delete(pid);
      if (event.type !== "lostpointercapture") {
        try { if (!canvas.hasPointerCapture || canvas.hasPointerCapture(pid)) canvas.releasePointerCapture?.(pid); } catch {}
      }
      if (activePointers.size >= 1) {
        const [remId, remPt] = activePointers.entries().next().value;
        dragState = {
          mode: "pan",
          pointerId: remId,
          startClientX: remPt.clientX,
          startClientY: remPt.clientY,
          startPanX: cameraState.pan_x_px,
          startPanY: cameraState.pan_y_px,
          moved: true,
        };
        suppressNextClick = true;
        return;
      }
      suppressNextClick = event.type === "pointerup" && wasMoved;
      dragState = null;
      canvas.style.cursor = wasMoved ? "grab" : (lastHoverId ? "pointer" : "default");
    };
    boundWheel = (event) => {
      const factor = computeWheelZoomFactor(event, 1.12, 0.89);
      if (factor === null) return;
      event.preventDefault();
      stepZoom(factor, eventPoint(canvas, event));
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
      centerCameraOnSelection(target, { manualInteraction: true });
    };
    canvas.style.cursor = "grab";
    canvas.addEventListener("pointerdown", boundPointerDown);
    canvas.addEventListener("pointermove", boundPointerMove);
    canvas.addEventListener("pointerleave", boundPointerMove);
    canvas.addEventListener("pointerup", boundPointerUp);
    canvas.addEventListener("pointercancel", boundPointerUp);
    canvas.addEventListener("lostpointercapture", boundPointerUp);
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
      boundCinematicListener = () => renderCurrentFrame();
      window.addEventListener("oasis7:pixel-world-legend-filter", boundLegendFilter);
      window.addEventListener("oasis7:pixel-world-density-mode", boundDensityListener);
      window.addEventListener("oasis7:pixel-world-cinematic-state", boundCinematicListener);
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
    frameCinematicShot(shotKind = "hero") {
      if (!mountedCanvas || !lastRenderState) return false;
      const hero = resolveCinematicHeroTarget(lastRenderState);
      const target = shotKind === "crisis"
        ? resolveCinematicCrisisOrGoalTarget(lastRenderState, hero)
        : hero;
      if (!target?.pos) return false;
      cameraState = { ...cameraState, zoom: shotKind === "crisis" ? 1.48 : 1.72 };
      const ok = centerCameraOnWorldPos(target.pos);
      if (target.id && (isPixelWorldFacilityKind(target.kind) || ["agent", "location", "spatial_crisis", "site_beacon"].includes(target.kind))) {
        emit({ type: "select_entity", selection: { kind: target.kind, id: target.id } });
      }
      return ok;
    },
    panBy(dxPx, dyPx) {
      if (!mountedCanvas) return;
      const { width, height } = logicalDimensions(mountedCanvas);
      const clamped = clampCameraPan(
        cameraState.pan_x_px + (Number(dxPx) || 0),
        cameraState.pan_y_px + (Number(dyPx) || 0),
        width,
        height,
        cameraState.zoom,
      );
      cameraState = {
        ...cameraState,
        pan_x_px: Math.round(clamped.pan_x_px),
        pan_y_px: Math.round(clamped.pan_y_px),
      };
      renderCurrentFrame();
      emitCameraState();
    },
    panToRatio(ratioX, ratioY) {
      if (!mountedCanvas) return;
      const rx = parsePanRatio(ratioX, 0.5);
      const ry = parsePanRatio(ratioY, 0.5);
      const { width, height } = logicalDimensions(mountedCanvas);
      const zoom = Math.max(0.5, Number(cameraState.zoom) || 1);
      const unpannedX = width / 2 + (20 + rx * Math.max(1, width - 40) - width / 2) * zoom;
      const unpannedY = height / 2 + (20 + ry * Math.max(1, height - 40) - height / 2) * zoom;
      const clamped = clampCameraPan((width / 2) - unpannedX, (height / 2) - unpannedY, width, height, zoom);
      cameraState = {
        ...cameraState,
        pan_x_px: Math.round(clamped.pan_x_px),
        pan_y_px: Math.round(clamped.pan_y_px),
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
