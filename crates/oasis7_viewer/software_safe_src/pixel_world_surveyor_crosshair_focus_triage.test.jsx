import { cleanup, fireEvent, screen, waitFor, within } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  canvasPointToWorldPos,
  drawIndustrialFacilityModule,
  drawSubsurfaceGeodeHalo,
  drawTacticalCoordinateAxes,
  drawTacticalScaleRuler,
  landmarkStampPalette,
} from "./pixel_world_canvas_topology.js";
import { createPixelWorldBevyBridge } from "./pixel_world_bevy_bridge.js";
import { toCanvasPoint } from "./pixel_world_hotspot_projection.js";
import {
  HEAVY_UI_TEST_TIMEOUT_MS,
  cleanupMountedHost,
  renderPixelWorldHost,
  sampleSnapshot as hostSampleSnapshot,
  useTestRustRenderState,
} from "./pixel_world_host_test_support.jsx";

function createRecordingCanvasContext() {
  const texts = [];
  const rects = [];
  return {
    texts,
    rects,
    font: "",
    fillStyle: "",
    strokeStyle: "",
    lineWidth: 1,
    textAlign: "left",
    textBaseline: "middle",
    clearRect() {},
    fillRect(x, y, w, h) {
      rects.push({ x, y, w, h, fillStyle: this.fillStyle });
    },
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
    fillText(text, x, y) {
      texts.push({ text: String(text), x, y });
    },
    measureText(txt) {
      return { width: String(txt).length * 7 };
    },
    setTransform() {},
  };
}

