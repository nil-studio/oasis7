// Pure Canvas2D industrial mineral-to-hub extraction streams, active smelter
// thermal ember plumes, power-array energy pulses, and rover on-board
// directional scan wedges + dual battery/cargo micro-telemetry bars.

import { classifyFacilityVisualRole } from "./pixel_world_facility_hazards.js";
import { toCanvasPoint } from "./pixel_world_hotspot_projection.js";
import { resolveSemanticZoomProfile } from "./pixel_world_zoom_lod.js";

const COMPOUND_FLOW_RGB = {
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

function resolveFacilityParentHub(mod, locations) {
  if (!mod || !Array.isArray(locations) || !locations.length) return null;
  const explicitId = mod.location_id || mod.anchor?.data?.location_id || null;
  if (explicitId) {
    const exact = locations.find((l) => l?.id === explicitId);
    if (exact?.pos) return exact;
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

export function drawIndustrialExtractionAndPowerFlows(
  context,
  renderState,
  width,
  height,
  cameraState,
  animationMs = 0,
) {
  const bounds = renderState?.world_bounds;
  if (!bounds || typeof context.fillRect !== "function") {
    return { mineralStreams: 0, facilityPulses: 0, smelterPlumes: 0 };
  }

  const zoomProfile = resolveSemanticZoomProfile(cameraState);
  const s = zoomProfile.spriteScale;
  const locations = renderState?.locations || [];
  let mineralStreams = 0;
  let facilityPulses = 0;
  let smelterPlumes = 0;

  // 1. Continuous mineral-to-hub compound ore extraction particles
  for (const [idx, patch] of (renderState?.fragment_terrain || []).slice(0, 24).entries()) {
    if (!patch?.location_id || !patch?.pos) continue;
    const hub = locations.find((l) => l?.id === patch.location_id);
    if (!hub?.pos) continue;
    const patchPt = toCanvasPoint(patch.pos, bounds, width, height, cameraState);
    const hubPt = toCanvasPoint(hub.pos, bounds, width, height, cameraState);
    if (!patchPt || !hubPt) continue;
    const span = Math.hypot(hubPt.x - patchPt.x, hubPt.y - patchPt.y);
    if (span < 24 || span > width * 0.62 * Math.max(1, zoomProfile.zoom)) continue;

    const rgb = Array.isArray(patch.color) && patch.color.length >= 3
      ? patch.color
      : (COMPOUND_FLOW_RGB[patch.dominant_compound] || COMPOUND_FLOW_RGB.unknown);
    const dx = hubPt.x - patchPt.x;
    const dy = hubPt.y - patchPt.y;
    const ux = dx / span;
    const uy = dy / span;

    for (const offset of [0, 0.5]) {
      const tRaw = ((animationMs / 3600) + offset + idx * 0.21) % 1;
      const t = 0.12 + tRaw * 0.76;
      const px = patchPt.x + dx * t;
      const py = patchPt.y + dy * t;
      context.fillStyle = `rgba(${rgb[0]}, ${rgb[1]}, ${rgb[2]}, 0.3)`;
      context.fillRect(px - ux * 3.5 - 2.2, py - uy * 3.5 - 2.2, 4.4, 4.4);
      context.fillStyle = `rgb(${Math.min(255, rgb[0] + 55)}, ${Math.min(255, rgb[1] + 55)}, ${Math.min(255, rgb[2] + 55)})`;
      context.fillRect(px - 1.6, py - 1.6, 3.2, 3.2);
    }
    mineralStreams += 1;
  }

  // 2. Facility-to-hub energy/feedstock pulses & active smelter thermal ember plumes
  for (const [idx, mod] of (renderState?.module_visual_entities || []).slice(0, 24).entries()) {
    const modPos = mod?.pos || mod?.anchor?.data?.pos;
    if (!modPos) continue;
    const modPt = toCanvasPoint(modPos, bounds, width, height, cameraState);
    if (!modPt) continue;
    const role = classifyFacilityVisualRole(mod);
    const hub = resolveFacilityParentHub(mod, locations);
    const hubPt = hub?.pos ? toCanvasPoint(hub.pos, bounds, width, height, cameraState) : null;

    if (hubPt) {
      const span = Math.hypot(hubPt.x - modPt.x, hubPt.y - modPt.y);
      if (span >= 22) {
        const fromPt = role === "smelter" ? hubPt : modPt;
        const toPt = role === "smelter" ? modPt : hubPt;
        const dx = toPt.x - fromPt.x;
        const dy = toPt.y - fromPt.y;
        const tRaw = ((animationMs / (role === "power_array" ? 2100 : 2700)) + idx * 0.29) % 1;
        const t = 0.14 + tRaw * 0.72;
        const px = fromPt.x + dx * t;
        const py = fromPt.y + dy * t;
        context.fillStyle = role === "power_array"
          ? "rgba(56, 189, 248, 0.34)"
          : role === "beacon_relay"
            ? "rgba(52, 211, 153, 0.34)"
            : "rgba(251, 191, 36, 0.34)";
        context.fillRect(px - 3, py - 3, 6, 6);
        context.fillStyle = role === "power_array"
          ? "#bae6fd"
          : role === "beacon_relay"
            ? "#a7f3d0"
            : "#fef08a";
        context.fillRect(px - 1.6, py - 1.6, 3.2, 3.2);
        facilityPulses += 1;
      }
    }

    const isActiveSmelter = role === "smelter" && (
      mod.active_smelter_hearth === true
      || String(mod.kind || "").toLowerCase() === "factory"
      || String(mod.factory_kind || "").toLowerCase().includes("smelter")
    );
    if (isActiveSmelter) {
      if (typeof context.createRadialGradient === "function" && typeof context.arc === "function") {
        const pulse = 1 + 0.08 * Math.sin((animationMs / 320) + idx);
        const r = 24 * pulse * s;
        const grad = context.createRadialGradient(modPt.x, modPt.y - 2, 3, modPt.x, modPt.y - 2, r);
        grad.addColorStop(0, "rgba(251, 146, 60, 0.28)");
        grad.addColorStop(0.6, "rgba(234, 88, 12, 0.1)");
        grad.addColorStop(1, "rgba(5, 11, 18, 0)");
        context.fillStyle = grad;
        context.beginPath();
        context.arc(modPt.x, modPt.y - 2, r, 0, Math.PI * 2);
        context.fill();
      }
      for (let e = 0; e < 3; e += 1) {
        const lift = ((animationMs / 1450) + e * 0.33 + idx * 0.17) % 1;
        const driftX = Math.sin(lift * Math.PI * 2 + e * 1.7) * 4.5 + (e - 1) * 3.2;
        const ex = modPt.x + driftX;
        const ey = modPt.y - (12 + lift * 15) * s;
        const alpha = (1 - lift) * 0.9;
        context.fillStyle = lift < 0.45
          ? `rgba(254, 240, 138, ${alpha.toFixed(2)})`
          : `rgba(251, 146, 60, ${alpha.toFixed(2)})`;
        const sz = lift < 0.5 ? 2.5 : 1.9;
        context.fillRect(ex - sz / 2, ey - sz / 2, sz, sz);
      }
      smelterPlumes += 1;
    }
  }

  return { mineralStreams, facilityPulses, smelterPlumes };
}

export function computeRoverTelemetryMetrics(agent) {
  const res = agent?.resources && typeof agent.resources === "object" ? agent.resources : {};
  const elec = Math.max(0, Number(res.electricity ?? res.power ?? 0) || 0);
  const powerRatio = clamp(elec / 50, elec > 0 ? 0.12 : 0, 1);
  const lowPower = elec > 0 && elec < 15;

  let cargoUnits = 0;
  for (const [k, v] of Object.entries(res)) {
    if (k === "electricity" || k === "power") continue;
    const n = Number(v);
    if (Number.isFinite(n) && n > 0) cargoUnits += n;
  }
  const cargoTicks = cargoUnits >= 28 ? 4 : cargoUnits >= 16 ? 3 : cargoUnits >= 6 ? 2 : cargoUnits > 0 ? 1 : 0;

  return { elec, powerRatio, lowPower, cargoUnits, cargoTicks };
}

export function drawRoverOnboardMicroTelemetry(
  context,
  agent,
  point,
  role,
  renderState,
  width,
  height,
  cameraState,
  isSelected = false,
) {
  if (!agent || !point || typeof context.fillRect !== "function") return null;
  const metrics = computeRoverTelemetryMetrics(agent);
  const bounds = renderState?.world_bounds;

  // 1. Directional forward LiDAR scan fan toward assigned hub
  if (bounds && agent.location_id && typeof context.arc === "function" && typeof context.fill === "function") {
    const hub = (renderState?.locations || []).find((l) => l?.id === agent.location_id);
    const hubPt = hub?.pos ? toCanvasPoint(hub.pos, bounds, width, height, cameraState) : null;
    if (hubPt) {
      const dist = Math.hypot(hubPt.x - point.x, hubPt.y - point.y);
      if (dist >= 26) {
        const heading = Math.atan2(hubPt.y - point.y, hubPt.x - point.x);
        const rInner = isSelected ? 12 : 10.5;
        const coneR = isSelected ? 27 : 22;
        const spread = 0.34;
        context.beginPath();
        context.arc(point.x, point.y, coneR, heading - spread, heading + spread);
        context.arc(point.x, point.y, rInner, heading + spread, heading - spread, true);
        if (typeof context.closePath === "function") context.closePath();
        context.fillStyle = isSelected
          ? "rgba(251, 191, 36, 0.2)"
          : metrics.lowPower
            ? "rgba(251, 146, 60, 0.18)"
            : "rgba(56, 189, 248, 0.16)";
        context.fill();
        if (resolveSemanticZoomProfile(cameraState).isCloseUp && typeof context.stroke === "function") {
          context.strokeStyle = isSelected ? "rgba(251, 191, 36, 0.42)" : "rgba(125, 211, 252, 0.35)";
          context.lineWidth = 0.85;
          for (const frac of [0.58, 0.82]) {
            context.beginPath();
            context.arc(point.x, point.y, rInner + (coneR - rInner) * frac, heading - spread * 0.92, heading + spread * 0.92);
            context.stroke();
          }
        }
      }
    }
  }

  // 2. Dual-channel micro-telemetry chassis bar (top: battery reserve, bottom: 4-pip cargo load)
  const barW = 22;
  const barH = 6.5;
  const left = Math.round(point.x - barW / 2);
  const top = Math.round(point.y + (isSelected ? 10.5 : 9.5));

  context.fillStyle = "rgba(4, 10, 18, 0.92)";
  context.fillRect(left, top, barW, barH);
  if (typeof context.strokeRect === "function") {
    context.strokeStyle = metrics.lowPower
      ? "rgba(251, 146, 60, 0.78)"
      : (isSelected ? "rgba(251, 191, 36, 0.8)" : "rgba(148, 163, 184, 0.44)");
    context.lineWidth = 0.9;
    context.strokeRect(left + 0.5, top + 0.5, barW - 1, barH - 1);
  }

  const innerW = barW - 3;
  context.fillStyle = "rgba(30, 41, 59, 0.88)";
  context.fillRect(left + 1.5, top + 1.3, innerW, 1.8);
  if (metrics.powerRatio > 0) {
    context.fillStyle = metrics.lowPower ? "#fb923c" : "#38bdf8";
    context.fillRect(left + 1.5, top + 1.3, Math.max(2, Math.round(innerW * metrics.powerRatio)), 1.8);
  }

  const pipW = 3.8;
  const gap = 1;
  for (let i = 0; i < 4; i += 1) {
    const px = left + 1.5 + i * (pipW + gap);
    const lit = i < metrics.cargoTicks;
    context.fillStyle = lit
      ? (role === "hauler" ? "#fbbf24" : "#34d399")
      : "rgba(51, 65, 85, 0.65)";
    context.fillRect(px, top + 3.8, pipW, 1.6);
  }

  return metrics;
}
