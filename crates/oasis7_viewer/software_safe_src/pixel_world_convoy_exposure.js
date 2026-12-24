// Pure Canvas2D supply convoy cargo canisters, storm-front rover exposure
// warning vectors, and selected site-beacon co-located fulfillment zone rings.

import { toCanvasPoint } from "./pixel_world_hotspot_projection.js";
import { isCanvasEntityWithinVisibleStage, resolveSemanticZoomProfile } from "./pixel_world_zoom_lod.js";
import {
  resolveCanvasRightSafeLimit,
  resolveCorridorEndpointHealth,
} from "./pixel_world_tactical_units.js";
import {
  describeSiteBeaconSummary,
  resolveEffectiveSiteBeacons,
  resolveEffectiveSpatialCrises,
} from "./pixel_world_beacons_crises.js";

const STORM_EXPOSURE_RADIUS_CM = 1_850_000; // 18.5 km tactical storm warning horizon

function clamp(v, lo, hi) {
  return Math.max(lo, Math.min(hi, v));
}

function formatShortDistanceCm(cmDist) {
  const m = Number(cmDist) / 100;
  if (!Number.isFinite(m) || m <= 0) return "";
  return m >= 1000
    ? `${(m / 1000).toFixed(1).replace(/\.0$/, "")} km`
    : `${Math.round(m)} m`;
}

export function computeStormExposedAgents(renderState, radiusCm = STORM_EXPOSURE_RADIUS_CM) {
  const crises = resolveEffectiveSpatialCrises(renderState);
  const agents = Array.isArray(renderState?.agents) ? renderState.agents : [];
  if (!crises.length || !agents.length) return [];
  const exposures = [];
  for (const crisis of crises) {
    if (!crisis?.pos) continue;
    for (const agent of agents) {
      if (!agent?.pos) continue;
      const distCm = Math.hypot(
        Number(agent.pos.x_cm) - Number(crisis.pos.x_cm),
        Number(agent.pos.y_cm) - Number(crisis.pos.y_cm),
      );
      if (Number.isFinite(distCm) && distCm <= radiusCm) {
        exposures.push({
          crisis,
          agent,
          distCm,
          distLabel: formatShortDistanceCm(distCm),
        });
      }
    }
  }
  exposures.sort((a, b) => a.distCm - b.distCm);
  return exposures;
}

export function drawSupplyConvoyPackets(
  context,
  renderState,
  width,
  height,
  cameraState,
  animationMs = 0,
) {
  const bounds = renderState?.world_bounds;
  const links = Array.isArray(renderState?.links) ? renderState.links : [];
  if (!bounds || !links.length || typeof context.fillRect !== "function") return;

  for (const [idx, link] of links.slice(0, 24).entries()) {
    const fromPt = toCanvasPoint(link?.from, bounds, width, height, cameraState);
    const toPt = toCanvasPoint(link?.to, bounds, width, height, cameraState);
    if (!fromPt || !toPt) continue;
    const dx = toPt.x - fromPt.x;
    const dy = toPt.y - fromPt.y;
    const span = Math.hypot(dx, dy);
    if (span < 36) continue;

    const statusRaw = String(link?.status || "active").toLowerCase();
    if (statusRaw === "blocked") continue;
    const endpointHealth = resolveCorridorEndpointHealth(link, renderState);
    const isThrottled = statusRaw === "degraded" || Boolean(endpointHealth?.endpointDegraded);

    const ux = dx / span;
    const uy = dy / span;
    const nx = -uy;
    const ny = ux;
    const packetCount = isThrottled ? 1 : 3;
    const cycleMs = isThrottled ? 4800 : 2800;

    for (let p = 0; p < packetCount; p += 1) {
      const tRaw = ((animationMs / cycleMs) + (p / packetCount) + idx * 0.17) % 1;
      const t = 0.1 + tRaw * 0.8;
      const cx = fromPt.x + dx * t;
      const cy = fromPt.y + dy * t;

      // Soft energy wake behind cargo pod
      context.fillStyle = isThrottled
        ? "rgba(251, 146, 60, 0.32)"
        : "rgba(52, 211, 153, 0.34)";
      context.fillRect(cx - ux * 5 - 3, cy - uy * 5 - 3, 6, 6);

      // Main pixel cargo canister pod
      context.fillStyle = isThrottled ? "#fb923c" : "#10b981";
      context.fillRect(cx - 3.2, cy - 3.2, 6.4, 6.4);
      context.strokeStyle = isThrottled ? "#ffedd5" : "#d1fae5";
      context.lineWidth = 1;
      if (typeof context.strokeRect === "function") {
        context.strokeRect(cx - 3.2, cy - 3.2, 6.4, 6.4);
      }

      // Forward nose specular glint + side winglet pips
      context.fillStyle = isThrottled ? "#fef3c7" : "#ecfdf5";
      context.fillRect(cx + ux * 2.4 - 1.1, cy + uy * 2.4 - 1.1, 2.2, 2.2);
      context.fillRect(cx + nx * 3.4 - 0.8, cy + ny * 3.4 - 0.8, 1.6, 1.6);
      context.fillRect(cx - nx * 3.4 - 0.8, cy - ny * 3.4 - 0.8, 1.6, 1.6);
    }
  }
}

