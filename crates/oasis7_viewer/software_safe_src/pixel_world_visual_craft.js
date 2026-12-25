// Pure Canvas2D Aerospace Glassmorphic Avionics, Stage-Signature Cartography
// & Orbital Constellation Visual Craft:
// - Glassmorphic obsidian-gradient plaque surfaces with top inner specular rim,
//   semantic luminous spines, and corner micro-reticle fiducials on focused cards.
// - 10-cell segmented LED instrument progress meters (single & split power/cargo).
// - 45-degree chamfered CAD orthogonal-elbow leader callouts with glowing anchor pips.
// - Pioneer Stage Polar Recon Rangefinder Rose (5 km & 12 km true world range rings
//   with compass azimuth ticks around the starter landing outpost).
// - Metropolis Macro Orbital Constellation: jewel-faceted orbital mineral markers,
//   compact satellite vital micro-chips ("94%"), and 3-layer luminous arterial
//   light-pipe conduits with hub junction collars.

import {
  resolveDeconflictedPillSlot,
  truncateCanvasPillText,
} from "./pixel_world_bilingual_labels.js";
import { toCanvasPoint } from "./pixel_world_hotspot_projection.js";
import {
  resolveCanvasRightSafeLimit,
} from "./pixel_world_tactical_units.js";
import { computeWorldProjectedRadiusPx } from "./pixel_world_zoom_cartography.js";
import { resolveSemanticZoomProfile } from "./pixel_world_zoom_lod.js";

function clamp(v, lo, hi) {
  return Math.max(lo, Math.min(hi, v));
}

export function traceChamferPolygon(context, x, y, w, h, cut = 4) {
  if (typeof context.moveTo !== "function" || typeof context.lineTo !== "function") return false;
  context.beginPath();
  context.moveTo(x + cut, y);
  context.lineTo(x + w - cut, y);
  context.lineTo(x + w, y + cut);
  context.lineTo(x + w, y + h - cut);
  context.lineTo(x + w - cut, y + h);
  context.lineTo(x + cut, y + h);
  context.lineTo(x, y + h - cut);
  context.lineTo(x, y + cut);
  if (typeof context.closePath === "function") context.closePath();
  return true;
}

export function drawCadOrthogonalLeaderLine(
  context,
  anchorPt,
  boxRect,
  borderColor,
  accentColor = "#38bdf8",
) {
  if (
    !anchorPt
    || !boxRect
    || typeof context.moveTo !== "function"
    || typeof context.lineTo !== "function"
    || typeof context.stroke !== "function"
  ) {
    return false;
  }

  const attachY = boxRect.top >= anchorPt.y ? boxRect.top : boxRect.top + boxRect.height;
  const startY = anchorPt.y + (boxRect.top >= anchorPt.y ? 8 : -8);
  const dx = boxRect.centerX - anchorPt.x;
  const dy = attachY - startY;
  const dist = Math.hypot(dx, dy);
  if (dist < 10 || dist > 112) return false;

  // 45-degree CAD orthogonal elbow bend (entity -> 45-deg knee -> dock point)
  const diag = Math.min(Math.abs(dx), Math.abs(dy)) * 0.68;
  const kneeX = anchorPt.x + Math.sign(dx || 1) * diag;
  const kneeY = startY + Math.sign(dy || 1) * diag;

  context.strokeStyle = borderColor;
  context.lineWidth = 1.1;
  context.beginPath();
  context.moveTo(anchorPt.x, startY);
  if (Math.abs(dx) >= 6 && Math.abs(dy) >= 6) {
    context.lineTo(kneeX, kneeY);
  }
  context.lineTo(boxRect.centerX, attachY);
  context.stroke();

  // Glowing anchor terminal pip on entity side & crisp dock bar on plaque edge
  context.fillStyle = accentColor;
  context.fillRect(Math.round(anchorPt.x - 1.6), Math.round(startY - 1.6), 3.2, 3.2);
  context.fillRect(Math.round(boxRect.centerX - 3.5), Math.round(attachY - 0.8), 7, 1.8);
  return true;
}

