import { pixelWorldSelectionMatches } from "./pixel_world_identity.js";
// Pure Canvas2D Round 32 Architectural CAD Blueprint Holodeck, Dual-Layer
// Luminous Plasma/Power Conduit Beams, Squadron Formation Halos, and
// Concentric Meteorological Storm Isobar Shockwave Rings.
// - Ultra-Blueprint (>= 235% zoom): Renders world-locked Hub Apron Docking Bay
//   Quadrant Rings, 45-degree CAD Dimension Extension Calipers (PAD-01 / 机坪-01),
//   and Diegetic Radial Structural Durability Arc Gauges (DUR 94% / 耐久 94%).
// - Luminous Conduits (>= 125% zoom): Upgrades mineral-to-hub slurry tethers
//   and facility-to-hub power/feedstock tethers into dual-layer compound-tinted
//   plasma sheaths with crisp optical core filaments and directional chevrons.
// - Metropolis Overview Craft: Adds orbital Squadron Formation Halos around
//   folded +N Fleet lead rovers and concentric storm isobar shockwave arcs
//   around active/forecast spatial crises without extra text clutter.

import { resolveEffectiveSpatialCrises } from "./pixel_world_beacons_crises.js";
import { classifyFacilityVisualRole } from "./pixel_world_facility_hazards.js";
import { toCanvasPoint } from "./pixel_world_hotspot_projection.js";
import {
  resolveAgentOperationalHealth,
  resolveCanvasRightSafeLimit,
  resolveLocationDepotRecord,
} from "./pixel_world_tactical_units.js";
import { computeWorldProjectedRadiusPx } from "./pixel_world_zoom_cartography.js";
import {
  isCanvasEntityWithinVisibleStage,
  resolveSemanticZoomProfile,
} from "./pixel_world_zoom_lod.js";

const CONDUIT_COMPOUND_RGB = {
  silicate_matrix: [152, 174, 122],
  iron_nickel_alloy: [203, 213, 225],
  water_ice: [125, 211, 252],
  hydrated_mineral: [96, 165, 250],
  carbonaceous_organic: [168, 162, 158],
  sulfide_ore: [250, 204, 21],
  rare_earth_oxide: [192, 132, 252],
  uranium_bearing_ore: [163, 230, 53],
  thorium_bearing_ore: [244, 114, 182],
  unknown: [148, 163, 184],
};

function clamp(v, lo, hi) {
  return Math.max(lo, Math.min(hi, v));
}

function resolveModuleParentHub(mod, locations) {
  if (!mod || !Array.isArray(locations) || !locations.length) return null;
  const explicitId = mod.location_id || mod.anchor?.data?.location_id || null;
  if (explicitId) {
    const found = locations.find((l) => l?.id === explicitId);
    if (found?.pos) return found;
  }
  const pos = mod.pos || mod.anchor?.data?.pos;
  if (!pos) return null;
  let best = null;
  let bestDist = Infinity;
  for (const loc of locations) {
    if (!loc?.pos) continue;
    const d = Math.hypot(
      Number(loc.pos.x_cm) - Number(pos.x_cm),
      Number(loc.pos.y_cm) - Number(pos.y_cm),
    );
    if (d < bestDist) {
      bestDist = d;
      best = loc;
    }
  }
  return bestDist <= 3_500_000 ? best : null;
}

export function resolveHubDurabilityPct(location) {
  const ppm = Number(location?.durability_ppm ?? location?.durabilityPpm);
  if (!Number.isFinite(ppm) || ppm <= 0) return null;
  return clamp(Math.round(ppm / 10_000), 0, 100);
}

