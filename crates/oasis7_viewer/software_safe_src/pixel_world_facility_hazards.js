import { toCanvasPoint } from "./pixel_world_hotspot_projection.js";

function clamp(v, min, max) {
  return Math.min(max, Math.max(min, v));
}

export function classifyFacilityVisualRole(mod) {
  if (!mod) return "smelter";
  const rawKind = String(mod.kind || "").trim().toLowerCase();
  const haystack = `${rawKind} ${mod.factory_kind || ""} ${mod.module_id || ""} ${mod.label || ""}`.toLowerCase();
  if (
    rawKind === "beacon"
    || rawKind === "relay"
    || /beacon|relay|信标|中继|天线|comms/.test(haystack)
  ) {
    return "beacon_relay";
  }
  if (
    rawKind === "power"
    || /power|solar|radiation_power|thermal_power|发电|电站|光伏|温差|供能阵/.test(haystack)
  ) {
    return "power_array";
  }
  return "smelter";
}

export function describeFacilityRoleChip(mod, isZh) {
  const role = classifyFacilityVisualRole(mod);
  if (role === "beacon_relay") {
    return {
      role,
      chip: isZh ? "📡 应急信标在线" : "📡 Beacon Online",
      tone: "good",
    };
  }
  if (role === "power_array") {
    return {
      role,
      chip: isZh ? "⚡ 辐射供能稳压" : "⚡ Power Array Active",
      tone: "accent",
    };
  }
  return {
    role: "smelter",
    chip: isZh ? "🔥 热态冶炼" : "🔥 Active Hearth",
    tone: "warn",
  };
}

export function drawCrisisHazardZones(context, renderState, width, height, cameraState, animationMs) {
  const bounds = renderState?.world_bounds;
  if (!bounds || typeof context.arc !== "function") return;
  const worldSpanW = Math.max(1, Number(bounds.width_cm) || 1);
  const zoom = clamp(Number(cameraState?.zoom) || 1, 0.6, 3.5);

  const blockers = (renderState.visual_hotspots || [])
    .filter((hs) => hs?.kind === "blocker" && hs?.pos)
    .slice(0, 6);

  for (const [idx, hs] of blockers.entries()) {
    const pt = toCanvasPoint(hs.pos, bounds, width, height, cameraState);
    if (!pt) continue;
    const radiusCm = Number(hs.hazard_radius_cm ?? hs.radius_cm) || 440_000;
    const baseR = clamp((radiusCm / worldSpanW) * (width * 0.84) * zoom, 32, 82);
    const pulse = 1 + 0.035 * Math.sin((animationMs / 460) + idx * 1.3);
    const r = baseR * pulse;

    // Soft radial hazard sector wash
    context.beginPath();
    context.arc(pt.x, pt.y, r, 0, Math.PI * 2);
    context.fillStyle = "rgba(239, 68, 68, 0.075)";
    if (typeof context.fill === "function") context.fill();

    // Inner amber-crimson core ring
    context.beginPath();
    context.arc(pt.x, pt.y, r * 0.58, 0, Math.PI * 2);
    context.fillStyle = "rgba(245, 158, 11, 0.055)";
    if (typeof context.fill === "function") context.fill();

    // Dashed hazard perimeter ring
    if (typeof context.save === "function") context.save();
    if (typeof context.setLineDash === "function") context.setLineDash([6, 4]);
    context.beginPath();
    context.arc(pt.x, pt.y, r, 0, Math.PI * 2);
    context.strokeStyle = "rgba(248, 113, 113, 0.54)";
    context.lineWidth = 1.35;
    context.stroke();
    if (typeof context.restore === "function") context.restore();

    // 4-quadrant rotating tactical hazard brackets along sector perimeter
    const baseAngle = (((animationMs / 6800) + idx * 0.25) % 1) * Math.PI * 2;
    context.strokeStyle = "rgba(251, 146, 60, 0.78)";
    context.lineWidth = 2;
    for (let q = 0; q < 4; q += 1) {
      const a0 = baseAngle + q * (Math.PI / 2) - 0.18;
      context.beginPath();
      context.arc(pt.x, pt.y, r + 2, a0, a0 + 0.36);
      context.stroke();
    }
  }
}