export function drawGlassmorphicPlaqueSurface(
  context,
  left,
  top,
  boxW,
  boxH,
  {
    bgColor = "rgba(7, 16, 26, 0.94)",
    topTint = "rgba(18, 38, 56, 0.95)",
    bottomTint = "rgba(5, 12, 20, 0.96)",
    borderColor = "rgba(110, 231, 183, 0.62)",
    accentColor = "#34d399",
    cut = 4.5,
    isFocused = false,
  } = {},
) {
  const canPoly = traceChamferPolygon(context, left + 1.5, top + 2.5, boxW, boxH, cut)
    && typeof context.fill === "function";

  if (canPoly) {
    // Deep elevation drop shadow
    context.fillStyle = isFocused ? "rgba(2, 6, 13, 0.74)" : "rgba(2, 6, 13, 0.62)";
    context.fill();

    // Soft outer halo on selected / primary focal plaques
    if (isFocused && typeof context.stroke === "function") {
      traceChamferPolygon(context, left - 1, top - 1, boxW + 2, boxH + 2, cut + 1);
      context.strokeStyle = "rgba(251, 191, 36, 0.24)";
      context.lineWidth = 2.2;
      context.stroke();
    }

    traceChamferPolygon(context, left, top, boxW, boxH, cut);
    if (typeof context.createLinearGradient === "function") {
      const grad = context.createLinearGradient(left, top, left, top + boxH);
      grad.addColorStop(0, topTint);
      grad.addColorStop(1, bottomTint);
      context.fillStyle = grad;
    } else {
      context.fillStyle = bgColor;
    }
    context.fill();

    context.strokeStyle = borderColor;
    context.lineWidth = isFocused ? 1.35 : 1.15;
    context.stroke();
  } else {
    context.fillStyle = bgColor;
    context.fillRect(left, top, boxW, boxH);
    if (typeof context.strokeRect === "function") {
      context.strokeStyle = borderColor;
      context.lineWidth = isFocused ? 1.3 : 1.1;
      context.strokeRect(left + 0.5, top + 0.5, boxW - 1, boxH - 1);
    }
  }

  // Top inner specular glass highlight hairline
  context.fillStyle = isFocused ? "rgba(255, 251, 235, 0.22)" : "rgba(224, 242, 254, 0.15)";
  context.fillRect(left + cut + 1, top + 1, Math.max(6, boxW - (cut + 1) * 2), 1);

  // Dual-layer luminous vertical semantic spine
  context.fillStyle = accentColor;
  context.fillRect(left + 2.4, top + 4, 2.6, Math.max(6, boxH - 8));
  context.fillStyle = "rgba(255, 255, 255, 0.35)";
  context.fillRect(left + 2.4, top + 4, 1, Math.max(3, Math.round((boxH - 8) * 0.45)));

  // Corner micro-fiducial ticks on focused/selected avionics plaques
  if (isFocused) {
    context.fillStyle = accentColor;
    context.fillRect(left + boxW - 5.5, top + 2.2, 3.2, 1.4);
    context.fillRect(left + boxW - 3.6, top + 2.2, 1.4, 3.2);
  }
}

export function drawSegmentedAvionicsMeterBar(
  context,
  barX,
  barY,
  barW,
  meterPct,
  meterColor = "#34d399",
  secondaryPct = null,
  secondaryColor = "#fbbf24",
) {
  if (meterPct === null || !Number.isFinite(meterPct) || barW < 18) return;

  const renderCells = (startX, widthPx, pct, activeColor, cells) => {
    const gap = 1.4;
    const cellW = Math.max(2, (widthPx - gap * (cells - 1)) / cells);
    const litCount = clamp(Math.round((clamp(pct, 0, 100) / 100) * cells), pct > 0 ? 1 : 0, cells);
    for (let i = 0; i < cells; i += 1) {
      const cx = startX + i * (cellW + gap);
      context.fillStyle = i < litCount ? activeColor : "rgba(15, 23, 42, 0.88)";
      context.fillRect(Math.round(cx * 10) / 10, barY, Math.max(1.6, cellW), 2.4);
    }
  };

  if (secondaryPct !== null && Number.isFinite(secondaryPct)) {
    const halfW = Math.floor((barW - 6) / 2);
    renderCells(barX, halfW, meterPct, meterColor, 6);
    renderCells(barX + halfW + 6, halfW, secondaryPct, secondaryColor, 5);
  } else {
    renderCells(barX, barW, meterPct, meterColor, 10);
  }
}

