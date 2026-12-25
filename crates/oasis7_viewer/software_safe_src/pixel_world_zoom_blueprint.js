// Pure Canvas2D progressive zoom detail renderer:
// - Macro (< 80%): high-contrast strategic command symbology (hexagonal citadel
//   hubs, directional heading vector chevrons for rovers, diamond facility nodes).
// - Close-Up & Blueprint (>= 155% / >= 240%): procedural architectural & mechanical
//   micro-geometry (silo hatches, corner safety chevrons, rotating reactor dish,
//   chimney cross-trusses, solar cell wafer grids, rover bogies + LiDAR bearing
//   readout, polygonal mineral facets + core-drill reticle, articulated freight convoys).

import { classifyFacilityVisualRole } from "./pixel_world_facility_hazards.js";
import { toCanvasPoint } from "./pixel_world_hotspot_projection.js";
import { resolveCanvasRightSafeLimit } from "./pixel_world_tactical_units.js";

function clamp(v, lo, hi) {
  return Math.max(lo, Math.min(hi, v));
}

function traceRegularPolygon(context, cx, cy, radius, sides, rotRad = 0) {
  if (typeof context.beginPath !== "function" || typeof context.lineTo !== "function") return;
  context.beginPath();
  for (let i = 0; i < sides; i += 1) {
    const a = rotRad + (i * Math.PI * 2) / sides;
    const x = cx + Math.cos(a) * radius;
    const y = cy + Math.sin(a) * radius;
    if (i === 0) context.moveTo(x, y);
    else context.lineTo(x, y);
  }
  if (typeof context.closePath === "function") context.closePath();
}

export function drawMacroStrategicHubEmblem(
  context,
  point,
  isPrimary,
  degraded,
  isSelected,
  isHovered,
) {
  if (!point || typeof context.fillRect !== "function") return false;
  if (typeof context.lineTo !== "function" || typeof context.fill !== "function") return false;

  const rOuter = isPrimary ? 12.5 : 10.5;
  const rInner = isPrimary ? 7.2 : 5.8;
  const strokeMain = isSelected
    ? "#fde047"
    : isHovered
      ? "#38bdf8"
      : degraded
        ? "#fb923c"
        : (isPrimary ? "#34d399" : "#2dd4bf");

  traceRegularPolygon(context, point.x, point.y, rOuter, 6, -Math.PI / 6);
  context.fillStyle = degraded ? "rgba(56, 20, 10, 0.94)" : "rgba(7, 32, 30, 0.94)";
  context.fill();
  context.strokeStyle = strokeMain;
  context.lineWidth = isSelected || isHovered ? 2.1 : 1.55;
  context.stroke();

  traceRegularPolygon(context, point.x, point.y, rInner, 6, -Math.PI / 6);
  context.fillStyle = degraded ? "#ea580c" : (isPrimary ? "#10b981" : "#14b8a6");
  context.fill();

  context.fillStyle = isSelected ? "#fffbeb" : "#ecfdf5";
  context.fillRect(point.x - 1.8, point.y - 1.8, 3.6, 3.6);
  return true;
}

