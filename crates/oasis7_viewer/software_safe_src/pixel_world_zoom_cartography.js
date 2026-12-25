import { isCinematicFocusModeActive } from "./pixel_world_cinematic_director.js";
// Pure Canvas2D world-locked multi-scale cartographic grid, wide-angle Macro
// planetary survey sector perimeter & quadrant holomap, true physical-scale
// micro-depot range rings with dynamic viewport-arc gauge docking, blueprint
// mid-tether range/compound callouts, and smart 1-click Fit-All camera framing.

import { formatChineseMaterialLabel, formatEnglishMaterialLabel } from "./pixel_world_bilingual_labels.js";
import { computeOrbitalSectorVitalSummary } from "./pixel_world_info_density.js";
import { computeCoordinateAxisTicks } from "./pixel_world_canvas_topology.js";
import { classifyFacilityVisualRole } from "./pixel_world_facility_hazards.js";
import { toCanvasPoint } from "./pixel_world_hotspot_projection.js";
import {
  resolveCanvasRightSafeLimit,
} from "./pixel_world_tactical_units.js";
import {
  isCanvasEntityWithinVisibleStage,
  resolveSemanticZoomProfile,
} from "./pixel_world_zoom_lod.js";

const SHORT_COMPOUND_BADGE = {
  iron_nickel_alloy: ["铁镍", "Fe-Ni"],
  water_ice: ["水冰", "H2O"],
  sulfide_ore: ["硫矿", "Sulfide"],
  rare_earth_oxide: ["稀土", "REE"],
  silicate_rock: ["硅岩", "SiO2"],
};

function formatShortCompoundBadge(kind, isZh) {
  const key = String(kind || "").trim().toLowerCase();
  const hit = SHORT_COMPOUND_BADGE[key];
  if (hit) return isZh ? hit[0] : hit[1];
  return isZh ? formatChineseMaterialLabel(key) : formatEnglishMaterialLabel(key);
}

function clamp(v, lo, hi) {
  return Math.max(lo, Math.min(hi, v));
}

function drawFallbackScreenGrid(context, width, height, cameraState) {
  const zoom = Math.max(0.5, Number(cameraState?.zoom) || 1);
  const panX = Number(cameraState?.pan_x_px) || 0;
  const panY = Number(cameraState?.pan_y_px) || 0;
  const gridStep = clamp(24 * zoom, 12, 96);
  const majorStep = gridStep * 4;
  const offX = ((panX % gridStep) + gridStep) % gridStep;
  const offY = ((panY % gridStep) + gridStep) % gridStep;

  context.strokeStyle = "rgba(99, 179, 255, 0.08)";
  context.lineWidth = 1;
  for (let x = offX; x <= width; x += gridStep) {
    context.beginPath();
    context.moveTo(x + 0.5, 0);
    context.lineTo(x + 0.5, height);
    context.stroke();
  }
  for (let y = offY; y <= height; y += gridStep) {
    context.beginPath();
    context.moveTo(0, y + 0.5);
    context.lineTo(width, y + 0.5);
    context.stroke();
  }

  const mOffX = ((panX % majorStep) + majorStep) % majorStep;
  const mOffY = ((panY % majorStep) + majorStep) % majorStep;
  context.strokeStyle = "rgba(110, 231, 183, 0.13)";
  for (let x = mOffX; x <= width; x += majorStep) {
    context.beginPath();
    context.moveTo(x + 0.5, 0);
    context.lineTo(x + 0.5, height);
    context.stroke();
  }
  for (let y = mOffY; y <= height; y += majorStep) {
    context.beginPath();
    context.moveTo(0, y + 0.5);
    context.lineTo(width, y + 0.5);
    context.stroke();
  }
}

