import { drawRoverFieldTelemetry } from "./pixel_world_subsurface_strata.js";
import { drawRoverOnboardMicroTelemetry } from "./pixel_world_industrial_telemetry.js";
import { resolveOwnerRoverCallsign } from "./pixel_world_beacons_crises.js";
import { formatCallsignDisplay } from "./pixel_world_bilingual_labels.js";
import { toCanvasPoint } from "./pixel_world_hotspot_projection.js";
import { isCanvasEntityWithinVisibleStage, resolveSemanticZoomProfile, withSpriteZoomTransform } from "./pixel_world_zoom_lod.js";
import { drawMacroStrategicHubEmblem, drawMacroStrategicRoverVector, drawRoverBlueprintMicroDetail, drawStationBlueprintMicroDetail } from "./pixel_world_zoom_blueprint.js";
import { pixelWorldSelectionMatches, pixelWorldReadableAgentLabel,
  pixelWorldReadableLocationLabel,
  pixelWorldReadableModuleLabel, } from "./pixel_world_identity.js";

function clamp(v, min, max) {
  return Math.min(max, Math.max(min, v));
}

function formatDistanceCm(a, b) {
  if (!a || !b) return "";
  const dx = Number(b.x_cm) - Number(a.x_cm);
  const dy = Number(b.y_cm) - Number(a.y_cm);
  if (!Number.isFinite(dx) || !Number.isFinite(dy)) return "";
  const meters = Math.hypot(dx, dy) / 100;
  if (meters < 1) return "";
  return meters >= 1000
    ? `${(meters / 1000).toFixed(1).replace(/\.0$/, "")} km`
    : `${Math.round(meters)} m`;
}

export function isDepotDegraded(depot) {
  if (!depot) return false;
  if (String(depot.status || "").toLowerCase() === "degraded") return true;
  if ((depot.upkeep_paid ?? depot.upkeepPaid) === false) return true;
  const rem = Number(depot.throughput_remaining_units ?? depot.throughputRemainingUnits);
  const lim = Number(depot.throughput_limit_units_per_epoch ?? depot.throughputLimitUnitsPerEpoch);
  return Number.isFinite(rem) && Number.isFinite(lim) && lim > 0 && (rem / lim) < 0.3;
}

export function resolveLocationDepotRecord(location, renderState) {
  if (!location) return null;
  const depots = renderState?.micro_depot_facilities || [];
  const matched = depots.find((d) => {
    const locId = d.location_id || d.locationId || null;
    if (locId && location.id && locId === location.id) return true;
    if (!location.pos || !d?.pos) return false;
    return Math.hypot(Number(d.pos.x_cm) - Number(location.pos.x_cm), Number(d.pos.y_cm) - Number(location.pos.y_cm)) < 50_000;
  }) || null;
  if (!matched) return null;
  const rem = Number(matched.throughput_remaining_units ?? matched.throughputRemainingUnits);
  const lim = Number(matched.throughput_limit_units_per_epoch ?? matched.throughputLimitUnitsPerEpoch);
  const pct = Number.isFinite(rem) && Number.isFinite(lim) && lim > 0
    ? clamp(Math.round((rem / lim) * 100), 0, 100)
    : null;
  const unpaid = (matched.upkeep_paid ?? matched.upkeepPaid) === false;
  const degraded = isDepotDegraded(matched);
  return { record: matched, rem, lim, pct, unpaid, degraded };
}

export function resolveCorridorEndpointHealth(link, renderState) {
  const locations = renderState?.locations || [];
  const findEndpointLoc = (explicitId, pt) => {
    if (explicitId) {
      const exact = locations.find((l) => l.id === explicitId);
      if (exact) return exact;
    }
    if (!pt) return null;
    return locations.find((l) => l?.pos && Math.hypot(Number(l.pos.x_cm) - Number(pt.x_cm), Number(l.pos.y_cm) - Number(pt.y_cm)) < 50_000) || null;
  };
  const srcLoc = findEndpointLoc(link?.source_location_id, link?.from);
  const dstLoc = findEndpointLoc(link?.target_location_id || link?.location_id, link?.to);
  const srcDepot = resolveLocationDepotRecord(srcLoc, renderState);
  const dstDepot = resolveLocationDepotRecord(dstLoc, renderState);

  const hasSlag = (loc) => Boolean(
    loc && (loc.slag_subgrade_backfilled === true || ((Number(loc.settled_landmark_stamp_bits) || 0) & 2) !== 0),
  );
  const slagSubgrade = hasSlag(srcLoc) || hasSlag(dstLoc);

  const degradedCandidates = [srcDepot, dstDepot].filter((d) => d?.degraded);
  if (degradedCandidates.length === 0) {
    return { endpointDegraded: false, worstPct: null, unpaid: false, slagSubgrade };
  }
  degradedCandidates.sort((a, b) => (a.pct ?? 999) - (b.pct ?? 999));
  const worst = degradedCandidates[0];
  return {
    endpointDegraded: true,
    worstPct: worst.pct,
    unpaid: Boolean(worst.unpaid),
    slagSubgrade,
  };
}

