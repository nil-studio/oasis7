import { pixelWorldSelectionMatches } from "./pixel_world_identity.js";
import { isCinematicFocusModeActive } from "./pixel_world_cinematic_director.js";
// Pure Canvas2D Development-Stage-Aware (Pioneer / Industrial / Metropolis)
// & Post-Zoom Progressive Information Density Governor:
// - Classifies the live world footprint into 3 deterministic civilization stages:
//   1. "pioneer" (early landing frontier: <= 1 hub, <= 2 rovers, 0 inter-hub routes)
//   2. "industrial" (midgame regional network: 2-5 hubs / regional supply routes)
//   3. "metropolis" (late-game planetary grid: >= 6 hubs, >= 8 rovers, or dense score)
// - Round 31 Stage-Calibrated Post-Zoom Density & Orbital Constellation Craft:
//   - Pioneer (>= 85% zoom): Auto-enriches Unified 2-Row Avionics Plaques + Polar
//     Recon Rangefinder Rose while replacing redundant healthy top halo boxes with
//     diegetic perimeter range arc badges.
//   - Industrial (118%-154% upper-Tactical zoom): Activates Focal Spotlight Avionics,
//     promoting the Selected/Hovered target and Active Command Rover to 2-Row
//     Glassmorphic Avionics Plaques while keeping surrounding hubs clean 1-line capsules.
//   - Metropolis (< 82% Orbital Macro zoom): Activates Orbital Constellation Tiering,
//     dissolving overlapping healthy dashed depot halos, condensing unselected healthy
//     satellite stations into Orbital Vital Micro-Chips ("94%"), streamlining solo
//     satellite patrol rovers into silent directional vectors, and illuminating
//     primary arterial trunks with 3-layer optical light-pipe filaments.

import {
  drawDualRailCorridorGuide,
} from "./pixel_world_atmosphere_telemetry.js";
import { toCanvasPoint } from "./pixel_world_hotspot_projection.js";
import {
  normalizeDensityMode,
  resolveZoomInformationDensityBudget,
} from "./pixel_world_info_density.js";
import {
  classifyAgentChassisRole,
  drawSlagSubgradeSleepers,
  resolveAgentOperationalHealth,
  resolveCanvasRightSafeLimit,
  resolveCorridorEndpointHealth,
} from "./pixel_world_tactical_units.js";
import {
  drawDiegeticPerimeterRangeArcBadge,
  drawLuminousArterialFilament,
} from "./pixel_world_visual_craft.js";
import {
  computeWorldProjectedRadiusPx,
  drawDepotRangeGraduations,
  resolveDepotPerimeterGaugeAnchor,
} from "./pixel_world_zoom_cartography.js";
import {
  isCanvasEntityWithinVisibleStage,
  resolveSemanticZoomProfile,
} from "./pixel_world_zoom_lod.js";
import {
  classifyMicroDepotVisualStatus,
  drawActiveRelayCorridorArrows,
  drawUnknownMicroDepotGlyph,
} from "./viewer_phase4_playability_escort.js";

function clamp(v, lo, hi) {
  return Math.max(lo, Math.min(hi, v));
}

export function formatWorldRouteDistanceKm(fromPos, toPos) {
  if (!fromPos || !toPos) return "";
  const dx = Number(toPos.x_cm) - Number(fromPos.x_cm);
  const dy = Number(toPos.y_cm) - Number(fromPos.y_cm);
  if (!Number.isFinite(dx) || !Number.isFinite(dy)) return "";
  const meters = Math.hypot(dx, dy) / 100;
  if (meters < 1) return "";
  if (meters >= 1000) {
    return `${(meters / 1000).toFixed(1).replace(/\.0$/, "")} km`;
  }
  return `${Math.round(meters)} m`;
}

