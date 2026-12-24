import { cleanup, fireEvent, render } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  drawSiteExchangeBeacons,
  drawSpatialCrisisOverlays,
} from "./pixel_world_beacons_crises.js";
import { createPixelWorldBevyBridge } from "./pixel_world_bevy_bridge.js";
import {
  drawHotspotMicroCallout,
  drawIndustrialFacilityModule,
  drawTacticalCoordinateAxes,
  drawTacticalScaleRuler,
} from "./pixel_world_canvas_topology.js";
import { PixelWorldZoomTierControls } from "./pixel_world_radar_minimap.jsx";
import {
  computeAutoFitWorldCamera,
  computeWorldProjectedRadiusPx,
  drawBlueprintTetherRangeCallouts,
  drawDepotRangeGraduations,
  drawMacroPlanetarySectorFrame,
  drawWorldLockedCartographicGrid,
  resolveDepotPerimeterGaugeAnchor,
} from "./pixel_world_zoom_cartography.js";
import { resolveSemanticZoomProfile } from "./pixel_world_zoom_lod.js";

function createRecordingCanvasContext() {
  const texts = [];
  const rects = [];
  const lines = [];
  let strokes = 0;
  return {
    texts,
    rects,
    lines,
    get strokes() {
      return strokes;
    },
    fillStyle: "",
    strokeStyle: "",
    lineWidth: 1,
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
    arc() {},
    fill() {},
    stroke() {
      strokes += 1;
    },
    fillRect(x, y, w, h) {
      rects.push({ x, y, w, h });
    },
    strokeRect() {
      strokes += 1;
    },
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

describe("Round 28 world-locked zoom cartography, 50% planetary survey sector frame, true depot radius & arc docking, and 1-click Zoom/Fit", () => {
  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
  });

  it("anchors multi-scale cartographic grid 1:1 to world kilometer coordinates and renders 50% Planetary Survey Sector Frame", () => {
    const renderState = {
      world_bounds: { width_cm: 10_000_000, depth_cm: 5_000_000 },
      locations: [{ id: "loc-0", pos: { x_cm: 2_500_000, y_cm: 1_800_000, z_cm: 0 } }],
    };

    const ctxBp = createRecordingCanvasContext();
    const bpGrid = drawWorldLockedCartographicGrid(
      ctxBp,
      renderState,
      1440,
      900,
      { zoom: 2.8, pan_x_px: 180, pan_y_px: -90 },
    );
    expect(bpGrid.worldLocked).toBe(true);
    expect(bpGrid.majorLines).toBeGreaterThan(2);
    expect(bpGrid.minorLines).toBeGreaterThan(bpGrid.majorLines);
    expect(bpGrid.cadSubLines).toBeGreaterThan(bpGrid.minorLines);
    // Sector frame stays hidden above 94% zoom
    expect(
      drawMacroPlanetarySectorFrame(ctxBp, renderState, 1440, 900, { zoom: 2.8, pan_x_px: 0, pan_y_px: 0 }, false),
    ).toBe(false);

    const ctxMacro = createRecordingCanvasContext();
    expect(
      drawMacroPlanetarySectorFrame(ctxMacro, renderState, 1440, 900, { zoom: 0.5, pan_x_px: 0, pan_y_px: 0 }, false),
    ).toBe(true);
    expect(ctxMacro.texts.some((t) => t.text.includes("PLANETARY SURVEY SECTOR"))).toBe(true);
    expect(ctxMacro.texts.some((t) => t.text.includes("100 × 50 km · ORBITAL HOLOMAP"))).toBe(true);
    expect(ctxMacro.texts.some((t) => t.text === "SECTOR A1 · NW")).toBe(true);
    expect(ctxMacro.texts.some((t) => t.text === "SECTOR B2 · SE")).toBe(true);
  });

  it("projects true physical micro-depot coverage radius above 290px and docks capacity gauge onto visible perimeter arc", () => {
    const bounds = { width_cm: 10_000_000, depth_cm: 5_000_000 };
    const pos = { x_cm: 2_550_000, y_cm: 1_850_000, z_cm: 0 };

    const r100 = computeWorldProjectedRadiusPx(pos, 850_000, bounds, 1440, 900, { zoom: 1 });
    const r280 = computeWorldProjectedRadiusPx(pos, 850_000, bounds, 1440, 900, { zoom: 2.8 });
    expect(r280).toBeGreaterThan(290);
    expect(r280 / r100).toBeCloseTo(2.8, 1);

    // When top crest (y = 320 - 333 - 10 = -23) goes above topSafeLimit (122), anchor docks onto visible upper arc
    const arcAnchor = resolveDepotPerimeterGaugeAnchor({ x: 520, y: 320 }, 333, 1440, 900, 964, 122);
    expect(arcAnchor).toBeTruthy();
    expect(arcAnchor.onArc).toBe(true);
    expect(arcAnchor.y).toBeGreaterThanOrEqual(122);

    const ctxGrad = createRecordingCanvasContext();
    drawDepotRangeGraduations(ctxGrad, { x: 520, y: 320 }, r280, false, resolveSemanticZoomProfile({ zoom: 2.8 }));
    expect(ctxGrad.strokes).toBe(1);
    expect(ctxGrad.lines.length).toBeGreaterThanOrEqual(48);
  });

  it("declutters secondary pills at 50% Macro while expanding hotspot labels, Vernier scale bar, and inline tether callouts at >= 200% zoom", () => {
    const macroProfile = resolveSemanticZoomProfile({ zoom: 0.5 });
    expect(macroProfile.showSecondaryFacilityPills).toBe(false);
    expect(macroProfile.showSecondaryAgentPills).toBe(false);
    expect(macroProfile.showSecondaryBeaconPills).toBe(false);

    const macroPills = [];
    const ctx = createRecordingCanvasContext();
    const rs = {
      world_bounds: { width_cm: 10_000_000, depth_cm: 5_000_000 },
      locations: [{ id: "loc-0", name: "North Refinery", pos: { x_cm: 2_550_000, y_cm: 1_850_000, z_cm: 0 } }],
      module_visual_entities: [
        { id: "mod-1", kind: "smelter", label: "Arc Smelter Mk1", location_id: "loc-0", pos: { x_cm: 4_100_000, y_cm: 1_300_000, z_cm: 0 } },
      ],
      fragment_terrain: [
        { id: "frag-1", location_id: "loc-0", dominant_compound: "iron_nickel_alloy", pos: { x_cm: 1_850_000, y_cm: 1_360_000, z_cm: 0 } },
      ],
      site_beacons: [
        { id: "bcn-1", site_id: "loc-0", side: "buy", material_kind: "alloy_plate", remaining_qty: 8, pos: { x_cm: 3_200_000, y_cm: 2_400_000, z_cm: 0 } },
      ],
      spatial_crises: [
        { id: "crs-1", kind: "solar_storm", phase: "forecast", remaining_lead_ticks: 3, label: "East Ridge Solar Storm Front", pos: { x_cm: 6_500_000, y_cm: 2_400_000, z_cm: 0 } },
      ],
      visual_hotspots: [
        { id: "hs-1", kind: "blocker", label: "North Sector Radiation Alert", pos: { x_cm: 3_000_000, y_cm: 2_600_000, z_cm: 0 } },
      ],
    };

    const macroCam = { zoom: 0.5, pan_x_px: 0, pan_y_px: 0 };
    drawIndustrialFacilityModule(ctx, rs.module_visual_entities[0], { x: 480, y: 320 }, 0, false, false, false, 400, "Arc Smelter Mk1", (_c, t) => macroPills.push(t), null, 1440, 900, macroCam);
    drawSiteExchangeBeacons(ctx, rs, 1440, 900, macroCam, null, false, 400, (_c, t) => macroPills.push(t), null);
    drawSpatialCrisisOverlays(ctx, rs, 1440, 900, macroCam, null, false, 400, (_c, t) => macroPills.push(t), null);
    expect(macroPills).not.toContain("Arc Smelter Mk1");
    expect(macroPills.some((p) => p.includes("BID Alloy Plate"))).toBe(false);
    expect(macroPills).toContain("⏱ Forecast T-3");

    // Close-Up / Blueprint: full untruncated hotspot label, inline tether metrics, X-axis obstacle seeding, and Vernier magnification stamp
    const closeCam = { zoom: 2.21, pan_x_px: 260, pan_y_px: 40 };
    const closePills = [];
    drawHotspotMicroCallout(ctx, rs.visual_hotspots[0], { x: 620, y: 480 }, rs, 1440, 900, closeCam, false, (_c, t) => closePills.push(t), false);
    expect(closePills).toContain("! North Sector Radiation Alert");

    const tetherCount = drawBlueprintTetherRangeCallouts(ctx, rs, 1440, 900, closeCam, false, (_c, t) => closePills.push(t));
    expect(tetherCount).toBeGreaterThanOrEqual(1);
    expect(closePills.some((p) => p.includes("km · Fe-Ni") || p.includes("🔥"))).toBe(true);

    const seededObstacles = [];
    drawTacticalCoordinateAxes(ctx, { ...rs, selection: { kind: "location", id: "loc-0" } }, 1440, 900, closeCam, null, null, seededObstacles);
    expect(seededObstacles.some((b) => b.top < 110)).toBe(true);

    const rulerCtx = createRecordingCanvasContext();
    drawTacticalScaleRuler(rulerCtx, rs, 1440, 900, closeCam, false, null, null);
    expect(rulerCtx.texts.some((t) => t.text === "2.21×")).toBe(true);
  });

  it("supports 1-click zoomInspectSelection step cycle and auto-fit world camera framing", () => {
    const rs = {
      world_bounds: { width_cm: 10_000_000, depth_cm: 5_000_000 },
      selection: { kind: "location", id: "loc-0" },
      locations: [
        { id: "loc-0", name: "North Hub", pos: { x_cm: 2_500_000, y_cm: 1_800_000, z_cm: 0 } },
        { id: "loc-1", name: "East Hub", pos: { x_cm: 7_800_000, y_cm: 2_900_000, z_cm: 0 } },
      ],
      agents: [
        { id: "agent-0", name: "Rover 0", location_id: "loc-0", pos: { x_cm: 3_600_000, y_cm: 1_500_000, z_cm: 0 } },
      ],
    };

    const fitCam = computeAutoFitWorldCamera(rs, 1440, 900, 1424);
    expect(fitCam.zoom).toBeGreaterThanOrEqual(0.54);
    expect(fitCam.zoom).toBeLessThanOrEqual(1.85);

    const camHistory = [];
    const canvas = document.createElement("canvas");
    canvas.width = 1280;
    canvas.height = 720;
    canvas.getBoundingClientRect = () => ({ left: 0, top: 0, width: 1280, height: 720 });
    canvas.getContext = () => createRecordingCanvasContext();
    const bridge = createPixelWorldBevyBridge({
      onEvent: (ev) => {
        if (ev?.type === "camera_state_changed") camHistory.push(ev.camera);
      },
    });
    bridge.mount(canvas, rs);

    expect(bridge.zoomInspectSelection()).toBe(true);
    expect(camHistory.at(-1)?.zoom).toBe(1.95);
    expect(bridge.zoomInspectSelection()).toBe(true);
    expect(camHistory.at(-1)?.zoom).toBe(2.75);
    expect(bridge.fitWorldBounds()).toBe(true);
    expect(camHistory.at(-1)?.zoom).toBeLessThan(2.0);
    bridge.unmount();

    let fitClicks = 0;
    const [cam] = createSignal({ zoom: 2.2, pan_x_px: 0, pan_y_px: 0 });
    const controls = render(() => (
      <PixelWorldZoomTierControls
        locale={() => "en"}
        cameraState={cam}
        onSetZoom={() => {}}
        onFitWorld={() => { fitClicks += 1; }}
      />
    ));
    fireEvent.click(controls.getByTestId("pixel-world-zoom-fit-all"));
    expect(fitClicks).toBe(1);
  });
});
