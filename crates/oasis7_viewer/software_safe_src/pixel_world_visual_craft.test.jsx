import { afterEach, describe, expect, it, vi } from "vitest";
import { syncGameplayBeaconsCrisesCallsign } from "./pixel_world_beacons_crises.js";
import { drawUnifiedEntityTelemetryPlaques } from "./pixel_world_info_density.js";
import {
  drawStageAwareMicroDepotHalos,
  isEntityInFocalSpotlight,
  resolveStageAwareDensityPlan,
  shouldCondenseMacroSatelliteHub,
  shouldSilenceMacroSatellitePatrolPill,
} from "./pixel_world_stage_density.js";
import {
  drawCadOrthogonalLeaderLine,
  drawGlassmorphicPlaqueSurface,
  drawMacroOrbitalMineralFacet,
  drawOrbitalSatelliteVitalChip,
  drawPioneerPolarSurveyRose,
  drawSegmentedAvionicsMeterBar,
} from "./pixel_world_visual_craft.js";

function createRecordingCanvasContext() {
  const texts = [];
  const rects = [];
  const lines = [];
  const arcs = [];
  return {
    texts,
    rects,
    lines,
    arcs,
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
    moveTo(x, y) {
      lines.push({ op: "M", x, y });
    },
    lineTo(x, y) {
      lines.push({ op: "L", x, y });
    },
    quadraticCurveTo() {},
    arc(x, y, r, a0, a1) {
      arcs.push({ x, y, r, a0, a1 });
    },
    fill() {},
    stroke() {},
    fillRect(x, y, w, h) {
      rects.push({ x, y, w, h, fillStyle: String(this.fillStyle) });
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

describe("Round 31 stage-calibrated post-zoom density curves, orbital constellation holomap, industrial focal spotlight, and aerospace glassmorphic visual craft", () => {
  afterEach(() => {
    syncGameplayBeaconsCrisesCallsign({});
    vi.restoreAllMocks();
  });

  it("activates Orbital Constellation tiering in Metropolis Macro (<82% zoom): condenses healthy satellites to Vital Micro-Chips, dissolves healthy halo clutter, and silences solo satellite patrol boxes", () => {
    const locations = Array.from({ length: 8 }, (_, idx) => ({
      id: `loc-${idx}`,
      name: idx === 0 ? "North Citadel" : idx === 1 ? "South Hub" : `Satellite ${idx}`,
      marker_role: idx <= 1 ? "primary_hub" : "logic_anchor",
      pos: { x_cm: 1_800_000 + idx * 920_000, y_cm: 2_200_000, z_cm: 0 },
    }));
    const rs = {
      world_bounds: { width_cm: 10_000_000, depth_cm: 5_000_000 },
      selection: { kind: "location", id: "loc-0" },
      commercial_surface: { active_agent_id: "agent-0" },
      locations,
      agents: [
        { id: "agent-0", name: "Flagship Lead", location_id: "loc-0", pos: locations[0].pos },
        { id: "agent-3", name: "Satellite Patrol", location_id: "loc-3", pos: locations[3].pos },
        { id: "agent-2", name: "Crisis Responder", location_id: "loc-2", pos: locations[2].pos },
      ],
      micro_depot_facilities: [
        { location_id: "loc-0", status: "active", service_radius_cm: 800_000, throughput_remaining_units: 14, throughput_limit_units_per_epoch: 16, upkeep_paid: true, pos: locations[0].pos },
        { location_id: "loc-2", status: "degraded", service_radius_cm: 700_000, throughput_remaining_units: 3, throughput_limit_units_per_epoch: 16, upkeep_paid: false, pos: locations[2].pos },
        { location_id: "loc-3", status: "active", service_radius_cm: 650_000, throughput_remaining_units: 15, throughput_limit_units_per_epoch: 16, upkeep_paid: true, pos: locations[3].pos },
      ],
      links: [],
    };

    const macroCam = { zoom: 0.52, pan_x_px: 0, pan_y_px: 0 };
    const plan = resolveStageAwareDensityPlan(rs, macroCam, "auto", true);
    expect(plan.stage).toBe("metropolis");
    expect(plan.macroConstellationMode).toBe(true);

    // Primary hubs, selected hubs, and degraded crisis hubs keep full plaques; healthy unselected satellites condense to vital micro-chips
    expect(shouldCondenseMacroSatelliteHub(locations[0], rs, null, plan, { pct: 88, degraded: false })).toBe(false);
    expect(shouldCondenseMacroSatelliteHub(locations[1], rs, null, plan, { pct: 81, degraded: false })).toBe(false);
    expect(shouldCondenseMacroSatelliteHub(locations[2], rs, null, plan, { pct: 19, degraded: true })).toBe(false);
    expect(shouldCondenseMacroSatelliteHub(locations[3], rs, null, plan, { pct: 94, degraded: false })).toBe(true);
    // Hovering a satellite hub expands its full label immediately
    expect(shouldCondenseMacroSatelliteHub(locations[3], rs, { kind: "location", id: "loc-3" }, plan, { pct: 94, degraded: false })).toBe(false);

    // Solo patrol rover on healthy satellite silences its pill at 52% Macro, whereas command lead & crisis rover keep badges
    expect(shouldSilenceMacroSatellitePatrolPill(rs.agents[0], { wingmanCount: 2 }, rs, null, plan)).toBe(false);
    expect(shouldSilenceMacroSatellitePatrolPill(rs.agents[2], { wingmanCount: 0 }, rs, null, plan)).toBe(false);
    expect(shouldSilenceMacroSatellitePatrolPill(rs.agents[1], { wingmanCount: 0 }, rs, null, plan)).toBe(true);

    const ctx = createRecordingCanvasContext();
    drawOrbitalSatelliteVitalChip(ctx, "94%", { x: 420, y: 310 }, 326, {}, [], 1440, 900);
    expect(ctx.texts.some((t) => t.text === "94%")).toBe(true);

    drawMacroOrbitalMineralFacet(ctx, { x: 300, y: 240 }, [125, 211, 252], false);
    expect(ctx.lines.length).toBeGreaterThanOrEqual(4);

    // Healthy non-selected depot rings dissolve into soft territory fill (1 arc instead of 2 perimeter+sweep arcs)
    const haloCtx = createRecordingCanvasContext();
    drawStageAwareMicroDepotHalos(haloCtx, rs, 1440, 900, macroCam, 0, true, { isMacro: true, isCloseUp: false, pillBoxH: 16.5 }, plan, () => {});
    // Selected loc-0 (2 arcs) + Degraded loc-2 (2 arcs) + Dissolved healthy loc-3 (1 soft fill arc) = 5 arcs total
    expect(haloCtx.arcs).toHaveLength(5);
  });

  it("promotes Focal Spotlight 2-Row Glassmorphic Avionics Plaques in Industrial mid-zoom (118%-154%) while preserving 100% Tactical 1-line overview", () => {
    syncGameplayBeaconsCrisesCallsign({
      ownerAgentId: "agent-0",
      ownerCustomCallsign: "North Anvil-01",
    });
    const rs = {
      world_bounds: { width_cm: 10_000_000, depth_cm: 5_000_000 },
      selection: { kind: "location", id: "loc-0" },
      commercial_surface: { active_agent_id: "agent-0" },
      locations: [
        { id: "loc-0", name: "North Refinery Depot", subsurface_pocket_revealed: true, pos: { x_cm: 3_650_000, y_cm: 2_150_000, z_cm: 0 }, resources: { iron_ingot: 64, water_ice: 38 } },
        { id: "loc-1", name: "South Transit Hub", pos: { x_cm: 5_750_000, y_cm: 2_780_000, z_cm: 0 }, resources: { alloy_plate: 36 } },
        { id: "loc-2", name: "West Glacier Pump", pos: { x_cm: 2_050_000, y_cm: 2_980_000, z_cm: 0 }, resources: { water_ice: 52 } },
      ],
      agents: [
        { id: "agent-0", name: "Relay Inspector 0", location_id: "loc-0", pos: { x_cm: 4_320_000, y_cm: 1_880_000, z_cm: 0 }, resources: { electricity: 56, repair_kit: 4 } },
        { id: "agent-1", name: "Heavy Hauler 1", location_id: "loc-1", pos: { x_cm: 5_180_000, y_cm: 2_560_000, z_cm: 0 }, resources: { electricity: 38, alloy_plate: 24 } },
      ],
      micro_depot_facilities: [
        { location_id: "loc-0", status: "active", service_radius_cm: 820_000, throughput_remaining_units: 14, throughput_limit_units_per_epoch: 16, upkeep_paid: true, pos: { x_cm: 3_650_000, y_cm: 2_150_000, z_cm: 0 } },
        { location_id: "loc-1", status: "active", service_radius_cm: 740_000, throughput_remaining_units: 13, throughput_limit_units_per_epoch: 16, upkeep_paid: true, pos: { x_cm: 5_750_000, y_cm: 2_780_000, z_cm: 0 } },
      ],
      module_visual_entities: [],
      fragment_terrain: [],
      links: [{ id: "r-0", status: "active", from: { x_cm: 3_650_000, y_cm: 2_150_000, z_cm: 0 }, to: { x_cm: 5_750_000, y_cm: 2_780_000, z_cm: 0 } }],
    };

    // Default 100% Tactical keeps focal spotlight off so standard 1-line overview stays intact
    const plan100 = resolveStageAwareDensityPlan(rs, { zoom: 1.0 }, "auto", false);
    expect(plan100.industrialFocalSpotlight).toBe(false);

    // Mid-zoom 140% activates Industrial Focal Spotlight ONLY on selected loc-0 and active command agent-0
    const cam140 = { zoom: 1.4, pan_x_px: 0, pan_y_px: 0 };
    const plan140 = resolveStageAwareDensityPlan(rs, cam140, "auto", false);
    expect(plan140.industrialFocalSpotlight).toBe(true);
    expect(isEntityInFocalSpotlight("location", "loc-0", rs, null, plan140)).toBe(true);
    expect(isEntityInFocalSpotlight("location", "loc-1", rs, null, plan140)).toBe(false);
    expect(isEntityInFocalSpotlight("agent", "agent-0", rs, null, plan140)).toBe(true);
    expect(isEntityInFocalSpotlight("agent", "agent-1", rs, null, plan140)).toBe(false);

    const ctx = createRecordingCanvasContext();
    const counts = drawUnifiedEntityTelemetryPlaques(ctx, rs, 1440, 900, cam140, null, false, [], "auto", {
      stagePlan: plan140,
      isFocalSpotlight: (kind, id) => isEntityInFocalSpotlight(kind, id, rs, null, plan140),
    });
    expect(counts).toEqual({ hubPlaques: 1, roverPlaques: 1, facilityPlaques: 0, mineralPlaques: 0 });
    expect(ctx.texts.some((t) => t.text === "North Refinery Depot")).toBe(true);
    expect(ctx.texts.some((t) => t.text.includes("Ingot×64 · H2O×38 · 14/16 u"))).toBe(true);
    expect(ctx.texts.some((t) => t.text === "★ Relay Inspector 0")).toBe(true);
    expect(ctx.texts.some((t) => t.text === "South Transit Hub")).toBe(false);

    // Focal hub halo renders diegetic "R 8.2 km" perimeter range badge instead of duplicate "Cap 88%" pill, while neighbor hub keeps "Cap 81%"
    const haloPills = [];
    drawStageAwareMicroDepotHalos(ctx, rs, 1440, 900, cam140, 0, false, { isMacro: false, isCloseUp: false, pillBoxH: 19 }, plan140, (_c, t) => haloPills.push(t), null);
    expect(ctx.texts.some((t) => t.text === "R 8.2 km")).toBe(true);
    expect(haloPills).toEqual(["Cap 81%"]);
  });

  it("renders Pioneer Polar Recon Rangefinder Rose, 45-degree CAD orthogonal elbow leaders, and 10-cell segmented LED avionics meters", () => {
    const pioneerRs = {
      world_bounds: { width_cm: 10_000_000, depth_cm: 5_000_000 },
      locations: [{ id: "loc-0", name: "Aurora Outpost", pos: { x_cm: 4_800_000, y_cm: 2_200_000, z_cm: 0 } }],
      agents: [{ id: "agent-0", name: "Pioneer Rover 0", pos: { x_cm: 5_460_000, y_cm: 1_880_000, z_cm: 0 } }],
    };

    const ctx = createRecordingCanvasContext();
    const roseDrawn = drawPioneerPolarSurveyRose(ctx, pioneerRs, 1440, 900, { zoom: 1.76, pan_x_px: 0, pan_y_px: 0 }, 400, false);
    expect(roseDrawn).toBe(true);
    expect(ctx.texts.some((t) => t.text === "5.0 km")).toBe(true);
    expect(ctx.texts.some((t) => t.text === "11.5 km · SURVEY")).toBe(true);
    expect(ctx.texts.some((t) => t.text === "090° E")).toBe(true);

    const leaderCtx = createRecordingCanvasContext();
    const linked = drawCadOrthogonalLeaderLine(
      leaderCtx,
      { x: 400, y: 300 },
      { centerX: 438, top: 334, height: 37 },
      "rgba(56, 189, 248, 0.68)",
      "#38bdf8",
    );
    expect(linked).toBe(true);
    // moveTo + 45-deg knee lineTo + dock lineTo = 3 polyline vertices + 2 terminal pip rects
    expect(leaderCtx.lines).toHaveLength(3);
    expect(leaderCtx.rects).toHaveLength(2);

    const meterCtx = createRecordingCanvasContext();
    drawGlassmorphicPlaqueSurface(meterCtx, 100, 100, 180, 37, { isFocused: true });
    drawSegmentedAvionicsMeterBar(meterCtx, 110, 132, 160, 80, "#34d399");
    // 10 LED cells rendered inside the plaque meter
    expect(meterCtx.rects.length).toBeGreaterThanOrEqual(14);
  });
});