export function resolveWorldDevelopmentStage(renderState, isZh = false) {
  const hubCount = (renderState?.locations || []).length;
  const agentCount = (renderState?.agents || []).length;
  const facilityCount = (renderState?.module_visual_entities || []).length;
  const routeCount = (renderState?.links || []).length;
  const fragmentCount = (renderState?.fragment_terrain || []).length;
  const weightedScore = Number(
    (
      hubCount * 3
      + agentCount * 1.5
      + facilityCount * 1.2
      + routeCount * 1.0
    ).toFixed(2),
  );

  if (hubCount >= 6 || agentCount >= 8 || weightedScore >= 28) {
    return {
      stage: "metropolis",
      label: isZh ? "星网集群" : "Metropolis",
      shortLabel: isZh ? "星网" : "Metro",
      upperLabel: isZh ? "星网集群" : "METROPOLIS",
      accentColor: "#c084fc",
      chipBg: "rgba(59, 24, 92, 0.88)",
      chipBorder: "rgba(192, 132, 252, 0.58)",
      chipText: "#f3e8ff",
      hubCount,
      agentCount,
      facilityCount,
      routeCount,
      fragmentCount,
      weightedScore,
    };
  }

  if (hubCount <= 1 && agentCount <= 2 && routeCount === 0 && weightedScore <= 9.5) {
    return {
      stage: "pioneer",
      label: isZh ? "开拓初期" : "Pioneer",
      shortLabel: isZh ? "开拓" : "Pioneer",
      upperLabel: isZh ? "开拓初期" : "PIONEER",
      accentColor: "#38bdf8",
      chipBg: "rgba(10, 38, 58, 0.88)",
      chipBorder: "rgba(56, 189, 248, 0.58)",
      chipText: "#bae6fd",
      hubCount,
      agentCount,
      facilityCount,
      routeCount,
      fragmentCount,
      weightedScore,
    };
  }

  return {
    stage: "industrial",
    label: isZh ? "工业扩张" : "Industrial",
    shortLabel: isZh ? "工业" : "Industrial",
    upperLabel: isZh ? "工业扩张" : "INDUSTRIAL",
    accentColor: "#34d399",
    chipBg: "rgba(8, 38, 30, 0.88)",
    chipBorder: "rgba(52, 211, 153, 0.54)",
    chipText: "#a7f3d0",
    hubCount,
    agentCount,
    facilityCount,
    routeCount,
    fragmentCount,
    weightedScore,
  };
}

export function resolveStageAwareDensityPlan(
  renderState,
  cameraState,
  densityMode = "auto",
  isZh = false,
) {
  const base = resolveZoomInformationDensityBudget(cameraState, densityMode);
  const profile = resolveSemanticZoomProfile(cameraState);
  const stageInfo = resolveWorldDevelopmentStage(renderState, isZh);
  const mode = normalizeDensityMode(densityMode);
  const isAuto = mode === "auto";
  const isPioneer = stageInfo.stage === "pioneer" && (stageInfo.hubCount + stageInfo.agentCount) > 0;
  const isIndustrial = stageInfo.stage === "industrial";
  const isMetropolis = stageInfo.stage === "metropolis";

  const pioneerAutoEnriched = isAuto && isPioneer && profile.zoom >= 0.85;
  const useUnifiedPlaques = base.useUnifiedPlaques || pioneerAutoEnriched;

  const cinematicMode = isCinematicFocusModeActive(renderState);

  // Midgame Industrial Focal Spotlight (118% - 154% upper-Tactical transition)
  // OR Cinematic Hero Narrative Spotlight (>= 85% across Industrial & Metropolis):
  // Promotes the Selected/Hovered entity and Active Command Hero Rover to 2-row
  // glassmorphic avionics plaques so the protagonist shines on stage!
  const cinematicHeroSpotlight = isAuto
    && cinematicMode
    && !useUnifiedPlaques
    && profile.zoom >= 0.85;
  const industrialFocalSpotlight = (
    isAuto
    && isIndustrial
    && !useUnifiedPlaques
    && profile.zoom >= 1.18
    && profile.zoom < 1.55
  ) || cinematicHeroSpotlight;

  // Late Metropolis Orbital Constellation (< 82% Macro zoom in Auto mode):
  const macroConstellationMode = isAuto && isMetropolis && profile.isMacro;
  const cinematicQuietPeriphery = isAuto && cinematicMode && !profile.isCloseUp;

  const metropolisOverview = isMetropolis && !profile.isCloseUp && !base.isRich;
  const integrateMacroHubVitals = base.integrateMacroHubVitals || (isAuto && metropolisOverview);
  const showNominalDepotCapPills = base.showNominalDepotCapPills
    && !(isAuto && metropolisOverview)
    && !cinematicQuietPeriphery;
  const showNominalCorridorPills = base.showNominalCorridorPills && !cinematicQuietPeriphery;
  const foldCoLocatedSquadrons = isMetropolis && !profile.isCloseUp && !base.isRich;
  const compactWingmanPlaques = isAuto && isMetropolis && profile.isCloseUp && profile.zoom < 2.9;
  const calmUnselectedSecondaryPills = (isAuto && metropolisOverview) || (cinematicQuietPeriphery && isMetropolis);
  const calmStormExposureMidpointPills = (isAuto && metropolisOverview) || cinematicQuietPeriphery;
  const ultraBlueprintExtendedTelemetry = profile.zoom >= 2.85 && !base.isClean;
  const arterialRouteHierarchy = isMetropolis && !base.isRich;

  return {
    ...base,
    stage: stageInfo.stage,
    stageInfo,
    pioneerAutoEnriched,
    showPioneerPolarSurveyRose: isPioneer && profile.zoom >= 0.85,
    cinematicMode,
    cinematicHeroSpotlight,
    cinematicQuietPeriphery,
    industrialFocalSpotlight,
    macroConstellationMode,
    useUnifiedPlaques,
    integrateMacroHubVitals,
    showNominalDepotCapPills,
    showNominalCorridorPills,
    suppressVisibleEndpointTetherPills: useUnifiedPlaques,
    foldCoLocatedSquadrons,
    compactWingmanPlaques,
    calmUnselectedSecondaryPills,
    calmStormExposureMidpointPills,
    ultraBlueprintExtendedTelemetry,
    arterialRouteHierarchy,
    showTacticalDepotGraduations: pioneerAutoEnriched,
    maxOffscreenWayfinders: base.isClean
      ? 1
      : (isAuto && metropolisOverview ? 2 : base.maxOffscreenWayfinders),
  };
}

