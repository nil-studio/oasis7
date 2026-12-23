import { toCanvasPoint } from "./pixel_world_hotspot_projection.js";
import { drawMineralAndFacilityTethers, drawTacticalScaleRuler } from "./pixel_world_canvas_topology.js";
import {
  pixelWorldReadableAgentLabel,
  pixelWorldReadableLocationLabel,
  pixelWorldReadableModuleLabel,
} from "./pixel_world_identity.js";

const COMPOUND_PALETTE = {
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

const COMPOUND_LABELS = {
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

function drawGrid(context, width, height, cameraState) {
  const zoom = Math.max(0.5, Number(cameraState?.zoom) || 1);
  const panX = Number(cameraState?.pan_x_px) || 0;
  const panY = Number(cameraState?.pan_y_px) || 0;
  const gridStep = clamp(24 * zoom, 12, 72);
  const majorStep = gridStep * 4;
  const offsetX = ((panX % gridStep) + gridStep) % gridStep;
  const offsetY = ((panY % gridStep) + gridStep) % gridStep;

  context.strokeStyle = "rgba(99, 179, 255, 0.08)";
  context.lineWidth = 1;
  for (let x = offsetX; x <= width; x += gridStep) {
    context.beginPath();
    context.moveTo(x + 0.5, 0);
    context.lineTo(x + 0.5, height);
    context.stroke();
  }
  for (let y = offsetY; y <= height; y += gridStep) {
    context.beginPath();
    context.moveTo(0, y + 0.5);
    context.lineTo(width, y + 0.5);
    context.stroke();
  }

  const majorOffX = ((panX % majorStep) + majorStep) % majorStep;
  const majorOffY = ((panY % majorStep) + majorStep) % majorStep;
  context.strokeStyle = "rgba(110, 231, 183, 0.13)";
  for (let x = majorOffX; x <= width; x += majorStep) {
    context.beginPath();
    context.moveTo(x + 0.5, 0);
    context.lineTo(x + 0.5, height);
    context.stroke();
  }
  for (let y = majorOffY; y <= height; y += majorStep) {
    context.beginPath();
    context.moveTo(0, y + 0.5);
    context.lineTo(width, y + 0.5);
    context.stroke();
  }
}

function drawPillLabel(context, text, centerX, topY, { borderColor = "rgba(148, 163, 184, 0.42)", textColor = "#e5efe8", bgColor = "rgba(8, 15, 13, 0.86)" } = {}) {
  if (!text || typeof context.fillText !== "function") return;
  const label = String(text).slice(0, 22);
  context.font = "600 11.5px 'Noto Sans SC', 'PingFang SC', 'Microsoft YaHei', system-ui, sans-serif";
  const measured = typeof context.measureText === "function" ? context.measureText(label).width : label.length * 10;
  const padX = 7;
  const boxW = Math.ceil(measured + padX * 2);
  const boxH = 19;
  const left = Math.round(centerX - boxW / 2);
  const top = Math.round(topY);
  context.fillStyle = bgColor;
  context.fillRect(left, top, boxW, boxH);
  context.strokeStyle = borderColor;
  context.lineWidth = 1;
  context.strokeRect(left + 0.5, top + 0.5, boxW - 1, boxH - 1);
  context.fillStyle = textColor;
  context.textAlign = "center";
  context.textBaseline = "middle";
  context.fillText(label, centerX, top + boxH / 2 + 0.5);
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

function drawTerrainFragments(context, renderState, width, height, cameraState, isZh) {
  const bounds = renderState.world_bounds;
  if (!bounds) return;
  const zoom = clamp(Number(cameraState?.zoom) || 1, 0.6, 3.5);
  const fragments = (renderState.fragment_terrain || []).slice(0, 96);
  const showCompoundTag = fragments.length <= 12 || zoom >= 1.25;
  for (const [idx, patch] of fragments.entries()) {
    const pt = toCanvasPoint(patch.pos, bounds, width, height, cameraState);
    if (!pt) continue;
    const rgb = Array.isArray(patch.color) && patch.color.length >= 3
      ? patch.color
      : (COMPOUND_PALETTE[patch.dominant_compound] || COMPOUND_PALETTE.unknown);
    const baseSize = clamp((Number(patch.footprint_cm) || 320000) / 18000, 14, 34) * Math.sqrt(zoom);
    const half = baseSize / 2;
    context.fillStyle = "rgba(2, 8, 14, 0.55)";
    context.fillRect(pt.x - half + 2, pt.y - half + 2, baseSize, baseSize);
    context.fillStyle = `rgba(${rgb[0]}, ${rgb[1]}, ${rgb[2]}, 0.34)`;
    context.fillRect(pt.x - half, pt.y - half, baseSize, baseSize);
    context.strokeStyle = `rgba(${rgb[0]}, ${rgb[1]}, ${rgb[2]}, 0.72)`;
    context.lineWidth = 1.25;
    context.strokeRect(pt.x - half, pt.y - half, baseSize, baseSize);
    const inset = Math.max(4, baseSize * 0.44);
    context.fillStyle = `rgba(${Math.round(rgb[0] * 0.6)}, ${Math.round(rgb[1] * 0.6)}, ${Math.round(rgb[2] * 0.6)}, 0.58)`;
    context.fillRect(pt.x - inset / 2 + (idx % 2 === 0 ? -2 : 2), pt.y - inset / 2, inset, inset * 0.72);
    const fleck = Math.max(2.5, baseSize * 0.16);
    context.fillStyle = `rgba(${Math.min(255, rgb[0] + 55)}, ${Math.min(255, rgb[1] + 55)}, ${Math.min(255, rgb[2] + 55)}, 0.92)`;
    context.fillRect(pt.x - half + 3, pt.y - half + 3, fleck, fleck);
    context.fillRect(pt.x + half - fleck - 3, pt.y + half - fleck - 3, fleck, fleck);
    const compoundPair = COMPOUND_LABELS[patch.dominant_compound];
    if (showCompoundTag && compoundPair) {
      drawPillLabel(context, isZh ? compoundPair[0] : compoundPair[1], pt.x, pt.y + half + 4, {
        borderColor: `rgba(${rgb[0]}, ${rgb[1]}, ${rgb[2]}, 0.62)`,
        textColor: `rgb(${Math.min(255, rgb[0] + 65)}, ${Math.min(255, rgb[1] + 65)}, ${Math.min(255, rgb[2] + 65)})`,
        bgColor: "rgba(6, 13, 18, 0.86)",
      });
    }
  }
}

function drawMicroDepotHalos(context, renderState, width, height, cameraState, animationMs, isZh) {
  const bounds = renderState.world_bounds;
  if (!bounds || typeof context.arc !== "function") return;
  const worldSpanW = Math.max(1, Number(bounds.width_cm) || 1);
  const zoom = clamp(Number(cameraState?.zoom) || 1, 0.6, 3.5);
  for (const [idx, depot] of (renderState.micro_depot_facilities || []).entries()) {
    const pt = toCanvasPoint(depot.pos, bounds, width, height, cameraState);
    if (!pt) continue;
    const radiusCm = Number(depot.service_radius_cm ?? depot.serviceRadiusCm) || 600000;
    const radiusPx = clamp((radiusCm / worldSpanW) * (width * 0.84) * zoom, 32, 130);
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

    // Subtle radar scan arc along service perimeter
    const sweepAngle = (((animationMs / 4200) + idx * 0.45) % 1) * Math.PI * 2 - Math.PI * 0.65;
    context.beginPath();
    context.arc(pt.x, pt.y, radiusPx, sweepAngle, sweepAngle + 0.52);
    context.strokeStyle = degraded ? "rgba(251, 191, 36, 0.72)" : "rgba(110, 231, 183, 0.68)";
    context.lineWidth = 2.1;
    context.stroke();

    // Industrial throughput & upkeep capacity gauge docked on halo crest
    if (pct !== null) {
      const capText = isZh
        ? `${degraded ? "⚠ " : ""}储运 ${pct}%${unpaid ? "·欠费" : ""}`
        : `${degraded ? "! " : ""}Cap ${pct}%${unpaid ? "·unpaid" : ""}`;
      const gaugeY = Math.max(14, pt.y - radiusPx - 10);
      drawPillLabel(context, capText, pt.x, gaugeY, {
        borderColor: degraded ? "rgba(251, 146, 60, 0.75)" : "rgba(52, 211, 153, 0.62)",
        textColor: degraded ? "#fed7aa" : "#a7f3d0",
        bgColor: degraded ? "rgba(42, 20, 10, 0.9)" : "rgba(8, 26, 22, 0.88)",
      });
      const barW = 46;
      const barLeft = Math.round(pt.x - barW / 2);
      const barTop = Math.round(gaugeY + 21);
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
    const associated = matchesRef(sel) || matchesRef(activeRef);
    const status = String(link.status || "").toLowerCase();
    const blocked = status === "blocked";
    const degraded = status === "degraded";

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

    // In-transit cargo convoy packets traveling along active/degraded corridors
    if (!blocked) {
      const basePhase = ((animationMs / (degraded ? 5200 : 3400)) + 0.26 + idx * 0.33) % 1;
      const offsets = degraded ? [0] : [0, 0.5];
      for (const offset of offsets) {
        const t = (basePhase + offset) % 1;
        const px = fromPt.x + (toPt.x - fromPt.x) * t;
        const py = fromPt.y + (toPt.y - fromPt.y) * t;
        context.fillStyle = degraded
          ? "rgba(251, 146, 60, 0.28)"
          : (associated ? "rgba(250, 204, 21, 0.26)" : "rgba(52, 211, 153, 0.24)");
        context.fillRect(px - 4.5, py - 4.5, 9, 9);
        context.fillStyle = degraded ? "#fdba74" : (associated ? "#fef08a" : "#6ee7b7");
        context.fillRect(px - 2.2, py - 2.2, 4.4, 4.4);
      }
    }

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

    // Route haul distance & degraded/blocked hazard callout
    if (associated || blocked || degraded) {
      const distText = formatWorldRouteDistance(link.from, link.to);
      const hazardPrefix = blocked
        ? (isZh ? "⚠ 阻塞" : "! Blocked")
        : degraded
          ? (isZh ? "⚠ 限流" : "! Degraded")
          : "";
      const callout = [hazardPrefix, distText].filter(Boolean).join(" · ");
      if (callout) {
        let pillY = midY - 24;
        for (const agent of renderState.agents || []) {
          const apt = toCanvasPoint(agent.pos, bounds, width, height, cameraState);
          if (apt && Math.abs(apt.x - midX) < 82 && Math.abs((apt.y - 28) - pillY) < 20) {
            pillY = Math.min(pillY, apt.y - 50);
          }
        }
        drawPillLabel(context, callout, midX, pillY, {
          borderColor: blocked
            ? "rgba(248, 113, 113, 0.78)"
            : degraded
              ? "rgba(251, 146, 60, 0.78)"
              : "rgba(250, 204, 21, 0.62)",
          textColor: blocked ? "#fecaca" : degraded ? "#fed7aa" : "#fef3c7",
          bgColor: blocked ? "rgba(54, 14, 18, 0.92)" : degraded ? "rgba(45, 21, 10, 0.92)" : "rgba(20, 24, 15, 0.9)",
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
    const isSmelter = mod.active_smelter_hearth === true
      || mod.kind === "factory"
      || String(mod.factory_kind || "").toLowerCase().includes("smelter");
    const w = 22;
    const h = 17;

    // Thermal ember ground halo under active smelters/factories
    if (isSmelter && typeof context.arc === "function" && typeof context.fill === "function") {
      const emberRadius = 18 + 2.2 * Math.sin((animationMs / 300) + idx);
      context.beginPath();
      context.arc(pt.x, pt.y + 1, emberRadius, 0, Math.PI * 2);
      context.fillStyle = "rgba(245, 158, 11, 0.16)";
      context.fill();
    }

    // Foundation plate + industrial foundry chassis
    context.fillStyle = "rgba(3, 8, 12, 0.72)";
    context.fillRect(pt.x - w / 2 + 2, pt.y - h / 2 + 2, w, h);
    context.fillStyle = "#292524";
    context.fillRect(pt.x - w / 2, pt.y - h / 2, w, h);
    // Chimney stack + rising pixel smoke puffs + molten hearth core
    context.fillStyle = "#57534e";
    context.fillRect(pt.x + 3, pt.y - h / 2 - 6, 5, 6);
    if (isSmelter) {
      for (let puff = 0; puff < 3; puff += 1) {
        const cycle = (((animationMs / 1500) + 0.22 + puff * 0.33 + idx * 0.19) % 1);
        const puffX = pt.x + 5.5 + (puff - 1) * 2.4 + cycle * 4.5;
        const puffY = pt.y - h / 2 - 9 - cycle * 13;
        const puffSize = 3.2 + cycle * 2.8;
        context.fillStyle = puff === 0
          ? `rgba(251, 191, 36, ${(0.36 * (1 - cycle * 0.65)).toFixed(2)})`
          : `rgba(226, 232, 240, ${(0.34 * (1 - cycle * 0.7)).toFixed(2)})`;
        context.fillRect(puffX - puffSize / 2, puffY - puffSize / 2, puffSize, puffSize);
      }
    }
    context.fillStyle = "#f59e0b";
    context.fillRect(pt.x - 6, pt.y - 2.5, 8, 5.5);
    context.fillStyle = "#fef08a";
    context.fillRect(pt.x - 4, pt.y - 1, 4, 2.5);
    context.strokeStyle = isSelected ? "#fbbf24" : (isHovered ? "#38bdf8" : "#d97706");
    context.lineWidth = isSelected || isHovered ? 2 : 1.5;
    context.strokeRect(pt.x - w / 2, pt.y - h / 2, w, h);
    if (isSelected || isHovered) {
      drawCornerBrackets(context, pt.x, pt.y, 15, 4, isSelected ? "#fde68a" : "#7dd3fc", 1.8);
    }
    const label = pixelWorldReadableModuleLabel(mod, mod.id, isZh);
    drawPillLabel(context, label, pt.x, pt.y + 13, {
      borderColor: "rgba(245, 158, 11, 0.5)",
      textColor: "#fef3c7",
    });
  }

  for (const stamp of deriveLandmarkStamps(renderState).slice(0, 16)) {
    const pt = toCanvasPoint(stamp.pos, bounds, width, height, cameraState);
    if (!pt || !stamp.outline_glyph) continue;
    const bx = pt.x + 19;
    const by = pt.y - 18;
    context.fillStyle = "rgba(15, 23, 20, 0.92)";
    context.fillRect(bx - 8, by - 8, 16, 16);
    context.strokeStyle = "rgba(244, 193, 93, 0.72)";
    context.lineWidth = 1.1;
    context.strokeRect(bx - 8, by - 8, 16, 16);
    if (typeof context.fillText === "function") {
      context.font = "700 10px 'Noto Sans SC', system-ui, sans-serif";
      context.fillStyle = "#fde68a";
      context.textAlign = "center";
      context.textBaseline = "middle";
      context.fillText(String(stamp.outline_glyph), bx, by + 0.5);
    }
  }
}

function drawHotspotBeacons(context, renderState, width, height, cameraState, animationMs) {
  const bounds = renderState.world_bounds;
  if (!bounds || typeof context.fill !== "function") return;
  for (const [idx, hs] of (renderState.visual_hotspots || []).slice(0, 12).entries()) {
    const pt = toCanvasPoint(hs.pos, bounds, width, height, cameraState);
    if (!pt) continue;
    const isBlocker = hs.kind === "blocker";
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
    const r = 8.5;
    context.beginPath();
    context.moveTo(pt.x, pt.y - r);
    context.lineTo(pt.x + r, pt.y);
    context.lineTo(pt.x, pt.y + r);
    context.lineTo(pt.x - r, pt.y);
    if (typeof context.closePath === "function") context.closePath();
    context.fillStyle = isBlocker ? "rgba(239, 68, 68, 0.9)" : "rgba(245, 158, 11, 0.9)";
    context.fill();
    context.strokeStyle = isBlocker ? "#fecaca" : "#fef3c7";
    context.lineWidth = 1.5;
    context.stroke();
    if (typeof context.fillText === "function") {
      context.font = "800 10px system-ui, sans-serif";
      context.fillStyle = "#090d0b";
      context.textAlign = "center";
      context.textBaseline = "middle";
      context.fillText(isBlocker ? "!" : "◆", pt.x, pt.y + 0.5);
    }
  }
}

function drawBridgeFrame(canvas, renderState, cameraState, animationMs, hoverSelection = null) {
  const context = canvas.getContext("2d");
  if (!context) {
    throw new Error("2d canvas context unavailable");
  }

  const { width, height } = syncLogicalCanvasSize(canvas, context);
  const isZh = isZhRenderState(renderState);
  context.clearRect(0, 0, width, height);

  context.fillStyle = "#09131b";
  context.fillRect(0, 0, width, height);

  drawGrid(context, width, height, cameraState);
  drawMicroDepotHalos(context, renderState, width, height, cameraState, animationMs, isZh);
  drawMineralAndFacilityTethers(context, renderState, width, height, cameraState, hoverSelection, animationMs);
  drawTerrainFragments(context, renderState, width, height, cameraState, isZh);
  drawSupplyRoutes(context, renderState, width, height, cameraState, animationMs, hoverSelection, isZh);
  drawAgentAssignmentTethers(context, renderState, width, height, cameraState, hoverSelection);
  drawModulesAndStamps(context, renderState, width, height, cameraState, hoverSelection, isZh, animationMs);

  for (const location of renderState.locations || []) {
    const point = toCanvasPoint(location.pos, renderState.world_bounds, width, height, cameraState);
    if (!point) continue;
    const isSelected = renderState.selection?.kind === "location" && renderState.selection?.id === location.id;
    const isHovered = hoverSelection?.kind === "location" && hoverSelection?.id === location.id;
    const isPrimary = location.marker_role === "primary_hub";
    const pulse = 1 + (0.05 * Math.sin((animationMs / 380) + location.id.length));
    const size = (isPrimary ? 20 : 17) * pulse;
    const padSize = size + 10;
    // Stepped industrial foundation apron
    context.fillStyle = "rgba(11, 29, 34, 0.58)";
    context.fillRect(point.x - padSize / 2, point.y - padSize / 2, padSize, padSize);
    context.strokeStyle = isPrimary ? "rgba(110, 231, 183, 0.34)" : "rgba(94, 234, 212, 0.25)";
    context.lineWidth = 1;
    context.strokeRect(point.x - padSize / 2, point.y - padSize / 2, padSize, padSize);
    // Contact shadow
    context.fillStyle = "rgba(2, 6, 14, 0.65)";
    context.fillRect(point.x - (size / 2) + 2, point.y - (size / 2) + 2, size, size);
    // Hub structure pad + core beacon
    context.fillStyle = isPrimary ? "rgba(16, 85, 62, 0.92)" : "rgba(18, 66, 72, 0.9)";
    context.fillRect(point.x - (size / 2), point.y - (size / 2), size, size);
    context.strokeStyle = isSelected ? "#fbbf24" : (isHovered ? "#38bdf8" : "rgba(110, 231, 183, 0.96)");
    context.lineWidth = isSelected || isHovered ? 2.2 : 1.6;
    context.strokeRect(point.x - (size / 2), point.y - (size / 2), size, size);
    context.fillStyle = isPrimary ? "#6ee7b7" : "#5eead4";
    context.fillRect(point.x - 3.5, point.y - 3.5, 7, 7);
    drawCornerBrackets(
      context,
      point.x,
      point.y,
      size / 2 + (isSelected ? 6 : 4),
      5,
      isSelected ? "#fde68a" : (isHovered ? "#7dd3fc" : "rgba(110, 231, 183, 0.65)"),
      isSelected ? 2.2 : 1.4,
    );
    const locLabel = pixelWorldReadableLocationLabel(location, location.id, isZh);
    drawPillLabel(context, locLabel, point.x, point.y + padSize / 2 + 5, {
      borderColor: isSelected ? "rgba(251, 191, 36, 0.72)" : "rgba(110, 231, 183, 0.45)",
      textColor: isSelected ? "#fef3c7" : "#d1fae5",
    });
  }

  drawHotspotBeacons(context, renderState, width, height, cameraState, animationMs);

  for (const [index, agent] of (renderState.agents || []).entries()) {
    const point = toCanvasPoint(agent.pos, renderState.world_bounds, width, height, cameraState)
      || fallbackPointForEntity(agent.id, width, height, cameraState);
    const isSelected = renderState.selection?.kind === "agent" && renderState.selection?.id === agent.id;
    const isHovered = hoverSelection?.kind === "agent" && hoverSelection?.id === agent.id;
    const pulse = 1 + (0.08 * Math.sin((animationMs / 240) + index));
    const size = (isSelected ? 16 : 13.5) * pulse;
    context.fillStyle = "rgba(2, 6, 14, 0.72)";
    context.fillRect(point.x - (size / 2) + 1.5, point.y + (size / 2) - 1, size, 3.5);
    context.fillStyle = isSelected ? "#fde68a" : "#93c5fd";
    context.fillRect(point.x - 1, point.y - (size / 2) - 4, 2, 4);
    context.fillStyle = isSelected ? "#f59e0b" : "#3b82f6";
    context.fillRect(point.x - (size / 2), point.y - (size / 2), size, size);
    context.fillStyle = isSelected ? "#fffbeb" : "#e0f2fe";
    context.fillRect(point.x - (size * 0.3), point.y - (size * 0.22), size * 0.6, Math.max(2.5, size * 0.22));
    context.strokeStyle = isSelected ? "#fef08a" : (isHovered ? "#7dd3fc" : "#bfdbfe");
    context.lineWidth = 1.8;
    context.strokeRect(point.x - (size / 2), point.y - (size / 2), size, size);
    if (isSelected || isHovered) {
      drawCornerBrackets(
        context,
        point.x,
        point.y,
        size / 2 + 6,
        5,
        isSelected ? "#fbbf24" : "#38bdf8",
        2.2,
      );
    }
    const agentLabel = pixelWorldReadableAgentLabel(agent, agent.id, isZh);
    drawPillLabel(context, agentLabel, point.x, point.y - size / 2 - 26, {
      borderColor: isSelected ? "rgba(251, 191, 36, 0.85)" : "rgba(96, 165, 250, 0.48)",
      textColor: isSelected ? "#fffbeb" : "#e0f2fe",
      bgColor: isSelected ? "rgba(38, 27, 10, 0.92)" : "rgba(10, 18, 28, 0.88)",
    });
  }

  drawTacticalScaleRuler(context, renderState, width, height, cameraState, isZh);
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
  let lastHoverId = null;
  let currentHoverSelection = null;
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

  function stepZoom(factor) {
    if (!mountedCanvas) return;
    const nextZoom = clamp(cameraState.zoom * factor, 0.6, 3.5);
    if (Math.abs(nextZoom - cameraState.zoom) < 0.001) return;
    cameraState = { ...cameraState, zoom: nextZoom };
    renderCurrentFrame();
    emitCameraState();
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
    return null;
  }

  function centerCameraOnSelection(hit) {
    if (!mountedCanvas || !lastRenderState?.world_bounds) return false;
    const pos = findEntityWorldPos(hit);
    if (!pos) return false;
    const { width, height } = logicalDimensions(mountedCanvas);
    const unpanned = toCanvasPoint(
      pos,
      lastRenderState.world_bounds,
      width,
      height,
      { zoom: cameraState.zoom, pan_x_px: 0, pan_y_px: 0 },
    );
    if (!unpanned) return false;
    cameraState = {
      ...cameraState,
      pan_x_px: Math.round((width / 2) - unpanned.x),
      pan_y_px: Math.round((height / 2) - unpanned.y),
    };
    renderCurrentFrame();
    emitCameraState();
    return true;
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
        left: point.x - 12,
        top: point.y - 12,
        right: point.x + 12,
        bottom: point.y + 12,
      });
    }

    hitRegions = nextRegions;
  }

  function renderCurrentFrame(animationMs = lastAnimationMs) {
    if (!mountedCanvas || !lastRenderState) return;
    lastAnimationMs = animationMs;
    drawBridgeFrame(mountedCanvas, lastRenderState, cameraState, animationMs, currentHoverSelection);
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
        return { kind: region.kind, id: region.id };
      }
    }
    return null;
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
        if (lastHoverId !== null) {
          lastHoverId = null;
          currentHoverSelection = null;
          renderCurrentFrame();
          emit({ type: "hover_entity", selection: null });
        }
        canvas.style.cursor = "default";
        return;
      }
      const hit = hitTest(eventPoint(canvas, event));
      const hoverKey = hit ? `${hit.kind}/${hit.id}` : null;
      if (hoverKey === lastHoverId) return;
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
      stepZoom(event.deltaY < 0 ? 1.12 : 0.89);
    };
    boundClick = (event) => {
      if (suppressNextClick) {
        suppressNextClick = false;
        return;
      }
      const hit = hitTest(eventPoint(canvas, event));
      if (!hit) return;
      emit({ type: "select_entity", selection: hit });
    };
    boundDblClick = (event) => {
      const hit = hitTest(eventPoint(canvas, event));
      if (!hit) return;
      event.preventDefault();
      emit({ type: "select_entity", selection: hit });
      centerCameraOnSelection(hit);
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
    resetCamera() {
      if (!mountedCanvas) return;
      cameraState = createInitialCameraState();
      renderCurrentFrame();
      emitCameraState();
    },
    centerOnSelection(selection) {
      return centerCameraOnSelection(selection || lastRenderState?.selection);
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
    getLastRenderState() {
      return lastRenderState;
    },
  };
}
