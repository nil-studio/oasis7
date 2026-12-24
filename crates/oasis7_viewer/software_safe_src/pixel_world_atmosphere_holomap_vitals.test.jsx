// @vitest-environment jsdom
import { cleanup, render, screen } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import * as core from "./legacy_core.js";
import {
  drawBeveledTelemetryPill,
  drawDualRailCorridorGuide,
  drawPlanetaryAtmosphereAndContours,
  drawSegmentedDepotCapacityRing,
  drawSelectedEntityFocalReticle,
  drawSurveyGridFiducials,
  seedSpriteBodyObstacles,
} from "./pixel_world_atmosphere_telemetry.js";
import { syncGameplayBeaconsCrisesCallsign } from "./pixel_world_beacons_crises.js";
import { resolveDeconflictedPillSlot } from "./pixel_world_bilingual_labels.js";
import {
  PixelWorldObjectiveProgressMeter,
  PixelWorldRadarVitalStrip,
  computePixelWorldVitalMetrics,
} from "./pixel_world_objective_vitals.jsx";

afterEach(() => {
  cleanup();
  syncGameplayBeaconsCrisesCallsign({ siteBeacons: [], spatialCrises: [] });
  vi.restoreAllMocks();
});

function createSpyHolomapContext() {
  const arcs = [];
  const curves = [];
  const fillRects = [];
  const strokes = [];
  const ctx = {
    fillStyle: "",
    strokeStyle: "",
    lineWidth: 1,
    font: "",
    textAlign: "center",
    textBaseline: "middle",
    save: vi.fn(),
    restore: vi.fn(),
    beginPath: vi.fn(),
    closePath: vi.fn(),
    moveTo: vi.fn(),
    lineTo: vi.fn(),
    quadraticCurveTo: vi.fn((cpx, cpy, x, y) => curves.push({ cpx, cpy, x, y })),
    arc: vi.fn((x, y, r, a0, a1) => arcs.push({ x, y, r, a0, a1, strokeStyle: ctx.strokeStyle, lineWidth: ctx.lineWidth })),
    fill: vi.fn(),
    stroke: vi.fn(() => strokes.push({ strokeStyle: ctx.strokeStyle, lineWidth: ctx.lineWidth })),
    setLineDash: vi.fn(),
    fillRect: vi.fn((x, y, w, h) => fillRects.push({ x, y, w, h, fillStyle: ctx.fillStyle })),
    strokeRect: vi.fn(),
    fillText: vi.fn(),
    createLinearGradient: vi.fn(() => ({ addColorStop: vi.fn() })),
    createRadialGradient: vi.fn(() => ({ addColorStop: vi.fn() })),
  };
  return { ctx, arcs, curves, fillRects, strokes };
}