export function isEntityInFocalSpotlight(
  kind,
  id,
  renderState,
  hoverSelection = null,
  stagePlan = null,
) {
  if (!stagePlan?.industrialFocalSpotlight || !id) return false;
  const sel = renderState?.selection;
  if (pixelWorldSelectionMatches(sel, kind, id)) return true;
  if (pixelWorldSelectionMatches(hoverSelection, kind, id)) return true;
  if (kind === "agent") {
    const activeId = renderState?.commercial_surface?.active_agent_id;
    if (activeId && activeId === id) return true;
  }
  return false;
}

export function shouldCondenseMacroSatelliteHub(
  location,
  renderState,
  hoverSelection,
  stagePlan,
  depotInfo = null,
) {
  if (!stagePlan?.macroConstellationMode || !location) return false;
  const sel = renderState?.selection;
  if (sel?.kind === "location" && sel?.id === location.id) return false;
  if (hoverSelection?.kind === "location" && hoverSelection?.id === location.id) return false;
  if (location.marker_role === "primary_hub") return false;
  if (depotInfo?.degraded) return false;
  return depotInfo?.pct !== null && Number.isFinite(depotInfo?.pct);
}

export function shouldSilenceMacroSatellitePatrolPill(
  agent,
  sqEntry,
  renderState,
  hoverSelection,
  stagePlan,
) {
  const quietMode = stagePlan?.macroConstellationMode
    || (stagePlan?.cinematicQuietPeriphery && stagePlan?.stage === "metropolis");
  if (!quietMode || !agent) return false;
  const sel = renderState?.selection;
  if (sel?.kind === "agent" && sel?.id === agent.id) return false;
  if (hoverSelection?.kind === "agent" && hoverSelection?.id === agent.id) return false;
  if ((sqEntry?.wingmanCount || 0) > 0) return false;
  const health = resolveAgentOperationalHealth(agent, renderState);
  if (health.isActiveCommand || health.atDegradedDepot) return false;
  return true;
}

function scoreAgentSquadronLeadPriority(agent, index, renderState, hoverSelection) {
  const sel = renderState?.selection;
  if (sel?.kind === "agent" && sel?.id === agent.id) return 1000 - index;
  if (hoverSelection?.kind === "agent" && hoverSelection?.id === agent.id) return 900 - index;
  const health = resolveAgentOperationalHealth(agent, renderState);
  let score = 100 - index;
  if (health.isActiveCommand) score += 500;
  if (health.atDegradedDepot) score += 220;
  return score;
}

