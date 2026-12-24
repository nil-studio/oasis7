import { cleanup, fireEvent, render } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { afterEach, describe, expect, it, vi } from "vitest";
import { drawMineralAndFacilityTethers } from "./pixel_world_canvas_topology.js";
import { drawIndustrialExtractionAndPowerFlows } from "./pixel_world_industrial_telemetry.js";
import {
  PixelWorldTacticalRadar,
  PixelWorldZoomTierControls,
} from "./pixel_world_radar_minimap.jsx";
import {
  drawFacilityBlueprintMicroDetail,
  drawMacroStrategicFacilityNode,
  drawMacroStrategicHubEmblem,
  drawMacroStrategicRoverVector,
  drawMineralBlueprintMicroDetail,
  drawRoverBlueprintMicroDetail,
  drawStationBlueprintMicroDetail,
  drawZoomScaledConvoyHaulerPod,
} from "./pixel_world_zoom_blueprint.js";
import {
  describeZoomTierBadge,
  isPointOccludedByDomHud,
  resolveSemanticZoomProfile,
  resolveSmartDoubleClickZoom,
  resolveVisibleStageCenter,
} from "./pixel_world_zoom_lod.js";

function createRecordingCanvasContext() {
  const texts = [];
  const rects = [];
  const arcs = [];
  const lines = [];
  let strokes = 0;
  let fills = 0;
  return {
    texts,
    rects,
    arcs,
    lines,
    get strokes() {
      return strokes;
    },
    get fills() {
      return fills;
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
    arc(x, y, r) {
      arcs.push({ x, y, r });
    },
    fill() {
      fills += 1;
    },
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
      return { width: String(s || "").length * 6.5 };
    },
    fillText(text, x, y) {
      texts.push({ text: String(text), x, y });
    },
  };
}

