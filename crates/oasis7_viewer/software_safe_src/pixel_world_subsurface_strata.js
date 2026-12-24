// Pure Canvas2D subsurface geological strata (revealed crystalline geode vaults
// vs strictly neutral unsurveyed seismic sonar scan rings with zero oracle leakage)
// and rover convoy directional exhaust wakes / field sensor beams.

import { toCanvasPoint } from "./pixel_world_hotspot_projection.js";
import { isCanvasEntityWithinVisibleStage, resolveSemanticZoomProfile } from "./pixel_world_zoom_lod.js";
import { resolveCanvasRightSafeLimit } from "./pixel_world_tactical_units.js";

const SUBSURFACE_OVERLAY_KEY = "__OASIS7_SUBSURFACE_STRATA_OVERLAY__";
const SUBSURFACE_OVERLAY_STATE = globalThis[SUBSURFACE_OVERLAY_KEY] || (globalThis[SUBSURFACE_OVERLAY_KEY] = {
  revealedBySiteId: new Map(),
  maskedSiteIds: new Set(),
});

function clamp(v, lo, hi) {
  return Math.max(lo, Math.min(hi, v));
}

export function syncSubsurfaceStrataOverlay({ reveals = [], maskedSiteIds = [] } = {}) {
  SUBSURFACE_OVERLAY_STATE.revealedBySiteId.clear();
  SUBSURFACE_OVERLAY_STATE.maskedSiteIds.clear();
  if (Array.isArray(reveals)) {
    for (const item of reveals) {
      const siteId = String(item?.siteId || item?.site_id || "").trim();
      if (!siteId) continue;
      const tier = String(item?.rewardTier || item?.reward_tier || "rich_ore_pocket");
      SUBSURFACE_OVERLAY_STATE.revealedBySiteId.set(siteId, tier);
    }
  }
  if (Array.isArray(maskedSiteIds)) {
    for (const rawId of maskedSiteIds) {
      const siteId = String(rawId || "").trim();
      if (siteId && !SUBSURFACE_OVERLAY_STATE.revealedBySiteId.has(siteId)) {
        SUBSURFACE_OVERLAY_STATE.maskedSiteIds.add(siteId);
      }
    }
  }
}

export function resolveLocationSubsurfaceState(location, renderState = null) {
  const locId = String(location?.id || "").trim();
  if (location?.pocket_visibility === "hidden") {
    return { mode: "none", tier: null };
  }
  const stampEntry = Array.isArray(renderState?.settled_landmark_stamps)
    ? renderState.settled_landmark_stamps.find((s) => s?.id === locId || s?.location_id === locId)
    : null;
  const bits = Number(location?.settled_landmark_stamp_bits ?? stampEntry?.bits ?? 0) || 0;
  const overlayTier = locId ? SUBSURFACE_OVERLAY_STATE.revealedBySiteId.get(locId) : null;
  const directTier = location?.revealed_discovery?.reward_tier || overlayTier || null;
  const hasRevealedStamp = location?.subsurface_pocket_revealed === true
    || (bits & 8) !== 0
    || directTier === "rich_ore_pocket"
    || directTier === "ancient_salvage_cache";
  if (hasRevealedStamp) {
    return {
      mode: "revealed",
      tier: directTier === "ancient_salvage_cache" ? "ancient_salvage_cache" : "rich_ore_pocket",
    };
  }
  const explicitMasks = Array.isArray(renderState?.subsurface_masked_site_ids)
    ? renderState.subsurface_masked_site_ids
    : [];
  const isMasked = location?.unrevealed_subsurface_layer === true
    || (locId && explicitMasks.includes(locId))
    || (locId && SUBSURFACE_OVERLAY_STATE.maskedSiteIds.has(locId));
  if (isMasked) {
    return { mode: "masked", tier: null };
  }
  return { mode: "none", tier: null };
}

export function describeSubsurfaceHoverBadge(subState, isZh) {
  if (!subState || subState.mode === "none") return null;
  if (subState.mode === "revealed") {
    if (subState.tier === "ancient_salvage_cache") {
      return { chip: isZh ? "⬡ 古遗打捞箱" : "⬡ Ancient Cache", tone: "accent" };
    }
    return { chip: isZh ? "⬡ 富矿袋已揭晓" : "⬡ Rich Geode", tone: "accent" };
  }
  // Strictly neutral: never leak underlying seed or reward tier on unsurveyed sites.
  return { chip: isZh ? "◎ 待勘探岩层" : "◎ Unsurveyed Strata", tone: "accent" };
}

