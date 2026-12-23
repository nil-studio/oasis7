import { toCanvasPoint } from "./pixel_world_hotspot_projection.js";
import {
  pixelWorldReadableAgentLabel,
  pixelWorldReadableLocationLabel,
  pixelWorldReadableModuleLabel,
} from "./pixel_world_identity.js";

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

function isDepotDegraded(depot) {
  if (!depot) return false;
  if (String(depot.status || "").toLowerCase() === "degraded") return true;
  if ((depot.upkeep_paid ?? depot.upkeepPaid) === false) return true;
  const rem = Number(depot.throughput_remaining_units ?? depot.throughputRemainingUnits);
  const lim = Number(depot.throughput_limit_units_per_epoch ?? depot.throughputLimitUnitsPerEpoch);
  return Number.isFinite(rem) && Number.isFinite(lim) && lim > 0 && (rem / lim) < 0.3;
}

export function classifyAgentChassisRole(agent, renderState) {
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

export function resolveAgentOperationalHealth(agent, renderState) {
  const isActiveCommand = Boolean(
    agent?.id && agent.id === renderState?.commercial_surface?.active_agent_id,
  );
  const locId = agent?.location_id || null;
  const loc = locId ? (renderState?.locations || []).find((l) => l.id === locId) : null;
  const depots = renderState?.micro_depot_facilities || [];
  const matchedDepot = depots.find((d) => {
    if ((d.location_id || d.locationId) && (d.location_id || d.locationId) === locId) return true;
    if (!loc?.pos || !d?.pos) return false;
    return Math.hypot(Number(d.pos.x_cm) - Number(loc.pos.x_cm), Number(d.pos.y_cm) - Number(loc.pos.y_cm)) < 50_000;
  }) || null;
  const atDegradedDepot = isDepotDegraded(matchedDepot);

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
) {
  const role = classifyAgentChassisRole(agent, renderState);
  const health = resolveAgentOperationalHealth(agent, renderState);
  const pulse = 1 + (0.05 * Math.sin((animationMs / 260) + index));
  const scale = (isSelected ? 1.12 : 1) * pulse;

  if ((health.isActiveCommand || isSelected) && typeof context.arc === "function" && typeof context.stroke === "function") {
    context.beginPath();
    context.arc(point.x, point.y, 15 * scale, 0, Math.PI * 2);
    context.strokeStyle = isSelected ? "rgba(251, 191, 36, 0.36)" : "rgba(56, 189, 248, 0.28)";
    context.lineWidth = 1.3;
    context.stroke();
  }

  const w = Math.round((role === "hauler" ? 19 : role === "scout" ? 15 : 16) * scale);
  const h = Math.round((role === "hauler" ? 13 : 14) * scale);
  const left = Math.round(point.x - w / 2);
  const top = Math.round(point.y - h / 2);

  // Ground contact shadow
  context.fillStyle = "rgba(2, 6, 14, 0.76)";
  context.fillRect(left + 1.5, top + h - 1, w, 3.5);

  // Dual pixel caterpillar treads (top/bottom for hauler, left/right for rover/scout)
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

  // Main hull body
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
    // Rear dual cargo container pods + front cab visor
    context.fillStyle = health.atDegradedDepot ? "#fb923c" : "#fbbf24";
    context.fillRect(left + 2, top + 2, Math.max(5, Math.round(w * 0.44)), h - 4);
    context.fillStyle = "#1e293b";
    context.fillRect(left + 2, Math.round(point.y - 0.6), Math.max(5, Math.round(w * 0.44)), 1.2);
    context.fillStyle = "#bae6fd";
    context.fillRect(left + w - 5.5, top + 2.5, 3.5, h - 5);
  } else if (role === "scout") {
    // Twin reconnaissance antennae + cyan scanner core
    context.fillStyle = "#a5f3fc";
    context.fillRect(point.x - 3.5, top - 4.5, 1.6, 4.5);
    context.fillRect(point.x + 2, top - 3.5, 1.6, 3.5);
    context.fillStyle = "#e0f2fe";
    context.fillRect(left + 3, top + 2.5, w - 6, 3.2);
    context.fillStyle = "#c084fc";
    context.fillRect(point.x - 2, top + h - 4.5, 4, 2.4);
  } else {
    // Command rover mast beacon + panoramic visor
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

  // 3-segment energy/cargo readiness micro-gauge below hull
  const barY = top + h + 4;
  const segW = 4.5;
  const barTotalW = segW * 3 + 3;
  const barStartX = Math.round(point.x - barTotalW / 2);
  context.fillStyle = "rgba(6, 12, 20, 0.88)";
  context.fillRect(barStartX - 1, barY - 1, barTotalW + 2, 4.5);
  for (let s = 0; s < 3; s += 1) {
    const activeSeg = s < health.bars;
    context.fillStyle = !activeSeg
      ? "rgba(51, 65, 85, 0.65)"
      : (health.atDegradedDepot || health.lowPower ? "#fb923c" : "#34d399");
    context.fillRect(barStartX + s * (segW + 1.5), barY, segW, 2.5);
  }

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
  if (typeof drawPillLabelFn === "function") {
    drawPillLabelFn(context, readableLabel, point.x, top - 25, {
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
  }
}

function resolveStageSafeBounds(width, height) {
  const doc = typeof document !== "undefined" ? document : null;
  const focusActive = doc?.body?.classList?.contains?.("pixel-world-focus-active") === true;
  const focusDrawerOpen = Boolean(doc?.getElementById?.("viewer-focus-command-drawer")?.open);
  const worldFeedOpen = !focusActive && Boolean(doc?.getElementById?.("viewer-world-feed")?.open);

  const left = 54;
  const top = focusActive ? 136 : 98;
  const bottom = focusActive ? height - 92 : height - 304;
  const right = focusActive && focusDrawerOpen
    ? Math.max(260, width - 446)
    : (worldFeedOpen ? Math.max(260, width - 442) : width - 26);

  return { left, top, right, bottom, focusActive, focusDrawerOpen, worldFeedOpen };
}

export function computeOffscreenTargetWayfinders(renderState, width, height, cameraState, isZh) {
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
    const isSel = sel?.kind === "module_visual" && sel.id === mod.id;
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

  for (const cand of candidates) {
    if (beacons.length >= 3) break;
    const pt = toCanvasPoint(cand.pos, bounds, width, height, cameraState);
    if (!pt) continue;
    const occludedRightDrawer = (safe.focusDrawerOpen && pt.x > safe.right + 8 && pt.y >= 88 && pt.y <= height - 110)
      || (safe.worldFeedOpen && pt.x > safe.right + 8 && pt.y >= 64 && pt.y <= 670);
    const outCanvas = pt.x < 14 || pt.x > width - 14 || pt.y < (safe.focusActive ? 96 : 58) || pt.y > height - 42;
    if (!outCanvas && !occludedRightDrawer) continue;

    const dx = pt.x - centerX;
    const dy = pt.y - centerY;
    if (Math.hypot(dx, dy) < 20) continue;
    const scaleX = dx > 0 ? (safe.right - centerX) / dx : dx < 0 ? (safe.left - centerX) / dx : Infinity;
    const scaleY = dy > 0 ? (safe.bottom - centerY) / dy : dy < 0 ? (safe.top - centerY) / dy : Infinity;
    const t = Math.min(Math.abs(scaleX), Math.abs(scaleY), 1);
    let edgeX = centerX + dx * t;
    let edgeY = clamp(centerY + dy * t, safe.top + 14, safe.bottom - 14);

    const visibleObstacles = [];
    for (const loc of renderState.locations || []) {
      const lpt = toCanvasPoint(loc?.pos, bounds, width, height, cameraState);
      if (lpt && lpt.x <= safe.right + 16) visibleObstacles.push(lpt);
    }
    for (const ag of renderState.agents || []) {
      const apt = toCanvasPoint(ag?.pos, bounds, width, height, cameraState);
      if (apt && apt.x <= safe.right + 16) visibleObstacles.push(apt);
    }
    // Vertically de-conflict edge beacons against each other and nearby on-screen pins
    for (let attempt = 0; attempt < 6; attempt += 1) {
      const beaconClash = beacons.find((b) => Math.abs(b.anchorX - edgeX) < 160 && Math.abs(b.y - edgeY) < 27);
      if (beaconClash) {
        edgeY = clamp(beaconClash.y + 28, safe.top + 18, safe.bottom - 18);
        continue;
      }
      const pinClash = visibleObstacles.find((p) => Math.abs(p.x - (edgeX - 70)) < 115 && Math.abs(p.y - edgeY) < 42);
      if (pinClash) {
        edgeY = clamp(pinClash.y + 54 <= safe.bottom - 18 ? pinClash.y + 54 : pinClash.y - 54, safe.top + 18, safe.bottom - 18);
        continue;
      }
      break;
    }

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

    beacons.push({
      id: cand.key,
      text,
      tone: cand.tone,
      anchorX: edgeX,
      x: clamp(pillX, safe.left + estW / 2, safe.right - estW / 2),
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
) {
  if (typeof drawPillLabelFn !== "function") return [];
  const beacons = computeOffscreenTargetWayfinders(renderState, width, height, cameraState, isZh);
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