export function drawBeaconRelayFacility(
  context,
  pt,
  idx,
  isSelected,
  isHovered,
  animationMs,
  safeLabelX,
  showLabel,
  readableLabel,
  drawPillLabelFn,
  drawCornerBracketsFn,
) {
  const padW = 30;
  const padH = 22;

  // Concentric cyan-emerald relief signal wave rings
  if (typeof context.arc === "function") {
    for (let wIdx = 0; wIdx < 2; wIdx += 1) {
      const cycle = (((animationMs / 1900) + wIdx * 0.5 + idx * 0.21) % 1);
      const waveR = 11 + cycle * 15;
      context.beginPath();
      context.arc(pt.x, pt.y - 4, waveR, -Math.PI * 0.85, -Math.PI * 0.15);
      context.strokeStyle = `rgba(52, 211, 153, ${(0.58 * (1 - cycle * 0.72)).toFixed(2)})`;
      context.lineWidth = 1.35;
      context.stroke();
    }
  }

  // Stepped signal ground plinth
  context.fillStyle = "rgba(8, 26, 32, 0.78)";
  context.fillRect(pt.x - padW / 2, pt.y - padH / 2 + 2, padW, padH);
  context.strokeStyle = isSelected ? "rgba(251, 191, 36, 0.65)" : "rgba(52, 211, 153, 0.44)";
  context.lineWidth = 1.1;
  context.strokeRect(pt.x - padW / 2, pt.y - padH / 2 + 2, padW, padH);

  // Drop shadow & transceiver base cabinet
  context.fillStyle = "rgba(2, 8, 14, 0.78)";
  context.fillRect(pt.x - 9, pt.y - 1, 20, 11);
  context.fillStyle = "#0f2936";
  context.fillRect(pt.x - 10, pt.y - 2, 20, 11);
  context.strokeStyle = isSelected ? "#fbbf24" : (isHovered ? "#38bdf8" : "#34d399");
  context.lineWidth = isSelected || isHovered ? 2 : 1.4;
  context.strokeRect(pt.x - 10, pt.y - 2, 20, 11);

  // Lattice spire mast + dual parabolic transceiver arms + strobe tip
  context.fillStyle = "#94a3b8";
  context.fillRect(pt.x - 1.6, pt.y - 14, 3.2, 12);
  context.fillStyle = "#38bdf8";
  context.fillRect(pt.x - 8, pt.y - 8.5, 5.5, 2.5);
  context.fillRect(pt.x + 2.5, pt.y - 8.5, 5.5, 2.5);
  const strobeOn = Math.sin((animationMs / 240) + idx) >= -0.2;
  context.fillStyle = strobeOn ? "#6ee7b7" : "#34d399";
  context.fillRect(pt.x - 2.6, pt.y - 16.5, 5.2, 3.4);

  // Cabinet telemetry LEDs
  context.fillStyle = "#34d399";
  context.fillRect(pt.x - 6.5, pt.y + 1.5, 5, 3);
  context.fillStyle = "#7dd3fc";
  context.fillRect(pt.x + 1.5, pt.y + 1.5, 5, 3);

  if ((isSelected || isHovered) && typeof drawCornerBracketsFn === "function") {
    drawCornerBracketsFn(context, pt.x, pt.y - 1, 18, 4.5, isSelected ? "#fde68a" : "#7dd3fc", 2);
  }
  if (showLabel && typeof drawPillLabelFn === "function") {
    drawPillLabelFn(context, readableLabel, safeLabelX, pt.y + padH / 2 + 5, {
      borderColor: isSelected ? "rgba(251, 191, 36, 0.88)" : "rgba(52, 211, 153, 0.68)",
      textColor: isSelected ? "#fffbeb" : "#d1fae5",
      bgColor: isSelected ? "rgba(42, 26, 8, 0.94)" : "rgba(8, 26, 28, 0.92)",
    });
  }
}

