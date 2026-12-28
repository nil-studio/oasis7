// Pure Canvas2D post-zoom Information Density Governor & Aerospace Glassmorphic
// 2-Row Diegetic Avionics Plaques:
// - Consolidates fragmented 3-pill Close-Up/Blueprint stacks into obsidian-glass
//   2-row avionics plaques with top specular rim, 45-deg CAD orthogonal elbow
//   leaders, and 10-cell segmented LED instrument progress bars.
// - Supports Industrial Mid-Zoom Focal Spotlight (118%-154% zoom: Selected/Hovered
//   targets & Active Command Rover promote smoothly to 2-row plaques first) and
//   Metropolis Progressive Squadron Unpacking (155%-289% zoom: Lead 2-Row Plaque +
//   1-Line Compact Wingman Micro-Tags -> >=290% full 2-row expansion).

import {
  formatCallsignDisplay,
  formatChineseMaterialLabel,
  formatEnglishMaterialLabel,
  resolveDeconflictedPillSlot,
  truncateCanvasPillText,
} from "./pixel_world_bilingual_labels.js";
import { classifyFacilityVisualRole } from "./pixel_world_facility_hazards.js";
import { toCanvasPoint } from "./pixel_world_hotspot_projection.js";
import { pixelWorldSelectionMatches, pixelWorldReadableAgentLabel,
  pixelWorldReadableLocationLabel,
  pixelWorldReadableModuleLabel, } from "./pixel_world_identity.js";
import { computeRoverTelemetryMetrics } from "./pixel_world_industrial_telemetry.js";
import { resolveOwnerRoverCallsign } from "./pixel_world_beacons_crises.js";
import { resolveLocationSubsurfaceState } from "./pixel_world_subsurface_strata.js";
import {
  classifyAgentChassisRole,
  resolveAgentOperationalHealth,
  resolveCanvasRightSafeLimit,
  resolveLocationDepotRecord,
} from "./pixel_world_tactical_units.js";
import { resolveHubDurabilityPct } from "./pixel_world_blueprint_holodeck.js";
import {
  drawCadOrthogonalLeaderLine,
  drawGlassmorphicPlaqueSurface,
  drawSegmentedAvionicsMeterBar,
} from "./pixel_world_visual_craft.js";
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

