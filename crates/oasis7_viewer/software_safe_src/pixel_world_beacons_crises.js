// Pure Canvas2D rendering, hit-region projection, and localized hover telemetry
// for readable_site_beacons (trade/supply exchange pylons), visible_spatial_crises
// (forecast storm fronts & active crisis sectors), and owner-private rover callsigns.

import { toCanvasPoint } from "./pixel_world_hotspot_projection.js";
import { isCanvasEntityWithinVisibleStage, resolveSemanticZoomProfile, withSpriteZoomTransform } from "./pixel_world_zoom_lod.js";
import { resolveCanvasRightSafeLimit } from "./pixel_world_tactical_units.js";
import { formatEnglishCrisisKindLabel, formatEnglishMaterialLabel } from "./pixel_world_bilingual_labels.js";

const OVERLAY_KEY = "__OASIS7_BEACONS_CRISES_OVERLAY__";
const OVERLAY_STATE = globalThis[OVERLAY_KEY] || (globalThis[OVERLAY_KEY] = {
  siteBeacons: [],
  spatialCrises: [],
  ownerAgentId: "",
  ownerCustomCallsign: "",
});

function clamp(v, lo, hi) {
  return Math.max(lo, Math.min(hi, v));
}

const BEACON_MATERIAL_ZH = {
  alloy_plate: "合金板",
  iron_ingot: "精炼铁锭",
  refined_iron: "精炼铁锭",
  iron_ore: "铁矿石",
  water_ice: "水冰",
  rare_earth_oxide: "稀土矿",
  electricity: "电力",
  hardware_part: "五金构件",
  repair_kit: "维修组件",
  carbon_fuel: "碳燃料",
  sulfide_ore: "硫化物",
};

const CRISIS_KIND_ZH = {
  solar_storm: "太阳风风暴",
  radiation_storm: "辐射风暴",
  dust_squall: "尘暴锋面",
  power_brownout: "电网欠压",
  corridor_blockade: "走廊封锁",
};

const TERMINAL_BEACON_STATES = new Set(["resolved", "expired", "cancelled", "canceled", "closed", "fulfilled"]);
const TERMINAL_CRISIS_STATES = new Set(["resolved", "expired", "cancelled", "canceled", "closed"]);

export function isTerminalSiteBeacon(beacon) {
  if (!beacon || typeof beacon !== "object") return true;
  const st = String(beacon.status || beacon.phase || "").trim().toLowerCase();
  if (st && TERMINAL_BEACON_STATES.has(st)) return true;
  if (beacon.remaining_ttl_ticks !== undefined && beacon.remaining_ttl_ticks !== null && Number(beacon.remaining_ttl_ticks) <= 0) {
    return true;
  }
  const rawQty = beacon.remaining_qty !== undefined && beacon.remaining_qty !== null
    ? beacon.remaining_qty
    : beacon.quantity;
  if (rawQty !== undefined && rawQty !== null && Number(rawQty) <= 0) {
    return true;
  }
  return false;
}

export function isTerminalSpatialCrisis(crisis) {
  if (!crisis || typeof crisis !== "object") return true;
  const st = String(crisis.phase || crisis.status || "").trim().toLowerCase();
  if (st && TERMINAL_CRISIS_STATES.has(st)) return true;
  return false;
}

export function syncGameplayBeaconsCrisesCallsign({
  siteBeacons = null,
  spatialCrises = null,
  ownerAgentId = "",
  ownerCustomCallsign = "",
} = {}) {
  OVERLAY_STATE.siteBeacons = Array.isArray(siteBeacons)
    ? siteBeacons.filter((row) => !isTerminalSiteBeacon(row))
    : [];
  OVERLAY_STATE.spatialCrises = Array.isArray(spatialCrises)
    ? spatialCrises.filter((row) => !isTerminalSpatialCrisis(row))
    : [];
  OVERLAY_STATE.ownerAgentId = String(ownerAgentId || "").trim();
  OVERLAY_STATE.ownerCustomCallsign = String(ownerCustomCallsign || "").trim();
}

