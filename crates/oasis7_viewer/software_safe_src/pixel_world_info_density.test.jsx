import { cleanup, fireEvent, render } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { afterEach, describe, expect, it, vi } from "vitest";
import { syncGameplayBeaconsCrisesCallsign } from "./pixel_world_beacons_crises.js";
import { createPixelWorldBevyBridge } from "./pixel_world_bevy_bridge.js";
import {
  computeOrbitalSectorVitalSummary,
  cycleDensityMode,
  describeDensityModeBadge,
  drawUnifiedEntityTelemetryPlaques,
  formatMacroIntegratedHubLabel,
  resolveZoomInformationDensityBudget,
} from "./pixel_world_info_density.js";
import { PixelWorldZoomTierControls } from "./pixel_world_radar_minimap.jsx";
import {
  drawBlueprintTetherRangeCallouts,
  drawMacroPlanetarySectorFrame,
} from "./pixel_world_zoom_cartography.js";

function createRecordingCanvasContext() {
  const texts = [];
  const rects = [];
  return {
    texts,
    rects,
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

describe("Round 29 post-zoom information density governor, unified 2-row instrument plaques, macro integrated hub vitals, and Auto/Clean/Rich density toggle", () => {
  afterEach(() => {
    cleanup();
    syncGameplayBeaconsCrisesCallsign({});
    vi.restoreAllMocks();
  });

  it("calibrates zoom information density budgets across Auto, Clean, and Rich modes", () => {
    expect(cycleDensityMode("auto")).toBe("clean");
    expect(cycleDensityMode("clean")).toBe("rich");
    expect(cycleDensityMode("rich")).toBe("auto");
    expect(describeDensityModeBadge("clean", true).label).toBe("密度·精简");
    expect(describeDensityModeBadge("rich", false).label).toBe("Density·Rich");

    const autoMacro = resolveZoomInformationDensityBudget({ zoom: 0.5 }, "auto");
    expect(autoMacro.integrateMacroHubVitals).toBe(true);
    expect(autoMacro.useUnifiedPlaques).toBe(false);
    expect(autoMacro.maxOffscreenWayfinders).toBe(1);

    const autoClose = resolveZoomInformationDensityBudget({ zoom: 2.2 }, "auto");
    expect(autoClose.useUnifiedPlaques).toBe(true);
    expect(autoClose.suppressVisibleEndpointTetherPills).toBe(true);
    expect(autoClose.maxOffscreenWayfinders).toBe(2);

    const cleanClose = resolveZoomInformationDensityBudget({ zoom: 2.2 }, "clean");
    expect(cleanClose.useUnifiedPlaques).toBe(false);
    expect(cleanClose.showNominalDepotCapPills).toBe(false);
    expect(cleanClose.onlySelectedWayfinder).toBe(true);

    const richTactical = resolveZoomInformationDensityBudget({ zoom: 1.0 }, "rich");
    expect(richTactical.useUnifiedPlaques).toBe(true);
  });

  it("consolidates Hub, Rover, Facility, and Mineral close-up labels into Unified 2-Row Instrument Plaques and suppresses visible-endpoint duplicate tether tags", () => {
    syncGameplayBeaconsCrisesCallsign({
      ownerAgentId: "agent-0", ownerCustomCallsign: "North Anvil-01",
    });

    const rs = {
      world_bounds: { width_cm: 10_000_000, depth_cm: 5_000_000 },
      selection: { kind: "location", id: "loc-0" },
      locations: [
        {
          id: "loc-0",
          name: "North Refinery Depot",
          subsurface_pocket_revealed: true,
          pos: { x_cm: 4_800_000, y_cm: 2_500_000, z_cm: 0 },
          resources: { iron_ingot: 48, water_ice: 32, rare_earth_oxide: 14 },
        },
      ],
      micro_depot_facilities: [
        {
          facility_id: "depot-0",
          location_id: "loc-0",
          status: "active",
          throughput_remaining_units: 13,
          throughput_limit_units_per_epoch: 16,
          upkeep_paid: true,
        },
      ],
      agents: [
        {
          id: "agent-0",
          name: "Relay Inspector 0",
          location_id: "loc-0",
          pos: { x_cm: 5_500_000, y_cm: 2_100_000, z_cm: 0 },
          resources: { electricity: 42, repair_kit: 4, iron_ingot: 12 },
        },
      ],
      module_visual_entities: [
        {
          id: "mod-visible",
          kind: "beacon_relay",
          label: "North Relief Spire",
          location_id: "loc-0",
          pos: { x_cm: 4_100_000, y_cm: 3_100_000, z_cm: 0 },
        },
        {
          id: "mod-offscreen",
          kind: "smelter",
          label: "Far East Smelter",
          location_id: "loc-0",
          pos: { x_cm: 9_800_000, y_cm: 2_500_000, z_cm: 0 },
        },
      ],
      fragment_terrain: [
        {
          id: "frag-visible",
          location_id: "loc-0",
          dominant_compound: "iron_nickel_alloy",
          footprint_cm: 520_000,
          pos: { x_cm: 3_900_000, y_cm: 1_900_000, z_cm: 0 },
        },
      ],
    };

    const camClose = { zoom: 2.0, pan_x_px: 0, pan_y_px: 0 };
    const ctx = createRecordingCanvasContext();
    const obstacles = [];
    const counts = drawUnifiedEntityTelemetryPlaques(
      ctx,
      rs,
      1440,
      900,
      camClose,
      null,
      false,
      obstacles,
      "auto",
    );
    expect(counts).toEqual({
      hubPlaques: 1,
      roverPlaques: 1,
      facilityPlaques: 1,
      mineralPlaques: 1,
    });
    expect(ctx.texts.some((t) => t.text === "North Refinery Depot")).toBe(true);
    expect(ctx.texts.some((t) => t.text === "⬡ Geode")).toBe(true);
    expect(ctx.texts.some((t) => t.text.includes("Ingot×48 · H2O×32 · REE×14 · 13/16 u"))).toBe(true);
    expect(ctx.texts.some((t) => t.text.includes("\"North Anvil-01\""))).toBe(true);
    expect(ctx.texts.some((t) => t.text.includes("⚡42 · Repair×4 · Ingot×12"))).toBe(true);
    expect(ctx.texts.some((t) => t.text.includes("↔ North Refinery Depot · "))).toBe(true);
    expect(ctx.texts.some((t) => t.text.includes("Ø 5.2 km · Hub "))).toBe(true);

    // Visible-endpoint tether tags are suppressed (already inside the 2-row plaque), while cross-edge offscreen tether tags stay visible
    const tetherTags = [];
    drawBlueprintTetherRangeCallouts(ctx, rs, 1440, 900, camClose, false, (_c, txt) => tetherTags.push(txt), {
      suppressVisibleEndpoints: true,
    });
    expect(tetherTags.some((t) => t.includes("Fe-Ni"))).toBe(false);
    expect(tetherTags.some((t) => t.includes("📡"))).toBe(false);

    // Clean mode renders ONLY the selected entity's plaque (loc-0)
    const cleanCtx = createRecordingCanvasContext();
    const cleanCounts = drawUnifiedEntityTelemetryPlaques(cleanCtx, rs, 1440, 900, camClose, null, false, [], "clean");
    expect(cleanCounts).toEqual({ hubPlaques: 1, roverPlaques: 0, facilityPlaques: 0, mineralPlaques: 0 });
  });

  it("integrates Macro hub vital percentages, renders Orbital Sector Vital Header, and wires HUD density mode switcher to bridge", () => {
    const rs = {
      world_bounds: { width_cm: 10_000_000, depth_cm: 5_000_000 },
      locations: [
        { id: "loc-0", name: "North Refinery Depot", pos: { x_cm: 2_500_000, y_cm: 1_800_000, z_cm: 0 } },
        { id: "loc-2", name: "East Ridge Outpost", pos: { x_cm: 7_800_000, y_cm: 2_000_000, z_cm: 0 } },
      ],
      agents: [{ id: "agent-0", name: "Rover 0", pos: { x_cm: 3_500_000, y_cm: 1_600_000, z_cm: 0 } }],
      micro_depot_facilities: [
        { location_id: "loc-0", status: "active", throughput_remaining_units: 13, throughput_limit_units_per_epoch: 16, upkeep_paid: true },
        { location_id: "loc-2", status: "degraded", throughput_remaining_units: 3, throughput_limit_units_per_epoch: 16, upkeep_paid: false },
      ],
      spatial_crises: [{ id: "c-1", kind: "solar_storm", phase: "forecast", pos: { x_cm: 6_500_000, y_cm: 2_400_000, z_cm: 0 } }],
    };

    expect(formatMacroIntegratedHubLabel(rs.locations[0], "North Refinery Depot", rs, false)).toBe("North Refinery Depot · 81%");
    expect(formatMacroIntegratedHubLabel(rs.locations[1], "East Ridge Outpost", rs, false)).toBe("! East Ridge Outpost · 19%·unpaid");
    expect(computeOrbitalSectorVitalSummary(rs, false)).toBe("2 HUBS · 1 UNITS · AVG CAP 50% · ⚡1 ALERTS");

    const ctxMacro = createRecordingCanvasContext();
    drawMacroPlanetarySectorFrame(ctxMacro, rs, 1440, 900, { zoom: 0.5, pan_x_px: 0, pan_y_px: 0 }, false);
    expect(ctxMacro.texts.some((t) => t.text === "2 HUBS · 1 UNITS · AVG CAP 50% · ⚡1 ALERTS")).toBe(true);

    const canvas = document.createElement("canvas");
    canvas.width = 960;
    canvas.height = 540;
    canvas.getBoundingClientRect = () => ({ left: 0, top: 0, width: 960, height: 540 });
    canvas.getContext = () => createRecordingCanvasContext();
    const bridge = createPixelWorldBevyBridge();
    bridge.mount(canvas, rs);
    expect(bridge.getDensityMode()).toBe("auto");

    const [cam] = createSignal({ zoom: 2.0, pan_x_px: 0, pan_y_px: 0 });
    const view = render(() => (
      <PixelWorldZoomTierControls
        locale={() => "zh-CN"}
        cameraState={cam}
        onSetZoom={() => {}}
      />
    ));
    const btn = view.getByTestId("pixel-world-density-cycle");
    expect(btn.textContent).toBe("密度·自动");

    fireEvent.click(btn);
    expect(btn.textContent).toBe("密度·精简");
    expect(bridge.getDensityMode()).toBe("clean");

    fireEvent.click(btn);
    expect(btn.textContent).toBe("密度·详尽");
    expect(bridge.getDensityMode()).toBe("rich");
    bridge.unmount();
  });
});