export function computeMetropolisAgentSquadrons(
  renderState,
  width,
  height,
  cameraState,
  hoverSelection = null,
  options = {},
) {
  const agents = renderState?.agents || [];
  const bounds = renderState?.world_bounds;
  const foldActive = options.foldActive === true;
  const compactWingmanActive = options.compactWingmanActive === true;
  const byAgentId = new Map();
  if (!bounds || agents.length < 2) {
    for (const [idx, ag] of agents.entries()) {
      byAgentId.set(ag.id, {
        agent: ag,
        index: idx,
        isLead: true,
        isFoldedWingman: false,
        isCompactWingman: false,
        wingmanCount: 0,
        leadPoint: null,
        localApronPeers: 1,
      });
    }
    return { byAgentId, squadronCount: 0, foldedWingmanCount: 0, compactWingmanCount: 0 };
  }

  const sel = renderState?.selection;
  const projected = agents.map((agent, index) => ({
    agent,
    index,
    pt: toCanvasPoint(agent.pos, bounds, width, height, cameraState),
    isFocused: (sel?.kind === "agent" && sel?.id === agent.id)
      || (hoverSelection?.kind === "agent" && hoverSelection?.id === agent.id),
    priority: scoreAgentSquadronLeadPriority(agent, index, renderState, hoverSelection),
  }));

  if (foldActive) {
    const sorted = [...projected].sort((a, b) => b.priority - a.priority);
    const assigned = new Set();
    let squadronCount = 0;
    let foldedWingmanCount = 0;

    for (const lead of sorted) {
      if (assigned.has(lead.agent.id) || !lead.pt) continue;
      assigned.add(lead.agent.id);
      const wingmen = [];

      for (const cand of sorted) {
        if (assigned.has(cand.agent.id) || !cand.pt || cand.isFocused) continue;
        const distPx = Math.hypot(cand.pt.x - lead.pt.x, cand.pt.y - lead.pt.y);
        const sameHub = Boolean(
          lead.agent.location_id
          && cand.agent.location_id
          && lead.agent.location_id === cand.agent.location_id,
        );
        if (distPx <= (sameHub ? 120 : 64)) {
          assigned.add(cand.agent.id);
          wingmen.push(cand);
        }
      }

      if (wingmen.length > 0) squadronCount += 1;
      foldedWingmanCount += wingmen.length;

      byAgentId.set(lead.agent.id, {
        agent: lead.agent,
        index: lead.index,
        isLead: true,
        isFoldedWingman: false,
        isCompactWingman: false,
        wingmanCount: wingmen.length,
        leadPoint: lead.pt,
        localApronPeers: 1 + wingmen.length,
      });

      for (const w of wingmen) {
        byAgentId.set(w.agent.id, {
          agent: w.agent,
          index: w.index,
          isLead: false,
          isFoldedWingman: true,
          isCompactWingman: false,
          wingmanCount: 0,
          leadId: lead.agent.id,
          leadPoint: lead.pt,
          localApronPeers: 1 + wingmen.length,
        });
      }
    }

    for (const p of projected) {
      if (!byAgentId.has(p.agent.id)) {
        byAgentId.set(p.agent.id, {
          agent: p.agent,
          index: p.index,
          isLead: true,
          isFoldedWingman: false,
          isCompactWingman: false,
          wingmanCount: 0,
          leadPoint: p.pt,
          localApronPeers: 1,
        });
      }
    }
    return { byAgentId, squadronCount, foldedWingmanCount, compactWingmanCount: 0 };
  }

  let compactWingmanCount = 0;
  if (compactWingmanActive) {
    const apronRadiusPx = 195;
    for (const item of projected) {
      if (!item.pt) {
        byAgentId.set(item.agent.id, {
          agent: item.agent,
          index: item.index,
          isLead: true,
          isFoldedWingman: false,
          isCompactWingman: false,
          wingmanCount: 0,
          leadPoint: null,
          localApronPeers: 1,
        });
        continue;
      }
      const peers = projected.filter((other) => {
        if (!other.pt) return false;
        const sameHub = Boolean(
          item.agent.location_id
          && other.agent.location_id
          && item.agent.location_id === other.agent.location_id,
        );
        const d = Math.hypot(other.pt.x - item.pt.x, other.pt.y - item.pt.y);
        return sameHub ? d <= apronRadiusPx * 1.25 : d <= apronRadiusPx;
      });
      const highestPeer = [...peers].sort((a, b) => b.priority - a.priority)[0];
      const isLeadOrFocused = item.isFocused || highestPeer?.agent.id === item.agent.id;
      const isCompact = peers.length >= 3 && !isLeadOrFocused;
      if (isCompact) compactWingmanCount += 1;
      byAgentId.set(item.agent.id, {
        agent: item.agent,
        index: item.index,
        isLead: isLeadOrFocused,
        isFoldedWingman: false,
        isCompactWingman: isCompact,
        wingmanCount: 0,
        leadPoint: highestPeer?.pt || item.pt,
        localApronPeers: peers.length,
      });
    }
    return { byAgentId, squadronCount: 0, foldedWingmanCount: 0, compactWingmanCount };
  }

  for (const item of projected) {
    byAgentId.set(item.agent.id, {
      agent: item.agent,
      index: item.index,
      isLead: true,
      isFoldedWingman: false,
      isCompactWingman: false,
      wingmanCount: 0,
      leadPoint: item.pt,
      localApronPeers: 1,
    });
  }
  return { byAgentId, squadronCount: 0, foldedWingmanCount: 0, compactWingmanCount: 0 };
}

export function formatSquadronLeadLabel(agentLabel, wingmanCount, isZh) {
  if (!(wingmanCount > 0)) return agentLabel;
  return isZh
    ? `${agentLabel} · +${wingmanCount} 编队`
    : `${agentLabel} · +${wingmanCount} Fleet`;
}

