// Pure Canvas2D semantic zoom Level-of-Detail (LOD) profiles (50% - 350% across
// Macro, Tactical, Close-Up, and Blueprint tiers), cursor/visible-sky anchored
// precision zoom math, off-screen & DOM-HUD-occluded orphan pill culling,
// proportional sprite hardware scaling, and close-up sub-telemetry plates.

import {
  formatBilingualResourceToken,
} from "./pixel_world_bilingual_labels.js";
import { classifyFacilityVisualRole } from "./pixel_world_facility_hazards.js";
import { toCanvasPoint } from "./pixel_world_hotspot_projection.js";
import { pixelWorldReadableLocationLabel } from "./pixel_world_identity.js";
import {
  resolveCanvasRightSafeLimit,
  resolveLocationDepotRecord,
} from "./pixel_world_tactical_units.js";

function clamp(v, lo, hi) {
  return Math.max(lo, Math.min(hi, v));
}

export function resolveSemanticZoomProfile(cameraState) {
  const zoom = clamp(Number(cameraState?.zoom) || 1, 0.5, 3.5);
  const tier = zoom < 0.82
    ? "macro"
    : zoom >= 2.4
      ? "blueprint"
      : zoom >= 1.55
        ? "closeup"
        : "tactical";
  const isCloseUp = tier === "closeup" || tier === "blueprint";
  const spriteScale = Math.abs(zoom - 1) < 0.02
    ? 1
    : Number(clamp(Math.pow(zoom, 0.56), 0.72, 1.85).toFixed(3));
  return {
    zoom,
    tier,
    isMacro: tier === "macro",
    isTactical: tier === "tactical",
    isCloseUp,
    isBlueprint: tier === "blueprint",
    spriteScale,
    pillFontPx: tier === "macro" ? 10 : isCloseUp ? 12 : 11.5,
    pillBoxH: tier === "macro" ? 16.5 : isCloseUp ? 20 : 19,
    pillPadX: tier === "macro" ? 13 : 17,
    pillMaxUnits: tier === "macro" ? 36 : isCloseUp ? 48 : 44,
    showMineralPills: tier !== "macro",
    showCallsignPills: tier !== "macro",
    showSubsurfacePills: tier !== "macro",
    showNominalDepotCapPills: tier !== "macro",
    showNominalCorridorPills: tier !== "macro",
    showStormExposureMidpointPills: tier !== "macro",
    showGoalHotspotCallout: tier !== "macro",
    showSecondaryFacilityPills: tier !== "macro",
    showSecondaryAgentPills: tier !== "macro",
    showSecondaryBeaconPills: tier !== "macro",
  };
}

export function describeZoomTierBadge(cameraState, isZh) {
  const { tier } = resolveSemanticZoomProfile(cameraState);
  if (tier === "macro") {
    return { tier, label: isZh ? "全域" : "Macro" };
  }
  if (tier === "blueprint") {
    return { tier, label: isZh ? "蓝图" : "Blueprint" };
  }
  if (tier === "closeup") {
    return { tier, label: isZh ? "详查" : "Close-Up" };
  }
  return { tier, label: isZh ? "战术" : "Tactical" };
}

export function withSpriteZoomTransform(context, point, spriteScale, drawBodyFn) {
  const s = Number(spriteScale) || 1;
  const canTransform = Math.abs(s - 1) > 0.02
    && point
    && typeof context.save === "function"
    && typeof context.restore === "function"
    && typeof context.translate === "function"
    && typeof context.scale === "function";
  if (!canTransform) {
    drawBodyFn(1);
    return;
  }
  context.save();
  context.translate(point.x, point.y);
  context.scale(s, s);
  context.translate(-point.x, -point.y);
  try {
    drawBodyFn(s);
  } finally {
    context.restore();
  }
}

let activeDomHudObstacleRects = [];

