import { fireEvent, render } from "@solidjs/testing-library";
import { createRoot, createSignal } from "solid-js";
import { describe, expect, it, vi } from "vitest";
import { createPixelWorldBevyBridge } from "./pixel_world_bevy_bridge.js";
import { PixelWorldCanvasRenderer } from "./pixel_world_canvas_renderer.jsx";
import { createPixelWorldHostAdapter } from "./pixel_world_host_adapter.js";
import { PixelWorldFocusMinimapCard } from "./pixel_world_radar_minimap.jsx";
import * as runtimeLoader from "./pixel_world_runtime_loader.js";
import { createPixelWorldSpatialController } from "./pixel_world_spatial_controller.js";
import { assertSurfaceInvariants } from "./test_support/surface_invariants.js";

function makeCanvas2dStub(rect = { left: 0, top: 0, width: 960, height: 540 }, { fixedLogicalSize = false } = {}) {
  const canvas = document.createElement("canvas");
  canvas.width = 960;
  canvas.height = 540;
  canvas.getBoundingClientRect = () => rect;
  const ctx = new Proxy(
    {
      canvas,
      measureText: (text) => ({ width: String(text || "").length * 7 }),
      createLinearGradient: () => ({ addColorStop: () => {} }),
      createRadialGradient: () => ({ addColorStop: () => {} }),
      getLineDash: () => [],
    },
    {
      get(target, prop) {
        if (fixedLogicalSize && prop === "setTransform") return undefined;
        if (prop in target) return target[prop];
        return () => {};
      },
      set(target, prop, val) {
        target[prop] = val;
        return true;
      },
    },
  );
  canvas.getContext = (kind) => (kind === "2d" ? ctx : null);
  return canvas;
}

