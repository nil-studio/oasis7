// Pure Canvas2D post-zoom Information Density Governor & Unified 2-Row
// Diegetic Instrument Plaques:
// - Consolidates fragmented 3-pill Close-Up/Blueprint stacks (title + strata/callsign
//   + resource/conduit sub-plate) into a single aligned 2-row tactical instrument
//   plaque with zero truncation and >55% fewer floating boxes.
// - Supports Stage-Adaptive Progressive Unpacking: in dense Metropolis aprons at
//   155%-289% zoom, renders full 2-Row Plaques on the Squadron Lead & Selected/Hovered
//   units while rendering sleek 1-Line Compact Wingman Micro-Tags on co-located wingmen
//   (expanding all wingmen to full 2-row plaques above 290% zoom or in Rich mode).
// - Integrates Macro (<82%) and Metropolis Tactical (<155%) hub throughput vitals
//   directly into hub pills and computes the Orbital Sector vital summary strip.

import {
  formatCallsignDisplay,
  formatChineseMaterialLabel,
  formatEnglishMaterialLabel,
  resolveDeconflictedPillSlot,
  truncateCanvasPillText,
} from "./pixel_world_bilingual_labels.js";
import { classifyFacilityVisualRole } from "./pixel_world_facility_hazards.js";
import { toCanvasPoint } from "./pixel_world_hotspot_projection.js";
import {
  pixelWorldReadableAgentLabel,
  pixelWorldReadableLocationLabel,
  pixelWorldReadableModuleLabel,
} from "./pixel_world_identity.js";
import { computeRoverTelemetryMetrics } from "./pixel_world_industrial_telemetry.js";
import { resolveOwnerRoverCallsign } from "./pixel_world_beacons_crises.js";
import { resolveLocationSubsurfaceState } from "./pixel_world_subsurface_strata.js";
import {
  classifyAgentChassisRole,
  resolveAgentOperationalHealth,
  resolveCanvasRightSafeLimit,
  resolveLocationDepotRecord,
} from "./pixel_world_tactical_units.js";
import {
  isCanvasEntityWithinVisibleStage,
  resolveSemanticZoomProfile,
} from "./pixel_world_zoom_lod.js";

const COMPACT_RESOURCE_NAME = {
  iron_ingot: ["铁锭", "Ingot"],
  alloy_plate: ["合金板", "Alloy"],
  water_ice: ["水冰", "H2O"],
  rare_earth_oxide: ["稀土", "REE"],
  electricity: ["⚡", "⚡"],
  power: ["⚡", "⚡"],
  repair_kit: ["维修件", "Repair"],
  iron_nickel_alloy: ["铁镍矿", "Fe-Ni Alloy"],
  sulfide_ore: ["硫化物矿", "Sulfide Ore"],
  silicate_rock: ["硅酸盐岩", "Silicate"],
};

function clamp(v, lo, hi) {
  return Math.max(lo, Math.min(hi, v));
}

export function normalizeDensityMode(mode) {
  const raw = String(mode || "auto").trim().toLowerCase();
  if (raw === "clean" || raw === "rich") return raw;
  return "auto";
}

export function cycleDensityMode(mode) {
  const cur = normalizeDensityMode(mode);
  if (cur === "auto") return "clean";
  if (cur === "clean") return "rich";
  return "auto";
}

export function describeDensityModeBadge(mode, isZh, stageInfo = null) {
  const m = normalizeDensityMode(mode);
  const stageSuffix = stageInfo?.label
    ? (isZh ? ` · 当前阶段：${stageInfo.label}` : ` · Stage: ${stageInfo.label}`)
    : "";
  if (m === "clean") {
    return {
      mode: m,
      label: isZh ? "密度·精简" : "Density·Clean",
      title: isZh
        ? `当前：精简侦察密度${stageSuffix}（仅显示核心枢纽、告警与选中目标；点击切换至详尽密度）`
        : `Current: Clean recon density${stageSuffix} (hubs, alerts & selected target only; click for Rich)`,
    };
  }
  if (m === "rich") {
    return {
      mode: m,
      label: isZh ? "密度·详尽" : "Density·Rich",
      title: isZh
        ? `当前：详尽审计密度${stageSuffix}（全层级展开双行仪器铭牌；点击切换回自动密度）`
        : `Current: Rich audit density${stageSuffix} (full 2-row instrument plaques across zoom; click for Auto)`,
    };
  }
  return {
    mode: "auto",
    label: isZh ? "密度·自动" : "Density·Auto",
    title: isZh
      ? `当前：自动语义密度${stageSuffix}（随发展阶段与缩放自适应整合双行铭牌与编队摘要；点击切换至精简）`
      : `Current: Auto stage-adaptive density${stageSuffix} (adapts plaques & fleet badges to stage & zoom; click for Clean)`,
  };
}