export function drawWorldLockedCartographicGrid(
  context,
  renderState,
  width,
  height,
  cameraState,
) {
  const bounds = renderState?.world_bounds;
  const widthCm = Number(bounds?.width_cm ?? bounds?.widthCm);
  const depthCm = Number(bounds?.depth_cm ?? bounds?.depthCm);
  if (!Number.isFinite(widthCm) || !Number.isFinite(depthCm) || widthCm <= 0 || depthCm <= 0) {
    drawFallbackScreenGrid(context, width, height, cameraState);
    return { worldLocked: false, majorLines: 0, minorLines: 0, cadSubLines: 0 };
  }

  const profile = resolveSemanticZoomProfile(cameraState);
  const axisModel = computeCoordinateAxisTicks(bounds, width, height, cameraState, {});
  const majorStepXCm = axisModel?.stepCm || Math.max(100_000, Math.round(widthCm / 5));
  const majorStepYCm = depthCm <= widthCm * 0.65
    ? Math.max(1000, Math.round(majorStepXCm / 2))
    : majorStepXCm;

  const p0 = toCanvasPoint({ x_cm: 0, y_cm: 0 }, bounds, width, height, cameraState);
  const pStep = toCanvasPoint(
    { x_cm: majorStepXCm, y_cm: majorStepYCm },
    bounds,
    width,
    height,
    cameraState,
  );
  if (!p0 || !pStep) {
    drawFallbackScreenGrid(context, width, height, cameraState);
    return { worldLocked: false, majorLines: 0, minorLines: 0, cadSubLines: 0 };
  }

  const majorStepXPx = Math.abs(pStep.x - p0.x);
  const majorStepYPx = Math.abs(pStep.y - p0.y);
  if (!(majorStepXPx >= 24 && majorStepYPx >= 24)) {
    drawFallbackScreenGrid(context, width, height, cameraState);
    return { worldLocked: false, majorLines: 0, minorLines: 0, cadSubLines: 0 };
  }

  const emitGridPass = (stepX, stepY, strokeStyle, lineWidth = 1) => {
    if (!(stepX >= 11 && stepY >= 11)) return 0;
    let count = 0;
    const startX = p0.x - Math.ceil(p0.x / stepX) * stepX;
    const startY = p0.y - Math.ceil(p0.y / stepY) * stepY;
    context.strokeStyle = strokeStyle;
    context.lineWidth = lineWidth;
    context.beginPath();
    for (let x = startX; x <= width + 1; x += stepX) {
      if (x < -1) continue;
      const rx = Math.round(x) + 0.5;
      context.moveTo(rx, 0);
      context.lineTo(rx, height);
      count += 1;
    }
    for (let y = startY; y <= height + 1; y += stepY) {
      if (y < -1) continue;
      const ry = Math.round(y) + 0.5;
      context.moveTo(0, ry);
      context.lineTo(width, ry);
      count += 1;
    }
    context.stroke();
    return count;
  };

  const cine = isCinematicFocusModeActive(renderState);

  // 1. Fine CAD sub-kilometer cells (1/8 major step) in Close-Up & Blueprint
  let cadSubLines = 0;
  if (profile.isCloseUp) {
    cadSubLines = emitGridPass(
      majorStepXPx / 8,
      majorStepYPx / 8,
      cine
        ? (profile.isBlueprint ? "rgba(56, 189, 248, 0.036)" : "rgba(56, 189, 248, 0.022)")
        : (profile.isBlueprint ? "rgba(56, 189, 248, 0.078)" : "rgba(56, 189, 248, 0.048)"),
      0.8,
    );
  }

  // 2. Minor tactical survey cells (1/4 major step)
  const minorLines = emitGridPass(
    majorStepXPx / 4,
    majorStepYPx / 4,
    cine ? "rgba(99, 179, 255, 0.036)" : "rgba(99, 179, 255, 0.082)",
    1,
  );

  // 3. Major world-kilometer grid lines aligned 1:1 with Top X / Left Y kilometer ticks
  const majorLines = emitGridPass(
    majorStepXPx,
    majorStepYPx,
    cine ? "rgba(110, 231, 183, 0.068)" : "rgba(110, 231, 183, 0.14)",
    1,
  );

  // 4. World-locked survey fiducial crosshairs (+) at major kilometer intersections
  const startMajorX = p0.x - Math.ceil(p0.x / majorStepXPx) * majorStepXPx;
  const startMajorY = p0.y - Math.ceil(p0.y / majorStepYPx) * majorStepYPx;
  context.strokeStyle = cine ? "rgba(125, 211, 252, 0.12)" : "rgba(125, 211, 252, 0.25)";
  context.lineWidth = 1;
  context.beginPath();
  for (let x = startMajorX; x <= width + 1; x += majorStepXPx) {
    if (x < 0 || x > width) continue;
    const rx = Math.round(x) + 0.5;
    for (let y = startMajorY; y <= height + 1; y += majorStepYPx) {
      if (y < 0 || y > height) continue;
      const ry = Math.round(y) + 0.5;
      context.moveTo(rx - 3.5, ry);
      context.lineTo(rx + 3.5, ry);
      context.moveTo(rx, ry - 3.5);
      context.lineTo(rx, ry + 3.5);
    }
  }
  context.stroke();

  return { worldLocked: true, majorLines, minorLines, cadSubLines };
}