export function drawMacroStrategicRoverVector(
  context,
  agent,
  point,
  role,
  health,
  isSelected,
  isHovered,
  renderState,
  width,
  height,
  cameraState,
) {
  if (!point || typeof context.lineTo !== "function" || typeof context.fill !== "function") return false;
  let heading = -Math.PI / 4;
  const bounds = renderState?.world_bounds;
  if (bounds && agent?.location_id) {
    const hub = (renderState?.locations || []).find((l) => l?.id === agent.location_id);
    const hubPt = hub?.pos ? toCanvasPoint(hub.pos, bounds, width, height, cameraState) : null;
    if (hubPt && Math.hypot(hubPt.x - point.x, hubPt.y - point.y) >= 8) {
      heading = Math.atan2(hubPt.y - point.y, hubPt.x - point.x);
    }
  }

  const cos = Math.cos(heading);
  const sin = Math.sin(heading);
  const r = isSelected ? 10.5 : (role === "hauler" ? 9.5 : 8.8);
  const tipX = point.x + cos * r;
  const tipY = point.y + sin * r;
  const leftWingX = point.x + Math.cos(heading + 2.42) * (r * 0.88);
  const leftWingY = point.y + Math.sin(heading + 2.42) * (r * 0.88);
  const notchX = point.x - cos * (r * 0.34);
  const notchY = point.y - sin * (r * 0.34);
  const rightWingX = point.x + Math.cos(heading - 2.42) * (r * 0.88);
  const rightWingY = point.y + Math.sin(heading - 2.42) * (r * 0.88);

  if (typeof context.arc === "function") {
    context.beginPath();
    context.arc(point.x, point.y, r + 3.2, 0, Math.PI * 2);
    context.fillStyle = isSelected ? "rgba(251, 191, 36, 0.2)" : "rgba(8, 18, 30, 0.72)";
    context.fill();
  }

  context.beginPath();
  context.moveTo(tipX, tipY);
  context.lineTo(leftWingX, leftWingY);
  context.lineTo(notchX, notchY);
  context.lineTo(rightWingX, rightWingY);
  if (typeof context.closePath === "function") context.closePath();

  context.fillStyle = isSelected
    ? "#f59e0b"
    : health?.atDegradedDepot
      ? "#fb923c"
      : role === "hauler"
        ? "#3b82f6"
        : role === "scout"
          ? "#06b6d4"
          : "#38bdf8";
  context.fill();
  context.strokeStyle = isSelected || isHovered ? "#fef08a" : "#e0f2fe";
  context.lineWidth = isSelected ? 1.8 : 1.3;
  context.stroke();
  return true;
}

export function drawMacroStrategicFacilityNode(
  context,
  mod,
  pt,
  isSelected,
  isHovered,
) {
  if (!pt || typeof context.lineTo !== "function" || typeof context.fill !== "function") return false;
  const role = classifyFacilityVisualRole(mod);
  const r = isSelected ? 9.5 : 8.2;
  traceRegularPolygon(context, pt.x, pt.y, r, 4, 0);
  context.fillStyle = role === "power_array"
    ? "rgba(8, 38, 58, 0.95)"
    : role === "beacon_relay"
      ? "rgba(8, 42, 34, 0.95)"
      : "rgba(48, 24, 8, 0.95)";
  context.fill();
  context.strokeStyle = isSelected
    ? "#fde047"
    : isHovered
      ? "#7dd3fc"
      : role === "power_array"
        ? "#38bdf8"
        : role === "beacon_relay"
          ? "#34d399"
          : "#f59e0b";
  context.lineWidth = isSelected ? 2 : 1.45;
  context.stroke();

  const coreColor = role === "power_array" ? "#bae6fd" : role === "beacon_relay" ? "#a7f3d0" : "#fde68a";
  context.fillStyle = coreColor;
  context.fillRect(pt.x - 2, pt.y - 2, 4, 4);
  return true;
}

