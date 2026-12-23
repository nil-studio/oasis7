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

const SCALE_STEPS_METERS = [
  50, 100, 200, 500,
  1000, 2000, 5000,
  10000, 20000, 50000,
  100000, 200000, 500000,
];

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
  // Connect industrial modules within 35 km of an operating hub
  return bestDistCm <= 3_500_000 ? nearest : null;
}

export function drawMineralAndFacilityTethers(
  context,
  renderState,
  width,
  height,
  cameraState,
  hoverSelection,
  animationMs,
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
    return null;
  })();

  // 1. Mineral deposit -> owning micro-depot extraction survey tethers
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
    const highlighted = focusedHubId === hub.id;
    const alpha = highlighted ? 0.54 : 0.24;

    if (typeof context.save === "function") context.save();
    if (typeof context.setLineDash === "function") context.setLineDash([2.5, 4.5]);
    context.beginPath();
    context.moveTo(patchPt.x, patchPt.y);
    context.lineTo(hubPt.x, hubPt.y);
    context.strokeStyle = `rgba(${rgb[0]}, ${rgb[1]}, ${rgb[2]}, ${alpha})`;
    context.lineWidth = highlighted ? 1.45 : 1.05;
    context.stroke();
    if (typeof context.restore === "function") context.restore();

    if (highlighted) {
      const t = (((animationMs / 3200) + 0.18 + idx * 0.27) % 1);
      const px = patchPt.x + (hubPt.x - patchPt.x) * t;
      const py = patchPt.y + (hubPt.y - patchPt.y) * t;
      context.fillStyle = `rgba(${Math.min(255, rgb[0] + 55)}, ${Math.min(255, rgb[1] + 55)}, ${Math.min(255, rgb[2] + 55)}, 0.88)`;
      context.fillRect(px - 2, py - 2, 4, 4);
    }
  }

  // 2. Industrial facility (smelter/factory/relay) -> hub power & feed conduit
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

    // Outer insulated conduit sheath
    context.beginPath();
    context.moveTo(hubPt.x, hubPt.y);
    context.lineTo(modPt.x, modPt.y);
    context.strokeStyle = highlighted ? "rgba(245, 158, 11, 0.26)" : "rgba(217, 119, 6, 0.16)";
    context.lineWidth = highlighted ? 4.6 : 3.2;
    context.stroke();

    // Inner copper power core
    if (typeof context.save === "function") context.save();
    if (typeof context.setLineDash === "function") context.setLineDash([5, 3]);
    context.beginPath();
    context.moveTo(hubPt.x, hubPt.y);
    context.lineTo(modPt.x, modPt.y);
    context.strokeStyle = highlighted ? "rgba(253, 224, 71, 0.86)" : "rgba(245, 158, 11, 0.64)";
    context.lineWidth = highlighted ? 1.7 : 1.25;
    context.stroke();
    if (typeof context.restore === "function") context.restore();

    // Midpoint power junction node
    const phase = highlighted ? (((animationMs / 2600) + 0.35 + idx * 0.25) % 1) : 0.5;
    const jx = hubPt.x + (modPt.x - hubPt.x) * phase;
    const jy = hubPt.y + (modPt.y - hubPt.y) * phase;
    context.fillStyle = highlighted ? "#fef08a" : "#fbbf24";
    context.fillRect(jx - 2.2, jy - 2.2, 4.4, 4.4);
  }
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
  // Left, center, and right precision caliper ticks
  context.moveTo(barStart + 0.5, barY - 4);
  context.lineTo(barStart + 0.5, barY + 4);
  context.moveTo(barMid + 0.5, barY - 2.5);
  context.lineTo(barMid + 0.5, barY + 2.5);
  context.moveTo(barEnd - 0.5, barY - 4);
  context.lineTo(barEnd - 0.5, barY + 4);
  context.stroke();
}
