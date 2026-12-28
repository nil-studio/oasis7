import { isPixelWorldFacilityKind } from "./pixel_world_identity.js";
// Pure Canvas2D planetary topographical elevation contours, ambient sector
// illumination, world-locked survey fiducial crosshairs, beveled glassmorphic
// telemetry capsules, dual-rail logistics conduits, 12-segment orbital depot
// capacity gauges, and holographic target lock reticles with responder vectors.

import {
  resolveBeaconOrCrisisWorldPos,
  resolveEffectiveSiteBeacons,
} from "./pixel_world_beacons_crises.js";
import { toCanvasPoint } from "./pixel_world_hotspot_projection.js";
import { resolveSemanticZoomProfile } from "./pixel_world_zoom_lod.js";
import { resolveLocationDepotRecord } from "./pixel_world_tactical_units.js";

function clamp(v, lo, hi) {
  return Math.max(lo, Math.min(hi, v));
}

function hashSeed(id) {
  const s = String(id || "0");
  let h = 2166136261;
  for (let i = 0; i < s.length; i += 1) {
    h ^= s.charCodeAt(i);
    h = Math.imul(h, 16777619);
  }
  return Math.abs(h);
}

export function seedSpriteBodyObstacles(renderState, width, height, cameraState) {
  const bounds = renderState?.world_bounds;
  if (!bounds) return [];
  const s = resolveSemanticZoomProfile(cameraState).spriteScale;
  const rects = [];
  const pushBox = (pt, rx, ry) => {
    if (!pt || pt.x < -40 || pt.x > width + 40 || pt.y < -40 || pt.y > height + 40) return;
    rects.push({
      isSpriteBody: true,
      left: Math.round(pt.x - rx * s),
      top: Math.round(pt.y - ry * s),
      right: Math.round(pt.x + rx * s),
      bottom: Math.round(pt.y + ry * s),
    });
  };

  for (const loc of renderState?.locations || []) {
    pushBox(toCanvasPoint(loc?.pos, bounds, width, height, cameraState), 21, 18);
  }
  for (const mod of renderState?.module_visual_entities || []) {
    const pos = mod?.pos || mod?.anchor?.data?.pos;
    pushBox(toCanvasPoint(pos, bounds, width, height, cameraState), 16, 15);
  }
  for (const ag of renderState?.agents || []) {
    pushBox(toCanvasPoint(ag?.pos, bounds, width, height, cameraState), 15, 15);
  }
  for (const bcn of resolveEffectiveSiteBeacons(renderState)) {
    pushBox(toCanvasPoint(bcn?.pos, bounds, width, height, cameraState), 12, 12);
  }
  for (const hs of (renderState?.visual_hotspots || []).slice(0, 12)) {
    pushBox(toCanvasPoint(hs?.pos, bounds, width, height, cameraState), 12, 12);
  }
  for (const patch of (renderState?.fragment_terrain || []).slice(0, 24)) {
    pushBox(toCanvasPoint(patch?.pos, bounds, width, height, cameraState), 16, 16);
  }
  const focusActive = typeof document !== "undefined" && document.body?.classList?.contains?.("pixel-world-focus-active") === true;
  if (!focusActive && width >= 960) {
    rects.push({ isSpriteBody: true, left: width - 238, top: 62, right: width, bottom: 186 });
  }
  return rects;
}