export function drawStationBlueprintMicroDetail(
  context,
  point,
  w,
  h,
  padW,
  padH,
  isPrimary,
  degraded,
  animationMs,
  isBlueprint = false,
) {
  if (!point || typeof context.fillRect !== "function") return;
  const padLeft = point.x - padW / 2;
  const padTop = point.y - padH / 2;
  const left = Math.round(point.x - w / 2);
  const top = Math.round(point.y - h / 2);

  // Corner hazard chevron ticks on concrete apron
  context.fillStyle = degraded ? "rgba(251, 146, 60, 0.72)" : "rgba(250, 204, 21, 0.55)";
  for (const [cx, cy] of [
    [padLeft + 1.5, padTop + 1.5],
    [padLeft + padW - 4.5, padTop + 1.5],
    [padLeft + 1.5, padTop + padH - 3.3],
    [padLeft + padW - 4.5, padTop + padH - 3.3],
  ]) {
    context.fillRect(cx, cy, 3, 1.8);
  }

  // External logistics conduit docking sockets on E/W/N/S perimeter
  context.fillStyle = degraded ? "#fdba74" : "#5eead4";
  context.fillRect(padLeft - 1.5, point.y - 2, 2, 4);
  context.fillRect(padLeft + padW - 0.5, point.y - 2, 2, 4);

  // Circular twin-silo pressure domes & manifold pipework
  if (isPrimary && typeof context.arc === "function" && typeof context.stroke === "function") {
    context.strokeStyle = degraded ? "#fed7aa" : "#ccfbf1";
    context.lineWidth = 0.75;
    for (const sy of [top + 5.2, top + h - 5.2]) {
      context.beginPath();
      context.arc(left + 4.5, sy, 2.2, 0, Math.PI * 2);
      context.stroke();
    }
    // Cross-manifold pipe linking silos to central reactor
    context.fillStyle = "rgba(226, 232, 240, 0.65)";
    context.fillRect(left + 6.8, point.y - 0.5, 3.2, 1);
  }

  // Rotating reactor telemetry scanner arm
  if (typeof context.moveTo === "function" && typeof context.lineTo === "function" && typeof context.stroke === "function") {
    const a = ((animationMs / 1800) % 1) * Math.PI * 2;
    context.strokeStyle = degraded ? "#fde047" : "#a5f3fc";
    context.lineWidth = 0.9;
    context.beginPath();
    context.moveTo(point.x + 1, point.y);
    context.lineTo(point.x + 1 + Math.cos(a) * 4.4, point.y + Math.sin(a) * 4.4);
    context.stroke();
  }

  if (isBlueprint && typeof context.fillText === "function") {
    context.font = "700 4.6px 'JetBrains Mono', monospace";
    context.fillStyle = degraded ? "rgba(254, 215, 170, 0.85)" : "rgba(167, 243, 208, 0.85)";
    context.textAlign = "right";
    context.textBaseline = "bottom";
    context.fillText("B1", padLeft + padW - 2, padTop + padH - 1.5);
  }
}

export function drawFacilityBlueprintMicroDetail(
  context,
  mod,
  pt,
  isBlueprint = false,
) {
  if (!pt || typeof context.fillRect !== "function") return;
  const role = classifyFacilityVisualRole(mod);

  if (role === "power_array") {
    // Individual photovoltaic wafer grid matrix lines across wings
    context.fillStyle = "rgba(186, 230, 253, 0.48)";
    for (const wx of [pt.x - 11, pt.x + 4.5]) {
      context.fillRect(wx, pt.y - 1, 6.5, 0.65);
      context.fillRect(wx, pt.y + 1.8, 6.5, 0.65);
      context.fillRect(wx + 3, pt.y - 4, 0.65, 9);
    }
    if (isBlueprint && typeof context.arc === "function") {
      context.strokeStyle = "rgba(125, 211, 252, 0.72)";
      context.lineWidth = 0.7;
      context.beginPath();
      context.arc(pt.x, pt.y + 0.5, 3.2, 0, Math.PI * 2);
      context.stroke();
    }
    return;
  }

  if (role === "beacon_relay") {
    // Lattice cross-struts & dual transceiver calibration ring
    if (typeof context.moveTo === "function" && typeof context.lineTo === "function") {
      context.strokeStyle = "rgba(167, 243, 208, 0.62)";
      context.lineWidth = 0.65;
      context.beginPath();
      context.moveTo(pt.x - 3, pt.y + 4);
      context.lineTo(pt.x + 3, pt.y - 2);
      context.moveTo(pt.x + 3, pt.y + 4);
      context.lineTo(pt.x - 3, pt.y - 2);
      context.stroke();
    }
    return;
  }

  // Smelter foundry: blast chimney steel truss cross-bracing, molten slag tap channel & cooling fins
  context.fillStyle = "rgba(251, 146, 60, 0.88)";
  context.fillRect(pt.x - 12, pt.y + 3.5, 8, 1.6);
  context.fillStyle = "#fef08a";
  context.fillRect(pt.x - 10.5, pt.y + 3.8, 5, 0.9);
  // Heat-sink radiator fins on east wall
  context.fillStyle = "rgba(148, 163, 184, 0.72)";
  for (let fy = -5; fy <= 4; fy += 3) {
    context.fillRect(pt.x + 11.5, pt.y + fy, 2.2, 1.1);
  }
}