function drawTwoRowInstrumentPlaque(
  context,
  {
    anchorPt,
    centerX,
    topY,
    title,
    badge = "",
    badgeColor = "#a7f3d0",
    badgeBg = "rgba(16, 185, 129, 0.18)",
    subLine = "",
    accentColor = "#34d399",
    borderColor = "rgba(110, 231, 183, 0.58)",
    titleColor = "#ecfdf5",
    subColor = "#bae6fd",
    bgColor = "rgba(6, 15, 23, 0.94)",
    topTint = "rgba(16, 36, 52, 0.95)",
    bottomTint = "rgba(5, 12, 20, 0.96)",
    isFocused = false,
    meterPct = null,
    meterColor = "#34d399",
    secondaryMeterPct = null,
    secondaryMeterColor = "#fbbf24",
    subMaxChars = 48,
  },
  placedRects,
  width,
  height,
  rightSafe,
) {
  if (!title || typeof context.fillText !== "function") return null;

  const cleanTitle = truncateCanvasPillText(title, 34);
  const cleanBadge = badge ? truncateCanvasPillText(badge, 18) : "";
  const cleanSub = subLine ? truncateCanvasPillText(subLine, subMaxChars) : "";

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
  const boxW = Math.ceil(Math.max(row1W, subW) + 21);
  const hasRow2 = Boolean(cleanSub);
  const hasMeter = meterPct !== null && Number.isFinite(meterPct);
  const boxH = hasRow2 ? (hasMeter ? 37 : 33) : 21;

  const safeCenterX = clamp(
    centerX,
    Math.ceil(boxW / 2) + 8,
    Math.max(Math.ceil(boxW / 2) + 8, rightSafe - Math.ceil(boxW / 2) - 4),
  );
  const slot = Array.isArray(placedRects)
    ? resolveDeconflictedPillSlot(safeCenterX, topY, boxW, boxH, placedRects, width, height, rightSafe)
    : { centerX: safeCenterX, left: Math.round(safeCenterX - boxW / 2), top: Math.round(topY) };

  // 45-degree CAD orthogonal elbow leader with glowing terminal pips
  drawCadOrthogonalLeaderLine(
    context,
    anchorPt,
    { centerX: slot.centerX, top: slot.top, height: boxH },
    borderColor,
    accentColor,
  );

  // Obsidian-glass gradient avionics surface + top inner specular rim + corner fiducials
  drawGlassmorphicPlaqueSurface(context, slot.left, slot.top, boxW, boxH, {
    bgColor,
    topTint,
    bottomTint,
    borderColor,
    accentColor,
    cut: 4.5,
    isFocused,
  });

  const contentLeft = slot.left + 10;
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
    if (typeof context.strokeRect === "function") {
      context.strokeStyle = "rgba(255, 255, 255, 0.14)";
      context.lineWidth = 0.8;
      context.strokeRect(bx + 0.5, by + 0.5, badgeW - 1, 12);
    }
    context.font = "600 9.5px 'JetBrains Mono', 'Noto Sans SC', system-ui, sans-serif";
    context.fillStyle = badgeColor;
    context.textAlign = "center";
    context.fillText(cleanBadge, bx + badgeW / 2, row1Y + 0.3);
  }

  if (hasRow2) {
    context.fillStyle = "rgba(148, 163, 184, 0.16)";
    context.fillRect(contentLeft, slot.top + 18, boxW - 16, 0.8);

    context.font = "600 10px 'JetBrains Mono', 'Noto Sans SC', system-ui, sans-serif";
    context.fillStyle = subColor;
    context.textAlign = "left";
    context.textBaseline = "middle";
    context.fillText(cleanSub, contentLeft, slot.top + 25.5);
  }

  // 10-cell segmented LED avionics meter bar (or 6+5 split power/cargo cells)
  if (hasMeter) {
    drawSegmentedAvionicsMeterBar(
      context,
      contentLeft,
      slot.top + boxH - 4.5,
      boxW - 16,
      meterPct,
      meterColor,
      secondaryMeterPct,
      secondaryMeterColor,
    );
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
    borderColor = "rgba(56, 189, 248, 0.58)",
    textColor = "#e0f2fe",
    bgColor = "rgba(6, 16, 26, 0.92)",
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
  const boxW = Math.ceil(textW + 18);
  const boxH = 20.5;

  const safeCenterX = clamp(
    centerX,
    Math.ceil(boxW / 2) + 8,
    Math.max(Math.ceil(boxW / 2) + 8, rightSafe - Math.ceil(boxW / 2) - 4),
  );
  const slot = Array.isArray(placedRects)
    ? resolveDeconflictedPillSlot(safeCenterX, topY, boxW, boxH, placedRects, width, height, rightSafe)
    : { centerX: safeCenterX, left: Math.round(safeCenterX - boxW / 2), top: Math.round(topY) };

  drawCadOrthogonalLeaderLine(
    context,
    anchorPt,
    { centerX: slot.centerX, top: slot.top, height: boxH },
    borderColor,
    accentColor,
  );

  drawGlassmorphicPlaqueSurface(context, slot.left, slot.top, boxW, boxH, {
    bgColor,
    topTint: "rgba(13, 30, 46, 0.93)",
    bottomTint: "rgba(5, 13, 22, 0.95)",
    borderColor,
    accentColor,
    cut: 3.5,
    isFocused: false,
  });

  context.font = "600 10.2px 'JetBrains Mono', 'Noto Sans SC', system-ui, sans-serif";
  context.fillStyle = textColor;
  context.textAlign = "left";
  context.textBaseline = "middle";
  context.fillText(cleanText, slot.left + 8.5, slot.top + (meterPct !== null ? 9.2 : 10.3));

  if (meterPct !== null && Number.isFinite(meterPct)) {
    drawSegmentedAvionicsMeterBar(
      context,
      slot.left + 8.5,
      slot.top + boxH - 3.6,
      boxW - 14,
      meterPct,
      meterColor,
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
  const focalPredicate = typeof options.isFocalSpotlight === "function" ? options.isFocalSpotlight : null;
  const s = profile.spriteScale;
  const rightSafe = resolveCanvasRightSafeLimit(width);
  const locations = renderState?.locations || [];
  const sel = renderState?.selection;

  const isTargetFocused = (kind, id) => pixelWorldSelectionMatches(sel, kind, id)
    || pixelWorldSelectionMatches(hoverSelection, kind, id);

  const shouldDrawTwoRow = (kind, id) => Boolean(
    budget.useUnifiedPlaques
    || (budget.isClean && isTargetFocused(kind, id))
    || (focalPredicate && focalPredicate(kind, id)),
  );

  let hubPlaques = 0;
  let roverPlaques = 0;
  let facilityPlaques = 0;
  let mineralPlaques = 0;

  // 1. Hub Station 2-Row Avionics Plaques
  if (alphaFor) context.globalAlpha = alphaFor("location");
  for (const loc of locations) {
    if (!shouldDrawTwoRow("location", loc.id)) continue;
    const pt = toCanvasPoint(loc.pos, bounds, width, height, cameraState);
    if (!isCanvasEntityWithinVisibleStage(pt, width, height, rightSafe, 18)) continue;

    const isSelected = sel?.kind === "location" && sel?.id === loc.id;
    const depot = resolveLocationDepotRecord(loc, renderState);
    const degraded = Boolean(depot?.degraded);
    const sub = resolveLocationSubsurfaceState(loc, renderState);
    const locName = pixelWorldReadableLocationLabel(loc, loc.id, isZh);

    let badge = "";
    let badgeColor = "#a7f3d0";
    let badgeBg = "rgba(16, 185, 129, 0.18)";
    if (sub.mode === "revealed") {
      const isSalvage = sub.tier === "ancient_salvage_cache";
      badge = isSalvage ? (isZh ? "⬡ 打捞箱" : "⬡ Cache") : (isZh ? "⬡ 富矿袋" : "⬡ Geode");
      badgeColor = isSalvage ? "#fde68a" : "#e9d5ff";
      badgeBg = isSalvage ? "rgba(245, 158, 11, 0.22)" : "rgba(168, 85, 247, 0.24)";
    } else if (sub.mode === "masked") {
      badge = isZh ? "◎ 待勘探" : "◎ Strata";
      badgeColor = "#bae6fd";
      badgeBg = "rgba(56, 189, 248, 0.2)";
    } else if (depot && depot.pct !== null) {
      badge = `${degraded ? "⚠ " : ""}${depot.pct}%`;
      badgeColor = degraded ? "#fed7aa" : "#a7f3d0";
      badgeBg = degraded ? "rgba(249, 115, 22, 0.24)" : "rgba(16, 185, 129, 0.2)";
    }

    const isUltraBlueprint = profile.zoom >= 2.85 && !budget.isClean;
    const resTokens = formatCompactResourceTokens(loc.resources, isZh, isUltraBlueprint ? 4 : 3, false);
    const depotToken = depot && Number.isFinite(depot.rem) && Number.isFinite(depot.lim)
      ? (isZh
        ? `吞吐 ${depot.rem}/${depot.lim}${depot.unpaid ? "·欠费" : ""}`
        : `${depot.rem}/${depot.lim} u${depot.unpaid ? "·unpaid" : ""}`)
      : null;
    const durPct = isUltraBlueprint ? resolveHubDurabilityPct(loc) : null;
    const durToken = durPct !== null ? (isZh ? `耐久 ${durPct}%` : `Dur ${durPct}%`) : null;
    const subLine = [...resTokens, depotToken, durToken].filter(Boolean).join(" · ");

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
        subMaxChars: isUltraBlueprint ? 64 : 48,
        accentColor: isSelected ? "#fbbf24" : degraded ? "#fb923c" : "#34d399",
        borderColor: isSelected
          ? "rgba(251, 191, 36, 0.88)"
          : degraded
            ? "rgba(251, 146, 60, 0.8)"
            : "rgba(110, 231, 183, 0.6)",
        titleColor: isSelected ? "#fef3c7" : degraded ? "#ffedd5" : "#ecfdf5",
        subColor: degraded ? "#fed7aa" : "#bae6fd",
        bgColor: isSelected ? "rgba(30, 22, 10, 0.94)" : "rgba(6, 16, 24, 0.94)",
        topTint: isSelected
          ? "rgba(48, 34, 13, 0.95)"
          : degraded
            ? "rgba(44, 21, 11, 0.95)"
            : "rgba(12, 34, 44, 0.95)",
        bottomTint: isSelected ? "rgba(18, 13, 6, 0.96)" : "rgba(5, 13, 20, 0.96)",
        isFocused: isSelected,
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

  // 2. Rover Cockpit 2-Row Avionics Plaques (or Compact 1-Line Wingman Micro-Tags)
  if (alphaFor) context.globalAlpha = alphaFor("agent");
  for (const agent of renderState?.agents || []) {
    if (!shouldDrawTwoRow("agent", agent.id)) continue;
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
            ? "rgba(251, 146, 60, 0.74)"
            : "rgba(56, 189, 248, 0.58)",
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
        topY: Math.round(pt.y - (role === "hauler" ? 13 : 14) * 0.5 * s - (subLine ? 44 : 28)),
        title: `${health.isActiveCommand ? "★ " : ""}${agentName}`,
        badge: callsign ? formatCallsignDisplay(callsign, isZh) : "",
        badgeColor: "#fde68a",
        badgeBg: "rgba(245, 158, 11, 0.22)",
        subLine,
        accentColor: isSelected ? "#fbbf24" : health.isActiveCommand ? "#34d399" : "#38bdf8",
        borderColor: isSelected
          ? "rgba(251, 191, 36, 0.9)"
          : health.atDegradedDepot
            ? "rgba(251, 146, 60, 0.8)"
            : "rgba(56, 189, 248, 0.68)",
        titleColor: isSelected ? "#fffbeb" : "#e0f2fe",
        subColor: metrics.lowPower ? "#fed7aa" : "#bae6fd",
        bgColor: isSelected ? "rgba(32, 24, 10, 0.94)" : "rgba(7, 17, 28, 0.94)",
        topTint: isSelected ? "rgba(48, 35, 14, 0.95)" : "rgba(14, 34, 54, 0.95)",
        bottomTint: isSelected ? "rgba(19, 14, 6, 0.96)" : "rgba(5, 13, 22, 0.96)",
        isFocused: isSelected || health.isActiveCommand,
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

  // 3. Industrial Facility 2-Row Avionics Plaques
  if (alphaFor) context.globalAlpha = alphaFor("facility");
  for (const mod of (renderState?.module_visual_entities || []).slice(0, 20)) {
    if (!shouldDrawTwoRow("module_visual", mod.id)) continue;
    const modPos = mod.pos || mod.anchor?.data?.pos;
    const pt = toCanvasPoint(modPos, bounds, width, height, cameraState);
    if (!isCanvasEntityWithinVisibleStage(pt, width, height, rightSafe, 18)) continue;

    const isSelected = pixelWorldSelectionMatches(sel, "module_visual", mod.id);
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
        badgeBg: role === "power_array" ? "rgba(56, 189, 248, 0.2)" : role === "beacon_relay" ? "rgba(16, 185, 129, 0.2)" : "rgba(245, 158, 11, 0.22)",
        subLine,
        accentColor: role === "power_array" ? "#38bdf8" : role === "beacon_relay" ? "#34d399" : "#f59e0b",
        borderColor: isSelected
          ? "rgba(251, 191, 36, 0.9)"
          : role === "power_array"
            ? "rgba(56, 189, 248, 0.62)"
            : role === "beacon_relay"
              ? "rgba(52, 211, 153, 0.62)"
              : "rgba(245, 158, 11, 0.64)",
        titleColor: isSelected ? "#fffbeb" : "#f1f5f9",
        subColor: role === "power_array" ? "#bae6fd" : role === "beacon_relay" ? "#a7f3d0" : "#fde68a",
        bgColor: "rgba(7, 16, 24, 0.93)",
        topTint: role === "power_array"
          ? "rgba(12, 33, 52, 0.95)"
          : role === "beacon_relay"
            ? "rgba(10, 34, 34, 0.95)"
            : "rgba(38, 25, 12, 0.95)",
        bottomTint: "rgba(5, 12, 20, 0.96)",
        isFocused: isSelected,
      },
      placedRects,
      width,
      height,
      rightSafe,
    );
    facilityPlaques += 1;
  }

  // 4. Mineral Vein 2-Row Assay Plaques
  if (alphaFor) context.globalAlpha = alphaFor("resource");
  for (const patch of (renderState?.fragment_terrain || []).slice(0, 20)) {
    const isFragHovered = hoverSelection?.kind === "fragment" && hoverSelection?.id === patch.id;
    if (!budget.useUnifiedPlaques && !((budget.isClean || budget.industrialFocalSpotlight) && isFragHovered)) {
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
        borderColor: "rgba(167, 139, 250, 0.62)",
        titleColor: "#f3e8ff",
        subColor: "#ddd6fe",
        bgColor: "rgba(8, 14, 24, 0.93)",
        topTint: "rgba(24, 20, 48, 0.95)",
        bottomTint: "rgba(6, 11, 22, 0.96)",
        isFocused: isFragHovered,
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