export function drawBlueprintHubApronHolodeck(
  context,
  renderState,
  width,
  height,
  cameraState,
  animationMs = 0,
  isZh = false,
  pillRects = null,
) {
  const bounds = renderState?.world_bounds;
  const locations = renderState?.locations || [];
  if (!bounds || !locations.length || typeof context.arc !== "function") {
    return { apronRings: 0 };
  }
  const profile = resolveSemanticZoomProfile(cameraState);
  if (!profile.isBlueprint || profile.zoom < 2.35) {
    return { apronRings: 0 };
  }

  const rightSafe = resolveCanvasRightSafeLimit(width);
  const sel = renderState?.selection;
  let apronRings = 0;

  for (const [idx, loc] of locations.entries()) {
    if (!loc?.pos) continue;
    const pt = toCanvasPoint(loc.pos, bounds, width, height, cameraState);
    if (!isCanvasEntityWithinVisibleStage(pt, width, height, rightSafe, 36)) continue;

    const apronRadiusCm = loc.marker_role === "primary_hub" ? 560_000 : 440_000;
    const rawRadiusPx = computeWorldProjectedRadiusPx(loc.pos, apronRadiusCm, bounds, width, height, cameraState);
    const rApron = clamp(rawRadiusPx, 92, 168);
    const rInner = Math.round(rApron * 0.62);
    const isSelected = sel?.kind === "location" && sel?.id === loc.id;
    const depot = resolveLocationDepotRecord(loc, renderState);
    const degraded = Boolean(depot?.degraded);

    const primaryStroke = degraded
      ? "rgba(251, 146, 60, 0.44)"
      : isSelected
        ? "rgba(250, 204, 21, 0.36)"
        : "rgba(56, 189, 248, 0.32)";
    const accentStroke = degraded
      ? "rgba(253, 186, 116, 0.76)"
      : isSelected
        ? "rgba(253, 224, 71, 0.72)"
        : "rgba(94, 234, 212, 0.66)";

    if (typeof context.save === "function") context.save();

    // Subtle radial apron deck illumination pool
    if (typeof context.createRadialGradient === "function" && typeof context.fill === "function") {
      const grad = context.createRadialGradient(pt.x, pt.y, rInner * 0.35, pt.x, pt.y, rApron);
      grad.addColorStop(0, degraded ? "rgba(251, 146, 60, 0.055)" : "rgba(56, 189, 248, 0.048)");
      grad.addColorStop(0.75, "rgba(16, 185, 129, 0.022)");
      grad.addColorStop(1, "rgba(5, 13, 22, 0)");
      context.fillStyle = grad;
      context.beginPath();
      context.arc(pt.x, pt.y, rApron, 0, Math.PI * 2);
      context.fill();
    }

    // Inner precision docking taxiway ring
    if (typeof context.setLineDash === "function") context.setLineDash([3, 5]);
    context.strokeStyle = "rgba(125, 211, 252, 0.2)";
    context.lineWidth = 1;
    context.beginPath();
    context.arc(pt.x, pt.y, rInner, 0, Math.PI * 2);
    context.stroke();
    if (typeof context.setLineDash === "function") context.setLineDash([]);

    // 4 segmented aerospace docking bay quadrant arcs + bay threshold ticks
    const gapRad = 0.14;
    for (let q = 0; q < 4; q += 1) {
      const a0 = q * (Math.PI / 2) + gapRad;
      const a1 = (q + 1) * (Math.PI / 2) - gapRad;
      context.strokeStyle = primaryStroke;
      context.lineWidth = 1.25;
      context.beginPath();
      context.arc(pt.x, pt.y, rApron, a0, a1);
      context.stroke();

      if (typeof context.moveTo === "function" && typeof context.lineTo === "function") {
        for (const edge of [a0, a1]) {
          context.strokeStyle = accentStroke;
          context.lineWidth = 1.2;
          context.beginPath();
          context.moveTo(pt.x + Math.cos(edge) * (rApron - 5), pt.y + Math.sin(edge) * (rApron - 5));
          context.lineTo(pt.x + Math.cos(edge) * (rApron + 4), pt.y + Math.sin(edge) * (rApron + 4));
          context.stroke();
        }
      }
    }

    // Slow counter-rotating CAD alignment Vernier arc
    const sweep = -(((animationMs / 7800) + idx * 0.31) % 1) * Math.PI * 2;
    context.strokeStyle = accentStroke;
    context.lineWidth = 1.9;
    context.beginPath();
    context.arc(pt.x, pt.y, rApron, sweep, sweep + 0.34);
    context.stroke();

    // Collect nearby rover/facility screen points so CAD caliper & durability arc dock in open bays
    const obstaclePts = [];
    for (const ag of renderState?.agents || []) {
      const apt = toCanvasPoint(ag?.pos, bounds, width, height, cameraState);
      if (apt) obstaclePts.push(apt, { x: apt.x, y: apt.y - 46 }, { x: apt.x - 48, y: apt.y - 46 });
    }
    for (const mod of renderState?.module_visual_entities || []) {
      const mpt = toCanvasPoint(mod?.pos || mod?.anchor?.data?.pos, bounds, width, height, cameraState);
      if (mpt) obstaclePts.push(mpt);
    }
    const clearanceScore = (ang) => {
      const tx = pt.x + Math.cos(ang) * (rApron + 38);
      const ty = pt.y + Math.sin(ang) * (rApron + 16);
      if (ty < 134 || ty > height - 96 || tx < 96 || tx + 115 > rightSafe) return -1;
      let minDist = 999;
      for (const op of obstaclePts) {
        minDist = Math.min(minDist, Math.hypot(op.x - tx, op.y - ty));
      }
      return minDist;
    };

    // Architectural CAD Dimension Extension Caliper & Pad Spec Stamp (prefers clear Eastern / NNE bay)
    const diamKm = ((apronRadiusCm * 2) / 100_000).toFixed(1);
    const padNum = String(idx + 1).padStart(2, "0");
    const padLabel = isZh
      ? `机坪-${padNum} · Ø ${diamKm} km`
      : `PAD-${padNum} · Ø ${diamKm} km`;
    const candidateAngles = [-0.15, Math.PI * 0.14, -Math.PI * 0.56, Math.PI * 0.06, -Math.PI * 0.36];
    let calAngle = candidateAngles[0];
    let bestClearance = -2;
    for (const cand of candidateAngles) {
      const sc = clearanceScore(cand);
      if (sc > bestClearance) {
        bestClearance = sc;
        calAngle = cand;
      }
    }
    const wx0 = pt.x + Math.cos(calAngle) * rInner;
    const wy0 = pt.y + Math.sin(calAngle) * rInner;
    const wx1 = pt.x + Math.cos(calAngle) * (rApron + 12);
    const wy1 = pt.y + Math.sin(calAngle) * (rApron + 12);

    if (
      wy1 > 128
      && wx1 + 118 < rightSafe
      && typeof context.moveTo === "function"
      && typeof context.lineTo === "function"
    ) {
      context.strokeStyle = "rgba(125, 211, 252, 0.46)";
      context.lineWidth = 1.05;
      context.beginPath();
      context.moveTo(wx0, wy0);
      context.lineTo(wx1, wy1);
      context.lineTo(wx1 + 20, wy1);
      context.stroke();

      if (typeof context.fillText === "function") {
        context.font = "600 9.4px 'JetBrains Mono', 'Noto Sans SC', system-ui, monospace";
        const tw = typeof context.measureText === "function" ? context.measureText(padLabel).width : padLabel.length * 5.8;
        const bw = Math.ceil(tw + 12);
        const bx = Math.round(wx1 + 22);
        const by = Math.round(wy1 - 7.5);
        context.fillStyle = "rgba(5, 16, 26, 0.88)";
        context.fillRect(bx, by, bw, 15);
        if (typeof context.strokeRect === "function") {
          context.strokeStyle = "rgba(94, 234, 212, 0.42)";
          context.lineWidth = 0.9;
          context.strokeRect(bx + 0.5, by + 0.5, bw - 1, 14);
        }
        context.fillStyle = "#a5f3fc";
        context.textAlign = "left";
        context.textBaseline = "middle";
        context.fillText(padLabel, bx + 6, by + 7.8);
        if (Array.isArray(pillRects)) pillRects.push({ x: bx - 4, y: by - 3, w: bw + 8, h: 21 });
      }
    }

    // Diegetic Radial Structural Durability Arc Gauge (open due-West 180-deg apron rim)
    const durPct = resolveHubDurabilityPct(loc);
    if (durPct !== null) {
      const gRadius = rApron + 7;
      const gStart = Math.PI * 0.88;
      const gSpan = Math.PI * 0.24;
      const gFillEnd = gStart + gSpan * (durPct / 100);
      const durGood = durPct >= 70 && !degraded;

      context.strokeStyle = "rgba(15, 23, 42, 0.84)";
      context.lineWidth = 3.6;
      context.beginPath();
      context.arc(pt.x, pt.y, gRadius, gStart, gStart + gSpan);
      context.stroke();

      context.strokeStyle = durGood ? "rgba(52, 211, 153, 0.88)" : "rgba(251, 146, 60, 0.92)";
      context.lineWidth = 2.6;
      context.beginPath();
      context.arc(pt.x, pt.y, gRadius, gStart, gFillEnd);
      context.stroke();

      const midA = gStart + gSpan * 0.5;
      const gx = pt.x + Math.cos(midA) * (gRadius + 10);
      const gy = pt.y + Math.sin(midA) * (gRadius + 10);
      if (gy > 124 && gx > 84 && typeof context.fillText === "function") {
        const durLabel = isZh ? `耐久 ${durPct}%` : `DUR ${durPct}%`;
        context.font = "700 9.2px 'JetBrains Mono', 'Noto Sans SC', system-ui, monospace";
        const tw = typeof context.measureText === "function" ? context.measureText(durLabel).width : durLabel.length * 5.8;
        const bw = Math.ceil(tw + 10);
        const bx = Math.round(gx - bw - 2);
        const by = Math.round(gy - 7);
        context.fillStyle = "rgba(5, 18, 24, 0.88)";
        context.fillRect(bx, by, bw, 14);
        if (typeof context.strokeRect === "function") {
          context.strokeStyle = durGood ? "rgba(52, 211, 153, 0.48)" : "rgba(251, 146, 60, 0.58)";
          context.lineWidth = 0.85;
          context.strokeRect(bx + 0.5, by + 0.5, bw - 1, 13);
        }
        context.fillStyle = durGood ? "#a7f3d0" : "#fed7aa";
        context.textAlign = "center";
        context.textBaseline = "middle";
        context.fillText(durLabel, bx + bw / 2, by + 7.3);
      }
    }

    if (typeof context.restore === "function") context.restore();
    apronRings += 1;
  }

  return { apronRings };
}