describe("Round 16 live surveyor crosshair trackers, twin-stack smelter & geode halo, hotspot hover inspection, focus multi-entity command drawer, and targets anomaly triage", () => {
  let appDispose = null;

  afterEach(() => {
    appDispose?.();
    appDispose = null;
    cleanup();
    cleanupMountedHost();
    document.body.classList.remove("pixel-world-focus-active");
    document.body.innerHTML = "";
  });

  it("inverts toCanvasPoint accurately across pan/zoom, projects surveyor crosshair callouts, and offsets top rail in focus mode", () => {
    const bounds = { width_cm: 10_000_000, depth_cm: 5_000_000 };
    const cam = { zoom: 1.45, pan_x_px: -48, pan_y_px: 34 };
    const original = { x_cm: 3_820_000, y_cm: 2_080_000, z_cm: 0 };
    const pt = toCanvasPoint(original, bounds, 1440, 900, cam);
    const roundTrip = canvasPointToWorldPos(pt, bounds, 1440, 900, cam);
    expect(Math.abs(roundTrip.x_cm - original.x_cm)).toBeLessThanOrEqual(5);
    expect(Math.abs(roundTrip.y_cm - original.y_cm)).toBeLessThanOrEqual(5);

    const renderState = {
      locale: "zh",
      world_bounds: bounds,
      selection: { kind: "module_visual", id: "smelter-alpha" },
      module_visual_entities: [
        { id: "smelter-alpha", kind: "factory", active_smelter_hearth: true, pos: { x_cm: 4_700_000, y_cm: 1_450_000, z_cm: 0 } },
      ],
      locations: [
        { id: "loc-geode", subsurface_pocket_revealed: true, settled_landmark_stamp_bits: 8, pos: { x_cm: 8_100_000, y_cm: 1_550_000, z_cm: 0 } },
      ],
      agents: [],
    };

    const cursorPt = toCanvasPoint(original, bounds, 1440, 900, { zoom: 1, pan_x_px: 0, pan_y_px: 0 });
    const ctx = createRecordingCanvasContext();
    drawTacticalCoordinateAxes(ctx, renderState, 1440, 900, { zoom: 1, pan_x_px: 0, pan_y_px: 0 }, cursorPt, null);
    drawTacticalScaleRuler(ctx, renderState, 1440, 900, { zoom: 1, pan_x_px: 0, pan_y_px: 0 }, true, cursorPt, null);

    expect(ctx.texts.some((t) => t.text === "▼ 38.2 km")).toBe(true);
    expect(ctx.texts.some((t) => t.text === "▶ 20.8 km")).toBe(true);
    expect(ctx.texts.some((t) => t.text === "十字光标 38.2 km, 20.8 km")).toBe(true);

    document.body.classList.add("pixel-world-focus-active");
    const focusCtx = createRecordingCanvasContext();
    drawTacticalScaleRuler(focusCtx, renderState, 1440, 900, { zoom: 1, pan_x_px: 0, pan_y_px: 0 }, true, null, null);
    const scaleEntry = focusCtx.texts.find((t) => t.text.startsWith("比例尺"));
    const lockedEntry = focusCtx.texts.find((t) => t.text === "锁定坐标 47 km, 14.5 km");
    expect(scaleEntry).toBeDefined();
    expect(scaleEntry.y).toBeGreaterThan(100);
    expect(lockedEntry).toBeDefined();

    expect(landmarkStampPalette("⬡").glyph).not.toBe(landmarkStampPalette("△").glyph);
    expect(landmarkStampPalette("▦").glyph).not.toBe(landmarkStampPalette("⌂").glyph);
    drawIndustrialFacilityModule(
      focusCtx,
      renderState.module_visual_entities[0],
      { x: 420, y: 280 },
      0,
      true,
      false,
      true,
      600,
      "电弧精炼炉 Mk1",
      (c, txt, lx, ly) => c.fillText(txt, lx, ly),
      () => {},
    );
    expect(focusCtx.texts.some((t) => t.text === "电弧精炼炉 Mk1")).toBe(true);
    drawSubsurfaceGeodeHalo(focusCtx, renderState.locations[0], { x: 640, y: 260 }, 500);
  });

  it("emits read-only hotspot hover inspection on pointermove without mutating selection on click", () => {
    const renderState = {
      locale: "zh",
      world_bounds: { width_cm: 10_000_000, depth_cm: 5_000_000 },
      locations: [
        { id: "loc-0", name: "北极精炼微仓", pos: { x_cm: 3_500_000, y_cm: 1_850_000, z_cm: 0 } },
      ],
      agents: [],
      module_visual_entities: [],
      visual_hotspots: [
        {
          id: "hs-blocker-battery",
          kind: "blocker",
          label: "北极微仓备用电池低于 20%，需优先稳压供能馈线",
          pos: { x_cm: 3_820_000, y_cm: 2_080_000, z_cm: 0 },
        },
      ],
    };
    const events = [];
    const canvas = document.createElement("canvas");
    canvas.width = 960;
    canvas.height = 540;
    canvas.getBoundingClientRect = () => ({ left: 0, top: 0, width: 960, height: 540 });
    canvas.getContext = () => createRecordingCanvasContext();

    const bridge = createPixelWorldBevyBridge({ onEvent: (ev) => events.push(ev) });
    bridge.mount(canvas, renderState);
    const hsPt = toCanvasPoint(
      renderState.visual_hotspots[0].pos,
      renderState.world_bounds,
      960,
      540,
      { zoom: 1, pan_x_px: 0, pan_y_px: 0 },
    );

    canvas.dispatchEvent(new MouseEvent("pointermove", { clientX: hsPt.x, clientY: hsPt.y, bubbles: true }));
    expect(
      events.some((e) => e.type === "hover_entity" && e.selection?.kind === "hotspot" && e.selection?.id === "hs-blocker-battery"),
    ).toBe(true);

    canvas.dispatchEvent(new MouseEvent("click", { clientX: hsPt.x, clientY: hsPt.y, bubbles: true }));
    expect(events.some((e) => e.type === "select_entity")).toBe(false);
    bridge.unmount();
  });

  it("renders FacilityTacticalCard and FocusLocationTacticalCard inside Cinematic Focus command drawer", async () => {
    useTestRustRenderState();
    const snap = hostSampleSnapshot();
    snap.config = { ...(snap.config || {}), space: { width_cm: 10_000_000, depth_cm: 5_000_000, height_cm: 1_000_000 } };
    snap.model.locations = {
      "loc-0": {
        id: "loc-0",
        name: "北极精炼微仓",
        pos: { x_cm: 3_500_000, y_cm: 1_850_000, z_cm: 0 },
        profile: { radius_cm: 45_000 },
        resources: { refined_iron: 48, water_ice: 32, electricity: 18 },
        active_smelter_hearth: true,
        fragment_profile: { dominant_compound: "water_ice" },
      },
    };
    snap.model.module_visual_entities = {
      "smelter-alpha": {
        entity_id: "smelter-alpha",
        id: "smelter-alpha",
        name: "电弧精炼炉 Mk1",
        label: "电弧精炼炉 Mk1",
        kind: "factory",
        factory_kind: "factory.smelter.mk1",
        module_id: "runtime_factory",
        location_id: "loc-0",
        active_smelter_hearth: true,
        anchor: { type: "absolute", data: { pos: { x_cm: 4_700_000, y_cm: 1_450_000, z_cm: 0 } } },
      },
    };
    const mounted = await renderPixelWorldHost(snap, "?test_api=1&connect=0&locale=zh", "zh");
    mounted.core.applySelection({ kind: "module_visual", id: "smelter-alpha" });

    await waitFor(() => {
      expect(screen.getByText("Recover sustainable capability")).toBeInTheDocument();
    });
    const focusBtn = screen.getByRole("button", { name: "电影视图" });
    focusBtn.click();
    await waitFor(() => {
      expect(document.querySelector(".pixel-world-host")).toHaveAttribute("data-world-focus", "true");
    });

    const commandBtn = screen.getByRole("button", { name: "命令与目标" });
    commandBtn.click();

    const focusDrawer = document.querySelector(".pixel-world-focus-drawer--command");
    await waitFor(() => {
      expect(within(focusDrawer).getByTestId("command-facility-tactical-card")).toBeInTheDocument();
    });
    expect(focusDrawer.textContent).toContain("北极精炼微仓");

    within(focusDrawer).getByTestId("command-facility-jump-location").click();
    await waitFor(() => {
      expect(within(focusDrawer).getByTestId("focus-location-tactical-card")).toBeInTheDocument();
      expect(within(focusDrawer).getByTestId("command-station-topology")).toBeInTheDocument();
    });
  }, HEAVY_UI_TEST_TIMEOUT_MS);

  it("filters operational anomalies and displays authoritative landmark stamps in TargetsPanel", async () => {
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
      playerId: "player-r16",
      publicKey: "oc:pk:r16",
      privateKey: "r16-priv",
      source: "local_test_api_ephemeral",
      registrationStatus: "registered",
      runtimeStatus: "registered",
      boundAgentId: "agent-0",
    };
    core.injectSnapshot({
      time: 16,
      config: { space: { width_cm: 10_000_000, depth_cm: 5_000_000, height_cm: 1_000_000 } },
      player_gameplay: {
        micro_depot_facilities: [
          {
            location_id: "loc-0",
            status: "active",
            throughput_remaining_units: 13,
            throughput_limit_units_per_epoch: 16,
            upkeep_paid: true,
          },
          {
            location_id: "loc-1",
            status: "degraded",
            throughput_remaining_units: 3,
            throughput_limit_units_per_epoch: 16,
            upkeep_paid: false,
          },
        ],
      },
      model: {
        agent_player_bindings: { "agent-0": "player-r16", "agent-1": "player-r16" },
        agent_player_public_key_bindings: { "agent-0": "oc:pk:r16" },
        agents: {
          "agent-0": {
            id: "agent-0",
            name: "中继巡检员 0 号",
            location_id: "loc-0",
            pos: { x_cm: 4_150_000, y_cm: 1_620_000, z_cm: 0 },
            resources: { electricity: 42, refined_iron: 14 },
          },
          "agent-1": {
            id: "agent-1",
            name: "重装货运机 1 号",
            location_id: "loc-1",
            pos: { x_cm: 5_450_000, y_cm: 2_450_000, z_cm: 0 },
            resources: { alloy_plate: 18 },
          },
        },
        locations: {
          "loc-0": {
            id: "loc-0",
            name: "北极精炼微仓",
            pos: { x_cm: 3_500_000, y_cm: 1_850_000, z_cm: 0 },
            profile: { radius_cm: 45_000 },
            resources: { refined_iron: 48 },
            active_smelter_hearth: true,
          },
          "loc-1": {
            id: "loc-1",
            name: "南麓转运枢纽",
            pos: { x_cm: 6_100_000, y_cm: 2_200_000, z_cm: 0 },
            profile: { radius_cm: 36_000 },
            resources: { alloy_plate: 24 },
            slag_subgrade_backfilled: true,
          },
          "loc-2": {
            id: "loc-2",
            name: "东脊采掘前哨",
            pos: { x_cm: 8_100_000, y_cm: 1_550_000, z_cm: 0 },
            profile: { radius_cm: 32_000 },
            resources: { rare_earth_oxide: 36 },
            subsurface_pocket_revealed: true,
            settled_landmark_stamp_bits: 12,
          },
        },
      },
    });

    fireEvent.click(document.querySelector('a.mobile-rail__link[href="#viewer-targets-panel"]'));
    const targetsPanel = document.getElementById("viewer-targets-panel");
    await waitFor(() => {
      expect(within(targetsPanel).getByTestId("viewer-targets-tab-alerts")).toBeInTheDocument();
    });
    expect(targetsPanel.textContent).toContain("⬡ 富矿袋已揭晓");
    expect(targetsPanel.textContent).toContain("△ 临界磨损(<20%)");
    expect(targetsPanel.textContent).toContain("▦ 炉渣路基");

    const alertsTab = within(targetsPanel).getByTestId("viewer-targets-tab-alerts");
    expect(alertsTab.textContent).toContain("3");
    fireEvent.click(alertsTab);

    await waitFor(() => {
      expect(targetsPanel.textContent).toContain("重装货运机 1 号");
      expect(targetsPanel.textContent).toContain("⚠ 驻留降级站点");
      expect(targetsPanel.textContent).toContain("南麓转运枢纽");
      expect(targetsPanel.textContent).toContain("· 欠费");
      expect(targetsPanel.textContent).not.toContain("北极精炼微仓");
    });
  }, HEAVY_UI_TEST_TIMEOUT_MS);
});