export function drawFoldedSquadronWingmanPip(
  context,
  agent,
  point,
  leadPoint,
  renderState,
) {
  if (!point) return;
  const role = classifyAgentChassisRole(agent, renderState);
  const health = resolveAgentOperationalHealth(agent, renderState);

  if (
    leadPoint
    && typeof context.moveTo === "function"
    && typeof context.lineTo === "function"
    && typeof context.stroke === "function"
  ) {
    const dist = Math.hypot(leadPoint.x - point.x, leadPoint.y - point.y);
    if (dist >= 10 && dist <= 110) {
      if (typeof context.save === "function") context.save();
      if (typeof context.setLineDash === "function") context.setLineDash([2.5, 3.5]);
      context.beginPath();
      context.moveTo(point.x, point.y);
      context.lineTo(leadPoint.x, leadPoint.y);
      context.strokeStyle = "rgba(125, 211, 252, 0.34)";
      context.lineWidth = 1.1;
      context.stroke();
      if (typeof context.restore === "function") context.restore();
    }
  }

  const r = 5.2;
  const fill = health.atDegradedDepot
    ? "#fb923c"
    : role === "hauler"
      ? "#3b82f6"
      : role === "scout"
        ? "#22d3ee"
        : "#60a5fa";

  context.fillStyle = "rgba(3, 8, 16, 0.84)";
  context.fillRect(Math.round(point.x - r), Math.round(point.y - r + 1), Math.round(r * 2), Math.round(r * 2));

  if (typeof context.moveTo === "function" && typeof context.lineTo === "function" && typeof context.fill === "function") {
    context.beginPath();
    context.moveTo(point.x, point.y - r);
    context.lineTo(point.x + r, point.y);
    context.lineTo(point.x, point.y + r);
    context.lineTo(point.x - r, point.y);
    if (typeof context.closePath === "function") context.closePath();
    context.fillStyle = fill;
    context.fill();
    context.strokeStyle = "#e0f2fe";
    context.lineWidth = 1.15;
    context.stroke();
  } else {
    context.fillStyle = fill;
    context.fillRect(Math.round(point.x - 4), Math.round(point.y - 4), 8, 8);
  }
}

