import { isPixelWorldFacilityKind, pixelWorldSelectionMatches } from "./pixel_world_identity.js";
import { shouldShowEngineeringAxesInView } from "./pixel_world_cinematic_director.js";
import { resolveBeaconOrCrisisWorldPos } from "./pixel_world_beacons_crises.js";
import { resolveWorldDevelopmentStage } from "./pixel_world_stage_density.js";
import { drawMacroOrbitalMineralFacet } from "./pixel_world_visual_craft.js";
import { toCanvasPoint } from "./pixel_world_hotspot_projection.js";
import { isCanvasEntityWithinVisibleStage, resolveSemanticZoomProfile, withSpriteZoomTransform } from "./pixel_world_zoom_lod.js";
import { drawFacilityBlueprintMicroDetail, drawMacroStrategicFacilityNode, drawMineralBlueprintMicroDetail } from "./pixel_world_zoom_blueprint.js";
import { resolveCanvasRightSafeLimit } from "./pixel_world_tactical_units.js";
import {
  classifyFacilityVisualRole,
  drawBeaconRelayFacility,
  drawPowerArrayFacility,
} from "./pixel_world_facility_hazards.js";

const TOPOLOGY_COMPOUND_PALETTE = {
  silicate_matrix: [126, 144, 99],
  iron_nickel_alloy: [176, 184, 196],
  water_ice: [125, 211, 252],
  hydrated_mineral: [96, 165, 250],
  carbonaceous_organic: [138, 129, 120],
  sulfide_ore: [234, 179, 8],
  rare_earth_oxide: [167, 139, 250],
  uranium_bearing_ore: [132, 204, 22],
  thorium_bearing_ore: [244, 114, 182],
  unknown: [148, 163, 184],
};

const TOPOLOGY_COMPOUND_TAGS = {
  silicate_matrix: ["硅酸盐", "Silicate"],
  iron_nickel_alloy: ["铁镍矿", "Fe-Ni"],
  water_ice: ["水冰", "H2O Ice"],
  hydrated_mineral: ["含水矿", "Hydrated"],
  carbonaceous_organic: ["碳质矿", "Carbon"],
  sulfide_ore: ["硫化物", "Sulfide"],
  rare_earth_oxide: ["稀土矿", "Rare Earth"],
  uranium_bearing_ore: ["铀矿", "U-Ore"],
  thorium_bearing_ore: ["钍矿", "Th-Ore"],
};

const SCALE_STEPS_METERS = [
  50, 100, 200, 500,
  1000, 2000, 5000,
  10000, 20000, 50000,
  100000, 200000, 500000,
];

function clamp(v, min, max) {
  return Math.min(max, Math.max(min, v));
}

function formatDistanceCm(a, b) {
  if (!a || !b) return "";
  const dx = Number(b.x_cm) - Number(a.x_cm);
  const dy = Number(b.y_cm) - Number(a.y_cm);
  if (!Number.isFinite(dx) || !Number.isFinite(dy)) return "";
  const meters = Math.hypot(dx, dy) / 100;
  if (meters < 1) return "";
  return meters >= 1000
    ? `${(meters / 1000).toFixed(1).replace(/\.0$/, "")} km`
    : `${Math.round(meters)} m`;
}

function resolveAssociatedHub(mod, locations) {
  if (!mod || !Array.isArray(locations) || locations.length === 0) return null;
  const explicitId = mod.location_id || mod.anchor?.data?.location_id || null;
  if (explicitId) {
    const exact = locations.find((loc) => loc.id === explicitId);
    if (exact?.pos) return exact;
  }
  const modPos = mod.pos || mod.anchor?.data?.pos;
  if (!modPos) return null;
  let nearest = null;
  let bestDistCm = Infinity;
  for (const loc of locations) {
    if (!loc?.pos) continue;
    const dx = Number(loc.pos.x_cm) - Number(modPos.x_cm);
    const dy = Number(loc.pos.y_cm) - Number(modPos.y_cm);
    if (!Number.isFinite(dx) || !Number.isFinite(dy)) continue;
    const dist = Math.hypot(dx, dy);
    if (dist < bestDistCm) {
      bestDistCm = dist;
      nearest = loc;
    }
  }
  return bestDistCm <= 3_500_000 ? nearest : null;
}

function isFocusModeActive() {
  return typeof document !== "undefined"
    && document.body?.classList?.contains?.("pixel-world-focus-active") === true;
}

function isFocusDrawerOpen() {
  if (typeof document === "undefined") return false;
  const drawer = document.getElementById("viewer-focus-command-drawer");
  return Boolean(drawer && drawer.open);
}

function formatAxisMeters(cmVal) {
  const num = Number(cmVal);
  if (!Number.isFinite(num)) return "";
  const m = num / 100;
  return m >= 1000
    ? `${(m / 1000).toFixed(1).replace(/\.0$/, "")} km`
    : `${Math.round(m)} m`;
}

export function canvasPointToWorldPos(point, worldBounds, width, height, cameraState) {
  const widthCm = Number(worldBounds?.width_cm ?? worldBounds?.widthCm);
  const depthCm = Number(worldBounds?.depth_cm ?? worldBounds?.depthCm);
  if (!point || !Number.isFinite(widthCm) || !Number.isFinite(depthCm) || widthCm <= 0 || depthCm <= 0) {
    return null;
  }
  if (!(width > 40 && height > 40)) return null;
  const zoom = Math.max(0.5, Number(cameraState?.zoom) || 1);
  const panX = Number(cameraState?.pan_x_px ?? cameraState?.panX) || 0;
  const panY = Number(cameraState?.pan_y_px ?? cameraState?.panY) || 0;
  const unzoomedX = (Number(point.x) - panX - width / 2) / zoom + width / 2;
  const unzoomedY = (Number(point.y) - panY - height / 2) / zoom + height / 2;
  const rx = clamp((unzoomedX - 20) / Math.max(1, width - 40), 0, 1);
  const ry = clamp((unzoomedY - 20) / Math.max(1, height - 40), 0, 1);
  return {
    x_cm: Math.round(rx * widthCm),
    y_cm: Math.round(ry * depthCm),
  };
}

function resolveEntityWorldPos(ref, renderState) {
  if (!ref?.kind || !ref?.id || !renderState) return null;
  if (ref.kind === "agent") {
    return (renderState.agents || []).find((a) => a.id === ref.id)?.pos || null;
  }
  if (ref.kind === "location") {
    return (renderState.locations || []).find((l) => l.id === ref.id)?.pos || null;
  }
  if (isPixelWorldFacilityKind(ref.kind)) {
    const mod = (renderState.module_visual_entities || []).find((m) => m.id === ref.id);
    return mod?.pos || mod?.anchor?.data?.pos || null;
  }
  if (ref.kind === "fragment") {
    return (renderState.fragment_terrain || []).find((f) => f.id === ref.id)?.pos || null;
  }
  if (ref.kind === "hotspot") {
    return (renderState.visual_hotspots || []).find((h) => h.id === ref.id)?.pos || null;
  }
  const bPos = resolveBeaconOrCrisisWorldPos(ref, renderState);
  if (bPos) return bPos;
  return null;
}