function drawOpticalConduitBeamSegment(
  context,
  fromPt,
  toPt,
  rgb,
  {
    highlighted = false,
    isBlueprint = false,
    animationMs = 0,
    phaseSeed = 0,
  } = {},
) {
  if (!fromPt || !toPt || typeof context.moveTo !== "function" || typeof context.lineTo !== "function") return;
  const dx = toPt.x - fromPt.x;
  const dy = toPt.y - fromPt.y;
  const span = Math.hypot(dx, dy);
  if (span < 26) return;

  if (typeof context.save === "function") context.save();

  // Layer 1: Wide soft compound/power plasma sheath
  const sheathAlpha = highlighted ? 0.22 : (isBlueprint ? 0.16 : 0.125);
  context.beginPath();
  context.moveTo(fromPt.x, fromPt.y);
  context.lineTo(toPt.x, toPt.y);
  context.strokeStyle = `rgba(${rgb[0]}, ${rgb[1]}, ${rgb[2]}, ${sheathAlpha})`;
  context.lineWidth = isBlueprint ? 7.2 : 5.4;
  context.stroke();

  // Layer 2: Crisp luminous optical core filament
  const hiR = Math.min(255, rgb[0] + 60);
  const hiG = Math.min(255, rgb[1] + 60);
  const hiB = Math.min(255, rgb[2] + 60);
  context.beginPath();
  context.moveTo(fromPt.x, fromPt.y);
  context.lineTo(toPt.x, toPt.y);
  context.strokeStyle = `rgba(${hiR}, ${hiG}, ${hiB}, ${highlighted ? 0.64 : 0.44})`;
  context.lineWidth = isBlueprint ? 1.35 : 1.1;
  context.stroke();

  // Layer 3: Gliding directional energy chevron pulses along conduit vector
  const ux = dx / span;
  const uy = dy / span;
  const nx = -uy;
  const ny = ux;
  const chevronCount = isBlueprint && span >= 140 ? 2 : 1;
  const wing = isBlueprint ? 4.4 : 3.6;

  for (let c = 0; c < chevronCount; c += 1) {
    const tRaw = ((animationMs / 2500) + phaseSeed + c * 0.5) % 1;
    const t = 0.16 + tRaw * 0.68;
    const cx = fromPt.x + dx * t;
    const cy = fromPt.y + dy * t;

    context.beginPath();
    context.moveTo(cx - ux * wing + nx * (wing * 0.78), cy - uy * wing + ny * (wing * 0.78));
    context.lineTo(cx + ux * (wing * 0.65), cy + uy * (wing * 0.65));
    context.lineTo(cx - ux * wing - nx * (wing * 0.78), cy - uy * wing - ny * (wing * 0.78));
    context.strokeStyle = `rgba(${Math.min(255, rgb[0] + 95)}, ${Math.min(255, rgb[1] + 95)}, ${Math.min(255, rgb[2] + 95)}, 0.88)`;
    context.lineWidth = isBlueprint ? 1.75 : 1.45;
    context.stroke();
  }

  if (typeof context.restore === "function") context.restore();
}