export function drawStageAwareMicroDepotHalos(
  context,
  renderState,
  width,
  height,
  cameraState,
  animationMs,
  isZh,
  zoomProfile,
  stagePlan,
  drawPillLabelFn,
  hoverSelection = null,
) {
  const bounds = renderState?.world_bounds;
  if (!bounds || typeof context.arc !== "function") return;
  const focusActive = typeof document !== "undefined"
    && document.body?.classList?.contains?.("pixel-world-focus-active") === true;
  const gradProfile = stagePlan?.showTacticalDepotGraduations
    ? { ...zoomProfile, isCloseUp: true }
    : zoomProfile;
  const sel = renderState?.selection;

  for (const [idx, depot] of (renderState.micro_depot_facilities || []).entries()) {
    const pt = toCanvasPoint(depot.pos, bounds, width, height, cameraState);
    if (!pt) continue;
    if (classifyMicroDepotVisualStatus(depot) === "unknown") {
      const locId = depot.location_id || depot.locationId || null;
      const hi = Boolean(locId && ((sel?.kind === "location" && sel?.id === locId) || (hoverSelection?.kind === "location" && hoverSelection?.id === locId)));
      drawUnknownMicroDepotGlyph(context, pt, hi);
      continue;
    }
    const radiusCm = Number(depot.service_radius_cm ?? depot.serviceRadiusCm) || 600000;
    const radiusPx = computeWorldProjectedRadiusPx(depot.pos, radiusCm, bounds, width, height, cameraState);
    const rem = Number(depot.throughput_remaining_units ?? depot.throughputRemainingUnits);
    const lim = Number(depot.throughput_limit_units_per_epoch ?? depot.throughputLimitUnitsPerEpoch);
    const pct = Number.isFinite(rem) && Number.isFinite(lim) && lim > 0
      ? clamp(Math.round((rem / lim) * 100), 0, 100)
      : null;
    const unpaid = (depot.upkeep_paid ?? depot.upkeepPaid) === false;
    const degraded = String(depot.status || "").toLowerCase() === "degraded" || unpaid || (pct !== null && pct < 30);
    const locId = depot.location_id || depot.locationId || null;
    const isHubSelected = Boolean(locId && sel?.kind === "location" && sel?.id === locId);

    // Orbital Constellation Mode (< 82% Macro in Metropolis):
    // Dissolve healthy non-selected overlapping dashed depot rings into soft territory glow pools,
    // keeping crisp dashed perimeter rings ONLY on degraded crisis hubs and the selected hub!
    if (stagePlan?.macroConstellationMode && !degraded && !isHubSelected) {
      context.beginPath();
      context.arc(pt.x, pt.y, radiusPx, 0, Math.PI * 2);
      context.fillStyle = "rgba(52, 211, 153, 0.024)";
      if (typeof context.fill === "function") context.fill();
      continue;
    }

    const calmHealthyHalo = stagePlan?.stage === "metropolis" && !zoomProfile.isCloseUp && !degraded;

    if (typeof context.save === "function") context.save();
    if (typeof context.setLineDash === "function") context.setLineDash(calmHealthyHalo ? [4, 6] : [5, 4]);
    context.beginPath();
    context.arc(pt.x, pt.y, radiusPx, 0, Math.PI * 2);
    context.fillStyle = degraded
      ? "rgba(245, 158, 11, 0.068)"
      : (calmHealthyHalo ? "rgba(52, 211, 153, 0.028)" : "rgba(52, 211, 153, 0.052)");
    if (typeof context.fill === "function") context.fill();
    context.strokeStyle = degraded
      ? "rgba(251, 146, 60, 0.5)"
      : (calmHealthyHalo ? "rgba(110, 231, 183, 0.22)" : "rgba(110, 231, 183, 0.34)");
    context.lineWidth = degraded ? 1.4 : (calmHealthyHalo ? 1.0 : 1.25);
    context.stroke();
    if (typeof context.restore === "function") context.restore();

    drawDepotRangeGraduations(context, pt, radiusPx, degraded, gradProfile);

    const sweepAngle = (((animationMs / 4200) + idx * 0.45) % 1) * Math.PI * 2 - Math.PI * 0.65;
    context.beginPath();
    context.arc(pt.x, pt.y, radiusPx, sweepAngle, sweepAngle + 0.52);
    context.strokeStyle = degraded
      ? "rgba(251, 191, 36, 0.76)"
      : (calmHealthyHalo ? "rgba(110, 231, 183, 0.42)" : "rgba(110, 231, 183, 0.66)");
    context.lineWidth = degraded ? 2.2 : (calmHealthyHalo ? 1.6 : 2.0);
    context.stroke();

    const rightLimit = resolveCanvasRightSafeLimit(width);
    const gaugeAnchor = resolveDepotPerimeterGaugeAnchor(
      pt,
      radiusPx,
      width,
      height,
      rightLimit,
      focusActive ? 132 : 104,
    );

    const hubAlreadyShowsTwoRowPlaque = Boolean(
      locId && (
        stagePlan?.useUnifiedPlaques
        || isEntityInFocalSpotlight("location", locId, renderState, hoverSelection, stagePlan)
      ),
    );

    // When a hub already displays a 2-Row Avionics Plaque (which includes capacity % + rem/lim + LED meter),
    // replace the redundant heavy top `Cap ...` box with a whisper-clean diegetic perimeter range arc badge!
    if (
      !zoomProfile.isMacro
      && hubAlreadyShowsTwoRowPlaque
      && gaugeAnchor
      && isCanvasEntityWithinVisibleStage(pt, width, height, rightLimit)
    ) {
      drawDiegeticPerimeterRangeArcBadge(context, gaugeAnchor, radiusCm, isZh);
      continue;
    }

    const showHaloCapPill = !zoomProfile.isMacro && !stagePlan?.isClean && (
      degraded
      || (!stagePlan?.integrateMacroHubVitals && stagePlan?.showNominalDepotCapPills)
    );

    if (
      pct !== null
      && gaugeAnchor
      && showHaloCapPill
      && typeof drawPillLabelFn === "function"
      && isCanvasEntityWithinVisibleStage(pt, width, height, rightLimit)
    ) {
      const radiusKm = (radiusCm / 100_000).toFixed(1).replace(/\.0$/, "");
      const showRangeSuffix = zoomProfile.isCloseUp || stagePlan?.showTacticalDepotGraduations;
      const rangeSuffix = showRangeSuffix ? ` · R ${radiusKm} km` : "";
      const capText = isZh
        ? `${degraded ? "⚠ " : ""}储运 ${pct}%${unpaid ? "·欠费" : ""}${rangeSuffix}`
        : `${degraded ? "! " : ""}Cap ${pct}%${unpaid ? "·unpaid" : ""}${rangeSuffix}`;
      const capSlot = drawPillLabelFn(context, capText, gaugeAnchor.x, gaugeAnchor.y, {
        borderColor: degraded ? "rgba(251, 146, 60, 0.78)" : "rgba(52, 211, 153, 0.62)",
        textColor: degraded ? "#fed7aa" : "#a7f3d0",
        bgColor: degraded ? "rgba(42, 20, 10, 0.92)" : "rgba(8, 26, 22, 0.88)",
      });
      const barW = 46;
      const barLeft = Math.round((capSlot?.centerX ?? gaugeAnchor.x) - barW / 2);
      const barTop = Math.round((capSlot?.top ?? gaugeAnchor.y) + zoomProfile.pillBoxH + 1.5);
      context.fillStyle = "rgba(15, 23, 30, 0.9)";
      context.fillRect(barLeft, barTop, barW, 3.5);
      context.fillStyle = degraded ? "#fb923c" : "#34d399";
      context.fillRect(barLeft, barTop, Math.max(3, Math.round((barW * pct) / 100)), 3.5);
    }
  }
}