export function resolveOwnerRoverCallsign(agentId) {
  const id = String(agentId || "").trim();
  if (!id || !OVERLAY_STATE.ownerAgentId || id !== OVERLAY_STATE.ownerAgentId) {
    return "";
  }
  return OVERLAY_STATE.ownerCustomCallsign;
}

export function resolveEffectiveSiteBeacons(renderState) {
  const direct = Array.isArray(renderState?.site_beacons)
    ? renderState.site_beacons
    : (Array.isArray(renderState?.siteBeacons) ? renderState.siteBeacons : []);
  const merged = [];
  const seen = new Set();
  for (const row of [...direct, ...OVERLAY_STATE.siteBeacons]) {
    if (!row || typeof row !== "object") continue;
    const id = String(row.id || row.beacon_id || "").trim();
    if (!id || seen.has(id)) continue;
    seen.add(id);
    if (isTerminalSiteBeacon(row)) continue;
    merged.push({ ...row, id, pos: row.pos || row.position || null });
  }
  return merged;
}

export function resolveEffectiveSpatialCrises(renderState) {
  const direct = Array.isArray(renderState?.spatial_crises)
    ? renderState.spatial_crises
    : (Array.isArray(renderState?.spatialCrises) ? renderState.spatialCrises : []);
  const merged = [];
  const seen = new Set();
  for (const row of [...direct, ...OVERLAY_STATE.spatialCrises]) {
    if (!row || typeof row !== "object") continue;
    const id = String(row.id || row.crisis_id || "").trim();
    if (!id || seen.has(id)) continue;
    seen.add(id);
    if (isTerminalSpatialCrisis(row)) continue;
    merged.push({ ...row, id, pos: row.pos || row.position || null });
  }
  return merged;
}

export function formatBeaconMaterialLabel(materialKind, isZh) {
  const raw = String(materialKind || "").trim();
  if (!raw) return isZh ? "物资" : "Material";
  const key = raw.toLowerCase();
  if (isZh) return BEACON_MATERIAL_ZH[key] || raw.replace(/_/g, " ");
  return formatEnglishMaterialLabel(raw);
}

export function describeSiteBeaconSummary(beacon, isZh) {
  const sideRaw = String(beacon?.side || "buy").toLowerCase();
  const isBuy = sideRaw === "buy" || sideRaw === "bid";
  const sideWord = isBuy ? (isZh ? "求购" : "BID") : (isZh ? "挂售" : "ASK");
  const mat = formatBeaconMaterialLabel(beacon?.material_kind || beacon?.label, isZh);
  const qty = Number(beacon?.remaining_qty);
  const qtyPart = Number.isFinite(qty) && qty > 0 ? ` ×${qty}` : "";
  const unitPrice = Number(beacon?.unit_price_electricity_or_oc);
  const currency = String(beacon?.settlement_currency || "electricity").toLowerCase().includes("oc") ? "OC" : "⚡";
  const pricePart = Number.isFinite(unitPrice) && unitPrice > 0
    ? (isZh ? `单价 ${unitPrice}${currency}` : `${unitPrice}${currency}/u`)
    : "";
  const ttl = Number(beacon?.remaining_ttl_ticks);
  const ttlPart = Number.isFinite(ttl) && ttl > 0 ? (isZh ? `余 ${ttl}T` : `TTL ${ttl}T`) : "";
  const colocPart = beacon?.co_located_fulfillable ? (isZh ? "同址可交割" : "Co-located") : "";
  return {
    isBuy,
    chip: `◈ ${sideWord} ${mat}${qtyPart}`,
    detail: [pricePart, ttlPart, colocPart].filter(Boolean).join(" · "),
    tone: isBuy ? "good" : "warn",
  };
}