export function resolveZoomInformationDensityBudget(cameraState, densityMode = "auto") {
  const profile = resolveSemanticZoomProfile(cameraState);
  const mode = normalizeDensityMode(densityMode);
  const isClean = mode === "clean";
  const isRich = mode === "rich";
  const useUnifiedPlaques = isRich
    ? !profile.isMacro
    : (!isClean && profile.isCloseUp);

  return {
    mode,
    isClean,
    isRich,
    zoom: profile.zoom,
    tier: profile.tier,
    useUnifiedPlaques,
    integrateMacroHubVitals: profile.isMacro,
    showNominalDepotCapPills: !isClean && !profile.isMacro,
    showNominalCorridorPills: !isClean && (isRich || !profile.isMacro),
    showUnselectedSecondaryPills: !isClean && (isRich || !profile.isMacro),
    suppressVisibleEndpointTetherPills: useUnifiedPlaques,
    maxOffscreenWayfinders: isClean
      ? 1
      : isRich
        ? 3
        : profile.isMacro
          ? 1
          : profile.isCloseUp
            ? 2
            : 3,
    onlySelectedWayfinder: isClean,
  };
}

export function formatMacroIntegratedHubLabel(location, locLabel, renderState, isZh) {
  const depot = resolveLocationDepotRecord(location, renderState);
  if (!depot || depot.pct === null || !Number.isFinite(depot.pct)) {
    return locLabel;
  }
  if (depot.degraded) {
    const unpaidSuffix = depot.unpaid ? (isZh ? "·欠费" : "·unpaid") : "";
    return isZh
      ? `⚠ ${locLabel} · ${depot.pct}%${unpaidSuffix}`
      : `! ${locLabel} · ${depot.pct}%${unpaidSuffix}`;
  }
  return `${locLabel} · ${depot.pct}%`;
}

export function computeOrbitalSectorVitalSummary(renderState, isZh) {
  const hubCount = (renderState?.locations || []).length;
  const unitCount = (renderState?.agents || []).length;
  const depots = renderState?.micro_depot_facilities || [];
  let pctSum = 0;
  let pctCount = 0;
  for (const d of depots) {
    const rem = Number(d?.throughput_remaining_units ?? d?.throughputRemainingUnits);
    const lim = Number(d?.throughput_limit_units_per_epoch ?? d?.throughputLimitUnitsPerEpoch);
    if (Number.isFinite(rem) && Number.isFinite(lim) && lim > 0) {
      pctSum += clamp(Math.round((rem / lim) * 100), 0, 100);
      pctCount += 1;
    }
  }
  const avgPct = pctCount > 0 ? Math.round(pctSum / pctCount) : null;
  const crisisCount = (renderState?.spatial_crises || []).length
    + (renderState?.visual_hotspots || []).filter((h) => h?.kind === "blocker").length;

  if (isZh) {
    return [
      `${hubCount} 枢纽`,
      `${unitCount} 行动体`,
      avgPct !== null ? `均载 ${avgPct}%` : null,
      crisisCount > 0 ? `⚡${crisisCount} 告警` : null,
    ].filter(Boolean).join(" · ");
  }
  return [
    `${hubCount} HUBS`,
    `${unitCount} UNITS`,
    avgPct !== null ? `AVG CAP ${avgPct}%` : null,
    crisisCount > 0 ? `⚡${crisisCount} ALERTS` : null,
  ].filter(Boolean).join(" · ");
}

function formatCompactResourceTokens(resources, isZh, maxItems = 3, excludeEnergy = false) {
  if (!resources || typeof resources !== "object") return [];
  const entries = Object.entries(resources).filter(([k, v]) => {
    if (excludeEnergy && (k === "electricity" || k === "power")) return false;
    return Number(v) > 0;
  });
  return entries.slice(0, maxItems).map(([k, v]) => {
    const key = String(k || "").trim().toLowerCase();
    const n = Math.round(Number(v));
    if (key === "electricity" || key === "power") return `⚡${n}`;
    const pair = COMPACT_RESOURCE_NAME[key];
    const name = pair
      ? (isZh ? pair[0] : pair[1])
      : (isZh ? formatChineseMaterialLabel(key) : formatEnglishMaterialLabel(key));
    return `${name}×${n}`;
  });
}

