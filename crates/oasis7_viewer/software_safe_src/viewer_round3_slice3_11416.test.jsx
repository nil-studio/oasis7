import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";

const wasmInstances = vi.hoisted(() => []);
vi.mock("./pixel_world_bridge_bindgen.js", () => {
  class MockPixelWorldBridge {
    constructor(onEvent, onFatal) {
      this.onEvent = onEvent;
      this.onFatal = onFatal;
      this.pointer_down = vi.fn();
      this.pointer_move = vi.fn();
      this.pointer_up = vi.fn();
      this.wheel = vi.fn();
      this.click = vi.fn();
      this.tick = vi.fn();
      this.set_reduced_motion = vi.fn();
      this.set_zoom = vi.fn();
      this.pan_to_ratio = vi.fn();
      this.focus_selection = vi.fn();
      this.fit_world = vi.fn();
      this.unmount = vi.fn(() => ({ status: "detached" }));
      this.update = vi.fn(() => ({ status: "ready" }));
      this.mount = vi.fn(() => ({ status: "ready" }));
      wasmInstances.push(this);
    }
  }
  return {
    __esModule: true,
    default: vi.fn(async () => undefined),
    PixelWorldBridge: MockPixelWorldBridge,
    build_pixel_world_render_state_json: vi.fn(),
    createPixelWorldModule: vi.fn(() => ({
      default: vi.fn(async () => ({})),
      PixelWorldBridge: MockPixelWorldBridge,
      build_pixel_world_render_state_json: vi.fn(),
    })),
  };
});

import { createPixelWorldBevyBridge } from "./pixel_world_bevy_bridge.js";
import { createPixelWorldBridge } from "./pixel_world_runtime_module_wasm.js";
import { PixelWorldHost } from "./pixel_world_host.jsx";
import { rememberBoundPixelWorldWebglCanvas, __resetRetainedPixelWorldCanvasForTest } from "./pixel_world_canvas_surface_slot.js";
import { PixelWorldFocusMinimapCard } from "./pixel_world_radar_minimap.jsx";
import { installPixelWorldMobileSelectionSafeArea } from "./pixel_world_mobile_safe_area.js";