function resolveSurveyTarget(renderState, width, height, cameraState, pointerPoint, hoverSelection) {
  const bounds = renderState?.world_bounds;
  if (!bounds) return null;
  if (hoverSelection) {
    const hoverPos = resolveEntityWorldPos(hoverSelection, renderState);
    if (hoverPos) {
      const pt = toCanvasPoint(hoverPos, bounds, width, height, cameraState);
      if (pt) return { mode: "cursor", pos: hoverPos, pt };
    }
  }
  if (
    pointerPoint
    && Number.isFinite(pointerPoint.x)
    && Number.isFinite(pointerPoint.y)
    && pointerPoint.x >= 16
    && pointerPoint.x <= width - 16
    && pointerPoint.y >= 48
    && pointerPoint.y <= height - 16
  ) {
    const worldPos = canvasPointToWorldPos(pointerPoint, bounds, width, height, cameraState);
    if (worldPos) return { mode: "cursor", pos: worldPos, pt: pointerPoint };
  }
  const lockedPos = resolveEntityWorldPos(renderState?.selection, renderState);
  if (lockedPos) {
    const pt = toCanvasPoint(lockedPos, bounds, width, height, cameraState);
    if (pt) return { mode: "locked", pos: lockedPos, pt };
  }
  return null;
}

export function computeCoordinateAxisTicks(worldBounds, width, height, cameraState, options = {}) {
  const widthCm = Number(worldBounds?.width_cm ?? worldBounds?.widthCm);
  const depthCm = Number(worldBounds?.depth_cm ?? worldBounds?.depthCm);
  if (!Number.isFinite(widthCm) || !Number.isFinite(depthCm) || widthCm <= 0 || depthCm <= 0) {
    return null;
  }
  if (!(width >= 380 && height >= 240)) return null;

  const scaleModel = computeTacticalScaleModel(worldBounds, width, cameraState, false);
  if (!scaleModel) return null;

  const focusActive = options.focusActive === true;
  const focusDrawerOpen = options.focusDrawerOpen === true;
  const hasSelection = options.hasSelection === true;
  const baseStepM = scaleModel.chosenMeters * (scaleModel.barPx < 86 ? 4 : 2);
  const stepCm = Math.max(1000, Math.round(baseStepM * 100));
  const minSafeAxisX = Math.max(228, 42 + scaleModel.barPx + 102);
  const rightSafeLimit = Math.min(width - 252, resolveCanvasRightSafeLimit(width) - 34);

  const xTicks = [];
  for (let xCm = stepCm; xCm < widthCm; xCm += stepCm) {
    const pt = toCanvasPoint({ x_cm: xCm, y_cm: 0 }, worldBounds, width, height, cameraState);
    if (!pt || pt.x < 16 || pt.x > width - 16) continue;
    const inFocusSelectionZone = focusActive && hasSelection && pt.x >= width * 0.33 && pt.x <= width * 0.72;
    xTicks.push({
      cm: xCm,
      px: Math.round(pt.x),
      label: formatAxisMeters(xCm),
      showLabel: pt.x >= minSafeAxisX && pt.x <= rightSafeLimit && !inFocusSelectionZone,
    });
  }

  const yMinPx = focusActive ? 172 : 132;
  const yMaxPx = focusActive ? height - 136 : height - 346;
  const yStepCm = depthCm <= widthCm * 0.65 ? Math.max(1000, Math.round(stepCm / 2)) : stepCm;
  const yTicks = [];
  for (let yCm = yStepCm; yCm < depthCm; yCm += yStepCm) {
    const pt = toCanvasPoint({ x_cm: 0, y_cm: yCm }, worldBounds, width, height, cameraState);
    if (!pt || pt.y < 16 || pt.y > height - 16) continue;
    yTicks.push({
      cm: yCm,
      px: Math.round(pt.y),
      label: formatAxisMeters(yCm),
      showLabel: pt.y >= yMinPx && pt.y <= yMaxPx,
    });
  }

  return { stepCm, xTicks, yTicks };
}

