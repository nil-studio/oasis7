import { toCanvasPoint } from "./pixel_world_hotspot_projection.js";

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

export function computeCoordinateAxisTicks(worldBounds, width, height, cameraState) {
  const widthCm = Number(worldBounds?.width_cm ?? worldBounds?.widthCm);
  const depthCm = Number(worldBounds?.depth_cm ?? worldBounds?.depthCm);
  if (!Number.isFinite(widthCm) || !Number.isFinite(depthCm) || widthCm <= 0 || depthCm <= 0) {
    return null;
  }
  if (!(width >= 380 && height >= 240)) return null;

  const scaleModel = computeTacticalScaleModel(worldBounds, width, cameraState, false);
  if (!scaleModel) return null;

  const baseStepM = scaleModel.chosenMeters * (scaleModel.barPx < 86 ? 4 : 2);
  const stepCm = Math.max(1000, Math.round(baseStepM * 100));
  const formatMeters = (cmVal) => {
    const m = cmVal / 100;
    return m >= 1000
      ? `${(m / 1000).toFixed(1).replace(/\.0$/, "")} km`
      : `${Math.round(m)} m`;
  };

  const xTicks = [];
  for (let xCm = stepCm; xCm < widthCm; xCm += stepCm) {
    const pt = toCanvasPoint({ x_cm: xCm, y_cm: 0 }, worldBounds, width, height, cameraState);
    if (!pt || pt.x < 16 || pt.x > width - 16) continue;
    xTicks.push({
      cm: xCm,
      px: Math.round(pt.x),
      label: formatMeters(xCm),
      showLabel: pt.x >= 216 && pt.x <= width - 252,
    });
  }

  const yStepCm = depthCm <= widthCm * 0.65 ? Math.max(1000, Math.round(stepCm / 2)) : stepCm;
  const yTicks = [];
  for (let yCm = yStepCm; yCm < depthCm; yCm += yStepCm) {
    const pt = toCanvasPoint({ x_cm: 0, y_cm: yCm }, worldBounds, width, height, cameraState);
    if (!pt || pt.y < 16 || pt.y > height - 16) continue;
    yTicks.push({
      cm: yCm,
      px: Math.round(pt.y),
      label: formatMeters(yCm),
      showLabel: pt.y >= 108 && pt.y <= height - 304,
    });
  }

  return { stepCm, xTicks, yTicks };
}