function drawTopographicContourRing(
  context,
  cx,
  cy,
  baseRadius,
  seed,
  strokeStyle,
  lineWidth = 1,
  elevationTag = "",
) {
  if (typeof context.moveTo !== "function" || typeof context.lineTo !== "function") return;
  // Zoom-adaptive high-subdivision isolines eliminate 20-gon polygon faceting at Close-Up/Blueprint zoom
  const steps = baseRadius >= 150 ? 64 : baseRadius >= 85 ? 52 : 36;
  const phaseA = (seed % 360) * (Math.PI / 180);
  const phaseB = ((seed >> 4) % 360) * (Math.PI / 180);
  let tagPt = null;
  const tagIdx = Math.round(steps * 0.14);
  context.beginPath();
  for (let i = 0; i <= steps; i += 1) {
    const theta = (i / steps) * Math.PI * 2;
    const mod = 1
      + 0.105 * Math.sin(theta * 2 + phaseA)
      + 0.062 * Math.cos(theta * 3 - phaseB)
      + 0.032 * Math.sin(theta * 5 + phaseA * 0.5);
    const rx = baseRadius * mod * 1.18;
    const ry = baseRadius * mod * 0.86;
    const px = cx + Math.cos(theta) * rx;
    const py = cy + Math.sin(theta) * ry;
    if (i === 0) context.moveTo(px, py);
    else context.lineTo(px, py);
    if (i === tagIdx) tagPt = { x: px, y: py };
  }
  if (typeof context.closePath === "function") context.closePath();
  context.strokeStyle = strokeStyle;
  context.lineWidth = lineWidth;
  context.stroke();

  if (elevationTag && tagPt && typeof context.fillText === "function") {
    context.font = "600 8.8px 'JetBrains Mono', monospace";
    context.fillStyle = "rgba(148, 163, 184, 0.34)";
    context.textAlign = "left";
    context.textBaseline = "middle";
    context.fillText(elevationTag, Math.round(tagPt.x + 3), Math.round(tagPt.y - 2));
  }
}

export function drawSurveyGridFiducials(context, width, height, cameraState, alpha = 0.24) {
  if (typeof context.moveTo !== "function" || typeof context.lineTo !== "function") return;
  const zoom = Math.max(0.5, Number(cameraState?.zoom) || 1);
  const panX = Number(cameraState?.pan_x_px) || 0;
  const panY = Number(cameraState?.pan_y_px) || 0;
  const gridStep = clamp(24 * zoom, 14, 72);
  const majorStep = gridStep * 4;
  const majorOffX = ((panX % majorStep) + majorStep) % majorStep;
  const majorOffY = ((panY % majorStep) + majorStep) % majorStep;

  context.strokeStyle = `rgba(125, 211, 252, ${alpha})`;
  context.lineWidth = 1;
  context.beginPath();
  for (let x = majorOffX; x <= width; x += majorStep) {
    for (let y = majorOffY; y <= height; y += majorStep) {
      context.moveTo(x - 3.5, y + 0.5);
      context.lineTo(x + 4.5, y + 0.5);
      context.moveTo(x + 0.5, y - 3.5);
      context.lineTo(x + 0.5, y + 4.5);
    }
  }
  context.stroke();
}