describe("Round 27 4-tier blueprint zoom micro-geometry, macro strategic symbology, high-zoom mineral tethers, and radar drag-zoom", () => {
  afterEach(() => {
    cleanup();
    document.body.classList.remove("pixel-world-focus-active");
    document.getElementById("viewer-decision-area")?.remove();
    vi.restoreAllMocks();
  });

  it("supports 4-tier semantic zoom (50% macro -> 100% tactical -> 200% closeup -> 280% blueprint) and double-click zoom cycle", () => {
    const macro = resolveSemanticZoomProfile({ zoom: 0.5 });
    expect(macro.zoom).toBe(0.5);
    expect(macro.tier).toBe("macro");
    expect(macro.isMacro).toBe(true);
    expect(macro.isCloseUp).toBe(false);

    const blueprint = resolveSemanticZoomProfile({ zoom: 2.8 });
    expect(blueprint.tier).toBe("blueprint");
    expect(blueprint.isBlueprint).toBe(true);
    expect(blueprint.isCloseUp).toBe(true);
    expect(blueprint.spriteScale).toBeGreaterThan(1.7);
    expect(describeZoomTierBadge({ zoom: 2.8 }, true).label).toBe("蓝图");
    expect(describeZoomTierBadge({ zoom: 2.8 }, false).label).toBe("Blueprint");

    expect(resolveSmartDoubleClickZoom(1.0)).toBe(1.95);
    expect(resolveSmartDoubleClickZoom(1.95)).toBe(2.75);
    expect(resolveSmartDoubleClickZoom(2.75)).toBe(1);
  });

  it("renders macro strategic command symbology and blueprint procedural micro-geometry with numerical LiDAR azimuth", () => {
    const ctx = createRecordingCanvasContext();
    const renderState = {
      world_bounds: { width_cm: 10_000_000, depth_cm: 6_000_000 },
      locations: [
        { id: "loc-0", name: "North Refinery", pos: { x_cm: 3_000_000, y_cm: 3_000_000, z_cm: 0 } },
      ],
    };
    const agent = {
      id: "agent-0",
      name: "Relay Inspector 0",
      location_id: "loc-0",
      pos: { x_cm: 4_800_000, y_cm: 2_200_000, z_cm: 0 },
    };

    expect(drawMacroStrategicHubEmblem(ctx, { x: 300, y: 260 }, true, false, true, false)).toBe(true);
    expect(
      drawMacroStrategicRoverVector(
        ctx,
        agent,
        { x: 460, y: 200 },
        "inspector",
        { atDegradedDepot: false },
        false,
        false,
        renderState,
        1440,
        900,
        { zoom: 0.5, pan_x_px: 0, pan_y_px: 0 },
      ),
    ).toBe(true);
    expect(drawMacroStrategicFacilityNode(ctx, { kind: "radiation_power" }, { x: 380, y: 240 }, false, false)).toBe(true);

    const ctxBp = createRecordingCanvasContext();
    drawStationBlueprintMicroDetail(ctxBp, { x: 500, y: 400 }, 24, 18, 38, 30, true, false, 900, true);
    expect(ctxBp.texts.some((t) => t.text === "B1")).toBe(true);
    expect(ctxBp.arcs.length).toBeGreaterThanOrEqual(2);

    drawRoverBlueprintMicroDetail(
      ctxBp,
      agent,
      { x: 640, y: 310 },
      18,
      14,
      "inspector",
      renderState,
      1440,
      900,
      { zoom: 2.8, pan_x_px: 0, pan_y_px: 0 },
      true,
    );
    expect(ctxBp.texts.some((t) => /^\d{3}°$/.test(t.text))).toBe(true);

    drawFacilityBlueprintMicroDetail(ctxBp, { kind: "radiation_power" }, { x: 540, y: 360 }, true);
    drawFacilityBlueprintMicroDetail(ctxBp, { kind: "smelter" }, { x: 580, y: 420 }, true);
    drawMineralBlueprintMicroDetail(ctxBp, { x: 420, y: 360 }, 20, [56, 189, 248], true);

    const rectsBeforeConvoy = ctxBp.rects.length;
    drawZoomScaledConvoyHaulerPod(
      ctxBp,
      480,
      390,
      1,
      0,
      0,
      1,
      false,
      resolveSemanticZoomProfile({ zoom: 2.8 }),
    );
    // Lead tractor + trailing articulated car + coupler + energy wake + beacon >= 5 rects
    expect(ctxBp.rects.length - rectsBeforeConvoy).toBeGreaterThanOrEqual(5);
  });

  it("preserves mineral extraction tethers and flowing ore streams at deep 280% blueprint zoom", () => {
    const renderState = {
      world_bounds: { width_cm: 10_000_000, depth_cm: 6_000_000 },
      locations: [
        { id: "loc-0", name: "North Refinery", pos: { x_cm: 2_500_000, y_cm: 3_000_000, z_cm: 0 } },
      ],
      fragment_terrain: [
        {
          id: "frag-far",
          location_id: "loc-0",
          dominant_compound: "water_ice",
          pos: { x_cm: 4_800_000, y_cm: 1_900_000, z_cm: 0 },
        },
      ],
    };
    const deepCam = { zoom: 2.8, pan_x_px: 240, pan_y_px: 60 };
    const ctxTether = createRecordingCanvasContext();
    drawMineralAndFacilityTethers(ctxTether, renderState, 1200, 800, deepCam, null, 400, () => {});
    expect(ctxTether.strokes).toBeGreaterThanOrEqual(1);

    const ctxFlow = createRecordingCanvasContext();
    const flowStats = drawIndustrialExtractionAndPowerFlows(ctxFlow, renderState, 1200, 800, deepCam, 800);
    expect(flowStats.mineralStreams).toBe(1);
  });

  it("centers zoomed targets in upper visible sky above default World decision HUD and supports interactive Radar drag & wheel zoom", () => {
    // 1. Without bottom decision HUD -> exact vertical midpoint (450)
    expect(resolveVisibleStageCenter(1440, 900)).toEqual({ x: 720, y: 450 });

    // 2. With default non-cinematic World #viewer-decision-area mounted -> upper sky (315 = 35% of 900)
    const decisionEl = document.createElement("section");
    decisionEl.id = "viewer-decision-area";
    decisionEl.getBoundingClientRect = () => ({ left: 20, top: 680, right: 1420, bottom: 884, width: 1400, height: 204 });
    document.body.appendChild(decisionEl);
    expect(resolveVisibleStageCenter(1440, 900)).toEqual({ x: 720, y: 315 });

    // 3. Occlusion check for entities behind opaque HUD cards
    const hudRects = [{ left: 20, top: 680, right: 940, bottom: 884 }];
    expect(isPointOccludedByDomHud({ x: 320, y: 760 }, hudRects)).toBe(true);
    expect(isPointOccludedByDomHud({ x: 320, y: 320 }, hudRects)).toBe(false);

    // 4. 3x Blueprint preset + interactive Radar pointer-drag panning and wheel zooming
    const [cam, setCam] = createSignal({ zoom: 1.5, pan_x_px: 0, pan_y_px: 0 });
    const pannedRatios = [];
    const view = render(() => (
      <div>
        <PixelWorldZoomTierControls
          locale={() => "zh-CN"}
          cameraState={cam}
          onSetZoom={(z) => setCam({ zoom: z, pan_x_px: 0, pan_y_px: 0 })}
        />
        <PixelWorldTacticalRadar
          locale={() => "zh-CN"}
          cameraState={cam}
          onPanToRatio={(rx, ry) => pannedRatios.push({ rx, ry })}
          onSetZoom={(z) => setCam((prev) => ({ ...prev, zoom: z }))}
          renderState={() => ({
            world_bounds: { width_cm: 10_000_000, depth_cm: 6_000_000 },
            locations: [{ id: "loc-0", name: "北极精炼站", pos: { x_cm: 2_500_000, y_cm: 1_800_000, z_cm: 0 } }],
            agents: [{ id: "agent-0", name: "巡检车0号", pos: { x_cm: 3_500_000, y_cm: 1_600_000, z_cm: 0 } }],
          })}
        />
      </div>
    ));

    fireEvent.click(view.getByTestId("pixel-world-zoom-preset-blueprint"));
    expect(view.getByTestId("pixel-world-zoom-tier-badge").textContent).toBe("蓝图");
    expect(cam().zoom).toBe(2.8);

    const radarSvg = view.getByTestId("tactical-radar-svg");
    radarSvg.getBoundingClientRect = () => ({ left: 0, top: 0, width: 200, height: 106 });

    fireEvent.pointerDown(radarSvg, { clientX: 60, clientY: 40, pointerId: 1 });
    fireEvent.pointerMove(radarSvg, { clientX: 140, clientY: 75, pointerId: 1 });
    fireEvent.pointerUp(radarSvg, { pointerId: 1 });
    expect(pannedRatios.length).toBe(2);
    expect(pannedRatios[1].rx).toBeGreaterThan(pannedRatios[0].rx);

    fireEvent.wheel(radarSvg, { deltaY: -120 });
    expect(cam().zoom).toBeGreaterThan(2.8);
  });
});
