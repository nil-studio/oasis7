import { cleanup, fireEvent, render, within } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { afterEach, describe, expect, it, vi } from "vitest";
import { createPixelWorldBevyBridge } from "./pixel_world_bevy_bridge.js";
import { toCanvasPoint } from "./pixel_world_hotspot_projection.js";
import {
  PixelWorldTacticalRadar,
  PixelWorldZoomTierControls,
} from "./pixel_world_radar_minimap.jsx";
import {
  computeAnchoredZoomCamera,
  describeZoomTierBadge,
  drawCloseUpSubGridAndInspectionPlates,
  isCanvasEntityWithinVisibleStage,
  resolveSemanticZoomProfile,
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
    font: "",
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
      return { width: String(s || "").length * 6.5 };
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

describe("Round 26 semantic zoom LOD, cursor/stage-center anchored zoom, orphan pill culling, and close-up sub-plates", () => {
  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
  });

  it("classifies macro, tactical, and closeup zoom profiles with bilingual tier badges", () => {
    const macro = resolveSemanticZoomProfile({ zoom: 0.63 });
    expect(macro.tier).toBe("macro");
    expect(macro.spriteScale).toBeLessThan(0.85);
    expect(macro.showMineralPills).toBe(false);
    expect(macro.showNominalDepotCapPills).toBe(false);
    expect(macro.showCallsignPills).toBe(false);
    expect(describeZoomTierBadge({ zoom: 0.63 }, true).label).toBe("全域");
    expect(describeZoomTierBadge({ zoom: 0.63 }, false).label).toBe("Macro");

    const tactical = resolveSemanticZoomProfile({ zoom: 1 });
    expect(tactical.tier).toBe("tactical");
    expect(tactical.spriteScale).toBe(1);
    expect(tactical.showMineralPills).toBe(true);

    const closeup = resolveSemanticZoomProfile({ zoom: 2.2 });
    expect(closeup.tier).toBe("closeup");
    expect(closeup.spriteScale).toBeGreaterThan(1.45);
    expect(describeZoomTierBadge({ zoom: 2.2 }, true).label).toBe("详查");
    expect(describeZoomTierBadge({ zoom: 2.2 }, false).label).toBe("Close-Up");
  });

  it("keeps the world coordinate under cursor or stage center locked across zoom changes", () => {
    const bounds = { width_cm: 10_000_000, depth_cm: 6_000_000 };
    const worldTarget = { x_cm: 2_550_000, y_cm: 1_850_000, z_cm: 0 };
    const width = 1440;
    const height = 900;

    // 1. Cursor-anchored wheel zoom: worldTarget screen coordinate under cursor stays fixed
    const cam0 = { zoom: 1, pan_x_px: 0, pan_y_px: 0 };
    const cursorPt = toCanvasPoint(worldTarget, bounds, width, height, cam0);
    const camZoomed = computeAnchoredZoomCamera(cam0, 2.2, width, height, cursorPt, 1424);
    const afterPt = toCanvasPoint(worldTarget, bounds, width, height, camZoomed);
    expect(Math.abs(afterPt.x - cursorPt.x)).toBeLessThanOrEqual(1.5);
    expect(Math.abs(afterPt.y - cursorPt.y)).toBeLessThanOrEqual(1.5);

    // 2. Visible-stage center lock when right drawer is open (rightSafeLimit = 964 -> center x = 498)
    const unpanned = toCanvasPoint(worldTarget, bounds, width, height, { zoom: 1, pan_x_px: 0, pan_y_px: 0 });
    const centeredCam = { zoom: 1, pan_x_px: Math.round(498 - unpanned.x), pan_y_px: Math.round(450 - unpanned.y) };
    const camClose = computeAnchoredZoomCamera(centeredCam, 2.21, width, height, null, 964);
    const afterCenteredPt = toCanvasPoint(worldTarget, bounds, width, height, camClose);
    expect(Math.abs(afterCenteredPt.x - 498)).toBeLessThanOrEqual(2);
    expect(Math.abs(afterCenteredPt.y - 450)).toBeLessThanOrEqual(2);
  });

  it("culls off-screen orphan entity pills and emits close-up sub-telemetry plates at >= 155% zoom", () => {
    expect(isCanvasEntityWithinVisibleStage({ x: -24, y: 320 }, 1440, 900, 964)).toBe(false);
    expect(isCanvasEntityWithinVisibleStage({ x: 1020, y: 320 }, 1440, 900, 964)).toBe(false);
    expect(isCanvasEntityWithinVisibleStage({ x: 480, y: 320 }, 1440, 900, 964)).toBe(true);

    const ctx = createRecordingCanvasContext();
    const pills = [];
    const renderState = {
      world_bounds: { width_cm: 10_000_000, depth_cm: 6_000_000 },
      locations: [
        {
          id: "loc-0",
          name: "North Refinery Depot",
          pos: { x_cm: 4_800_000, y_cm: 3_000_000, z_cm: 0 },
          resources: { iron_ingot: 48, water_ice: 32 },
        },
        {
          id: "loc-offscreen",
          name: "Far West Ghost Hub",
          pos: { x_cm: 100_000, y_cm: 3_000_000, z_cm: 0 },
          resources: { iron_ingot: 10 },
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
          pos: { x_cm: 5_200_000, y_cm: 2_700_000, z_cm: 0 },
          resources: { electricity: 42, repair_kit: 4 },
        },
      ],
      module_visual_entities: [
        {
          id: "mod-1",
          kind: "radiation_power",
          label: "North Power Array",
          location_id: "loc-0",
          pos: { x_cm: 5_300_000, y_cm: 3_300_000, z_cm: 0 },
        },
      ],
      fragment_terrain: [
        {
          id: "frag-1",
          dominant_compound: "iron_nickel_alloy",
          footprint_cm: 420_000,
          pos: { x_cm: 4_400_000, y_cm: 2_800_000, z_cm: 0 },
        },
      ],
    };

    const camClose = { zoom: 2.0, pan_x_px: 0, pan_y_px: 0 };
    const subGrid = drawCloseUpSubGridAndInspectionPlates(ctx, renderState, 1440, 900, camClose, false, () => {}, "subgrid");
    expect(subGrid.subGridLines).toBeGreaterThan(20);

    const plates = drawCloseUpSubGridAndInspectionPlates(
      ctx,
      renderState,
      1440,
      900,
      camClose,
      false,
      (_c, txt) => pills.push(txt),
      "plates",
    );
    expect(plates.subPlates).toBe(4);
    expect(pills.some((p) => p.includes("Iron Ingot ×48") && p.includes("13/16 u"))).toBe(true);
    expect(pills.some((p) => p.includes("⚡42") && p.includes("Repair Kit ×4"))).toBe(true);
    expect(pills.some((p) => p.includes("Grid → North Refinery Depot"))).toBe(true);
    expect(pills.some((p) => p.includes("Deposit Ø 4.2 km"))).toBe(true);

    // Bridge setZoom + wheel cursor-anchored zoom
    const events = [];
    const canvas = document.createElement("canvas");
    canvas.width = 960;
    canvas.height = 540;
    canvas.getBoundingClientRect = () => ({ left: 0, top: 0, width: 960, height: 540 });
    canvas.getContext = () => createRecordingCanvasContext();
    const bridge = createPixelWorldBevyBridge({
      onEvent: (ev) => {
        if (ev?.type === "camera_state_changed") events.push(ev.camera);
      },
    });
    bridge.mount(canvas, renderState);
    bridge.setZoom(2.0);
    expect(events.at(-1)?.zoom).toBe(2);
    canvas.dispatchEvent(new WheelEvent("wheel", { deltaY: -100, clientX: 300, clientY: 200, bubbles: true }));
    expect(events.at(-1)?.zoom).toBeCloseTo(2.24, 2);
    expect(events.at(-1)?.pan_x_px).not.toBe(0);
    bridge.unmount();
  });

  it("renders PixelWorldZoomTierControls presets and radar viewport reticle lens across macro and close-up zoom", () => {
    const [cam, setCam] = createSignal({ zoom: 1, pan_x_px: 0, pan_y_px: 0 });
    const view = render(() => (
      <div>
        <PixelWorldZoomTierControls
          locale={() => "en"}
          cameraState={cam}
          onSetZoom={(z) => setCam({ zoom: z, pan_x_px: 0, pan_y_px: 0 })}
        />
        <PixelWorldTacticalRadar
          locale={() => "en"}
          cameraState={cam}
          renderState={() => ({
            world_bounds: { width_cm: 10_000_000, depth_cm: 6_000_000 },
            locations: [{ id: "loc-0", name: "North Hub", pos: { x_cm: 2_500_000, y_cm: 1_800_000, z_cm: 0 } }],
            agents: [{ id: "agent-0", name: "Rover 0", pos: { x_cm: 3_500_000, y_cm: 1_600_000, z_cm: 0 } }],
          })}
        />
      </div>
    ));

    const tierBadge = view.getByTestId("pixel-world-zoom-tier-badge");
    expect(tierBadge.textContent).toBe("Tactical");

    fireEvent.click(view.getByTestId("pixel-world-zoom-preset-macro"));
    expect(tierBadge.textContent).toBe("Macro");
    expect(tierBadge.getAttribute("data-zoom-tier")).toBe("macro");
    const radarMacro = view.getByTestId("tactical-radar-svg");
    expect(within(radarMacro).getByTestId("radar-camera-viewport")).toBeTruthy();
    expect(radarMacro.textContent).toContain("FOV 192 km");

    fireEvent.click(view.getByTestId("pixel-world-zoom-preset-closeup"));
    expect(tierBadge.textContent).toBe("Close-Up");
    expect(tierBadge.getAttribute("data-zoom-tier")).toBe("closeup");
    expect(radarMacro.textContent).toContain("FOV 50 km");
  });
});