export function drawPlanetaryAtmosphereAndContours(
  context,
  renderState,
  width,
  height,
  cameraState,
) {
  if (typeof context.createLinearGradient === "function") {
    const bg = context.createLinearGradient(0, 0, width * 0.38, height);
    bg.addColorStop(0, "#040a12");
    bg.addColorStop(0.48, "#091724");
    bg.addColorStop(1, "#040910");
    context.fillStyle = bg;
  } else {
    context.fillStyle = "#09131b";
  }
  context.fillRect(0, 0, width, height);

  const bounds = renderState?.world_bounds;
  if (!bounds) return;
  const zoom = clamp(Number(cameraState?.zoom) || 1, 0.5, 3.5);
  const showElevIndex = zoom >= 1.55;

  if (typeof context.save === "function") context.save();

  if (zoom >= 1.15) {
    drawSurveyGridFiducials(context, width, height, cameraState, zoom >= 1.8 ? 0.17 : 0.12);
  }

  // Ambient sector light pools & smooth planetary topographic isolines anchored to world hubs
  for (const loc of renderState?.locations || []) {
    const pt = toCanvasPoint(loc?.pos, bounds, width, height, cameraState);
    if (!pt) continue;
    const seed = hashSeed(loc.id);
    const depot = resolveLocationDepotRecord(loc, renderState);
    const degraded = Boolean(depot?.degraded);
    const isHearth = loc.active_smelter_hearth === true;

    if (typeof context.createRadialGradient === "function" && typeof context.arc === "function") {
      const poolR = clamp(154 * Math.sqrt(zoom), 90, 265);
      const grad = context.createRadialGradient(pt.x, pt.y, 8, pt.x, pt.y, poolR);
      if (degraded) {
        grad.addColorStop(0, "rgba(251, 146, 60, 0.15)");
        grad.addColorStop(0.55, "rgba(180, 83, 9, 0.05)");
      } else if (isHearth) {
        grad.addColorStop(0, "rgba(52, 211, 153, 0.14)");
        grad.addColorStop(0.55, "rgba(14, 116, 144, 0.055)");
      } else {
        grad.addColorStop(0, "rgba(56, 189, 248, 0.12)");
        grad.addColorStop(0.55, "rgba(15, 118, 110, 0.045)");
      }
      grad.addColorStop(1, "rgba(4, 10, 18, 0)");
      context.fillStyle = grad;
      context.beginPath();
      context.arc(pt.x, pt.y, poolR, 0, Math.PI * 2);
      context.fill();
    }

    const r1 = 44 * zoom;
    const r2 = 76 * zoom;
    const r3 = 114 * zoom;
    const cMain = degraded ? "rgba(251, 146, 60, 0.13)" : "rgba(94, 234, 212, 0.12)";
    const cOuter = degraded ? "rgba(251, 146, 60, 0.07)" : "rgba(125, 211, 252, 0.07)";
    const baseElev = 80 + ((seed % 5) * 20);
    drawTopographicContourRing(context, pt.x, pt.y, r1, seed, cMain, 1.05, showElevIndex ? `+${baseElev + 40}m` : "");
    drawTopographicContourRing(context, pt.x, pt.y, r2, seed + 19, cOuter, 0.92, showElevIndex ? `+${baseElev}m` : "");
    drawTopographicContourRing(context, pt.x, pt.y, r3, seed + 47, "rgba(148, 163, 184, 0.05)", 0.82);
  }

  // Mineral ridge elevation contours & subtle ore luminescence
  for (const patch of (renderState?.fragment_terrain || []).slice(0, 18)) {
    const pt = toCanvasPoint(patch?.pos, bounds, width, height, cameraState);
    if (!pt) continue;
    const seed = hashSeed(patch.id);
    const [r, g, b] = Array.isArray(patch.color) ? patch.color : [125, 211, 252];
    if (typeof context.createRadialGradient === "function" && typeof context.arc === "function") {
      const glowR = clamp(56 * Math.sqrt(zoom), 34, 96);
      const grad = context.createRadialGradient(pt.x, pt.y, 4, pt.x, pt.y, glowR);
      grad.addColorStop(0, `rgba(${r}, ${g}, ${b}, 0.15)`);
      grad.addColorStop(1, "rgba(4, 10, 18, 0)");
      context.fillStyle = grad;
      context.beginPath();
      context.arc(pt.x, pt.y, glowR, 0, Math.PI * 2);
      context.fill();
    }
    drawTopographicContourRing(context, pt.x, pt.y, 28 * zoom, seed, `rgba(${r}, ${g}, ${b}, 0.135)`, 0.92);
    drawTopographicContourRing(context, pt.x, pt.y, 46 * zoom, seed + 31, `rgba(${r}, ${g}, ${b}, 0.07)`, 0.8);
  }

  // Subtle peripheral optical vignette framing HUD overlays
  if (typeof context.createRadialGradient === "function") {
    const cx = width * 0.5;
    const cy = height * 0.48;
    const outer = Math.max(width, height) * 0.74;
    const vig = context.createRadialGradient(cx, cy, outer * 0.46, cx, cy, outer);
    vig.addColorStop(0, "rgba(3, 7, 12, 0)");
    vig.addColorStop(1, "rgba(2, 6, 11, 0.46)");
    context.fillStyle = vig;
    context.fillRect(0, 0, width, height);
  }

  if (typeof context.restore === "function") context.restore();
}

function traceChamferedRect(context, x, y, w, h, cut = 3.5) {
  context.beginPath();
  context.moveTo(x + cut, y);
  context.lineTo(x + w - cut, y);
  context.lineTo(x + w, y + cut);
  context.lineTo(x + w, y + h - cut);
  context.lineTo(x + w - cut, y + h);
  context.lineTo(x + cut, y + h);
  context.lineTo(x, y + h - cut);
  context.lineTo(x, y + cut);
  if (typeof context.closePath === "function") context.closePath();
}

