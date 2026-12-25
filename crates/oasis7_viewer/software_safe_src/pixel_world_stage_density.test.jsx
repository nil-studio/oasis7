import { cleanup, render } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import { syncGameplayBeaconsCrisesCallsign } from "./pixel_world_beacons_crises.js";
import { drawTacticalScaleRuler } from "./pixel_world_canvas_topology.js";
import {
  describeDensityModeBadge,
  drawUnifiedEntityTelemetryPlaques,
} from "./pixel_world_info_density.js";
import { PixelWorldTacticalRadar } from "./pixel_world_radar_minimap.jsx";
import {
  computeMetropolisAgentSquadrons,
  drawStageAwareMicroDepotHalos,
  drawStageAwareSupplyRoutes,
  formatSquadronLeadLabel,
  resolveStageAwareDensityPlan,
  resolveWorldDevelopmentStage,
} from "./pixel_world_stage_density.js";
import {
  isPointOccludedByDomHud,
  seedDomHudPillObstacles,
} from "./pixel_world_zoom_lod.js";

function createRecordingCanvasContext() {
  const texts = [];
  const rects = [];
  return {
    texts,
    rects,
    fillStyle: "",
    strokeStyle: "",
    lineWidth: 1,
    lineDashOffset: 0,
    font: "",
    textAlign: "left",
    textBaseline: "alphabetic",
    globalAlpha: 1,
    clearRect() {},
    save() {},
    restore() {},
    translate() {},
    scale() {},
    setLineDash() {},
    beginPath() {},
    closePath() {},
    moveTo() {},
    lineTo() {},
    quadraticCurveTo() {},
    arc() {},
    fill() {},
    stroke() {},
    fillRect(x, y, w, h) {
      rects.push({ x, y, w, h });
    },
    strokeRect() {},
    measureText(s) {
      return { width: String(s || "").length * 6.2 };
    },
    fillText(text, x, y) {
      texts.push({ text: String(text), x, y });
    },
    createLinearGradient() {
      return { addColorStop() {} };
    },
    createRadialGradient() {
      return { addColorStop() {} };
    },
  };
}

function buildPioneerRenderState() {
  return {
    world_bounds: { width_cm: 10_000_000, depth_cm: 5_000_000 },
    selection: { kind: "agent", id: "agent-0" },
    locations: [
      {
        id: "loc-0",
        name: "Aurora Pioneer Outpost",
        marker_role: "primary_hub",
        unrevealed_subsurface_layer: true,
        pos: { x_cm: 4_800_000, y_cm: 2_200_000, z_cm: 0 },
        resources: { iron_ingot: 12, water_ice: 18, electricity: 36 },
      },
    ],
    agents: [
      {
        id: "agent-0",
        name: "Pioneer Rover 0",
        location_id: "loc-0",
        pos: { x_cm: 5_560_000, y_cm: 1_840_000, z_cm: 0 },
        resources: { electricity: 48, repair_kit: 2, iron_ingot: 6 },
      },
    ],
    module_visual_entities: [
      {
        id: "mod-power-0",
        kind: "radiation_power",
        label: "Starter Solar Wing",
        location_id: "loc-0",
        pos: { x_cm: 4_120_000, y_cm: 2_680_000, z_cm: 0 },
      },
    ],
    micro_depot_facilities: [
      {
        facility_id: "dep-0",
        location_id: "loc-0",
        status: "active",
        service_radius_cm: 860_000,
        throughput_remaining_units: 15,
        throughput_limit_units_per_epoch: 16,
        upkeep_paid: true,
        pos: { x_cm: 4_800_000, y_cm: 2_200_000, z_cm: 0 },
      },
    ],
    fragment_terrain: [
      {
        id: "frag-1",
        location_id: "loc-0",
        dominant_compound: "iron_nickel_alloy",
        footprint_cm: 460_000,
        pos: { x_cm: 3_920_000, y_cm: 1_620_000, z_cm: 0 },
      },
    ],
    links: [],
  };
}

