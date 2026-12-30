// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { createSignal } from "solid-js";
import { cleanup, fireEvent, render, screen, waitFor } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import { createPixelWorldFocusController } from "./pixel_world_focus_controller.js";
import { PixelWorldCanvasRenderer } from "./pixel_world_canvas_renderer.jsx";
import { createPixelWorldHostRuntimeController } from "./pixel_world_host_runtime.js";
import {
  HEAVY_UI_TEST_TIMEOUT_MS,
  cleanupMountedHost,
  renderPixelWorldHost,
  sampleSnapshot,
  useTestRustRenderState,
} from "./pixel_world_host_test_support.jsx";

const viewerRoot = process.cwd().endsWith("oasis7_viewer") ? process.cwd() : resolve(process.cwd(), "crates/oasis7_viewer");

describe("Issue #11573 Slice UX-4 (V7-V12): stage focus closure, live-region throttling, landscape clearance & lifecycle", () => {
  afterEach(() => {
    vi.useRealTimers();
    cleanup();
    cleanupMountedHost();
    document.body.innerHTML = "";
  });

  it("V7: restores focus to visible parent <summary> when closing diagnostics opened from closed More Controls, and tracks native <summary> open", async () => {
    const [focusMode, setFocusMode] = createSignal(true);
    const [commandDrawerOpen, setCommandDrawerOpen] = createSignal(false);
    const [diagnosticsDrawerOpen, setDiagnosticsDrawerOpen] = createSignal(false);
    const [, setMaximized] = createSignal(false);
    const controller = createPixelWorldFocusController({
      focusMode,
      commandDrawerOpen,
      diagnosticsDrawerOpen,
      setFocusMode,
      setCommandDrawerOpen,
      setDiagnosticsDrawerOpen,
      setMaximized,
    });

    const moreDetails = document.createElement("details");
    moreDetails.className = "pixel-world-focus-more-controls";
    moreDetails.setAttribute("open", "");
    const moreSummary = document.createElement("summary");
    moreSummary.textContent = "More controls";
    const worldStatusBtn = document.createElement("button");
    worldStatusBtn.type = "button";
    worldStatusBtn.textContent = "World Status";
    moreDetails.append(moreSummary, worldStatusBtn);

    const commandDrawer = document.createElement("details");
    commandDrawer.id = "viewer-focus-command-drawer";
    const commandSummary = document.createElement("summary");
    commandSummary.textContent = "Command and Target";
    commandDrawer.append(commandSummary);
    document.body.append(moreDetails, commandDrawer);

    // Simulate clicking World Status inside More Controls: details closes first, then openDiagnosticsDrawer fires.
    moreDetails.removeAttribute("open");
    controller.openDiagnosticsDrawer({ currentTarget: worldStatusBtn });
    expect(diagnosticsDrawerOpen()).toBe(true);

    controller.closeDiagnosticsDrawer({ returnFocus: true });
    await Promise.resolve();
    expect(document.activeElement).toBe(moreSummary);

    // Simulate opening Command Drawer via native <summary> toggle, then closing via controller.
    commandDrawer.setAttribute("open", "");
    controller.noteCommandDrawerSummaryOpen(commandDrawer);
    expect(commandDrawerOpen()).toBe(true);
    expect(diagnosticsDrawerOpen()).toBe(false);

    controller.closeCommandDrawer({ returnFocus: true });
    await Promise.resolve();
    expect(document.activeElement).toBe(commandSummary);
  });

  it("V8 & V9: removes hover aria-live spam, debounces zoom announcements, and excludes baseline camera reset from keyboard tab order", async () => {
    vi.useFakeTimers();
    const [camera, setCamera] = createSignal({ zoom: 1, pan_x_px: 0, pan_y_px: 0 });
    const [modified, setModified] = createSignal(false);
    const [hovered, setHovered] = createSignal({ kind: "agent", id: "agent-0" });
    const renderState = () => ({
      locale: "zh",
      world_tick: 12,
      world_bounds: { width_cm: 10_000_000, depth_cm: 5_000_000, height_cm: 1_000_000 },
      agents: [{ id: "agent-0", label: "先锋 0 号", pos: { x_cm: 2_000_000, y_cm: 1_500_000, z_cm: 0 } }],
      locations: [],
    });

    render(() => (
      <PixelWorldCanvasRenderer
        locale={() => "zh"}
        rendererStatus={() => "ready"}
        cameraState={camera}
        cameraModified={modified}
        renderState={renderState}
        renderInput={() => ({})}
        selection={() => null}
        visualOverlayEnabled={() => false}
        onSelect={() => {}}
        hoveredEntity={hovered}
        onHover={setHovered}
        onZoomIn={() => { setModified(true); setCamera((c) => ({ ...c, zoom: c.zoom + 0.12 })); }}
        onZoomOut={() => { setModified(true); setCamera((c) => ({ ...c, zoom: Math.max(0.5, c.zoom - 0.12) })); }}
        onResetCamera={() => { setModified(false); setCamera({ zoom: 1, pan_x_px: 0, pan_y_px: 0 }); }}
      />
    ));

    const hoverEl = screen.getByTestId("pixel-world-hover-readout");
    expect(hoverEl).not.toHaveAttribute("aria-live");
    expect(hoverEl).not.toHaveAttribute("role");

    const visualReadout = screen.getByTestId("pixel-world-camera-zoom-readout");
    const liveReadout = screen.getByTestId("pixel-world-camera-zoom-live");
    const resetBtn = screen.getByTestId("pixel-world-camera-reset");

    expect(visualReadout).not.toHaveAttribute("aria-live");
    expect(liveReadout).toHaveAttribute("aria-live", "polite");
    expect(liveReadout).toHaveTextContent("");
    expect(resetBtn).toHaveAttribute("tabindex", "-1");
    expect(resetBtn).toHaveAttribute("aria-hidden", "true");

    // Rapid zoom steps coalesce into a single debounced announcement.
    fireEvent.click(screen.getByTestId("pixel-world-camera-zoom-in"));
    fireEvent.click(screen.getByTestId("pixel-world-camera-zoom-in"));
    expect(visualReadout).toHaveTextContent("124%");
    expect(liveReadout).toHaveTextContent("");
    expect(resetBtn).toHaveAttribute("tabindex", "0");
    expect(resetBtn).not.toHaveAttribute("aria-hidden");

    vi.advanceTimersByTime(360);
    expect(liveReadout).toHaveTextContent("124%");
  });

  it("V10 & V12 (CSS): clamps short/landscape mobile camera controls, drops dead bottom:66px rule, and wraps 1024px hover readout", () => {
    const panelsCss = readFileSync(resolve(viewerRoot, "viewer_terminal_shell_panels.css"), "utf8");
    const componentsCss = readFileSync(resolve(viewerRoot, "viewer_base_components.css"), "utf8");

    expect(panelsCss.split("\n").length).toBeLessThan(1188);
    expect(panelsCss).toContain('bottom: calc(66px + var(--safe-bottom, 0px))');
    expect(panelsCss).toMatch(/@media\s*\(max-width:\s*640px\)\s*and\s*\(max-height:\s*500px\)[\s\S]*?top:\s*clamp\(72px,\s*18vh,\s*132px\)/);

    expect(componentsCss.split("\n").length).toBeLessThan(1173);
    expect(componentsCss).toMatch(/@media\s*\(min-width:\s*1024px\)[\s\S]*?max-width:\s*calc\(100vw\s*-\s*710px\);\s*flex-wrap:\s*wrap;/);
  });

  it("V11: coalesces safe-area requestAnimationFrame updates and cancels pending frames on unmount", () => {
    const scheduled = new Map();
    let nextId = 1;
    const rafSpy = vi.spyOn(window, "requestAnimationFrame").mockImplementation((cb) => {
      const id = nextId++;
      scheduled.set(id, cb);
      return id;
    });
    const cafSpy = vi.spyOn(window, "cancelAnimationFrame").mockImplementation((id) => {
      scheduled.delete(id);
    });

    try {
      const [camera, setCamera] = createSignal({ zoom: 1, pan_x_px: 0, pan_y_px: 0 });
      const [input, setInput] = createSignal({ tick: 1 });
      const view = render(() => (
        <PixelWorldCanvasRenderer
          locale={() => "zh"}
          rendererStatus={() => "ready"}
          cameraState={camera}
          renderState={() => ({ locale: "zh", agents: [], locations: [] })}
          renderInput={input}
        />
      ));

      const beforeUpdates = scheduled.size;
      for (let i = 0; i < 6; i += 1) {
        setCamera({ zoom: 1 + i * 0.05, pan_x_px: i, pan_y_px: 0 });
        setInput({ tick: i + 2 });
      }
      // Coalesced: metricRefreshRafId (1) + safeAreaRafId (1) do not accumulate 12+ pending callbacks.
      expect(scheduled.size).toBeLessThanOrEqual(beforeUpdates + 1);

      view.unmount();
      expect(cafSpy).toHaveBeenCalled();
    } finally {
      rafSpy.mockRestore();
      cafSpy.mockRestore();
    }
  });

  it("V12 (Runtime): clears follow-drag origin on lostpointercapture and window blur so subsequent hover moves do not pause follow", async () => {
    useTestRustRenderState();
    await renderPixelWorldHost(sampleSnapshot(), "?test_api=1&connect=0&locale=zh", "zh");
    await waitFor(() => {
      expect(document.getElementById("pixel-world-embedded-runtime-canvas")).not.toBeNull();
    });

    const pauseFollow = vi.fn();
    const canvas = document.createElement("canvas");
    const [rendererStatus, setRendererStatus] = createSignal("ready");
    const [rendererFatal, setRendererFatal] = createSignal(null);
    const [runtimeSource, setRuntimeSource] = createSignal("test_fixture");
    const controller = createPixelWorldHostRuntimeController({
      adapter: () => ({ mount: () => ({ status: "ready" }), update: () => ({ status: "ready" }), unmount() {}, simulateFatal() {} }),
      spatial: { pauseFollow, scope: () => ({}), present() {} },
      scopeGuard: { current: () => ({}) },
      worldViewState: () => ({ view: null, stale: false }),
      renderInput: () => ({}),
      rendererRoute: { mode: "test" },
      visualFixtureName: null,
      focusController: { handleKeyDown() {} },
      rendererStatus,
      setRendererStatus,
      rendererFatal,
      setRendererFatal,
      runtimeSource,
      setRuntimeSource,
      setRendererBackend() {},
      cameraState: () => null,
      setCameraState() {},
      setRetainedSurface() {},
      setRustRenderState() {},
      setWorldRevision() {},
      setCoreRevision() {},
      hoverSelection: () => null,
      hoveredHotspot: () => null,
      onScopeChangedReset() {},
    });

    controller.onCanvasMount(canvas);
    canvas.dispatchEvent(new PointerEvent("pointerdown", { pointerId: 7, clientX: 10, clientY: 10, bubbles: true }));
    canvas.dispatchEvent(new PointerEvent("lostpointercapture", { pointerId: 7, bubbles: true }));
    canvas.dispatchEvent(new PointerEvent("pointermove", { pointerId: 7, clientX: 40, clientY: 40, bubbles: true }));
    expect(pauseFollow).not.toHaveBeenCalled();

    canvas.dispatchEvent(new PointerEvent("pointerdown", { pointerId: 8, clientX: 10, clientY: 10, bubbles: true }));
    window.dispatchEvent(new Event("blur"));
    canvas.dispatchEvent(new PointerEvent("pointermove", { pointerId: 8, clientX: 50, clientY: 50, bubbles: true }));
    expect(pauseFollow).not.toHaveBeenCalled();
    controller.dispose();
  }, HEAVY_UI_TEST_TIMEOUT_MS);
});