export function drawBeveledTelemetryPill(
  context,
  label,
  slot,
  boxW,
  boxH,
  { borderColor, textColor, bgColor },
) {
  const canPolygon = typeof context.moveTo === "function"
    && typeof context.lineTo === "function"
    && typeof context.fill === "function"
    && typeof context.closePath === "function";

  if (!canPolygon) {
    context.fillStyle = bgColor;
    context.fillRect(slot.left, slot.top, boxW, boxH);
    context.strokeStyle = borderColor;
    context.lineWidth = 1;
    context.strokeRect(slot.left + 0.5, slot.top + 0.5, boxW - 1, boxH - 1);
  } else {
    // Contact shadow lifting capsule off background terrain & corridors
    context.fillStyle = "rgba(2, 6, 13, 0.62)";
    traceChamferedRect(context, slot.left + 1, slot.top + 2, boxW, boxH, 3.5);
    context.fill();

    // Glassmorphic subtle vertical sheen fill
    traceChamferedRect(context, slot.left, slot.top, boxW, boxH, 3.5);
    if (typeof context.createLinearGradient === "function" && String(bgColor).includes("8, 15, 13")) {
      const grad = context.createLinearGradient(slot.left, slot.top, slot.left, slot.top + boxH);
      grad.addColorStop(0, "rgba(13, 28, 38, 0.92)");
      grad.addColorStop(1, "rgba(6, 13, 20, 0.94)");
      context.fillStyle = grad;
    } else {
      context.fillStyle = bgColor;
    }
    context.fill();

    // Semantic left accent bar inside bevel + top inner specular highlight
    context.fillStyle = borderColor;
    context.fillRect(slot.left + 1.5, slot.top + 3.5, 2.2, Math.max(4, boxH - 7));
    context.fillStyle = "rgba(255, 255, 255, 0.15)";
    context.fillRect(slot.left + 4.5, slot.top + 1, Math.max(4, boxW - 9), 1);

    // Outer precision chamfer border
    context.strokeStyle = borderColor;
    context.lineWidth = 1.08;
    traceChamferedRect(context, slot.left + 0.5, slot.top + 0.5, boxW - 1, boxH - 1, 3.5);
    context.stroke();
  }

  context.fillStyle = textColor;
  context.textAlign = "center";
  context.textBaseline = "middle";
  context.fillText(label, slot.centerX + 1, slot.top + boxH / 2 + 0.5);
}

export function drawDualRailCorridorGuide(
  context,
  fromPt,
  toPt,
  { blocked = false, degraded = false, associated = false, animationMs = 0, spriteScale = 1 } = {},
) {
  if (!fromPt || !toPt || typeof context.moveTo !== "function") return;
  const dx = toPt.x - fromPt.x;
  const dy = toPt.y - fromPt.y;
  const span = Math.hypot(dx, dy);
  if (span < 48) return;
  const ux = dx / span;
  const uy = dy / span;
  const nx = -uy;
  const ny = ux;
  const rs = clamp(Number(spriteScale) || 1, 0.72, 1.6);
  const trim = Math.min(span * 0.34, 19 * rs);
  const sx = fromPt.x + ux * trim;
  const sy = fromPt.y + uy * trim;
  const ex = toPt.x - ux * trim;
  const ey = toPt.y - uy * trim;
  const railOffset = (associated || degraded ? 4.2 : 3.5) * clamp(rs, 0.74, 1.45);

  context.strokeStyle = blocked
    ? "rgba(248, 113, 113, 0.28)"
    : degraded
      ? "rgba(251, 146, 60, 0.3)"
      : (associated ? "rgba(250, 204, 21, 0.32)" : "rgba(52, 211, 153, 0.26)");
  context.lineWidth = 1;
  context.beginPath();
  context.moveTo(sx + nx * railOffset, sy + ny * railOffset);
  context.lineTo(ex + nx * railOffset, ey + ny * railOffset);
  context.moveTo(sx - nx * railOffset, sy - ny * railOffset);
  context.lineTo(ex - nx * railOffset, ey - ny * railOffset);
  context.stroke();

  if (blocked) {
    const mx = (fromPt.x + toPt.x) * 0.5;
    const my = (fromPt.y + toPt.y) * 0.5;
    context.strokeStyle = "#fca5a5";
    context.lineWidth = 2;
    context.beginPath();
    context.moveTo(mx - 5, my - 5);
    context.lineTo(mx + 5, my + 5);
    context.moveTo(mx + 5, my - 5);
    context.lineTo(mx - 5, my + 5);
    context.stroke();
    return;
  }

  if (span >= 120) {
    const slots = degraded ? [0.32, 0.68] : [0.26, 0.5, 0.74];
    const pulseIdx = Math.floor((animationMs / (degraded ? 620 : 380)) % slots.length);
    for (const [sIdx, t] of slots.entries()) {
      if (t === 0.5) continue;
      const cx = fromPt.x + dx * t;
      const cy = fromPt.y + dy * t;
      const lit = sIdx === pulseIdx;
      const sz = 4.6;
      context.strokeStyle = degraded
        ? (lit ? "#fed7aa" : "rgba(251, 146, 60, 0.58)")
        : (lit ? "#a7f3d0" : "rgba(52, 211, 153, 0.54)");
      context.lineWidth = lit ? 1.8 : 1.3;
      context.beginPath();
      context.moveTo(cx - ux * sz - nx * (sz * 0.72), cy - uy * sz - ny * (sz * 0.72));
      context.lineTo(cx + ux * 1.8, cy + uy * 1.8);
      context.lineTo(cx - ux * sz + nx * (sz * 0.72), cy - uy * sz + ny * (sz * 0.72));
      context.stroke();
    }
  }
}

