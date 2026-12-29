import { createRoot, createSignal } from "solid-js";
import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";

import { createPixelWorldHostRuntimeController } from "./pixel_world_host_runtime.js";
import { createPixelWorldSpatialController } from "./pixel_world_spatial_controller.js";
import { moduleTargetOffsets, rendererEntityTargetStyle } from "./pixel_world_renderer_targets.jsx";
import { pixelWorldHotspotStyle } from "./pixel_world_hotspot_projection.js";
import { PixelWorldHostDiagnostics } from "./pixel_world_host_diagnostics.jsx";
import { SecondaryViewerNavigation } from "./viewer_navigation.jsx";
import * as core from "./legacy_core.js";
import { tr } from "./viewer_i18n.js";

describe("Viewer Round-4 Slice 3 (#11454: B4, A6, U3, U4)", () => {
  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
    vi.useRealTimers();
    document.body.innerHTML = "";
  });

  it("B4 + A6: pauses first-frame confirmation on connected 0x0 canvas instead of detaching fatally, and guards non-function unsubscribeRenderHook", async () => {
    const canvas = document.createElement("canvas");
    canvas.id = "pixel-world-embedded-runtime-canvas";
    canvas.width = 0;
    canvas.height = 0;
    canvas.getContext = vi.fn(() => ({}));
    document.body.appendChild(canvas);

    const [rendererStatus, setRendererStatus] = createSignal("booting");
    const [rendererFatal, setRendererFatal] = createSignal(null);
    const [runtimeSource, setRuntimeSource] = createSignal("wasm_bindgen_runtime");
    const [, setRendererBackend] = createSignal(null);
    const [cameraState, setCameraState] = createSignal(null);
    const [, setRetainedSurface] = createSignal(null);
    const [, setRustRenderState] = createSignal(null);
    const [, setWorldRevision] = createSignal(0);
    const [, setCoreRevision] = createSignal(0);

    const simulateFatal = vi.fn((fatal) => {
      setRendererFatal(fatal);
      setRendererStatus("unavailable");
    });
    const confirmFirstFrame = vi.fn();
    const adapterObj = {
      mount: vi.fn(async () => ({
        status: "booting",
        awaitingFirstFrame: true,
        backend: "canvas2d",
        mountEpoch: 7,
        runtimeSource: "wasm_bindgen_runtime",
        runtimeModuleUrl: "/pkg/runtime.js",
        renderState: { world_tick: 1, agents: [], locations: [] },
        fatal: null,
      })),
      update: vi.fn(() => ({
        renderState: { world_tick: 2, agents: [], locations: [] },
        fatal: null,
      })),
      unmount: vi.fn(),
      confirmFirstFrame,
      simulateFatal,
      runtimeSource: () => "wasm_bindgen_runtime",
      runtimeModuleUrl: () => "/pkg/runtime.js",
      hotspotTestHitTargets: () => [],
      locationTestHitTargets: () => [],
    };

    const controller = createPixelWorldHostRuntimeController({
      adapter: () => adapterObj,
      spatial: {
        scope: () => "public",
        present: vi.fn(),
        resetScope: vi.fn(),
        refresh: vi.fn(),
      },
      scopeGuard: { check: () => ({ blocked: false, changed: false, scope: "public" }) },
      worldViewState: () => ({ view: null }),
      renderInput: () => ({ tick: 1 }),
      rendererRoute: { mode: "embedded" },
      visualFixtureName: null,
      focusController: { handleKeyDown: vi.fn() },
      rendererStatus,
      setRendererStatus,
      rendererFatal,
      setRendererFatal,
      runtimeSource,
      setRuntimeSource,
      setRendererBackend,
      cameraState,
      setCameraState,
      setRetainedSurface,
      setRustRenderState,
      setWorldRevision,
      setCoreRevision,
      hoverSelection: () => null,
      hoveredHotspot: () => null,
      firstFrameTimeoutMs: 500,
    });

    const cleanups = [];
    const hookSpy = vi.spyOn(core, "subscribeRenderHook").mockReturnValue(undefined);
    controller.mountRuntimeLifecycle((fn) => cleanups.push(fn));
    expect(cleanups.length).toBeGreaterThan(0);
    expect(cleanups.every((fn) => typeof fn === "function")).toBe(true);
    hookSpy.mockRestore();

    controller.onCanvasMount(canvas);
    await vi.waitFor(() => {
      expect(adapterObj.mount).toHaveBeenCalledTimes(1);
    });

    // Connected canvas is temporarily 0x0: first_frame_presented must NOT detach fatally.
    controller.onFirstFramePresented({ type: "first_frame_presented", backend: "canvas2d", mount_epoch: 7 });
    expect(simulateFatal).not.toHaveBeenCalled();
    expect(rendererFatal()).toBeNull();
    expect(rendererStatus()).toBe("booting");

    // Once resized to positive dimensions, first_frame_presented promotes to ready.
    canvas.width = 960;
    canvas.height = 540;
    controller.onFirstFramePresented({ type: "first_frame_presented", backend: "canvas2d", mount_epoch: 7 });
    expect(confirmFirstFrame).toHaveBeenCalledTimes(1);
    expect(rendererStatus()).toBe("ready");

    for (const fn of cleanups) fn();
    controller.dispose();
  });

  it("A6: clears 2s delta poll interval on explicit spatial controller dispose() and skips polling while disabled", async () => {
    vi.useFakeTimers();
    const requestWorldView = vi.fn(async (q) => ({
      world_id: "W",
      scope_id: "S",
      source_cut: "cut",
      request_generation: q.request_generation,
      entities: [],
      relations: [],
      completeness: "complete",
    }));
    const [enabled, setEnabled] = createSignal(true);
    const fakeCore = {
      state: {
        worldId: "W",
        auth: { playerId: "A" },
        viewerProtocol: { capabilities: ["world_view", "world_view_pins_v1", "world_view_delta_v1"] },
        selectedKind: null,
        selectedId: null,
      },
      requestWorldView,
      applySelection: vi.fn(),
      buildGameplaySummary: () => ({}),
    };

    let spatial;
    const disposeRoot = createRoot((dispose) => {
      spatial = createPixelWorldSpatialController({
        core: fakeCore,
        enabled,
        getRenderState: () => null,
        getLocale: () => "en",
      });
      return dispose;
    });

    try {
      await spatial.query({});
      const callsAfterQuery = requestWorldView.mock.calls.length;
      expect(callsAfterQuery).toBe(1);

      await vi.advanceTimersByTimeAsync(2100);
      expect(requestWorldView).toHaveBeenCalledTimes(2);

      setEnabled(false);
      await vi.advanceTimersByTimeAsync(4500);
      expect(requestWorldView).toHaveBeenCalledTimes(2);

      setEnabled(true);
      spatial.dispose();
      await vi.advanceTimersByTimeAsync(4500);
      expect(requestWorldView).toHaveBeenCalledTimes(2);
    } finally {
      disposeRoot();
    }
  });

  it("A6: guards zero-dimension viewport math in moduleTargetOffsets, rendererEntityTargetStyle, and pixelWorldHotspotStyle", () => {
    const offsets = moduleTargetOffsets(
      {
        agents: [{ id: "a-1", pos: { x_cm: 100, y_cm: 100 } }],
        locations: [],
        moduleVisualEntities: [{ id: "m-1", pos: { x_cm: 100, y_cm: 100 } }],
      },
      { width: 0, height: 0 },
      { width: 0, height: 0 },
    );
    expect(offsets.get("m-1")).toEqual({ x: 0, y: 0 });

    const targetStyle = rendererEntityTargetStyle(
      { id: "a-1", pos: { x_cm: 100, y_cm: 200 } },
      { width_cm: 1000, depth_cm: 1000 },
      { width: 0, height: 0 },
      { zoom: 1, pan_x_px: 0, pan_y_px: 0 },
      { x: 0, y: 0 },
      { width: 0, height: 0 },
    );
    expect(targetStyle.display).toBe("none");
    expect(targetStyle.left).not.toContain("NaN");
    expect(targetStyle.top).not.toContain("NaN");

    const hotspotStyle = pixelWorldHotspotStyle(
      { id: "h-1", pos: { x_cm: 250, y_cm: 250 } },
      { width_cm: 1000, depth_cm: 1000 },
      2,
      { zoom: 1 },
      { width: 0, height: 0 },
    );
    expect(hotspotStyle.left).not.toContain("Infinity");
    expect(hotspotStyle.left).not.toContain("NaN");
    expect(hotspotStyle.top).not.toContain("Infinity");
    expect(hotspotStyle.top).not.toContain("NaN");
  });

  it("U3: aligns SecondaryViewerNavigation aria-controls with viewer-gameplay-details when only gameplay details is open", () => {
    const gameplay = document.createElement("details");
    gameplay.id = "viewer-gameplay-details";
    const diagnostics = document.createElement("details");
    diagnostics.id = "viewer-diagnostics-panel";
    gameplay.appendChild(diagnostics);
    const stage = document.createElement("div");
    stage.id = "viewer-stage-panel";
    stage.tabIndex = -1;
    document.body.append(stage, gameplay);

    render(() => <SecondaryViewerNavigation locale={() => "en"} tr={tr} />);
    const moreBtn = screen.getByRole("button", { name: "More" });
    expect(moreBtn).toHaveAttribute("aria-controls", "viewer-diagnostics-panel");
    expect(moreBtn).toHaveAttribute("aria-expanded", "false");

    gameplay.open = true;
    gameplay.dispatchEvent(new Event("toggle"));
    expect(moreBtn).toHaveAttribute("aria-expanded", "true");
    expect(moreBtn).toHaveAttribute("aria-controls", "viewer-gameplay-details");

    diagnostics.open = true;
    diagnostics.dispatchEvent(new Event("toggle"));
    expect(moreBtn).toHaveAttribute("aria-expanded", "true");
    expect(moreBtn).toHaveAttribute("aria-controls", "viewer-diagnostics-panel");

    fireEvent.click(moreBtn);
    expect(moreBtn).toHaveAttribute("aria-expanded", "false");
    expect(moreBtn).toHaveAttribute("aria-controls", "viewer-diagnostics-panel");
  });

  it("U4: renders PixelWorldHostDiagnostics cleanly in both EN and ZH when cameraState has missing or partial zoom/pan fields", () => {
    const baseProps = {
      renderState: () => ({ world_tick: 12, agents: [], visual_hotspots: [] }),
      visualState: () => ({ locations: [], fragmentTerrain: [], agents: [], links: [], worldBounds: true }),
      rendererStatus: () => "ready",
      runtimeSource: () => "wasm_bindgen_runtime",
      rendererBackend: () => "canvas2d",
      cameraState: () => ({ zoom: undefined, pan_x_px: undefined, pan_y_px: null }),
      hoverSelection: () => null,
      rendererFatal: () => null,
      rendererNeedsReload: () => false,
      rendererReloadLabel: () => "Reload",
      focusMode: () => false,
      maximized: () => false,
      diagnosticsDrawerOpen: () => false,
      setPersistentDiagnosticsDrawerOpen: () => {},
      focusController: { closeDiagnosticsDrawer: () => {} },
      requestReadyMode: () => {},
      simulateFatal: () => {},
      renderDtoOpen: () => false,
      setRenderDtoOpen: () => {},
    };

    const { container: enContainer, unmount } = render(() => (
      <PixelWorldHostDiagnostics {...baseProps} locale={() => "en"} />
    ));
    expect(enContainer.textContent).toContain("Renderer Diagnostics");
    expect(enContainer.textContent).not.toContain("NaN");
    expect(enContainer.textContent).not.toContain("undefined");
    unmount();

    const { container: zhContainer } = render(() => (
      <PixelWorldHostDiagnostics {...baseProps} locale={() => "zh"} />
    ));
    expect(zhContainer.textContent).toContain("Renderer 诊断");
    expect(zhContainer.textContent).not.toContain("NaN");
    expect(zhContainer.textContent).not.toContain("undefined");
  });
});