afterEach(() => {
  cleanup();
  __resetRetainedPixelWorldCanvasForTest();
  wasmInstances.length = 0;
  document.body.innerHTML = "";
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

function stubCanvas2D(canvas) {
  const noop = () => {};
  const grad = { addColorStop: noop };
  const ctx = new Proxy(
    {
      measureText: (t) => ({ width: String(t).length * 7 }),
      createRadialGradient: () => grad,
      createLinearGradient: () => grad,
    },
    { get: (target, prop) => (prop in target ? target[prop] : noop), set: () => true },
  );
  canvas.getContext = (kind) => (kind === "2d" ? ctx : null);
  canvas.getBoundingClientRect = () => ({ left: 0, top: 0, right: 800, bottom: 500, width: 800, height: 500 });
}

describe("Issue #11416 Slice 3 regression suite (B5, A1, A6)", () => {
  it("B5 (Canvas2D): clears dragState and cursor even when releasePointerCapture throws NotFoundError or lostpointercapture fires", () => {
    const canvas = document.createElement("canvas");
    stubCanvas2D(canvas);
    canvas.setPointerCapture = vi.fn();
    canvas.releasePointerCapture = vi.fn(() => {
      throw new DOMException("Failed to execute 'releasePointerCapture': No active pointer with the given id", "NotFoundError");
    });

    const cameraChanges = [];
    const bridge = createPixelWorldBevyBridge({
      onEvent: (ev) => {
        if (ev.type === "camera_state_changed") cameraChanges.push(ev.camera);
      },
    });
    bridge.mount(canvas);
    bridge.update({
      locale: "en",
      world_tick: 1,
      world_bounds: { width_cm: 1000000, depth_cm: 1000000, height_cm: 100000 },
      locations: [],
      agents: [],
    });

    canvas.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, pointerId: 7, clientX: 100, clientY: 100 }));
    expect(canvas.style.cursor).toBe("grabbing");
    expect(() => {
      canvas.dispatchEvent(new PointerEvent("pointercancel", { bubbles: true, pointerId: 7, clientX: 120, clientY: 120 }));
    }).not.toThrow();
    expect(canvas.style.cursor).not.toBe("grabbing");

    const countAfterCancel = cameraChanges.length;
    canvas.dispatchEvent(new PointerEvent("pointermove", { bubbles: true, pointerId: 7, clientX: 250, clientY: 250 }));
    expect(cameraChanges.length).toBe(countAfterCancel);

    canvas.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, pointerId: 9, clientX: 100, clientY: 100 }));
    expect(canvas.style.cursor).toBe("grabbing");
    canvas.dispatchEvent(new PointerEvent("lostpointercapture", { bubbles: true, pointerId: 9 }));
    const countAfterLost = cameraChanges.length;
    canvas.dispatchEvent(new PointerEvent("pointermove", { bubbles: true, pointerId: 9, clientX: 300, clientY: 300 }));
    expect(cameraChanges.length).toBe(countAfterLost);
    bridge.unmount();
  });

  it("B5 (WASM): clears dragState and cursor when releasePointerCapture throws NotFoundError or lostpointercapture fires", async () => {
    vi.spyOn(WebAssembly, "compile").mockResolvedValue({});
    vi.stubGlobal("fetch", vi.fn(async () => ({ ok: true, arrayBuffer: async () => new ArrayBuffer(0) })));
    const bridge = await createPixelWorldBridge({});
    const canvas = document.createElement("canvas");
    canvas.getBoundingClientRect = () => ({ left: 0, top: 0, right: 800, bottom: 500, width: 800, height: 500 });
    canvas.setPointerCapture = vi.fn();
    canvas.releasePointerCapture = vi.fn(() => {
      throw new DOMException("NotFoundError", "NotFoundError");
    });

    await bridge.mount(canvas, { locale: "en", world_tick: 1, locations: [], agents: [] });
    canvas.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, pointerId: 3, clientX: 80, clientY: 80 }));
    expect(canvas.style.cursor).toBe("grabbing");
    expect(() => {
      canvas.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, pointerId: 3, clientX: 90, clientY: 90 }));
    }).not.toThrow();
    expect(canvas.style.cursor).toBe("grab");

    canvas.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, pointerId: 4, clientX: 80, clientY: 80 }));
    expect(canvas.style.cursor).toBe("grabbing");
    canvas.dispatchEvent(new PointerEvent("lostpointercapture", { bubbles: true, pointerId: 4 }));
    expect(canvas.style.cursor).toBe("grab");
    expect(wasmInstances.at(-1).pointer_up).toHaveBeenCalledWith(4);
    bridge.unmount();
  });

  it("A1: rebinds manual-camera listeners across PixelWorldHost remounts when adopting a retained singleton canvas", async () => {
    const retainedCanvas = document.createElement("canvas");
    retainedCanvas.setAttribute("data-renderer-backend", "webgl2");
    stubCanvas2D(retainedCanvas);
    rememberBoundPixelWorldWebglCanvas(retainedCanvas, "webgl2");
    const makeRuntimeLoader = () => async () => ({
      source: "retained_singleton_test",
      createPixelWorldRuntime: async ({ onEvent }) => ({
        mount: async () => {
          onEvent?.({ type: "first_frame_presented" });
          onEvent?.({ type: "camera_state_changed", camera: { zoom: 1, pan_x_px: 0, pan_y_px: 0 } });
        },
        update: () => ({}),
        resize: () => {},
        unmount: () => {},
        resetCamera: () => {},
        fitWorldBounds: () => {},
        centerOnSelection: () => {},
        panToRatio: () => {},
        setZoom: () => {},
        zoomIn: () => {},
        zoomOut: () => {},
      }),
    });

    const renderState = {
      locale: "en",
      world_tick: 1,
      world_bounds: { width_cm: 1000000, depth_cm: 1000000, height_cm: 100000 },
      locations: [{ id: "loc-0", name: "Hub", pos: { x_cm: 500000, y_cm: 500000, z_cm: 0 } }],
      agents: [],
    };

    const removeSpy = vi.spyOn(retainedCanvas, "removeEventListener");
    const addSpy = vi.spyOn(retainedCanvas, "addEventListener");

    const firstMount = render(() => (
      <PixelWorldHost
        locale="en"
        renderState={renderState}
        runtimeLoader={makeRuntimeLoader()}
      />
    ));
    expect(addSpy.mock.calls.some(([ev]) => ev === "wheel")).toBe(true);
    firstMount.unmount();
    expect(removeSpy.mock.calls.some(([ev]) => ev === "wheel")).toBe(true);

    addSpy.mockClear();
    const secondMount = render(() => (
      <PixelWorldHost
        locale="en"
        renderState={renderState}
        runtimeLoader={makeRuntimeLoader()}
      />
    ));
    expect(addSpy.mock.calls.some(([ev]) => ev === "wheel")).toBe(true);
    secondMount.unmount();
  });

  it("A6: deduplicates pointerdown + click pan on radar minimap, clears drag on lostpointercapture, and cancels pending mobile safe-area rAF on cleanup", () => {
    const pans = [];
    render(() => (
      <PixelWorldFocusMinimapCard
        locale={() => "en"}
        renderState={() => ({
          world_bounds: { width_cm: 1000000, depth_cm: 1000000 },
          locations: [{ id: "loc-0", name: "Base", pos: { x_cm: 250000, y_cm: 250000, z_cm: 0 } }],
          agents: [{ id: "agent-0", name: "Unit", pos: { x_cm: 500000, y_cm: 500000, z_cm: 0 } }],
          fragment_terrain: [],
          links: [],
          commercial_surface: { next_action: { label: "Inspect" } },
        })}
        onPanToRatio={(rx, ry) => pans.push([rx, ry])}
      />
    ));
    const svg = screen.getByTestId("focus-minimap-radar");
    svg.getBoundingClientRect = () => ({ left: 0, top: 0, width: 200, height: 106, right: 200, bottom: 106 });

    fireEvent.pointerDown(svg, { pointerId: 1, clientX: 100, clientY: 53 });
    fireEvent.pointerUp(svg, { pointerId: 1, clientX: 100, clientY: 53 });
    fireEvent.click(svg, { clientX: 100, clientY: 53 });
    expect(pans).toHaveLength(1);

    fireEvent.pointerDown(svg, { pointerId: 2, clientX: 50, clientY: 40 });
    expect(pans).toHaveLength(2);
    fireEvent(svg, new Event("lostpointercapture", { bubbles: true }));
    fireEvent.pointerMove(svg, { pointerId: 2, clientX: 150, clientY: 80 });
    expect(pans).toHaveLength(2);

    const queuedRafs = new Map();
    let nextRaf = 1;
    vi.spyOn(globalThis, "requestAnimationFrame").mockImplementation((cb) => {
      const id = nextRaf++;
      queuedRafs.set(id, cb);
      return id;
    });
    const cancelSpy = vi.spyOn(globalThis, "cancelAnimationFrame").mockImplementation((id) => {
      queuedRafs.delete(id);
    });

    const rootGetter = vi.fn(() => document.createElement("div"));
    const stop = installPixelWorldMobileSelectionSafeArea(rootGetter);
    expect(queuedRafs.size).toBe(1);
    stop();
    expect(cancelSpy).toHaveBeenCalledOnce();
    expect(queuedRafs.size).toBe(0);
    expect(rootGetter).not.toHaveBeenCalled();
  });
});