export function describeSpatialCrisisSummary(crisis, isZh) {
  const phaseRaw = String(crisis?.phase || crisis?.status || "").toLowerCase();
  const lead = Number(crisis?.remaining_lead_ticks);
  const isForecast = (Number.isFinite(lead) && lead > 0) || phaseRaw === "forecast" || phaseRaw === "lead";
  const rawKind = String(crisis?.kind || "solar_storm").toLowerCase();
  const readableName = (crisis?.label && crisis.label !== crisis?.kind)
    ? String(crisis.label)
    : (isZh ? (CRISIS_KIND_ZH[rawKind] || rawKind.replace(/_/g, " ")) : formatEnglishCrisisKindLabel(rawKind));
  const sev = Number(crisis?.severity);
  const sevPart = Number.isFinite(sev) && sev > 0 ? (isZh ? `严重度 ${sev}` : `Sev ${sev}`) : "";
  const dur = Number(crisis?.expected_active_duration_ticks);
  const durPart = Number.isFinite(dur) && dur > 0 ? (isZh ? `预计持续 ${dur}T` : `Dur ${dur}T`) : "";
  if (isForecast) {
    const tLabel = Number.isFinite(lead) && lead > 0 ? `T-${lead}` : (isZh ? "逼近" : "Soon");
    return {
      isForecast: true,
      name: readableName,
      chip: isZh ? `⏱ 预警 ${tLabel}` : `⏱ Forecast ${tLabel}`,
      detail: [sevPart, durPart].filter(Boolean).join(" · "),
      tone: "warn",
    };
  }
  return {
    isForecast: false,
    name: readableName,
    chip: isZh ? "⚡ 危机生效" : "⚡ Crisis Active",
    detail: [sevPart, durPart].filter(Boolean).join(" · "),
    tone: "danger",
  };
}

export function drawSpatialCrisisOverlays(
  context,
  renderState,
  width,
  height,
  cameraState,
  hoverSelection,
  isZh,
  animationMs,
  drawPillLabelFn,
  drawCornerBracketsFn,
) {
  const bounds = renderState?.world_bounds;
  if (!bounds) return;
  const crises = resolveEffectiveSpatialCrises(renderState).slice(0, 16);
  if (!crises.length) return;
  const rightSafe = resolveCanvasRightSafeLimit(width);

  for (const [idx, crisis] of crises.entries()) {
    const pt = toCanvasPoint(crisis.pos, bounds, width, height, cameraState);
    if (!pt) continue;
    const isSel = renderState?.selection?.kind === "spatial_crisis" && renderState?.selection?.id === crisis.id;
    const isHov = hoverSelection?.kind === "spatial_crisis" && hoverSelection?.id === crisis.id;
    const meta = describeSpatialCrisisSummary(crisis, isZh);
    const zoomProfile = resolveSemanticZoomProfile(cameraState);
    const s = zoomProfile.spriteScale;
    const pulse = 1 + 0.045 * Math.sin((animationMs / 430) + idx);
    const r = zoomProfile.isMacro
      ? (isSel || isHov ? 22 : 18) * pulse
      : (isSel || isHov ? 36 : 32) * pulse * s;

    if (typeof context.save === "function") context.save();
    if (typeof context.createRadialGradient === "function" && typeof context.arc === "function") {
      const grad = context.createRadialGradient(pt.x, pt.y, 4, pt.x, pt.y, r);
      grad.addColorStop(0, meta.isForecast ? "rgba(245, 158, 11, 0.24)" : "rgba(239, 68, 68, 0.28)");
      grad.addColorStop(0.72, meta.isForecast ? "rgba(234, 88, 12, 0.1)" : "rgba(185, 28, 28, 0.12)");
      grad.addColorStop(1, "rgba(15, 23, 42, 0)");
      context.fillStyle = grad;
      context.beginPath();
      context.arc(pt.x, pt.y, r, 0, Math.PI * 2);
      context.fill();
    }

    if (typeof context.arc === "function") {
      if (typeof context.setLineDash === "function") context.setLineDash(meta.isForecast ? [6, 4] : [4, 3]);
      context.beginPath();
      context.arc(pt.x, pt.y, r, 0, Math.PI * 2);
      context.strokeStyle = meta.isForecast ? "rgba(251, 191, 36, 0.78)" : "rgba(248, 113, 113, 0.85)";
      context.lineWidth = isSel || isHov ? 2 : 1.5;
      context.stroke();

      // Incoming front wave arcs
      if (typeof context.setLineDash === "function") context.setLineDash([]);
      const waveRot = ((animationMs / 1500) + idx * 0.25) % 1;
      for (let w = 0; w < 2; w += 1) {
        const wr = r * (0.45 + w * 0.25);
        const a0 = -Math.PI * 0.75 + waveRot * 0.4;
        context.beginPath();
        context.arc(pt.x, pt.y, wr, a0, a0 + 1.15);
        context.strokeStyle = meta.isForecast ? "rgba(253, 224, 71, 0.62)" : "rgba(252, 165, 165, 0.68)";
        context.lineWidth = 1.35;
        context.stroke();
      }
    }

    // Center crisis diamond core
    context.fillStyle = meta.isForecast ? "#f59e0b" : "#ef4444";
    context.fillRect(pt.x - 4.5, pt.y - 4.5, 9, 9);
    context.strokeStyle = "#fffbeb";
    context.lineWidth = 1.2;
    context.strokeRect(pt.x - 4.5, pt.y - 4.5, 9, 9);
    if (typeof context.restore === "function") context.restore();

    if ((isSel || isHov) && typeof drawCornerBracketsFn === "function") {
      drawCornerBracketsFn(context, pt.x, pt.y, 16, 4.5, isSel ? "#fde047" : "#7dd3fc", 2);
    }
    if (isCanvasEntityWithinVisibleStage(pt, width, height, rightSafe) && typeof drawPillLabelFn === "function") {
      const lead = Number(crisis?.remaining_lead_ticks);
      const macroCrisisChip = meta.isForecast
        ? (Number.isFinite(lead) && lead > 0
          ? (isZh ? `⏱ 预警 T-${lead}` : `⏱ Forecast T-${lead}`)
          : (isZh ? "⏱ 灾害预警" : "⏱ Forecast"))
        : meta.chip;
      const pillText = zoomProfile.isMacro && !isSel && !isHov
        ? macroCrisisChip
        : `${meta.chip} · ${meta.name}`;
      const halfW = Math.ceil(pillText.length * (isZh ? 5.6 : 4.1) + 12);
      const safeX = clamp(pt.x, halfW + 8, Math.max(halfW + 8, rightSafe - halfW - 4));
      drawPillLabelFn(context, pillText, safeX, pt.y + 16, {
        borderColor: meta.isForecast ? "rgba(251, 191, 36, 0.88)" : "rgba(248, 113, 113, 0.9)",
        textColor: meta.isForecast ? "#fef3c7" : "#fee2e2",
        bgColor: meta.isForecast ? "rgba(42, 24, 8, 0.93)" : "rgba(45, 12, 16, 0.93)",
      });
    }
  }
}