export function drawRoverBlueprintMicroDetail(
  context,
  agent,
  point,
  w,
  h,
  role,
  renderState,
  width,
  height,
  cameraState,
  isBlueprint = false,
) {
  if (!point || typeof context.fillRect !== "function") return;
  const left = Math.round(point.x - w / 2);
  const top = Math.round(point.y - h / 2);

  // Individual bogie wheel hubs along caterpillar treads
  context.fillStyle = "#cbd5e1";
  if (role === "hauler") {
    for (let bx = left + 2; bx <= left + w - 3; bx += 4.5) {
      context.fillRect(bx, top - 1, 1.3, 1.1);
      context.fillRect(bx, top + h, 1.3, 1.1);
    }
    // Individual cargo canister crates on hauler flatbed
    context.fillStyle = "#fef08a";
    context.fillRect(left + 3, top + 3, 2.4, 2.4);
    context.fillRect(left + 3, top + h - 5.4, 2.4, 2.4);
  } else {
    for (const by of [top + 2.2, point.y - 0.6, top + h - 3.4]) {
      context.fillRect(left - 1.8, by, 1.2, 1.2);
      context.fillRect(left + w + 0.6, by, 1.2, 1.2);
    }
    // Cockpit canopy Mullion divider
    context.fillStyle = "rgba(15, 23, 42, 0.65)";
    context.fillRect(point.x - 0.4, top + 2.5, 0.8, 3.2);
  }

  // Numerical LiDAR azimuth bearing readout on deep blueprint zoom
  const bounds = renderState?.world_bounds;
  const rightSafe = resolveCanvasRightSafeLimit(width || 1600);
  const inSafeViewport = point.x >= 44
    && point.x <= rightSafe - 24
    && point.y >= 112
    && (!height || point.y <= height - 76);
  if (isBlueprint && inSafeViewport && bounds && agent?.location_id && typeof context.fillText === "function") {
    const hub = (renderState?.locations || []).find((l) => l?.id === agent.location_id);
    const hubPt = hub?.pos ? toCanvasPoint(hub.pos, bounds, width, height, cameraState) : null;
    if (hubPt && Math.hypot(hubPt.x - point.x, hubPt.y - point.y) >= 26) {
      const rad = Math.atan2(hubPt.y - point.y, hubPt.x - point.x);
      const deg = Math.round(((rad * 180) / Math.PI + 450) % 360);
      const degStr = `${String(deg).padStart(3, "0")}°`;
      const tx = point.x + Math.cos(rad) * 18;
      const ty = point.y + Math.sin(rad) * 18;
      context.font = "700 5px 'JetBrains Mono', monospace";
      context.fillStyle = "#fde68a";
      context.textAlign = "center";
      context.textBaseline = "middle";
      context.fillText(degStr, tx, ty);
    }
  }
}

export function drawMineralBlueprintMicroDetail(
  context,
  pt,
  baseSize,
  rgb,
  isBlueprint = false,
) {
  if (!pt || typeof context.lineTo !== "function") return;
  const half = baseSize / 2;

  // Geological fracture strata hairlines & polygonal crystal facet outline
  context.strokeStyle = `rgba(${Math.min(255, rgb[0] + 75)}, ${Math.min(255, rgb[1] + 75)}, ${Math.min(255, rgb[2] + 75)}, 0.72)`;
  context.lineWidth = 0.9;
  traceRegularPolygon(context, pt.x - 1.5, pt.y + 0.5, baseSize * 0.3, 6, 0.35);
  context.stroke();

  context.beginPath();
  context.moveTo(pt.x - half + 3, pt.y + half - 4);
  context.lineTo(pt.x + half - 3, pt.y - half + 4);
  context.stroke();

  // Laser core-drill survey reticle (⊕) at vein centroid in Blueprint zoom
  if (isBlueprint && typeof context.arc === "function") {
    context.strokeStyle = "rgba(248, 250, 252, 0.82)";
    context.lineWidth = 0.85;
    context.beginPath();
    context.arc(pt.x, pt.y, 3.6, 0, Math.PI * 2);
    context.moveTo(pt.x - 5.2, pt.y);
    context.lineTo(pt.x + 5.2, pt.y);
    context.moveTo(pt.x, pt.y - 5.2);
    context.lineTo(pt.x, pt.y + 5.2);
    context.stroke();
  }
}