export function drawTacticalCoordinateAxes(context, renderState, width, height, cameraState) {
  const model = computeCoordinateAxisTicks(renderState?.world_bounds, width, height, cameraState);
  if (!model) return;

  // Calibrated world-kilometer major survey grid lines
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

  if (typeof context.fillText !== "function") return;
  context.font = "600 10px 'JetBrains Mono', 'Noto Sans SC', system-ui, monospace";

  // Top X-axis calibrated survey rail aligned with scale ruler (y = 66..84)
  const topRailY = 68;
  for (const tick of model.xTicks) {
    if (!tick.showLabel) continue;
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
    context.fillStyle = "rgba(7, 15, 22, 0.78)";
    context.fillRect(bx, by, bw, 15);
    context.strokeStyle = "rgba(110, 231, 183, 0.24)";
    context.lineWidth = 1;
    context.strokeRect(bx + 0.5, by + 0.5, bw - 1, 14);
    context.fillStyle = "rgba(167, 243, 208, 0.88)";
    context.textAlign = "center";
    context.textBaseline = "middle";
    context.fillText(tick.label, tick.px, by + 8);
  }

  // Left Y-axis calibrated survey rail aligned with scale ruler (x = 24)
  const leftRailX = 24;
  for (const tick of model.yTicks) {
    if (!tick.showLabel) continue;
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
    if (activeRef.kind === "module_visual") {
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
    const spanPx = Math.hypot(patchPt.x - hubPt.x, patchPt.y - hubPt.y);
    if (spanPx < 18 || spanPx > width * 0.55) continue;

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

    const highlighted = (activeRef?.kind === "module_visual" && activeRef.id === mod.id)
      || focusedHubId === hub.id;

    context.beginPath();
    context.moveTo(hubPt.x, hubPt.y);
    context.lineTo(modPt.x, modPt.y);
    context.strokeStyle = highlighted ? "rgba(245, 158, 11, 0.26)" : "rgba(217, 119, 6, 0.16)";
    context.lineWidth = highlighted ? 4.6 : 3.2;
    context.stroke();

    if (typeof context.save === "function") context.save();
    if (typeof context.setLineDash === "function") context.setLineDash([5, 3]);
    context.beginPath();
    context.moveTo(hubPt.x, hubPt.y);
    context.lineTo(modPt.x, modPt.y);
    context.strokeStyle = highlighted ? "rgba(253, 224, 71, 0.86)" : "rgba(245, 158, 11, 0.64)";
    context.lineWidth = highlighted ? 1.7 : 1.25;
    context.stroke();
    if (typeof context.restore === "function") context.restore();

    const phase = highlighted ? (((animationMs / 2600) + 0.35 + idx * 0.25) % 1) : 0.5;
    const jx = hubPt.x + (modPt.x - hubPt.x) * phase;
    const jy = hubPt.y + (modPt.y - hubPt.y) * phase;
    context.fillStyle = highlighted ? "#fef08a" : "#fbbf24";
    context.fillRect(jx - 2.2, jy - 2.2, 4.4, 4.4);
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
) {
  const rgb = Array.isArray(patch.color) && patch.color.length >= 3
    ? patch.color
    : (TOPOLOGY_COMPOUND_PALETTE[patch.dominant_compound] || TOPOLOGY_COMPOUND_PALETTE.unknown);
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
  if ((showCompoundTag || isHovered) && compoundPair && typeof drawPillLabelFn === "function") {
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
) {
  if (typeof drawPillLabelFn !== "function") return;
  const rawLabel = String(hs?.label || "").trim();
  if (!rawLabel || (renderState?.visual_hotspots?.length || 0) > 6) return;
  const isBlocker = hs.kind === "blocker";
  const prefix = isBlocker ? "! " : "◆ ";
  const maxChars = isZh ? 9 : 14;
  const clipped = rawLabel.length > maxChars ? `${rawLabel.slice(0, maxChars)}…` : rawLabel;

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
  drawPillLabelFn(context, `${prefix}${clipped}`, pt.x + (placeAbove ? 14 : 0), pillTop, {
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

export function drawTacticalScaleRuler(context, renderState, width, height, cameraState, isZh) {
  if (width < 340 || height < 220 || typeof context.fillText !== "function") return;
  const model = computeTacticalScaleModel(renderState?.world_bounds, width, cameraState, isZh);
  if (!model) return;

  const left = 24;
  const top = 66;
  const padX = 10;
  context.font = "600 11px 'Noto Sans SC', 'PingFang SC', system-ui, sans-serif";
  const textW = typeof context.measureText === "function"
    ? context.measureText(model.label).width
    : model.label.length * 8;
  const boxW = Math.ceil(padX * 2 + textW + 10 + model.barPx);
  const boxH = 24;

  context.fillStyle = "rgba(7, 15, 22, 0.84)";
  context.fillRect(left, top, boxW, boxH);
  context.strokeStyle = "rgba(110, 231, 183, 0.32)";
  context.lineWidth = 1;
  context.strokeRect(left + 0.5, top + 0.5, boxW - 1, boxH - 1);

  context.fillStyle = "#cbd5e1";
  context.textAlign = "left";
  context.textBaseline = "middle";
  context.fillText(model.label, left + padX, top + boxH / 2 + 0.5);

  const barStart = Math.round(left + padX + textW + 10);
  const barEnd = barStart + model.barPx;
  const barMid = Math.round((barStart + barEnd) / 2);
  const barY = Math.round(top + boxH / 2) + 0.5;

  context.strokeStyle = "#6ee7b7";
  context.lineWidth = 1.6;
  context.beginPath();
  context.moveTo(barStart, barY);
  context.lineTo(barEnd, barY);
  context.moveTo(barStart + 0.5, barY - 4);
  context.lineTo(barStart + 0.5, barY + 4);
  context.moveTo(barMid + 0.5, barY - 2.5);
  context.lineTo(barMid + 0.5, barY + 2.5);
  context.moveTo(barEnd - 0.5, barY - 4);
  context.lineTo(barEnd - 0.5, barY + 4);
  context.stroke();
}