export function drawMacroPlanetarySectorFrame(
  context,
  renderState,
  width,
  height,
  cameraState,
  isZh,
) {
  const zoom = clamp(Number(cameraState?.zoom) || 1, 0.5, 3.5);
  const bounds = renderState?.world_bounds;
  if (zoom >= 0.94 || !bounds || typeof context.fillRect !== "function") {
    return false;
  }

  const widthCm = Number(bounds.width_cm ?? bounds.widthCm);
  const depthCm = Number(bounds.depth_cm ?? bounds.depthCm);
  if (!Number.isFinite(widthCm) || !Number.isFinite(depthCm) || widthCm <= 0 || depthCm <= 0) {
    return false;
  }

  const tl = toCanvasPoint({ x_cm: 0, y_cm: 0 }, bounds, width, height, cameraState);
  const br = toCanvasPoint({ x_cm: widthCm, y_cm: depthCm }, bounds, width, height, cameraState);
  if (!tl || !br) return false;

  const pad = 16;
  const left = Math.round(tl.x - pad);
  const top = Math.round(tl.y - pad);
  const right = Math.round(br.x + pad);
  const bottom = Math.round(br.y + pad);
  const frameW = right - left;
  const frameH = bottom - top;
  if (frameW < 140 || frameH < 90) return false;

  if (typeof context.save === "function") context.save();

  // 1. Subtle deep-space matte mask outside the active planetary survey sector
  context.fillStyle = "rgba(2, 6, 12, 0.44)";
  if (top > 0) context.fillRect(0, 0, width, Math.min(height, top));
  if (bottom < height) context.fillRect(0, Math.max(0, bottom), width, height - Math.max(0, bottom));
  const midTop = Math.max(0, top);
  const midH = Math.max(0, Math.min(height, bottom) - midTop);
  if (midH > 0 && left > 0) context.fillRect(0, midTop, Math.min(width, left), midH);
  if (midH > 0 && right < width) context.fillRect(Math.max(0, right), midTop, width - Math.max(0, right), midH);

  // 2. Planetary survey sector perimeter border & chamfered corner brackets
  if (typeof context.strokeRect === "function") {
    context.strokeStyle = "rgba(94, 234, 212, 0.34)";
    context.lineWidth = 1.25;
    context.strokeRect(left + 0.5, top + 0.5, frameW - 1, frameH - 1);
    context.strokeStyle = "rgba(56, 189, 248, 0.14)";
    context.lineWidth = 1;
    context.strokeRect(left - 3.5, top - 3.5, frameW + 7, frameH + 7);
  }

  if (typeof context.moveTo === "function" && typeof context.lineTo === "function") {
    const arm = 14;
    context.strokeStyle = "#5eead4";
    context.lineWidth = 2;
    context.beginPath();
    for (const [cx, cy, sx, sy] of [
      [left, top, 1, 1],
      [right, top, -1, 1],
      [left, bottom, 1, -1],
      [right, bottom, -1, -1],
    ]) {
      context.moveTo(cx + sx * arm, cy);
      context.lineTo(cx, cy);
      context.lineTo(cx, cy + sy * arm);
    }
    context.stroke();

    // 3. Meridian & Equator strategic quadrant dividers (A1/A2/B1/B2)
    const midX = Math.round((tl.x + br.x) / 2) + 0.5;
    const midY = Math.round((tl.y + br.y) / 2) + 0.5;
    if (typeof context.setLineDash === "function") context.setLineDash([5, 5]);
    context.strokeStyle = "rgba(94, 234, 212, 0.2)";
    context.lineWidth = 1;
    context.beginPath();
    context.moveTo(midX, top + 6);
    context.lineTo(midX, bottom - 6);
    context.moveTo(left + 6, midY);
    context.lineTo(right - 6, midY);
    context.stroke();
    if (typeof context.setLineDash === "function") context.setLineDash([]);
  }

  // 4. Quadrant watermarks & orbital survey dimension header/footer plaques
  if (typeof context.fillText === "function" && frameW >= 260 && frameH >= 150) {
    context.font = "600 10px 'JetBrains Mono', 'Noto Sans SC', system-ui, monospace";
    context.fillStyle = "rgba(148, 163, 184, 0.56)";
    context.textBaseline = "top";
    context.textAlign = "left";
    context.fillText(isZh ? "A1 · 西北扇区" : "SECTOR A1 · NW", left + 10, top + 8);
    context.textAlign = "right";
    context.fillText(isZh ? "A2 · 东北扇区" : "SECTOR A2 · NE", right - 10, top + 8);
    context.textBaseline = "bottom";
    context.textAlign = "left";
    context.fillText(isZh ? "B1 · 西南扇区" : "SECTOR B1 · SW", left + 10, bottom - 8);
    context.textAlign = "right";
    context.fillText(isZh ? "B2 · 东南扇区" : "SECTOR B2 · SE", right - 10, bottom - 8);

    const widthKm = (widthCm / 100_000).toFixed(0);
    const depthKm = (depthCm / 100_000).toFixed(0);
    const headerText = isZh
      ? `⬡ 0, 0 km · 行星测绘总览扇区`
      : `⬡ 0, 0 km · PLANETARY SURVEY SECTOR`;
    const footerText = isZh
      ? `${widthKm} × ${depthKm} km · 全域战略棋盘`
      : `${widthKm} × ${depthKm} km · ORBITAL HOLOMAP`;

    context.font = "600 10px 'JetBrains Mono', 'Noto Sans SC', system-ui, monospace";
    if (top >= 36) {
      context.fillStyle = "rgba(94, 234, 212, 0.84)";
      context.textAlign = "left";
      context.textBaseline = "bottom";
      context.fillText(headerText, Math.max(24, left), top - 7);
      const vitalHeader = computeOrbitalSectorVitalSummary(renderState, isZh);
      if (vitalHeader && frameW >= 360) {
        context.fillStyle = "rgba(186, 230, 253, 0.86)";
        context.textAlign = "right";
        context.fillText(vitalHeader, Math.min(width - 24, right), top - 7);
      }
    }
    if (bottom <= height - 30) {
      context.fillStyle = "rgba(125, 211, 252, 0.82)";
      context.textAlign = "right";
      context.textBaseline = "top";
      context.fillText(footerText, Math.min(width - 24, right), bottom + 8);
    }
  }

  if (typeof context.restore === "function") context.restore();
  return true;
}