export function drawSiteExchangeBeacons(
  context,
  renderState,
  width,
  height,
  cameraState,
  hoverSelection,
  isZh,
  animationMs,
  drawPillLabelFn,
  drawCornerBracketsFn,
) {
  const bounds = renderState?.world_bounds;
  if (!bounds) return;
  const beacons = resolveEffectiveSiteBeacons(renderState).slice(0, 20);
  if (!beacons.length) return;
  const locations = renderState?.locations || [];
  const rightSafe = resolveCanvasRightSafeLimit(width);

  for (const [idx, bcn] of beacons.entries()) {
    const pt = toCanvasPoint(bcn.pos, bounds, width, height, cameraState);
    if (!pt) continue;
    const isSel = renderState?.selection?.kind === "site_beacon" && renderState?.selection?.id === bcn.id;
    const isHov = hoverSelection?.kind === "site_beacon" && hoverSelection?.id === bcn.id;
    const summary = describeSiteBeaconSummary(bcn, isZh);

    // Dotted trade tether to host micro-depot hub
    const hostId = bcn.location_id || bcn.site_id;
    const hostLoc = hostId ? locations.find((l) => l.id === hostId) : null;
    const hostPt = hostLoc?.pos ? toCanvasPoint(hostLoc.pos, bounds, width, height, cameraState) : null;
    if (hostPt && Math.hypot(hostPt.x - pt.x, hostPt.y - pt.y) >= 18) {
      if (typeof context.save === "function") context.save();
      if (typeof context.setLineDash === "function") context.setLineDash([3, 3]);
      context.beginPath();
      context.moveTo(hostPt.x, hostPt.y);
      context.lineTo(pt.x, pt.y);
      context.strokeStyle = summary.isBuy ? "rgba(52, 211, 153, 0.58)" : "rgba(251, 191, 36, 0.58)";
      context.lineWidth = isSel || isHov ? 1.7 : 1.2;
      context.stroke();
      if (typeof context.restore === "function") context.restore();
    }

    const zoomProfile = resolveSemanticZoomProfile(cameraState);
    const s = zoomProfile.spriteScale;
    withSpriteZoomTransform(context, pt, s, () => {
      const bob = Math.sin((animationMs / 380) + idx) * 1.4;
      context.fillStyle = "rgba(4, 12, 20, 0.86)";
      context.fillRect(pt.x - 10, pt.y - 8, 20, 16);
      context.strokeStyle = isSel ? "#fde047" : isHov ? "#38bdf8" : (summary.isBuy ? "#34d399" : "#f59e0b");
      context.lineWidth = isSel || isHov ? 2 : 1.45;
      context.strokeRect(pt.x - 10, pt.y - 8, 20, 16);
      context.fillStyle = summary.isBuy ? "#10b981" : "#d97706";
      context.fillRect(pt.x - 5, pt.y - 5 + bob * 0.4, 10, 10);
      context.fillStyle = summary.isBuy ? "#a7f3d0" : "#fef08a";
      context.fillRect(pt.x - 2.2, pt.y - 2.2 + bob * 0.4, 4.4, 4.4);
      context.fillRect(pt.x - 1, pt.y - 13 + bob, 2, 4);
    });

    if ((isSel || isHov) && typeof drawCornerBracketsFn === "function") {
      drawCornerBracketsFn(context, pt.x, pt.y, 15, 4.5, isSel ? "#fde047" : "#7dd3fc", 2);
    }
    if ((isSel || isHov || zoomProfile.showSecondaryBeaconPills) && isCanvasEntityWithinVisibleStage(pt, width, height, rightSafe) && typeof drawPillLabelFn === "function") {
      const halfW = Math.ceil(summary.chip.length * (isZh ? 5.6 : 4.1) + 12);
      const safeX = clamp(pt.x, halfW + 8, Math.max(halfW + 8, rightSafe - halfW - 4));
      drawPillLabelFn(context, summary.chip, safeX, Math.round(pt.y + 12 * s), {
        borderColor: summary.isBuy ? "rgba(52, 211, 153, 0.86)" : "rgba(251, 191, 36, 0.86)",
        textColor: summary.isBuy ? "#d1fae5" : "#fef3c7",
        bgColor: summary.isBuy ? "rgba(6, 32, 26, 0.93)" : "rgba(38, 24, 8, 0.93)",
      });
    }
  }
}