export function drawOrbitalSatelliteVitalChip(
  context,
  pctText,
  anchorPt,
  topY,
  {
    accentColor = "#34d399",
    borderColor = "rgba(94, 234, 212, 0.52)",
    textColor = "#d1fae5",
  } = {},
  placedRects = null,
  width = 1440,
  height = 900,
) {
  if (!pctText || !anchorPt || typeof context.fillText !== "function") return null;
  const label = truncateCanvasPillText(pctText, 12);
  context.font = "700 9.6px 'JetBrains Mono', 'Noto Sans SC', system-ui, monospace";
  const tw = typeof context.measureText === "function"
    ? context.measureText(label).width
    : label.length * 6;
  const boxW = Math.ceil(tw + 17);
  const boxH = 15.5;
  const rightSafe = resolveCanvasRightSafeLimit(width);
  const slot = Array.isArray(placedRects)
    ? resolveDeconflictedPillSlot(anchorPt.x, topY, boxW, boxH, placedRects, width, height, rightSafe)
    : { centerX: anchorPt.x, left: Math.round(anchorPt.x - boxW / 2), top: Math.round(topY) };

  drawGlassmorphicPlaqueSurface(context, slot.left, slot.top, boxW, boxH, {
    topTint: "rgba(10, 32, 36, 0.92)",
    bottomTint: "rgba(4, 14, 20, 0.94)",
    borderColor,
    accentColor,
    cut: 3,
    isFocused: false,
  });

  // Glowing micro status pip + compact tabular percentage
  context.fillStyle = accentColor;
  context.fillRect(slot.left + 5.5, Math.round(slot.top + boxH / 2 - 1.6), 3.2, 3.2);
  context.font = "700 9.6px 'JetBrains Mono', 'Noto Sans SC', system-ui, monospace";
  context.fillStyle = textColor;
  context.textAlign = "left";
  context.textBaseline = "middle";
  context.fillText(label, slot.left + 11, slot.top + boxH / 2 + 0.4);
  return slot;
}

export function drawMacroOrbitalMineralFacet(context, pt, rgb, isHovered = false) {
  if (!pt) return;
  const r = isHovered ? 7.2 : 5.4;
  if (typeof context.moveTo === "function" && typeof context.lineTo === "function" && typeof context.fill === "function") {
    context.beginPath();
    context.moveTo(pt.x, pt.y - r);
    context.lineTo(pt.x + r, pt.y);
    context.lineTo(pt.x, pt.y + r);
    context.lineTo(pt.x - r, pt.y);
    if (typeof context.closePath === "function") context.closePath();
    context.fillStyle = `rgba(${rgb[0]}, ${rgb[1]}, ${rgb[2]}, ${isHovered ? 0.55 : 0.34})`;
    context.fill();
    context.strokeStyle = isHovered
      ? "#7dd3fc"
      : `rgba(${Math.min(255, rgb[0] + 45)}, ${Math.min(255, rgb[1] + 45)}, ${Math.min(255, rgb[2] + 45)}, 0.82)`;
    context.lineWidth = isHovered ? 1.6 : 1.1;
    context.stroke();
  } else {
    context.fillStyle = `rgba(${rgb[0]}, ${rgb[1]}, ${rgb[2]}, 0.75)`;
    context.fillRect(Math.round(pt.x - 4), Math.round(pt.y - 4), 8, 8);
  }
  context.fillStyle = `rgba(${Math.min(255, rgb[0] + 85)}, ${Math.min(255, rgb[1] + 85)}, ${Math.min(255, rgb[2] + 85)}, 0.95)`;
  context.fillRect(Math.round(pt.x - 1.3), Math.round(pt.y - 1.3), 2.6, 2.6);
}