export function isPointOccludedByDomHud(pt, hudRects = activeDomHudObstacleRects) {
  if (!pt || !Array.isArray(hudRects) || !hudRects.length) return false;
  for (const r of hudRects) {
    if (pt.x >= r.left + 8 && pt.x <= r.right - 8 && pt.y >= r.top + 8 && pt.y <= r.bottom - 8) {
      return true;
    }
  }
  return false;
}

export function isCanvasEntityWithinVisibleStage(
  pt,
  width,
  height,
  rightSafeLimit = null,
  margin = 10,
) {
  if (!pt) return false;
  const maxRight = (rightSafeLimit ?? resolveCanvasRightSafeLimit(width)) - 4;
  if (pt.x < margin || pt.x > maxRight || pt.y < 24 || pt.y > height - 20) {
    return false;
  }
  return !isPointOccludedByDomHud(pt);
}

export function resolveVisibleStageCenter(width, height, rightSafeLimit = null) {
  const safeRight = rightSafeLimit ?? resolveCanvasRightSafeLimit(width);
  const drawerOpen = safeRight < width - 80;
  const doc = typeof document !== "undefined" ? document : null;
  const focusActive = doc?.body?.classList?.contains?.("pixel-world-focus-active") === true;
  const decisionArea = !focusActive ? doc?.getElementById?.("viewer-decision-area") : null;
  const hasBottomDecisionHud = Boolean(
    decisionArea && (decisionArea.getBoundingClientRect?.()?.height || 0) > 120,
  );
  return {
    x: drawerOpen ? Math.round((32 + safeRight) / 2) : Math.round(width / 2),
    y: hasBottomDecisionHud ? Math.round(height * 0.35) : Math.round(height / 2),
  };
}

export function computeAnchoredZoomCamera(
  cameraState,
  targetZoom,
  width,
  height,
  anchorPoint = null,
  rightSafeLimit = null,
  maxZoom = 3.5,
) {
  const cap = Number.isFinite(Number(maxZoom)) && Number(maxZoom) > 3.5 ? Number(maxZoom) : 3.5;
  const prevZoom = clamp(Number(cameraState?.zoom) || 1, 0.5, cap);
  const nextZoom = Number(clamp(Number(targetZoom) || 1, 0.5, cap).toFixed(3));
  const pan0X = Number(cameraState?.pan_x_px) || 0;
  const pan0Y = Number(cameraState?.pan_y_px) || 0;
  if (Math.abs(nextZoom - prevZoom) < 0.001) {
    return { zoom: prevZoom, pan_x_px: Math.round(pan0X), pan_y_px: Math.round(pan0Y) };
  }

  let ax = width / 2;
  let ay = height / 2;
  if (anchorPoint && Number.isFinite(anchorPoint.x) && Number.isFinite(anchorPoint.y)) {
    ax = anchorPoint.x;
    ay = anchorPoint.y;
  } else if (Math.abs(pan0X) > 0.5 || Math.abs(pan0Y) > 0.5) {
    const stageCenter = resolveVisibleStageCenter(width, height, rightSafeLimit);
    ax = stageCenter.x;
    ay = stageCenter.y;
  }

  const ratio = nextZoom / prevZoom;
  const halfW = width / 2;
  const halfH = height / 2;
  const nextPanX = Math.round((ax - halfW) - ((ax - halfW - pan0X) * ratio));
  const nextPanY = Math.round((ay - halfH) - ((ay - halfH - pan0Y) * ratio));
  return {
    zoom: nextZoom,
    pan_x_px: nextPanX,
    pan_y_px: nextPanY,
  };
}

export function resolveSmartDoubleClickZoom(currentZoom) {
  const z = clamp(Number(currentZoom) || 1, 0.5, 3.5);
  if (z < 1.55) return 1.95;
  if (z < 2.35) return 2.75;
  return 1;
}

