import { cleanup, fireEvent, render, screen, waitFor, within } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  computeCoordinateAxisTicks,
  hitTestTacticalCorridor,
  resolveDeconflictedStampPosition,
} from "./pixel_world_canvas_topology.js";
import { createPixelWorldBevyBridge } from "./pixel_world_bevy_bridge.js";
import { formatPixelWorldHoverLabel } from "./pixel_world_radar_minimap.jsx";
import { pixelWorldVisualState } from "./pixel_world_visual_clarity.jsx";
import { toCanvasPoint } from "./pixel_world_hotspot_projection.js";
import {
  HEAVY_UI_TEST_TIMEOUT_MS,
  cleanupMountedHost,
  renderPixelWorldHost,
  sampleSnapshot as hostSampleSnapshot,
  useTestRustRenderState,
} from "./pixel_world_host_test_support.jsx";

describe("Round 15 calibrated world axes, interactive mineral/corridor hover & selection, target cycle, and station topology hub", () => {
  let appDispose = null;

  afterEach(() => {
    appDispose?.();
    appDispose = null;
    cleanup();
    cleanupMountedHost();
    document.body.innerHTML = "";
  });

  it("computes calibrated X/Y world-kilometer coordinate ticks and deconflicts landmark stamps near hotspot beacons", () => {
    const bounds = { width_cm: 10_000_000, depth_cm: 5_000_000 };
    const baseTicks = computeCoordinateAxisTicks(bounds, 1440, 900, { zoom: 1, pan_x_px: 0, pan_y_px: 0 });
    expect(baseTicks).not.toBeNull();
    expect(baseTicks.xTicks.map((t) => t.label)).toEqual(["20 km", "40 km", "60 km", "80 km"]);
    expect(baseTicks.yTicks.map((t) => t.label)).toEqual(["10 km", "20 km", "30 km", "40 km"]);

    const zoomedTicks = computeCoordinateAxisTicks(bounds, 1440, 900, { zoom: 2.2, pan_x_px: 0, pan_y_px: 0 });
    expect(zoomedTicks.stepCm).toBeLessThan(baseTicks.stepCm);

    const locPt = toCanvasPoint(
      { x_cm: 6_100_000, y_cm: 2_200_000, z_cm: 0 },
      bounds,
      1440,
      900,
      { zoom: 1, pan_x_px: 0, pan_y_px: 0 },
    );
    const conflictState = {
      world_bounds: bounds,
      visual_hotspots: [
        { id: "hs-1", kind: "goal", pos: { x_cm: 6_250_000, y_cm: 2_090_000, z_cm: 0 } },
      ],
    };
    const deconflicted = resolveDeconflictedStampPosition(
      locPt,
      conflictState,
      1440,
      900,
      { zoom: 1, pan_x_px: 0, pan_y_px: 0 },
    );
    expect(deconflicted.bx).toBeCloseTo(locPt.x - 19, 1);

    const clear = resolveDeconflictedStampPosition(
      locPt,
      { world_bounds: bounds, visual_hotspots: [] },
      1440,
      900,
      { zoom: 1, pan_x_px: 0, pan_y_px: 0 },
    );
    expect(clear.bx).toBeCloseTo(locPt.x + 19, 1);
  });

  it("supports mineral deposit and supply corridor hover readouts and routes clicks to authoritative hubs", () => {
    const renderState = {
      locale: "zh",
      world_bounds: { width_cm: 10_000_000, depth_cm: 5_000_000 },
      locations: [
        { id: "loc-1", name: "南麓转运枢纽", label: "南麓转运枢纽", pos: { x_cm: 6_100_000, y_cm: 2_200_000, z_cm: 0 } },
        { id: "loc-2", name: "东脊采掘前哨", label: "东脊采掘前哨", pos: { x_cm: 8_100_000, y_cm: 1_550_000, z_cm: 0 } },
      ],
      agents: [],
      module_visual_entities: [],
      fragment_terrain: [
        {
          id: "frag-4",
          location_id: "loc-2",
          dominant_compound: "rare_earth_oxide",
          footprint_cm: 410_000,
          color: [167, 139, 250],
          pos: { x_cm: 7_420_000, y_cm: 1_280_000, z_cm: 0 },
        },
      ],
      links: [
        {
          id: "route-relay-outpost",
          kind: "logistics_route",
          status: "degraded",
          source_location_id: "loc-1",
          target_location_id: "loc-2",
          from: { x_cm: 6_100_000, y_cm: 2_200_000, z_cm: 0 },
          to: { x_cm: 8_100_000, y_cm: 1_550_000, z_cm: 0 },
        },
      ],
    };
    const visual = pixelWorldVisualState(renderState);

    const fragHover = formatPixelWorldHoverLabel(visual, { kind: "fragment", id: "frag-4" }, "zh");
    expect(fragHover).toEqual({
      kindBadge: "矿脉",
      name: "稀土氧化物矿",
      spatial: "东脊采掘前哨 · 矿带 4.1 km · 74.2 km, 12.8 km",
    });

    const routeHover = formatPixelWorldHoverLabel(visual, { kind: "route", id: "route-relay-outpost" }, "zh");
    expect(routeHover.kindBadge).toBe("补给走廊");
    expect(routeHover.name).toBe("南麓转运枢纽 → 东脊采掘前哨");
    expect(routeHover.spatial).toContain("⚠ 降级限流");
    expect(routeHover.spatial).toContain("21 km");

    // Verify corridor midpoint hit test
    const fromPt = toCanvasPoint(renderState.links[0].from, renderState.world_bounds, 960, 540, { zoom: 1, pan_x_px: 0, pan_y_px: 0 });
    const toPt = toCanvasPoint(renderState.links[0].to, renderState.world_bounds, 960, 540, { zoom: 1, pan_x_px: 0, pan_y_px: 0 });
    const midCorridorHit = hitTestTacticalCorridor(
      { x: (fromPt.x + toPt.x) / 2, y: (fromPt.y + toPt.y) / 2 },
      renderState,
      960,
      540,
      { zoom: 1, pan_x_px: 0, pan_y_px: 0 },
    );
    expect(midCorridorHit).toEqual({
      kind: "route",
      id: "route-relay-outpost",
      selectLocationId: "loc-2",
    });

    // Verify bridge pointer hover + click on mineral deposit emits fragment hover & selects owning location
    const events = [];
    const canvas = document.createElement("canvas");
    canvas.width = 960;
    canvas.height = 540;
    canvas.getBoundingClientRect = () => ({ left: 0, top: 0, width: 960, height: 540 });
    canvas.getContext = () => ({
      clearRect() {},
      fillRect() {},
      strokeRect() {},
      beginPath() {},
      moveTo() {},
      lineTo() {},
      stroke() {},
      arc() {},
      fill() {},
      closePath() {},
      save() {},
      restore() {},
      setLineDash() {},
      fillText() {},
      measureText: (txt) => ({ width: String(txt).length * 7 }),
      setTransform() {},
    });
    const bridge = createPixelWorldBevyBridge({ onEvent: (ev) => events.push(ev) });
    bridge.mount(canvas, renderState);
    const fragPt = toCanvasPoint(renderState.fragment_terrain[0].pos, renderState.world_bounds, 960, 540, { zoom: 1, pan_x_px: 0, pan_y_px: 0 });

    canvas.dispatchEvent(new MouseEvent("pointermove", { clientX: fragPt.x, clientY: fragPt.y, bubbles: true }));
    expect(events.some((e) => e.type === "hover_entity" && e.selection?.kind === "fragment" && e.selection?.id === "frag-4")).toBe(true);

    canvas.dispatchEvent(new MouseEvent("click", { clientX: fragPt.x, clientY: fragPt.y, bubbles: true }));
    expect(events.some((e) => e.type === "select_entity" && e.selection?.kind === "location" && e.selection?.id === "loc-2")).toBe(true);
    bridge.unmount();
  });

  it("cycles across stage targets from the top selection pill ‹/› controls", async () => {
    useTestRustRenderState();
    const snap = hostSampleSnapshot();
    snap.model.locations = {
      ...snap.model.locations,
      "loc-extra": {
        id: "loc-extra",
        name: "东脊前哨",
        pos: { x_cm: 7_200_000, y_cm: 1_600_000, z_cm: 0 },
      },
    };
    await renderPixelWorldHost(snap, "?test_api=1&connect=0&locale=zh", "zh");

    await waitFor(() => {
      expect(screen.getByTestId("pixel-world-selection-cycle")).toBeInTheDocument();
    });
    const indexReadout = screen.getByTestId("pixel-world-selection-index");
    const initialText = indexReadout.textContent;
    expect(initialText).toMatch(/^\d+\/\d+$/);

    fireEvent.click(screen.getByTestId("pixel-world-selection-next"));
    await waitFor(() => {
      expect(screen.getByTestId("pixel-world-selection-index").textContent).not.toBe(initialText);
    });
  }, HEAVY_UI_TEST_TIMEOUT_MS);

  it("surfaces StationTopologyLinks bidirectional facility/hub jumps, Facility target metadata, and compact rows=2 chat composer", async () => {
    vi.resetModules();
    window.history.replaceState({}, "", "/software_safe.html?test_api=1&connect=0&hosted_bootstrap=0&locale=zh");
    const core = await import("./legacy_core.js");
    const { mountViewerApp } = await import("./viewer_app.jsx");
    await core.initializeSoftwareSafeCore();
    const root = document.createElement("div");
    document.body.appendChild(root);
    appDispose = mountViewerApp(root);

    core.state.auth = {
      ...core.state.auth,
      available: true,
      playerId: "player-r15",
      publicKey: "oc:pk:r15",
      privateKey: "r15-priv",
      source: "local_test_api_ephemeral",
      registrationStatus: "registered",
      runtimeStatus: "registered",
      boundAgentId: "agent-0",
    };
    core.injectSnapshot({
      time: 15,
      config: { space: { width_cm: 10_000_000, depth_cm: 5_000_000, height_cm: 1_000_000 } },
      model: {
        agents: {
          "agent-0": {
            id: "agent-0",
            name: "中继巡检员 0 号",
            location_id: "loc-0",
            pos: { x_cm: 4_150_000, y_cm: 1_620_000, z_cm: 0 },
            resources: { electricity: 42 },
          },
        },
        locations: {
          "loc-0": {
            id: "loc-0",
            name: "北极精炼微仓",
            pos: { x_cm: 3_500_000, y_cm: 1_850_000, z_cm: 0 },
            profile: { radius_cm: 45_000 },
            resources: { iron_ingot: 48 },
            active_smelter_hearth: true,
          },
          "loc-1": {
            id: "loc-1",
            name: "南麓转运枢纽",
            pos: { x_cm: 6_100_000, y_cm: 2_200_000, z_cm: 0 },
            profile: { radius_cm: 36_000 },
            resources: { alloy_plate: 24 },
          },
        },
        module_visual_entities: {
          "smelter-alpha": {
            entity_id: "smelter-alpha",
            module_id: "runtime_factory",
            kind: "factory",
            factory_kind: "factory.smelter.mk1",
            label: "电弧精炼炉 Mk1",
            active_smelter_hearth: true,
            anchor: { type: "absolute", data: { pos: { x_cm: 4_700_000, y_cm: 1_450_000, z_cm: 0 } } },
          },
        },
        agent_player_bindings: { "agent-0": "player-r15" },
        agent_player_public_key_bindings: { "agent-0": "oc:pk:r15" },
      },
      player_gameplay: {
        micro_depot_facilities: [
          {
            facility_id: "depot-south-02",
            status: "degraded",
            location_id: "loc-1",
            throughput_remaining_units: 3,
            throughput_limit_units_per_epoch: 16,
            upkeep_paid: false,
          },
        ],
      },
    }, { returnState: false });

    const targetsPanel = document.getElementById("viewer-targets-panel");
    const detailsPanel = document.getElementById("viewer-details-panel");

    // Targets facility card surfaces thermal status and associated hub distance
    const facCard = within(targetsPanel).getByTestId("viewer-select-module-smelter-alpha");
    expect(facCard).toHaveTextContent("🔥 热态冶炼中");
    expect(facCard).toHaveTextContent("供能站点: 北极精炼微仓 · 距此 12.6 km");

    // Agent view uses compact rows=2 chat textarea & preserves structured continuity summary
    const chatBox = detailsPanel.querySelector("#agent-chat-message");
    expect(chatBox).toHaveAttribute("rows", "2");
    expect(detailsPanel.querySelector('[data-command-continuity="summary"]')).not.toBeNull();

    // Switch to Location loc-0 -> verify StationTopologyLinks bidirectional jump to facility & neighbor hub
    fireEvent.click(within(targetsPanel).getByTestId("viewer-select-location-loc-0"));
    await waitFor(() => {
      expect(within(detailsPanel).getByTestId("command-station-topology")).toBeInTheDocument();
    });
    expect(within(detailsPanel).getByTestId("command-location-view-map")).toHaveTextContent("查看地图");

    const neighborBtn = within(detailsPanel).getByTestId("command-location-jump-neighbor-loc-1");
    expect(neighborBtn).toHaveTextContent("南麓转运枢纽 · 26.2 km · ⚠ 微仓 19%");

    const jumpFacBtn = within(detailsPanel).getByTestId("command-location-jump-facility-smelter-alpha");
    expect(jumpFacBtn).toHaveTextContent("电弧精炼炉 Mk1");
    fireEvent.click(jumpFacBtn);
    await waitFor(() => {
      expect(core.state.selectedKind).toBe("module_visual");
      expect(core.state.selectedId).toBe("smelter-alpha");
    });
  }, HEAVY_UI_TEST_TIMEOUT_MS);
});