export function drawSegmentedDepotCapacityRing(
  context,
  point,
  depotInfo,
  isPrimary = false,
  animationMs = 0,
  spriteScale = 1,
) {
  if (!point || !depotInfo || depotInfo.pct === null || typeof context.arc !== "function") return;
  const totalSegs = 12;
  const litSegs = clamp(Math.round((depotInfo.pct / 100) * totalSegs), depotInfo.pct > 0 ? 1 : 0, totalSegs);
  const radius = (isPrimary ? 24.5 : 22) * (Number(spriteScale) || 1);
  const step = (Math.PI * 2) / totalSegs;
  const gap = 0.13;
  const startBase = -Math.PI / 2;
  const degraded = Boolean(depotInfo.degraded);
  const warnPulse = degraded ? (0.76 + 0.24 * Math.sin(animationMs / 280)) : 1;

  for (let i = 0; i < totalSegs; i += 1) {
    const a0 = startBase + i * step + gap * 0.5;
    const a1 = startBase + (i + 1) * step - gap * 0.5;
    const isLit = i < litSegs;
    context.beginPath();
    context.arc(point.x, point.y, radius, a0, a1);
    if (isLit) {
      context.strokeStyle = degraded
        ? `rgba(251, 146, 60, ${(0.95 * warnPulse).toFixed(2)})`
        : (isPrimary ? "rgba(52, 211, 153, 0.94)" : "rgba(45, 212, 191, 0.9)");
      context.lineWidth = 2.6 * clamp(Number(spriteScale) || 1, 0.85, 1.35);
    } else {
      context.strokeStyle = degraded ? "rgba(251, 146, 60, 0.18)" : "rgba(148, 163, 184, 0.2)";
      context.lineWidth = 1.8 * clamp(Number(spriteScale) || 1, 0.85, 1.35);
    }
    context.stroke();
  }
}

function resolveSelectionWorldPoint(sel, renderState) {
  if (!sel?.kind || !sel?.id) return null;
  if (sel.kind === "agent") {
    return (renderState?.agents || []).find((a) => a.id === sel.id)?.pos || null;
  }
  if (sel.kind === "location") {
    return (renderState?.locations || []).find((l) => l.id === sel.id)?.pos || null;
  }
  if (isPixelWorldFacilityKind(sel.kind)) {
    const m = (renderState?.module_visual_entities || []).find((x) => x.id === sel.id);
    return m?.pos || m?.anchor?.data?.pos || null;
  }
  if (sel.kind === "industry_aggregate") return (renderState?.industry_aggregates || []).find((a) => a.id === sel.id)?.pos || null;
  if (sel.kind === "world_event") return (renderState?.world_events || []).find((e) => e.id === sel.id)?.pos || null;
  return resolveBeaconOrCrisisWorldPos(sel, renderState);
}