export function drawSlagSubgradeSleepers(context, fromPt, toPt, associated, degraded, blocked) {
  if (!fromPt || !toPt) return;
  const dx = toPt.x - fromPt.x;
  const dy = toPt.y - fromPt.y;
  const dist = Math.hypot(dx, dy);
  if (dist < 44) return;
  const ux = dx / dist;
  const uy = dy / dist;
  const nx = -uy;
  const ny = ux;
  const halfTie = associated || degraded ? 5.2 : 4.2;
  context.strokeStyle = blocked
    ? "rgba(248, 113, 113, 0.34)"
    : degraded
      ? "rgba(251, 146, 60, 0.38)"
      : (associated ? "rgba(56, 189, 248, 0.36)" : "rgba(148, 163, 184, 0.28)");
  context.lineWidth = 1.5;
  context.beginPath();
  for (let d = 22; d <= dist - 22; d += 14) {
    const cx = fromPt.x + ux * d;
    const cy = fromPt.y + uy * d;
    context.moveTo(cx - nx * halfTie, cy - ny * halfTie);
    context.lineTo(cx + nx * halfTie, cy + ny * halfTie);
  }
  context.stroke();
}

function resolveSlotBackedFleetRole(agent) {
  const explicit = String(agent?.derived_fleet_role || "").trim().toLowerCase();
  if (explicit === "scout" || explicit === "hauler" || explicit === "operator" || explicit === "command") {
    return explicit;
  }
  const slots = Array.isArray(agent?.mounted_capability_slots)
    ? agent.mounted_capability_slots
    : (Array.isArray(agent?.capability_slots) ? agent.capability_slots : []);
  if (!slots.length) return null;
  const activeKinds = new Set(
    slots
      .filter((s) => s && s.active !== false)
      .map((s) => String(s.kind || s.capability_kind || "").toLowerCase()),
  );
  if (activeKinds.has("sensor_pack") || activeKinds.has("sensorpack")) return "scout";
  if (activeKinds.has("logistics_drone") || activeKinds.has("logisticsdrone")) return "hauler";
  if (activeKinds.has("module_rack") || activeKinds.has("modulerack")) return "operator";
  return null;
}

export function resolveAgentSlotServiceUnitsBadge(agent) {
  const raw = agent?.remaining_service_units ?? agent?.slot_health_badge?.remaining_service_units;
  if (raw == null) return null;
  const units = Number(raw);
  if (!Number.isFinite(units) || units < 0 || units >= 0xffffffff) return null;
  return Math.floor(units);
}

export function classifyAgentChassisRole(agent, renderState) {
  const slotRole = resolveSlotBackedFleetRole(agent);
  if (slotRole) {
    return slotRole;
  }
  const haystack = `${agent?.id || ""} ${agent?.name || ""} ${agent?.label || ""} ${agent?.role || ""}`.toLowerCase();
  if (/货运|重装|运输|hauler|freight|carrier|cargo|truck/.test(haystack)) {
    return "hauler";
  }
  if (/勘探|先驱|侦察|测绘|scout|pioneer|explorer|survey/.test(haystack)) {
    return "scout";
  }
  if (agent?.id && agent.id === renderState?.commercial_surface?.active_agent_id) {
    return "command";
  }
  return "command";
}

export function formatAgentChassisRoleLabel(role, isZh, isActiveCommand = false) {
  if (role === "hauler") {
    return isZh ? "重装货运车" : "Heavy Hauler";
  }
  if (role === "scout") {
    return isZh ? "勘探侦察车" : "Recon Scout";
  }
  if (role === "operator") {
    return isZh ? "产线操作机" : "Line Operator";
  }
  const star = isActiveCommand ? "★ " : "";
  return isZh ? `${star}指挥履带车` : `${star}Command Rover`;
}

export function isLayerDimmedBySpotlight(activeFilter, layerKind) {
  const filter = String(activeFilter || "").trim();
  if (!filter) return false;
  return filter !== layerKind;
}

export function resolveAgentOperationalHealth(agent, renderState) {
  const isActiveCommand = Boolean(
    agent?.id && agent.id === renderState?.commercial_surface?.active_agent_id,
  );
  const locId = agent?.location_id || null;
  const loc = locId ? (renderState?.locations || []).find((l) => l.id === locId) : null;
  const matchedDepot = loc ? resolveLocationDepotRecord(loc, renderState) : null;
  const atDegradedDepot = Boolean(matchedDepot?.degraded);

  const res = agent?.resources && typeof agent.resources === "object" ? agent.resources : {};
  const totalUnits = Object.values(res).reduce((acc, val) => acc + (Number(val) > 0 ? Number(val) : 0), 0);
  const elec = Number(res.electricity);
  const lowPower = Number.isFinite(elec) && elec > 0 && elec < 15;
  let bars = totalUnits >= 40 ? 3 : totalUnits >= 15 ? 2 : (Object.keys(res).length > 0 ? 1 : 2);
  if (atDegradedDepot || lowPower) bars = Math.min(bars, 2);
  return {
    isActiveCommand,
    atDegradedDepot,
    lowPower,
    bars: clamp(bars, 1, 3),
  };
}