export function collectBeaconAndCrisisHitRegions(renderState, width, height, cameraState) {
  const bounds = renderState?.world_bounds;
  if (!bounds) return [];
  const regions = [];
  for (const crisis of resolveEffectiveSpatialCrises(renderState).slice(0, 16)) {
    const pt = toCanvasPoint(crisis.pos, bounds, width, height, cameraState);
    if (!pt) continue;
    regions.push({
      kind: "spatial_crisis",
      id: crisis.id,
      left: pt.x - 16,
      top: pt.y - 16,
      right: pt.x + 16,
      bottom: pt.y + 28,
    });
  }
  for (const bcn of resolveEffectiveSiteBeacons(renderState).slice(0, 20)) {
    const pt = toCanvasPoint(bcn.pos, bounds, width, height, cameraState);
    if (!pt) continue;
    regions.push({
      kind: "site_beacon",
      id: bcn.id,
      left: pt.x - 15,
      top: pt.y - 15,
      right: pt.x + 15,
      bottom: pt.y + 26,
    });
  }
  return regions;
}

export function resolveBeaconOrCrisisWorldPos(hit, renderState) {
  if (!hit?.kind || !hit?.id) return null;
  if (hit.kind === "site_beacon") {
    return resolveEffectiveSiteBeacons(renderState).find((b) => b.id === hit.id)?.pos || null;
  }
  if (hit.kind === "spatial_crisis") {
    return resolveEffectiveSpatialCrises(renderState).find((c) => c.id === hit.id)?.pos || null;
  }
  return null;
}