export function drawSelectedEntityFocalReticle(
  context,
  renderState,
  width,
  height,
  cameraState,
  animationMs = 0,
) {
  const bounds = renderState?.world_bounds;
  const sel = renderState?.selection;
  if (!bounds || !sel?.kind || !sel?.id || typeof context.arc !== "function") return null;
  const targetPos = resolveSelectionWorldPoint(sel, renderState);
  if (!targetPos) return null;
  const pt = toCanvasPoint(targetPos, bounds, width, height, cameraState);
  if (!pt) return null;

  const isHazard = sel.kind === "spatial_crisis";
  const isBeacon = sel.kind === "site_beacon";
  const mainColor = isHazard ? "#fb923c" : isBeacon ? "#34d399" : "#fbbf24";
  const softGlow = isHazard
    ? "rgba(251, 146, 60, 0.22)"
    : isBeacon
      ? "rgba(52, 211, 153, 0.22)"
      : "rgba(251, 191, 36, 0.22)";

  const s = resolveSemanticZoomProfile(cameraState).spriteScale;
  const r = (sel.kind === "location" ? 33 : 29) * s;
  const rot = (animationMs / 3200) * Math.PI * 2;

  if (typeof context.save === "function") context.save();

  if (typeof context.createRadialGradient === "function") {
    const grad = context.createRadialGradient(pt.x, pt.y, 6, pt.x, pt.y, r + 15);
    grad.addColorStop(0, softGlow);
    grad.addColorStop(1, "rgba(5, 11, 18, 0)");
    context.fillStyle = grad;
    context.beginPath();
    context.arc(pt.x, pt.y, r + 15, 0, Math.PI * 2);
    context.fill();
  }

  context.strokeStyle = mainColor;
  context.lineWidth = 1.75;
  for (const offset of [0, Math.PI]) {
    context.beginPath();
    context.arc(pt.x, pt.y, r, rot + offset, rot + offset + 1.18);
    context.stroke();
  }

  if (typeof context.moveTo === "function" && typeof context.lineTo === "function") {
    context.lineWidth = 1.3;
    context.beginPath();
    for (let k = 0; k < 4; k += 1) {
      const a = (Math.PI / 2) * k;
      context.moveTo(pt.x + Math.cos(a) * (r + 2), pt.y + Math.sin(a) * (r + 2));
      context.lineTo(pt.x + Math.cos(a) * (r + 6.5), pt.y + Math.sin(a) * (r + 6.5));
    }
    context.stroke();
  }

  let responderId = null;
  if (sel.kind !== "agent") {
    const agents = Array.isArray(renderState?.agents) ? renderState.agents : [];
    let bestAgent = null;
    let bestDist = Infinity;
    for (const ag of agents) {
      if (!ag?.pos) continue;
      const d = Math.hypot(
        Number(ag.pos.x_cm) - Number(targetPos.x_cm),
        Number(ag.pos.y_cm) - Number(targetPos.y_cm),
      );
      if (d < bestDist) {
        bestDist = d;
        bestAgent = ag;
      }
    }
    if (bestAgent?.pos) {
      const aPt = toCanvasPoint(bestAgent.pos, bounds, width, height, cameraState);
      const span = aPt ? Math.hypot(pt.x - aPt.x, pt.y - aPt.y) : 0;
      if (aPt && span >= 34) {
        responderId = bestAgent.id;
        const mx = (aPt.x + pt.x) * 0.5;
        const my = (aPt.y + pt.y) * 0.5 - Math.min(36, span * 0.14);
        if (typeof context.setLineDash === "function") context.setLineDash([5, 4]);
        context.strokeStyle = isHazard ? "rgba(251, 146, 60, 0.74)" : "rgba(56, 189, 248, 0.74)";
        context.lineWidth = 1.6;
        context.beginPath();
        context.moveTo(aPt.x, aPt.y);
        if (typeof context.quadraticCurveTo === "function") {
          context.quadraticCurveTo(mx, my, pt.x, pt.y);
        } else {
          context.lineTo(pt.x, pt.y);
        }
        context.stroke();
        if (typeof context.setLineDash === "function") context.setLineDash([]);

        const t = (animationMs / 1500) % 1;
        const inv = 1 - t;
        const qx = inv * inv * aPt.x + 2 * inv * t * mx + t * t * pt.x;
        const qy = inv * inv * aPt.y + 2 * inv * t * my + t * t * pt.y;
        context.fillStyle = isHazard ? "#fed7aa" : "#bae6fd";
        context.fillRect(qx - 2.4, qy - 2.4, 4.8, 4.8);
      }
    }
  }

  if (typeof context.restore === "function") context.restore();
  return { selected: sel, point: pt, responderAgentId: responderId };
}