export function drawZoomScaledConvoyHaulerPod(
  context,
  cx,
  cy,
  ux,
  uy,
  nx,
  ny,
  isThrottled,
  zoomProfile,
) {
  const s = clamp(zoomProfile?.spriteScale || 1, 0.72, 1.75);
  if (zoomProfile?.isMacro) {
    // Sleek compact vector pulse pip in Macro view
    context.fillStyle = isThrottled ? "#fb923c" : "#34d399";
    context.fillRect(cx - 2, cy - 2, 4, 4);
    return;
  }

  // Forward headlight beam cone at Close-Up / Blueprint zoom
  if (zoomProfile?.isCloseUp && typeof context.lineTo === "function" && typeof context.fill === "function") {
    context.beginPath();
    context.moveTo(cx + ux * 4 * s, cy + uy * 4 * s);
    context.lineTo(cx + ux * 13 * s + nx * 4.2 * s, cy + uy * 13 * s + ny * 4.2 * s);
    context.lineTo(cx + ux * 13 * s - nx * 4.2 * s, cy + uy * 13 * s - ny * 4.2 * s);
    if (typeof context.closePath === "function") context.closePath();
    context.fillStyle = isThrottled ? "rgba(251, 191, 36, 0.18)" : "rgba(167, 243, 208, 0.18)";
    context.fill();
  }

  // Energy wake
  const podHalf = 3.2 * s;
  context.fillStyle = isThrottled ? "rgba(251, 146, 60, 0.3)" : "rgba(52, 211, 153, 0.32)";
  context.fillRect(cx - ux * 5.5 * s - podHalf, cy - uy * 5.5 * s - podHalf, podHalf * 2, podHalf * 2);

  // Lead tractor pod
  context.fillStyle = isThrottled ? "#fb923c" : "#10b981";
  context.fillRect(cx - podHalf, cy - podHalf, podHalf * 2, podHalf * 2);
  if (typeof context.strokeRect === "function") {
    context.strokeStyle = isThrottled ? "#ffedd5" : "#d1fae5";
    context.lineWidth = 1;
    context.strokeRect(cx - podHalf, cy - podHalf, podHalf * 2, podHalf * 2);
  }

  // Articulated trailing cargo car at Close-Up / Blueprint zoom
  if (zoomProfile?.isCloseUp) {
    const tx = cx - ux * 8.2 * s;
    const ty = cy - uy * 8.2 * s;
    const tHalf = 2.5 * s;
    context.fillStyle = "rgba(226, 232, 240, 0.75)";
    context.fillRect((cx + tx) / 2 - 1, (cy + ty) / 2 - 1, 2, 2);
    context.fillStyle = isThrottled ? "#ea580c" : "#059669";
    context.fillRect(tx - tHalf, ty - tHalf, tHalf * 2, tHalf * 2);
    if (typeof context.strokeRect === "function") {
      context.strokeStyle = isThrottled ? "#fed7aa" : "#a7f3d0";
      context.strokeRect(tx - tHalf, ty - tHalf, tHalf * 2, tHalf * 2);
    }
  }

  context.fillStyle = isThrottled ? "#fef3c7" : "#ecfdf5";
  context.fillRect(cx + ux * 2.4 * s - 1.1, cy + uy * 2.4 * s - 1.1, 2.2, 2.2);
}
