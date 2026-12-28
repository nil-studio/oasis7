import { readExpandedCssSync } from "./test_support/read_expanded_css.js";
import { cleanup, fireEvent, render, screen, waitFor } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  cleanupMountedHost,
  renderPixelWorldHost,
  runtimeMock,
  sampleSnapshot,
  testHarness,
  useTestRustRenderState,
} from "./pixel_world_host_test_support.jsx";
import { PixelWorldFocusCommandSurface } from "./pixel_world_focus_command_surface.jsx";
import { PixelWorldRadarSvg } from "./pixel_world_radar_minimap.jsx";
import {
  computeRadarCameraViewport,
  computeRadarViewportFovLabel,
} from "./pixel_world_redundancy_hygiene.js";
import { PixelWorldWorldViewExplorer } from "./pixel_world_world_view_explorer.jsx";
import { worldViewAggregatePosition } from "./pixel_world_world_view.js";
import { createPixelWorldBevyBridge as createPixelWorldCanvasBridge } from "./pixel_world_bevy_bridge.js";
import { createPixelWorldHostRuntimeController } from "./pixel_world_host_runtime.js";

describe("pixel world wave 7 convergence (#11117)", () => {
  beforeEach(() => {
    if (!testHarness.canvasContextSpy) {
      testHarness.canvasContextSpy = vi
        .spyOn(HTMLCanvasElement.prototype, "getContext")
        .mockReturnValue({ fillRect: () => {}, clearRect: () => {} });
    } else {
      testHarness.canvasContextSpy.mockReturnValue({ fillRect: () => {}, clearRect: () => {} });
    }
  });

  afterEach(() => {
    cleanupMountedHost();
    cleanup();
  });

  it("B1 & A2: syncs projected world_view factory, industry_aggregate, and world_event inspections into DetailsPanel & Focus Drawer without mutating actor control, and uses Inspect pill copy for non-agents", async () => {
    useTestRustRenderState();
    const baseDerive = runtimeMock.deriveRenderState.getMockImplementation();
    runtimeMock.deriveRenderState.mockImplementation((input) => {
      const base = baseDerive(input);
      if (input.worldView) {
        const selKind = input.selectedKind === "factory" ? "module_visual" : input.selectedKind;
        return {
          ...base,
          display_source_cut: input.worldView.source_cut,
          exploration_mode: true,
          selection: selKind && input.selectedId ? { kind: selKind, id: input.selectedId } : base.selection,
          module_visual_entities: (input.worldView.entities || [])
            .filter((e) => e.kind === "factory")
            .map((e) => ({
              id: e.entity_id,
              kind: "factory",
              label: e.label || e.entity_id,
              pos: { x_cm: 320000, y_cm: 410000, z_cm: 0 },
            })),
          industry_aggregates: (input.worldView.aggregates || []).map((a) => ({
            id: a.aggregate_id,
            label: a.label,
            member_count: a.member_count,
            pos: { x_cm: 500000, y_cm: 500000, z_cm: 0 },
          })),
          world_events: (input.worldView.events || []).map((ev) => ({
            id: ev.event_id,
            label: ev.label,
            historical: ev.freshness === "last_known",
            pos: { x_cm: 700000, y_cm: 250000, z_cm: 0 },
          })),
        };
      }
      return base;
    });

    const { core } = await renderPixelWorldHost(sampleSnapshot(), undefined, "zh", {
      setupCore(c) {
        c.state.viewerProtocol.capabilities = ["world_view", "world_view_pins_v1"];
        c.applySelection({ kind: "agent", id: "agent-0" });
        vi.spyOn(c, "requestWorldView").mockImplementation(async (query) => ({
          world_id: c.state.worldId || "W",
          scope_id: "S",
          reorg_epoch: "0",
          source_cut: "cut-7",
          request_generation: query.request_generation,
          world_bounds: { width_cm: 1000000, depth_cm: 1000000, height_cm: 100000 },
          entities: [
            {
              kind: "agent",
              entity_id: "agent-0",
              label: "先驱一号",
              position: { x_cm: "100000", y_cm: "100000", z_cm: "0" },
              provenance: { geometry_source: "authoritative", freshness: "current", valid_at_source_cut: "cut-7" },
            },
            {
              kind: "factory",
              entity_id: "fac-9",
              label: "九号冶炼阵列",
              position: { x_cm: "320000", y_cm: "410000", z_cm: "0" },
              render_record: { id: "fac-9", kind: "factory", label: "九号冶炼阵列" },
              provenance: { geometry_source: "location_derived", freshness: "current", valid_at_source_cut: "cut-7" },
            },
          ],
          aggregates: [
            {
              aggregate_id: "agg-east",
              label: "东翼工业聚落",
              member_count: "18",
              position: { x_cm: "500000", y_cm: "500000", z_cm: "0" },
              bounds: { min_x_cm: "400000", max_x_cm: "600000", min_y_cm: "400000", max_y_cm: "600000" },
              drilldown: { bounds: { min_x_cm: "400000", max_x_cm: "600000", min_y_cm: "400000", max_y_cm: "600000" }, detail_level: "entity" },
              provenance: { geometry_source: "display_aggregation", freshness: "current", valid_at_source_cut: "cut-7" },
            },
          ],
          events: [
            {
              event_id: `${c.state.worldId || "W"}:0:5`,
              identity: { world_id: c.state.worldId || "W", reorg_epoch: "0", event_seq: "5" },
              feed_ref: { world_id: c.state.worldId || "W", reorg_epoch: "0", event_seq: "5" },
              label: "地热喷发记录",
              logical_time: "42",
              freshness: "last_known",
              source_class: "runtime_journal_payload",
              source_cut: "cut-7",
              position: { x_cm: "700000", y_cm: "250000", z_cm: "0" },
            },
          ],
          relations: [],
          completeness: "complete",
        }));
      },
    });

    await waitFor(() => expect(runtimeMock.mountCalls).toBe(1));
    core.requestRender();

    const { DetailsPanel } = await import("./viewer_details_panel.jsx");
    const [rev, setRev] = createSignal(0);
    const detailsSection = document.createElement("section");
    detailsSection.id = "viewer-details-panel";
    detailsSection.tabIndex = -1;
    document.body.appendChild(detailsSection);
    const detailsView = render(
      () => (
        <DetailsPanel
          observeViewerStateRevision={() => rev()}
          InteractionPanel={() => <div data-testid="stub-interaction-panel">Agent Command Active</div>}
          EmptyEntityRecoveryCard={() => <div />}
          DiagnosticDetails={() => <div />}
        />
      ),
      { container: detailsSection },
    );

    try {
      await waitFor(() => {
        expect(screen.getByTestId("pixel-world-selection-open-command")).toHaveTextContent("指令 →");
      });
      expect(detailsSection.textContent).toContain("Agent Command Active");

      // Select projected world_view factory on stage: actor control stays on agent-0, DetailsPanel shows facility card, pill shows "核查 →"
      runtimeMock.onEvent({ type: "select_entity", selection: { kind: "factory", id: "fac-9" } });
      await waitFor(() => {
        expect(screen.getByTestId("pixel-world-selection-open-command")).toHaveTextContent("核查 →");
      });
      expect(core.state.selectedId).toBe("agent-0");
      expect(detailsSection.textContent).toContain("九号冶炼阵列");
      expect(detailsSection.querySelector('[data-testid="stub-interaction-panel"]')).toBeNull();

      // Select industry_aggregate on stage: DetailsPanel renders read-only SpatialTargetCard
      runtimeMock.onEvent({ type: "select_entity", selection: { kind: "industry_aggregate", id: "agg-east" } });
      await waitFor(() => {
        expect(detailsSection.querySelector('[data-testid="spatial-overlay-inspector-card"]')).not.toBeNull();
      });
      expect(detailsSection.textContent).toContain("东翼工业聚落");
      expect(detailsSection.textContent).toContain("18 个对象汇总");

      // Clicking agent-0 quick-switcher pill clears spatial overlay immediately and restores Agent Command Active
      const agentPill = detailsSection.querySelector('[data-details-agent-pill="agent-0"]');
      expect(agentPill).not.toBeNull();
      fireEvent.click(agentPill);
      setRev((n) => n + 1);
      await waitFor(() => {
        expect(detailsSection.querySelector('[data-testid="stub-interaction-panel"]')).not.toBeNull();
      });

      // Focus Drawer renders read-only SpatialTargetCard for world_event instead of empty-agent error
      const focusDrawerView = render(() => (
        <PixelWorldFocusCommandSurface
          locale={() => "zh"}
          selection={() => ({ kind: "world_event", id: "W:0:5" })}
          renderState={() => ({
            world_events: [{ id: "W:0:5", label: "地热喷发记录", historical: true, pos: { x_cm: 700000, y_cm: 250000, z_cm: 0 } }],
          })}
          worldView={() => ({
            events: [{ event_id: "W:0:5", label: "地热喷发记录", logical_time: "42", freshness: "last_known" }],
          })}
        />
      ));
      expect(focusDrawerView.getByTestId("focus-command-spatial-target-surface")).toHaveTextContent("地热喷发记录");
      expect(focusDrawerView.container.textContent).not.toContain("先选中一个行动体");
      focusDrawerView.unmount();
    } finally {
      detailsView.unmount();
      detailsSection.remove();
    }
  });

  it("B2: transitions out of booting via simulateFatal when pendingFirstFrame or post-mount replay update returns a derived fatal", async () => {
    const [statusSig, setStatusSig] = createSignal("booting");
    const [fatalSig, setFatalSig] = createSignal(null);
    const [srcSig, setSrcSig] = createSignal("loading");
    const [camSig, setCamSig] = createSignal(null);
    const capacityFatal = { code: "pixel_world_display_capacity", message: "world view capacity exceeded" };
    const simulateFatal = vi.fn((fatal) => {
      setFatalSig(fatal);
      setStatusSig("unavailable");
    });

    let resolveMount;
    let updateShouldFail = false;
    const canvas = document.createElement("canvas");
    canvas.id = "pixel-world-embedded-runtime-canvas";
    canvas.width = 960;
    canvas.height = 540;
    canvas.getBoundingClientRect = () => ({ width: 960, height: 540, top: 0, left: 0, right: 960, bottom: 540 });
    document.body.appendChild(canvas);

    let currentInput = { tick: 1 };
    const ctrl = createPixelWorldHostRuntimeController({
      adapter: () => ({
        mount: vi.fn(() => new Promise((res) => { resolveMount = res; })),
        update: vi.fn(() => (updateShouldFail ? { status: "unavailable", renderState: null, fatal: capacityFatal } : { status: "booting", awaitingFirstFrame: true })),
        unmount: () => ({ status: "detached" }),
        runtimeModuleUrl: () => "test://runtime",
        runtimeSource: () => "test_rust_runtime",
        runtimeBackend: () => "webgl2",
        simulateFatal,
      }),
      spatial: { pauseFollow: () => {}, present: () => {}, scope: () => "s", refresh: () => {} },
      scopeGuard: { check: () => ({ blocked: false, scope: "s", generation: 1 }), authorize: () => true },
      worldViewState: () => ({ view: null, stale: false }),
      renderInput: () => currentInput,
      rendererRoute: { mode: "embedded", runtimeModuleUrl: "test://runtime" },
      visualFixtureName: null,
      focusController: { handleKeyDown: () => {} },
      rendererStatus: statusSig,
      setRendererStatus: setStatusSig,
      rendererFatal: fatalSig,
      setRendererFatal: setFatalSig,
      runtimeSource: srcSig,
      setRuntimeSource: setSrcSig,
      setRendererBackend: () => {},
      cameraState: camSig,
      setCameraState: setCamSig,
      setRetainedSurface: () => {},
      setRustRenderState: () => {},
      setWorldRevision: () => {},
      setCoreRevision: () => {},
      hoverSelection: () => null,
      hoveredHotspot: () => null,
    });

    try {
      // Case 1: Post-mount replay during mountInFlight hits capacityFatal -> transitions immediately to unavailable
      ctrl.onCanvasMount(canvas);
      await waitFor(() => expect(typeof resolveMount).toBe("function"));
      currentInput = { tick: 2 };
      updateShouldFail = true;
      resolveMount({ status: "booting", awaitingFirstFrame: true, backend: "webgl2", mountEpoch: 1, fatal: null });
      await waitFor(() => {
        expect(simulateFatal).toHaveBeenCalledWith(capacityFatal);
        expect(statusSig()).toBe("unavailable");
      });

      // Case 2: pendingFirstFrame rAF update hits capacityFatal -> transitions immediately to unavailable
      simulateFatal.mockClear();
      updateShouldFail = false;
      setStatusSig("booting");
      setFatalSig(null);
      resolveMount = null;
      ctrl.requestReadyMode();
      await waitFor(() => expect(typeof resolveMount).toBe("function"));
      resolveMount({ status: "booting", awaitingFirstFrame: true, backend: "webgl2", mountEpoch: 2, fatal: null });
      await Promise.resolve();
      updateShouldFail = true;
      currentInput = { tick: 3 };
      ctrl.scheduleIfMountedReady();
      await waitFor(() => {
        expect(simulateFatal).toHaveBeenCalledWith(capacityFatal);
        expect(statusSig()).toBe("unavailable");
      });
    } finally {
      ctrl.dispose();
      canvas.remove();
    }
  });

  it("B4: scales Tactical Radar wheel zoom, viewport box, and FOV readout across deep exploration_mode zoom up to 65536x while clamping standard mode at 3.5x", () => {
    const deepBox = computeRadarCameraViewport({ zoom: 32, pan_x_px: 800, pan_y_px: 0 }, 200, 106, 65536);
    expect(deepBox.zoomLabel).toBe("3200%");
    expect(deepBox.width).toBe(10);
    expect(deepBox.height).toBe(8);

    const standardBox = computeRadarCameraViewport({ zoom: 32, pan_x_px: 0, pan_y_px: 0 }, 200, 106, 3.5);
    expect(standardBox.zoomLabel).toBe("350%");

    const bounds100Km = { width_cm: 10_000_000, depth_cm: 5_000_000 };
    expect(computeRadarViewportFovLabel({ zoom: 50 }, bounds100Km, true, 65536)).toBe("视域 2 km");
    expect(computeRadarViewportFovLabel({ zoom: 500 }, bounds100Km, false, 65536)).toBe("FOV 200 m");
    expect(computeRadarViewportFovLabel({ zoom: 50 }, bounds100Km, false, 3.5)).toBe("FOV 29 km");

    const onSetZoom = vi.fn();
    const view = render(() => (
      <PixelWorldRadarSvg
        locale={() => "zh"}
        renderState={() => ({ exploration_mode: true, world_bounds: bounds100Km, agents: [], locations: [] })}
        cameraState={() => ({ zoom: 32, pan_x_px: 0, pan_y_px: 0 })}
        onSetZoom={onSetZoom}
      />
    ));
    const svg = view.container.querySelector("svg");
    fireEvent.wheel(svg, { deltaY: -120 });
    expect(onSetZoom).toHaveBeenLastCalledWith(36.8);
    fireEvent.wheel(svg, { deltaY: 120 });
    expect(onSetZoom).toHaveBeenLastCalledWith(27.84);
    expect(view.getByTestId("radar-viewport-fov-label")).toHaveTextContent("视域 3.1 km");
    view.unmount();
  });

  it("A1: matches module_visual selection against factory entities in Spatial Explorer and enables Locate on trusted industry_aggregate endpoints & areas", () => {
    const trustedAgg = {
      aggregate_id: "north-trusted",
      label: "North Cluster",
      member_count: "12",
      position: { x_cm: "250", y_cm: "350", z_cm: "0" },
      bounds: { min_x_cm: "100", max_x_cm: "400", min_y_cm: "200", max_y_cm: "500" },
      provenance: { geometry_source: "display_aggregation", freshness: "current", valid_at_source_cut: "cut" },
    };
    const untrustedAgg = {
      aggregate_id: "south-untrusted",
      label: "South Cluster",
      member_count: "4",
      provenance: { freshness: "current" },
    };
    const viewDto = {
      source_cut: "cut",
      world_bounds: { width_cm: "1000", depth_cm: "1000" },
      entities: [
        {
          kind: "factory",
          entity_id: "F1",
          label: "Smelter One",
          position: { x_cm: "120", y_cm: "240", z_cm: "0" },
          provenance: { geometry_source: "location_derived", freshness: "current", valid_at_source_cut: "cut" },
        },
      ],
      aggregates: [trustedAgg, untrustedAgg],
      relations: [
        {
          relation_id: "ind-r1",
          kind: "industry_route",
          source_class: "display_aggregation",
          route_count: "6",
          label: "Cluster Trunk",
          status: "active",
          freshness: "current",
          valid_at_source_cut: "cut",
          from: { kind: "aggregate", id: "north-trusted" },
          to: { kind: "aggregate", id: "south-untrusted" },
        },
      ],
    };

    expect(worldViewAggregatePosition(trustedAgg, viewDto, false)).toEqual({ x_cm: 250, y_cm: 350, z_cm: 0 });
    expect(worldViewAggregatePosition(untrustedAgg, viewDto, false)).toBeNull();

    const onLocate = vi.fn();
    const explorer = render(() => (
      <PixelWorldWorldViewExplorer
        locale="en"
        selection={{ kind: "module_visual", id: "F1" }}
        state={{ view: viewDto, stale: false }}
        onLocate={onLocate}
      />
    ));

    // module_visual matches factory entity F1 in both Inspector and selected row highlight
    expect(explorer.getByRole("region", { name: "Object inspection" })).toHaveTextContent("Smelter One");
    expect(explorer.container.querySelector(".pixel-world-exploration__item--selected")).toHaveTextContent("Smelter One");

    // Evolution explorer Locate area: enabled for trustedAgg, disabled for untrustedAgg
    const locateAreaBtns = explorer.getAllByRole("button", { name: "Locate area" });
    expect(locateAreaBtns).toHaveLength(2);
    expect(locateAreaBtns[0].disabled).toBe(false);
    expect(locateAreaBtns[1].disabled).toBe(true);
    fireEvent.click(locateAreaBtns[0]);
    expect(onLocate).toHaveBeenCalledWith({ kind: "industry_aggregate", id: "north-trusted" }, { x_cm: 250, y_cm: 350, z_cm: 0 });

    // Route explorer Locate <Aggregate>: enabled for trustedAgg with kind: 'industry_aggregate', disabled for untrustedAgg
    fireEvent.click(explorer.getByRole("button", { name: "Cluster Trunk" }));
    const locateNorthBtn = explorer.getByRole("button", { name: "Locate North Cluster" });
    const locateSouthBtn = explorer.getByRole("button", { name: "Locate South Cluster" });
    expect(locateNorthBtn.disabled).toBe(false);
    expect(locateSouthBtn.disabled).toBe(true);
    fireEvent.click(locateNorthBtn);
    expect(onLocate).toHaveBeenLastCalledWith({ kind: "industry_aggregate", id: "north-trusted" }, { x_cm: 250, y_cm: 350, z_cm: 0 });
    explorer.unmount();
  });

  it("A3: JS Canvas2D fallback supports exploration_mode zoom > 3.5x and centers on factory, industry_aggregate, and world_event targets", () => {
    const events = [];
    const bridge = createPixelWorldCanvasBridge({
      onEvent: (ev) => events.push(ev),
    });
    const canvas = document.createElement("canvas");
    canvas.width = 960;
    canvas.height = 540;
    canvas.getBoundingClientRect = () => ({ width: 960, height: 540, left: 0, top: 0, right: 960, bottom: 540 });
    const noop = () => {};
    canvas.getContext = () => ({
      save: noop,
      restore: noop,
      setTransform: noop,
      clearRect: noop,
      fillRect: noop,
      strokeRect: noop,
      beginPath: noop,
      closePath: noop,
      moveTo: noop,
      lineTo: noop,
      arc: noop,
      ellipse: noop,
      fill: noop,
      stroke: noop,
      setLineDash: noop,
      fillText: noop,
      measureText: (t) => ({ width: String(t || "").length * 6 }),
      createLinearGradient: () => ({ addColorStop: noop }),
      createRadialGradient: () => ({ addColorStop: noop }),
    });

    bridge.mount(canvas, {
      exploration_mode: true,
      world_bounds: { width_cm: 1000000, depth_cm: 1000000 },
      selection: { kind: "factory", id: "fac-1" },
      agents: [],
      locations: [],
      module_visual_entities: [{ id: "fac-1", kind: "factory", label: "Factory 1", pos: { x_cm: 150000, y_cm: 200000, z_cm: 0 } }],
      industry_aggregates: [{ id: "agg-1", label: "Cluster 1", pos: { x_cm: 800000, y_cm: 750000, z_cm: 0 } }],
      world_events: [{ id: "ev-1", label: "Event 1", pos: { x_cm: 250000, y_cm: 850000, z_cm: 0 } }],
    });

    bridge.setZoom(16);
    const zoomedEvent = [...events].reverse().find((e) => e.type === "camera_state_changed");
    expect(zoomedEvent?.camera?.zoom).toBe(16);

    expect(bridge.centerOnSelection({ kind: "factory", id: "fac-1" })).toBe(true);
    expect(bridge.centerOnSelection({ kind: "industry_aggregate", id: "agg-1" })).toBe(true);
    expect(bridge.centerOnSelection({ kind: "world_event", id: "ev-1" })).toBe(true);
    bridge.unmount();
  });

  it("U1, U2, U3: enforces Cinematic exploration disclosure stacking/hide, >=641px selection & hover clamping, and <=640px camera reset clearance", () => {
    const css = readExpandedCssSync("viewer_terminal_shell.css");

    // U1: Cinematic exploration disclosure elevated above Focus HUD (z-index 123) and hidden in Pure Theater
    expect(css).toMatch(
      /\[data-viewer-overlay="world-hud"\]\.pixel-world-host--focus\s*>\s*\.pixel-world-exploration-disclosure\s*\{[^}]*z-index:\s*123;[^}]*top:\s*108px;/,
    );
    expect(css).toMatch(
      /\[data-viewer-overlay="world-hud"\]\.pixel-world-host--focus-maximized\s*>\s*\.pixel-world-exploration-disclosure\s*\{[^}]*visibility:\s*hidden;[^}]*pointer-events:\s*none;/,
    );

    // U2: >=641px left-edge viewport clamping on selection pill and hover readout
    expect(css).toMatch(
      /@media\s*\(min-width:\s*641px\)[\s\S]*?\[data-viewer-overlay="world-hud"\]:not\(\.pixel-world-host--focus\)\s+\.pixel-world-canvas__selection\s*\{[^}]*max-width:\s*calc\(100vw\s*-\s*324px\);[^}]*flex-wrap:\s*wrap;/,
    );
    expect(css).toMatch(
      /@media\s*\(min-width:\s*641px\)[\s\S]*?\.pixel-world-host--focus:has\(\.pixel-world-focus-drawer\[open\]\)\[data-viewer-overlay="world-hud"\]\s+\.pixel-world-canvas__selection[\s\S]*?max-width:\s*calc\(100vw\s*-\s*468px\);/,
    );

    // U3: <=640px mobile normal-view camera reset capsule shifts to top: 312px when selection pill is present
    expect(css).toMatch(
      /@media\s*\(max-width:\s*640px\)[\s\S]*?\[data-viewer-overlay="world-hud"\]:not\(\.pixel-world-host--focus\)\s+\.pixel-world-canvas:has\(\.pixel-world-canvas__selection\)\s+\.pixel-world-canvas__camera-controls\[data-camera-modified="true"\]\s*\{\s*top:\s*312px;\s*\}/,
    );
  });
});