function buildRound24RenderState() {
  return {
    locale: "zh",
    world_bounds: { width_cm: 10_000_000, depth_cm: 5_000_000, height_cm: 1_000_000 },
    locations: [
      { id: "loc-0", name: "北极精炼微仓", marker_role: "primary_hub", active_smelter_hearth: true, pos: { x_cm: 2_950_000, y_cm: 1_850_000, z_cm: 0 } },
      { id: "loc-1", name: "南麓转运枢纽", marker_role: "logic_anchor", pos: { x_cm: 6_080_000, y_cm: 2_260_000, z_cm: 0 } },
      { id: "loc-2", name: "东脊采掘前哨", marker_role: "logic_anchor", pos: { x_cm: 8_360_000, y_cm: 1_560_000, z_cm: 0 } },
    ],
    agents: [
      { id: "agent-0", name: "中继巡检员 0 号", location_id: "loc-0", pos: { x_cm: 3_820_000, y_cm: 1_600_000, z_cm: 0 } },
      { id: "agent-1", name: "重装货运机 1 号", location_id: "loc-1", pos: { x_cm: 5_340_000, y_cm: 2_440_000, z_cm: 0 } },
    ],
    module_visual_entities: [
      { id: "mod-power-2", kind: "radiation_power", label: "辐射温差阵列 Mk1", pos: { x_cm: 6_260_000, y_cm: 2_060_000, z_cm: 0 } },
    ],
    micro_depot_facilities: [
      { id: "depot-0", location_id: "loc-0", status: "active", throughput_remaining_units: 13, throughput_limit_units_per_epoch: 16, upkeep_paid: true },
      { id: "depot-1", location_id: "loc-1", status: "active", throughput_remaining_units: 12, throughput_limit_units_per_epoch: 16, upkeep_paid: true },
      { id: "depot-2", location_id: "loc-2", status: "degraded", throughput_remaining_units: 3, throughput_limit_units_per_epoch: 16, upkeep_paid: false },
    ],
    fragment_terrain: [
      { id: "frag-1", dominant_compound: "rare_earth_oxide", color: [167, 139, 250], pos: { x_cm: 8_160_000, y_cm: 1_080_000, z_cm: 0 } },
    ],
    visual_hotspots: [
      { id: "hs-1", kind: "blocker", pos: { x_cm: 3_520_000, y_cm: 2_260_000, z_cm: 0 } },
    ],
    links: [
      {
        id: "route-healthy",
        kind: "supply_route",
        status: "active",
        source_location_id: "loc-0",
        target_location_id: "loc-1",
        from: { x_cm: 2_950_000, y_cm: 1_850_000, z_cm: 0 },
        to: { x_cm: 6_080_000, y_cm: 2_260_000, z_cm: 0 },
      },
      {
        id: "route-throttled",
        kind: "logistics_route",
        status: "degraded",
        source_location_id: "loc-1",
        target_location_id: "loc-2",
        from: { x_cm: 6_080_000, y_cm: 2_260_000, z_cm: 0 },
        to: { x_cm: 8_360_000, y_cm: 1_560_000, z_cm: 0 },
      },
    ],
    site_beacons: [
      {
        id: "bcn-south-alloy-buy",
        beacon_id: "bcn-south-alloy-buy",
        side: "buy",
        material_kind: "alloy_plate",
        remaining_qty: 8,
        co_located_fulfillable: true,
        pos: { x_cm: 6_680_000, y_cm: 2_660_000, z_cm: 0 },
      },
    ],
    spatial_crises: [
      {
        id: "crisis-east-solar-01",
        crisis_id: "crisis-east-solar-01",
        kind: "solar_storm",
        phase: "forecast",
        remaining_lead_ticks: 3,
        pos: { x_cm: 7_360_000, y_cm: 2_460_000, z_cm: 0 },
      },
    ],
    selection: { kind: "site_beacon", id: "bcn-south-alloy-buy" },
    commercial_surface: {
      objective: { title: "贯通东脊稀土干线", detail: "核查限流走廊。", progress_percent: 82 },
    },
  };
}

