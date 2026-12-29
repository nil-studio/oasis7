import { describe, expect, it, vi } from "vitest";

import {
  PIXEL_WORLD_RUNTIME_UNAVAILABLE_CODE,
  createPixelWorldRuntimeBridge,
  probePixelWorldCanvasSurface,
  probePixelWorldWebgl2Surface,
} from "./pixel_world_runtime_loader.js";
import { derivePixelWorldRenderState as deriveStubRenderState } from "../test/pixel_world_runtime_module_stub.js";
import {
  __resetPixelWorldRuntimeModuleForTest,
  resolveBackendModuleUrlForTest,
} from "./pixel_world_runtime_module_selector.js";

describe("pixel world runtime loader", () => {
  it("reports an unavailable WebGL2 surface before runtime mount when neither WebGL2 nor 2D canvas is available", () => {
    const canvas = document.createElement("canvas");
    const getContext = vi.spyOn(canvas, "getContext").mockReturnValue(null);

    expect(probePixelWorldWebgl2Surface(canvas)).toEqual({
      code: "pixel_world_webgl2_unavailable",
      message: "canvas.getContext() returned null; webgl2 not available or canvas already in use",
    });
    expect(getContext).toHaveBeenCalledWith("webgl2", { antialias: false });
    expect(getContext).toHaveBeenCalledWith("2d");
  });

  it("automatically falls back to canvas2d surface when WebGL2 is unavailable but 2D canvas is supported", () => {
    const canvas = document.createElement("canvas");
    const mock2d = { fillRect: vi.fn(), clearRect: vi.fn() };
    const getContext = vi.spyOn(canvas, "getContext").mockImplementation((kind) => (
      kind === "2d" ? mock2d : null
    ));

    expect(probePixelWorldCanvasSurface(canvas, { search: "" })).toEqual({
      backend: "canvas2d",
      fatal: null,
    });
    expect(probePixelWorldWebgl2Surface(canvas, { search: "" })).toBeNull();
    expect(getContext).toHaveBeenNthCalledWith(1, "webgl2", { antialias: false });
    expect(getContext).toHaveBeenNthCalledWith(2, "2d");
  });

  it("honors explicit ?pixel_world_backend=canvas2d route without locking the canvas to WebGL2", () => {
    const canvas = document.createElement("canvas");
    const mock2d = { fillRect: vi.fn(), clearRect: vi.fn() };
    const getContext = vi.spyOn(canvas, "getContext").mockImplementation((kind) => (
      kind === "2d" ? mock2d : { __webgl2: true }
    ));

    expect(probePixelWorldCanvasSurface(canvas, { search: "?pixel_world_backend=canvas2d" })).toEqual({
      backend: "canvas2d",
      fatal: null,
    });
    expect(getContext).not.toHaveBeenCalledWith("webgl2", expect.anything());
    expect(getContext).toHaveBeenCalledWith("2d");
  });

  it("uses the wasm runtime module when it loads successfully", async () => {
    const createPixelWorldBridge = vi.fn(async () => ({
      mount: vi.fn(() => ({ status: "ready" })),
      update: vi.fn(() => ({ status: "ready" })),
      unmount: vi.fn(() => ({ status: "detached" })),
    }));
    const derivePixelWorldRenderState = vi.fn(() => ({ locale: "en" }));

    const runtime = await createPixelWorldRuntimeBridge({
      loadRuntimeModule: async () => ({
        PIXEL_WORLD_RUNTIME_SOURCE: "test_runtime",
        createPixelWorldBridge,
        derivePixelWorldRenderState,
      }),
    });

    expect(runtime.source).toBe("test_runtime");
    expect(runtime.moduleUrl).toContain("pixel-world-bridge/pixel_world_bridge.js");
    expect(createPixelWorldBridge).toHaveBeenCalledTimes(1);
    expect(runtime.deriveRenderState({ locale: "en" })).toEqual({ locale: "en" });
  });

  it("surfaces a structured fatal path when the wasm runtime import fails", async () => {
    const onFatal = vi.fn();
    const runtime = await createPixelWorldRuntimeBridge({
      onFatal,
      loadRuntimeModule: async () => {
        throw new Error("missing wasm bridge");
      },
    });

    expect(runtime.source).toBe("wasm_import_failed");
    expect(runtime.fatal).toMatchObject({
      code: PIXEL_WORLD_RUNTIME_UNAVAILABLE_CODE,
    });

    const mountResult = runtime.bridge.mount(document.createElement("canvas"), {});
    expect(mountResult).toMatchObject({
      status: "unavailable",
      fatal: runtime.fatal,
    });
    expect(onFatal).toHaveBeenCalledWith(expect.objectContaining({
      code: PIXEL_WORLD_RUNTIME_UNAVAILABLE_CODE,
      message: expect.stringContaining("missing wasm bridge"),
    }));
  });

  it("preserves the deterministic optional-payload code for the unavailable viewer surface", async () => {
    const onFatal = vi.fn();
    const runtime = await createPixelWorldRuntimeBridge({
      onFatal,
      loadRuntimeModule: async () => {
        const error = new Error("optional pixel world WASM payload is unavailable: source_missing");
        error.code = "pixel_world_optional_payload_missing";
        throw error;
      },
    });

    expect(runtime.source).toBe("wasm_import_failed");
    expect(runtime.fatal).toMatchObject({
      code: "pixel_world_optional_payload_missing",
      message: expect.stringContaining("source_missing"),
    });
    expect(runtime.bridge.mount(document.createElement("canvas"), {})).toMatchObject({
      status: "unavailable",
      fatal: runtime.fatal,
    });
    expect(onFatal).toHaveBeenCalledWith(runtime.fatal);
  });

  it("surfaces a structured fatal path when the loaded wasm bridge cannot initialize", async () => {
    const onFatal = vi.fn();
    const runtime = await createPixelWorldRuntimeBridge({
      onFatal,
      loadRuntimeModule: async () => ({
        createPixelWorldBridge: async () => {
          throw new Error("WebGL context initialization failed");
        },
      }),
    });

    expect(runtime.source).toBe("wasm_bridge_init_failed");
    expect(runtime.fatal).toMatchObject({
      code: PIXEL_WORLD_RUNTIME_UNAVAILABLE_CODE,
      message: expect.stringContaining("WebGL context initialization failed"),
    });

    const mountResult = runtime.bridge.mount(document.createElement("canvas"), {});
    expect(mountResult).toMatchObject({
      status: "unavailable",
      fatal: runtime.fatal,
    });
    expect(onFatal).toHaveBeenCalledWith(runtime.fatal);
  });

  it("selects the webgl2 backend when navigator.gpu is available", () => {
    __resetPixelWorldRuntimeModuleForTest();
    expect(resolveBackendModuleUrlForTest({
      gpu: {},
    })).toContain("/webgl2/pixel_world_bridge.js");
  });

  it("selects the webgl2 backend when navigator.gpu is unavailable", () => {
    __resetPixelWorldRuntimeModuleForTest();
    expect(resolveBackendModuleUrlForTest({})).toContain("/webgl2/pixel_world_bridge.js");
  });

  it("keeps the static runtime stub derivation explicitly unavailable", () => {
    expect(deriveStubRenderState({
      fallback_render_state: { locale: "en" },
    })).toBeNull();
  });

  it("probes capability on a disposable off-screen canvas without pre-locking the runtime canvas context", () => {
    const runtimeCanvas = document.createElement("canvas");
    const loseContext = vi.fn();
    const touchedCanvases = [];
    const protoSpy = vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation(function mockProto(kind) {
      touchedCanvases.push({ canvas: this, kind });
      if (kind === "webgl2") {
        return {
          getExtension: (ext) => (ext === "WEBGL_lose_context" ? { loseContext } : null),
        };
      }
      return null;
    });
    try {
      expect(probePixelWorldCanvasSurface(runtimeCanvas, { search: "" })).toEqual({
        backend: "webgl2",
        fatal: null,
      });
      expect(touchedCanvases).toHaveLength(1);
      expect(touchedCanvases[0].canvas).not.toBe(runtimeCanvas);
      expect(touchedCanvases[0].kind).toBe("webgl2");
      expect(loseContext).toHaveBeenCalledTimes(1);
    } finally {
      protoSpy.mockRestore();
    }
  });
});