export function seedDomHudPillObstacles(placedRects, canvas, width, height) {
  activeDomHudObstacleRects = [];
  if (!Array.isArray(placedRects) || typeof document === "undefined" || !canvas) return placedRects;
  const canvasRect = canvas.getBoundingClientRect?.();
  if (!canvasRect || !(canvasRect.width > 80 && canvasRect.height > 80)) return placedRects;

  // Guard the top-left Canvas2D Vernier Scale Ruler + Stage Badge + Survey Readout HUD
  // so zoomed-in 2-row telemetry plaques never slide underneath the scale bar.
  if (width >= 640 && height >= 420) {
    const focusActive = document.body?.classList?.contains?.("pixel-world-focus-active") === true;
    const scaleTop = focusActive ? 96 : 60;
    const scaleBox = {
      isSpriteBody: true,
      left: 16,
      top: scaleTop,
      right: 332,
      bottom: scaleTop + 68,
    };
    placedRects.push(scaleBox);
    activeDomHudObstacleRects.push(scaleBox);
  }

  const selectors = [
    ".pixel-world-tactical-radar",
    ".pixel-world-canvas__camera-controls",
    ".pixel-world-canvas__selection",
    ".pixel-world-action-receipt",
    ".pixel-world-command-strip",
    ".pixel-world-canvas__legend",
    "#viewer-world-feed",
    ".pixel-world-exploration-disclosure[open]",
    ".pixel-world-focus-hud",
    ".pixel-world-focus-rail",
    ".pixel-world-focus-minimap",
    ".pixel-world-focus-receipt",
    ".pixel-world-focus-hud__objective",
    ".pixel-world-focus-hud__blocker",
  ];
  const occludingSelectors = new Set([
    ".pixel-world-tactical-radar",
    ".pixel-world-command-strip",
    ".pixel-world-action-receipt",
    ".pixel-world-canvas__camera-controls",
    ".pixel-world-canvas__selection",
    "#viewer-world-feed",
    ".pixel-world-exploration-disclosure[open]",
    ".pixel-world-focus-hud",
    ".pixel-world-focus-rail",
    ".pixel-world-focus-minimap",
    ".pixel-world-focus-receipt",
  ]);
  for (const sel of selectors) {
    for (const el of document.querySelectorAll(sel)) {
      const r = el.getBoundingClientRect?.();
      if (!r || !(r.width > 12 && r.height > 12)) continue;
      const left = Math.round(r.left - canvasRect.left - 4);
      const top = Math.round(r.top - canvasRect.top - 4);
      const right = Math.round(r.right - canvasRect.left + 4);
      const bottom = Math.round(r.bottom - canvasRect.top + 4);
      if (right <= 0 || bottom <= 0 || left >= width || top >= height) continue;
      const box = { isSpriteBody: true, left, top, right, bottom };
      placedRects.push(box);
      if (occludingSelectors.has(sel)) {
        activeDomHudObstacleRects.push(box);
      }
    }
  }
  return placedRects;
}

function summarizeTopResources(resources, isZh, maxItems = 2, excludeEnergy = false) {
  if (!resources || typeof resources !== "object") return [];
  return Object.entries(resources)
    .filter(([k, v]) => {
      if (excludeEnergy && (k === "electricity" || k === "power")) return false;
      return Number(v) > 0;
    })
    .slice(0, maxItems)
    .map(([k, v]) => formatBilingualResourceToken(k, Number(v), isZh, false));
}

function resolveNearestHubForFacility(mod, locations) {
  if (!mod || !Array.isArray(locations) || !locations.length) return null;
  const explicitId = mod.location_id || mod.anchor?.data?.location_id || null;
  if (explicitId) {
    const exact = locations.find((l) => l?.id === explicitId);
    if (exact) return exact;
  }
  const pos = mod.pos || mod.anchor?.data?.pos;
  if (!pos) return null;
  let best = null;
  let bestDist = Infinity;
  for (const loc of locations) {
    if (!loc?.pos) continue;
    const d = Math.hypot(Number(loc.pos.x_cm) - Number(pos.x_cm), Number(loc.pos.y_cm) - Number(pos.y_cm));
    if (d < bestDist) {
      bestDist = d;
      best = loc;
    }
  }
  return bestDist <= 3_500_000 ? best : null;
}