export function drawPowerArrayFacility(
  context,
  pt,
  idx,
  isSelected,
  isHovered,
  animationMs,
  safeLabelX,
  showLabel,
  readableLabel,
  drawPillLabelFn,
  drawCornerBracketsFn,
) {
  const padW = 36;
  const padH = 22;

  // Ambient cyan energy field glow
  if (typeof context.arc === "function" && typeof context.fill === "function") {
    const glowR = 20 + 2 * Math.sin((animationMs / 360) + idx);
    context.beginPath();
    context.arc(pt.x, pt.y, glowR, 0, Math.PI * 2);
    context.fillStyle = isSelected ? "rgba(251, 191, 36, 0.2)" : "rgba(56, 189, 248, 0.14)";
    context.fill();
  }

  // Foundation bus pad
  context.fillStyle = "rgba(10, 20, 34, 0.78)";
  context.fillRect(pt.x - padW / 2, pt.y - padH / 2 + 1, padW, padH);
  context.strokeStyle = isSelected ? "rgba(251, 191, 36, 0.58)" : "rgba(56, 189, 248, 0.42)";
  context.lineWidth = 1.1;
  context.strokeRect(pt.x - padW / 2, pt.y - padH / 2 + 1, padW, padH);

  // Twin angled collector wings (west & east collector panels with cyan cell grid)
  for (const wingDir of [-1, 1]) {
    const wx = wingDir < 0 ? pt.x - 15 : pt.x + 5;
    const wy = pt.y - 6.5;
    context.fillStyle = "rgba(2, 8, 16, 0.76)";
    context.fillRect(wx + 1.5, wy + 1.5, 10, 14);
    context.fillStyle = "#0c4a6e";
    context.fillRect(wx, wy, 10, 14);
    context.strokeStyle = isSelected ? "#fbbf24" : "#38bdf8";
    context.lineWidth = 1.15;
    context.strokeRect(wx, wy, 10, 14);
    context.fillStyle = "#7dd3fc";
    context.fillRect(wx + 2, wy + 2, 6, 4);
    context.fillRect(wx + 2, wy + 8, 6, 4);
  }

  // Central radiation condenser core + glowing busbar
  context.fillStyle = "#1e293b";
  context.fillRect(pt.x - 4.5, pt.y - 8, 9, 17);
  context.strokeStyle = isSelected ? "#fde047" : (isHovered ? "#7dd3fc" : "#a5f3fc");
  context.lineWidth = isSelected || isHovered ? 1.9 : 1.4;
  context.strokeRect(pt.x - 4.5, pt.y - 8, 9, 17);
  context.fillStyle = "#38bdf8";
  context.fillRect(pt.x - 2, pt.y - 5, 4, 11);
  context.fillStyle = "#e0f2fe";
  context.fillRect(pt.x - 1, pt.y - 2.5, 2, 6);

  if ((isSelected || isHovered) && typeof drawCornerBracketsFn === "function") {
    drawCornerBracketsFn(context, pt.x, pt.y + 0.5, 20, 4.5, isSelected ? "#fde68a" : "#7dd3fc", 2);
  }
  if (showLabel && typeof drawPillLabelFn === "function") {
    drawPillLabelFn(context, readableLabel, safeLabelX, pt.y + padH / 2 + 4, {
      borderColor: isSelected ? "rgba(251, 191, 36, 0.88)" : "rgba(56, 189, 248, 0.68)",
      textColor: isSelected ? "#fffbeb" : "#e0f2fe",
      bgColor: isSelected ? "rgba(42, 26, 8, 0.94)" : "rgba(8, 22, 36, 0.92)",
    });
  }
}