function drawHexPolygon(context, cx, cy, radius, rotRad = -Math.PI / 6) {
  if (typeof context.beginPath !== "function" || typeof context.lineTo !== "function") return [];
  const verts = [];
  context.beginPath();
  for (let side = 0; side < 6; side += 1) {
    const angle = (Math.PI / 3) * side + rotRad;
    const vx = cx + Math.cos(angle) * radius;
    const vy = cy + Math.sin(angle) * radius;
    verts.push({ x: vx, y: vy, angle });
    if (side === 0) context.moveTo(vx, vy);
    else context.lineTo(vx, vy);
  }
  if (typeof context.closePath === "function") context.closePath();
  return verts;
}

export function drawSubsurfaceStrataOverlay(
  context,
  location,
  point,
  renderState,
  isSelected,
  isHovered,
  isZh,
  animationMs,
  width = 1440,
  drawPillLabelFn = null,
  height = 900,
  cameraState = null,
) {
  const sub = resolveLocationSubsurfaceState(location, renderState);
  if (sub.mode === "none" || !point) return sub;

  const zoomProfile = resolveSemanticZoomProfile(cameraState);
  const rightSafe = resolveCanvasRightSafeLimit(width);
  const showTag = (isSelected || isHovered || zoomProfile.showSubsurfacePills)
    && isCanvasEntityWithinVisibleStage(point, width, height, rightSafe);

  if (sub.mode === "revealed") {
    const isSalvage = sub.tier === "ancient_salvage_cache";
    const pulse = 1 + 0.035 * Math.sin((animationMs / 460) + 0.7);
    const outerR = (isSelected || isHovered ? 38 : 35) * pulse * zoomProfile.spriteScale;
    const innerR = outerR * 0.76;

    if (typeof context.save === "function") context.save();
    if (typeof context.createRadialGradient === "function" && typeof context.arc === "function") {
      const grad = context.createRadialGradient(point.x, point.y, 8, point.x, point.y, outerR + 6);
      grad.addColorStop(0, isSalvage ? "rgba(251, 191, 36, 0.24)" : "rgba(192, 132, 252, 0.26)");
      grad.addColorStop(0.68, isSalvage ? "rgba(217, 119, 6, 0.11)" : "rgba(147, 51, 234, 0.12)");
      grad.addColorStop(1, "rgba(15, 23, 42, 0)");
      context.fillStyle = grad;
      context.beginPath();
      context.arc(point.x, point.y, outerR + 6, 0, Math.PI * 2);
      context.fill();
    }

    if (typeof context.setLineDash === "function") context.setLineDash([5, 3]);
    const outerVerts = drawHexPolygon(context, point.x, point.y, outerR);
    context.strokeStyle = isSalvage ? "rgba(251, 191, 36, 0.86)" : "rgba(192, 132, 252, 0.88)";
    context.lineWidth = isSelected || isHovered ? 2 : 1.55;
    if (typeof context.stroke === "function") context.stroke();

    if (typeof context.setLineDash === "function") context.setLineDash([]);
    drawHexPolygon(context, point.x, point.y, innerR, 0);
    context.strokeStyle = isSalvage ? "rgba(253, 224, 71, 0.45)" : "rgba(233, 213, 255, 0.46)";
    context.lineWidth = 1.1;
    if (typeof context.stroke === "function") context.stroke();

    // Faceted pixel crystal prisms around the geode rim
    for (let i = 0; i < outerVerts.length; i += 1) {
      const v = outerVerts[i];
      const sz = i % 2 === 0 ? 4.4 : 3.4;
      context.fillStyle = isSalvage
        ? (i % 2 === 0 ? "#fde047" : "#f59e0b")
        : (i % 2 === 0 ? "#e9d5ff" : "#a855f7");
      context.fillRect(v.x - sz / 2, v.y - sz / 2, sz, sz);
    }

    // Ascending mineral shimmer motes
    for (let m = 0; m < 3; m += 1) {
      const phase = ((animationMs / 1700) + m * 0.33) % 1;
      const mx = point.x + (m - 1) * 13;
      const my = point.y - 10 - phase * 22;
      context.fillStyle = isSalvage
        ? `rgba(254, 240, 138, ${(1 - phase) * 0.85})`
        : `rgba(233, 213, 255, ${(1 - phase) * 0.88})`;
      context.fillRect(mx - 1.5, my - 1.5, 3, 3);
    }
    if (typeof context.restore === "function") context.restore();

    if (showTag && typeof drawPillLabelFn === "function") {
      const tag = isSalvage
        ? (isZh ? "⬡ 古遗打捞箱" : "⬡ Salvage Cache")
        : (isZh ? "⬡ 富矿袋已揭晓" : "⬡ Geode Revealed");
      const halfW = Math.ceil(tag.length * (isZh ? 5.8 : 4.1) + 12);
      const safeX = clamp(point.x, halfW + 8, Math.max(halfW + 8, rightSafe - halfW - 4));
      drawPillLabelFn(context, tag, safeX, Math.round(point.y + 36 * zoomProfile.spriteScale + 4), {
        borderColor: isSalvage ? "rgba(251, 191, 36, 0.88)" : "rgba(192, 132, 252, 0.88)",
        textColor: isSalvage ? "#fef3c7" : "#f3e8ff",
        bgColor: isSalvage ? "rgba(38, 24, 8, 0.92)" : "rgba(29, 14, 46, 0.92)",
      });
    }
    return sub;
  }

  // Unrevealed seismic layer: neutral cyan-slate sonar scan ring (zero oracle leakage)
  const scanR = (isSelected || isHovered ? 36 : 33) * zoomProfile.spriteScale;
  const sweepAngle = ((animationMs / 1600) % 1) * Math.PI * 2;
  if (typeof context.save === "function") context.save();
  if (typeof context.arc === "function") {
    if (typeof context.setLineDash === "function") context.setLineDash([5, 4]);
    context.beginPath();
    context.arc(point.x, point.y, scanR, 0, Math.PI * 2);
    context.strokeStyle = isSelected || isHovered ? "rgba(56, 189, 248, 0.84)" : "rgba(56, 189, 248, 0.52)";
    context.lineWidth = 1.45;
    context.stroke();

    if (typeof context.setLineDash === "function") context.setLineDash([]);
    context.beginPath();
    context.moveTo(point.x, point.y);
    context.arc(point.x, point.y, scanR - 1, sweepAngle, sweepAngle + 0.72);
    if (typeof context.closePath === "function") context.closePath();
    context.fillStyle = "rgba(56, 189, 248, 0.14)";
    context.fill();

    for (let k = 0; k < 4; k += 1) {
      const a = (Math.PI / 2) * k;
      context.beginPath();
      context.moveTo(point.x + Math.cos(a) * (scanR - 3.5), point.y + Math.sin(a) * (scanR - 3.5));
      context.lineTo(point.x + Math.cos(a) * (scanR + 3.5), point.y + Math.sin(a) * (scanR + 3.5));
      context.strokeStyle = "rgba(125, 211, 252, 0.76)";
      context.lineWidth = 1.3;
      context.stroke();
    }
  }
  if (typeof context.restore === "function") context.restore();

  if (showTag && typeof drawPillLabelFn === "function") {
    const tag = isZh ? "◎ 待勘探岩层" : "◎ Unsurveyed Strata";
    const halfW = Math.ceil(tag.length * (isZh ? 5.8 : 4.1) + 12);
    const safeX = clamp(point.x, halfW + 8, Math.max(halfW + 8, rightSafe - halfW - 4));
    drawPillLabelFn(context, tag, safeX, Math.round(point.y + 35 * zoomProfile.spriteScale + 4), {
      borderColor: "rgba(56, 189, 248, 0.78)",
      textColor: "#bae6fd",
      bgColor: "rgba(7, 24, 36, 0.92)",
    });
  }
  return sub;
}