export function resolveCanvasRightSafeLimit(width) {
  const doc = typeof document !== "undefined" ? document : null;
  if (!doc) return width - 24;
  const focusActive = doc.body?.classList?.contains?.("pixel-world-focus-active") === true;
  if (focusActive) {
    const focusDrawerOpen = Boolean(doc.getElementById?.("viewer-focus-command-drawer")?.open);
    return focusDrawerOpen ? Math.max(260, width - 454) : width - 24;
  }
  const hash = typeof window !== "undefined" ? String(window.location?.hash || "") : "";
  const activeRoute = String(doc.documentElement?.getAttribute?.("data-viewer-active-route") || "");
  const routeOverlayOpen = ((hash === "#viewer-targets-panel" || hash === "#viewer-details-panel") && Boolean(doc.getElementById?.(hash.slice(1))))
    || (activeRoute === "targets" && Boolean(doc.getElementById?.("viewer-targets-panel")))
    || (activeRoute === "command" && Boolean(doc.getElementById?.("viewer-details-panel")));
  if (routeOverlayOpen && width >= 1024) {
    return Math.max(260, width - 474);
  }
  const worldFeedOpen = Boolean(doc.getElementById?.("viewer-world-feed")?.open);
  if (worldFeedOpen && width >= 960) {
    return Math.max(260, width - 452);
  }
  return width - 24;
}