export function drawPioneerPolarSurveyRose(
  context,
  renderState,
  width,
  height,
  cameraState,
  animationMs = 0,
  isZh = false,
) {
  const bounds = renderState?.world_bounds;
  const hub = (renderState?.locations || [])[0];
  if (!bounds || !hub?.pos || typeof context.arc !== "function") return false;
  const profile = resolveSemanticZoomProfile(cameraState);
  if (profile.zoom < 0.85) return false;

  const pt = toCanvasPoint(hub.pos, bounds, width, height, cameraState);
  if (!pt) return false;

  const rInner = computeWorldProjectedRadiusPx(hub.pos, 500_000, bounds, width, height, cameraState);
  const rOuter = computeWorldProjectedRadiusPx(hub.pos, 1_150_000, bounds, width, height, cameraState);
  if (rOuter < 90) return false;

  if (typeof context.save === "function") context.save();

  // Concentric 5 km & 11.5 km polar survey rings
  if (typeof context.setLineDash === "function") context.setLineDash([2, 6]);
  context.strokeStyle = "rgba(56, 189, 248, 0.19)";
  context.lineWidth = 1;
  context.beginPath();
  context.arc(pt.x, pt.y, rInner, 0, Math.PI * 2);
  context.stroke();

  if (typeof context.setLineDash === "function") context.setLineDash([6, 6]);
  context.strokeStyle = "rgba(94, 234, 212, 0.17)";
  context.beginPath();
  context.arc(pt.x, pt.y, rOuter, 0, Math.PI * 2);
  context.stroke();
  if (typeof context.setLineDash === "function") context.setLineDash([]);

  // 30-degree radial survey azimuth hairlines between inner & outer rings
  if (typeof context.moveTo === "function" && typeof context.lineTo === "function") {
    context.strokeStyle = "rgba(125, 211, 252, 0.11)";
    context.lineWidth = 0.9;
    context.beginPath();
    for (let deg = 0; deg < 360; deg += 30) {
      const rad = (deg * Math.PI) / 180;
      const cos = Math.cos(rad);
      const sin = Math.sin(rad);
      const r0 = deg % 90 === 0 ? Math.max(36, rInner * 0.62) : rInner;
      const r1 = deg % 90 === 0 ? rOuter + 8 : rOuter;
      context.moveTo(pt.x + cos * r0, pt.y + sin * r0);
      context.lineTo(pt.x + cos * r1, pt.y + sin * r1);
    }
    context.stroke();
  }

  // Subtle rotating frontier lidar sweep sector on outer ring
  const sweep = ((animationMs / 6400) % 1) * Math.PI * 2 - Math.PI / 3;
  context.beginPath();
  context.arc(pt.x, pt.y, rOuter, sweep, sweep + 0.36);
  context.strokeStyle = "rgba(56, 189, 248, 0.46)";
  context.lineWidth = 1.8;
  context.stroke();

  // Whisper-clean polar range & cardinal bearing watermarks
  if (typeof context.fillText === "function") {
    context.font = "600 9.5px 'JetBrains Mono', 'Noto Sans SC', system-ui, monospace";
    context.fillStyle = "rgba(125, 211, 252, 0.56)";
    context.textAlign = "left";
    context.textBaseline = "middle";
    const rightSafe = resolveCanvasRightSafeLimit(width);
    if (pt.x + rInner + 44 < rightSafe) {
      context.fillText("5.0 km", Math.round(pt.x + rInner * 0.72), Math.round(pt.y - rInner * 0.7 - 4));
    }
    if (pt.x + rOuter + 56 < rightSafe) {
      context.fillText(
        isZh ? "11.5 km · 勘探圈" : "11.5 km · SURVEY",
        Math.round(pt.x + rOuter * 0.71),
        Math.round(pt.y - rOuter * 0.71 - 4),
      );
    }
    context.textAlign = "center";
    context.fillStyle = "rgba(94, 234, 212, 0.5)";
    const northLabelY = Math.round(pt.y - rOuter - 11);
    if (northLabelY > 118) {
      context.fillText("000° N", Math.round(pt.x), northLabelY);
    } else if (pt.y - rOuter + 15 > 92) {
      context.fillText("000° N", Math.round(pt.x + 36), Math.round(pt.y - rOuter + 14));
    }
    if (pt.x + rOuter + 32 < rightSafe) {
      context.fillText("090° E", Math.round(pt.x + rOuter + 22), Math.round(pt.y));
    }
    if (pt.x - rOuter - 32 > 44) {
      context.fillText("270° W", Math.round(pt.x - rOuter - 22), Math.round(pt.y));
    }
  }

  if (typeof context.restore === "function") context.restore();
  return true;
}