export function drawLuminousResourceAndPowerConduits(
  context,
  renderState,
  width,
  height,
  cameraState,
  animationMs = 0,
  hoverSelection = null,
) {
  const bounds = renderState?.world_bounds;
  const locations = renderState?.locations || [];
  if (!bounds || !locations.length) return { mineralBeams: 0, facilityBeams: 0 };

  const profile = resolveSemanticZoomProfile(cameraState);
  if (profile.zoom < 1.25) return { mineralBeams: 0, facilityBeams: 0 };

  const activeRef = hoverSelection || renderState?.selection || null;
  let mineralBeams = 0;
  let facilityBeams = 0;

  for (const [idx, patch] of (renderState?.fragment_terrain || []).slice(0, 28).entries()) {
    if (!patch?.location_id || !patch?.pos) continue;
    const hub = locations.find((l) => l?.id === patch.location_id);
    if (!hub?.pos) continue;
    const patchPt = toCanvasPoint(patch.pos, bounds, width, height, cameraState);
    const hubPt = toCanvasPoint(hub.pos, bounds, width, height, cameraState);
    if (!patchPt || !hubPt) continue;
    const span = Math.hypot(hubPt.x - patchPt.x, hubPt.y - patchPt.y);
    if (span < 26 || span > width * 0.62 * Math.max(1, profile.zoom)) continue;

    const rgb = Array.isArray(patch.color) && patch.color.length >= 3
      ? patch.color
      : (CONDUIT_COMPOUND_RGB[patch.dominant_compound] || CONDUIT_COMPOUND_RGB.unknown);
    const highlighted = Boolean(
      (activeRef?.kind === "fragment" && activeRef.id === patch.id)
      || (activeRef?.kind === "location" && activeRef.id === hub.id),
    );
    drawOpticalConduitBeamSegment(context, patchPt, hubPt, rgb, {
      highlighted,
      isBlueprint: profile.isBlueprint,
      animationMs,
      phaseSeed: idx * 0.23,
    });
    mineralBeams += 1;
  }

  for (const [idx, mod] of (renderState?.module_visual_entities || []).slice(0, 24).entries()) {
    const modPos = mod?.pos || mod?.anchor?.data?.pos;
    if (!modPos) continue;
    const hub = resolveModuleParentHub(mod, locations);
    if (!hub?.pos) continue;
    const modPt = toCanvasPoint(modPos, bounds, width, height, cameraState);
    const hubPt = toCanvasPoint(hub.pos, bounds, width, height, cameraState);
    if (!modPt || !hubPt) continue;

    const role = classifyFacilityVisualRole(mod);
    const rgb = role === "power_array"
      ? [56, 189, 248]
      : role === "beacon_relay"
        ? [52, 211, 153]
        : [251, 191, 36];
    const fromPt = role === "smelter" ? hubPt : modPt;
    const toPt = role === "smelter" ? modPt : hubPt;
    const highlighted = Boolean(
      pixelWorldSelectionMatches(activeRef, "module_visual", mod.id)
      || (activeRef?.kind === "location" && activeRef.id === hub.id),
    );
    drawOpticalConduitBeamSegment(context, fromPt, toPt, rgb, {
      highlighted,
      isBlueprint: profile.isBlueprint,
      animationMs,
      phaseSeed: 0.14 + idx * 0.31,
    });
    facilityBeams += 1;
  }

  return { mineralBeams, facilityBeams };
}