export function drawTacticalLocationHub(
  context,
  location,
  point,
  renderState,
  isSelected,
  isHovered,
  isZh,
  animationMs,
  locLabel,
  width,
  drawPillLabelFn,
  drawCornerBracketsFn,
  height = 900,
  cameraState = null,
) {
  const zoomProfile = resolveSemanticZoomProfile(cameraState);
  const s = zoomProfile.spriteScale;
  const isPrimary = location.marker_role === "primary_hub";
  const depotInfo = resolveLocationDepotRecord(location, renderState);
  const degraded = Boolean(depotInfo?.degraded);
  const stationedCount = (renderState?.agents || []).filter((a) => a?.location_id === location.id).length;

  const pulse = 1 + (0.04 * Math.sin((animationMs / 400) + String(location.id || "").length));
  const w = Math.round((isPrimary ? 24 : 21) * pulse);
  const h = Math.round((isPrimary ? 20 : 18) * pulse);
  const padW = w + 10;
  const padH = h + 10;

  if (zoomProfile.isMacro && drawMacroStrategicHubEmblem(context, point, isPrimary, degraded, isSelected, isHovered)) {
    // Strategic citadel emblem rendered at macro zoom
  } else {
  withSpriteZoomTransform(context, point, s, () => {
  // Stepped industrial foundation apron
  context.fillStyle = degraded ? "rgba(42, 20, 12, 0.7)" : "rgba(10, 29, 34, 0.66)";
  context.fillRect(point.x - padW / 2, point.y - padH / 2, padW, padH);
  context.strokeStyle = degraded
    ? "rgba(251, 146, 60, 0.56)"
    : (isPrimary ? "rgba(110, 231, 183, 0.38)" : "rgba(94, 234, 212, 0.3)");
  context.lineWidth = 1.1;
  context.strokeRect(point.x - padW / 2, point.y - padH / 2, padW, padH);

  // Docking bay alignment ticks on foundation pad
  context.fillStyle = degraded ? "rgba(251, 146, 60, 0.62)" : "rgba(110, 231, 183, 0.45)";
  context.fillRect(point.x - 3, point.y - padH / 2, 6, 1.8);
  context.fillRect(point.x - 3, point.y + padH / 2 - 1.8, 6, 1.8);

  // Ground contact drop shadow
  const left = Math.round(point.x - w / 2);
  const top = Math.round(point.y - h / 2);
  context.fillStyle = "rgba(2, 6, 14, 0.74)";
  context.fillRect(left + 2, top + 2, w, h);

  // Main depot compound hull
  context.fillStyle = degraded
    ? "rgba(68, 28, 14, 0.94)"
    : (isPrimary ? "rgba(13, 74, 56, 0.94)" : "rgba(15, 58, 66, 0.92)");
  context.fillRect(left, top, w, h);

  if (isPrimary) {
    // Twin cylindrical storage silos (west bay) + central gantry bridge + east power louvers
    context.fillStyle = degraded ? "#9a3412" : "#115e59";
    context.fillRect(left + 2, top + 2.5, 5, 6);
    context.fillRect(left + 2, top + h - 8.5, 5, 6);
    context.fillStyle = degraded ? "#fdba74" : "#99f6e4";
    context.fillRect(left + 3, top + 3.5, 3, 2);
    context.fillRect(left + 3, top + h - 7.5, 3, 2);

    // Gantry crane crossbar & active reactor core
    context.fillStyle = degraded ? "#fb923c" : "#6ee7b7";
    context.fillRect(point.x - 2, top - 3, 4, 3);
    context.fillRect(point.x - 2.5, point.y - 3.5, 7, 7);
    context.fillStyle = "#ecfdf5";
    context.fillRect(point.x - 0.5, point.y - 1.5, 3, 3);

    // East power-bus vents
    context.fillStyle = "#38bdf8";
    context.fillRect(left + w - 5.5, top + 3.5, 3.5, 2);
    context.fillRect(left + w - 5.5, top + h - 5.5, 3.5, 2);
  } else {
    // Regional transfer station: cargo bay tank + comms mast + core beacon
    context.fillStyle = degraded ? "#c2410c" : "#0f766e";
    context.fillRect(left + 2.5, top + 3, 5.5, h - 6);
    context.fillStyle = degraded ? "#fdba74" : "#7dd3fc";
    context.fillRect(point.x + 2, top - 3.5, 2, 3.5);
    context.fillStyle = degraded ? "#fb923c" : "#5eead4";
    context.fillRect(point.x + 0.5, point.y - 3, 6, 6);
    context.fillStyle = degraded ? "#fef3c7" : "#ecfeff";
    context.fillRect(point.x + 2, point.y - 1.5, 3, 3);
  }

  context.strokeStyle = isSelected
    ? "#fbbf24"
    : isHovered
      ? "#38bdf8"
      : degraded
        ? "#fb923c"
        : "rgba(110, 231, 183, 0.96)";
  context.lineWidth = isSelected || isHovered ? 2.2 : 1.6;
  context.strokeRect(left, top, w, h);

  if (typeof drawCornerBracketsFn === "function") {
    drawCornerBracketsFn(
      context,
      point.x,
      point.y,
      Math.max(w, h) / 2 + (isSelected ? 6 : 4.5),
      5,
      isSelected
        ? "#fde68a"
        : isHovered
          ? "#7dd3fc"
          : degraded
            ? "rgba(251, 146, 60, 0.86)"
            : "rgba(110, 231, 183, 0.7)",
      isSelected ? 2.2 : 1.5,
    );
  }

  // Corner hazard or garrison pip badge
  if ((degraded || stationedCount > 0) && typeof context.fillText === "function") {
    const pipText = degraded ? "⚠" : `×${stationedCount}`;
    const pipW = degraded ? 12 : 15;
    const pipX = left - 6;
    const pipY = top - 8;
    context.fillStyle = degraded ? "rgba(56, 20, 10, 0.95)" : "rgba(8, 34, 28, 0.94)";
    context.fillRect(pipX, pipY, pipW, 12);
    context.strokeStyle = degraded ? "#fb923c" : "rgba(110, 231, 183, 0.82)";
    context.lineWidth = 1.1;
    context.strokeRect(pipX, pipY, pipW, 12);
    context.font = "700 8.5px 'JetBrains Mono', 'Noto Sans SC', system-ui, sans-serif";
    context.fillStyle = degraded ? "#fed7aa" : "#a7f3d0";
    context.textAlign = "center";
    context.textBaseline = "middle";
    context.fillText(pipText, pipX + pipW / 2, pipY + 6.5);
  }

  if (zoomProfile.isCloseUp) {
    drawStationBlueprintMicroDetail(context, point, w, h, padW, padH, isPrimary, degraded, animationMs, zoomProfile.isBlueprint);
  }
  });
  }

  const rightLimit = resolveCanvasRightSafeLimit(width);
  if (typeof drawPillLabelFn === "function" && isCanvasEntityWithinVisibleStage(point, width, height, rightLimit)) {
    const estHalfW = Math.ceil(String(locLabel || "").length * (isZh ? 6.2 : 4.2) + 12);
    const safeLabelX = clamp(point.x, estHalfW + 8, Math.max(estHalfW + 8, rightLimit - estHalfW - 4));
    drawPillLabelFn(context, locLabel, safeLabelX, Math.round(point.y + (padH / 2 + 5) * s), {
      borderColor: isSelected
        ? "rgba(251, 191, 36, 0.82)"
        : degraded
          ? "rgba(251, 146, 60, 0.78)"
          : "rgba(110, 231, 183, 0.48)",
      textColor: isSelected ? "#fef3c7" : (degraded ? "#ffedd5" : "#d1fae5"),
      bgColor: isSelected
        ? "rgba(38, 26, 10, 0.94)"
        : (degraded ? "rgba(42, 18, 10, 0.92)" : "rgba(8, 18, 24, 0.9)"),
    });
  }
}