export function drawTacticalCoordinateAxes(
  context,
  renderState,
  width,
  height,
  cameraState,
  pointerPoint = null,
  hoverSelection = null,
  placedPillRects = null,
) {
  if (!shouldShowEngineeringAxesInView(renderState, pointerPoint, hoverSelection)) return;
  const focusActive = isFocusModeActive();
  const focusDrawerOpen = isFocusDrawerOpen();
  const model = computeCoordinateAxisTicks(renderState?.world_bounds, width, height, cameraState, {
    focusActive,
    focusDrawerOpen,
    hasSelection: Boolean(renderState?.selection?.id),
  });
  if (!model) return;

  // Calibrated world-kilometer major survey grid lines (standalone fallback when cartographic grid pass did not run)
  if (!placedPillRects) {
    context.strokeStyle = "rgba(110, 231, 183, 0.085)";
    context.lineWidth = 1;
    for (const tick of model.xTicks) {
      context.beginPath();
      context.moveTo(tick.px + 0.5, 0);
      context.lineTo(tick.px + 0.5, height);
      context.stroke();
    }
    for (const tick of model.yTicks) {
      context.beginPath();
      context.moveTo(0, tick.px + 0.5);
      context.lineTo(width, tick.px + 0.5);
      context.stroke();
    }
  }

  if (typeof context.fillText !== "function") return;
  context.font = "600 10px 'JetBrains Mono', 'Noto Sans SC', system-ui, monospace";

  const topRailY = focusActive ? 104 : 68;
  const leftRailX = 24;
  const survey = resolveSurveyTarget(renderState, width, height, cameraState, pointerPoint, hoverSelection);
  const trackerX = survey ? Math.round(survey.pt.x) : null;
  const trackerY = survey ? Math.round(survey.pt.y) : null;
  const rightSafeLimit = Math.min(width - 252, resolveCanvasRightSafeLimit(width) - 34);
  const hoverBannerActive = Boolean(hoverSelection && hoverSelection.kind !== "hotspot");
  const inTopCenterHudZone = (px) => px >= width * 0.23 && px <= width * 0.78;
  const showTrackerX = trackerX !== null
    && trackerX >= Math.max(232, 42 + (computeTacticalScaleModel(renderState?.world_bounds, width, cameraState, false)?.barPx || 96) + 104)
    && trackerX <= rightSafeLimit
    && !((hoverBannerActive || (focusActive && renderState?.selection?.id)) && inTopCenterHudZone(trackerX));
  const showTrackerY = trackerY !== null && trackerY >= (focusActive ? 172 : 132) && trackerY <= (focusActive ? height - 136 : height - 346);

  // Top X-axis calibrated survey rail
  for (const tick of model.xTicks) {
    if (!tick.showLabel) continue;
    if (hoverBannerActive && inTopCenterHudZone(tick.px)) continue;
    if (showTrackerX && Math.abs(tick.px - trackerX) < 58) continue;
    context.strokeStyle = "rgba(110, 231, 183, 0.48)";
    context.lineWidth = 1.2;
    context.beginPath();
    context.moveTo(tick.px + 0.5, topRailY - 3);
    context.lineTo(tick.px + 0.5, topRailY + 4);
    context.stroke();

    const tw = typeof context.measureText === "function"
      ? context.measureText(tick.label).width
      : tick.label.length * 6.2;
    const bw = Math.ceil(tw + 10);
    const bx = Math.round(tick.px - bw / 2);
    const by = topRailY + 6;
    if (Array.isArray(placedPillRects) && placedPillRects.some((r) => bx - 4 < r.right && bx + bw + 4 > r.left && by - 4 < r.bottom && by + 19 > r.top)) {
      continue;
    }
    context.fillStyle = "rgba(7, 15, 22, 0.78)";
    context.fillRect(bx, by, bw, 15);
    context.strokeStyle = "rgba(110, 231, 183, 0.24)";
    context.lineWidth = 1;
    context.strokeRect(bx + 0.5, by + 0.5, bw - 1, 14);
    context.fillStyle = "rgba(167, 243, 208, 0.88)";
    context.textAlign = "center";
    context.textBaseline = "middle";
    context.fillText(tick.label, tick.px, by + 8);
    if (Array.isArray(placedPillRects)) {
      placedPillRects.push({ isSpriteBody: true, left: bx - 3, top: by - 3, right: bx + bw + 3, bottom: by + 18 });
    }
  }

  // Left Y-axis calibrated survey rail
  for (const tick of model.yTicks) {
    if (!tick.showLabel) continue;
    if (showTrackerY && Math.abs(tick.px - trackerY) < 22) continue;
    context.strokeStyle = "rgba(110, 231, 183, 0.48)";
    context.lineWidth = 1.2;
    context.beginPath();
    context.moveTo(leftRailX - 2, tick.px + 0.5);
    context.lineTo(leftRailX + 5, tick.px + 0.5);
    context.stroke();

    const tw = typeof context.measureText === "function"
      ? context.measureText(tick.label).width
      : tick.label.length * 6.2;
    const bw = Math.ceil(tw + 10);
    const bx = leftRailX + 8;
    const by = Math.round(tick.px - 7.5);
    context.fillStyle = "rgba(7, 15, 22, 0.78)";
    context.fillRect(bx, by, bw, 15);
    context.strokeStyle = "rgba(110, 231, 183, 0.24)";
    context.lineWidth = 1;
    context.strokeRect(bx + 0.5, by + 0.5, bw - 1, 14);
    context.fillStyle = "rgba(167, 243, 208, 0.88)";
    context.textAlign = "left";
    context.textBaseline = "middle";
    context.fillText(tick.label, bx + 5, by + 8);
    if (Array.isArray(placedPillRects)) {
      placedPillRects.push({ isSpriteBody: true, left: bx - 3, top: by - 2, right: bx + bw + 4, bottom: by + 17 });
    }
  }

  // Live surveyor crosshair guide hairlines + axis projection callout pills
  if (survey) {
    const isCursor = survey.mode === "cursor";
    const guideStroke = isCursor ? "rgba(56, 189, 248, 0.22)" : "rgba(251, 191, 36, 0.17)";
    const pillBorder = isCursor ? "rgba(56, 189, 248, 0.86)" : "rgba(251, 191, 36, 0.82)";
    const pillBg = isCursor ? "rgba(7, 26, 38, 0.94)" : "rgba(38, 26, 9, 0.92)";
    const pillText = isCursor ? "#e0f2fe" : "#fef3c7";

    if (typeof context.save === "function") context.save();
    if (typeof context.setLineDash === "function") context.setLineDash([3, 4]);
    context.strokeStyle = guideStroke;
    context.lineWidth = 1;
    if (showTrackerX) {
      context.beginPath();
      context.moveTo(trackerX + 0.5, topRailY + 21);
      context.lineTo(trackerX + 0.5, survey.pt.y);
      context.stroke();
    }
    if (showTrackerY) {
      context.beginPath();
      context.moveTo(leftRailX + 56, trackerY + 0.5);
      context.lineTo(survey.pt.x, trackerY + 0.5);
      context.stroke();
    }
    if (typeof context.restore === "function") context.restore();

    if (showTrackerX) {
      const xLabel = `▼ ${formatAxisMeters(survey.pos.x_cm)}`;
      const tw = typeof context.measureText === "function" ? context.measureText(xLabel).width : xLabel.length * 6.2;
      const bw = Math.ceil(tw + 12);
      const bx = Math.round(trackerX - bw / 2);
      const by = topRailY + 5;
      context.fillStyle = pillBg;
      context.fillRect(bx, by, bw, 16);
      context.strokeStyle = pillBorder;
      context.lineWidth = 1.25;
      context.strokeRect(bx + 0.5, by + 0.5, bw - 1, 15);
      context.fillStyle = pillText;
      context.textAlign = "center";
      context.textBaseline = "middle";
      context.fillText(xLabel, trackerX, by + 8.5);
      if (Array.isArray(placedPillRects)) {
        placedPillRects.push({ isSpriteBody: true, left: bx - 4, top: by - 3, right: bx + bw + 4, bottom: by + 19 });
      }
    }

    if (showTrackerY) {
      const yLabel = `▶ ${formatAxisMeters(survey.pos.y_cm)}`;
      const tw = typeof context.measureText === "function" ? context.measureText(yLabel).width : yLabel.length * 6.2;
      const bw = Math.ceil(tw + 12);
      const bx = leftRailX + 7;
      const by = Math.round(trackerY - 8);
      context.fillStyle = pillBg;
      context.fillRect(bx, by, bw, 16);
      context.strokeStyle = pillBorder;
      context.lineWidth = 1.25;
      context.strokeRect(bx + 0.5, by + 0.5, bw - 1, 15);
      context.fillStyle = pillText;
      context.textAlign = "left";
      context.textBaseline = "middle";
      context.fillText(yLabel, bx + 6, by + 8.5);
      if (Array.isArray(placedPillRects)) {
        placedPillRects.push({ isSpriteBody: true, left: bx - 3, top: by - 3, right: bx + bw + 4, bottom: by + 19 });
      }
    }
  }
}