export function drawSquadronFormationHalo(
  context,
  agent,
  leadPoint,
  wingmanCount,
  renderState,
  isSelected = false,
  animationMs = 0,
) {
  if (!leadPoint || !(wingmanCount > 0) || typeof context.arc !== "function") return false;
  const health = resolveAgentOperationalHealth(agent, renderState);
  const degraded = Boolean(health?.atDegradedDepot);
  const r = 19.5 + Math.min(wingmanCount, 4) * 1.9;
  const baseRot = ((animationMs / 6800) % 1) * Math.PI * 2;

  if (typeof context.save === "function") context.save();

  // Soft orbital formation aura
  context.beginPath();
  context.arc(leadPoint.x, leadPoint.y, r, 0, Math.PI * 2);
  context.fillStyle = degraded
    ? "rgba(251, 146, 60, 0.08)"
    : isSelected
      ? "rgba(250, 204, 21, 0.09)"
      : "rgba(56, 189, 248, 0.085)";
  if (typeof context.fill === "function") context.fill();

  // 3-segment rotating tactical squadron formation arcs
  const segStroke = degraded
    ? "rgba(251, 146, 60, 0.68)"
    : isSelected
      ? "rgba(250, 204, 21, 0.78)"
      : "rgba(56, 189, 248, 0.68)";
  context.strokeStyle = segStroke;
  context.lineWidth = 1.45;
  const arcCount = Math.min(4, Math.max(2, wingmanCount + 1));
  const step = (Math.PI * 2) / arcCount;
  for (let i = 0; i < arcCount; i += 1) {
    const a0 = baseRot + i * step + 0.18;
    const a1 = baseRot + (i + 1) * step - 0.18;
    context.beginPath();
    context.arc(leadPoint.x, leadPoint.y, r, a0, a1);
    context.stroke();
  }

  if (typeof context.restore === "function") context.restore();
  return true;
}

