import { cleanup, render } from "@solidjs/testing-library";
import { afterEach, describe, expect, it } from "vitest";
import {
  drawBlueprintHubApronHolodeck,
  drawLuminousResourceAndPowerConduits,
  drawSquadronFormationHalo,
  drawStormIsobarShockwaveField,
  resolveHubDurabilityPct,
} from "./pixel_world_blueprint_holodeck.js";
import { drawStormExposureTethers } from "./pixel_world_convoy_exposure.js";
import { drawUnifiedEntityTelemetryPlaques } from "./pixel_world_info_density.js";
import { PixelWorldRadarSvg } from "./pixel_world_radar_minimap.jsx";
import { resolveStageAwareDensityPlan } from "./pixel_world_stage_density.js";

afterEach(() => {
  cleanup();
});

function createRecordingContext() {
  const texts = [];
  const arcs = [];
  const strokes = [];
  return {
    texts,
    arcs,
    strokes,
    font: "",
    fillStyle: "",
    strokeStyle: "",
    lineWidth: 1,
    textAlign: "left",
    textBaseline: "alphabetic",
    globalAlpha: 1,
    save() {},
    restore() {},
    beginPath() {},
    closePath() {},
    moveTo() {},
    lineTo() {},
    setLineDash() {},
    fill() {},
    stroke() {
      strokes.push({ strokeStyle: this.strokeStyle, lineWidth: this.lineWidth });
    },
    fillRect() {},
    strokeRect() {},
    arc(x, y, r, a0, a1) {
      arcs.push({ x, y, r, a0, a1, strokeStyle: this.strokeStyle, lineWidth: this.lineWidth });
    },
    createLinearGradient() {
      return { addColorStop() {} };
    },
    createRadialGradient() {
      return { addColorStop() {} };
    },
    measureText(str) {
      return { width: String(str || "").length * 6.1 };
    },
    fillText(text, x, y) {
      texts.push({ text: String(text), x, y });
    },
  };
}