export function drawMineralAndFacilityTethers(
  context,
  renderState,
  width,
  height,
  cameraState,
  hoverSelection,
  animationMs,
  drawPillLabelFn,
) {
  const bounds = renderState?.world_bounds;
  if (!bounds) return;
  const locations = renderState.locations || [];
  if (locations.length === 0) return;

  const sel = renderState.selection;
  const activeRef = hoverSelection || sel;
  const focusedHubId = (() => {
    if (!activeRef) return null;
    if (activeRef.kind === "location") return activeRef.id;
    if (activeRef.kind === "agent") {
      const ag = (renderState.agents || []).find((a) => a.id === activeRef.id);
      return ag?.location_id || null;
    }
    if (isPixelWorldFacilityKind(activeRef.kind)) {
      const mod = (renderState.module_visual_entities || []).find((m) => m.id === activeRef.id);
      return resolveAssociatedHub(mod, locations)?.id || null;
    }
    if (activeRef.kind === "fragment") {
      const frag = (renderState.fragment_terrain || []).find((f) => f.id === activeRef.id);
      return frag?.location_id || null;
    }
    return null;
  })();

  const fragments = (renderState.fragment_terrain || []).slice(0, 32);
  for (const [idx, patch] of fragments.entries()) {
    const locId = patch?.location_id;
    if (!locId || !patch?.pos) continue;
    const hub = locations.find((l) => l.id === locId);
    if (!hub?.pos) continue;
    const hubPt = toCanvasPoint(hub.pos, bounds, width, height, cameraState);
    const patchPt = toCanvasPoint(patch.pos, bounds, width, height, cameraState);
    if (!hubPt || !patchPt) continue;
    const zoomTether = Math.max(0.5, Number(cameraState?.zoom) || 1);
    const spanPx = Math.hypot(patchPt.x - hubPt.x, patchPt.y - hubPt.y);
    if (spanPx < 18 || spanPx > width * 0.58 * Math.max(1, zoomTether)) continue;

    const rgb = Array.isArray(patch.color) && patch.color.length >= 3
      ? patch.color
      : (TOPOLOGY_COMPOUND_PALETTE[patch.dominant_compound] || TOPOLOGY_COMPOUND_PALETTE.unknown);
    const isDirectFragHover = hoverSelection?.kind === "fragment" && hoverSelection.id === patch.id;
    const highlighted = isDirectFragHover || focusedHubId === hub.id;
    const alpha = isDirectFragHover ? 0.85 : (highlighted ? 0.54 : 0.24);

    if (typeof context.save === "function") context.save();
    if (typeof context.setLineDash === "function") context.setLineDash(isDirectFragHover ? [4, 3] : [2.5, 4.5]);
    context.beginPath();
    context.moveTo(patchPt.x, patchPt.y);
    context.lineTo(hubPt.x, hubPt.y);
    context.strokeStyle = `rgba(${rgb[0]}, ${rgb[1]}, ${rgb[2]}, ${alpha})`;
    context.lineWidth = isDirectFragHover ? 1.9 : (highlighted ? 1.45 : 1.05);
    context.stroke();
    if (typeof context.restore === "function") context.restore();

    if (highlighted) {
      const t = (((animationMs / 3200) + 0.18 + idx * 0.27) % 1);
      const px = patchPt.x + (hubPt.x - patchPt.x) * t;
      const py = patchPt.y + (hubPt.y - patchPt.y) * t;
      context.fillStyle = `rgba(${Math.min(255, rgb[0] + 55)}, ${Math.min(255, rgb[1] + 55)}, ${Math.min(255, rgb[2] + 55)}, 0.9)`;
      context.fillRect(px - 2.2, py - 2.2, 4.4, 4.4);
    }

    if (isDirectFragHover && typeof drawPillLabelFn === "function") {
      const distText = formatDistanceCm(patch.pos, hub.pos);
      if (distText) {
        const mx = (patchPt.x + hubPt.x) / 2;
        const my = (patchPt.y + hubPt.y) / 2 - 10;
        drawPillLabelFn(context, distText, mx, my, {
          borderColor: `rgba(${rgb[0]}, ${rgb[1]}, ${rgb[2]}, 0.82)`,
          textColor: "#f8fafc",
          bgColor: "rgba(7, 15, 22, 0.92)",
        });
      }
    }
  }

  for (const [idx, mod] of (renderState.module_visual_entities || []).slice(0, 24).entries()) {
    const modPos = mod?.pos || mod?.anchor?.data?.pos;
    if (!modPos) continue;
    const hub = resolveAssociatedHub(mod, locations);
    if (!hub?.pos) continue;
    const modPt = toCanvasPoint(modPos, bounds, width, height, cameraState);
    const hubPt = toCanvasPoint(hub.pos, bounds, width, height, cameraState);
    if (!modPt || !hubPt) continue;
    const spanPx = Math.hypot(modPt.x - hubPt.x, modPt.y - hubPt.y);
    if (spanPx < 16) continue;

    const directModuleActive = pixelWorldSelectionMatches(activeRef, "module_visual", mod.id);
    const highlighted = directModuleActive || focusedHubId === hub.id;
    const facRole = classifyFacilityVisualRole(mod);
    const glowColor = facRole === "beacon_relay"
      ? (highlighted ? "rgba(52, 211, 153, 0.25)" : "rgba(16, 185, 129, 0.15)")
      : facRole === "power_array"
        ? (highlighted ? "rgba(56, 189, 248, 0.26)" : "rgba(14, 165, 233, 0.16)")
        : (highlighted ? "rgba(245, 158, 11, 0.26)" : "rgba(217, 119, 6, 0.16)");
    const dashColor = facRole === "beacon_relay"
      ? (highlighted ? "rgba(110, 231, 183, 0.86)" : "rgba(52, 211, 153, 0.62)")
      : facRole === "power_array"
        ? (highlighted ? "rgba(125, 211, 252, 0.88)" : "rgba(56, 189, 248, 0.64)")
        : (highlighted ? "rgba(253, 224, 71, 0.86)" : "rgba(245, 158, 11, 0.64)");

    context.beginPath();
    context.moveTo(hubPt.x, hubPt.y);
    context.lineTo(modPt.x, modPt.y);
    context.strokeStyle = glowColor;
    context.lineWidth = highlighted ? 4.6 : 3.2;
    context.stroke();

    if (typeof context.save === "function") context.save();
    if (typeof context.setLineDash === "function") context.setLineDash([5, 3]);
    context.beginPath();
    context.moveTo(hubPt.x, hubPt.y);
    context.lineTo(modPt.x, modPt.y);
    context.strokeStyle = dashColor;
    context.lineWidth = highlighted ? 1.7 : 1.25;
    context.stroke();
    if (typeof context.restore === "function") context.restore();

    const phase = highlighted ? (((animationMs / 2200) + 0.35 + idx * 0.25) % 1) : 0.5;
    const jx = hubPt.x + (modPt.x - hubPt.x) * phase;
    const jy = hubPt.y + (modPt.y - hubPt.y) * phase;
    context.fillStyle = facRole === "beacon_relay" ? "#6ee7b7" : facRole === "power_array" ? "#7dd3fc" : (highlighted ? "#fef08a" : "#fbbf24");
    context.fillRect(jx - 2.5, jy - 2.5, 5, 5);

    const rightSafe = resolveCanvasRightSafeLimit(width);
    if (directModuleActive && spanPx >= 48 && typeof drawPillLabelFn === "function") {
      const distText = formatDistanceCm(hub.pos, modPos);
      let mx = (hubPt.x + modPt.x) / 2;
      const my = (hubPt.y + modPt.y) / 2 - 14;
      if (Math.abs(mx - hubPt.x) < 82 && my >= hubPt.y - 2 && my <= hubPt.y + 44) {
        mx = modPt.x <= hubPt.x ? hubPt.x - 84 : hubPt.x + 84;
      }
      if (distText && mx >= 36 && mx <= rightSafe + 10) {
        drawPillLabelFn(context, `⚡ ${distText}`, mx, my, {
          borderColor: facRole === "power_array" ? "rgba(56, 189, 248, 0.85)" : facRole === "beacon_relay" ? "rgba(52, 211, 153, 0.85)" : "rgba(251, 191, 36, 0.85)",
          textColor: facRole === "power_array" ? "#e0f2fe" : facRole === "beacon_relay" ? "#d1fae5" : "#fef08a",
          bgColor: "rgba(10, 22, 32, 0.92)",
        });
      }
    }
  }
}