export function drawTacticalAgentUnit(
  context,
  agent,
  point,
  index,
  renderState,
  isSelected,
  isHovered,
  isZh,
  animationMs,
  readableLabel,
  drawPillLabelFn,
  drawCornerBracketsFn,
  width = 1440,
  height = 900,
  cameraState = null,
) {
  const zoomProfile = resolveSemanticZoomProfile(cameraState);
  const s = zoomProfile.spriteScale;
  const role = classifyAgentChassisRole(agent, renderState);
  const health = resolveAgentOperationalHealth(agent, renderState);
  drawRoverFieldTelemetry(context, agent, point, index, role, health, renderState, width, height, cameraState, animationMs);
  const pulse = 1 + (0.05 * Math.sin((animationMs / 260) + index));
  const scale = (isSelected ? 1.12 : 1) * pulse;

  const w = Math.round((role === "hauler" ? 19 : role === "scout" ? 15 : 16) * scale);
  const h = Math.round((role === "hauler" ? 13 : 14) * scale);
  const left = Math.round(point.x - w / 2);
  const top = Math.round(point.y - h / 2);

  if (zoomProfile.isMacro && drawMacroStrategicRoverVector(context, agent, point, role, health, isSelected, isHovered, renderState, width, height, cameraState)) {
    // Directional heading vector rendered at macro zoom
  } else {
  withSpriteZoomTransform(context, point, s, () => {
  if ((health.isActiveCommand || isSelected) && typeof context.arc === "function" && typeof context.stroke === "function") {
    context.beginPath();
    context.arc(point.x, point.y, 15 * scale, 0, Math.PI * 2);
    context.strokeStyle = isSelected ? "rgba(251, 191, 36, 0.36)" : "rgba(56, 189, 248, 0.28)";
    context.lineWidth = 1.3;
    context.stroke();
  }

  // Ground contact shadow
  context.fillStyle = "rgba(2, 6, 14, 0.76)";
  context.fillRect(left + 1.5, top + h - 1, w, 3.5);

  // Dual pixel caterpillar treads
  context.fillStyle = "#0f172a";
  if (role === "hauler") {
    context.fillRect(left - 1, top - 1.5, w + 2, 3);
    context.fillRect(left - 1, top + h - 1.5, w + 2, 3);
    context.fillStyle = "#475569";
    for (let tx = left + 1; tx <= left + w - 2; tx += 4) {
      context.fillRect(tx, top - 1.5, 2, 1.5);
      context.fillRect(tx, top + h, 2, 1.5);
    }
  } else {
    context.fillRect(left - 2.2, top + 1, 2.5, h - 2);
    context.fillRect(left + w - 0.3, top + 1, 2.5, h - 2);
    context.fillStyle = "#475569";
    context.fillRect(left - 2.2, top + 3, 2.5, 2);
    context.fillRect(left - 2.2, top + h - 5, 2.5, 2);
    context.fillRect(left + w - 0.3, top + 3, 2.5, 2);
    context.fillRect(left + w - 0.3, top + h - 5, 2.5, 2);
  }

  const hullFill = isSelected
    ? "#d97706"
    : role === "hauler"
      ? "#1d4ed8"
      : role === "scout"
        ? "#0e7490"
        : "#2563eb";
  context.fillStyle = hullFill;
  context.fillRect(left, top, w, h);

  if (role === "hauler") {
    context.fillStyle = health.atDegradedDepot ? "#fb923c" : "#fbbf24";
    context.fillRect(left + 2, top + 2, Math.max(5, Math.round(w * 0.44)), h - 4);
    context.fillStyle = "#1e293b";
    context.fillRect(left + 2, Math.round(point.y - 0.6), Math.max(5, Math.round(w * 0.44)), 1.2);
    context.fillStyle = "#bae6fd";
    context.fillRect(left + w - 5.5, top + 2.5, 3.5, h - 5);
  } else if (role === "scout") {
    context.fillStyle = "#a5f3fc";
    context.fillRect(point.x - 3.5, top - 4.5, 1.6, 4.5);
    context.fillRect(point.x + 2, top - 3.5, 1.6, 3.5);
    context.fillStyle = "#e0f2fe";
    context.fillRect(left + 3, top + 2.5, w - 6, 3.2);
    context.fillStyle = "#c084fc";
    context.fillRect(point.x - 2, top + h - 4.5, 4, 2.4);
  } else {
    context.fillStyle = health.isActiveCommand || isSelected ? "#fde047" : "#93c5fd";
    context.fillRect(point.x - 1.2, top - 5, 2.4, 5);
    context.fillRect(point.x - 2.4, top - 5.5, 4.8, 2);
    context.fillStyle = isSelected ? "#fffbeb" : "#e0f2fe";
    context.fillRect(left + 2.5, top + 2.5, w - 5, 3.4);
    context.fillStyle = health.isActiveCommand ? "#34d399" : "#7dd3fc";
    context.fillRect(point.x - 2.5, top + h - 4.5, 5, 2.2);
  }

  if (health.atDegradedDepot) {
    context.fillStyle = "#f97316";
    context.fillRect(left + w - 3.5, top - 3, 3.5, 3);
  }

  context.strokeStyle = isSelected
    ? "#fef08a"
    : (isHovered ? "#7dd3fc" : (health.atDegradedDepot ? "#fdba74" : "#bfdbfe"));
  context.lineWidth = isSelected || isHovered ? 2 : 1.5;
  context.strokeRect(left, top, w, h);

  drawRoverOnboardMicroTelemetry(context, agent, point, role, renderState, width, height, cameraState, isSelected);

  if ((isSelected || isHovered) && typeof drawCornerBracketsFn === "function") {
    drawCornerBracketsFn(
      context,
      point.x,
      point.y,
      Math.max(w, h) / 2 + 5.5,
      5,
      isSelected ? "#fbbf24" : "#38bdf8",
      2.1,
    );
  }

  if ((health.isActiveCommand || health.atDegradedDepot) && typeof context.fillText === "function") {
    const badgeGlyph = health.isActiveCommand ? "★" : "⚠";
    context.fillStyle = health.isActiveCommand ? "rgba(20, 42, 32, 0.94)" : "rgba(48, 20, 10, 0.94)";
    context.fillRect(left - 7, top - 8, 12, 12);
    context.strokeStyle = health.isActiveCommand ? "#34d399" : "#fb923c";
    context.lineWidth = 1.1;
    context.strokeRect(left - 7, top - 8, 12, 12);
    context.font = "700 9px 'Noto Sans SC', system-ui, sans-serif";
    context.fillStyle = health.isActiveCommand ? "#fde047" : "#fed7aa";
    context.textAlign = "center";
    context.textBaseline = "middle";
    context.fillText(badgeGlyph, left - 1, top - 1.5);
  }
  if (zoomProfile.isCloseUp) {
    drawRoverBlueprintMicroDetail(context, agent, point, w, h, role, renderState, width, height, cameraState, zoomProfile.isBlueprint);
  }
  });
  }

  const rightSafe = resolveCanvasRightSafeLimit(width);
  const showAgentLabel = isSelected || isHovered || health.isActiveCommand || zoomProfile.showSecondaryAgentPills;
  if (showAgentLabel && typeof drawPillLabelFn === "function" && isCanvasEntityWithinVisibleStage(point, width, height, rightSafe)) {
    drawPillLabelFn(context, readableLabel, point.x, Math.round(point.y - (h / 2 + 6) * s - zoomProfile.pillBoxH), {
      borderColor: isSelected
        ? "rgba(251, 191, 36, 0.88)"
        : health.atDegradedDepot
          ? "rgba(251, 146, 60, 0.78)"
          : health.isActiveCommand
            ? "rgba(52, 211, 153, 0.72)"
            : "rgba(96, 165, 250, 0.52)",
      textColor: isSelected ? "#fffbeb" : (health.atDegradedDepot ? "#ffedd5" : "#e0f2fe"),
      bgColor: isSelected
        ? "rgba(38, 27, 10, 0.94)"
        : (health.atDegradedDepot ? "rgba(42, 20, 10, 0.92)" : "rgba(10, 18, 28, 0.9)"),
    });
    const privateCallsign = resolveOwnerRoverCallsign(agent?.id);
    const hasFoldedSquadronTag = String(readableLabel || "").includes(" · +");
    if (privateCallsign && zoomProfile.showCallsignPills && !hasFoldedSquadronTag) {
      drawPillLabelFn(context, formatCallsignDisplay(privateCallsign, isZh), point.x, Math.round(point.y + (h / 2 + 12) * s), {
        borderColor: "rgba(251, 191, 36, 0.76)",
        textColor: "#fde68a",
        bgColor: "rgba(24, 18, 8, 0.9)",
      });
    }
  }
}