export function computeWorldProjectedRadiusPx(
  centerPos,
  radiusCm,
  worldBounds,
  width,
  height,
  cameraState,
) {
  if (!centerPos || !worldBounds || !(Number(radiusCm) > 0)) return 24;
  const centerPt = toCanvasPoint(centerPos, worldBounds, width, height, cameraState);
  const edgePt = toCanvasPoint(
    {
      x_cm: Number(centerPos.x_cm) + Number(radiusCm),
      y_cm: Number(centerPos.y_cm),
      z_cm: Number(centerPos.z_cm) || 0,
    },
    worldBounds,
    width,
    height,
    cameraState,
  );
  if (!centerPt || !edgePt) return 24;
  const rawPx = Math.abs(edgePt.x - centerPt.x);
  return clamp(rawPx, 18, Math.max(width, height) * 2.2);
}

export function resolveDepotPerimeterGaugeAnchor(
  pt,
  radiusPx,
  width,
  height,
  rightSafeLimit = null,
  topSafeLimit = 122,
) {
  if (!pt) return null;
  const safeRight = (rightSafeLimit ?? resolveCanvasRightSafeLimit(width)) - 58;
  const safeLeft = 68;
  const safeBottom = height - 96;

  const crestY = pt.y - radiusPx - 10;
  if (crestY >= topSafeLimit && crestY <= safeBottom && pt.x >= safeLeft && pt.x <= safeRight) {
    return { x: Math.round(pt.x), y: Math.round(crestY), angle: -Math.PI / 2, onArc: false };
  }

  // Sweep candidate angles from top crest outward along upper & lateral arcs
  // to dock the capacity gauge directly onto the highest visible arc segment.
  const degCandidates = [
    -75, -105, -60, -120, -45, -135, -32, -148, -18, -162, 0, 180, 22, 158, 40, 140,
  ];
  for (const deg of degCandidates) {
    const rad = (deg * Math.PI) / 180;
    const ax = pt.x + Math.cos(rad) * radiusPx;
    const ay = pt.y + Math.sin(rad) * radiusPx - 10;
    if (ax >= safeLeft && ax <= safeRight && ay >= topSafeLimit && ay <= safeBottom) {
      return { x: Math.round(ax), y: Math.round(ay), angle: rad, onArc: true };
    }
  }
  return null;
}