export function drawStormIsobarShockwaveField(
  context,
  renderState,
  width,
  height,
  cameraState,
  animationMs = 0,
) {
  const bounds = renderState?.world_bounds;
  const crises = resolveEffectiveSpatialCrises(renderState);
  if (!bounds || !crises.length || typeof context.arc !== "function") {
    return { stormFields: 0 };
  }

  let stormFields = 0;
  for (const [idx, crisis] of crises.slice(0, 8).entries()) {
    if (!crisis?.pos) continue;
    const pt = toCanvasPoint(crisis.pos, bounds, width, height, cameraState);
    if (!pt) continue;
    const baseRadiusCm = Number(crisis.radius_cm ?? crisis.radiusCm) || 520_000;
    const basePx = clamp(
      computeWorldProjectedRadiusPx(crisis.pos, baseRadiusCm, bounds, width, height, cameraState),
      26,
      190,
    );
    const isForecast = String(crisis.phase || "").toLowerCase().includes("forecast")
      || Number(crisis.lead_ticks_remaining ?? crisis.leadTicksRemaining) > 0;

    if (typeof context.save === "function") context.save();

    // Outer meteorological isobar pressure contour arcs (zero text clutter)
    for (const [ringIdx, mult] of [1.34, 1.68].entries()) {
      const rIso = basePx * mult;
      if (typeof context.setLineDash === "function") {
        context.setLineDash(ringIdx === 0 ? [5, 5] : [2.5, 6.5]);
      }
      context.strokeStyle = isForecast
        ? `rgba(251, 191, 36, ${ringIdx === 0 ? 0.24 : 0.14})`
        : `rgba(248, 113, 113, ${ringIdx === 0 ? 0.28 : 0.16})`;
      context.lineWidth = ringIdx === 0 ? 1.15 : 0.95;
      context.beginPath();
      context.arc(pt.x, pt.y, rIso, 0, Math.PI * 2);
      context.stroke();
    }
    if (typeof context.setLineDash === "function") context.setLineDash([]);

    // Animated outward-propagating storm-front shear shockwave arc
    const wave = ((animationMs / 2900) + idx * 0.37) % 1;
    const rWave = basePx * (1.05 + wave * 0.72);
    const waveAlpha = ((1 - wave) * (isForecast ? 0.42 : 0.52)).toFixed(2);
    const rot = -Math.PI * 0.78 + idx * 0.5;
    context.strokeStyle = isForecast
      ? `rgba(253, 224, 71, ${waveAlpha})`
      : `rgba(252, 165, 165, ${waveAlpha})`;
    context.lineWidth = 1.7;
    context.beginPath();
    context.arc(pt.x, pt.y, rWave, rot, rot + Math.PI * 0.62);
    context.stroke();

    if (typeof context.restore === "function") context.restore();
    stormFields += 1;
  }

  return { stormFields };
}