function resolveStageSafeBounds(width, height) {
  const doc = typeof document !== "undefined" ? document : null;
  const focusActive = doc?.body?.classList?.contains?.("pixel-world-focus-active") === true;
  const focusDrawerOpen = Boolean(doc?.getElementById?.("viewer-focus-command-drawer")?.open);
  const worldFeedOpen = !focusActive && Boolean(doc?.getElementById?.("viewer-world-feed")?.open);
  const hash = typeof window !== "undefined" ? String(window.location?.hash || "") : "";
  const routeOverlayOpen = !focusActive
    && width >= 1024
    && (hash === "#viewer-targets-panel" || hash === "#viewer-details-panel")
    && Boolean(doc?.getElementById?.(hash.slice(1)));

  const left = width >= 640 ? 86 : 54;
  const top = focusActive ? 136 : 98;
  const bottom = focusActive ? height - 92 : height - 304;
  const right = resolveCanvasRightSafeLimit(width);

  return { left, top, right, bottom, focusActive, focusDrawerOpen, worldFeedOpen, routeOverlayOpen };
}

export function computeOffscreenTargetWayfinders(renderState, width, height, cameraState, isZh, options = {}) {
  const maxBeacons = Number.isFinite(options.maxBeacons) ? Math.max(0, options.maxBeacons) : 3;
  const onlySelected = options.onlySelected === true;
  const bounds = renderState?.world_bounds;
  if (!bounds || width < 480 || height < 300) return [];
  const safe = resolveStageSafeBounds(width, height);
  const centerX = (safe.left + safe.right) / 2;
  const centerY = (safe.top + safe.bottom) / 2;

  const zoom = Math.max(0.5, Number(cameraState?.zoom) || 1);
  const panX = Number(cameraState?.pan_x_px) || 0;
  const panY = Number(cameraState?.pan_y_px) || 0;
  const unzoomX = (centerX - panX - width / 2) / zoom + width / 2;
  const unzoomY = (centerY - panY - height / 2) / zoom + height / 2;
  const centerWorld = {
    x_cm: clamp((unzoomX - 20) / Math.max(1, width - 40), 0, 1) * Number(bounds.width_cm || 1),
    y_cm: clamp((unzoomY - 20) / Math.max(1, height - 40), 0, 1) * Number(bounds.depth_cm || 1),
  };

  const candidates = [];
  const sel = renderState.selection;
  const activeAgentId = renderState.commercial_surface?.active_agent_id;

  for (const loc of renderState.locations || []) {
    if (!loc?.pos) continue;
    const isSel = sel?.kind === "location" && sel.id === loc.id;
    candidates.push({
      key: `location:${loc.id}`,
      priority: isSel ? 100 : 72,
      tone: isSel ? "selected" : "location",
      name: pixelWorldReadableLocationLabel(loc, loc.id, isZh),
      pos: loc.pos,
      targetRef: { kind: "location", id: loc.id },
    });
  }
  for (const mod of renderState.module_visual_entities || []) {
    const pos = mod?.pos || mod?.anchor?.data?.pos;
    if (!pos) continue;
    const isSel = pixelWorldSelectionMatches(sel, "module_visual", mod.id);
    candidates.push({
      key: `module_visual:${mod.id}`,
      priority: isSel ? 100 : 70,
      tone: isSel ? "selected" : "facility",
      name: pixelWorldReadableModuleLabel(mod, mod.id, isZh),
      pos,
      targetRef: { kind: "module_visual", id: mod.id },
    });
  }
  for (const agent of renderState.agents || []) {
    if (!agent?.pos) continue;
    const isSel = sel?.kind === "agent" && sel.id === agent.id;
    const isAct = agent.id === activeAgentId;
    candidates.push({
      key: `agent:${agent.id}`,
      priority: isSel ? 100 : (isAct ? 88 : 64),
      tone: isSel ? "selected" : "agent",
      name: pixelWorldReadableAgentLabel(agent, agent.id, isZh),
      pos: agent.pos,
      targetRef: { kind: "agent", id: agent.id },
    });
  }
  for (const hs of (renderState.visual_hotspots || []).slice(0, 6)) {
    if (!hs?.pos) continue;
    const isBlocker = hs.kind === "blocker";
    candidates.push({
      key: `hotspot:${hs.id}`,
      priority: isBlocker ? 84 : 60,
      tone: isBlocker ? "blocker" : "facility",
      name: isBlocker ? (isZh ? "阻塞热点" : "Blocker") : (isZh ? "目标热点" : "Goal"),
      pos: hs.pos,
      targetRef: null,
    });
  }

  candidates.sort((a, b) => b.priority - a.priority);
  const beacons = [];
  const rightDrawerOccluding = safe.focusDrawerOpen || safe.worldFeedOpen || safe.routeOverlayOpen;

  const hiZoom = (Number(cameraState?.zoom) || 1) >= 1.55;
  const obsPadX = hiZoom ? 188 : 152;
  const obsPadY = hiZoom ? 74 : 48;
  const visibleObstacles = [];
  for (const loc of renderState.locations || []) {
    const lpt = toCanvasPoint(loc?.pos, bounds, width, height, cameraState);
    if (lpt && lpt.x <= safe.right + 115) {
      visibleObstacles.push({ x: lpt.x, y: lpt.y + 14, padX: obsPadX, padY: obsPadY });
      visibleObstacles.push({ x: lpt.x, y: lpt.y - 68, padX: obsPadX, padY: 38 });
    }
  }
  for (const ag of renderState.agents || []) {
    const apt = toCanvasPoint(ag?.pos, bounds, width, height, cameraState);
    if (apt && apt.x <= safe.right + 115) {
      visibleObstacles.push({ x: apt.x, y: apt.y + 16, padX: obsPadX, padY: obsPadY });
      visibleObstacles.push({ x: apt.x, y: apt.y - 38, padX: obsPadX, padY: obsPadY - 12 });
    }
  }
  for (const mod of renderState.module_visual_entities || []) {
    const mpt = toCanvasPoint(mod?.pos || mod?.anchor?.data?.pos, bounds, width, height, cameraState);
    if (mpt && mpt.x <= safe.right + 115) visibleObstacles.push({ x: mpt.x, y: mpt.y + 10, padX: 152, padY: 48 });
  }
  for (const bcn of renderState.site_beacons || []) {
    const bpt = toCanvasPoint(bcn?.pos, bounds, width, height, cameraState);
    if (bpt && bpt.x <= safe.right + 115) visibleObstacles.push({ x: bpt.x, y: bpt.y - 16, padX: 156, padY: 42 });
  }
  for (const hs of (renderState.visual_hotspots || []).slice(0, 12)) {
    const hpt = toCanvasPoint(hs?.pos, bounds, width, height, cameraState);
    if (hpt && hpt.x <= safe.right + 115) visibleObstacles.push({ x: hpt.x, y: hpt.y - 10, padX: 138, padY: 48 });
  }

  for (const cand of candidates) {
    if (beacons.length >= maxBeacons) break;
    if (onlySelected && cand.priority < 95) continue;
    const pt = toCanvasPoint(cand.pos, bounds, width, height, cameraState);
    if (!pt) continue;
    const occludedRightDrawer = rightDrawerOccluding
      && pt.x > safe.right + 32
      && pt.y >= 64
      && pt.y <= height - 96;
    const outCanvas = pt.x < 14 || pt.x > width - 14 || pt.y < (safe.focusActive ? 96 : 58) || pt.y > height - 42;
    if (!outCanvas && !occludedRightDrawer) continue;

    const dx = pt.x - centerX;
    const dy = pt.y - centerY;
    if (Math.hypot(dx, dy) < 20) continue;
    const scaleX = dx > 0 ? (safe.right - centerX) / dx : dx < 0 ? (safe.left - centerX) / dx : Infinity;
    const scaleY = dy > 0 ? (safe.bottom - centerY) / dy : dy < 0 ? (safe.top - centerY) / dy : Infinity;
    const t = Math.min(Math.abs(scaleX), Math.abs(scaleY), 1);
    const edgeX = centerX + dx * t;
    let edgeY = clamp(centerY + dy * t, safe.top + 16, safe.bottom - 16);

    const arrow = Math.abs(dx) >= Math.abs(dy) * 0.65
      ? (dx >= 0 ? "▶" : "◀")
      : (dy >= 0 ? "▼" : "▲");
    const dist = formatDistanceCm(centerWorld, cand.pos);
    const shortName = cand.name.length > (isZh ? 7 : 12) ? `${cand.name.slice(0, isZh ? 7 : 12)}…` : cand.name;
    const text = arrow === "▶"
      ? `${shortName}${dist ? ` · ${dist}` : ""} ▶`
      : `${arrow} ${shortName}${dist ? ` · ${dist}` : ""}`;
    const estW = Math.ceil(text.length * (isZh ? 9.6 : 6.8) + 18);
    const pillX = dx >= 0 ? Math.round(edgeX - estW / 2 - 4) : Math.round(edgeX + estW / 2 + 4);
    const clampedPillX = clamp(pillX, safe.left + estW / 2, safe.right - estW / 2);

    for (let attempt = 0; attempt < 10; attempt += 1) {
      const beaconClash = beacons.find((b) => Math.abs(b.anchorX - edgeX) < 180 && Math.abs(b.y - edgeY) < 30);
      if (beaconClash) {
        edgeY = clamp(
          beaconClash.y + 32 <= safe.bottom - 18 ? beaconClash.y + 32 : beaconClash.y - 32,
          safe.top + 18,
          safe.bottom - 18,
        );
        continue;
      }
      const pinClash = visibleObstacles.find(
        (p) => Math.abs(p.x - clampedPillX) < (p.padX || 148) && Math.abs(p.y - edgeY) < (p.padY || 48),
      );
      if (pinClash) {
        const clearance = (pinClash.padY || 48) + 8;
        const downCandidate = pinClash.y + clearance;
        const upCandidate = pinClash.y - clearance;
        edgeY = clamp(
          upCandidate >= safe.top + 20 && (downCandidate > safe.bottom - 20 || edgeY <= pinClash.y) ? upCandidate : downCandidate,
          safe.top + 18,
          safe.bottom - 18,
        );
        continue;
      }
      break;
    }

    beacons.push({
      id: cand.key,
      text,
      tone: cand.tone,
      anchorX: edgeX,
      x: clampedPillX,
      y: Math.round(edgeY),
      width: estW,
      height: 22,
      targetRef: cand.targetRef,
      targetPos: cand.pos,
    });
  }

  return beacons;
}