function buildMetropolisRenderState() {
  const locations = Array.from({ length: 8 }, (_, idx) => ({
    id: `loc-${idx}`,
    name: idx === 0 ? "North Citadel Refinery" : `Sector Hub ${idx}`,
    marker_role: idx <= 1 ? "primary_hub" : "logic_anchor",
    pos: {
      x_cm: idx === 0 ? 4_400_000 : 1_600_000 + idx * 950_000,
      y_cm: idx === 0 ? 2_450_000 : 1_400_000 + ((idx * 1_100_000) % 2_600_000),
      z_cm: 0,
    },
    resources: { iron_ingot: 64, electricity: 80 },
  }));
  const agents = [
    { id: "agent-0", name: "Flagship Inspector 0", location_id: "loc-0", pos: { x_cm: 4_720_000, y_cm: 2_220_000, z_cm: 0 }, resources: { electricity: 68, repair_kit: 6, iron_ingot: 18 } },
    { id: "agent-1", name: "Heavy Hauler 1", location_id: "loc-0", pos: { x_cm: 4_560_000, y_cm: 2_630_000, z_cm: 0 }, resources: { electricity: 44, alloy_plate: 26 } },
    { id: "agent-2", name: "Smelter Feeder 2", location_id: "loc-0", pos: { x_cm: 4_220_000, y_cm: 2_280_000, z_cm: 0 }, resources: { electricity: 39, iron_ingot: 24 } },
    { id: "agent-3", name: "Core Scout 3", location_id: "loc-0", pos: { x_cm: 4_180_000, y_cm: 2_640_000, z_cm: 0 }, resources: { electricity: 51, rare_earth_oxide: 9 } },
    ...Array.from({ length: 5 }, (_, i) => ({
      id: `agent-${i + 4}`,
      name: `Patrol Rover ${i + 4}`,
      location_id: `loc-${i + 2}`,
      pos: { x_cm: 2_000_000 + i * 1_450_000, y_cm: 3_600_000, z_cm: 0 },
      resources: { electricity: 50 },
    })),
  ];
  return {
    world_bounds: { width_cm: 10_000_000, depth_cm: 5_000_000 },
    selection: { kind: "location", id: "loc-0" },
    commercial_surface: { active_agent_id: "agent-0" },
    locations,
    agents,
    module_visual_entities: [
      { id: "mod-0", kind: "factory", label: "Citadel Arc Smelter 1", location_id: "loc-0", pos: { x_cm: 4_980_000, y_cm: 1_920_000, z_cm: 0 } },
    ],
    micro_depot_facilities: [
      { facility_id: "dep-0", location_id: "loc-0", status: "active", service_radius_cm: 850_000, throughput_remaining_units: 14, throughput_limit_units_per_epoch: 16, upkeep_paid: true, pos: locations[0].pos },
      { facility_id: "dep-2", location_id: "loc-2", status: "degraded", service_radius_cm: 680_000, throughput_remaining_units: 3, throughput_limit_units_per_epoch: 16, upkeep_paid: false, pos: locations[2].pos },
    ],
    fragment_terrain: [],
    links: [
      { id: "rt-arterial", status: "active", source_location_id: "loc-0", target_location_id: "loc-1", from: locations[0].pos, to: locations[1].pos, emphasis: 0.95 },
      { id: "rt-degraded", status: "degraded", source_location_id: "loc-1", target_location_id: "loc-2", from: locations[1].pos, to: locations[2].pos, emphasis: 0.88 },
      { id: "rt-feeder-1", status: "active", source_location_id: "loc-3", target_location_id: "loc-0", from: locations[3].pos, to: locations[0].pos, emphasis: 0.7 },
      { id: "rt-feeder-2", status: "active", source_location_id: "loc-4", target_location_id: "loc-0", from: locations[4].pos, to: locations[0].pos, emphasis: 0.7 },
      { id: "rt-feeder-3", status: "active", source_location_id: "loc-5", target_location_id: "loc-0", from: locations[5].pos, to: locations[0].pos, emphasis: 0.68 },
    ],
  };
}