export function drawDepotRangeGraduations(context, pt, radiusPx, degraded, zoomProfile) {
  if (!zoomProfile?.isCloseUp || !pt || radiusPx < 95) return;
  if (typeof context.moveTo !== "function" || typeof context.lineTo !== "function") return;
  const stepDeg = zoomProfile.isBlueprint ? 15 : 30;
  context.strokeStyle = degraded ? "rgba(251, 146, 60, 0.44)" : "rgba(110, 231, 183, 0.36)";
  context.lineWidth = 1;
  context.beginPath();
  for (let deg = 0; deg < 360; deg += stepDeg) {
    const rad = (deg * Math.PI) / 180;
    const isCardinal = deg % 90 === 0;
    const tickLen = isCardinal ? 7 : 4;
    const cos = Math.cos(rad);
    const sin = Math.sin(rad);
    context.moveTo(pt.x + cos * (radiusPx - tickLen), pt.y + sin * (radiusPx - tickLen));
    context.lineTo(pt.x + cos * (radiusPx + 1.5), pt.y + sin * (radiusPx + 1.5));
  }
  context.stroke();
}

function formatTetherKm(posA, posB) {
  if (!posA || !posB) return "";
  const meters = Math.hypot(
    Number(posB.x_cm) - Number(posA.x_cm),
    Number(posB.y_cm) - Number(posA.y_cm),
  ) / 100;
  if (!(meters >= 50)) return "";
  return meters >= 1000
    ? `${(meters / 1000).toFixed(1).replace(/\.0$/, "")} km`
    : `${Math.round(meters)} m`;
}