describe("Round 24 planetary holomap atmosphere, beveled capsules, orbital depot rings, focal lock reticle, and vital telemetry", () => {
  it("pre-seeds physical sprite bodies & top-right feed card into pill collision obstacles so labels never overlap buildings or crystals", () => {
    const rs = buildRound24RenderState();
    const cam = { zoom: 1, pan_x_px: 0, pan_y_px: 0 };
    const obstacles = seedSpriteBodyObstacles(rs, 1440, 900, cam);

    // 3 locations + 1 module + 2 agents + 1 beacon + 1 hotspot + 1 fragment + 1 top-right WORLD FEED card = 10 obstacles
    expect(obstacles.length).toBeGreaterThanOrEqual(10);
    const hubObstacle = obstacles[1]; // South Transit Hub sprite
    const slot = resolveDeconflictedPillSlot(
      (hubObstacle.left + hubObstacle.right) / 2,
      hubObstacle.top + 4,
      146,
      19,
      obstacles,
      1440,
      900,
    );
    const overlapsHub =
      Math.min(slot.rect.right, hubObstacle.right) > Math.max(slot.rect.left, hubObstacle.left)
      && Math.min(slot.rect.bottom, hubObstacle.bottom) > Math.max(slot.rect.top, hubObstacle.top);
    expect(overlapsHub).toBe(false);
  });

  it("renders planetary contours, survey fiducials, beveled capsules, dual-rail conduits, 12-segment depot rings, and focal responder arcs", () => {
    const rs = buildRound24RenderState();
    const cam = { zoom: 1.1, pan_x_px: 0, pan_y_px: 0 };
    const { ctx, arcs, curves, fillRects, strokes } = createSpyHolomapContext();

    drawPlanetaryAtmosphereAndContours(ctx, rs, 1440, 900, cam);
    expect(ctx.createLinearGradient).toHaveBeenCalled();
    expect(ctx.createRadialGradient).toHaveBeenCalled();
    expect(strokes.length).toBeGreaterThanOrEqual(11); // 3*3 hub contours + 2 mineral contours

    drawSurveyGridFiducials(ctx, 1440, 900, cam);
    drawBeveledTelemetryPill(
      ctx,
      "✓ 畅通 · 31.6 km",
      { centerX: 520, left: 458, top: 310 },
      124,
      19,
      { borderColor: "rgba(52, 211, 153, 0.72)", textColor: "#a7f3d0", bgColor: "rgba(7, 26, 22, 0.9)" },
    );
    // Left semantic accent stripe + top inner specular highlight drawn
    expect(fillRects.some((r) => r.w === 2.2)).toBe(true);

    drawDualRailCorridorGuide(ctx, { x: 260, y: 310 }, { x: 640, y: 380 }, {
      blocked: false,
      degraded: false,
      associated: false,
      animationMs: 420,
    });

    const arcsBeforeRing = arcs.length;
    drawSegmentedDepotCapacityRing(ctx, { x: 380, y: 310 }, { pct: 81, degraded: false }, true, 600);
    expect(arcs.length - arcsBeforeRing).toBe(12);

    const reticle = drawSelectedEntityFocalReticle(ctx, rs, 1440, 900, cam, 750);
    expect(reticle?.selected).toEqual({ kind: "site_beacon", id: "bcn-south-alloy-buy" });
    expect(reticle?.responderAgentId).toBe("agent-1");
    expect(curves.length).toBe(1);
  });

  it("renders bilingual 10-segment luminous objective progress meter and Tactical Radar vital telemetry pills", () => {
    const rs = buildRound24RenderState();
    const metrics = computePixelWorldVitalMetrics(rs);
    expect(metrics).toEqual({
      objectivePct: 82,
      healthyRoutes: 1,
      throttledRoutes: 1,
      blockedRoutes: 0,
      healthyDepots: 2,
      degradedDepots: 1,
      beaconCount: 1,
      coLocatedBeacons: 1,
      crisisCount: 1,
    });

    core.state.locale = "zh";
    const zhView = render(() => (
      <div>
        <PixelWorldObjectiveProgressMeter locale={() => "zh"} objective={() => rs.commercial_surface.objective} />
        <PixelWorldRadarVitalStrip locale={() => "zh"} renderState={() => rs} />
      </div>
    ));

    const meter = screen.getByTestId("pixel-world-objective-meter");
    expect(meter.getAttribute("aria-valuenow")).toBe("82");
    expect(meter.querySelectorAll(".pixel-world-objective-meter__seg--lit")).toHaveLength(8);
    expect(meter.querySelectorAll("a,button")).toHaveLength(0);
    expect(meter.textContent).toContain("推进 82%");

    const vitalsZh = screen.getByTestId("pixel-world-radar-vitals");
    expect(vitalsZh.textContent).toContain("干线 1畅 · 1限");
    expect(vitalsZh.textContent).toContain("微仓 2稳 · 1警");
    expect(vitalsZh.textContent).toContain("◈ 1 信标");
    expect(vitalsZh.textContent).toContain("⚡ 1 锋面");
    zhView.unmount();

    core.state.locale = "en";
    render(() => (
      <div>
        <PixelWorldObjectiveProgressMeter locale={() => "en"} objective={() => rs.commercial_surface.objective} />
        <PixelWorldRadarVitalStrip locale={() => "en"} renderState={() => rs} />
      </div>
    ));
    expect(screen.getByTestId("pixel-world-objective-meter").textContent).toContain("82%");
    const vitalsEn = screen.getByTestId("pixel-world-radar-vitals");
    expect(vitalsEn.textContent).toContain("Routes 1 OK · 1 Slow");
    expect(vitalsEn.textContent).toContain("Depots 2 OK · 1 Warn");
    expect(vitalsEn.textContent).toContain("◈ 1 Beacons");
    expect(vitalsEn.textContent).toContain("⚡ 1 Storm");
  });
});