export function drawLuminousArterialFilament(
  context,
  fromPt,
  toPt,
  {
    blocked = false,
    degraded = false,
    associated = false,
    isMacroConstellation = false,
    animationMs = 0,
  } = {},
) {
  if (!fromPt || !toPt || typeof context.moveTo !== "function" || typeof context.lineTo !== "function") return;
  const dx = toPt.x - fromPt.x;
  const dy = toPt.y - fromPt.y;
  const span = Math.hypot(dx, dy);
  if (span < 26) return;

  if (typeof context.save === "function") context.save();

  // Outer atmospheric light-pipe bloom
  context.beginPath();
  context.moveTo(fromPt.x, fromPt.y);
  context.lineTo(toPt.x, toPt.y);
  context.strokeStyle = blocked
    ? "rgba(248, 113, 113, 0.2)"
    : degraded
      ? "rgba(251, 146, 60, 0.22)"
      : associated
        ? "rgba(250, 204, 21, 0.2)"
        : "rgba(56, 189, 248, 0.16)";
  context.lineWidth = isMacroConstellation ? 7.5 : 8.5;
  context.stroke();

  // Crisp inner optical core filament
  context.beginPath();
  context.moveTo(fromPt.x, fromPt.y);
  context.lineTo(toPt.x, toPt.y);
  context.strokeStyle = blocked
    ? "rgba(254, 202, 202, 0.65)"
    : degraded
      ? "rgba(254, 215, 170, 0.68)"
      : associated
        ? "rgba(254, 240, 138, 0.62)"
        : "rgba(167, 243, 208, 0.56)";
  context.lineWidth = 1.15;
  context.stroke();

  // Gliding high-luminance energy pulse along primary active arterial trunks
  if (!blocked && span >= 54) {
    const speed = degraded ? 2600 : 1700;
    const t = ((animationMs / speed) + ((fromPt.x + toPt.y) % 100) / 100) % 1;
    const px = fromPt.x + dx * t;
    const py = fromPt.y + dy * t;
    const ux = dx / span;
    const uy = dy / span;
    context.beginPath();
    context.moveTo(px - ux * 7, py - uy * 7);
    context.lineTo(px + ux * 4, py + uy * 4);
    context.strokeStyle = degraded ? "#ffedd5" : (associated ? "#fef9c3" : "#e0f2fe");
    context.lineWidth = 2.4;
    context.stroke();
  }

  if (typeof context.restore === "function") context.restore();
}

export function drawDiegeticPerimeterRangeArcBadge(
  context,
  anchorPt,
  radiusCm,
  isZh = false,
) {
  if (!anchorPt || !(Number(radiusCm) > 0) || typeof context.fillText !== "function") return;
  const radiusKm = (Number(radiusCm) / 100_000).toFixed(1).replace(/\.0$/, "");
  const label = isZh ? `半径 ${radiusKm} km` : `R ${radiusKm} km`;
  context.font = "600 9.6px 'JetBrains Mono', 'Noto Sans SC', system-ui, monospace";
  const tw = typeof context.measureText === "function" ? context.measureText(label).width : label.length * 6;
  const bw = Math.ceil(tw + 12);
  const bh = 14.5;
  const bx = Math.round(anchorPt.x - bw / 2);
  const by = Math.round(anchorPt.y - bh / 2);

  context.fillStyle = "rgba(5, 18, 22, 0.82)";
  context.fillRect(bx, by, bw, bh);
  if (typeof context.strokeRect === "function") {
    context.strokeStyle = "rgba(94, 234, 212, 0.34)";
    context.lineWidth = 0.9;
    context.strokeRect(bx + 0.5, by + 0.5, bw - 1, bh - 1);
  }
  context.fillStyle = "rgba(167, 243, 208, 0.82)";
  context.textAlign = "center";
  context.textBaseline = "middle";
  context.fillText(label, anchorPt.x, anchorPt.y + 0.4);
}