export function drawStormExposureTethers(
  context,
  renderState,
  width,
  height,
  cameraState,
  hoverSelection,
  isZh,
  animationMs = 0,
  drawPillLabelFn = null,
) {
  const bounds = renderState?.world_bounds;
  if (!bounds) return [];
  const exposures = computeStormExposedAgents(renderState).slice(0, 8);
  if (!exposures.length) return [];
  const rightSafe = resolveCanvasRightSafeLimit(width);

  for (const [idx, exp] of exposures.entries()) {
    const cPt = toCanvasPoint(exp.crisis.pos, bounds, width, height, cameraState);
    const aPt = toCanvasPoint(exp.agent.pos, bounds, width, height, cameraState);
    if (!cPt || !aPt) continue;
    const span = Math.hypot(aPt.x - cPt.x, aPt.y - cPt.y);
    if (span < 18) continue;

    const highlighted = (renderState?.selection?.kind === "spatial_crisis" && renderState.selection.id === exp.crisis.id)
      || (renderState?.selection?.kind === "agent" && renderState.selection.id === exp.agent.id)
      || (hoverSelection?.kind === "spatial_crisis" && hoverSelection.id === exp.crisis.id)
      || (hoverSelection?.kind === "agent" && hoverSelection.id === exp.agent.id);

    if (typeof context.save === "function") context.save();
    if (typeof context.setLineDash === "function") context.setLineDash([4, 3]);
    context.beginPath();
    context.moveTo(cPt.x, cPt.y);
    context.lineTo(aPt.x, aPt.y);
    context.strokeStyle = highlighted ? "rgba(251, 146, 60, 0.88)" : "rgba(245, 158, 11, 0.56)";
    context.lineWidth = highlighted ? 1.85 : 1.35;
    context.stroke();
    if (typeof context.restore === "function") context.restore();

    // Animated storm-front encroachment pulse gliding from storm toward exposed rover
    const phase = ((animationMs / 1600) + idx * 0.3) % 1;
    const px = cPt.x + (aPt.x - cPt.x) * phase;
    const py = cPt.y + (aPt.y - cPt.y) * phase;
    context.fillStyle = "#fb923c";
    context.fillRect(px - 2.4, py - 2.4, 4.8, 4.8);

    // De-conflicted exposure distance badge
    if (exp.distLabel && typeof drawPillLabelFn === "function") {
      const mx = (cPt.x + aPt.x) * 0.5;
      const my = (cPt.y + aPt.y) * 0.5 - 8;
      const zoomProfile = resolveSemanticZoomProfile(cameraState);
      if ((highlighted || zoomProfile.showStormExposureMidpointPills) && isCanvasEntityWithinVisibleStage({ x: mx, y: my }, width, height, rightSafe)) {
        const label = isZh ? `⚡ 锋面 ${exp.distLabel}` : `⚡ Front ${exp.distLabel}`;
        const halfW = Math.ceil(label.length * (isZh ? 5.5 : 4.1) + 10);
        const safeX = clamp(mx, halfW + 8, Math.max(halfW + 8, rightSafe - halfW - 6));
        drawPillLabelFn(context, label, safeX, my, {
          borderColor: highlighted ? "rgba(251, 146, 60, 0.92)" : "rgba(245, 158, 11, 0.76)",
          textColor: "#ffedd5",
          bgColor: "rgba(44, 18, 10, 0.92)",
        });
      }
    }
  }
  return exposures;
}

export function drawSelectedBeaconFulfillmentRing(
  context,
  renderState,
  width,
  height,
  cameraState,
  hoverSelection,
  animationMs = 0,
  isZh = true,
) {
  const bounds = renderState?.world_bounds;
  if (!bounds || typeof context.arc !== "function") return;
  const activeRef = hoverSelection?.kind === "site_beacon"
    ? hoverSelection
    : (renderState?.selection?.kind === "site_beacon" ? renderState.selection : null);
  if (!activeRef?.id) return;
  const bcn = resolveEffectiveSiteBeacons(renderState).find((b) => b.id === activeRef.id);
  if (!bcn?.pos) return;
  const pt = toCanvasPoint(bcn.pos, bounds, width, height, cameraState);
  if (!pt) return;

  const summary = describeSiteBeaconSummary(bcn, isZh);
  const pulse = 1 + 0.04 * Math.sin(animationMs / 360);
  const r = 28 * pulse;

  if (typeof context.save === "function") context.save();
  if (typeof context.createRadialGradient === "function") {
    const grad = context.createRadialGradient(pt.x, pt.y, 6, pt.x, pt.y, r + 4);
    grad.addColorStop(0, summary.isBuy ? "rgba(16, 185, 129, 0.24)" : "rgba(245, 158, 11, 0.24)");
    grad.addColorStop(1, "rgba(6, 15, 22, 0)");
    context.fillStyle = grad;
    context.beginPath();
    context.arc(pt.x, pt.y, r + 4, 0, Math.PI * 2);
    context.fill();
  }
  if (typeof context.setLineDash === "function") context.setLineDash([4, 3]);
  context.beginPath();
  context.arc(pt.x, pt.y, r, 0, Math.PI * 2);
  context.strokeStyle = summary.isBuy ? "rgba(110, 231, 183, 0.86)" : "rgba(253, 224, 71, 0.86)";
  context.lineWidth = 1.65;
  context.stroke();

  if (typeof context.setLineDash === "function") context.setLineDash([]);
  for (let k = 0; k < 4; k += 1) {
    const a = (Math.PI / 2) * k + Math.PI / 4;
    context.beginPath();
    context.moveTo(pt.x + Math.cos(a) * (r - 3), pt.y + Math.sin(a) * (r - 3));
    context.lineTo(pt.x + Math.cos(a) * (r + 3.5), pt.y + Math.sin(a) * (r + 3.5));
    context.strokeStyle = summary.isBuy ? "#6ee7b7" : "#fde047";
    context.lineWidth = 1.4;
    context.stroke();
  }
  if (typeof context.restore === "function") context.restore();
}