export function drawBlueprintTetherRangeCallouts(
  context,
  renderState,
  width,
  height,
  cameraState,
  isZh,
  drawPillLabelFn,
  options = {},
) {
  const suppressVisibleEndpoints = options.suppressVisibleEndpoints === true;
  const profile = resolveSemanticZoomProfile(cameraState);
  const bounds = renderState?.world_bounds;
  if (!profile.isCloseUp || profile.zoom < 1.85 || !bounds || typeof drawPillLabelFn !== "function") {
    return 0;
  }

  const locations = renderState?.locations || [];
  const rightSafe = resolveCanvasRightSafeLimit(width);
  let count = 0;

  // 1. Mineral-to-hub extraction conduit distance & compound spec badges
  for (const patch of (renderState?.fragment_terrain || []).slice(0, 16)) {
    if (!patch?.location_id || !patch?.pos) continue;
    const hub = locations.find((l) => l?.id === patch.location_id);
    if (!hub?.pos) continue;
    const patchPt = toCanvasPoint(patch.pos, bounds, width, height, cameraState);
    const hubPt = toCanvasPoint(hub.pos, bounds, width, height, cameraState);
    if (!patchPt || !hubPt) continue;
    const spanPx = Math.hypot(hubPt.x - patchPt.x, hubPt.y - patchPt.y);
    if (spanPx < 175 || spanPx > width * 0.62 * Math.max(1, profile.zoom)) continue;
    if (suppressVisibleEndpoints && isCanvasEntityWithinVisibleStage(patchPt, width, height, rightSafe, 20)) continue;

    const midPt = {
      x: Math.round(hubPt.x + (patchPt.x - hubPt.x) * 0.52),
      y: Math.round(hubPt.y + (patchPt.y - hubPt.y) * 0.52),
    };
    if (!isCanvasEntityWithinVisibleStage(midPt, width, height, rightSafe, 48)) continue;
    const dist = formatTetherKm(hub.pos, patch.pos);
    const compound = formatShortCompoundBadge(patch.dominant_compound, isZh);
    const tag = [dist, compound].filter(Boolean).join(" · ");
    if (!tag) continue;
    drawPillLabelFn(context, tag, midPt.x, midPt.y - 8, {
      borderColor: "rgba(125, 211, 252, 0.48)",
      textColor: "#bae6fd",
      bgColor: "rgba(6, 16, 26, 0.88)",
      compactSubPlate: true,
    });
    count += 1;
  }

  // 2. Facility-to-hub power/feedstock conduit distance spec badges
  for (const mod of (renderState?.module_visual_entities || []).slice(0, 12)) {
    const modPos = mod?.pos || mod?.anchor?.data?.pos;
    const hubId = mod?.location_id || mod?.anchor?.data?.location_id;
    const hub = hubId ? locations.find((l) => l?.id === hubId) : null;
    if (!modPos || !hub?.pos) continue;
    const modPt = toCanvasPoint(modPos, bounds, width, height, cameraState);
    const hubPt = toCanvasPoint(hub.pos, bounds, width, height, cameraState);
    if (!modPt || !hubPt) continue;
    const spanPx = Math.hypot(hubPt.x - modPt.x, hubPt.y - modPt.y);
    if (spanPx < 185) continue;
    if (suppressVisibleEndpoints && isCanvasEntityWithinVisibleStage(modPt, width, height, rightSafe, 20)) continue;

    const midPt = {
      x: Math.round(hubPt.x + (modPt.x - hubPt.x) * 0.5),
      y: Math.round(hubPt.y + (modPt.y - hubPt.y) * 0.5),
    };
    if (!isCanvasEntityWithinVisibleStage(midPt, width, height, rightSafe, 48)) continue;
    const dist = formatTetherKm(hub.pos, modPos);
    if (!dist) continue;
    const role = classifyFacilityVisualRole(mod);
    const glyph = role === "power_array" ? "⚡" : role === "beacon_relay" ? "📡" : "🔥";
    drawPillLabelFn(context, `${glyph} ${dist}`, midPt.x, midPt.y - 8, {
      borderColor: role === "power_array" ? "rgba(56, 189, 248, 0.5)" : role === "beacon_relay" ? "rgba(52, 211, 153, 0.5)" : "rgba(251, 191, 36, 0.52)",
      textColor: role === "power_array" ? "#bae6fd" : role === "beacon_relay" ? "#a7f3d0" : "#fde68a",
      bgColor: "rgba(6, 16, 24, 0.88)",
      compactSubPlate: true,
    });
    count += 1;
  }

  return count;
}

