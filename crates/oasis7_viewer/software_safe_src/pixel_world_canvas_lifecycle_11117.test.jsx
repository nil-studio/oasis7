import { createSignal } from "solid-js";
import { readExpandedCssSync } from "./test_support/read_expanded_css.js";
import { seedDomHudPillObstacles } from "./pixel_world_zoom_lod.js";
import { fireEvent, render, screen, waitFor } from "@solidjs/testing-library";
import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  clone,
  noReceiptSnapshot,
  renderPixelWorldHost,
  runtimeMock,
  sampleSnapshot,
  testHarness,
  useTestRustRenderState,
} from "./pixel_world_host_test_support.jsx";

function threeAgentSparseSnapshot(tick = 170) {
  const snapshot = clone(noReceiptSnapshot());
  snapshot.time = tick;
  snapshot.config = {
    space: {
      width_cm: 1_000_000,
      depth_cm: 1_000_000,
      height_cm: 100_000,
    },
  };
  snapshot.model.locations = {};
  snapshot.model.agents = {
    "05b24d23": {
      id: "05b24d23",
      name: "行动体 05b24d23",
      pos: { x_cm: 375_000, y_cm: 492_000, z_cm: 0 },
    },
    "7d0a65bd": {
      id: "7d0a65bd",
      name: "行动体 7d0a65bd",
      pos: { x_cm: 375_000, y_cm: 492_000, z_cm: 0 },
    },
    "8539937e": {
      id: "8539937e",
      name: "行动体 8539937e",
      pos: { x_cm: 685_000, y_cm: 508_000, z_cm: 0 },
    },
  };
  snapshot.model.agent_player_bindings = {};
  snapshot.model.agent_player_public_key_bindings = {};
  return snapshot;
}