export function drawCrystallineOreFragment(
  context,
  patch,
  pt,
  idx,
  zoom,
  isHovered,
  isOwnerSelected,
  isZh,
  showCompoundTag,
  drawPillLabelFn,
  drawCornerBracketsFn,
  width = 1440,
  height = 900,
) {
  const rgb = Array.isArray(patch.color) && patch.color.length >= 3
    ? patch.color
    : (TOPOLOGY_COMPOUND_PALETTE[patch.dominant_compound] || TOPOLOGY_COMPOUND_PALETTE.unknown);
  if (zoom < 0.82 && !isHovered && !showCompoundTag) {
    drawMacroOrbitalMineralFacet(context, pt, rgb, false);
    return;
  }
  const baseSize = clamp((Number(patch.footprint_cm) || 320000) / 18000, 15, 34) * Math.sqrt(zoom);
  const half = baseSize / 2;

  // Geological survey base apron & drop shadow
  context.fillStyle = "rgba(2, 8, 14, 0.62)";
  context.fillRect(pt.x - half + 2, pt.y - half + 2, baseSize, baseSize);
  context.fillStyle = `rgba(${rgb[0]}, ${rgb[1]}, ${rgb[2]}, ${isHovered ? 0.36 : 0.24})`;
  context.fillRect(pt.x - half, pt.y - half, baseSize, baseSize);
  context.strokeStyle = isHovered
    ? "#38bdf8"
    : (isOwnerSelected ? "rgba(251, 191, 36, 0.85)" : `rgba(${rgb[0]}, ${rgb[1]}, ${rgb[2]}, 0.76)`);
  context.lineWidth = isHovered || isOwnerSelected ? 1.8 : 1.25;
  context.strokeRect(pt.x - half, pt.y - half, baseSize, baseSize);

  // Multi-facet pixel crystal cluster (main prism + secondary spire + specular glints)
  const prismW = Math.max(6, Math.round(baseSize * 0.44));
  const prismH = Math.max(7, Math.round(baseSize * 0.56));
  const dir = idx % 2 === 0 ? -1 : 1;
  context.fillStyle = `rgba(${Math.round(rgb[0] * 0.65)}, ${Math.round(rgb[1] * 0.65)}, ${Math.round(rgb[2] * 0.65)}, 0.78)`;
  context.fillRect(pt.x - prismW / 2 + dir * 2, pt.y - prismH / 2 + 1, prismW, prismH);

  const spireW = Math.max(4, Math.round(baseSize * 0.28));
  const spireH = Math.max(5, Math.round(baseSize * 0.42));
  context.fillStyle = `rgba(${Math.min(255, rgb[0] + 35)}, ${Math.min(255, rgb[1] + 35)}, ${Math.min(255, rgb[2] + 35)}, 0.88)`;
  context.fillRect(pt.x - spireW / 2 - dir * 3, pt.y - spireH / 2 - 1, spireW, spireH);

  const fleck = Math.max(2.5, baseSize * 0.15);
  context.fillStyle = `rgba(${Math.min(255, rgb[0] + 80)}, ${Math.min(255, rgb[1] + 80)}, ${Math.min(255, rgb[2] + 80)}, 0.96)`;
  context.fillRect(pt.x - half + 3, pt.y - half + 3, fleck, fleck);
  context.fillRect(pt.x + half - fleck - 3, pt.y + half - fleck - 3, fleck, fleck);

  if (zoom >= 1.55) {
    drawMineralBlueprintMicroDetail(context, pt, baseSize, rgb, zoom >= 2.4);
  }
  if ((isHovered || isOwnerSelected) && typeof drawCornerBracketsFn === "function") {
    drawCornerBracketsFn(
      context,
      pt.x,
      pt.y,
      half + 4,
      4.5,
      isHovered ? "#7dd3fc" : "#fde68a",
      1.8,
    );
  }

  const compoundPair = TOPOLOGY_COMPOUND_TAGS[patch.dominant_compound];
  const inStage = isHovered || isCanvasEntityWithinVisibleStage(pt, width, height);
  if ((showCompoundTag || isHovered) && inStage && compoundPair && typeof drawPillLabelFn === "function") {
    drawPillLabelFn(context, isZh ? compoundPair[0] : compoundPair[1], pt.x, pt.y + half + 4, {
      borderColor: isHovered ? "rgba(56, 189, 248, 0.88)" : `rgba(${rgb[0]}, ${rgb[1]}, ${rgb[2]}, 0.65)`,
      textColor: isHovered
        ? "#e0f2fe"
        : `rgb(${Math.min(255, rgb[0] + 68)}, ${Math.min(255, rgb[1] + 68)}, ${Math.min(255, rgb[2] + 68)})`,
      bgColor: isHovered ? "rgba(8, 25, 38, 0.94)" : "rgba(6, 13, 18, 0.88)",
    });
  }
}

export function resolveDeconflictedStampPosition(pt, renderState, width, height, cameraState) {
  const defaultPos = { bx: pt.x + 19, by: pt.y - 18 };
  const bounds = renderState?.world_bounds;
  if (!bounds) return defaultPos;
  for (const hs of (renderState.visual_hotspots || []).slice(0, 12)) {
    const hsPt = toCanvasPoint(hs.pos, bounds, width, height, cameraState);
    if (hsPt && Math.hypot(hsPt.x - defaultPos.bx, hsPt.y - defaultPos.by) < 25) {
      return { bx: pt.x - 19, by: pt.y - 18 };
    }
  }
  return defaultPos;
}