export function computeAutoFitWorldCamera(
  renderState,
  width,
  height,
  rightSafeLimit = null,
) {
  const bounds = renderState?.world_bounds;
  if (!bounds || !(width > 120 && height > 120)) {
    return { zoom: 1, pan_x_px: 0, pan_y_px: 0 };
  }

  const pts = [];
  const collect = (pos) => {
    if (!pos) return;
    const pt = toCanvasPoint(pos, bounds, width, height, { zoom: 1, pan_x_px: 0, pan_y_px: 0 });
    if (pt && Number.isFinite(pt.x) && Number.isFinite(pt.y)) pts.push(pt);
  };
  for (const loc of renderState?.locations || []) collect(loc?.pos);
  for (const ag of renderState?.agents || []) collect(ag?.pos);
  for (const mod of renderState?.module_visual_entities || []) collect(mod?.pos || mod?.anchor?.data?.pos);
  for (const frag of (renderState?.fragment_terrain || []).slice(0, 24)) collect(frag?.pos);

  if (pts.length < 2) {
    return { zoom: 1, pan_x_px: 0, pan_y_px: 0 };
  }

  let minX = Infinity;
  let maxX = -Infinity;
  let minY = Infinity;
  let maxY = -Infinity;
  for (const p of pts) {
    if (p.x < minX) minX = p.x;
    if (p.x > maxX) maxX = p.x;
    if (p.y < minY) minY = p.y;
    if (p.y > maxY) maxY = p.y;
  }

  const doc = typeof document !== "undefined" ? document : null;
  const focusActive = doc?.body?.classList?.contains?.("pixel-world-focus-active") === true;
  const decisionArea = !focusActive ? doc?.getElementById?.("viewer-decision-area") : null;
  const hasBottomDecisionHud = Boolean(
    decisionArea && (decisionArea.getBoundingClientRect?.()?.height || 0) > 120,
  );

  const safeLeft = 92;
  const safeRight = Math.max(safeLeft + 180, (rightSafeLimit ?? resolveCanvasRightSafeLimit(width)) - 64);
  const safeTop = focusActive ? 142 : 114;
  const safeBottom = Math.max(
    safeTop + 140,
    hasBottomDecisionHud ? Math.round(height * 0.6) : height - 108,
  );

  const availW = safeRight - safeLeft;
  const availH = safeBottom - safeTop;
  const spanW = Math.max(96, (maxX - minX) + 96);
  const spanH = Math.max(72, (maxY - minY) + 84);
  const fitZoom = Number(clamp(Math.min(availW / spanW, availH / spanH), 0.54, 1.85).toFixed(3));

  const midBaseX = (minX + maxX) / 2;
  const midBaseY = (minY + maxY) / 2;
  const zoomedMidX = width / 2 + (midBaseX - width / 2) * fitZoom;
  const zoomedMidY = height / 2 + (midBaseY - height / 2) * fitZoom;
  const targetCenterX = (safeLeft + safeRight) / 2;
  const targetCenterY = (safeTop + safeBottom) / 2;

  return {
    zoom: fitZoom,
    pan_x_px: Math.round(targetCenterX - zoomedMidX),
    pan_y_px: Math.round(targetCenterY - zoomedMidY),
  };
}