describe("pixel world canvas identity, first-frame readiness gate, and recovery (#11117)", () => {
  beforeEach(() => {
    if (!testHarness.canvasContextSpy) {
      testHarness.canvasContextSpy = vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue({ fillRect: () => {}, clearRect: () => {} });
    } else {
      testHarness.canvasContextSpy.mockReturnValue({ fillRect: () => {}, clearRect: () => {} });
    }
  });

  it("gates renderer ready on first_frame_presented when the bridge mounts asynchronously", async () => {
    useTestRustRenderState();
    runtimeMock.sourceOverride = "wasm_bindgen_runtime";
    runtimeMock.mountGates = [Promise.resolve()];
    runtimeMock.mountResults = [
      {
        status: "ready",
        backend: "webgl2",
        mount_epoch: 7,
        first_frame_presented: false,
        fatal: null,
      },
    ];

    const { core } = await renderPixelWorldHost(
      threeAgentSparseSnapshot(170),
      "?test_api=1&connect=0&locale=zh",
      "zh",
    );

    await waitFor(() => {
      expect(runtimeMock.mountCalls).toBe(1);
    });

    const canvas = document.getElementById("pixel-world-embedded-runtime-canvas");
    expect(canvas).not.toBeNull();
    canvas.width = 2162;
    canvas.height = 1366;
    canvas.setAttribute("alt", "Pixel World Embedded Runtime");
    canvas.setAttribute("data-renderer-backend", "webgl2");

    expect(document.querySelector("[data-renderer-ready='true']")).toBeNull();
    expect(core.state.pixelWorldRuntimeStatus).toBe("booting");

    // Stale mount_epoch (< 7) must not prematurely promote the stage to ready.
    runtimeMock.onEvent?.({
      type: "first_frame_presented",
      backend: "webgl2",
      mount_epoch: 6,
      render_version: 1,
    });
    expect(document.querySelector("[data-renderer-ready='true']")).toBeNull();

    // Matching mount_epoch promotes the stage to ready once pixels are presented.
    runtimeMock.onEvent?.({
      type: "first_frame_presented",
      backend: "webgl2",
      mount_epoch: 7,
      render_version: 2,
    });
    runtimeMock.onEvent?.({
      type: "camera_state_changed",
      camera: { zoom: 1, pan_x_px: 0, pan_y_px: 0 },
    });

    await waitFor(() => {
      expect(document.querySelector("[data-renderer-ready='true']")).not.toBeNull();
      expect(core.state.pixelWorldRuntimeStatus).toBe("ready");
    });
  });

  it("re-adopts the bound WebGL2 canvas across transient scope/unavailable unmounts and host remounts", async () => {
    useTestRustRenderState();
    runtimeMock.sourceOverride = "wasm_bindgen_runtime";

    const view = await renderPixelWorldHost(
      threeAgentSparseSnapshot(170),
      "?test_api=1&connect=0&locale=zh",
      "zh",
    );
    const slot = await import("./pixel_world_canvas_surface_slot.js");
    const { PixelWorldHost } = await import("./pixel_world_host.jsx");

    await waitFor(() => {
      expect(document.querySelector("[data-renderer-ready='true']")).not.toBeNull();
    });

    const initialCanvas = document.getElementById("pixel-world-embedded-runtime-canvas");
    expect(initialCanvas).not.toBeNull();
    initialCanvas.width = 2162;
    initialCanvas.height = 1366;
    initialCanvas.setAttribute("alt", "Pixel World Embedded Runtime");
    initialCanvas.setAttribute("data-renderer-backend", "webgl2");
    slot.rememberBoundPixelWorldWebglCanvas(initialCanvas);

    // Simulate transient fatal/unavailable unmount (matching scope_changed or temporary failure).
    fireEvent.click(screen.getByRole("button", { name: "模拟 Renderer Fatal" })); fireEvent.click(screen.getByTestId("pixel-world-confirm-simulate-fatal"));
    await waitFor(() => {
      expect(document.getElementById("pixel-world-embedded-runtime-canvas")).toBeNull();
      expect(initialCanvas.isConnected).toBe(false);
    });

    // Retry re-adopts the exact bound WebGL2 HtmlCanvasElement with its backing dimensions and alt intact.
    fireEvent.click(screen.getByRole("button", { name: "重试画面渲染" }));
    await waitFor(() => {
      expect(document.querySelector("[data-renderer-ready='true']")).not.toBeNull();
    });

    const reenteredCanvas = document.getElementById("pixel-world-embedded-runtime-canvas");
    expect(reenteredCanvas).toBe(initialCanvas);
    expect(reenteredCanvas.width).toBe(2162);
    expect(reenteredCanvas.height).toBe(1366);
    expect(reenteredCanvas.getAttribute("alt")).toBe("Pixel World Embedded Runtime");

    // Full host unmount + remount within the same runtime module graph also preserves the bound WebGL2 canvas.
    view.unmount();
    testHarness.activeCleanup = null;
    expect(initialCanvas.isConnected).toBe(false);

    view.core.injectSnapshot(threeAgentSparseSnapshot(173));
    const remounted = render(() => <PixelWorldHost locale="zh" />);
    testHarness.activeCleanup = remounted.unmount;
    await waitFor(() => {
      expect(document.querySelector("[data-renderer-ready='true']")).not.toBeNull();
    });
    expect(document.getElementById("pixel-world-embedded-runtime-canvas")).toBe(initialCanvas);
  });

  it("handles in-place same-ID canvas replacement without locking the replacement canvas to an unused WebGL2 context", async () => {
    useTestRustRenderState();
    runtimeMock.sourceOverride = "wasm_bindgen_runtime";

    await renderPixelWorldHost(
      threeAgentSparseSnapshot(171),
      "?test_api=1&connect=0&locale=zh",
      "zh",
    );
    const slot = await import("./pixel_world_canvas_surface_slot.js");
    const loader = await import("./pixel_world_runtime_loader.js");

    await waitFor(() => {
      expect(document.querySelector("[data-renderer-ready='true']")).not.toBeNull();
    });

    const boundWebglCanvas = document.getElementById("pixel-world-embedded-runtime-canvas");
    boundWebglCanvas.setAttribute("alt", "Pixel World Embedded Runtime");
    boundWebglCanvas.setAttribute("data-renderer-backend", "webgl2");
    slot.rememberBoundPixelWorldWebglCanvas(boundWebglCanvas);

    const replacementCanvas = document.createElement("canvas");
    replacementCanvas.id = "pixel-world-embedded-runtime-canvas";
    replacementCanvas.className = "pixel-world-canvas__surface";
    replacementCanvas.width = 960;
    replacementCanvas.height = 540;
    const mock2d = { fillRect: vi.fn(), clearRect: vi.fn() };
    const replacementGetContext = vi.fn((kind) => (
      kind === "2d" ? mock2d : { __unexpectedWebglLock: true }
    ));
    replacementCanvas.getContext = replacementGetContext;

    // Confirm probePixelWorldCanvasSurface skips WebGL2 lock when another bound WebGL2 canvas exists.
    expect(loader.probePixelWorldCanvasSurface(replacementCanvas, { search: "" })).toEqual({
      backend: "canvas2d",
      fatal: null,
    });
    expect(replacementGetContext).not.toHaveBeenCalledWith("webgl2", expect.anything());
    expect(replacementGetContext).toHaveBeenCalledWith("2d");

    const mountsBeforeReplace = runtimeMock.mountCalls;
    runtimeMock.mountGates = [Promise.resolve()];
    runtimeMock.mountResults = [
      {
        status: "ready",
        backend: "canvas2d",
        mount_epoch: 9,
        first_frame_presented: false,
        fatal: null,
      },
    ];

    boundWebglCanvas.replaceWith(replacementCanvas);

    await waitFor(() => {
      expect(runtimeMock.mountCalls).toBe(mountsBeforeReplace + 1);
    });
    // Must drop ready state until the replaced canvas actually presents its first frame.
    expect(document.querySelector("[data-renderer-ready='true']")).toBeNull();

    runtimeMock.onEvent?.({
      type: "first_frame_presented",
      backend: "canvas2d",
      mount_epoch: 9,
      render_version: 3,
    });

    await waitFor(() => {
      expect(document.querySelector("[data-renderer-ready='true']")).not.toBeNull();
      expect(document.getElementById("pixel-world-embedded-runtime-canvas")).toBe(replacementCanvas);
    });
  });

  it("transitions to explicit retryable timeout state when first frame does not present in time and recovers on retry", async () => {
    useTestRustRenderState();
    globalThis.__OASIS7_PIXEL_WORLD_FIRST_FRAME_TIMEOUT_MS__ = 60;
    runtimeMock.sourceOverride = "wasm_bindgen_runtime";
    runtimeMock.mountGates = [Promise.resolve()];
    runtimeMock.mountResults = [
      {
        status: "ready",
        backend: "webgl2",
        mount_epoch: 11,
        first_frame_presented: false,
        fatal: null,
      },
    ];

    const { core } = await renderPixelWorldHost(
      sampleSnapshot(),
      "?test_api=1&connect=0&locale=zh",
      "zh",
    );

    await waitFor(() => {
      expect(runtimeMock.mountCalls).toBe(1);
    });
    const boundBeforeFirstFrame = document.getElementById("pixel-world-embedded-runtime-canvas");
    expect(boundBeforeFirstFrame).not.toBeNull();

    await waitFor(() => {
      expect(screen.getByText("世界画布首帧未按时呈现")).toBeInTheDocument();
    });
    expect(document.querySelector("[data-renderer-ready='true']")).toBeNull();
    expect(document.getElementById("pixel-world-embedded-runtime-canvas")).toBeNull();
    expect(core.state.pixelWorldRuntimeStatus).toBe("unavailable");
    expect(core.state.pixelWorldFatal?.code).toBe("pixel_world_first_frame_timeout");

    // WebGL2 first_frame_timeout invalidates the wedged WebGL2 canvas slot while preserving singleton tracking,
    // so retry mounts a fresh replacement canvas probed for Canvas2D fallback without locking a second WebGL2 context.
    const slot = await import("./pixel_world_canvas_surface_slot.js");
    const loader = await import("./pixel_world_runtime_loader.js");
    expect(boundBeforeFirstFrame.__oasis7ContextLost).toBe(true);

    const webglGetContextCalls = [];
    testHarness.canvasContextSpy.mockImplementation(function mockCtx(kind) {
      if (this !== boundBeforeFirstFrame && kind === "webgl2") {
        webglGetContextCalls.push(this);
      }
      return { fillRect: () => {}, clearRect: () => {} };
    });

    globalThis.__OASIS7_PIXEL_WORLD_FIRST_FRAME_TIMEOUT_MS__ = 2000;
    runtimeMock.mountGates = [Promise.resolve()];
    runtimeMock.mountResults = [
      {
        status: "ready",
        backend: "canvas2d",
        mount_epoch: 12,
        first_frame_presented: true,
        fatal: null,
      },
    ];
    fireEvent.click(screen.getByRole("button", { name: "重试画面渲染" }));

    await waitFor(() => {
      expect(document.querySelector("[data-renderer-ready='true']")).not.toBeNull();
      expect(core.state.pixelWorldRuntimeStatus).toBe("ready");
    });
    const retriedCanvas = document.getElementById("pixel-world-embedded-runtime-canvas");
    expect(retriedCanvas).not.toBeNull();
    expect(retriedCanvas).not.toBe(boundBeforeFirstFrame);
    expect(slot.hasOtherBoundPixelWorldWebglCanvas(retriedCanvas)).toBe(true);
    expect(webglGetContextCalls).toHaveLength(0);
    expect(loader.probePixelWorldCanvasSurface(retriedCanvas, { search: "" })).toEqual({
      backend: "canvas2d",
      fatal: null,
    });
    expect(screen.getByTestId("pixel-world-diagnostics-backend")).toHaveTextContent("渲染后端：Canvas2D（2D 回退）");
  });

  it("detects unexpected active canvas detachment, revokes ready state, and recovers drawing on retry", async () => {
    useTestRustRenderState();
    runtimeMock.sourceOverride = "wasm_bindgen_runtime";

    const { core } = await renderPixelWorldHost(
      sampleSnapshot(),
      "?test_api=1&connect=0&locale=zh",
      "zh",
    );
    await waitFor(() => {
      expect(document.querySelector("[data-renderer-ready='true']")).not.toBeNull();
    });

    const activeCanvas = document.getElementById("pixel-world-embedded-runtime-canvas");
    activeCanvas.remove();

    await waitFor(() => {
      expect(screen.getByText("世界画布挂载已失效")).toBeInTheDocument();
    });
    expect(document.querySelector("[data-renderer-ready='true']")).toBeNull();
    expect(core.state.pixelWorldRuntimeStatus).toBe("unavailable");
    expect(core.state.pixelWorldFatal?.code).toBe("pixel_world_renderer_canvas_detached");

    fireEvent.click(screen.getByRole("button", { name: "重试画面渲染" }));
    await waitFor(() => {
      expect(document.querySelector("[data-renderer-ready='true']")).not.toBeNull();
      expect(document.getElementById("pixel-world-embedded-runtime-canvas")).not.toBeNull();
      expect(core.state.pixelWorldRuntimeStatus).toBe("ready");
    });
  });

  it("retries transient requestScopeSnapshot failures without deadlocking scopeReadPending and surfaces explicit retryable failure when exhausted", async () => {
    useTestRustRenderState();
    globalThis.__OASIS7_PIXEL_WORLD_SCOPE_RETRY_DELAYS_MS__ = [25, 35];
    runtimeMock.sourceOverride = "wasm_bindgen_runtime";
    let scopeSnapshotSpy;

    const { core } = await renderPixelWorldHost(
      sampleSnapshot(),
      "?test_api=1&connect=0&locale=zh",
      "zh",
      {
        setupCore(c) {
          c.state.connectionStatus = "connected";
          c.state.viewerProtocol.capabilities = ["world_view"];
          vi.spyOn(c, "requestWorldView").mockImplementation(async (query) => ({
            world_id: c.state.worldId || "W",
            scope_id: "S",
            source_cut: "cut-1",
            request_generation: query.request_generation,
            entities: [],
            relations: [],
            completeness: "complete",
          }));
          scopeSnapshotSpy = vi.spyOn(c, "requestScopeSnapshot");
        },
      },
    );

    await waitFor(() => {
      expect(document.querySelector("[data-renderer-ready='true']")).not.toBeNull();
    });

    // Case A: transient failure on attempt 1 automatically retries and recovers without manual intervention.
    scopeSnapshotSpy
      .mockRejectedValueOnce(new Error("source_unavailable"))
      .mockResolvedValueOnce(sampleSnapshot());

    core.state.auth.authorityEpoch = 2;
    core.requestRender();

    await waitFor(() => {
      expect(scopeSnapshotSpy).toHaveBeenCalledTimes(2);
      expect(document.querySelector("[data-renderer-ready='true']")).not.toBeNull();
      expect(core.state.pixelWorldRuntimeStatus).toBe("ready");
    });

    // Case B: persistent failures exhaust bounded retries and transition out of syncing into explicit retryable failure.
    scopeSnapshotSpy.mockClear();
    scopeSnapshotSpy
      .mockRejectedValueOnce(new Error("scope_timeout_1"))
      .mockRejectedValueOnce(new Error("scope_timeout_2"))
      .mockRejectedValueOnce(new Error("scope_timeout_3"))
      .mockResolvedValueOnce(sampleSnapshot());

    core.state.auth.authorityEpoch = 3;
    core.requestRender();

    await waitFor(() => {
      expect(scopeSnapshotSpy).toHaveBeenCalledTimes(3);
      expect(screen.getByText("未能获取最新授权范围快照")).toBeInTheDocument();
      expect(core.state.pixelWorldFatal?.code).toBe("pixel_world_scope_snapshot_failed");
    });

    // Manual click on Retry resets retry budget and completes scope recovery cleanly.
    fireEvent.click(screen.getByRole("button", { name: "重试画面渲染" }));
    await waitFor(() => {
      expect(scopeSnapshotSpy).toHaveBeenCalledTimes(4);
      expect(document.querySelector("[data-renderer-ready='true']")).not.toBeNull();
      expect(core.state.pixelWorldRuntimeStatus).toBe("ready");
    });
  });

  it("pauses first-frame timeout watchdog while the document tab is hidden and resumes when visible", async () => {
    useTestRustRenderState();
    globalThis.__OASIS7_PIXEL_WORLD_FIRST_FRAME_TIMEOUT_MS__ = 55;
    runtimeMock.sourceOverride = "wasm_bindgen_runtime";
    runtimeMock.mountGates = [Promise.resolve()];
    runtimeMock.mountResults = [
      {
        status: "ready",
        backend: "webgl2",
        mount_epoch: 21,
        first_frame_presented: false,
        fatal: null,
      },
    ];

    const originalHidden = Object.getOwnPropertyDescriptor(Document.prototype, "hidden");
    const originalVis = Object.getOwnPropertyDescriptor(Document.prototype, "visibilityState");
    let isHidden = true;
    Object.defineProperty(document, "hidden", { configurable: true, get: () => isHidden });
    Object.defineProperty(document, "visibilityState", { configurable: true, get: () => (isHidden ? "hidden" : "visible") });

    try {
      const { core } = await renderPixelWorldHost(
        sampleSnapshot(),
        "?test_api=1&connect=0&locale=zh",
        "zh",
      );

      await waitFor(() => {
        expect(runtimeMock.mountCalls).toBe(1);
      });

      const canvas = document.getElementById("pixel-world-embedded-runtime-canvas");
      canvas.width = 1920;
      canvas.height = 1080;
      canvas.setAttribute("alt", "Pixel World Embedded Runtime");
      canvas.setAttribute("data-renderer-backend", "webgl2");

      // Wait well past 2x timeout budget while tab is hidden: must NOT false-timeout.
      await new Promise((resolve) => setTimeout(resolve, 140));
      expect(core.state.pixelWorldFatal).toBeNull();
      expect(core.state.pixelWorldRuntimeStatus).toBe("booting");

      // Tab becomes visible -> watchdog arms and first frame promotes stage to ready.
      isHidden = false;
      document.dispatchEvent(new Event("visibilitychange"));
      runtimeMock.onEvent?.({
        type: "first_frame_presented",
        backend: "webgl2",
        mount_epoch: 21,
        render_version: 2,
      });

      await waitFor(() => {
        expect(document.querySelector("[data-renderer-ready='true']")).not.toBeNull();
        expect(core.state.pixelWorldRuntimeStatus).toBe("ready");
      });
    } finally {
      if (originalHidden) Object.defineProperty(Document.prototype, "hidden", originalHidden);
      else delete document.hidden;
      if (originalVis) Object.defineProperty(Document.prototype, "visibilityState", originalVis);
      else delete document.visibilityState;
    }
  });

  it("clears mountedCanvas on fatal unmount so re-adopting the retained canvas never short-circuits in booting state", async () => {
    useTestRustRenderState();
    runtimeMock.sourceOverride = "wasm_bindgen_runtime";

    await renderPixelWorldHost(
      sampleSnapshot(),
      "?test_api=1&connect=0&locale=zh",
      "zh",
    );
    await waitFor(() => {
      expect(document.querySelector("[data-renderer-ready='true']")).not.toBeNull();
    });

    const initialCanvas = document.getElementById("pixel-world-embedded-runtime-canvas");
    initialCanvas.setAttribute("data-renderer-backend", "webgl2");
    const slot = await import("./pixel_world_canvas_surface_slot.js");
    slot.rememberBoundPixelWorldWebglCanvas(initialCanvas, "webgl2");

    const mountsBefore = runtimeMock.mountCalls;
    fireEvent.click(screen.getByRole("button", { name: "模拟 Renderer Fatal" })); fireEvent.click(screen.getByTestId("pixel-world-confirm-simulate-fatal"));
    await waitFor(() => {
      expect(document.getElementById("pixel-world-embedded-runtime-canvas")).toBeNull();
    });

    // Reattach via diagnostics toolbar button ("重新挂载嵌入式 Renderer") must re-mount the re-adopted canvas cleanly.
    fireEvent.click(screen.getByRole("button", { name: "重新挂载嵌入式 Renderer" }));
    await waitFor(() => {
      expect(runtimeMock.mountCalls).toBe(mountsBefore + 1);
      expect(document.querySelector("[data-renderer-ready='true']")).not.toBeNull();
      expect(document.getElementById("pixel-world-embedded-runtime-canvas")).toBe(initialCanvas);
    });
  });

  it("preserves Cinematic View exit escape during scope_changed and auto-exits focusMode on degraded renderer failures", async () => {
    useTestRustRenderState();
    runtimeMock.sourceOverride = "wasm_bindgen_runtime";

    const { core } = await renderPixelWorldHost(
      sampleSnapshot(),
      "?test_api=1&connect=0&locale=zh",
      "zh",
    );
    await waitFor(() => {
      expect(document.querySelector("[data-renderer-ready='true']")).not.toBeNull();
    });

    fireEvent.click(screen.getByRole("button", { name: "电影视图" }));
    await waitFor(() => {
      expect(document.body.classList.contains("pixel-world-focus-active")).toBe(true);
    });
    const pureBtn = document.getElementById("viewer-focus-maximize");
    if (pureBtn) {
      fireEvent.click(pureBtn);
      expect(document.body.classList.contains("pixel-world-focus-maximized")).toBe(true);
    }

    // Transient scope_changed clears renderState while keeping #viewer-focus-exit available as an escape hatch.
    core.state.auth.authorityEpoch = 2;
    core.requestRender();
    await waitFor(() => {
      expect(core.state.pixelWorldFatal?.code).toBe("pixel_world_scope_changed");
    });
    const escapeBtn = document.getElementById("viewer-focus-exit");
    expect(escapeBtn).not.toBeNull();
    fireEvent.click(escapeBtn);
    await waitFor(() => {
      expect(document.body.classList.contains("pixel-world-focus-active")).toBe(false);
      expect(document.body.classList.contains("pixel-world-focus-maximized")).toBe(false);
    });

    // Re-authorize scope and re-enter Cinematic View, then verify degraded fatal auto-exits focusMode.
    vi.spyOn(core, "requestScopeSnapshot").mockResolvedValueOnce(sampleSnapshot());
    fireEvent.click(screen.getByRole("button", { name: "重试画面渲染" }));
    await waitFor(() => {
      expect(document.querySelector("[data-renderer-ready='true']")).not.toBeNull();
    });
    fireEvent.click(screen.getByRole("button", { name: "电影视图" }));
    await waitFor(() => {
      expect(document.body.classList.contains("pixel-world-focus-active")).toBe(true);
    });

    fireEvent.click(screen.getByRole("button", { name: "模拟 Renderer Fatal" })); fireEvent.click(screen.getByTestId("pixel-world-confirm-simulate-fatal"));
    await waitFor(() => {
      expect(core.state.pixelWorldRuntimeStatus).toBe("unavailable");
      expect(document.body.classList.contains("pixel-world-focus-active")).toBe(false);
      expect(document.querySelector("[data-world-focus='false']")).not.toBeNull();
    });
  });

  it("recovers scope_changed automatically on negotiated sessions without world_view capability and fails fast on manual retry while disconnected", async () => {
    useTestRustRenderState();
    runtimeMock.sourceOverride = "wasm_bindgen_runtime";
    let scopeSnapshotSpy;

    const { core } = await renderPixelWorldHost(
      sampleSnapshot(),
      "?test_api=1&connect=0&locale=zh",
      "zh",
      {
        setupCore(c) {
          c.state.connectionStatus = "connected";
          c.state.viewerProtocol.negotiated = true;
          c.state.viewerProtocol.capabilities = [];
          scopeSnapshotSpy = vi.spyOn(c, "requestScopeSnapshot");
        },
      },
    );

    await waitFor(() => {
      expect(document.querySelector("[data-renderer-ready='true']")).not.toBeNull();
    });

    // Negotiated server without world_view capability still auto-recovers scope_changed via RequestScopeSnapshot.
    scopeSnapshotSpy.mockResolvedValueOnce(sampleSnapshot());
    core.state.auth.authorityEpoch = 4;
    core.requestRender();

    await waitFor(() => {
      expect(scopeSnapshotSpy).toHaveBeenCalledTimes(1);
      expect(document.querySelector("[data-renderer-ready='true']")).not.toBeNull();
      expect(core.state.pixelWorldRuntimeStatus).toBe("ready");
    });

    // Disconnected terminal state fails fast on manual Retry instead of hanging in scope_changed syncing state.
    core.state.connectionStatus = "disconnected";
    core.state.viewerProtocol.negotiated = false;
    scopeSnapshotSpy.mockClear();
    scopeSnapshotSpy.mockRejectedValueOnce(new Error("WebSocket is not connected"));

    core.state.auth.authorityEpoch = 5;
    core.requestRender();
    await waitFor(() => {
      expect(core.state.pixelWorldFatal?.code).toBe("pixel_world_scope_changed");
    });
    expect(scopeSnapshotSpy).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: "重试画面渲染" }));
    await waitFor(() => {
      expect(scopeSnapshotSpy).toHaveBeenCalledTimes(1);
      expect(core.state.pixelWorldFatal?.code).toBe("pixel_world_scope_snapshot_failed");
      expect(screen.getByText("未能获取最新授权范围快照")).toBeInTheDocument();
    });
  });

  it("pauses first-frame timeout watchdog on sub-pixel layout dimensions (< 1 physical pixel) until layout expands", async () => {
    useTestRustRenderState();
    globalThis.__OASIS7_PIXEL_WORLD_FIRST_FRAME_TIMEOUT_MS__ = 55;
    runtimeMock.sourceOverride = "wasm_bindgen_runtime";
    runtimeMock.mountGates = [Promise.resolve()];
    runtimeMock.mountResults = [
      {
        status: "ready",
        backend: "webgl2",
        mount_epoch: 31,
        first_frame_presented: false,
        fatal: null,
      },
    ];

    const originalBodyRect = document.body.getBoundingClientRect;
    const originalDpr = globalThis.devicePixelRatio;
    document.body.getBoundingClientRect = () => ({ width: 1280, height: 800, left: 0, top: 0, right: 1280, bottom: 800 });
    Object.defineProperty(globalThis, "devicePixelRatio", { configurable: true, value: 1 });

    try {
      const { core } = await renderPixelWorldHost(
        sampleSnapshot(),
        "?test_api=1&connect=0&locale=zh",
        "zh",
      );
      // renderPixelWorldHost resets body.innerHTML, keep body layout stub active.
      document.body.getBoundingClientRect = () => ({ width: 1280, height: 800, left: 0, top: 0, right: 1280, bottom: 800 });

      const canvas = document.getElementById("pixel-world-embedded-runtime-canvas");
      let canvasWidth = 0.4;
      canvas.getBoundingClientRect = () => ({ width: canvasWidth, height: 540, left: 0, top: 0, right: canvasWidth, bottom: 540 });

      await waitFor(() => {
        expect(runtimeMock.mountCalls).toBe(1);
      });
      canvas.width = 960;
      canvas.height = 540;

      await new Promise((resolve) => setTimeout(resolve, 140));
      expect(core.state.pixelWorldFatal).toBeNull();
      expect(core.state.pixelWorldRuntimeStatus).toBe("booting");

      canvasWidth = 960;
      runtimeMock.onEvent?.({
        type: "first_frame_presented",
        backend: "webgl2",
        mount_epoch: 31,
        render_version: 2,
      });

      await waitFor(() => {
        expect(document.querySelector("[data-renderer-ready='true']")).not.toBeNull();
        expect(core.state.pixelWorldRuntimeStatus).toBe("ready");
      });
    } finally {
      document.body.getBoundingClientRect = originalBodyRect;
      Object.defineProperty(globalThis, "devicePixelRatio", { configurable: true, value: originalDpr });
    }
  });

  it("converges booting runtime meta, drag-threshold camera baseline lock, active backend diagnostics, and host-owned lastError cleanup", async () => {
    useTestRustRenderState();
    runtimeMock.sourceOverride = "wasm_bindgen_runtime";
    let releaseMount;
    runtimeMock.mountGates = [new Promise((resolve) => { releaseMount = resolve; })];
    runtimeMock.mountResults = [
      {
        status: "ready",
        backend: "webgl2",
        mount_epoch: 41,
        first_frame_presented: true,
        fatal: null,
      },
    ];

    const { core } = await renderPixelWorldHost(
      sampleSnapshot(),
      "?test_api=1&connect=0&locale=zh",
      "zh",
    );

    // A1: core.state immediately reflects booting/loading while async bridge mount is in flight.
    await waitFor(() => {
      expect(core.state.pixelWorldRuntimeStatus).toBe("booting");
      expect(core.state.pixelWorldRuntimeSource).toBe("loading");
      expect(core.state.pixelWorldFatal).toBeNull();
    });

    releaseMount();
    await waitFor(() => {
      expect(document.querySelector("[data-renderer-ready='true']")).not.toBeNull();
      expect(core.state.pixelWorldRuntimeStatus).toBe("ready");
    });

    // A3: Diagnostics surfaces active backend label accurately.
    expect(screen.getByTestId("pixel-world-diagnostics-backend")).toHaveTextContent("渲染后端：WebGL2");

    // A2: 0px click on canvas must NOT lock pre-fit default camera as user-modified baseline.
    runtimeMock.onEvent?.({ type: "camera_state_changed", camera: { zoom: 1, pan_x_px: 0, pan_y_px: 0 } });
    const canvas = document.getElementById("pixel-world-embedded-runtime-canvas");
    const toolbar = screen.getByTestId("pixel-world-camera-controls");
    fireEvent.pointerDown(canvas, { pointerId: 1, clientX: 40, clientY: 40 });
    fireEvent.pointerUp(canvas, { pointerId: 1, clientX: 40, clientY: 40 });

    // Auto-fitted camera update arrives after 0px click: baseline tracks auto-fit so cameraModified stays false.
    runtimeMock.onEvent?.({ type: "camera_state_changed", camera: { zoom: 0.78, pan_x_px: 36, pan_y_px: -18 } });
    await waitFor(() => {
      expect(core.state.pixelWorldCamera?.zoom).toBe(0.78);
    });
    expect(toolbar).toHaveAttribute("data-camera-modified", "false");

    // > 4px drag locks baselineCamera so subsequent pan/zoom marks data-camera-modified="true".
    fireEvent.pointerDown(canvas, { pointerId: 2, clientX: 40, clientY: 40 });
    fireEvent.pointerMove(canvas, { pointerId: 2, clientX: 55, clientY: 40 });
    fireEvent.pointerUp(canvas, { pointerId: 2, clientX: 55, clientY: 40 });
    runtimeMock.onEvent?.({ type: "camera_state_changed", camera: { zoom: 0.78, pan_x_px: 64, pan_y_px: -18 } });
    await waitFor(() => {
      expect(toolbar).toHaveAttribute("data-camera-modified", "true");
    });

    // A4: Fatal sets pixel_world_host:* lastError, and recovery to ready clears host-owned lastError while preserving external errors.
    fireEvent.click(screen.getByRole("button", { name: "模拟 Renderer Fatal" })); fireEvent.click(screen.getByTestId("pixel-world-confirm-simulate-fatal"));
    await waitFor(() => {
      expect(core.state.pixelWorldRuntimeStatus).toBe("unavailable");
      expect(String(core.state.lastError || "")).toContain("pixel_world_host:");
    });

    fireEvent.click(screen.getByRole("button", { name: "重试画面渲染" }));
    await waitFor(() => {
      expect(core.state.pixelWorldRuntimeStatus).toBe("ready");
    });
    expect(core.state.lastError).toBeNull();

    // Non-host lastError is preserved across ready updates, and manual camera flag was reset across fatal recovery.
    core.state.lastError = "transport: transient warning";
    runtimeMock.onEvent?.({ type: "camera_state_changed", camera: { zoom: 1, pan_x_px: 0, pan_y_px: 0 } });
    runtimeMock.onEvent?.({ type: "camera_state_changed", camera: { zoom: 0.82, pan_x_px: 12, pan_y_px: 8 } });
    await waitFor(() => {
      expect(core.state.pixelWorldCamera?.zoom).toBe(0.82);
    });
    expect(screen.getByTestId("pixel-world-camera-controls")).toHaveAttribute("data-camera-modified", "false");
    expect(core.state.lastError).toBe("transport: transient warning");
  });

  it("falls back to fitWorldBounds when world_view reset query fails or overview is budget-limited", async () => {
    useTestRustRenderState();
    runtimeMock.sourceOverride = "wasm_bindgen_runtime";

    window.history.replaceState({}, "", "/software_safe.html?test_api=1&connect=0&locale=zh");
    const core = await import("./legacy_core.js");
    const { PixelWorldHost } = await import("./pixel_world_host.jsx");
    let nextWorldViewResponse = async () => {
      throw new Error("ws disconnected");
    };
    const querySpy = vi.spyOn(core, "requestWorldView").mockImplementation((...args) => nextWorldViewResponse(...args));
    try {
      core.setViewerLocale("zh");
      core.injectSnapshot(sampleSnapshot());
      core.state.viewerProtocol = { negotiated: true, capabilities: ["world_view"] };

      const view = render(() => <PixelWorldHost locale="zh" />);
      testHarness.activeCleanup = view.unmount;
      await waitFor(() => {
        expect(document.querySelector("[data-renderer-ready='true']")).not.toBeNull();
      });

      // Case 1: world_view query rejects / returns null -> falls back to local fitWorldBounds().
      fireEvent.click(screen.getByTestId("pixel-world-camera-reset"));
      await waitFor(() => {
        expect(runtimeMock.fitWorldCalls).toBe(1);
      });

      // Case 2: world_view query returns partial/budget-limited view -> overviewStatus becomes 'unavailable' and falls back to fitWorldBounds().
      nextWorldViewResponse = async () => ({
        schema_version: 1,
        world_id: core.state.worldId || "world-1",
        scope_id: "player:player-one",
        source_cut: "cut-1",
        request_generation: "q-2",
        completeness: "partial",
        budget_limited: true,
        entities: [],
      });
      fireEvent.click(screen.getByTestId("pixel-world-camera-reset"));
      await waitFor(() => {
        expect(runtimeMock.fitWorldCalls).toBe(2);
      });
    } finally {
      querySpy.mockRestore();
    }
  });

  it("schedules immediate renderer updates on live locale, legend_filter, and density_mode changes and restores Pure Theater focus", async () => {
    useTestRustRenderState();
    runtimeMock.sourceOverride = "wasm_bindgen_runtime";

    window.history.replaceState({}, "", "/software_safe.html?test_api=1&connect=0&locale=zh");
    const core = await import("./legacy_core.js");
    const { PixelWorldHost } = await import("./pixel_world_host.jsx");
    core.setViewerLocale("zh");
    core.injectSnapshot(sampleSnapshot());

    const [hostLocale, setHostLocale] = createSignal("zh");
    const view = render(() => <PixelWorldHost locale={hostLocale()} />);
    testHarness.activeCleanup = view.unmount;

    await waitFor(() => {
      expect(document.querySelector("[data-renderer-ready='true']")).not.toBeNull();
    });

    // B4: Controlled locale switch without snapshot tick immediately schedules WASM update with new locale.
    const updatesBeforeLocale = runtimeMock.updateCalls;
    setHostLocale("en");
    await waitFor(() => {
      expect(runtimeMock.updateCalls).toBeGreaterThan(updatesBeforeLocale);
      expect(runtimeMock.lastUpdatedState?.locale).toBe("en");
    });

    // A2: Legend filter and density mode CustomEvents flow into renderState.presentation and schedule updates.
    const updatesBeforeLegend = runtimeMock.updateCalls;
    window.dispatchEvent(new CustomEvent("oasis7:pixel-world-legend-filter", { detail: { layer: "facility" } }));
    await waitFor(() => {
      expect(runtimeMock.updateCalls).toBeGreaterThan(updatesBeforeLegend);
      expect(runtimeMock.lastUpdatedState?.presentation?.legend_filter).toBe("facility");
    });

    const updatesBeforeDensity = runtimeMock.updateCalls;
    window.dispatchEvent(new CustomEvent("oasis7:pixel-world-density-mode", { detail: { mode: "clean" } }));
    await waitFor(() => {
      expect(runtimeMock.updateCalls).toBeGreaterThan(updatesBeforeDensity);
      expect(runtimeMock.lastUpdatedState?.presentation?.density_mode).toBe("clean");
    });

    // U2 & U3: Cinematic selection Command action opens drawer when closed, and Pure Theater toggle restores focus to #viewer-focus-maximize.
    fireEvent.click(screen.getByRole("button", { name: "Cinematic View" }));
    await waitFor(() => {
      expect(document.body.classList.contains("pixel-world-focus-active")).toBe(true);
    });
    const pureBtn = document.getElementById("viewer-focus-maximize");
    expect(pureBtn).not.toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Maximize" }));
    await waitFor(() => {
      expect(document.body.classList.contains("pixel-world-focus-maximized")).toBe(true);
      expect(document.activeElement).toBe(pureBtn);
    });
    fireEvent.click(pureBtn);
    await waitFor(() => {
      expect(document.body.classList.contains("pixel-world-focus-maximized")).toBe(false);
      expect(document.activeElement).toBe(pureBtn);
    });

    core.applySelection({ kind: "agent", id: "agent-0" });
    core.requestRender();
    const openCmdBtn = await screen.findByTestId("pixel-world-selection-open-command");
    fireEvent.click(openCmdBtn);
    expect(document.getElementById("viewer-focus-command-drawer")).toHaveProperty("open", true);
  });

  it("enforces standalone focus-exit positioning, mobile degraded-detail visibility, and expanded HUD pill obstacle selectors", () => {
    const baseCss = readExpandedCssSync("viewer_base.css");
    const terminalCss = readExpandedCssSync("viewer_terminal_shell.css");

    // B1: Standalone .pixel-world-host--focus > .pixel-world-focus-controls stays pinned at top-right z-index 120.
    expect(baseCss).toMatch(/\.pixel-world-host--focus\s*>\s*\.pixel-world-focus-controls\s*\{[^}]*position:\s*absolute;[^}]*top:\s*16px;[^}]*right:\s*16px;[^}]*z-index:\s*120;/s);
    expect(baseCss).toContain(".pixel-world-focus-hud .pixel-world-focus-controls");

    // U1: Mobile detail hiding applies only while data-renderer-state="booting", keeping degraded unavailable details visible.
    expect(terminalCss).toContain('[data-viewer-overlay="renderer-unavailable"][data-renderer-state="booting"] .pixel-world-render-unavailable__detail');
    expect(terminalCss).not.toMatch(/(?:^|\n)\s*\.pixel-world-render-unavailable__detail\s*\{\s*display:\s*none;/);

    // U2: Selection command action in focus mode is hidden only when #viewer-focus-command-drawer[open] is open.
    expect(terminalCss).toContain('[data-viewer-overlay="world-hud"].pixel-world-host--focus:has(#viewer-focus-command-drawer[open]) .pixel-world-canvas__selection .pixel-world-canvas__selection-action { display: none; }');

    // U4: seedDomHudPillObstacles records open exploration disclosure and Cinematic HUD cards.
    const canvas = document.createElement("canvas");
    canvas.getBoundingClientRect = () => ({ left: 0, top: 0, right: 1280, bottom: 720, width: 1280, height: 720 });
    const disclosure = document.createElement("details");
    disclosure.className = "pixel-world-exploration-disclosure";
    disclosure.setAttribute("open", "");
    disclosure.getBoundingClientRect = () => ({ left: 16, top: 96, right: 320, bottom: 360, width: 304, height: 264 });
    const focusRail = document.createElement("div");
    focusRail.className = "pixel-world-focus-rail";
    focusRail.getBoundingClientRect = () => ({ left: 16, top: 120, right: 240, bottom: 300, width: 224, height: 180 });
    document.body.append(canvas, disclosure, focusRail);

    const rects = seedDomHudPillObstacles([], canvas, 1280, 720);
    expect(rects.some((r) => r.left === 12 && r.top === 92)).toBe(true);
    expect(rects.some((r) => r.left === 12 && r.top === 116)).toBe(true);

    // Wave 5 B3, U1 & U3 CSS contracts:
    expect(terminalCss).toContain(".pixel-world-canvas__surface { touch-action: none; -webkit-user-select: none; user-select: none; }");
    expect(terminalCss).toContain('[data-viewer-overlay="world-hud"].pixel-world-host--focus > .pixel-world-canvas { z-index: auto; }');
    expect(terminalCss).toContain("body.pixel-world-focus-active [data-hotspot-tooltip] { z-index: 125; right: 96px; top: 112px; }");
    expect(terminalCss).toContain('.pixel-world-canvas__camera-controls[data-camera-modified="true"]');
  });

  it("replays locale, legend_filter, and density_mode mutations triggered while async adapter.mount is in flight", async () => {
    useTestRustRenderState();
    runtimeMock.sourceOverride = "wasm_bindgen_runtime";
    let resolveMount;
    runtimeMock.mountGates = [new Promise((resolve) => { resolveMount = resolve; })];
    runtimeMock.mountResults = [
      {
        status: "ready",
        backend: "webgl2",
        mount_epoch: 15,
        first_frame_presented: false,
        fatal: null,
      },
    ];

    window.history.replaceState({}, "", "/software_safe.html?test_api=1&connect=0&locale=zh");
    const core = await import("./legacy_core.js");
    const { PixelWorldHost } = await import("./pixel_world_host.jsx");
    core.setViewerLocale("zh");
    core.injectSnapshot(sampleSnapshot());

    const [hostLocale, setHostLocale] = createSignal("zh");
    const view = render(() => <PixelWorldHost locale={hostLocale()} />);
    testHarness.activeCleanup = view.unmount;

    // Wait until waitForRuntimeCanvasAttachment finishes and adapter.mount() is awaiting mountGates[0].
    await waitFor(() => {
      expect(runtimeMock.mountCalls).toBe(1);
    });
    expect(runtimeMock.updateCalls).toBe(0);

    // Mutate locale, legend filter, and density mode DURING the async mount window before pendingFirstFrame exists.
    setHostLocale("en");
    window.dispatchEvent(new CustomEvent("oasis7:pixel-world-legend-filter", { detail: { layer: "agent" } }));
    window.dispatchEvent(new CustomEvent("oasis7:pixel-world-density-mode", { detail: { mode: "rich" } }));

    resolveMount();
    await waitFor(() => {
      expect(runtimeMock.updateCalls).toBeGreaterThanOrEqual(1);
      expect(runtimeMock.lastUpdatedState?.locale).toBe("en");
      expect(runtimeMock.lastUpdatedState?.presentation?.legend_filter).toBe("agent");
      expect(runtimeMock.lastUpdatedState?.presentation?.density_mode).toBe("rich");
    });

    const canvas = document.getElementById("pixel-world-embedded-runtime-canvas");
    canvas.width = 1920;
    canvas.height = 1080;
    runtimeMock.onEvent?.({ type: "first_frame_presented", backend: "webgl2", mount_epoch: 15, render_version: 2 });
    await waitFor(() => {
      expect(document.querySelector("[data-renderer-ready='true']")).not.toBeNull();
    });
  });

  it("syncs controlled legend/density across remounts & Cinematic View, falls back on target_missing overview, and clears unavailable selection notice", async () => {
    useTestRustRenderState();
    runtimeMock.sourceOverride = "wasm_bindgen_runtime";

    window.history.replaceState({}, "", "/software_safe.html?test_api=1&connect=0&locale=zh");
    const core = await import("./legacy_core.js");
    const { PixelWorldCanvasRenderer, PixelWorldHost } = await import("./pixel_world_host.jsx");
    const querySpy = vi.spyOn(core, "requestWorldView").mockImplementation(async (query) => ({
      world_id: core.state.worldId || "W",
      scope_id: "S",
      source_cut: "cut-9",
      request_generation: query.request_generation,
      completeness: "complete",
      relations: [],
      entities: [
        {
          kind: "agent",
          entity_id: "agent-0",
          label: "Agent 0",
          position: { x_cm: "1200", y_cm: "1600", z_cm: "0" },
          provenance: { geometry_source: "authoritative", freshness: "current", valid_at_source_cut: "cut-9" },
        },
      ],
    }));

    try {
      core.setViewerLocale("zh");
      core.injectSnapshot(sampleSnapshot());
      core.state.viewerProtocol = { negotiated: true, capabilities: ["world_view"] };

      const view = render(() => <PixelWorldHost locale="zh" />);
      testHarness.activeCleanup = view.unmount;
      await waitFor(() => {
        expect(document.querySelector("[data-renderer-ready='true']")).not.toBeNull();
      });

      // B4: Controlled legendFilter survives fatal/retry remount and exposes a reset escape pill in Cinematic View.
      window.dispatchEvent(new CustomEvent("oasis7:pixel-world-legend-filter", { detail: { layer: "facility" } }));
      window.dispatchEvent(new CustomEvent("oasis7:pixel-world-density-mode", { detail: { mode: "clean" } }));
      await waitFor(() => {
        expect(document.querySelector("[data-pixel-world-legend='true']")).toHaveAttribute("data-active-legend-filter", "facility");
        expect(screen.getByTestId("pixel-world-density-cycle")).toHaveAttribute("data-density-mode", "clean");
      });
      fireEvent.click(screen.getByRole("button", { name: "模拟 Renderer Fatal" })); fireEvent.click(screen.getByTestId("pixel-world-confirm-simulate-fatal"));
      await waitFor(() => {
        expect(document.querySelector("[data-pixel-world-legend='true']")).toBeNull();
      });
      fireEvent.click(screen.getByRole("button", { name: "重试画面渲染" }));
      await waitFor(() => {
        expect(document.querySelector("[data-pixel-world-legend='true']")).toHaveAttribute("data-active-legend-filter", "facility");
        expect(screen.getByTestId("pixel-world-density-cycle")).toHaveAttribute("data-density-mode", "clean");
      });

      fireEvent.click(screen.getByRole("button", { name: "电影视图" }));
      const cinematicReset = await screen.findByTestId("pixel-world-focus-legend-reset");
      fireEvent.click(cinematicReset);
      await waitFor(() => {
        expect(screen.queryByTestId("pixel-world-focus-legend-reset")).toBeNull();
        expect(runtimeMock.lastUpdatedState?.presentation?.legend_filter).toBeUndefined();
      });
      fireEvent.click(document.getElementById("viewer-focus-exit"));

      // A2: Overview navigation_result with target_missing falls back to fitWorldBounds().
      const fitCallsBefore = runtimeMock.fitWorldCalls;
      fireEvent.click(screen.getByTestId("pixel-world-camera-reset"));
      await waitFor(() => {
        expect(runtimeMock.deriveRenderState.mock.lastCall?.[0]?.navigation?.request_id).toBeTruthy();
      });
      const navId = runtimeMock.deriveRenderState.mock.lastCall[0].navigation.request_id;
      runtimeMock.onEvent?.({ type: "navigation_result", request_id: navId, status: "target_missing" });
      // Must defer fitWorldBounds() until after the WASM callback returns (non-reentrant).
      expect(runtimeMock.fitWorldCalls).toBe(fitCallsBefore);
      await waitFor(() => {
        expect(runtimeMock.fitWorldCalls).toBe(fitCallsBefore + 1);
      });
    } finally {
      querySpy.mockRestore();
    }

    // U2: Unavailable selection status renders a dismiss button and responds to Escape on the canvas.
    testHarness.activeCleanup?.();
    testHarness.activeCleanup = null;
    const [selStatus, setSelStatus] = createSignal("unavailable");
    const onClearSelection = vi.fn(() => setSelStatus(null));
    const standalone = render(() => (
      <PixelWorldCanvasRenderer
        locale={() => "zh"}
        rendererStatus={() => "ready"}
        renderInput={() => ({})}
        renderState={() => ({ agents: [], locations: [], links: [], visual_hotspots: [] })}
        selection={() => null}
        selectionStatus={selStatus}
        onClearSelection={onClearSelection}
      />
    ));
    testHarness.activeCleanup = standalone.unmount;

    expect(document.querySelector('[data-world-selection-status="unavailable"]')).not.toBeNull();
    const clearBtn = screen.getByTestId("pixel-world-selection-clear");
    const standaloneCanvas = document.getElementById("pixel-world-embedded-runtime-canvas");
    fireEvent.keyDown(standaloneCanvas, { key: "Escape" });
    expect(onClearSelection).toHaveBeenCalledTimes(1);
    setSelStatus("unavailable");
    fireEvent.click(screen.getByTestId("pixel-world-selection-clear"));
    expect(onClearSelection).toHaveBeenCalledTimes(2);
    expect(clearBtn).toBeDefined();
  });
});