describe("Round 30 development-stage-aware (Pioneer / Industrial / Metropolis) & post-zoom progressive information density", () => {
  afterEach(() => {
    cleanup();
    syncGameplayBeaconsCrisesCallsign({});
    vi.restoreAllMocks();
  });

  it("classifies Pioneer, Industrial, and Metropolis development stages bilingually and enriches Pioneer default tactical zoom", () => {
    const pioneer = buildPioneerRenderState();
    const industrial = {
      locations: [{ id: "l0" }, { id: "l1" }, { id: "l2" }],
      agents: [{ id: "a0" }, { id: "a1" }, { id: "a2" }],
      module_visual_entities: [{ id: "m0" }, { id: "m1" }],
      links: [{ id: "r0" }, { id: "r1" }],
    };
    const metropolis = buildMetropolisRenderState();

    expect(resolveWorldDevelopmentStage(pioneer, true)).toMatchObject({ stage: "pioneer", label: "开拓初期" });
    expect(resolveWorldDevelopmentStage(pioneer, false)).toMatchObject({ stage: "pioneer", label: "Pioneer", upperLabel: "PIONEER" });
    expect(resolveWorldDevelopmentStage(industrial, true)).toMatchObject({ stage: "industrial", label: "工业扩张" });
    expect(resolveWorldDevelopmentStage(metropolis, true)).toMatchObject({ stage: "metropolis", label: "星网集群" });
    expect(resolveWorldDevelopmentStage(metropolis, false)).toMatchObject({ stage: "metropolis", label: "Metropolis", upperLabel: "METROPOLIS" });

    // Pioneer at 112% Tactical zoom promotes Unified 2-Row Plaques automatically
    const pioneerTactical = resolveStageAwareDensityPlan(pioneer, { zoom: 1.12 }, "auto", false);
    expect(pioneerTactical.pioneerAutoEnriched).toBe(true);
    expect(pioneerTactical.useUnifiedPlaques).toBe(true);
    expect(pioneerTactical.showTacticalDepotGraduations).toBe(true);

    // Industrial at 112% Tactical zoom preserves standard 1-line Tactical curve until >=155% Close-Up
    const industrialTactical = resolveStageAwareDensityPlan(industrial, { zoom: 1.12 }, "auto", false);
    expect(industrialTactical.useUnifiedPlaques).toBe(false);

    const ctx = createRecordingCanvasContext();
    const counts = drawUnifiedEntityTelemetryPlaques(
      ctx,
      pioneer,
      1440,
      900,
      { zoom: 1.12, pan_x_px: 0, pan_y_px: 0 },
      null,
      false,
      [],
      "auto",
      { stagePlan: pioneerTactical },
    );
    expect(counts).toEqual({ hubPlaques: 1, roverPlaques: 1, facilityPlaques: 1, mineralPlaques: 1 });
    expect(ctx.texts.some((t) => t.text === "◎ Strata")).toBe(true);
    expect(ctx.texts.some((t) => t.text.includes("⚡48 · Repair×2 · Ingot×6"))).toBe(true);
    expect(ctx.texts.some((t) => t.text.includes("Ø 4.6 km · Hub "))).toBe(true);
  });

  it("folds co-located Metropolis rovers into squadron badges at <155% zoom and progressively unpacks wingman micro-tags at 248% -> full plaques at 310%", () => {
    const metro = buildMetropolisRenderState();
    const camTactical = { zoom: 1.0, pan_x_px: 0, pan_y_px: 0 };
    const planTactical = resolveStageAwareDensityPlan(metro, camTactical, "auto", true);
    expect(planTactical.foldCoLocatedSquadrons).toBe(true);
    expect(planTactical.integrateMacroHubVitals).toBe(true);
    expect(planTactical.showNominalDepotCapPills).toBe(false);

    const tacticalSq = computeMetropolisAgentSquadrons(metro, 1440, 900, camTactical, null, {
      foldActive: planTactical.foldCoLocatedSquadrons,
    });
    expect(tacticalSq.foldedWingmanCount).toBe(3);
    const leadEntry = tacticalSq.byAgentId.get("agent-0");
    expect(leadEntry.isLead).toBe(true);
    expect(leadEntry.wingmanCount).toBe(3);
    expect(formatSquadronLeadLabel("旗舰巡检官 0 号", leadEntry.wingmanCount, true)).toBe("旗舰巡检官 0 号 · +3 编队");
    expect(formatSquadronLeadLabel("Flagship Inspector 0", leadEntry.wingmanCount, false)).toBe("Flagship Inspector 0 · +3 Fleet");

    // Hovering a wingman immediately keeps it unpacked so players can inspect any individual unit
    const hoverWingmanSq = computeMetropolisAgentSquadrons(
      metro,
      1440,
      900,
      camTactical,
      { kind: "agent", id: "agent-1" },
      { foldActive: true },
    );
    expect(hoverWingmanSq.byAgentId.get("agent-1").isFoldedWingman).toBe(false);

    // Zooming in to 248% Blueprint unpacks all 4 Citadel rovers: Lead renders 2-row plaque, 3 wingmen render compact 1-line micro-tags
    const camBlueprint = { zoom: 2.48, pan_x_px: 0, pan_y_px: 0 };
    const planBlueprint = resolveStageAwareDensityPlan(metro, camBlueprint, "auto", false);
    expect(planBlueprint.foldCoLocatedSquadrons).toBe(false);
    expect(planBlueprint.compactWingmanPlaques).toBe(true);

    const blueprintSq = computeMetropolisAgentSquadrons(metro, 1440, 900, camBlueprint, null, {
      foldActive: false,
      compactWingmanActive: planBlueprint.compactWingmanPlaques,
    });
    expect(blueprintSq.compactWingmanCount).toBe(3);

    const bpCtx = createRecordingCanvasContext();
    drawUnifiedEntityTelemetryPlaques(bpCtx, metro, 1440, 900, camBlueprint, null, false, [], "auto", {
      stagePlan: planBlueprint,
      squadrons: blueprintSq,
    });
    expect(bpCtx.texts.some((t) => t.text === "★ Flagship Inspector 0")).toBe(true);
    expect(bpCtx.texts.some((t) => t.text === "⚡68 · Repair×6 · Ingot×18")).toBe(true);
    expect(bpCtx.texts.some((t) => t.text === "Heavy Hauler 1 · ⚡44 · Alloy×26")).toBe(true);
    expect(bpCtx.texts.some((t) => t.text === "Smelter Feeder 2 · ⚡39 · Ingot×24")).toBe(true);

    // Zooming deeper to 310% promotes all wingmen to full 2-row instrument plaques
    const camDeep = { zoom: 3.1, pan_x_px: 0, pan_y_px: 0 };
    const planDeep = resolveStageAwareDensityPlan(metro, camDeep, "auto", false);
    expect(planDeep.compactWingmanPlaques).toBe(false);

    // Metropolis halos & routes suppress nominal depot/feeder clutter while surfacing degraded depot & degraded corridor warnings
    const haloPills = [];
    const routePills = [];
    const tacCtx = createRecordingCanvasContext();
    drawStageAwareMicroDepotHalos(tacCtx, metro, 1440, 900, camTactical, 0, false, { pillBoxH: 19, isMacro: false, isCloseUp: false }, planTactical, (_c, t) => haloPills.push(t));
    expect(haloPills).toHaveLength(1);
    expect(haloPills[0]).toContain("! Cap 19%·unpaid");

    drawStageAwareSupplyRoutes(tacCtx, metro, 1440, 900, camTactical, 0, null, false, { spriteScale: 1, isCloseUp: false }, planTactical, (_c, t) => routePills.push(t));
    expect(routePills).toHaveLength(1);
    expect(routePills[0]).toContain("! Degraded");
  });

  it("guards the top-left Vernier scale HUD from plaque collisions and renders bilingual Stage Badges on the Scale Ruler and Tactical Radar", () => {
    const metro = buildMetropolisRenderState();
    const canvas = document.createElement("canvas");
    canvas.getBoundingClientRect = () => ({ left: 0, top: 0, width: 1440, height: 900 });
    const obstacles = seedDomHudPillObstacles([], canvas, 1440, 900);
    expect(obstacles.length).toBeGreaterThanOrEqual(1);
    expect(isPointOccludedByDomHud({ x: 84, y: 84 }, obstacles)).toBe(true);

    const rulerCtx = createRecordingCanvasContext();
    drawTacticalScaleRuler(rulerCtx, metro, 1440, 900, { zoom: 2.47, pan_x_px: 0, pan_y_px: 0 }, false, null, null);
    expect(rulerCtx.texts.some((t) => t.text === "⬡ METROPOLIS")).toBe(true);

    const stageMeta = resolveWorldDevelopmentStage(metro, true);
    expect(describeDensityModeBadge("auto", true, stageMeta).title).toContain("星网集群");

    const view = render(() => (
      <PixelWorldTacticalRadar
        locale={() => "zh-CN"}
        renderState={() => metro}
        selection={() => metro.selection}
        cameraState={() => ({ zoom: 1, pan_x_px: 0, pan_y_px: 0 })}
      />
    ));
    const badge = view.getByTestId("pixel-world-stage-badge");
    expect(badge.textContent).toBe("星网集群");
    expect(badge.getAttribute("data-world-stage")).toBe("metropolis");
  });
});