function isPrimaryArterialRoute(link, renderState, blocked, degraded) {
  if (blocked || degraded) return true;
  if ((Number(link?.emphasis) || 0) >= 0.84) return true;
  const locs = renderState?.locations || [];
  const src = locs.find((l) => l?.id === link?.source_location_id);
  const dst = locs.find((l) => l?.id === link?.target_location_id);
  return src?.marker_role === "primary_hub" && dst?.marker_role === "primary_hub";
}

export function drawStageAwareSupplyRoutes(
  context,
  renderState,
  width,
  height,
  cameraState,
  animationMs,
  hoverSelection,
  isZh,
  zoomProfile,
  stagePlan,
  drawPillLabelFn,
) {
  const bounds = renderState?.world_bounds;
  if (!bounds) return;
  const sel = renderState.selection;
  const activeRef = hoverSelection || sel;
  const arterialHierarchy = stagePlan?.arterialRouteHierarchy === true;

  for (const link of (renderState.links || []).slice(0, 16)) {
    const fromPt = toCanvasPoint(link.from, bounds, width, height, cameraState);
    const toPt = toCanvasPoint(link.to, bounds, width, height, cameraState);
    if (!fromPt || !toPt) continue;

    const matchesRef = (ref) => Boolean(
      ref && (
        (ref.kind === "agent" && (link.agent_id === ref.id || link.source_agent_id === ref.id || link.target_agent_id === ref.id))
        || (ref.kind === "location" && (link.source_location_id === ref.id || link.target_location_id === ref.id || link.location_id === ref.id))
      ),
    );
    const isRouteHovered = hoverSelection?.kind === "route" && hoverSelection.id === link.id;
    const associated = isRouteHovered || matchesRef(sel) || matchesRef(activeRef);
    const status = String(link.status || "").toLowerCase();
    const blocked = status === "blocked";
    const endpointHealth = resolveCorridorEndpointHealth(link, renderState);
    const degraded = status === "degraded" || (!blocked && endpointHealth.endpointDegraded);
    const isArterial = !arterialHierarchy || isPrimaryArterialRoute(link, renderState, blocked, degraded) || isRouteHovered;
    const isSecondaryFeeder = arterialHierarchy && !isArterial;

    if (isArterial) {
      drawLuminousArterialFilament(context, fromPt, toPt, {
        blocked,
        degraded,
        associated,
        isMacroConstellation: stagePlan?.macroConstellationMode === true,
        animationMs,
      });
    }

    if (endpointHealth.slagSubgrade && !isSecondaryFeeder && !zoomProfile.isMacro) {
      drawSlagSubgradeSleepers(context, fromPt, toPt, associated, degraded, blocked);
    }
    if (!isSecondaryFeeder || zoomProfile.isCloseUp) {
      drawDualRailCorridorGuide(context, fromPt, toPt, {
        blocked,
        degraded,
        associated: associated && !isSecondaryFeeder,
        animationMs,
        spriteScale: zoomProfile.spriteScale,
      });
    }

    context.beginPath();
    context.moveTo(fromPt.x, fromPt.y);
    context.lineTo(toPt.x, toPt.y);
    context.strokeStyle = blocked
      ? "rgba(248, 113, 113, 0.24)"
      : degraded
        ? "rgba(251, 146, 60, 0.24)"
        : isSecondaryFeeder
          ? (associated ? "rgba(94, 234, 212, 0.13)" : "rgba(110, 231, 183, 0.07)")
          : (associated ? "rgba(244, 193, 93, 0.24)" : "rgba(110, 231, 183, 0.15)");
    context.lineWidth = blocked || degraded
      ? 6.5
      : isSecondaryFeeder
        ? 2.6
        : (associated ? 6.2 : 4.2);
    context.stroke();

    if (typeof context.save === "function") context.save();
    if (typeof context.setLineDash === "function") {
      context.setLineDash(blocked ? [4, 5] : isSecondaryFeeder ? [4, 6] : [7, 5]);
      if (!blocked && typeof context.lineDashOffset === "number") {
        context.lineDashOffset = -((animationMs / (degraded ? 95 : isSecondaryFeeder ? 80 : 55)) % 12);
      }
    }
    context.beginPath();
    context.moveTo(fromPt.x, fromPt.y);
    context.lineTo(toPt.x, toPt.y);
    context.strokeStyle = blocked
      ? "rgba(248, 113, 113, 0.92)"
      : degraded
        ? "rgba(251, 146, 60, 0.92)"
        : isSecondaryFeeder
          ? (associated ? "rgba(110, 231, 183, 0.52)" : "rgba(110, 231, 183, 0.36)")
          : (associated ? "rgba(250, 204, 21, 0.92)" : "rgba(110, 231, 183, 0.76)");
    context.lineWidth = blocked || degraded
      ? 2.25
      : isSecondaryFeeder
        ? 1.15
        : (associated ? 2.25 : 1.75);
    context.stroke();
    if (typeof context.restore === "function") context.restore();

    const midX = (fromPt.x + toPt.x) / 2;
    const midY = (fromPt.y + toPt.y) / 2;
    const angle = Math.atan2(toPt.y - fromPt.y, toPt.x - fromPt.x);
    const cos = Math.cos(angle);
    const sin = Math.sin(angle);
    const size = isSecondaryFeeder ? 4.4 : 6;
    context.strokeStyle = blocked
      ? "#fecaca"
      : degraded
        ? "#fed7aa"
        : isSecondaryFeeder
          ? "rgba(167, 243, 208, 0.68)"
          : (associated ? "#fef08a" : "#a7f3d0");
    context.lineWidth = isSecondaryFeeder ? 1.4 : 2;
    context.beginPath();
    context.moveTo(midX - cos * size - sin * (size * 0.7), midY - sin * size + cos * (size * 0.7));
    context.lineTo(midX + cos * 2, midY + sin * 2);
    context.lineTo(midX - cos * size + sin * (size * 0.7), midY - sin * size - cos * (size * 0.7));
    context.stroke();

    const routeCount = (renderState.links || []).length;
    const showNominalCorridorPill = stagePlan?.showNominalCorridorPills
      && routeCount <= 4
      && Math.hypot(toPt.x - fromPt.x, toPt.y - fromPt.y) >= 135;
    const allowAssociatedNominalPill = stagePlan?.showNominalCorridorPills
      && (isRouteHovered || (!arterialHierarchy && associated && !stagePlan?.industrialFocalSpotlight));

    if (
      typeof drawPillLabelFn === "function"
      && (blocked || degraded || allowAssociatedNominalPill || showNominalCorridorPill)
    ) {
      const distText = formatWorldRouteDistanceKm(link.from, link.to);
      const pctSegment = endpointHealth.worstPct !== null ? `${endpointHealth.worstPct}%` : "";
      const hazardPrefix = blocked
        ? (isZh ? "⚠ 阻塞" : "! Blocked")
        : degraded
          ? (isZh ? "⚠ 限流" : "! Degraded")
          : (showNominalCorridorPill && !associated ? (isZh ? "✓ 畅通" : "✓ Flow") : "");
      const callout = [hazardPrefix, pctSegment, distText].filter(Boolean).join(" · ");
      const rightLimit = resolveCanvasRightSafeLimit(width);
      if (callout && isCanvasEntityWithinVisibleStage({ x: midX, y: midY }, width, height, rightLimit)) {
        let pillY = midY - 24;
        for (const agent of renderState.agents || []) {
          const apt = toCanvasPoint(agent.pos, bounds, width, height, cameraState);
          if (apt && Math.abs(apt.x - midX) < 82 && Math.abs((apt.y - 28) - pillY) < 20) {
            pillY = Math.min(pillY, apt.y - 50);
          }
        }
        const estHalfW = Math.ceil(callout.length * (isZh ? 5.6 : 4.2) + 12);
        const safeMidX = clamp(midX, estHalfW + 10, Math.max(estHalfW + 10, rightLimit - estHalfW - 4));
        drawPillLabelFn(context, callout, safeMidX, pillY, {
          borderColor: blocked
            ? "rgba(248, 113, 113, 0.82)"
            : degraded
              ? "rgba(251, 146, 60, 0.82)"
              : (associated ? "rgba(250, 204, 21, 0.7)" : "rgba(52, 211, 153, 0.68)"),
          textColor: blocked ? "#fecaca" : degraded ? "#fed7aa" : (associated ? "#fef3c7" : "#a7f3d0"),
          bgColor: blocked
            ? "rgba(54, 14, 18, 0.92)"
            : degraded
              ? "rgba(45, 21, 10, 0.92)"
              : (associated ? "rgba(24, 26, 14, 0.92)" : "rgba(7, 26, 22, 0.9)"),
        });
      }
    }
  }
  drawActiveRelayCorridorArrows(context, renderState, (pos) => toCanvasPoint(pos, bounds, width, height, cameraState));
}