export function drawCloseUpSubGridAndInspectionPlates(
  context,
  renderState,
  width,
  height,
  cameraState,
  isZh,
  drawPillLabelFn,
  mode = "plates",
) {
  const profile = resolveSemanticZoomProfile(cameraState);
  if (!profile.isCloseUp || !renderState?.world_bounds) {
    return { subGridLines: 0, subPlates: 0 };
  }

  const bounds = renderState.world_bounds;
  const rightSafe = resolveCanvasRightSafeLimit(width);

  if (mode === "subgrid") {
    let subGridLines = 0;
    const step = clamp(12 * profile.zoom, 16, 42);
    const panX = Number(cameraState?.pan_x_px) || 0;
    const panY = Number(cameraState?.pan_y_px) || 0;
    const offX = ((panX % step) + step) % step;
    const offY = ((panY % step) + step) % step;
    if (typeof context.moveTo === "function" && typeof context.lineTo === "function") {
      context.strokeStyle = profile.isBlueprint
        ? "rgba(56, 189, 248, 0.082)"
        : "rgba(56, 189, 248, 0.048)";
      context.lineWidth = 0.8;
      context.beginPath();
      for (let x = offX; x <= width; x += step) {
        context.moveTo(x + 0.5, 0);
        context.lineTo(x + 0.5, height);
        subGridLines += 1;
      }
      for (let y = offY; y <= height; y += step) {
        context.moveTo(0, y + 0.5);
        context.lineTo(width, y + 0.5);
        subGridLines += 1;
      }
      context.stroke();
    }
    return { subGridLines, subPlates: 0 };
  }

  if (typeof drawPillLabelFn !== "function") return { subGridLines: 0, subPlates: 0 };

  let subPlates = 0;
  const locations = renderState.locations || [];

  for (const loc of locations) {
    const pt = toCanvasPoint(loc.pos, bounds, width, height, cameraState);
    if (!isCanvasEntityWithinVisibleStage(pt, width, height, rightSafe, 24)) continue;

    if (typeof context.arc === "function" && typeof context.stroke === "function") {
      if (typeof context.save === "function") context.save();
      if (typeof context.setLineDash === "function") context.setLineDash([2.5, 3.5]);
      context.beginPath();
      context.arc(pt.x, pt.y, Math.round(33 * profile.spriteScale), 0, Math.PI * 2);
      context.strokeStyle = profile.isBlueprint ? "rgba(56, 189, 248, 0.42)" : "rgba(94, 234, 212, 0.28)";
      context.lineWidth = 1.15;
      context.stroke();
      if (typeof context.restore === "function") context.restore();
    }

    const depot = resolveLocationDepotRecord(loc, renderState);
    const resTokens = summarizeTopResources(loc.resources, isZh, 2, false);
    const depotTag = depot && Number.isFinite(depot.rem) && Number.isFinite(depot.lim)
      ? (isZh
        ? `吞吐 ${depot.rem}/${depot.lim}${depot.unpaid ? "·欠费" : ""}`
        : `${depot.rem}/${depot.lim} u${depot.unpaid ? "·unpaid" : ""}`)
      : null;
    const parts = [...resTokens, depotTag].filter(Boolean);
    if (!parts.length) continue;

    const subText = `${depot?.degraded ? "⚠ " : "▣ "}${parts.join(" · ")}`;
    drawPillLabelFn(context, subText, pt.x, Math.round(pt.y + 24 * profile.spriteScale + 23), {
      borderColor: depot?.degraded ? "rgba(251, 146, 60, 0.7)" : "rgba(56, 189, 248, 0.56)",
      textColor: depot?.degraded ? "#fed7aa" : "#bae6fd",
      bgColor: "rgba(5, 15, 24, 0.92)",
      compactSubPlate: true,
    });
    subPlates += 1;
  }

  for (const agent of renderState.agents || []) {
    const pt = toCanvasPoint(agent.pos, bounds, width, height, cameraState);
    if (!isCanvasEntityWithinVisibleStage(pt, width, height, rightSafe, 24)) continue;
    const res = agent.resources || {};
    const pwr = Math.max(0, Number(res.electricity ?? res.power ?? 0) || 0);
    const cargoTokens = summarizeTopResources(res, isZh, 2, true);
    if (pwr <= 0 && !cargoTokens.length) continue;
    const pwrToken = pwr > 0 ? `⚡${pwr}` : null;
    const subText = [pwrToken, ...cargoTokens].filter(Boolean).join(" · ");
    drawPillLabelFn(context, subText, pt.x, Math.round(pt.y + 18 * profile.spriteScale + 21), {
      borderColor: pwr > 0 && pwr < 15 ? "rgba(251, 146, 60, 0.75)" : "rgba(56, 189, 248, 0.62)",
      textColor: pwr > 0 && pwr < 15 ? "#fed7aa" : "#e0f2fe",
      bgColor: "rgba(6, 16, 26, 0.92)",
      compactSubPlate: true,
    });
    subPlates += 1;
  }

  for (const mod of (renderState.module_visual_entities || []).slice(0, 16)) {
    const pos = mod.pos || mod.anchor?.data?.pos;
    const pt = toCanvasPoint(pos, bounds, width, height, cameraState);
    if (!isCanvasEntityWithinVisibleStage(pt, width, height, rightSafe, 24)) continue;
    const hub = resolveNearestHubForFacility(mod, locations);
    if (!hub) continue;
    const hubName = pixelWorldReadableLocationLabel(hub, hub.id, isZh);
    const role = classifyFacilityVisualRole(mod);
    const subText = role === "power_array"
      ? (isZh ? `⚡ 并网 → ${hubName}` : `⚡ Grid → ${hubName}`)
      : role === "beacon_relay"
        ? (isZh ? `📡 链路 ↔ ${hubName}` : `📡 Relay ↔ ${hubName}`)
        : (isZh ? `🔥 供料 ← ${hubName}` : `🔥 Feed ← ${hubName}`);
    drawPillLabelFn(context, subText, pt.x, Math.round(pt.y + 17 * profile.spriteScale + 24), {
      borderColor: role === "power_array" ? "rgba(56, 189, 248, 0.62)" : role === "beacon_relay" ? "rgba(52, 211, 153, 0.62)" : "rgba(251, 191, 36, 0.64)",
      textColor: role === "power_array" ? "#bae6fd" : role === "beacon_relay" ? "#a7f3d0" : "#fde68a",
      bgColor: "rgba(7, 15, 22, 0.92)",
      compactSubPlate: true,
    });
    subPlates += 1;
  }

  for (const patch of (renderState.fragment_terrain || []).slice(0, 16)) {
    const pt = toCanvasPoint(patch.pos, bounds, width, height, cameraState);
    if (!isCanvasEntityWithinVisibleStage(pt, width, height, rightSafe, 24)) continue;
    const footprintKm = ((Number(patch.footprint_cm) || 320_000) / 100_000).toFixed(1).replace(/\.0$/, "");
    const half = (clamp((Number(patch.footprint_cm) || 320_000) / 18_000, 15, 34) * Math.sqrt(profile.zoom)) / 2;
    const subText = isZh ? `❖ 矿床 Ø ${footprintKm} km` : `❖ Deposit Ø ${footprintKm} km`;
    drawPillLabelFn(context, subText, pt.x, Math.round(pt.y + half + 25), {
      borderColor: "rgba(167, 139, 250, 0.56)",
      textColor: "#ddd6fe",
      bgColor: "rgba(9, 13, 24, 0.9)",
      compactSubPlate: true,
    });
    subPlates += 1;
  }

  return { subGridLines: 0, subPlates };
}