const WAYFINDER_PALETTES = {
  selected: { bg: "rgba(42, 28, 8, 0.94)", border: "rgba(251, 191, 36, 0.92)", text: "#fffbeb" },
  blocker: { bg: "rgba(48, 14, 18, 0.94)", border: "rgba(248, 113, 113, 0.88)", text: "#fecaca" },
  facility: { bg: "rgba(38, 24, 10, 0.92)", border: "rgba(245, 158, 11, 0.82)", text: "#fde68a" },
  location: { bg: "rgba(8, 30, 26, 0.92)", border: "rgba(52, 211, 153, 0.82)", text: "#a7f3d0" },
  agent: { bg: "rgba(9, 24, 38, 0.92)", border: "rgba(56, 189, 248, 0.82)", text: "#bae6fd" },
};

export function drawOffscreenTargetWayfinders(
  context,
  renderState,
  width,
  height,
  cameraState,
  isZh,
  hoverSelection,
  drawPillLabelFn,
  options = {},
) {
  if (typeof drawPillLabelFn !== "function") return [];
  const beacons = computeOffscreenTargetWayfinders(renderState, width, height, cameraState, isZh, options);
  for (const b of beacons) {
    const isHovered = hoverSelection?.kind === "wayfinder" && hoverSelection?.id === b.id;
    const pal = WAYFINDER_PALETTES[b.tone] || WAYFINDER_PALETTES.location;
    drawPillLabelFn(context, b.text, b.x, b.y - 10, {
      borderColor: isHovered ? "#38bdf8" : pal.border,
      textColor: isHovered ? "#e0f2fe" : pal.text,
      bgColor: isHovered ? "rgba(8, 28, 42, 0.96)" : pal.bg,
    });
  }
  return beacons;
}