describe("Round 32 Ultra-Blueprint CAD Apron Holodeck, Plasma Conduits, Crisis Deduplication & Stage-Aware Holographic Radar", () => {
  it("renders bilingual Ultra-Blueprint CAD apron calipers, radial durability gauges, and extended 4-resource + durability hub plaques at >= 285% zoom", () => {
    expect(resolveHubDurabilityPct({ durability_ppm: 940_000 })).toBe(94);
    expect(resolveHubDurabilityPct({})).toBeNull();

    const rs = {
      world_bounds: { width_cm: 10_000_000, depth_cm: 5_000_000 },
      selection: { kind: "location", id: "loc-citadel" },
      locations: [
        {
          id: "loc-citadel",
          name: "North Citadel Refinery",
          marker_role: "primary_hub",
          durability_ppm: 940_000,
          pos: { x_cm: 4_400_000, y_cm: 2_450_000, z_cm: 0 },
          resources: {
            iron_ingot: 128,
            water_ice: 84,
            rare_earth_oxide: 36,
            electricity: 160,
          },
        },
      ],
      micro_depot_facilities: [
        {
          id: "depot-0",
          location_id: "loc-citadel",
          pos: { x_cm: 4_400_000, y_cm: 2_450_000, z_cm: 0 },
          service_radius_cm: 650_000,
          throughput_remaining_units: 14,
          throughput_limit_units_per_epoch: 16,
          upkeep_paid: true,
          status: "active",
        },
      ],
      agents: [],
      module_visual_entities: [],
      fragment_terrain: [],
      links: [],
    };

    const camTactical = { zoom: 1.4, pan_x_px: 0, pan_y_px: 0 };
    const ctxTactical = createRecordingContext();
    expect(drawBlueprintHubApronHolodeck(ctxTactical, rs, 1440, 900, camTactical, 0, false).apronRings).toBe(0);

    const camUltra = { zoom: 3.14, pan_x_px: 0, pan_y_px: 0 };
    const ctxEn = createRecordingContext();
    const resEn = drawBlueprintHubApronHolodeck(ctxEn, rs, 1440, 900, camUltra, 400, false);
    expect(resEn.apronRings).toBe(1);
    expect(ctxEn.texts.some((t) => t.text.includes("PAD-01 · Ø 11.2 km"))).toBe(true);
    expect(ctxEn.texts.some((t) => t.text === "DUR 94%")).toBe(true);

    const ctxZh = createRecordingContext();
    const resZh = drawBlueprintHubApronHolodeck(ctxZh, rs, 1440, 900, camUltra, 400, true);
    expect(resZh.apronRings).toBe(1);
    expect(ctxZh.texts.some((t) => t.text.includes("机坪-01 · Ø 11.2 km"))).toBe(true);
    expect(ctxZh.texts.some((t) => t.text === "耐久 94%")).toBe(true);

    const plaqueCtxEn = createRecordingContext();
    const planUltra = resolveStageAwareDensityPlan(rs, camUltra, "auto", false);
    expect(planUltra.ultraBlueprintExtendedTelemetry).toBe(true);
    drawUnifiedEntityTelemetryPlaques(plaqueCtxEn, rs, 1440, 900, camUltra, null, false, [], "auto", {
      stagePlan: planUltra,
    });
    expect(
      plaqueCtxEn.texts.some((t) => t.text.includes("⚡160") && t.text.includes("Dur 94%")),
    ).toBe(true);
  });

  it("illuminates dual-layer plasma/power conduits at >= 125% zoom and calms unselected Metropolis storm midpoint pills while rendering storm isobars & squadron halos", () => {
    const metro = {
      world_bounds: { width_cm: 10_000_000, depth_cm: 5_000_000 },
      locations: Array.from({ length: 6 }, (_, i) => ({
        id: `loc-${i}`,
        name: `Hub ${i}`,
        marker_role: i === 0 ? "primary_hub" : "logic_anchor",
        pos: { x_cm: 1_800_000 + i * 1_200_000, y_cm: 2_400_000, z_cm: 0 },
      })),
      agents: Array.from({ length: 8 }, (_, i) => ({
        id: `agent-${i}`,
        name: `Rover ${i}`,
        location_id: i < 4 ? "loc-0" : "loc-5",
        pos: {
          x_cm: (i < 4 ? 1_800_000 : 7_800_000) + (i % 4) * 35_000,
          y_cm: 2_400_000 + (i % 2) * 30_000,
          z_cm: 0,
        },
      })),
      fragment_terrain: [
        {
          id: "frag-1",
          location_id: "loc-0",
          dominant_compound: "iron_nickel_alloy",
          pos: { x_cm: 1_450_000, y_cm: 1_850_000, z_cm: 0 },
        },
      ],
      module_visual_entities: [
        {
          id: "solar-1",
          kind: "power",
          location_id: "loc-0",
          pos: { x_cm: 2_150_000, y_cm: 2_850_000, z_cm: 0 },
        },
      ],
      spatial_crises: [
        {
          id: "storm-east",
          kind: "radiation_storm",
          phase: "active",
          radius_cm: 550_000,
          pos: { x_cm: 7_450_000, y_cm: 2_550_000, z_cm: 0 },
        },
      ],
      links: [],
    };

    const ctx100 = createRecordingContext();
    expect(
      drawLuminousResourceAndPowerConduits(ctx100, metro, 1440, 900, { zoom: 1.0, pan_x_px: 0, pan_y_px: 0 }, 300),
    ).toEqual({ mineralBeams: 0, facilityBeams: 0 });

    const ctx140 = createRecordingContext();
    const beams = drawLuminousResourceAndPowerConduits(
      ctx140,
      metro,
      1440,
      900,
      { zoom: 1.4, pan_x_px: 0, pan_y_px: 0 },
      300,
    );
    expect(beams.mineralBeams).toBe(1);
    expect(beams.facilityBeams).toBe(1);

    const stormRes = drawStormIsobarShockwaveField(
      ctx100,
      metro,
      1440,
      900,
      { zoom: 1.0, pan_x_px: 0, pan_y_px: 0 },
      500,
    );
    expect(stormRes.stormFields).toBe(1);

    const haloDrawn = drawSquadronFormationHalo(
      ctx100,
      metro.agents[0],
      { x: 420, y: 360 },
      3,
      metro,
      true,
      600,
    );
    expect(haloDrawn).toBe(true);

    const planMetro100 = resolveStageAwareDensityPlan(
      metro,
      { zoom: 1.0, pan_x_px: 0, pan_y_px: 0 },
      "auto",
      true,
    );
    expect(planMetro100.calmStormExposureMidpointPills).toBe(true);

    const pillsSuppressed = [];
    drawStormExposureTethers(
      ctx100,
      metro,
      1440,
      900,
      { zoom: 1.0, pan_x_px: 0, pan_y_px: 0 },
      null,
      true,
      200,
      (_c, label) => pillsSuppressed.push(label),
      { suppressUnselectedMidpointPills: true },
    );
    expect(pillsSuppressed).toHaveLength(0);

    const pillsHovered = [];
    drawStormExposureTethers(
      ctx100,
      metro,
      1440,
      900,
      { zoom: 1.0, pan_x_px: 0, pan_y_px: 0 },
      { kind: "spatial_crisis", id: "storm-east" },
      true,
      200,
      (_c, label) => pillsHovered.push(label),
      { suppressUnselectedMidpointPills: true },
    );
    expect(pillsHovered.length).toBeGreaterThanOrEqual(1);
    expect(pillsHovered[0]).toContain("⚡ 锋面");
  });

  it("upgrades PixelWorldRadarSvg with stage-aware Pioneer polar recon rings, hexagonal primary citadels, arterial/feeder route tiers, squadron rings, and viewport crosshairs", () => {
    const pioneerState = {
      world_bounds: { width_cm: 10_000_000, depth_cm: 5_000_000 },
      locations: [
        {
          id: "loc-dawn",
          name: "Dawn Outpost",
          marker_role: "primary_hub",
          pos: { x_cm: 4_800_000, y_cm: 2_200_000, z_cm: 0 },
        },
      ],
      agents: [{ id: "ag-0", name: "Pioneer 0", location_id: "loc-dawn", pos: { x_cm: 5_000_000, y_cm: 2_000_000, z_cm: 0 } }],
      links: [],
    };
    const { container: cPioneer } = render(() => (
      <PixelWorldRadarSvg
        locale={() => "zh"}
        renderState={() => pioneerState}
        cameraState={() => ({ zoom: 1.4, pan_x_px: 0, pan_y_px: 0 })}
      />
    ));
    expect(cPioneer.querySelector('[data-testid="radar-pioneer-recon-ring"]')).toBeTruthy();
    expect(cPioneer.querySelector('[data-testid="radar-viewport-crosshair"]')).toBeTruthy();
    expect(cPioneer.querySelector('[data-radar-hub-tier="primary"]')).toBeTruthy();

    cleanup();

    const metroState = {
      world_bounds: { width_cm: 10_000_000, depth_cm: 5_000_000 },
      commercial_surface: { active_agent_id: "ag-0" },
      locations: Array.from({ length: 6 }, (_, i) => ({
        id: `loc-${i}`,
        name: `Hub ${i}`,
        marker_role: i < 2 ? "primary_hub" : "logic_anchor",
        pos: { x_cm: 1_500_000 + i * 1_300_000, y_cm: 2_300_000, z_cm: 0 },
      })),
      agents: [
        { id: "ag-0", name: "Lead 0", location_id: "loc-0", pos: { x_cm: 1_500_000, y_cm: 2_300_000, z_cm: 0 } },
        { id: "ag-1", name: "Wing 1", location_id: "loc-0", pos: { x_cm: 1_520_000, y_cm: 2_310_000, z_cm: 0 } },
        { id: "ag-2", name: "Wing 2", location_id: "loc-0", pos: { x_cm: 1_490_000, y_cm: 2_290_000, z_cm: 0 } },
      ],
      links: [
        {
          id: "arterial-1",
          source_location_id: "loc-0",
          target_location_id: "loc-1",
          from: { x_cm: 1_500_000, y_cm: 2_300_000, z_cm: 0 },
          to: { x_cm: 2_800_000, y_cm: 2_300_000, z_cm: 0 },
          status: "active",
          emphasis: 0.9,
        },
        {
          id: "feeder-2",
          source_location_id: "loc-2",
          target_location_id: "loc-3",
          from: { x_cm: 4_100_000, y_cm: 2_300_000, z_cm: 0 },
          to: { x_cm: 5_400_000, y_cm: 2_300_000, z_cm: 0 },
          status: "active",
          emphasis: 0.45,
        },
      ],
    };

    const { container: cMetro } = render(() => (
      <PixelWorldRadarSvg
        locale={() => "en"}
        renderState={() => metroState}
        cameraState={() => ({ zoom: 3.14, pan_x_px: 80, pan_y_px: -20 })}
      />
    ));
    expect(cMetro.querySelectorAll('[data-radar-hub-tier="primary"]').length).toBe(2);
    expect(cMetro.querySelectorAll('[data-radar-hub-tier="satellite"]').length).toBe(4);
    expect(cMetro.querySelector('[data-radar-route-tier="arterial"]')).toBeTruthy();
    expect(cMetro.querySelector('[data-radar-route-tier="feeder"]')).toBeTruthy();
    expect(cMetro.querySelector('[data-radar-target="agent:ag-0"]')?.getAttribute("data-radar-squadron-size")).toBe("3");
    expect(cMetro.querySelector('[data-radar-target="agent:ag-1"]')).toBeTruthy();
    expect(cMetro.querySelector('[data-radar-target="agent:ag-2"]')).toBeTruthy();
  });
});
