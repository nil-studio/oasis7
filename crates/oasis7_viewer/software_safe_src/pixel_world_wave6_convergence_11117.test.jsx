import { readExpandedCssSync } from "./test_support/read_expanded_css.js";
import { fireEvent, render, screen, waitFor } from "@solidjs/testing-library";
import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  renderPixelWorldHost,
  runtimeMock,
  sampleSnapshot,
  testHarness,
  useTestRustRenderState,
} from "./pixel_world_host_test_support.jsx";
import {
  isPixelWorldFacilityKind,
  pixelWorldSelectedEntityLabel,
  pixelWorldSelectionMatches,
} from "./pixel_world_identity.js";
import {
  PixelWorldTacticalRadar,
  formatPixelWorldEntitySpatialTag,
  formatPixelWorldHoverLabel,
} from "./pixel_world_radar_minimap.jsx";
import { PixelWorldFocusCommandSurface } from "./pixel_world_focus_command_surface.jsx";
import { hotspotTooltipSafeBand } from "./pixel_world_tooltip_placement.js";

describe("pixel world wave 6 convergence (#11117)", () => {
  beforeEach(() => {
    if (!testHarness.canvasContextSpy) {
      testHarness.canvasContextSpy = vi
        .spyOn(HTMLCanvasElement.prototype, "getContext")
        .mockReturnValue({ fillRect: () => {}, clearRect: () => {} });
    } else {
      testHarness.canvasContextSpy.mockReturnValue({ fillRect: () => {}, clearRect: () => {} });
    }
  });

  it("B1 & A2: unifies factory/module_visual selection across targets, radar, Cinematic command drawer, cycling, and formats industry_aggregate/world_event labels & hover telemetry", async () => {
    expect(isPixelWorldFacilityKind("factory")).toBe(true);
    expect(isPixelWorldFacilityKind("module_visual")).toBe(true);
    expect(pixelWorldSelectionMatches({ kind: "factory", id: "fac-1" }, "module_visual", "fac-1")).toBe(true);
    expect(pixelWorldSelectionMatches({ kind: "module_visual", id: "fac-1" }, "factory", "fac-1")).toBe(true);

    const visualState = {
      agents: [{ id: "agent-0", label: "Agent 0", pos: { x_cm: 120000, y_cm: 240000, z_cm: 0 } }],
      locations: [{ id: "loc-0", label: "Alpha Hub", pos: { x_cm: 100000, y_cm: 200000, z_cm: 0 } }],
      moduleVisualEntities: [{ id: "fac-1", kind: "refinery", label: "精炼厂一号", pos: { x_cm: 350000, y_cm: 480000, z_cm: 0 } }],
      industryAggregates: [{ id: "agg-north", label: "北部冶金走廊", member_count: "14", pos: { x_cm: 620000, y_cm: 710000, z_cm: 0 } }],
      worldEvents: [{ id: "W:0:9", label: "矿脉塌方告警", historical: true, pos: { x_cm: 810000, y_cm: 190000, z_cm: 0 } }],
    };

    expect(pixelWorldSelectedEntityLabel(visualState, { kind: "factory", id: "fac-1" }, true)).toBe("精炼厂一号");
    expect(pixelWorldSelectedEntityLabel(visualState, { kind: "industry_aggregate", id: "agg-north" }, true)).toBe("北部冶金走廊");
    expect(pixelWorldSelectedEntityLabel(visualState, { kind: "world_event", id: "W:0:9" }, true)).toBe("矿脉塌方告警");

    expect(formatPixelWorldEntitySpatialTag(visualState, { kind: "factory", id: "fac-1" }, true)).toBe("3.5 km, 4.8 km");
    expect(formatPixelWorldEntitySpatialTag(visualState, { kind: "industry_aggregate", id: "agg-north" }, true)).toBe("14 对象 · 6.2 km, 7.1 km");
    expect(formatPixelWorldEntitySpatialTag(visualState, { kind: "world_event", id: "W:0:9" }, true)).toBe("8.1 km, 1.9 km");

    expect(formatPixelWorldHoverLabel(visualState, { kind: "industry_aggregate", id: "agg-north" }, "zh")).toMatchObject({
      kindBadge: "工业区",
      name: "北部冶金走廊",
    });
    expect(formatPixelWorldHoverLabel(visualState, { kind: "world_event", id: "W:0:9" }, "zh")).toMatchObject({
      kindBadge: "空间事件",
      name: "矿脉塌方告警",
      statusChip: "历史锚点",
    });
    expect(formatPixelWorldHoverLabel(visualState, { kind: "factory", id: "fac-1" }, "zh")).toMatchObject({
      kindBadge: "设施",
      name: "精炼厂一号",
    });

    // Cinematic command drawer renders FacilityTacticalCard when world_view passes selection.kind === "factory"
    const drawerView = render(() => (
      <PixelWorldFocusCommandSurface
        locale={() => "zh"}
        selection={() => ({ kind: "factory", id: "fac-1" })}
        renderState={() => ({
          locations: visualState.locations,
          agents: visualState.agents,
          module_visual_entities: visualState.moduleVisualEntities,
        })}
      />
    ));
    testHarness.activeCleanup = drawerView.unmount;
    expect(drawerView.container.textContent).toContain("精炼厂一号");
    expect(drawerView.container.textContent).not.toContain("先选中一个行动体");
    drawerView.unmount();
    testHarness.activeCleanup = null;

    // Under world_view, selecting a facility opens Cinematic command drawer and highlights renderer/radar targets + cycles cleanly.
    useTestRustRenderState();
    const baseDerive = runtimeMock.deriveRenderState.getMockImplementation();
    runtimeMock.deriveRenderState.mockImplementation((input) => {
      const base = baseDerive(input);
      if (input.worldView) {
        const selKind = input.selectedKind === "factory" ? "module_visual" : input.selectedKind;
        return {
          ...base,
          exploration_mode: true,
          display_source_cut: input.worldView.source_cut,
          locations: [],
          agents: [
            { id: "agent-0", label: "Agent 0", pos: { x_cm: 120000, y_cm: 160000, z_cm: 0 }, positionSource: "runtime_agent" },
          ],
          module_visual_entities: [
            { id: "fac-1", kind: "assembler", module_id: "fac-1", label: "精炼厂一号", pos: { x_cm: 360000, y_cm: 420000, z_cm: 0 } },
          ],
          selection: selKind && input.selectedId ? { kind: selKind, id: input.selectedId } : null,
        };
      }
      return base;
    });
    runtimeMock.sourceOverride = "wasm_bindgen_runtime";
    window.history.replaceState({}, "", "/software_safe.html?test_api=1&connect=0&locale=zh");
    const core = await import("./legacy_core.js");
    const { PixelWorldHost } = await import("./pixel_world_host.jsx");
    const querySpy = vi.spyOn(core, "requestWorldView").mockImplementation(async (query) => ({
      world_id: core.state.worldId || "W",
      scope_id: "S",
      source_cut: "cut-fac-1",
      request_generation: query.request_generation,
      completeness: "complete",
      relations: [],
      entities: [
        {
          kind: "agent",
          entity_id: "agent-0",
          label: "Agent 0",
          position: { x_cm: "120000", y_cm: "160000", z_cm: "0" },
          provenance: { geometry_source: "authoritative", freshness: "current", valid_at_source_cut: "cut-fac-1" },
        },
        {
          kind: "factory",
          entity_id: "fac-1",
          factory_kind: "factory.assembler",
          label: "精炼厂一号",
          position: { x_cm: "360000", y_cm: "420000", z_cm: "0" },
          provenance: { geometry_source: "authoritative", freshness: "current", valid_at_source_cut: "cut-fac-1" },
        },
      ],
    }));

    try {
      core.setViewerLocale("zh");
      core.state.viewerProtocol = { negotiated: true, capabilities: ["world_view"] };
      core.injectSnapshot(sampleSnapshot());
      const hostView = render(() => <PixelWorldHost locale="zh" />);
      testHarness.activeCleanup = hostView.unmount;
      core.injectSnapshot(sampleSnapshot());
      core.requestRender();

      await waitFor(() => {
        expect(document.querySelector('[data-module-id="fac-1"]')).not.toBeNull();
      });

      fireEvent.click(screen.getByTestId("pixel-world-camera-reset"));
    await waitFor(() => {
      expect(screen.getByTestId("pixel-world-camera-zoom-readout")).toHaveTextContent("100%");
    });
    fireEvent.click(screen.getByRole("button", { name: "电影视图" }));
      const commandDrawer = document.getElementById("viewer-focus-command-drawer");
      expect(commandDrawer).toHaveProperty("open", false);

      runtimeMock.onEvent?.({ type: "select_entity", selection: { kind: "module_visual", id: "fac-1" } });
      await waitFor(() => {
        expect(commandDrawer).toHaveProperty("open", true);
        expect(document.querySelector('[data-module-id="fac-1"]')).toHaveAttribute("data-selected", "true");
        expect(screen.getByTestId("pixel-world-selection-index")).toHaveTextContent("2/2");
      });
    } finally {
      querySpy.mockRestore();
    }
  });

  it("B2 & B4: guards same-canvas onCanvasMount re-entry while mountInFlight is active and recovers requestReadyMode from DOM canvas when booting", async () => {
    useTestRustRenderState();
    runtimeMock.sourceOverride = "wasm_bindgen_runtime";
    let resolveFirstMount;
    runtimeMock.mountGates = [
      new Promise((resolve) => { resolveFirstMount = resolve; }),
      Promise.resolve(),
    ];
    runtimeMock.mountResults = [
      { status: "ready", backend: "webgl2", mount_epoch: 21, first_frame_presented: true, fatal: null },
      { status: "ready", backend: "webgl2", mount_epoch: 22, first_frame_presented: true, fatal: null },
    ];

    await renderPixelWorldHost(sampleSnapshot(), "?test_api=1&connect=0&locale=zh", "zh");
    await waitFor(() => {
      expect(runtimeMock.mountCalls).toBe(1);
    });

    const canvas = document.getElementById("pixel-world-embedded-runtime-canvas");
    expect(canvas).not.toBeNull();

    // B2: Same-canvas mount callback during in-flight async mount must NOT restart mountCalls.
    canvas.setAttribute("width", "1280");
    await Promise.resolve();
    expect(runtimeMock.mountCalls).toBe(1);

    resolveFirstMount();
    await waitFor(() => {
      expect(document.querySelector("[data-renderer-ready='true']")).not.toBeNull();
    });

    // B4 direct controller check: when status is already "booting" and mountedCanvas was cleared while DOM canvas remains connected,
    // requestReadyMode() adopts #pixel-world-embedded-runtime-canvas from DOM instead of dead-ending in booting.
    const { createSignal } = await import("solid-js");
    const { createPixelWorldHostRuntimeController } = await import("./pixel_world_host_runtime.js");
    const [statusSig, setStatusSig] = createSignal("booting");
    const [fatalSig, setFatalSig] = createSignal(null);
    const [srcSig, setSrcSig] = createSignal("loading");
    const [camSig, setCamSig] = createSignal(null);
    const directMount = vi.fn(async () => ({ status: "ready", backend: "canvas2d", mount_epoch: 1, first_frame_presented: true, fatal: null }));
    const ctrl = createPixelWorldHostRuntimeController({
      adapter: () => ({
        mount: directMount,
        update: () => ({ status: "ready" }),
        unmount: () => ({ status: "detached" }),
        runtimeModuleUrl: () => "test://runtime",
        runtimeSource: () => "test_rust_runtime",
        runtimeBackend: () => "canvas2d",
        simulateFatal: () => {},
      }),
      spatial: { pauseFollow: () => {}, present: () => {}, scope: () => "s", refresh: () => {} },
      scopeGuard: { check: () => ({ blocked: false, scope: "s", generation: 1 }), authorize: () => true },
      worldViewState: () => ({ view: null, stale: false }),
      renderInput: () => ({}),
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
    ctrl.requestReadyMode();
    await waitFor(() => {
      expect(directMount).toHaveBeenCalledTimes(1);
      expect(directMount.mock.calls[0][0]).toBe(canvas);
    });
    ctrl.dispose();

    // B4 host integration: Manual retry recovers cleanly onto the active runtime canvas.
    fireEvent.click(screen.getByRole("button", { name: "模拟 Renderer Fatal" })); fireEvent.click(screen.getByTestId("pixel-world-confirm-simulate-fatal"));
    await waitFor(() => {
      expect(screen.getByRole("button", { name: "重试画面渲染" })).toBeInTheDocument();
    });
    const mountsBeforeReattach = runtimeMock.mountCalls;
    fireEvent.click(screen.getByRole("button", { name: "重试画面渲染" }));
    await waitFor(() => {
      expect(runtimeMock.mountCalls).toBe(mountsBeforeReattach + 1);
      expect(document.querySelector("[data-renderer-ready='true']")).not.toBeNull();
    });
  });

  it("B3: invalidates detached retained WebGL2 canvas when webglcontextlost fires off-DOM or gl.isContextLost() becomes true", async () => {
    const slot = await import("./pixel_world_canvas_surface_slot.js");
    slot.__resetRetainedPixelWorldCanvasForTest();

    const detachedWebglCanvas = document.createElement("canvas");
    detachedWebglCanvas.id = "pixel-world-embedded-runtime-canvas";
    detachedWebglCanvas.setAttribute("data-renderer-backend", "webgl2");
    slot.rememberBoundPixelWorldWebglCanvas(detachedWebglCanvas, "webgl2");

    // Firing webglcontextlost while detached in the retained slot must invalidate it immediately.
    const lossEvent = new Event("webglcontextlost", { cancelable: true });
    detachedWebglCanvas.dispatchEvent(lossEvent);
    expect(lossEvent.defaultPrevented).toBe(true);
    expect(detachedWebglCanvas.__oasis7ContextLost).toBe(true);

    const hostDiv = document.createElement("div");
    const placeholder = document.createElement("canvas");
    placeholder.id = "pixel-world-embedded-runtime-canvas";
    hostDiv.appendChild(placeholder);
    const adopted = slot.adoptRetainedPixelWorldCanvas(placeholder);
    expect(adopted).toBe(placeholder);

    // Silent GPU eviction where gl.isContextLost() returns true without an event must also discard the retained canvas.
    slot.__resetRetainedPixelWorldCanvasForTest();
    const silentlyEvictedCanvas = document.createElement("canvas");
    silentlyEvictedCanvas.id = "pixel-world-embedded-runtime-canvas";
    silentlyEvictedCanvas.setAttribute("data-renderer-backend", "webgl2");
    let lost = false;
    silentlyEvictedCanvas.getContext = vi.fn(() => ({ isContextLost: () => lost }));
    slot.rememberBoundPixelWorldWebglCanvas(silentlyEvictedCanvas, "webgl2");
    lost = true;

    const placeholder2 = document.createElement("canvas");
    placeholder2.id = "pixel-world-embedded-runtime-canvas";
    hostDiv.replaceChildren(placeholder2);
    expect(slot.adoptRetainedPixelWorldCanvas(placeholder2)).toBe(placeholder2);
    expect(silentlyEvictedCanvas.__oasis7ContextLost).toBe(true);
    slot.__resetRetainedPixelWorldCanvasForTest();
  });

  it("A1 & A3: layers Cinematic Escape (hotspot/selection before exiting), pans on radar agent dblclick, and disables zoom-in at max zoom ceiling", async () => {
    // A3 part 1: Radar agent node double-click triggers onSelect + onPanToRatio with exact normalized coordinates.
    const onPanToRatio = vi.fn();
    const onSelect = vi.fn();
    const radarView = render(() => (
      <PixelWorldTacticalRadar
        locale={() => "zh"}
        renderState={() => ({
          world_bounds: { width_cm: 1_000_000, depth_cm: 500_000, height_cm: 100_000 },
          agents: [{ id: "agent-7", label: "Agent 7", pos: { x_cm: 250_000, y_cm: 200_000, z_cm: 0 } }],
          locations: [],
          links: [],
          fragment_terrain: [],
          module_visual_entities: [{ id: "fac-9", kind: "refinery", label: "精炼厂", pos: { x_cm: 500_000, y_cm: 250_000, z_cm: 0 } }],
        })}
        selection={() => ({ kind: "factory", id: "fac-9" })}
        onPanToRatio={onPanToRatio}
        onSelect={onSelect}
      />
    ));
    testHarness.activeCleanup = radarView.unmount;
    // B1 radar ring check: selection.kind === "factory" renders the facility selection ring (circle r="7.5")
    expect(radarView.container.querySelector('[data-radar-target="module_visual:fac-9"] circle')).not.toBeNull();
    const agentNode = radarView.container.querySelector('[data-radar-target="agent:agent-7"]');
    fireEvent.dblClick(agentNode);
    expect(onSelect).toHaveBeenCalledWith({ kind: "agent", id: "agent-7" });
    expect(onPanToRatio).toHaveBeenCalledWith(0.25, 0.4);
    radarView.unmount();
    testHarness.activeCleanup = null;

    // A3 part 2 & A1: Max zoom ceiling + layered Cinematic Escape
    useTestRustRenderState();
    const baseDerive = runtimeMock.deriveRenderState.getMockImplementation();
    runtimeMock.deriveRenderState.mockImplementation((input) => ({
      ...baseDerive(input),
      selection: input.selectedKind && input.selectedId ? { kind: input.selectedKind, id: input.selectedId } : null,
      visualHotspots: [{ id: "hs-info", kind: "info", label: "勘探遥测点", pos: { x_cm: 5000000, y_cm: 2500000, z_cm: 0 } }],
      visual_hotspots: [{ id: "hs-info", kind: "info", label: "勘探遥测点", pos: { x_cm: 5000000, y_cm: 2500000, z_cm: 0 } }],
    }));

    const { core } = await renderPixelWorldHost(sampleSnapshot(), "?test_api=1&connect=0&locale=zh", "zh");
    core.applySelection({ kind: "agent", id: "agent-0" });
    core.requestRender();

    await waitFor(() => {
      expect(screen.getByTestId("pixel-world-camera-controls")).toBeInTheDocument();
      expect(document.querySelector(".pixel-world-canvas__selection")).not.toBeNull();
    });

    const zoomInBtn = screen.getByTestId("pixel-world-camera-zoom-in");
    for (let i = 0; i < 16; i += 1) {
      if (!zoomInBtn.disabled) fireEvent.click(zoomInBtn);
    }
    await waitFor(() => {
      expect(screen.getByTestId("pixel-world-camera-zoom-readout")).toHaveTextContent("350%");
      expect(zoomInBtn).toBeDisabled();
    });

    fireEvent.click(screen.getByRole("button", { name: "电影视图" }));
    const host = document.querySelector(".pixel-world-host");
    expect(host).toHaveAttribute("data-world-focus", "true");

    // 1) Open a hotspot tooltip in Cinematic View: 1st Escape on focused hotspot button closes tooltip & restores focus;
    //    2nd Escape on that same focused hotspot button propagates once closed (closing open drawer / exiting Cinematic).
    const hotspotBtn = document.querySelector(".pixel-world-hotspot");
    expect(hotspotBtn).not.toBeNull();
    hotspotBtn.focus();
    fireEvent.click(hotspotBtn);
    await waitFor(() => {
      expect(document.querySelector("[data-hotspot-tooltip]")).not.toBeNull();
    });
    fireEvent.keyDown(hotspotBtn, { key: "Escape" });
    await waitFor(() => {
      expect(document.querySelector("[data-hotspot-tooltip]")).toBeNull();
    });
    expect(host).toHaveAttribute("data-world-focus", "true");
    // Open command drawer while focus stays on hotspotBtn: next Escape on hotspotBtn propagates and closes the drawer!
    fireEvent.click(screen.getByRole("button", { name: "命令与目标" }));
    const commandDrawer = document.getElementById("viewer-focus-command-drawer");
    expect(commandDrawer).toHaveAttribute("open");
    hotspotBtn.dataset.restoringFocus = "true";
    hotspotBtn.focus();
    delete hotspotBtn.dataset.restoringFocus;
    fireEvent.keyDown(hotspotBtn, { key: "Escape" });
    await waitFor(() => {
      expect(commandDrawer).not.toHaveAttribute("open");
    });
    expect(host).toHaveAttribute("data-world-focus", "true");

    // 2) Pressing Escape on canvas with an active selection clears selection without exiting Cinematic View.
    const canvas = document.getElementById("pixel-world-embedded-runtime-canvas");
    canvas.focus();
    fireEvent.keyDown(canvas, { key: "Escape" });
    await waitFor(() => {
      expect(document.querySelector(".pixel-world-canvas__selection")).toBeNull();
    });
    expect(host).toHaveAttribute("data-world-focus", "true");

    // 3) Next Escape on canvas (with no selection, hotspot, or drawer remaining) exits Cinematic View.
    fireEvent.keyDown(canvas, { key: "Escape" });
    await waitFor(() => {
      expect(host).toHaveAttribute("data-world-focus", "false");
    });
  });

  it("U1, U2 & U3: avoids mobile Cinematic receipt/HUD collisions and hides invisible selection pill from keyboard Tab stops", () => {
    const terminalCss = readExpandedCssSync("viewer_terminal_shell.css");
    // U1: Mobile Cinematic camera reset capsule lifts above .pixel-world-focus-receipt
    expect(terminalCss).toContain(
      '.pixel-world-host--focus:has(.pixel-world-focus-receipt) .pixel-world-canvas__camera-controls[data-camera-modified="true"] { bottom: 66px; }',
    );
    // U2: Desktop Cinematic selection pill includes visibility: hidden when command drawer is open
    expect(terminalCss).toMatch(
      /\.pixel-world-host--focus:has\(#viewer-focus-command-drawer\[open\]\)\[data-viewer-overlay="world-hud"\]\s+\.pixel-world-canvas__selection,\s*\.pixel-world-host--focus:has\(#viewer-focus-command-drawer\[open\]\)\[data-viewer-overlay="world-hud"\]\s+\.pixel-world-tactical-radar\s*\{\s*opacity:\s*0;\s*visibility:\s*hidden;\s*pointer-events:\s*none;/s,
    );
    // U3: Mobile hover readout & Cinematic hotspot tooltip clamp horizontally within calc(100vw - 20px)
    expect(terminalCss).toContain("max-width: calc(100vw - 20px); flex-wrap: wrap;");
    expect(terminalCss).toContain(
      "body.pixel-world-focus-active [data-hotspot-tooltip] { left: 10px; right: 10px; max-width: calc(100vw - 20px); }",
    );
    // Tooltip vertical band avoids both top Cinematic HUD and bottom .pixel-world-focus-receipt
    const band = hotspotTooltipSafeBand(null, null, 640, 560, [
      { top: 10, bottom: 340 },
      { top: 576, bottom: 632 },
    ]);
    expect(band.top).toBeGreaterThanOrEqual(346);
    expect(band.top + band.maxHeight).toBeLessThanOrEqual(570);
  });
});