function resolveRoverHeadingTarget(agent, role, renderState, bounds, width, height, cameraState) {
  if (!bounds) return null;
  if (role === "scout") {
    const frags = renderState?.fragment_terrain || [];
    let bestPt = null;
    let bestDist = Infinity;
    for (const f of frags) {
      const fPt = toCanvasPoint(f.pos, bounds, width, height, cameraState);
      if (fPt) {
        const d = Math.hypot(fPt.x - agent.x, fPt.y - agent.y);
        if (d > 12 && d < bestDist) {
          bestDist = d;
          bestPt = fPt;
        }
      }
    }
    if (bestPt) return bestPt;
  }
  if (role === "relay") {
    for (const mod of renderState?.module_visual_entities || []) {
      const mPos = mod?.pos || mod?.anchor?.data?.pos;
      const mPt = toCanvasPoint(mPos, bounds, width, height, cameraState);
      if (mPt && Math.hypot(mPt.x - agent.x, mPt.y - agent.y) > 12) return mPt;
    }
  }
  const loc = (renderState?.locations || []).find((l) => l.id === agent.locationId)
    || (renderState?.locations || [])[0];
  return loc?.pos ? toCanvasPoint(loc.pos, bounds, width, height, cameraState) : null;
}

export function drawRoverFieldTelemetry(
  context,
  agent,
  point,
  index,
  role,
  health,
  renderState,
  width = 1440,
  height = 900,
  cameraState = null,
  animationMs = 0,
) {
  if (!point || typeof context.fillRect !== "function") return;
  const targetPt = resolveRoverHeadingTarget(
    { x: point.x, y: point.y, locationId: agent?.location_id },
    role,
    renderState,
    renderState?.world_bounds,
    width,
    height,
    cameraState,
  );
  const fallbackAngle = index * 1.9 - 0.55;
  const dx = targetPt ? targetPt.x - point.x : Math.cos(fallbackAngle) * 30;
  const dy = targetPt ? targetPt.y - point.y : Math.sin(fallbackAngle) * 30;
  const len = Math.max(1, Math.hypot(dx, dy));
  const ux = dx / len;
  const uy = dy / len;
  const px = -uy;
  const py = ux;

  // Trailing directional pixel ion-exhaust wake chevrons
  const wakePhase = (animationMs / 650 + index * 0.3) % 1;
  for (let w = 0; w < 2; w += 1) {
    const dist = 13 + w * 5.5 + wakePhase * 3.5;
    const wx = point.x - ux * dist;
    const wy = point.y - uy * dist;
    const alpha = (0.68 - w * 0.24) * (1 - wakePhase * 0.35);
    context.fillStyle = health?.atDegradedDepot
      ? `rgba(251, 146, 60, ${alpha.toFixed(2)})`
      : role === "scout"
        ? `rgba(56, 189, 248, ${alpha.toFixed(2)})`
        : `rgba(110, 231, 183, ${alpha.toFixed(2)})`;
    context.fillRect(wx - 1.5, wy - 1.5, 3, 3);
    context.fillRect(wx + px * 3 - 1, wy + py * 3 - 1, 2, 2);
    context.fillRect(wx - px * 3 - 1, wy - py * 3 - 1, 2, 2);
  }

  // Scout seismic sonar scan cone; Relay phase-lock wave arcs
  if (role === "scout" && typeof context.arc === "function") {
    const heading = Math.atan2(uy, ux);
    for (let ring = 0; ring < 2; ring += 1) {
      const r = 17 + ring * 6.5 + ((animationMs / 520 + ring * 0.5) % 1) * 3;
      context.beginPath();
      context.arc(point.x, point.y, r, heading - 0.48, heading + 0.48);
      context.strokeStyle = ring === 0 ? "rgba(56, 189, 248, 0.72)" : "rgba(192, 132, 252, 0.48)";
      context.lineWidth = 1.35;
      context.stroke();
    }
  } else if (role === "relay" && typeof context.arc === "function") {
    const r = 16 + ((animationMs / 700) % 1) * 5;
    context.beginPath();
    context.arc(point.x, point.y - 4, r * 0.65, Math.PI * 1.15, Math.PI * 1.85);
    context.strokeStyle = "rgba(110, 231, 183, 0.76)";
    context.lineWidth = 1.3;
    context.stroke();
  }
}