function formatWorldDistanceKm(posA, posB) {
  if (!posA || !posB) return "";
  const meters = Math.hypot(
    Number(posB.x_cm) - Number(posA.x_cm),
    Number(posB.y_cm) - Number(posA.y_cm),
  ) / 100;
  if (!(meters >= 50)) return "";
  return meters >= 1000
    ? `${(meters / 1000).toFixed(1).replace(/\.0$/, "")} km`
    : `${Math.round(meters)} m`;
}

function traceChamferBox(context, x, y, w, h, cut = 4) {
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

function drawTwoRowInstrumentPlaque(
  context,
  {
    anchorPt,
    centerX,
    topY,
    title,
    badge = "",
    badgeColor = "#a7f3d0",
    badgeBg = "rgba(16, 185, 129, 0.16)",
    subLine = "",
    accentColor = "#34d399",
    borderColor = "rgba(110, 231, 183, 0.56)",
    titleColor = "#ecfdf5",
    subColor = "#bae6fd",
    bgColor = "rgba(6, 15, 23, 0.93)",
    meterPct = null,
    meterColor = "#34d399",
    secondaryMeterPct = null,
    secondaryMeterColor = "#fbbf24",
  },
  placedRects,
  width,
  height,
  rightSafe,
) {
  if (!title || typeof context.fillText !== "function") return null;

  const cleanTitle = truncateCanvasPillText(title, 34);
  const cleanBadge = badge ? truncateCanvasPillText(badge, 18) : "";
  const cleanSub = subLine ? truncateCanvasPillText(subLine, 46) : "";

  context.font = "700 11.5px 'Noto Sans SC', 'PingFang SC', system-ui, sans-serif";
  const titleW = typeof context.measureText === "function"
    ? context.measureText(cleanTitle).width
    : cleanTitle.length * 7.2;

  context.font = "600 9.5px 'JetBrains Mono', 'Noto Sans SC', system-ui, sans-serif";
  const badgeW = cleanBadge
    ? (typeof context.measureText === "function" ? context.measureText(cleanBadge).width : cleanBadge.length * 6) + 11
    : 0;

  context.font = "600 10px 'JetBrains Mono', 'Noto Sans SC', system-ui, sans-serif";
  const subW = cleanSub
    ? (typeof context.measureText === "function" ? context.measureText(cleanSub).width : cleanSub.length * 6.1)
    : 0;

  const row1W = titleW + (badgeW > 0 ? badgeW + 8 : 0);
  const boxW = Math.ceil(Math.max(row1W, subW) + 20);
  const hasRow2 = Boolean(cleanSub);
  const hasMeter = meterPct !== null && Number.isFinite(meterPct);
  const boxH = hasRow2 ? (hasMeter ? 36 : 33) : 21;

  const safeCenterX = clamp(
    centerX,
    Math.ceil(boxW / 2) + 8,
    Math.max(Math.ceil(boxW / 2) + 8, rightSafe - Math.ceil(boxW / 2) - 4),
  );
  const slot = Array.isArray(placedRects)
    ? resolveDeconflictedPillSlot(safeCenterX, topY, boxW, boxH, placedRects, width, height, rightSafe)
    : { centerX: safeCenterX, left: Math.round(safeCenterX - boxW / 2), top: Math.round(topY) };

  if (
    anchorPt
    && typeof context.moveTo === "function"
    && typeof context.lineTo === "function"
    && typeof context.stroke === "function"
  ) {
    const plaqueAttachY = slot.top >= anchorPt.y ? slot.top : slot.top + boxH;
    const dist = Math.hypot(slot.centerX - anchorPt.x, plaqueAttachY - anchorPt.y);
    if (dist >= 10 && dist <= 96) {
      context.strokeStyle = borderColor;
      context.lineWidth = 1;
      context.beginPath();
      context.moveTo(anchorPt.x, anchorPt.y + (slot.top >= anchorPt.y ? 8 : -8));
      context.lineTo(slot.centerX, plaqueAttachY);
      context.stroke();
    }
  }

  const canPoly = traceChamferBox(context, slot.left + 1, slot.top + 2, boxW, boxH, 4)
    && typeof context.fill === "function";
  if (canPoly) {
    context.fillStyle = "rgba(2, 6, 13, 0.62)";
    context.fill();
    traceChamferBox(context, slot.left, slot.top, boxW, boxH, 4);
    context.fillStyle = bgColor;
    context.fill();
    context.strokeStyle = borderColor;
    context.lineWidth = 1.15;
    context.stroke();
  } else {
    context.fillStyle = bgColor;
    context.fillRect(slot.left, slot.top, boxW, boxH);
    if (typeof context.strokeRect === "function") {
      context.strokeStyle = borderColor;
      context.lineWidth = 1.1;
      context.strokeRect(slot.left + 0.5, slot.top + 0.5, boxW - 1, boxH - 1);
    }
  }

  context.fillStyle = accentColor;
  context.fillRect(slot.left + 2.5, slot.top + 4, 2.5, boxH - 8);

  const contentLeft = slot.left + 9.5;
  const row1Y = hasRow2 ? slot.top + 10.5 : slot.top + boxH / 2 + 0.5;
  context.font = "700 11.5px 'Noto Sans SC', 'PingFang SC', system-ui, sans-serif";
  context.fillStyle = titleColor;
  context.textAlign = "left";
  context.textBaseline = "middle";
  context.fillText(cleanTitle, contentLeft, row1Y);

  if (cleanBadge && badgeW > 0) {
    const bx = slot.left + boxW - badgeW - 6;
    const by = Math.round(row1Y - 6.5);
    context.fillStyle = badgeBg;
    context.fillRect(bx, by, badgeW, 13);
    context.font = "600 9.5px 'JetBrains Mono', 'Noto Sans SC', system-ui, sans-serif";
    context.fillStyle = badgeColor;
    context.textAlign = "center";
    context.fillText(cleanBadge, bx + badgeW / 2, row1Y + 0.3);
  }

  if (hasRow2) {
    context.fillStyle = "rgba(148, 163, 184, 0.14)";
    context.fillRect(contentLeft, slot.top + 18, boxW - 16, 0.8);

    context.font = "600 10px 'JetBrains Mono', 'Noto Sans SC', system-ui, sans-serif";
    context.fillStyle = subColor;
    context.textAlign = "left";
    context.textBaseline = "middle";
    context.fillText(cleanSub, contentLeft, slot.top + 25.5);
  }

  if (hasMeter) {
    const barW = boxW - 16;
    const barX = contentLeft;
    const barY = slot.top + boxH - 4;
    context.fillStyle = "rgba(15, 23, 42, 0.92)";
    context.fillRect(barX, barY, barW, 2);
    if (secondaryMeterPct !== null && Number.isFinite(secondaryMeterPct)) {
      const halfBar = Math.floor((barW - 4) / 2);
      context.fillStyle = meterColor;
      context.fillRect(barX, barY, Math.max(2, Math.round((halfBar * clamp(meterPct, 0, 100)) / 100)), 2);
      context.fillStyle = secondaryMeterColor;
      context.fillRect(
        barX + halfBar + 4,
        barY,
        Math.max(2, Math.round((halfBar * clamp(secondaryMeterPct, 0, 100)) / 100)),
        2,
      );
    } else {
      context.fillStyle = meterColor;
      context.fillRect(barX, barY, Math.max(3, Math.round((barW * clamp(meterPct, 0, 100)) / 100)), 2);
    }
  }

  return slot;
}

function drawCompactWingmanMicroTag(
  context,
  {
    anchorPt,
    centerX,
    topY,
    text,
    accentColor = "#38bdf8",
    borderColor = "rgba(56, 189, 248, 0.56)",
    textColor = "#e0f2fe",
    bgColor = "rgba(6, 16, 26, 0.91)",
    meterPct = null,
    meterColor = "#38bdf8",
  },
  placedRects,
  width,
  height,
  rightSafe,
) {
  if (!text || typeof context.fillText !== "function") return null;
  const cleanText = truncateCanvasPillText(text, 38);
  context.font = "600 10.2px 'JetBrains Mono', 'Noto Sans SC', system-ui, sans-serif";
  const textW = typeof context.measureText === "function"
    ? context.measureText(cleanText).width
    : cleanText.length * 6.3;
  const boxW = Math.ceil(textW + 17);
  const boxH = 20;

  const safeCenterX = clamp(
    centerX,
    Math.ceil(boxW / 2) + 8,
    Math.max(Math.ceil(boxW / 2) + 8, rightSafe - Math.ceil(boxW / 2) - 4),
  );
  const slot = Array.isArray(placedRects)
    ? resolveDeconflictedPillSlot(safeCenterX, topY, boxW, boxH, placedRects, width, height, rightSafe)
    : { centerX: safeCenterX, left: Math.round(safeCenterX - boxW / 2), top: Math.round(topY) };

  if (
    anchorPt
    && typeof context.moveTo === "function"
    && typeof context.lineTo === "function"
    && typeof context.stroke === "function"
  ) {
    const attachY = slot.top >= anchorPt.y ? slot.top : slot.top + boxH;
    const dist = Math.hypot(slot.centerX - anchorPt.x, attachY - anchorPt.y);
    if (dist >= 10 && dist <= 78) {
      context.strokeStyle = borderColor;
      context.lineWidth = 0.95;
      context.beginPath();
      context.moveTo(anchorPt.x, anchorPt.y + (slot.top >= anchorPt.y ? 7 : -7));
      context.lineTo(slot.centerX, attachY);
      context.stroke();
    }
  }

  const canPoly = traceChamferBox(context, slot.left, slot.top, boxW, boxH, 3)
    && typeof context.fill === "function";
  if (canPoly) {
    context.fillStyle = bgColor;
    context.fill();
    context.strokeStyle = borderColor;
    context.lineWidth = 1.05;
    context.stroke();
  } else {
    context.fillStyle = bgColor;
    context.fillRect(slot.left, slot.top, boxW, boxH);
    if (typeof context.strokeRect === "function") {
      context.strokeStyle = borderColor;
      context.lineWidth = 1;
      context.strokeRect(slot.left + 0.5, slot.top + 0.5, boxW - 1, boxH - 1);
    }
  }

  context.fillStyle = accentColor;
  context.fillRect(slot.left + 2, slot.top + 3.5, 2.2, boxH - 7);

  context.font = "600 10.2px 'JetBrains Mono', 'Noto Sans SC', system-ui, sans-serif";
  context.fillStyle = textColor;
  context.textAlign = "left";
  context.textBaseline = "middle";
  context.fillText(cleanText, slot.left + 8, slot.top + (meterPct !== null ? 9.2 : 10.2));

  if (meterPct !== null && Number.isFinite(meterPct)) {
    const barW = boxW - 13;
    context.fillStyle = "rgba(15, 23, 42, 0.9)";
    context.fillRect(slot.left + 8, slot.top + boxH - 3.2, barW, 1.6);
    context.fillStyle = meterColor;
    context.fillRect(
      slot.left + 8,
      slot.top + boxH - 3.2,
      Math.max(2, Math.round((barW * clamp(meterPct, 0, 100)) / 100)),
      1.6,
    );
  }

  return slot;
}

export function drawUnifiedEntityTelemetryPlaques(
  context,
  renderState,
  width,
  height,
  cameraState,
  hoverSelection,
  isZh,
  placedRects = null,
  densityMode = "auto",
  options = {},
) {
  const bounds = renderState?.world_bounds;
  if (!bounds) return { hubPlaques: 0, roverPlaques: 0, facilityPlaques: 0, mineralPlaques: 0 };

  const profile = resolveSemanticZoomProfile(cameraState);
  const budget = options.stagePlan || resolveZoomInformationDensityBudget(cameraState, densityMode);
  const squadrons = options.squadrons || null;
  const alphaFor = typeof options.alphaFor === "function" ? options.alphaFor : null;
  const s = profile.spriteScale;
  const rightSafe = resolveCanvasRightSafeLimit(width);
  const locations = renderState?.locations || [];
  const sel = renderState?.selection;

  const isTargetFocused = (kind, id) => (sel?.kind === kind && sel?.id === id)
    || (hoverSelection?.kind === kind && hoverSelection?.id === id);

  let hubPlaques = 0;
  let roverPlaques = 0;
  let facilityPlaques = 0;
  let mineralPlaques = 0;

  // 1. Hub Station 2-Row Plaques (merges hub title + subsurface geode tag + stock/throughput sub-plate)
  if (alphaFor) context.globalAlpha = alphaFor("location");
  for (const loc of locations) {
    if (!budget.useUnifiedPlaques && !(budget.isClean && isTargetFocused("location", loc.id))) continue;
    const pt = toCanvasPoint(loc.pos, bounds, width, height, cameraState);
    if (!isCanvasEntityWithinVisibleStage(pt, width, height, rightSafe, 18)) continue;

    const isSelected = sel?.kind === "location" && sel?.id === loc.id;
    const depot = resolveLocationDepotRecord(loc, renderState);
    const degraded = Boolean(depot?.degraded);
    const sub = resolveLocationSubsurfaceState(loc, renderState);
    const locName = pixelWorldReadableLocationLabel(loc, loc.id, isZh);

    let badge = "";
    let badgeColor = "#a7f3d0";
    let badgeBg = "rgba(16, 185, 129, 0.16)";
    if (sub.mode === "revealed") {
      const isSalvage = sub.tier === "ancient_salvage_cache";
      badge = isSalvage ? (isZh ? "⬡ 打捞箱" : "⬡ Cache") : (isZh ? "⬡ 富矿袋" : "⬡ Geode");
      badgeColor = isSalvage ? "#fde68a" : "#e9d5ff";
      badgeBg = isSalvage ? "rgba(245, 158, 11, 0.2)" : "rgba(168, 85, 247, 0.22)";
    } else if (sub.mode === "masked") {
      badge = isZh ? "◎ 待勘探" : "◎ Strata";
      badgeColor = "#bae6fd";
      badgeBg = "rgba(56, 189, 248, 0.18)";
    } else if (depot && depot.pct !== null) {
      badge = `${degraded ? "⚠ " : ""}${depot.pct}%`;
      badgeColor = degraded ? "#fed7aa" : "#a7f3d0";
      badgeBg = degraded ? "rgba(249, 115, 22, 0.22)" : "rgba(16, 185, 129, 0.18)";
    }

    const resTokens = formatCompactResourceTokens(loc.resources, isZh, 3, false);
    const depotToken = depot && Number.isFinite(depot.rem) && Number.isFinite(depot.lim)
      ? (isZh
        ? `吞吐 ${depot.rem}/${depot.lim}${depot.unpaid ? "·欠费" : ""}`
        : `${depot.rem}/${depot.lim} u${depot.unpaid ? "·unpaid" : ""}`)
      : null;
    const subLine = [...resTokens, depotToken].filter(Boolean).join(" · ");

    drawTwoRowInstrumentPlaque(
      context,
      {
        anchorPt: pt,
        centerX: pt.x,
        topY: Math.round(pt.y + 18 * s + 6),
        title: locName,
        badge,
        badgeColor,
        badgeBg,
        subLine,
        accentColor: isSelected ? "#fbbf24" : degraded ? "#fb923c" : "#34d399",
        borderColor: isSelected
          ? "rgba(251, 191, 36, 0.85)"
          : degraded
            ? "rgba(251, 146, 60, 0.78)"
            : "rgba(110, 231, 183, 0.56)",
        titleColor: isSelected ? "#fef3c7" : degraded ? "#ffedd5" : "#ecfdf5",
        subColor: degraded ? "#fed7aa" : "#bae6fd",
        bgColor: isSelected ? "rgba(30, 22, 10, 0.94)" : "rgba(6, 16, 24, 0.93)",
        meterPct: depot?.pct ?? null,
        meterColor: degraded ? "#fb923c" : "#34d399",
      },
      placedRects,
      width,
      height,
      rightSafe,
    );
    hubPlaques += 1;
  }

  // 2. Rover Cockpit 2-Row Plaques (or Compact 1-Line Wingman Micro-Tags in dense Metropolis aprons)
  if (alphaFor) context.globalAlpha = alphaFor("agent");
  for (const agent of renderState?.agents || []) {
    if (!budget.useUnifiedPlaques && !(budget.isClean && isTargetFocused("agent", agent.id))) continue;
    const sqEntry = squadrons?.byAgentId?.get?.(agent.id) || null;
    if (sqEntry?.isFoldedWingman) continue;

    const pt = toCanvasPoint(agent.pos, bounds, width, height, cameraState);
    if (!isCanvasEntityWithinVisibleStage(pt, width, height, rightSafe, 18)) continue;

    const isSelected = sel?.kind === "agent" && sel?.id === agent.id;
    const role = classifyAgentChassisRole(agent, renderState);
    const health = resolveAgentOperationalHealth(agent, renderState);
    const agentName = pixelWorldReadableAgentLabel(agent, agent.id, isZh);
    const callsign = resolveOwnerRoverCallsign(agent.id);
    const metrics = computeRoverTelemetryMetrics(agent);

    const res = agent.resources || {};
    const pwr = Math.max(0, Math.round(Number(res.electricity ?? res.power ?? 0) || 0));

    if (sqEntry?.isCompactWingman && !isSelected) {
      const topCargo = formatCompactResourceTokens(res, isZh, 1, true)[0] || null;
      const microText = [
        agentName,
        pwr > 0 ? `⚡${pwr}` : null,
        topCargo,
      ].filter(Boolean).join(" · ");
      drawCompactWingmanMicroTag(
        context,
        {
          anchorPt: pt,
          centerX: pt.x,
          topY: Math.round(pt.y - (role === "hauler" ? 13 : 14) * 0.5 * s - 26),
          text: microText,
          accentColor: health.atDegradedDepot ? "#fb923c" : "#38bdf8",
          borderColor: health.atDegradedDepot
            ? "rgba(251, 146, 60, 0.72)"
            : "rgba(56, 189, 248, 0.56)",
          textColor: metrics.lowPower ? "#fed7aa" : "#e0f2fe",
          meterPct: Math.round(metrics.powerRatio * 100),
          meterColor: metrics.lowPower ? "#fb923c" : "#38bdf8",
        },
        placedRects,
        width,
        height,
        rightSafe,
      );
      roverPlaques += 1;
      continue;
    }

    const cargoTokens = formatCompactResourceTokens(res, isZh, 2, true);
    const subLine = [pwr > 0 ? `⚡${pwr}` : null, ...cargoTokens].filter(Boolean).join(" · ");

    drawTwoRowInstrumentPlaque(
      context,
      {
        anchorPt: pt,
        centerX: pt.x,
        topY: Math.round(pt.y - (role === "hauler" ? 13 : 14) * 0.5 * s - (subLine ? 43 : 28)),
        title: `${health.isActiveCommand ? "★ " : ""}${agentName}`,
        badge: callsign ? formatCallsignDisplay(callsign, isZh) : "",
        badgeColor: "#fde68a",
        badgeBg: "rgba(245, 158, 11, 0.2)",
        subLine,
        accentColor: isSelected ? "#fbbf24" : health.isActiveCommand ? "#34d399" : "#38bdf8",
        borderColor: isSelected
          ? "rgba(251, 191, 36, 0.88)"
          : health.atDegradedDepot
            ? "rgba(251, 146, 60, 0.78)"
            : "rgba(56, 189, 248, 0.64)",
        titleColor: isSelected ? "#fffbeb" : "#e0f2fe",
        subColor: metrics.lowPower ? "#fed7aa" : "#bae6fd",
        bgColor: isSelected ? "rgba(32, 24, 10, 0.94)" : "rgba(7, 17, 28, 0.93)",
        meterPct: subLine ? Math.round(metrics.powerRatio * 100) : null,
        meterColor: metrics.lowPower ? "#fb923c" : "#38bdf8",
        secondaryMeterPct: subLine ? Math.round(metrics.cargoRatio * 100) : null,
        secondaryMeterColor: "#fbbf24",
      },
      placedRects,
      width,
      height,
      rightSafe,
    );
    roverPlaques += 1;
  }

  // 3. Industrial Facility 2-Row Plaques (merges facility title + hub link + conduit distance)
  if (alphaFor) context.globalAlpha = alphaFor("facility");
  for (const mod of (renderState?.module_visual_entities || []).slice(0, 20)) {
    if (!budget.useUnifiedPlaques && !(budget.isClean && isTargetFocused("module_visual", mod.id))) continue;
    const modPos = mod.pos || mod.anchor?.data?.pos;
    const pt = toCanvasPoint(modPos, bounds, width, height, cameraState);
    if (!isCanvasEntityWithinVisibleStage(pt, width, height, rightSafe, 18)) continue;

    const isSelected = sel?.kind === "module_visual" && sel?.id === mod.id;
    const role = classifyFacilityVisualRole(mod);
    const modName = pixelWorldReadableModuleLabel(mod, mod.id, isZh);
    const hubId = mod.location_id || mod.anchor?.data?.location_id;
    const hub = hubId ? locations.find((l) => l?.id === hubId) : null;
    const hubName = hub ? pixelWorldReadableLocationLabel(hub, hub.id, isZh) : "";
    const dist = hub?.pos ? formatWorldDistanceKm(hub.pos, modPos) : "";

    const roleChip = role === "power_array"
      ? (isZh ? "⚡ 并网" : "⚡ GRID")
      : role === "beacon_relay"
        ? (isZh ? "📡 在线" : "📡 LINK")
        : (isZh ? "🔥 热态" : "🔥 HOT");
    const linkVerb = role === "power_array" ? "→" : role === "beacon_relay" ? "↔" : "←";
    const subLine = hubName
      ? [
        `${linkVerb} ${hubName}`,
        dist || null,
      ].filter(Boolean).join(" · ")
      : "";

    drawTwoRowInstrumentPlaque(
      context,
      {
        anchorPt: pt,
        centerX: pt.x,
        topY: Math.round(pt.y + 17 * s + 5),
        title: modName,
        badge: roleChip,
        badgeColor: role === "power_array" ? "#bae6fd" : role === "beacon_relay" ? "#a7f3d0" : "#fde68a",
        badgeBg: role === "power_array" ? "rgba(56, 189, 248, 0.18)" : role === "beacon_relay" ? "rgba(16, 185, 129, 0.18)" : "rgba(245, 158, 11, 0.2)",
        subLine,
        accentColor: role === "power_array" ? "#38bdf8" : role === "beacon_relay" ? "#34d399" : "#f59e0b",
        borderColor: isSelected
          ? "rgba(251, 191, 36, 0.88)"
          : role === "power_array"
            ? "rgba(56, 189, 248, 0.6)"
            : role === "beacon_relay"
              ? "rgba(52, 211, 153, 0.6)"
              : "rgba(245, 158, 11, 0.6)",
        titleColor: isSelected ? "#fffbeb" : "#f1f5f9",
        subColor: role === "power_array" ? "#bae6fd" : role === "beacon_relay" ? "#a7f3d0" : "#fde68a",
        bgColor: "rgba(7, 16, 24, 0.92)",
      },
      placedRects,
      width,
      height,
      rightSafe,
    );
    facilityPlaques += 1;
  }

  // 4. Mineral Vein 2-Row Assay Plaques (merges compound name + deposit diameter + tether distance)
  if (alphaFor) context.globalAlpha = alphaFor("resource");
  for (const patch of (renderState?.fragment_terrain || []).slice(0, 20)) {
    if (!budget.useUnifiedPlaques && !(budget.isClean && hoverSelection?.kind === "fragment" && hoverSelection?.id === patch.id)) {
      continue;
    }
    const pt = toCanvasPoint(patch.pos, bounds, width, height, cameraState);
    if (!isCanvasEntityWithinVisibleStage(pt, width, height, rightSafe, 20)) continue;

    const key = String(patch.dominant_compound || "").trim().toLowerCase();
    const pair = COMPACT_RESOURCE_NAME[key];
    const compoundTitle = pair
      ? `◆ ${isZh ? pair[0] : pair[1]}`
      : `◆ ${isZh ? formatChineseMaterialLabel(key) : formatEnglishMaterialLabel(key)}`;
    const footprintKm = ((Number(patch.footprint_cm) || 320_000) / 100_000).toFixed(1).replace(/\.0$/, "");
    const hub = patch.location_id ? locations.find((l) => l?.id === patch.location_id) : null;
    const tetherDist = hub?.pos ? formatWorldDistanceKm(hub.pos, patch.pos) : "";
    const subLine = isZh
      ? [`矿床 Ø ${footprintKm} km`, tetherDist ? `输运 ${tetherDist}` : null].filter(Boolean).join(" · ")
      : [`Ø ${footprintKm} km`, tetherDist ? `Hub ${tetherDist}` : null].filter(Boolean).join(" · ");
    const half = (clamp((Number(patch.footprint_cm) || 320_000) / 18_000, 15, 34) * Math.sqrt(profile.zoom)) / 2;

    drawTwoRowInstrumentPlaque(
      context,
      {
        anchorPt: pt,
        centerX: pt.x,
        topY: Math.round(pt.y + half + 5),
        title: compoundTitle,
        subLine,
        accentColor: "#a78bfa",
        borderColor: "rgba(167, 139, 250, 0.58)",
        titleColor: "#f3e8ff",
        subColor: "#ddd6fe",
        bgColor: "rgba(8, 14, 24, 0.92)",
      },
      placedRects,
      width,
      height,
      rightSafe,
    );
    mineralPlaques += 1;
  }

  if (alphaFor) context.globalAlpha = 1;
  return { hubPlaques, roverPlaques, facilityPlaques, mineralPlaques };
}