describe("Slice UX-10 (#11637): Pixel World Camera, Multi-Touch/Wheel Physics, Keyboard Pan & Radar Minimap Control (C1-C6)", () => {
  it("C1 & C6: preserves 0 pan ratios without jumping to center, clamps extreme drags, and emits valid viewport_bounds + manual_interaction on dblclick", async () => {
    const events = [];
    const bridge = createPixelWorldBevyBridge({
      onEvent: (ev) => events.push(ev),
    });
    const canvas = makeCanvas2dStub();
    const state = {
      world_bounds: { width_cm: 10000, depth_cm: 8000 },
      locations: [{ id: "loc-origin", label: "Origin Hub", pos: { x_cm: 0, y_cm: 0, z_cm: 0 } }],
      agents: [{ id: "agent-0", label: "Scout 0", pos: { x_cm: 5000, y_cm: 4000, z_cm: 0 } }],
    };
    bridge.mount(canvas, state);

    // C1: ratio (0, 0) must pan to top-left corner (positive pan offsets), never falling back to 0.5 center
    bridge.panToRatio(0, 0);
    const cornerCam = events.filter((e) => e.type === "camera_state_changed").at(-1).camera;
    expect(cornerCam.pan_x_px).toBeGreaterThan(400);
    expect(cornerCam.pan_y_px).toBeGreaterThan(200);

    // null/undefined still safely fall back to center (0, 0 pan)
    bridge.panToRatio(null, undefined);
    const centerCam = events.filter((e) => e.type === "camera_state_changed").at(-1).camera;
    expect(centerCam.pan_x_px).toBe(0);
    expect(centerCam.pan_y_px).toBe(0);

    // Extreme panBy / drag is clamped within finite world reach bounds
    bridge.panBy(25000, -25000);
    const clampedCam = events.filter((e) => e.type === "camera_state_changed").at(-1).camera;
    expect(Math.abs(clampedCam.pan_x_px)).toBeLessThan(1500);
    expect(Math.abs(clampedCam.pan_y_px)).toBeLessThan(1000);

    // C6: viewport_bounds is emitted in BigInt-valid integer-cm string format accepted by spatial controller
    expect(clampedCam.viewport_bounds).toEqual({
      min_x_cm: expect.stringMatching(/^\d+$/),
      max_x_cm: expect.stringMatching(/^\d+$/),
      min_y_cm: expect.stringMatching(/^\d+$/),
      max_y_cm: expect.stringMatching(/^\d+$/),
    });

    const requestWorldView = vi.fn(async (q) => ({
      world_id: "w-1",
      scope_id: "s-1",
      source_cut: "c-1",
      request_generation: q.request_generation,
      entities: [],
      relations: [],
      completeness: "complete",
    }));
    await new Promise((resolve) => {
      createRoot((dispose) => {
        const spatial = createPixelWorldSpatialController({
          core: {
            state: { worldId: "w-1", auth: {}, viewerProtocol: {} },
            buildGameplaySummary: () => null,
            requestWorldView,
          },
          enabled: () => true,
          getRenderState: () => state,
          getLocale: () => "en",
          debounceMs: 5,
        });
        spatial.cameraChanged(clampedCam);
        setTimeout(() => {
          expect(requestWorldView).toHaveBeenCalledWith(expect.objectContaining({ bounds: clampedCam.viewport_bounds }));
          dispose();
          resolve();
        }, 20);
      });
    });

    // C6: dblclick on entity without prior pointermove hover emits manual_interaction: true
    bridge.resetCamera();
    canvas.dispatchEvent(new MouseEvent("dblclick", { bubbles: true, cancelable: true, clientX: 480, clientY: 270 }));
    const dblCam = events.filter((e) => e.type === "camera_state_changed").at(-1).camera;
    expect(dblCam.manual_interaction).toBe(true);
    expect(dblCam.zoom).toBeGreaterThan(1);

    bridge.unmount();
  });

  it("C2 & C5: ignores <=4px click jitter and right-click drag, scales CSS->logical drag, preserves 3->2 finger pinch, and ignores deltaY===0 wheel swipes", () => {
    const events = [];
    const bridge = createPixelWorldBevyBridge({
      onEvent: (ev) => events.push(ev),
    });
    // Fixed 960x540 logical buffer rendered inside a CSS-transformed 480x270 box (2x logical/CSS scale)
    const canvas = makeCanvas2dStub({ left: 0, top: 0, width: 480, height: 270 }, { fixedLogicalSize: true });
    bridge.mount(canvas, {
      world_bounds: { width_cm: 1000, depth_cm: 1000 },
      locations: [],
      agents: [{ id: "agent-center", label: "Center Unit", pos: { x_cm: 500, y_cm: 500, z_cm: 0 } }],
    });

    // Right-click pointerdown + move must not pan
    canvas.dispatchEvent(new PointerEvent("pointerdown", { pointerId: 1, pointerType: "mouse", button: 2, clientX: 240, clientY: 135, bubbles: true }));
    canvas.dispatchEvent(new PointerEvent("pointermove", { pointerId: 1, pointerType: "mouse", button: 2, clientX: 180, clientY: 100, bubbles: true }));
    canvas.dispatchEvent(new PointerEvent("pointerup", { pointerId: 1, pointerType: "mouse", button: 2, clientX: 180, clientY: 100, bubbles: true }));
    expect(events.filter((e) => e.type === "camera_state_changed").at(-1).camera).toMatchObject({ pan_x_px: 0, pan_y_px: 0 });

    // 2px micro-jitter during click must NOT pan or swallow entity selection
    canvas.dispatchEvent(new PointerEvent("pointerdown", { pointerId: 2, pointerType: "mouse", button: 0, clientX: 240, clientY: 135, bubbles: true }));
    canvas.dispatchEvent(new PointerEvent("pointermove", { pointerId: 2, pointerType: "mouse", button: 0, clientX: 242, clientY: 136, bubbles: true }));
    canvas.dispatchEvent(new PointerEvent("pointerup", { pointerId: 2, pointerType: "mouse", button: 0, clientX: 242, clientY: 136, bubbles: true }));
    canvas.dispatchEvent(new MouseEvent("click", { clientX: 240, clientY: 135, bubbles: true }));
    expect(events.some((e) => e.type === "select_entity" && e.selection?.id === "agent-center")).toBe(true);

    // 25px CSS drag in 480x270 box -> 50px logical pan
    canvas.dispatchEvent(new PointerEvent("pointerdown", { pointerId: 3, pointerType: "mouse", button: 0, clientX: 200, clientY: 100, bubbles: true }));
    canvas.dispatchEvent(new PointerEvent("pointermove", { pointerId: 3, pointerType: "mouse", button: 0, clientX: 225, clientY: 115, bubbles: true }));
    canvas.dispatchEvent(new PointerEvent("pointerup", { pointerId: 3, pointerType: "mouse", button: 0, clientX: 225, clientY: 115, bubbles: true }));
    expect(events.filter((e) => e.type === "camera_state_changed").at(-1).camera).toMatchObject({ pan_x_px: 50, pan_y_px: 30 });

    // Two-finger touch pinch-to-zoom, 3rd finger touch + lift stays in pinch mode, then 1 remaining finger pans
    bridge.resetCamera();
    canvas.dispatchEvent(new PointerEvent("pointerdown", { pointerId: 10, pointerType: "touch", clientX: 200, clientY: 135, bubbles: true }));
    canvas.dispatchEvent(new PointerEvent("pointerdown", { pointerId: 11, pointerType: "touch", clientX: 280, clientY: 135, bubbles: true }));
    canvas.dispatchEvent(new PointerEvent("pointerdown", { pointerId: 12, pointerType: "touch", clientX: 240, clientY: 160, bubbles: true }));
    // Lift 3rd finger -> 2 pointers (10 and 11) remain active and MUST continue pinching
    canvas.dispatchEvent(new PointerEvent("pointerup", { pointerId: 12, pointerType: "touch", clientX: 240, clientY: 160, bubbles: true }));
    canvas.dispatchEvent(new PointerEvent("pointermove", { pointerId: 11, pointerType: "touch", clientX: 360, clientY: 135, bubbles: true }));
    const pinchedCam = events.filter((e) => e.type === "camera_state_changed").at(-1).camera;
    expect(pinchedCam.zoom).toBeGreaterThan(1.4);
    expect(pinchedCam.manual_interaction).toBe(true);

    // Lifting finger 10 leaves finger 11 panning smoothly from pinched camera state
    canvas.dispatchEvent(new PointerEvent("pointerup", { pointerId: 10, pointerType: "touch", clientX: 200, clientY: 135, bubbles: true }));
    canvas.dispatchEvent(new PointerEvent("pointermove", { pointerId: 11, pointerType: "touch", clientX: 350, clientY: 135, bubbles: true }));
    const afterLiftCam = events.filter((e) => e.type === "camera_state_changed").at(-1).camera;
    expect(afterLiftCam.zoom).toBeCloseTo(pinchedCam.zoom, 2);
    canvas.dispatchEvent(new PointerEvent("pointerup", { pointerId: 11, pointerType: "touch", clientX: 350, clientY: 135, bubbles: true }));

    // C5: horizontal swipe (deltaY === 0, deltaX !== 0) must not zoom out
    const camCountBeforeSwipe = events.filter((e) => e.type === "camera_state_changed").length;
    canvas.dispatchEvent(new WheelEvent("wheel", { deltaY: 0, deltaX: 60, bubbles: true, cancelable: true }));
    expect(events.filter((e) => e.type === "camera_state_changed").length).toBe(camCountBeforeSwipe);

    // Trackpad ctrlKey pinch zooms proportionally
    bridge.resetCamera();
    canvas.dispatchEvent(new WheelEvent("wheel", { deltaY: -25, ctrlKey: true, clientX: 240, clientY: 135, bubbles: true, cancelable: true }));
    const ctrlZoom = events.filter((e) => e.type === "camera_state_changed").at(-1).camera.zoom;
    expect(ctrlZoom).toBeGreaterThan(1.15);

    bridge.unmount();
  });

  it("C3: supports WASD and Arrow keyboard panning with Shift fast-pan and scales WASM panToRatio fallback by actual viewport dimensions", async () => {
    const panCalls = [];
    const view = render(() => (
      <div>
        <PixelWorldCanvasRenderer
          locale={() => "en"}
          rendererStatus={() => "ready"}
          rendererProjection={() => false}
          cameraState={() => ({ zoom: 1.5, pan_x_px: 0, pan_y_px: 0 })}
          cameraModified={() => true}
          densityMode={() => "auto"}
          focusMode={() => false}
          maximized={() => false}
          renderInput={() => ({})}
          renderState={() => ({ world_bounds: { width_cm: 1000, depth_cm: 1000 }, agents: [], locations: [] })}
          selection={() => null}
          hoveredEntity={() => null}
          visualOverlayEnabled={() => false}
          onPanBy={(dx, dy, vp) => panCalls.push([dx, dy, vp])}
        />
        <input data-testid="external-input" />
      </div>
    ));
    assertSurfaceInvariants(view.container);

    const canvas = view.container.querySelector("canvas");
    expect(canvas.getAttribute("aria-keyshortcuts")).toContain("ArrowRight");
    expect(canvas.getAttribute("aria-keyshortcuts")).toContain("w a s d");

    fireEvent.keyDown(canvas, { key: "ArrowRight" });
    fireEvent.keyDown(canvas, { key: "w" });
    fireEvent.keyDown(canvas, { key: "ArrowLeft", shiftKey: true });
    expect(panCalls).toEqual([
      [-48, 0, { width: 960, height: 540 }],
      [0, 48, { width: 960, height: 540 }],
      [140, 0, { width: 960, height: 540 }],
    ]);

    const input = view.getByTestId("external-input");
    fireEvent.keyDown(input, { key: "w" });
    expect(panCalls).toHaveLength(3);
    view.unmount();

    // Verify WASM panToRatio fallback on a 1920x1080 canvas produces exact -48, -96, -144 steps
    let rustCam = { zoom: 1, pan_x_px: 0, pan_y_px: 0 };
    const loaderSpy = vi.spyOn(runtimeLoader, "createPixelWorldRuntimeBridge").mockResolvedValue({
      source: "wasm_bindgen_runtime",
      moduleUrl: "mock://wasm",
      deriveRenderState: () => ({ selection: null, world_bounds: { width_cm: 1000, depth_cm: 1000 }, agents: [], locations: [] }),
      bridge: {
        mount: async () => ({ status: "ready", backend: "webgl2" }),
        update: () => ({ status: "ready" }),
        unmount: () => ({ status: "detached" }),
        panToRatio(rx, ry) {
          const w = 1920, h = 1080;
          const baseX = 20 + Math.min(1, Math.max(0, rx)) * (w - 40);
          const baseY = 20 + Math.min(1, Math.max(0, ry)) * (h - 40);
          rustCam = {
            zoom: rustCam.zoom,
            pan_x_px: Math.round(-((baseX - w / 2) * rustCam.zoom)),
            pan_y_px: Math.round(-((baseY - h / 2) * rustCam.zoom)),
          };
        },
      },
    });
    const adapter = createPixelWorldHostAdapter({});
    const wasmCanvas = makeCanvas2dStub({ left: 0, top: 0, width: 1920, height: 1080 });
    await adapter.mount(wasmCanvas, { schema_version: 1, snapshot: { time: 1, model: {} } });
    adapter.panBy(-48, 0, rustCam, { width: 1920, height: 1080 });
    expect(rustCam.pan_x_px).toBe(-48);
    adapter.panBy(-48, 0, rustCam, { width: 1920, height: 1080 });
    expect(rustCam.pan_x_px).toBe(-96);
    adapter.panBy(-48, 0, rustCam, { width: 1920, height: 1080 });
    expect(rustCam.pan_x_px).toBe(-144);
    adapter.unmount();
    loaderSpy.mockRestore();
  });

  it("C4 & C5: recovers radar minimap click after pointercancel, preserves active drag across mouseleave, maps letterboxed SVG bounds, and ignores deltaY===0 wheel", () => {
    const ratios = [];
    const zooms = [];
    const [cam] = createSignal({ zoom: 1, pan_x_px: 0, pan_y_px: 0 });
    const view = render(() => (
      <PixelWorldFocusMinimapCard
        locale={() => "en"}
        renderState={() => ({
          commercial_surface: { next_action: { label: "Inspect hub" }, status_label: "Online" },
          world_bounds: { width_cm: 10000, depth_cm: 10000 },
          locations: [{ id: "loc-0", label: "Hub 0", pos: { x_cm: 5000, y_cm: 5000, z_cm: 0 } }],
          agents: [],
          links: [],
          fragment_terrain: [],
        })}
        cameraState={cam}
        onPanToRatio={(rx, ry) => ratios.push([Number(rx.toFixed(3)), Number(ry.toFixed(3))])}
        onSetZoom={(z) => zooms.push(z)}
      />
    ));
    assertSurfaceInvariants(view.container);

    const svg = view.getByTestId("focus-minimap-radar");
    // Letterboxed 300x106 box around 200x106 viewBox -> 50px horizontal bars on left & right
    svg.getBoundingClientRect = () => ({ left: 0, top: 0, width: 300, height: 106 });

    // Right-click is ignored
    fireEvent.pointerDown(svg, { pointerId: 1, pointerType: "mouse", button: 2, clientX: 150, clientY: 53 });
    expect(ratios).toHaveLength(0);

    // pointerdown at left visible radar margin (50 + 12 = 62, y = 12) -> ratio (0, 0), then pointercancel
    fireEvent.pointerDown(svg, { pointerId: 2, pointerType: "mouse", button: 0, clientX: 62, clientY: 12 });
    expect(ratios.at(-1)).toEqual([0, 0]);
    fireEvent.pointerCancel(svg, { pointerId: 2 });

    // Subsequent click at letterboxed center (150, 53) must NOT be swallowed by stale suppressBackdropClick
    fireEvent.click(svg, { button: 0, clientX: 150, clientY: 53 });
    expect(ratios.at(-1)).toEqual([0.5, 0.5]);

    // mouseleave during active drag must not kill pointermove scrubbing
    fireEvent.pointerDown(svg, { pointerId: 3, pointerType: "mouse", button: 0, clientX: 150, clientY: 53 });
    fireEvent.mouseLeave(svg);
    fireEvent.pointerMove(svg, { pointerId: 3, clientX: 238, clientY: 94 });
    expect(ratios.at(-1)).toEqual([1, 1]);
    fireEvent.pointerUp(svg, { pointerId: 3 });

    // Horizontal swipe (deltaY === 0) on radar must not zoom out
    fireEvent.wheel(svg, { deltaY: 0, deltaX: 50 });
    expect(zooms).toEqual([]);

    view.unmount();
  });
});