export function drawHotspotMicroCallout(
  context,
  hs,
  pt,
  renderState,
  width,
  height,
  cameraState,
  isZh,
  drawPillLabelFn,
  isHovered = false,
) {
  if (typeof drawPillLabelFn !== "function") return;
  const zoomProfile = resolveSemanticZoomProfile(cameraState);
  if (zoomProfile.isMacro && !isHovered) return;
  const rawLabel = String(hs?.label || "").trim();
  if (!rawLabel || (renderState?.visual_hotspots?.length || 0) > 6) return;
  const isBlocker = hs.kind === "blocker";
  const prefix = isBlocker ? "! " : "◆ ";
  const maxChars = zoomProfile.isCloseUp ? (isZh ? 18 : 34) : (isZh ? 9 : 22);
  let clipped = rawLabel;
  if (rawLabel.length > maxChars) {
    let cut = rawLabel.slice(0, maxChars).trimEnd();
    const sp = !isZh ? cut.lastIndexOf(" ") : -1;
    if (sp >= 10) cut = cut.slice(0, sp).trimEnd();
    clipped = `${cut}…`;
  }

  let placeAbove = false;
  const bounds = renderState?.world_bounds;
  if (bounds) {
    for (const loc of renderState.locations || []) {
      const lpt = toCanvasPoint(loc.pos, bounds, width, height, cameraState);
      if (lpt && Math.hypot(lpt.x - pt.x, lpt.y - pt.y) < 56 && pt.y <= lpt.y) {
        placeAbove = true;
        break;
      }
    }
  }
  const pillTop = placeAbove ? pt.y - 30 : pt.y + 11;
  const fullText = `${prefix}${clipped}`;
  const estHalfW = Math.ceil(fullText.length * (isZh ? 5.9 : 4.2) + 12);
  const rightSafe = resolveCanvasRightSafeLimit(width);
  if (!isCanvasEntityWithinVisibleStage(pt, width, height, rightSafe)) return;
  if (!isBlocker && !zoomProfile.showGoalHotspotCallout) return;
  const rawX = pt.x + (placeAbove ? 14 : 0);
  const safeX = clamp(rawX, estHalfW + 10, Math.max(estHalfW + 10, rightSafe - estHalfW - 4));
  drawPillLabelFn(context, fullText, safeX, pillTop, {
    borderColor: isBlocker ? "rgba(248, 113, 113, 0.78)" : "rgba(251, 191, 36, 0.75)",
    textColor: isBlocker ? "#fecaca" : "#fef3c7",
    bgColor: isBlocker ? "rgba(46, 12, 16, 0.9)" : "rgba(38, 26, 10, 0.9)",
  });
}

export function hitTestTacticalCorridor(point, renderState, width, height, cameraState) {
  const bounds = renderState?.world_bounds;
  if (!point || !bounds) return null;
  let bestHit = null;
  let bestDist = 9.5;
  for (const link of (renderState.links || []).slice(0, 16)) {
    const fromPt = toCanvasPoint(link.from, bounds, width, height, cameraState);
    const toPt = toCanvasPoint(link.to, bounds, width, height, cameraState);
    if (!fromPt || !toPt) continue;
    const dx = toPt.x - fromPt.x;
    const dy = toPt.y - fromPt.y;
    const lenSq = dx * dx + dy * dy;
    const len = Math.sqrt(lenSq);
    if (len < 36) continue;
    const proj = ((point.x - fromPt.x) * dx + (point.y - fromPt.y) * dy) / lenSq;
    const minT = 18 / len;
    const maxT = 1 - minT;
    if (proj < minT || proj > maxT) continue;
    const closestX = fromPt.x + proj * dx;
    const closestY = fromPt.y + proj * dy;
    const dist = Math.hypot(point.x - closestX, point.y - closestY);
    if (dist < bestDist) {
      bestDist = dist;
      bestHit = {
        kind: "route",
        id: link.id,
        selectLocationId: link.target_location_id || link.source_location_id || link.location_id || null,
      };
    }
  }
  return bestHit;
}

export function computeTacticalScaleModel(worldBounds, width, cameraState, isZh) {
  const widthCm = Number(worldBounds?.width_cm ?? worldBounds?.widthCm);
  if (!Number.isFinite(widthCm) || widthCm <= 0 || !(width > 80)) return null;
  const worldMeters = widthCm / 100;
  const zoom = Math.max(0.5, Number(cameraState?.zoom) || 1);
  const innerSpanPx = Math.max(1, width - 40) * zoom;
  const pxPerMeter = innerSpanPx / worldMeters;
  if (!(pxPerMeter > 0)) return null;

  let chosenMeters = SCALE_STEPS_METERS[0];
  let bestScore = Infinity;
  for (const step of SCALE_STEPS_METERS) {
    const barPx = step * pxPerMeter;
    const score = barPx >= 56 && barPx <= 156
      ? Math.abs(barPx - 104)
      : 1000 + Math.abs(barPx - 104);
    if (score < bestScore) {
      bestScore = score;
      chosenMeters = step;
    }
  }
  const barPx = Math.max(44, Math.min(180, Math.round(chosenMeters * pxPerMeter)));
  const unitText = chosenMeters >= 1000
    ? `${(chosenMeters / 1000).toFixed(1).replace(/\.0$/, "")} km`
    : `${Math.round(chosenMeters)} m`;
  const label = isZh ? `比例尺 ${unitText}` : `Scale ${unitText}`;
  return { barPx, unitText, label, chosenMeters };
}

export function drawTacticalScaleRuler(
  context,
  renderState,
  width,
  height,
  cameraState,
  isZh,
  pointerPoint = null,
  hoverSelection = null,
  options = {},
) {
  if (width < 340 || height < 220 || typeof context.fillText !== "function") return;
  const model = computeTacticalScaleModel(renderState?.world_bounds, width, cameraState, isZh);
  if (!model) return;

  const focusActive = isFocusModeActive();
  const left = 24;
  const top = focusActive ? 102 : 66;
  const padX = 10;
  context.font = "600 11px 'Noto Sans SC', 'PingFang SC', system-ui, sans-serif";
  const textW = typeof context.measureText === "function"
    ? context.measureText(model.label).width
    : model.label.length * 8;
  const zoomVal = clamp(Number(cameraState?.zoom) || 1, 0.5, 3.5);
  const magText = `${zoomVal.toFixed(2).replace(/\.00$/, ".0")}×`;
  const magW = Math.ceil(magText.length * 6.4 + 10);
  const boxW = Math.ceil(padX * 2 + textW + 10 + model.barPx + 8 + magW);
  const boxH = 24;

  context.fillStyle = "rgba(7, 15, 22, 0.88)";
  context.fillRect(left, top, boxW, boxH);
  context.strokeStyle = "rgba(110, 231, 183, 0.36)";
  context.lineWidth = 1;
  context.strokeRect(left + 0.5, top + 0.5, boxW - 1, boxH - 1);

  context.fillStyle = "#cbd5e1";
  context.textAlign = "left";
  context.textBaseline = "middle";
  context.fillText(model.label, left + padX, top + boxH / 2 + 0.5);

  // 4-segment alternating dark/emerald CAD Vernier scale bar
  const barStart = Math.round(left + padX + textW + 10);
  const barEnd = barStart + model.barPx;
  const barY = Math.round(top + boxH / 2);
  const segCount = 4;
  const segW = model.barPx / segCount;
  for (let i = 0; i < segCount; i += 1) {
    const sx = Math.round(barStart + i * segW);
    const sw = Math.max(2, Math.round(barStart + (i + 1) * segW) - sx);
    context.fillStyle = i % 2 === 0 ? "#34d399" : "rgba(15, 23, 42, 0.92)";
    context.fillRect(sx, barY - 2, sw, 4);
  }
  context.strokeStyle = "#6ee7b7";
  context.lineWidth = 1.2;
  if (typeof context.strokeRect === "function") {
    context.strokeRect(barStart + 0.5, barY - 2.5, model.barPx - 1, 5);
  }
  context.beginPath();
  for (let i = 0; i <= segCount; i += 2) {
    const tx = Math.round(barStart + i * segW) + 0.5;
    context.moveTo(tx, barY - 4.5);
    context.lineTo(tx, barY + 4.5);
  }
  context.stroke();

  // Zoom magnification readout badge
  const magLeft = barEnd + 7;
  context.fillStyle = "rgba(14, 30, 42, 0.92)";
  context.fillRect(magLeft, top + 4, magW - 4, boxH - 8);
  context.font = "700 10px 'JetBrains Mono', monospace";
  context.fillStyle = "#7dd3fc";
  context.textAlign = "center";
  context.fillText(magText, magLeft + (magW - 4) / 2, top + boxH / 2 + 0.5);

  // Development stage telemetry chip docked right beside the Vernier scale ruler
  const hasStageEntities = ((renderState?.locations?.length || 0) + (renderState?.agents?.length || 0)) > 0;
  if (hasStageEntities) {
    const stageInfo = resolveWorldDevelopmentStage(renderState, isZh);
    const stageText = `⬡ ${stageInfo.upperLabel}`;
    context.font = "700 9.8px 'JetBrains Mono', 'Noto Sans SC', system-ui, sans-serif";
    const stageTextW = typeof context.measureText === "function"
      ? context.measureText(stageText).width
      : stageText.length * 6.5;
    const stageBoxW = Math.ceil(stageTextW + 14);
    const stageLeft = left + boxW + 5;
    context.fillStyle = stageInfo.chipBg;
    context.fillRect(stageLeft, top, stageBoxW, boxH);
    if (typeof context.strokeRect === "function") {
      context.strokeStyle = stageInfo.chipBorder;
      context.lineWidth = 1;
      context.strokeRect(stageLeft + 0.5, top + 0.5, stageBoxW - 1, boxH - 1);
    }
    context.fillStyle = stageInfo.chipText;
    context.textAlign = "center";
    context.textBaseline = "middle";
    context.fillText(stageText, stageLeft + stageBoxW / 2, top + boxH / 2 + 0.5);
  }

  const showCoordBox = options.suppressLockedCoord !== true;
  const survey = showCoordBox ? resolveSurveyTarget(renderState, width, height, cameraState, pointerPoint, hoverSelection) : null;
  if (survey && width >= 640 && height >= 420) {
    const isCursor = survey.mode === "cursor";
    const prefix = isCursor ? (isZh ? "十字光标" : "Cursor") : (isZh ? "锁定坐标" : "Locked");
    const coordText = `${prefix} ${formatAxisMeters(survey.pos.x_cm)}, ${formatAxisMeters(survey.pos.y_cm)}`;
    context.font = "600 10.5px 'JetBrains Mono', 'Noto Sans SC', system-ui, monospace";
    const cw = typeof context.measureText === "function"
      ? context.measureText(coordText).width
      : coordText.length * 6.5;
    const pillW = Math.max(boxW, Math.ceil(cw + 18));
    const pillTop = top + boxH + 4;
    const pillH = 20;
    context.fillStyle = isCursor ? "rgba(7, 24, 36, 0.9)" : "rgba(26, 21, 10, 0.88)";
    context.fillRect(left, pillTop, pillW, pillH);
    context.strokeStyle = isCursor ? "rgba(56, 189, 248, 0.56)" : "rgba(251, 191, 36, 0.48)";
    context.lineWidth = 1;
    context.strokeRect(left + 0.5, pillTop + 0.5, pillW - 1, pillH - 1);
    context.fillStyle = isCursor ? "#bae6fd" : "#fde68a";
    context.textAlign = "left";
    context.textBaseline = "middle";
    context.fillText(coordText, left + 9, pillTop + pillH / 2 + 0.5);
  }
}

export function drawIndustrialFacilityModule(
  context,
  mod,
  pt,
  idx,
  isSelected,
  isHovered,
  isZh,
  animationMs,
  readableLabel,
  drawPillLabelFn,
  drawCornerBracketsFn,
  width = 1440,
  height = 900,
  cameraState = null,
) {
  const zoomProfile = resolveSemanticZoomProfile(cameraState);
  const s = zoomProfile.spriteScale;
  const rightSafe = resolveCanvasRightSafeLimit(width);
  const showLabel = isCanvasEntityWithinVisibleStage(pt, width, height, rightSafe);
  const estHalfW = Math.ceil(String(readableLabel || "").length * (isZh ? 6.1 : 4.2) + 12);
  const safeLabelX = clamp(pt.x, estHalfW + 8, Math.max(estHalfW + 8, rightSafe - estHalfW - 4));
  const facRole = classifyFacilityVisualRole(mod);
  if (zoomProfile.isMacro && drawMacroStrategicFacilityNode(context, mod, pt, isSelected, isHovered)) {
    if ((isSelected || isHovered || zoomProfile.showSecondaryFacilityPills) && showLabel && typeof drawPillLabelFn === "function") {
      const isPower = facRole === "power_array";
      const isRelay = facRole === "beacon_relay";
      drawPillLabelFn(context, readableLabel, safeLabelX, Math.round(pt.y + 11), {
        borderColor: isSelected ? "rgba(251, 191, 36, 0.88)" : isPower ? "rgba(56, 189, 248, 0.68)" : isRelay ? "rgba(52, 211, 153, 0.68)" : "rgba(245, 158, 11, 0.62)",
        textColor: isSelected ? "#fffbeb" : isPower ? "#e0f2fe" : isRelay ? "#d1fae5" : "#fef3c7",
        bgColor: isSelected ? "rgba(42, 26, 8, 0.94)" : "rgba(10, 20, 28, 0.9)",
      });
    }
    return;
  }
  if (facRole === "beacon_relay" || facRole === "power_array") {
    withSpriteZoomTransform(context, pt, s, () => {
      if (facRole === "beacon_relay") {
        drawBeaconRelayFacility(context, pt, idx, isSelected, isHovered, animationMs, safeLabelX, false, readableLabel, drawPillLabelFn, drawCornerBracketsFn);
      } else {
        drawPowerArrayFacility(context, pt, idx, isSelected, isHovered, animationMs, safeLabelX, false, readableLabel, drawPillLabelFn, drawCornerBracketsFn);
      }
      if (zoomProfile.isCloseUp) drawFacilityBlueprintMicroDetail(context, mod, pt, zoomProfile.isBlueprint);
    });
    if (showLabel && typeof drawPillLabelFn === "function") {
      const isPower = facRole === "power_array";
      drawPillLabelFn(context, readableLabel, safeLabelX, Math.round(pt.y + 16 * s + 3), {
        borderColor: isSelected ? "rgba(251, 191, 36, 0.88)" : (isPower ? "rgba(56, 189, 248, 0.68)" : "rgba(52, 211, 153, 0.68)"),
        textColor: isSelected ? "#fffbeb" : (isPower ? "#e0f2fe" : "#d1fae5"),
        bgColor: isSelected ? "rgba(42, 26, 8, 0.94)" : "rgba(8, 20, 28, 0.9)",
      });
    }
    return;
  }
  const isSmelter = mod.active_smelter_hearth === true
    || mod.kind === "factory"
    || String(mod.factory_kind || "").toLowerCase().includes("smelter");
  const w = 26;
  const h = 19;
  const padW = w + 10;
  const padH = h + 8;
  withSpriteZoomTransform(context, pt, s, () => {

  if (isSmelter && typeof context.arc === "function" && typeof context.fill === "function") {
    const emberRadius = 21 + 2.4 * Math.sin((animationMs / 300) + idx);
    context.beginPath();
    context.arc(pt.x, pt.y + 1, emberRadius, 0, Math.PI * 2);
    context.fillStyle = isSelected ? "rgba(251, 191, 36, 0.24)" : "rgba(245, 158, 11, 0.16)";
    context.fill();
  }

  // Stepped slag/concrete industrial plinth pad
  context.fillStyle = "rgba(20, 18, 15, 0.72)";
  context.fillRect(pt.x - padW / 2, pt.y - padH / 2 + 1, padW, padH);
  context.strokeStyle = isSelected ? "rgba(251, 191, 36, 0.46)" : "rgba(217, 119, 6, 0.3)";
  context.lineWidth = 1;
  context.strokeRect(pt.x - padW / 2, pt.y - padH / 2 + 1, padW, padH);

  // Drop shadow & heavy foundry hull
  context.fillStyle = "rgba(3, 8, 12, 0.76)";
  context.fillRect(pt.x - w / 2 + 2, pt.y - h / 2 + 2, w, h);
  context.fillStyle = "#292524";
  context.fillRect(pt.x - w / 2, pt.y - h / 2, w, h);

  // Twin blast-stack chimneys + hot flue caps
  context.fillStyle = "#57534e";
  context.fillRect(pt.x + 1, pt.y - h / 2 - 7, 4.5, 7);
  context.fillRect(pt.x + 7, pt.y - h / 2 - 5, 4, 5);
  context.fillStyle = isSmelter ? "#fb923c" : "#78716c";
  context.fillRect(pt.x + 1, pt.y - h / 2 - 7, 4.5, 1.8);
  context.fillRect(pt.x + 7, pt.y - h / 2 - 5, 4, 1.6);

  if (isSmelter) {
    for (let puff = 0; puff < 4; puff += 1) {
      const cycle = (((animationMs / 1450) + 0.18 + puff * 0.25 + idx * 0.19) % 1);
      const stackX = puff % 2 === 0 ? pt.x + 3.2 : pt.x + 9;
      const puffX = stackX + (puff - 1.5) * 1.6 + cycle * 4.5;
      const puffY = pt.y - h / 2 - 9 - cycle * 14;
      const puffSize = 2.8 + cycle * 2.6;
      context.fillStyle = puff % 2 === 0
        ? `rgba(251, 191, 36, ${(0.44 * (1 - cycle * 0.65)).toFixed(2)})`
        : `rgba(226, 232, 240, ${(0.36 * (1 - cycle * 0.7)).toFixed(2)})`;
      context.fillRect(puffX - puffSize / 2, puffY - puffSize / 2, puffSize, puffSize);
    }
  }

  // Molten hearth core window + side power-bus cooling louvers
  context.fillStyle = "#ea580c";
  context.fillRect(pt.x - 9, pt.y - 3.5, 10, 7);
  context.fillStyle = "#fef08a";
  context.fillRect(pt.x - 7, pt.y - 1.8, 6, 3.6);
  context.fillStyle = "#38bdf8";
  context.fillRect(pt.x + 4, pt.y - 2, 5, 1.8);
  context.fillRect(pt.x + 4, pt.y + 1.5, 5, 1.8);

  context.strokeStyle = isSelected ? "#fbbf24" : (isHovered ? "#38bdf8" : "#f59e0b");
  context.lineWidth = isSelected || isHovered ? 2.1 : 1.5;
  context.strokeRect(pt.x - w / 2, pt.y - h / 2, w, h);

  if (zoomProfile.isCloseUp) drawFacilityBlueprintMicroDetail(context, mod, pt, zoomProfile.isBlueprint);
  if ((isSelected || isHovered) && typeof drawCornerBracketsFn === "function") {
    drawCornerBracketsFn(context, pt.x, pt.y, 18, 4.5, isSelected ? "#fde68a" : "#7dd3fc", 2);
  }
  });
  if (showLabel && typeof drawPillLabelFn === "function") {
    drawPillLabelFn(context, readableLabel, safeLabelX, Math.round(pt.y + (padH / 2 + 4) * s), {
      borderColor: isSelected ? "rgba(251, 191, 36, 0.88)" : "rgba(245, 158, 11, 0.56)",
      textColor: isSelected ? "#fffbeb" : "#fef3c7",
      bgColor: isSelected ? "rgba(42, 26, 8, 0.94)" : "rgba(15, 18, 22, 0.9)",
    });
  }
}

export function drawSubsurfaceGeodeHalo(context, location, point, animationMs) {
  const hasPocket = location?.subsurface_pocket_revealed === true
    || ((Number(location?.settled_landmark_stamp_bits) || 0) & 8) !== 0;
  if (!hasPocket || typeof context.lineTo !== "function") return;
  const r = 24 + 1.2 * Math.sin((animationMs / 520) + 1.1);
  if (typeof context.save === "function") context.save();
  if (typeof context.setLineDash === "function") context.setLineDash([4, 3]);
  context.beginPath();
  for (let side = 0; side < 6; side += 1) {
    const angle = (Math.PI / 3) * side - Math.PI / 6;
    const vx = point.x + Math.cos(angle) * r;
    const vy = point.y + Math.sin(angle) * r;
    if (side === 0) context.moveTo(vx, vy);
    else context.lineTo(vx, vy);
  }
  if (typeof context.closePath === "function") context.closePath();
  context.strokeStyle = "rgba(192, 132, 252, 0.62)";
  context.lineWidth = 1.4;
  context.stroke();
  if (typeof context.restore === "function") context.restore();
}

export function landmarkStampPalette(outlineGlyph) {
  if (outlineGlyph === "⬡") {
    return { bg: "rgba(26, 14, 38, 0.94)", border: "rgba(192, 132, 252, 0.85)", glyph: "#e9d5ff" };
  }
  if (outlineGlyph === "▦") {
    return { bg: "rgba(11, 24, 32, 0.94)", border: "rgba(56, 189, 248, 0.78)", glyph: "#bae6fd" };
  }
  if (outlineGlyph === "△") {
    return { bg: "rgba(42, 12, 16, 0.94)", border: "rgba(248, 113, 113, 0.86)", glyph: "#fecaca" };
  }
  return { bg: "rgba(28, 20, 10, 0.94)", border: "rgba(251, 191, 36, 0.82)", glyph: "#fde68a" };
}
