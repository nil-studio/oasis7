import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const runtimeState = vi.hoisted(() => ({
  mountImpl: null,
  memory: null,
  instances: [],
}));

const originalRequestAnimationFrame = globalThis.requestAnimationFrame;
const originalCancelAnimationFrame = globalThis.cancelAnimationFrame;
const originalMatchMedia = globalThis.matchMedia;

function animationHarness() {
  const callbacks = new Map();
  let nextFrameId = 1;
  globalThis.requestAnimationFrame = vi.fn((callback) => {
    const frameId = nextFrameId;
    nextFrameId += 1;
    callbacks.set(frameId, callback);
    return frameId;
  });
  globalThis.cancelAnimationFrame = vi.fn((frameId) => callbacks.delete(frameId));
  globalThis.matchMedia = vi.fn(() => ({
    matches: false,
    addEventListener: vi.fn(),
    removeEventListener: vi.fn(),
  }));
  return {
    runNext(timestamp) {
      const next = callbacks.entries().next().value;
      if (!next) return false;
      const [frameId, callback] = next;
      callbacks.delete(frameId);
      callback(timestamp);
      return true;
    },
  };
}

const INTEGRITY_PAYLOAD_BYTES = Uint8Array.from([1, 2, 3, 4]);
const INTEGRITY_PAYLOAD_SHA256 = "9f64a747e1b97f131fabb6b447296c9b6f0201e79fb3c5356e6c77e89b6a806a";

function digestBufferFromHex(hex) {
  return Uint8Array.from(hex.match(/.{2}/g).map((pair) => Number.parseInt(pair, 16))).buffer;
}

function installIntegrityCrypto({ digestHex = INTEGRITY_PAYLOAD_SHA256, digestError = null } = {}) {
  const originalCrypto = globalThis.crypto;
  const digest = vi.fn(async () => {
    if (digestError) throw digestError;
    return digestBufferFromHex(digestHex);
  });
  Object.defineProperty(globalThis, "crypto", {
    configurable: true,
    value: { subtle: { digest } },
  });
  return {
    digest,
    restore() {
      if (originalCrypto === undefined) {
        delete globalThis.crypto;
      } else {
        Object.defineProperty(globalThis, "crypto", {
          configurable: true,
          value: originalCrypto,
        });
      }
    },
  };
}

function integrityManifest(overrides = {}) {
  return {
    "pixel_world_bridge_bindgen_bg.wasm": {
      available: true,
      path: "viewer-optional-payload/pixel_world_bridge_bindgen_bg.wasm",
      size_bytes: INTEGRITY_PAYLOAD_BYTES.byteLength,
      sha256: INTEGRITY_PAYLOAD_SHA256,
      ...overrides,
    },
  };
}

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
      this.mount = vi.fn((canvas, renderState) => {
        if (runtimeState.mountImpl) {
          return runtimeState.mountImpl(this, canvas, renderState);
        }
        return { status: "ready" };
      });
      runtimeState.instances.push(this);
    }
  }

  return {
    __esModule: true,
    default: vi.fn(async () => undefined),
    PixelWorldBridge: MockPixelWorldBridge,
    build_pixel_world_render_state_json: vi.fn(),
    createPixelWorldModule: vi.fn(() => ({ default: vi.fn(async () => ({memory:runtimeState.memory})), PixelWorldBridge: MockPixelWorldBridge, build_pixel_world_render_state_json: vi.fn(), display_metrics:vi.fn(()=>JSON.stringify({status:"observed",render_version:7,visible_nonempty_labels:200})) })),
  };
});

describe("pixel world wasm runtime bridge", () => {
  beforeEach(() => { vi.spyOn(WebAssembly, "compile").mockResolvedValue({}); vi.stubGlobal("fetch", vi.fn(async () => ({ok:true, arrayBuffer:async () => new ArrayBuffer(0)}))); });
  afterEach(() => {
    runtimeState.mountImpl = null;
    runtimeState.memory = null;
    runtimeState.instances.length = 0;
    globalThis.requestAnimationFrame = originalRequestAnimationFrame;
    globalThis.cancelAnimationFrame = originalCancelAnimationFrame;
    globalThis.matchMedia = originalMatchMedia;
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
    vi.useRealTimers();
  });

  it("reads metrics from the active instance without initialization or control side effects", async()=>{
    vi.resetModules();
    const original=window.location.href;
    const bindings=await import("./pixel_world_bridge_bindgen.js");
    bindings.createPixelWorldModule.mockClear();
    const module=await import("./pixel_world_runtime_module_wasm.js");
    try {
      window.history.replaceState({},"","?test_api=1");
      expect(module.readPixelWorldDisplayMetrics()).toEqual({status:"uninitialized"});
      expect(bindings.createPixelWorldModule).not.toHaveBeenCalled();
      await module.createPixelWorldBridge({});
      expect(module.readPixelWorldDisplayMetrics()).toEqual({status:"observed",render_version:7,visible_nonempty_labels:200});
      module.readPixelWorldDisplayMetrics();
      expect(bindings.createPixelWorldModule).toHaveBeenCalledTimes(1);
      expect(runtimeState.instances[0].mount).not.toHaveBeenCalled();
      expect(runtimeState.instances[0].update).not.toHaveBeenCalled();
      window.history.replaceState({},"","?test_api=0");
      expect(module.readPixelWorldDisplayMetrics()).toEqual({status:"disabled"});
    } finally { window.history.replaceState({},"",original); }
  });

  it("reads only mounted active memory capacity, tracks growth and invalidates failed/detached leases",async()=>{
    vi.resetModules();animationHarness();const url=window.location.href;window.history.replaceState({},"","?test_api=1");runtimeState.memory=new WebAssembly.Memory({initial:1,maximum:3});
    const module=await import("./pixel_world_runtime_module_wasm.js"),bindings=await import("./pixel_world_bridge_bindgen.js");bindings.createPixelWorldModule.mockClear();
    try{expect(module.readPixelWorldLinearMemoryCapacity()).toEqual({status:"unmounted"});expect(bindings.createPixelWorldModule).not.toHaveBeenCalled();
      const a=await module.createPixelWorldBridge({}),canvas=document.createElement('canvas');a.mount(canvas,{});const first=module.readPixelWorldLinearMemoryCapacity();expect(first.linearCapacityBytes).toBe(65536);runtimeState.memory.grow(1);expect(module.readPixelWorldLinearMemoryCapacity().linearCapacityBytes).toBe(131072);expect(bindings.createPixelWorldModule).toHaveBeenCalledTimes(1);
      const b=await module.createPixelWorldBridge({});b.mount(canvas,{});const next=module.readPixelWorldLinearMemoryCapacity();expect(next.instanceSequence).not.toBe(first.instanceSequence);a.unmount();expect(module.readPixelWorldLinearMemoryCapacity().instanceSequence).toBe(next.instanceSequence);
      runtimeState.mountImpl=()=>({status:'unavailable'});b.mount(canvas,{});expect(module.readPixelWorldLinearMemoryCapacity()).toEqual({status:'unmounted'});
      runtimeState.mountImpl=null;b.mount(canvas,{});const recovered=module.readPixelWorldLinearMemoryCapacity();expect(recovered.instanceSequence).not.toBe(next.instanceSequence);b.unmount();b.mount(canvas,{});expect(module.readPixelWorldLinearMemoryCapacity().instanceSequence).not.toBe(recovered.instanceSequence);b.unmount();expect(module.readPixelWorldLinearMemoryCapacity()).toEqual({status:'unmounted'});window.history.replaceState({},"","?test_api=0");expect(module.readPixelWorldLinearMemoryCapacity()).toEqual({status:'disabled'});
    }finally{window.history.replaceState({},"",url);}
  });

  it("does not invent bytes when memory is not exported and invalidates on fatal",async()=>{
    vi.resetModules();animationHarness();const url=window.location.href;window.history.replaceState({},"","?test_api=1");
    try{const module=await import("./pixel_world_runtime_module_wasm.js"),bridge=await module.createPixelWorldBridge({});bridge.mount(document.createElement('canvas'),{});expect(module.readPixelWorldLinearMemoryCapacity()).toEqual({status:'unavailable',reason:'active_memory_export_missing'});runtimeState.instances.at(-1).onFatal({code:'test'});expect(module.readPixelWorldLinearMemoryCapacity()).toEqual({status:'unmounted'});}finally{window.history.replaceState({},"",url);}
  });

  function pointerEvent(type, options = {}) {
    const event = new MouseEvent(type, {
      bubbles: true,
      cancelable: true,
      clientX: options.clientX ?? 0,
      clientY: options.clientY ?? 0,
    });
    Object.defineProperty(event, "pointerId", {
      configurable: true,
      value: options.pointerId ?? 1,
    });
    return event;
  }

  it("keeps pointer coordinates in CSS space when framebuffer is DPR2", async () => {
    const { createPixelWorldBridge } = await import("./pixel_world_runtime_module_wasm.js");
    const onEvent = vi.fn();
    const bridge = await createPixelWorldBridge({ onEvent });
    const canvas = document.createElement("canvas");
    canvas.width = 960;
    canvas.height = 540;
    canvas.getBoundingClientRect = () => ({
      left: 10,
      top: 20,
      width: 480,
      height: 270,
      right: 490,
      bottom: 290,
      x: 10,
      y: 20,
      toJSON() {
        return this;
      },
    });
    canvas.setPointerCapture = vi.fn();
    canvas.releasePointerCapture = vi.fn();

    runtimeState.mountImpl = (instance) => {
      instance.click.mockImplementation((x, y) => {
        instance.onEvent?.({
          type: "select_entity",
          selection: {
            kind: "agent",
            id: `${x},${y}`,
          },
        });
        return { status: "ready" };
      });
      return { status: "ready" };
    };

    bridge.mount(canvas, { selection: null });
    canvas.dispatchEvent(new MouseEvent("click", {
      clientX: 130,
      clientY: 95,
      bubbles: true,
    }));

    expect(runtimeState.instances).toHaveLength(1);
    expect(runtimeState.instances[0].click).toHaveBeenCalledWith(120, 75);
    expect(onEvent).toHaveBeenCalledWith({
      type: "select_entity",
      selection: {
        kind: "agent",
        id: "120,75",
      },
    });
  });

  it("resolves an available optional WASM payload from the served manifest route", async () => {
    const originalFetch = globalThis.fetch;
    const originalBaseUrl = globalThis.__OASIS7_VIEWER_OPTIONAL_PAYLOAD_BASE_URL__;
    const fetchMock = vi.fn(async () => ({
      status: 200,
      ok: true,
      json: async () => ({
        "pixel_world_bridge_bindgen_bg.wasm": {
          available: true,
          path: "pixel_world_bridge_bindgen_bg.wasm",
          size_bytes: 4,
          sha256: "9f64a747e1b97f131fabb6b447296c9b6f0201e79fb3c5356e6c77e89b6a806a",
        },
      }),
    }));
    globalThis.fetch = fetchMock;
    globalThis.__OASIS7_VIEWER_OPTIONAL_PAYLOAD_BASE_URL__ = "/optional-payload/";
    try {
      const { resolvePixelWorldWasmUrlForTest } = await import("./pixel_world_runtime_module_wasm.js");
      const resolved = await resolvePixelWorldWasmUrlForTest({
        moduleUrl: "https://example.test/viewer/pixel-world-bridge/webgl2/pixel_world_bridge.js",
      });
      expect(resolved.href).toBe("https://example.test/optional-payload/pixel_world_bridge_bindgen_bg.wasm");
      expect(fetchMock).toHaveBeenCalledWith(
        new URL("https://example.test/viewer/optional-payloads.json"),
        { cache: "no-store" },
      );
    } finally {
      globalThis.fetch = originalFetch;
      if (originalBaseUrl === undefined) {
        delete globalThis.__OASIS7_VIEWER_OPTIONAL_PAYLOAD_BASE_URL__;
      } else {
        globalThis.__OASIS7_VIEWER_OPTIONAL_PAYLOAD_BASE_URL__ = originalBaseUrl;
      }
    }
  });

  it("resolves the published split-delivery payload beside the archive web root", async () => {
    const originalFetch = globalThis.fetch;
    const originalBaseUrl = globalThis.__OASIS7_VIEWER_OPTIONAL_PAYLOAD_BASE_URL__;
    const fetchMock = vi.fn(async () => ({
      status: 200,
      ok: true,
      json: async () => ({
        "pixel_world_bridge_bindgen_bg.wasm": {
          available: true,
          path: "viewer-optional-payload/pixel_world_bridge_bindgen_bg.wasm",
          size_bytes: 4,
          sha256: "9f64a747e1b97f131fabb6b447296c9b6f0201e79fb3c5356e6c77e89b6a806a",
        },
      }),
    }));
    globalThis.fetch = fetchMock;
    delete globalThis.__OASIS7_VIEWER_OPTIONAL_PAYLOAD_BASE_URL__;
    try {
      const { resolvePixelWorldWasmUrlForTest } = await import("./pixel_world_runtime_module_wasm.js");
      const resolved = await resolvePixelWorldWasmUrlForTest({
        moduleUrl: "https://example.test/viewer/pixel-world-bridge/webgl2/pixel_world_bridge.js",
      });
      expect(resolved.href).toBe("https://example.test/viewer/viewer-optional-payload/pixel_world_bridge_bindgen_bg.wasm");
      expect(fetchMock).toHaveBeenCalledWith(
        new URL("https://example.test/viewer/optional-payloads.json"),
        { cache: "no-store" },
      );
    } finally {
      globalThis.fetch = originalFetch;
      if (originalBaseUrl === undefined) {
        delete globalThis.__OASIS7_VIEWER_OPTIONAL_PAYLOAD_BASE_URL__;
      } else {
        globalThis.__OASIS7_VIEWER_OPTIONAL_PAYLOAD_BASE_URL__ = originalBaseUrl;
      }
    }
  });

  it("fetches and verifies the split payload before wasm-bindgen initialization", async () => {
    const originalFetch = globalThis.fetch;
    const cryptoHarness = installIntegrityCrypto();
    const fetchMock = vi.fn(async (url) => {
      if (String(url).endsWith("optional-payloads.json")) {
        return {
          status: 200,
          ok: true,
          json: async () => integrityManifest(),
        };
      }
      return {
        status: 200,
        ok: true,
        arrayBuffer: async () => INTEGRITY_PAYLOAD_BYTES.buffer,
      };
    });
    globalThis.fetch = fetchMock;
    try {
      const { loadPixelWorldWasmInputForTest } = await import("./pixel_world_runtime_module_wasm.js");
      const input = await loadPixelWorldWasmInputForTest({
        moduleUrl: "https://example.test/viewer/pixel-world-bridge/webgl2/pixel_world_bridge.js",
      });
      expect(input).toEqual(INTEGRITY_PAYLOAD_BYTES);
      expect(cryptoHarness.digest).toHaveBeenCalledWith("SHA-256", INTEGRITY_PAYLOAD_BYTES);
      expect(fetchMock).toHaveBeenNthCalledWith(
        2,
        new URL("https://example.test/viewer/viewer-optional-payload/pixel_world_bridge_bindgen_bg.wasm"),
        { cache: "no-store", signal: expect.any(AbortSignal) },
      );
    } finally {
      globalThis.fetch = originalFetch;
      cryptoHarness.restore();
    }
  });

  it("uses HTTP cache only for hash-addressed payloads and reloads corrupt cached bytes once", async () => {
    const previousFetch = globalThis.fetch;
    const crypto = installIntegrityCrypto();
    const attempts = [];
    const hashedPath = `viewer-optional-payload/${INTEGRITY_PAYLOAD_SHA256}.wasm`;
    globalThis.fetch = vi.fn(async (url, options) => {
      if (String(url).endsWith("optional-payloads.json")) return {status:200,ok:true,json:async()=>integrityManifest({path:hashedPath})};
      attempts.push(options.cache);
      return {status:200,ok:true,arrayBuffer:async()=>attempts.length === 1 ? new Uint8Array([0]).buffer : INTEGRITY_PAYLOAD_BYTES.buffer};
    });
    try {
      const {loadPixelWorldWasmInputForTest} = await import("./pixel_world_runtime_module_wasm.js");
      await expect(loadPixelWorldWasmInputForTest({moduleUrl:"https://example.test/pixel-world-bridge/webgl2/pixel_world_bridge.js"})).resolves.toEqual(INTEGRITY_PAYLOAD_BYTES);
      expect(attempts).toEqual(["default", "reload"]);
    } finally { globalThis.fetch = previousFetch; crypto.restore(); }
  });

  it("rejects an incompatible descriptor before fetching or initializing its payload", async () => {
    const previousFetch = globalThis.fetch;
    globalThis.fetch = vi.fn(async () => ({status:200,ok:true,json:async()=>integrityManifest({render_input_schema_version:2})}));
    try {
      const {loadPixelWorldWasmInputForTest} = await import("./pixel_world_runtime_module_wasm.js");
      await expect(loadPixelWorldWasmInputForTest({moduleUrl:"https://example.test/pixel-world-bridge/webgl2/pixel_world_bridge.js"})).rejects.toThrow(/unsupported_render_input_schema/);
      expect(globalThis.fetch).toHaveBeenCalledTimes(1);
    } finally { globalThis.fetch = previousFetch; }
  });

  it("rejects an available manifest that omits integrity metadata", async () => {
    const originalFetch = globalThis.fetch;
    const cryptoHarness = installIntegrityCrypto();
    globalThis.fetch = vi.fn(async () => ({
      status: 200,
      ok: true,
      json: async () => integrityManifest({ size_bytes: undefined, sha256: undefined }),
    }));
    try {
      const { loadPixelWorldWasmInputForTest, PIXEL_WORLD_OPTIONAL_PAYLOAD_INTEGRITY_CODE } = await import("./pixel_world_runtime_module_wasm.js");
      await expect(loadPixelWorldWasmInputForTest({
        moduleUrl: "https://example.test/viewer/pixel-world-bridge/webgl2/pixel_world_bridge.js",
      })).rejects.toMatchObject({
        code: PIXEL_WORLD_OPTIONAL_PAYLOAD_INTEGRITY_CODE,
        message: expect.stringContaining("invalid_size_bytes"),
      });
      expect(cryptoHarness.digest).not.toHaveBeenCalled();
    } finally {
      globalThis.fetch = originalFetch;
      cryptoHarness.restore();
    }
  });

  it("rejects a split payload whose byte length differs from the manifest", async () => {
    const originalFetch = globalThis.fetch;
    const cryptoHarness = installIntegrityCrypto();
    const fetchMock = vi.fn(async (url) => String(url).endsWith("optional-payloads.json")
      ? { status: 200, ok: true, json: async () => integrityManifest({ size_bytes: 5 }) }
      : { status: 200, ok: true, arrayBuffer: async () => INTEGRITY_PAYLOAD_BYTES.buffer });
    globalThis.fetch = fetchMock;
    try {
      const { loadPixelWorldWasmInputForTest, PIXEL_WORLD_OPTIONAL_PAYLOAD_INTEGRITY_CODE } = await import("./pixel_world_runtime_module_wasm.js");
      await expect(loadPixelWorldWasmInputForTest({
        moduleUrl: "https://example.test/viewer/pixel-world-bridge/webgl2/pixel_world_bridge.js",
      })).rejects.toMatchObject({
        code: PIXEL_WORLD_OPTIONAL_PAYLOAD_INTEGRITY_CODE,
        message: expect.stringContaining("size_mismatch"),
      });
      expect(cryptoHarness.digest).not.toHaveBeenCalled();
    } finally {
      globalThis.fetch = originalFetch;
      cryptoHarness.restore();
    }
  });

  it("rejects a split payload whose SHA-256 differs from the manifest", async () => {
    const originalFetch = globalThis.fetch;
    const cryptoHarness = installIntegrityCrypto({ digestHex: INTEGRITY_PAYLOAD_SHA256 });
    const fetchMock = vi.fn(async (url) => String(url).endsWith("optional-payloads.json")
      ? { status: 200, ok: true, json: async () => integrityManifest({ sha256: "0".repeat(64) }) }
      : { status: 200, ok: true, arrayBuffer: async () => INTEGRITY_PAYLOAD_BYTES.buffer });
    globalThis.fetch = fetchMock;
    try {
      const { loadPixelWorldWasmInputForTest, PIXEL_WORLD_OPTIONAL_PAYLOAD_INTEGRITY_CODE } = await import("./pixel_world_runtime_module_wasm.js");
      await expect(loadPixelWorldWasmInputForTest({
        moduleUrl: "https://example.test/viewer/pixel-world-bridge/webgl2/pixel_world_bridge.js",
      })).rejects.toMatchObject({
        code: PIXEL_WORLD_OPTIONAL_PAYLOAD_INTEGRITY_CODE,
        message: expect.stringContaining("sha256_mismatch"),
      });
    } finally {
      globalThis.fetch = originalFetch;
      cryptoHarness.restore();
    }
  });

  it("surfaces deterministic typed errors for payload fetch and crypto failures", async () => {
    const originalFetch = globalThis.fetch;
    const cryptoHarness = installIntegrityCrypto({ digestError: new Error("subtle unavailable") });
    const fetchMock = vi.fn(async (url) => {
      if (String(url).endsWith("optional-payloads.json")) {
        return { status: 200, ok: true, json: async () => integrityManifest() };
      }
      throw new Error("payload connection reset");
    });
    globalThis.fetch = fetchMock;
    try {
      const { loadPixelWorldWasmInputForTest, PIXEL_WORLD_OPTIONAL_PAYLOAD_FETCH_CODE } = await import("./pixel_world_runtime_module_wasm.js");
      await expect(loadPixelWorldWasmInputForTest({
        moduleUrl: "https://example.test/viewer/pixel-world-bridge/webgl2/pixel_world_bridge.js",
      })).rejects.toMatchObject({
        code: PIXEL_WORLD_OPTIONAL_PAYLOAD_FETCH_CODE,
        message: expect.stringContaining("payload connection reset"),
      });

      globalThis.fetch = vi.fn(async (url) => String(url).endsWith("optional-payloads.json")
        ? { status: 200, ok: true, json: async () => integrityManifest() }
        : { status: 200, ok: true, arrayBuffer: async () => INTEGRITY_PAYLOAD_BYTES.buffer });
      const { PIXEL_WORLD_OPTIONAL_PAYLOAD_INTEGRITY_CODE } = await import("./pixel_world_runtime_module_wasm.js");
      await expect(loadPixelWorldWasmInputForTest({
        moduleUrl: "https://example.test/viewer/pixel-world-bridge/webgl2/pixel_world_bridge.js",
      })).rejects.toMatchObject({
        code: PIXEL_WORLD_OPTIONAL_PAYLOAD_INTEGRITY_CODE,
        message: expect.stringContaining("digest_failed"),
      });
    } finally {
      globalThis.fetch = originalFetch;
      cryptoHarness.restore();
    }
  });

  it("returns a deterministic missing-payload error instead of probing a stale adjacent WASM", async () => {
    const originalFetch = globalThis.fetch;
    const fetchMock = vi.fn(async () => ({
      status: 200,
      ok: true,
      json: async () => ({
        "pixel_world_bridge_bindgen_bg.wasm": {
          available: false,
          reason: "source_missing",
        },
      }),
    }));
    globalThis.fetch = fetchMock;
    try {
      const { resolvePixelWorldWasmUrlForTest, PIXEL_WORLD_OPTIONAL_PAYLOAD_MISSING_CODE } = await import("./pixel_world_runtime_module_wasm.js");
      await expect(resolvePixelWorldWasmUrlForTest({
        moduleUrl: "https://example.test/viewer/pixel-world-bridge/webgl2/pixel_world_bridge.js",
      })).rejects.toMatchObject({
        code: PIXEL_WORLD_OPTIONAL_PAYLOAD_MISSING_CODE,
        message: expect.stringContaining("source_missing"),
      });
    } finally {
      globalThis.fetch = originalFetch;
    }
  });

  it("keeps the adjacent WASM URL for development when no manifest is served", async () => {
    const originalFetch = globalThis.fetch;
    const fetchMock = vi.fn(async () => ({ status: 404, ok: false }));
    globalThis.fetch = fetchMock;
    try {
      const { resolvePixelWorldWasmUrlForTest } = await import("./pixel_world_runtime_module_wasm.js");
      const resolved = await resolvePixelWorldWasmUrlForTest({
        moduleUrl: "https://example.test/viewer/pixel-world-bridge/webgl2/pixel_world_bridge.js",
      });
      expect(resolved.href).toBe("https://example.test/viewer/pixel-world-bridge/webgl2/pixel_world_bridge_bindgen_bg.wasm");
      expect(fetchMock).toHaveBeenCalledWith(
        new URL("https://example.test/viewer/optional-payloads.json"),
        { cache: "no-store" },
      );
    } finally {
      globalThis.fetch = originalFetch;
    }
  });

  it("clears DOM-origin hover on canvas leave even when the runtime has no hover transition", async () => {
    animationHarness();
    const { createPixelWorldBridge } = await import("./pixel_world_runtime_module_wasm.js");
    const onEvent = vi.fn();
    const bridge = await createPixelWorldBridge({ onEvent });
    const canvas = document.createElement('canvas');
    bridge.mount(canvas, {});
    canvas.dispatchEvent(pointerEvent('pointerleave'));
    expect(onEvent).toHaveBeenCalledWith({ type: 'hover_entity', selection: null });
    bridge.unmount();
  });

  it("caps WASM ambient ticks at 12Hz while leaving pointer input immediate", async () => {
    const animation = animationHarness();
    const { createPixelWorldBridge } = await import("./pixel_world_runtime_module_wasm.js");
    const bridge = await createPixelWorldBridge();
    const canvas = document.createElement("canvas");
    canvas.width = 480;
    canvas.height = 270;
    canvas.getBoundingClientRect = () => ({ left: 0, top: 0, width: 480, height: 270 });
    canvas.setPointerCapture = vi.fn();
    canvas.releasePointerCapture = vi.fn();

    bridge.mount(canvas, { selection: null });
    for (let timestamp = 0; timestamp <= 1_000; timestamp += 16) animation.runNext(timestamp);

    expect(runtimeState.instances).toHaveLength(1);
    expect(runtimeState.instances[0].tick.mock.calls.length).toBeGreaterThan(0);
    expect(runtimeState.instances[0].tick.mock.calls.length).toBeLessThanOrEqual(12);
    canvas.dispatchEvent(pointerEvent("pointerdown", { clientX: 10, clientY: 10 }));
    expect(runtimeState.instances[0].pointer_down).toHaveBeenCalledWith(10, 10, 1);
    bridge.unmount();
  });

  it("reacts to reduced-motion preference changes and removes its media listener on unmount", async () => {
    const animation = animationHarness();
    let mediaChange = null;
    const mediaQuery = {
      matches: false,
      addEventListener: vi.fn((event, callback) => { if (event === "change") mediaChange = callback; }),
      removeEventListener: vi.fn(),
    };
    globalThis.matchMedia = vi.fn(() => mediaQuery);
    const { createPixelWorldBridge } = await import("./pixel_world_runtime_module_wasm.js");
    const bridge = await createPixelWorldBridge();
    const canvas = document.createElement("canvas");
    canvas.width = 480;
    canvas.height = 270;
    canvas.getBoundingClientRect = () => ({ left: 0, top: 0, width: 480, height: 270 });

    bridge.mount(canvas, { selection: null });
    expect(mediaQuery.addEventListener).toHaveBeenCalledWith("change", expect.any(Function));
    mediaChange?.({ matches: true });
    expect(runtimeState.instances[0].set_reduced_motion).toHaveBeenLastCalledWith(true);
    expect(runtimeState.instances[0].tick).toHaveBeenCalledTimes(1);
    expect(animation.runNext(100)).toBe(false);
    mediaQuery.matches = false;
    mediaChange?.({ matches: false });
    expect(runtimeState.instances[0].set_reduced_motion).toHaveBeenLastCalledWith(false);
    bridge.unmount();
    expect(mediaQuery.removeEventListener).toHaveBeenCalledWith("change", expect.any(Function));
  });

  it("suppresses the synthetic click that follows a drag gesture", async () => {
    const { createPixelWorldBridge } = await import("./pixel_world_runtime_module_wasm.js");
    const bridge = await createPixelWorldBridge();
    const canvas = document.createElement("canvas");
    canvas.width = 480;
    canvas.height = 270;
    canvas.getBoundingClientRect = () => ({
      left: 0,
      top: 0,
      width: 480,
      height: 270,
      right: 480,
      bottom: 270,
      x: 0,
      y: 0,
      toJSON() {
        return this;
      },
    });
    canvas.setPointerCapture = vi.fn();
    canvas.releasePointerCapture = vi.fn();

    bridge.mount(canvas, { selection: null });
    canvas.dispatchEvent(pointerEvent("pointerdown", { clientX: 10, clientY: 10 }));
    canvas.dispatchEvent(pointerEvent("pointermove", { clientX: 48, clientY: 10 }));
    canvas.dispatchEvent(pointerEvent("pointerup", { clientX: 48, clientY: 10 }));
    canvas.dispatchEvent(new MouseEvent("click", {
      bubbles: true,
      clientX: 48,
      clientY: 10,
    }));

    expect(runtimeState.instances).toHaveLength(1);
    expect(runtimeState.instances[0].click).not.toHaveBeenCalled();
  });

  it("does not suppress a later click after a cancelled drag", async () => {
    const { createPixelWorldBridge } = await import("./pixel_world_runtime_module_wasm.js");
    const bridge = await createPixelWorldBridge();
    const canvas = document.createElement("canvas");
    canvas.width = 480;
    canvas.height = 270;
    canvas.getBoundingClientRect = () => ({
      left: 0,
      top: 0,
      width: 480,
      height: 270,
      right: 480,
      bottom: 270,
      x: 0,
      y: 0,
      toJSON() {
        return this;
      },
    });
    canvas.setPointerCapture = vi.fn();
    canvas.releasePointerCapture = vi.fn();

    bridge.mount(canvas, { selection: null });
    canvas.dispatchEvent(pointerEvent("pointerdown", { clientX: 10, clientY: 10 }));
    canvas.dispatchEvent(pointerEvent("pointermove", { clientX: 48, clientY: 10 }));
    canvas.dispatchEvent(pointerEvent("pointercancel", { clientX: 48, clientY: 10 }));
    canvas.dispatchEvent(new MouseEvent("click", {
      bubbles: true,
      clientX: 96,
      clientY: 30,
    }));

    expect(runtimeState.instances).toHaveLength(1);
    expect(runtimeState.instances[0].click).toHaveBeenCalledWith(96, 30);
  });

  it("keeps click selection active when pointer jitter stays below the drag threshold", async () => {
    const { createPixelWorldBridge } = await import("./pixel_world_runtime_module_wasm.js");
    const bridge = await createPixelWorldBridge();
    const canvas = document.createElement("canvas");
    canvas.width = 480;
    canvas.height = 270;
    canvas.getBoundingClientRect = () => ({
      left: 0,
      top: 0,
      width: 480,
      height: 270,
      right: 480,
      bottom: 270,
      x: 0,
      y: 0,
      toJSON() {
        return this;
      },
    });
    canvas.setPointerCapture = vi.fn();
    canvas.releasePointerCapture = vi.fn();

    bridge.mount(canvas, { selection: null });
    canvas.dispatchEvent(pointerEvent("pointerdown", { clientX: 10, clientY: 10 }));
    canvas.dispatchEvent(pointerEvent("pointermove", { clientX: 12, clientY: 11 }));
    canvas.dispatchEvent(pointerEvent("pointerup", { clientX: 12, clientY: 11 }));
    canvas.dispatchEvent(new MouseEvent("click", {
      bubbles: true,
      clientX: 12,
      clientY: 11,
    }));

    expect(runtimeState.instances).toHaveLength(1);
    expect(runtimeState.instances[0].click).toHaveBeenCalledWith(12, 11);
  });
  it("aborts a stalled response body after the download budget", async () => {
    vi.useFakeTimers();
    const { loadPixelWorldWasmInputForTest } = await import("./pixel_world_runtime_module_wasm.js");
    let signal;
    globalThis.fetch = vi.fn(async (_url, options) => {
      signal = options.signal;
      return {ok:true, arrayBuffer:() => new Promise(() => {})};
    });
    const failed = expect(loadPixelWorldWasmInputForTest()).rejects.toMatchObject({code:"pixel_world_download_timeout"});
    await vi.advanceTimersByTimeAsync(30000);
    await failed;
    expect(signal.aborted).toBe(true);
  });

  it.each([{digestMs:8000, compileMs:3000}, {digestMs:11000, compileMs:0}])("uses one hash/compile/init budget and ignores late work (%j)", async ({digestMs, compileMs}) => {
    vi.useFakeTimers();
    const cryptoHarness = installIntegrityCrypto();
    cryptoHarness.digest.mockImplementation(() => new Promise(resolve => setTimeout(() => resolve(digestBufferFromHex(INTEGRITY_PAYLOAD_SHA256)), digestMs)));
    globalThis.fetch = vi.fn(async url => String(url).endsWith("optional-payloads.json")
      ? {ok:true, json:async () => integrityManifest()} : {ok:true, arrayBuffer:async () => INTEGRITY_PAYLOAD_BYTES.buffer});
    const {loadPixelWorldWasmInputForTest} = await import("./pixel_world_runtime_module_wasm.js");
    WebAssembly.compile.mockImplementation(() => new Promise(resolve => setTimeout(() => resolve({}), compileMs)));
    const initialize = vi.fn();
    try {
      const failed = expect(loadPixelWorldWasmInputForTest({moduleUrl:"https://example.test/pixel-world-bridge/webgl2/bridge.js", initialize})).rejects.toMatchObject({code:"pixel_world_prepare_timeout"});
      await vi.advanceTimersByTimeAsync(10000); await failed;
      await vi.advanceTimersByTimeAsync(2000);
      expect(initialize).not.toHaveBeenCalled();
    } finally { cryptoHarness.restore(); }
  });

  it("isolates timed-out initialization, retries explicitly and reuses the successful single flight", async () => {
    vi.resetModules();
    vi.useFakeTimers();
    const bindings = await import("./pixel_world_bridge_bindgen.js");
    let finishOld;
    const oldModule = {default:vi.fn(() => new Promise(resolve => {finishOld = resolve;})), PixelWorldBridge:bindings.PixelWorldBridge, build_pixel_world_render_state_json:vi.fn(() => "old")};
    const currentMemory = new WebAssembly.Memory({initial:2});
    const currentModule = {default:vi.fn(async () => ({memory:currentMemory})), PixelWorldBridge:bindings.PixelWorldBridge, build_pixel_world_render_state_json:vi.fn(() => "current")};
    bindings.createPixelWorldModule.mockReturnValueOnce(oldModule).mockReturnValueOnce(currentModule);
    const {createPixelWorldBridge, derivePixelWorldRenderState,readPixelWorldLinearMemoryCapacity} = await import("./pixel_world_runtime_module_wasm.js");
    const failed = expect(createPixelWorldBridge()).rejects.toMatchObject({code:"pixel_world_prepare_timeout"});
    await vi.advanceTimersByTimeAsync(10000); await failed;
    const first = createPixelWorldBridge(), second = createPixelWorldBridge();
    const bridges=await Promise.all([first, second]);
    animationHarness();const originalUrl=window.location.href;window.history.replaceState({},"","?test_api=1");bridges[0].mount(document.createElement("canvas"),{});
    expect(readPixelWorldLinearMemoryCapacity().linearCapacityBytes).toBe(131072);
    expect(currentModule.default).toHaveBeenCalledTimes(1);
    finishOld({memory:new WebAssembly.Memory({initial:1})}); await Promise.resolve(); await Promise.resolve();
    expect(readPixelWorldLinearMemoryCapacity().linearCapacityBytes).toBe(131072);bridges[0].unmount();window.history.replaceState({},"",originalUrl);
    expect(derivePixelWorldRenderState({schema_version:1})).toBe("current");
    await createPixelWorldBridge();
    expect(currentModule.default).toHaveBeenCalledTimes(1);
  });

  it.each([
    {firstDownloadMs:25000, reloadMs:6000, timesOut:true},
    {firstDownloadMs:0, reloadMs:15000, timesOut:false},
  ])("shares download allowance across cache repair without charging it to preparation (%j)", async ({firstDownloadMs, reloadMs, timesOut}) => {
    vi.useFakeTimers();
    const cryptoHarness = installIntegrityCrypto();
    cryptoHarness.digest.mockImplementationOnce(() => new Promise(resolve => setTimeout(() => resolve(digestBufferFromHex("00".repeat(32))), 1000)));
    let downloads = 0;
    const signals = [];
    globalThis.fetch = vi.fn(async (url, options) => {
      if (String(url).endsWith("optional-payloads.json")) return {ok:true, json:async () => integrityManifest({path:`viewer-optional-payload/${INTEGRITY_PAYLOAD_SHA256}.wasm`})};
      const delay = downloads++ ? reloadMs : firstDownloadMs;
      signals.push(options.signal);
      return {ok:true, arrayBuffer:() => new Promise(resolve => setTimeout(() => resolve(INTEGRITY_PAYLOAD_BYTES.buffer), delay))};
    });
    const {loadPixelWorldWasmInputForTest} = await import("./pixel_world_runtime_module_wasm.js");
    const initialize = vi.fn(() => new Promise(resolve => setTimeout(() => resolve("ready"), 2000)));
    try {
      const operation = loadPixelWorldWasmInputForTest({moduleUrl:"https://example.test/pixel-world-bridge/webgl2/bridge.js", initialize});
      const checked = timesOut ? expect(operation).rejects.toMatchObject({code:"pixel_world_download_timeout"}) : expect(operation).resolves.toBe("ready");
      await vi.advanceTimersByTimeAsync(40000); await checked;
      expect(downloads).toBe(2);
      if (timesOut) { expect(signals[1].aborted).toBe(true); expect(initialize).not.toHaveBeenCalled(); }
      else expect(initialize).toHaveBeenCalledTimes(1);
    } finally { cryptoHarness.restore(); }
  });

  it("aborts a stalled manifest body within the shared download budget", async () => {
    vi.useFakeTimers();
    let signal;
    globalThis.fetch = vi.fn(async (_url, options) => {
      signal = options.signal;
      return {ok:true, json:() => new Promise(() => {})};
    });
    const {loadPixelWorldWasmInputForTest} = await import("./pixel_world_runtime_module_wasm.js");
    const failed = expect(loadPixelWorldWasmInputForTest({moduleUrl:"https://example.test/pixel-world-bridge/webgl2/bridge.js"})).rejects.toMatchObject({code:"pixel_world_download_timeout"});
    await vi.advanceTimersByTimeAsync(30000); await failed;
    expect(signal.aborted).toBe(true);
  });

  it("rejects synchronous initialization overruns without relying on timer dispatch", async () => {
    const cryptoHarness = installIntegrityCrypto();
    let elapsed = 0;
    vi.spyOn(performance, "now").mockImplementation(() => elapsed);
    globalThis.fetch = vi.fn(async url => String(url).endsWith("optional-payloads.json")
      ? {ok:true, json:async () => integrityManifest()} : {ok:true, arrayBuffer:async () => INTEGRITY_PAYLOAD_BYTES.buffer});
    const {loadPixelWorldWasmInputForTest} = await import("./pixel_world_runtime_module_wasm.js");
    try {
      await expect(loadPixelWorldWasmInputForTest({moduleUrl:"https://example.test/pixel-world-bridge/webgl2/bridge.js", initialize:() => {elapsed += 11000;}})).rejects.toMatchObject({code:"pixel_world_prepare_timeout"});
    } finally { cryptoHarness.restore(); }
  });


  it("waits for asynchronous WebGL2 camera_state_changed on resetCamera without queueing runaway wheel steps and skips exploration_mode", async () => {
    animationHarness();
    const { createPixelWorldBridge } = await import("./pixel_world_runtime_module_wasm.js");
    const bridge = await createPixelWorldBridge({});
    const canvas = document.createElement("canvas");
    const instance = runtimeState.instances.at(-1);

    const populatedScene = {
      exploration_mode: false,
      world_bounds: { width_cm: 100000, depth_cm: 100000 },
      locations: [{ id: "loc-0", pos: { x_cm: 20000, y_cm: 20000, z_cm: 0 } }],
      agents: [],
    };
    bridge.mount(canvas, populatedScene);
    instance.onEvent?.({ type: "camera_state_changed", camera: { zoom: 1.6, pan_x_px: 40, pan_y_px: -20 } });
    instance.update.mockClear();
    instance.wheel.mockClear();

    // Simulate WebGL2: update() does NOT emit camera_state_changed synchronously
    bridge.resetCamera();
    expect(instance.wheel).not.toHaveBeenCalled();
    expect(instance.update).toHaveBeenCalledTimes(1);
    expect(instance.update.mock.calls[0][0]).toMatchObject({
      exploration_mode: true,
      navigation: { mode: "overview" },
    });

    // Intervening ordinary host updates (such as pauseFollow navigation=stop or snapshot tick) preserve the pending reset
    const updatedTickScene = { ...populatedScene, world_tick: 13, navigation: { request_id: "9", mode: "stop" } };
    bridge.update(updatedTickScene);
    expect(instance.update).toHaveBeenCalledTimes(2);
    expect(instance.update.mock.calls[1][0]).toMatchObject({
      world_tick: 13,
      exploration_mode: true,
      navigation: { mode: "overview" },
    });

    // Once WebGL2 emits the fitted camera on a later frame, the latest non-exploration state is restored
    instance.onEvent?.({ type: "camera_state_changed", camera: { zoom: 1.0, pan_x_px: 0, pan_y_px: 0 } });
    await Promise.resolve();
    expect(instance.update).toHaveBeenCalledTimes(3);
    expect(instance.update.mock.calls[2][0]).toEqual(updatedTickScene);

    // Exploration-mode scenes must defer to spatial.overview() instead of manufacturing a legacy overview
    instance.update.mockClear();
    bridge.update({ ...populatedScene, exploration_mode: true });
    instance.update.mockClear();
    bridge.resetCamera();
    expect(instance.update).not.toHaveBeenCalled();
  });

  it("forwards centerOnSelection, zoomInspectSelection, fitWorldBounds, panToRatio, setZoom, and frameCinematicShot to WASM camera APIs", async () => {
    animationHarness();
    const onEvent = vi.fn();
    const { createPixelWorldBridge } = await import("./pixel_world_runtime_module_wasm.js");
    const bridge = await createPixelWorldBridge({ onEvent });
    const canvas = document.createElement("canvas");
    const instance = runtimeState.instances.at(-1);
    const scene = {
      exploration_mode: false,
      world_bounds: { width_cm: 100000, depth_cm: 100000 },
      selection: { kind: "agent", id: "agent-1" },
      locations: [{ id: "loc-1", pos: { x_cm: 20000, y_cm: 20000, z_cm: 0 } }],
      agents: [{ id: "agent-1", pos: { x_cm: 35000, y_cm: 48000, z_cm: 0 } }],
    };

    bridge.mount(canvas, scene);
    expect(bridge.centerOnSelection()).toBe(true);
    expect(instance.focus_selection).toHaveBeenLastCalledWith("agent", "agent-1", undefined);

    expect(bridge.zoomInspectSelection({ kind: "location", id: "loc-1" })).toBe(true);
    expect(instance.focus_selection).toHaveBeenLastCalledWith("location", "loc-1", 2.0);

    instance.onEvent?.({ type: "camera_state_changed", camera: { zoom: 2.0, pan_x_px: 0, pan_y_px: 0 } });
    expect(bridge.zoomInspectSelection({ kind: "location", id: "loc-1" })).toBe(true);
    expect(instance.focus_selection).toHaveBeenLastCalledWith("location", "loc-1", 2.8);

    expect(bridge.centerOnSelection({ kind: "agent", id: "missing" })).toBe(false);

    expect(bridge.fitWorldBounds()).toBe(true);
    expect(instance.fit_world).toHaveBeenCalledTimes(1);

    bridge.panToRatio(0.25, 0.75);
    expect(instance.pan_to_ratio).toHaveBeenCalledWith(0.25, 0.75);

    bridge.setZoom(1.5);
    expect(instance.set_zoom).toHaveBeenCalledWith(1.5);

    expect(bridge.frameCinematicShot("hero")).toBe(true);
    expect(instance.focus_selection).toHaveBeenLastCalledWith("agent", "agent-1", 1.72);
    expect(onEvent).toHaveBeenCalledWith({
      type: "select_entity",
      selection: { kind: "agent", id: "agent-1" },
    });
  });


  it("wakes unfocused WebGL2 reactive loop on mount, post-mount physical-size follow-up, update, and resize without recursion", async () => {
    vi.useFakeTimers();
    animationHarness();
    runtimeState.mountImpl = () => ({ status: "ready", backend: "webgl2", mount_epoch: 1, first_frame_presented: false });
    const dispatchSpy = vi.spyOn(globalThis, "dispatchEvent");
    const { createPixelWorldBridge } = await import("./pixel_world_runtime_module_wasm.js");
    const bridge = await createPixelWorldBridge({});
    const canvas = document.createElement("canvas");
    let rectWidth = 800;
    canvas.getBoundingClientRect = () => ({ width: rectWidth, height: 450, left: 0, top: 0, right: rectWidth, bottom: 450 });

    const countResizeEvents = () =>
      dispatchSpy.mock.calls.filter(([ev]) => ev?.type === "resize").length;

    bridge.mount(canvas, { exploration_mode: false, agents: [], locations: [] });
    expect(countResizeEvents()).toBe(1);

    // Post-mount follow-up timer wakes frame 2 so physical-resolution sync presents without 500ms unfocused sleep.
    await vi.advanceTimersByTimeAsync(30);
    expect(countResizeEvents()).toBe(2);

    // Scene update wakes unfocused WebGL2 immediately.
    bridge.update({ exploration_mode: false, world_tick: 2, agents: [], locations: [] });
    expect(countResizeEvents()).toBe(3);

    // Layout change inside resize handler wakes once without infinite recursion.
    rectWidth = 960;
    globalThis.dispatchEvent(new Event("resize"));
    expect(countResizeEvents()).toBe(5);
    bridge.unmount();
  });


  it("clears rejected selector import promise so transient backend module fetch failures recover on retry", async () => {
    const selector = await import("./pixel_world_runtime_module_selector.js");
    selector.__resetPixelWorldRuntimeModuleForTest();
    let attempts = 0;
    const mockBridge = { status: "ready" };
    globalThis.__OASIS7_PIXEL_WORLD_BACKEND_MODULE_LOADER__ = async () => {
      attempts += 1;
      if (attempts === 1) {
        throw new Error("transient_cdn_module_error");
      }
      return {
        createPixelWorldBridge: vi.fn(async () => mockBridge),
        derivePixelWorldRenderState: vi.fn((input) => ({ derived: true, input })),
      };
    };
    try {
      await expect(selector.createPixelWorldBridge({})).rejects.toThrow("transient_cdn_module_error");
      expect(attempts).toBe(1);
      await expect(selector.createPixelWorldBridge({})).resolves.toBe(mockBridge);
      expect(attempts).toBe(2);
      expect(selector.derivePixelWorldRenderState({ tick: 9 })).toEqual({
        derived: true,
        input: { tick: 9 },
      });
    } finally {
      delete globalThis.__OASIS7_PIXEL_WORLD_BACKEND_MODULE_LOADER__;
      selector.__resetPixelWorldRuntimeModuleForTest();
    }
  });

  it("allows pre-first-frame ticks and discrete update/resize syncs while off-screen and throttles post-first-frame ambient rAF loop", async () => {
    const harness = animationHarness();
    const originalIO = globalThis.IntersectionObserver;
    let observerCallback = null;
    globalThis.IntersectionObserver = class {
      constructor(cb) {
        observerCallback = cb;
      }
      observe() {}
      disconnect() {}
    };
    runtimeState.mountImpl = () => ({
      status: "ready",
      backend: "canvas2d",
      mount_epoch: 1,
      first_frame_presented: false,
    });
    try {
      const { createPixelWorldBridge } = await import("./pixel_world_runtime_module_wasm.js");
      const bridge = await createPixelWorldBridge({});
      const instance = runtimeState.instances.at(-1);
      const canvas = document.createElement("canvas");
      let rectWidth = 960;
      canvas.getBoundingClientRect = () => ({ width: rectWidth, height: 540, left: 0, top: 0, right: rectWidth, bottom: 540 });

      bridge.mount(canvas, { exploration_mode: false, agents: [], locations: [] });
      expect(instance.tick).toHaveBeenCalledTimes(1);
      const baseMs = performance.now();

      // Scrolled below the fold before first frame presents: pre-first-frame rAF tick must still proceed.
      observerCallback?.([{ isIntersecting: false }]);
      expect(harness.runNext(baseMs + 200)).toBe(true);
      expect(instance.tick).toHaveBeenCalledTimes(2);

      // Once first_frame_presented arrives while still off-screen, continuous ambient rAF loop stops.
      instance.onEvent?.({ type: "first_frame_presented", backend: "canvas2d", mount_epoch: 1, render_version: 1 });
      expect(harness.runNext(baseMs + 400)).toBe(false);
      expect(instance.tick).toHaveBeenCalledTimes(2);

      // Discrete update and resize syncs still execute off-screen so backing buffer & state never go stale.
      bridge.update({ exploration_mode: false, world_tick: 3, agents: [], locations: [] });
      expect(instance.tick).toHaveBeenCalledTimes(3);
      rectWidth = 1024;
      globalThis.dispatchEvent(new Event("resize"));
      expect(instance.tick).toHaveBeenCalledTimes(4);

      // Scrolling back into the viewport resumes the ambient rAF loop.
      observerCallback?.([{ isIntersecting: true }]);
      expect(instance.tick).toHaveBeenCalledTimes(5);
      expect(harness.runNext(baseMs + 600)).toBe(true);
      expect(instance.tick).toHaveBeenCalledTimes(6);
      bridge.unmount();
    } finally {
      if (originalIO === undefined) delete globalThis.IntersectionObserver;
      else globalThis.IntersectionObserver = originalIO;
    }
  });

  it("double-clicking a hovered or clicked entity triggers stepped zoomInspectSelection while ignoring blank canvas double-clicks", async () => {
    animationHarness();
    const { createPixelWorldBridge } = await import("./pixel_world_runtime_module_wasm.js");
    const bridge = await createPixelWorldBridge({});
    const instance = runtimeState.instances.at(-1);
    const canvas = document.createElement("canvas");
    canvas.getBoundingClientRect = () => ({ width: 960, height: 540, left: 0, top: 0, right: 960, bottom: 540 });
    canvas.setPointerCapture = vi.fn();
    canvas.releasePointerCapture = vi.fn();

    bridge.mount(canvas, {
      exploration_mode: false,
      selection: { kind: "agent", id: "agent-0" },
      agents: [{ id: "agent-0", pos: { x_cm: 1000, y_cm: 1000, z_cm: 0 } }],
      locations: [],
    });

    // Double-clicking blank canvas right after mount (before any hover_entity event) must NOT focus existing selection.
    canvas.dispatchEvent(new MouseEvent("dblclick", { bubbles: true, cancelable: true, clientX: 700, clientY: 400 }));
    expect(instance.focus_selection).not.toHaveBeenCalled();

    // Hovering an entity and double-clicking zooms to 2.0x, then 2.8x.
    instance.onEvent?.({ type: "hover_entity", selection: { kind: "agent", id: "agent-0" } });
    canvas.dispatchEvent(new MouseEvent("dblclick", { bubbles: true, cancelable: true, clientX: 120, clientY: 140 }));
    expect(instance.focus_selection).toHaveBeenLastCalledWith("agent", "agent-0", 2.0);

    instance.onEvent?.({ type: "camera_state_changed", camera: { zoom: 2.0, pan_x_px: 0, pan_y_px: 0 } });
    canvas.dispatchEvent(new MouseEvent("dblclick", { bubbles: true, cancelable: true, clientX: 120, clientY: 140 }));
    expect(instance.focus_selection).toHaveBeenLastCalledWith("agent", "agent-0", 2.8);
    expect(instance.focus_selection).toHaveBeenCalledTimes(2);

    // Moving pointer onto blank canvas (hover_entity: null) and double-clicking blank space must NOT zoom-focus stale selection.
    instance.onEvent?.({ type: "hover_entity", selection: null });
    canvas.dispatchEvent(new MouseEvent("pointerdown", { bubbles: true, clientX: 700, clientY: 400 }));
    canvas.dispatchEvent(new MouseEvent("pointerup", { bubbles: true, clientX: 700, clientY: 400 }));
    canvas.dispatchEvent(new MouseEvent("click", { bubbles: true, clientX: 700, clientY: 400 }));
    canvas.dispatchEvent(new MouseEvent("dblclick", { bubbles: true, cancelable: true, clientX: 700, clientY: 400 }));
    expect(instance.focus_selection).toHaveBeenCalledTimes(2);
    bridge.unmount();
  });

  it("flushes imperative camera actions immediately via allowOffscreen even when canvasVisible is false", async () => {
    animationHarness();
    const originalIO = globalThis.IntersectionObserver;
    let observerCallback = null;
    globalThis.IntersectionObserver = class {
      constructor(cb) {
        observerCallback = cb;
      }
      observe() {}
      disconnect() {}
    };
    try {
      const { createPixelWorldBridge } = await import("./pixel_world_runtime_module_wasm.js");
      const bridge = await createPixelWorldBridge({});
      const instance = runtimeState.instances.at(-1);
      const canvas = document.createElement("canvas");
      canvas.getBoundingClientRect = () => ({ width: 960, height: 540, left: 0, top: 0, right: 960, bottom: 540 });
      bridge.mount(canvas, {
        exploration_mode: false,
        world_bounds: { width_cm: 100000, depth_cm: 100000 },
        selection: { kind: "agent", id: "agent-0" },
        agents: [{ id: "agent-0", pos: { x_cm: 20000, y_cm: 30000, z_cm: 0 } }],
        locations: [{ id: "loc-0", pos: { x_cm: 50000, y_cm: 50000, z_cm: 0 } }],
      });
      instance.onEvent?.({ type: "first_frame_presented", backend: "canvas2d", mount_epoch: 1, render_version: 1 });
      observerCallback?.([{ isIntersecting: false }]);
      const baseTicks = instance.tick.mock.calls.length;

      bridge.zoomIn();
      expect(instance.tick).toHaveBeenCalledTimes(baseTicks + 1);
      bridge.zoomOut();
      expect(instance.tick).toHaveBeenCalledTimes(baseTicks + 2);
      bridge.setZoom(2.5);
      expect(instance.tick).toHaveBeenCalledTimes(baseTicks + 3);
      bridge.panToRatio(0.4, 0.6);
      expect(instance.tick).toHaveBeenCalledTimes(baseTicks + 4);
      expect(bridge.centerOnSelection({ kind: "agent", id: "agent-0" })).toBe(true);
      expect(instance.tick).toHaveBeenCalledTimes(baseTicks + 5);
      expect(bridge.zoomInspectSelection({ kind: "agent", id: "agent-0" })).toBe(true);
      expect(instance.tick).toHaveBeenCalledTimes(baseTicks + 6);
      expect(bridge.fitWorldBounds()).toBe(true);
      expect(instance.tick).toHaveBeenCalledTimes(baseTicks + 7);
      expect(bridge.frameCinematicShot("hero")).toBe(true);
      expect(instance.tick).toHaveBeenCalledTimes(baseTicks + 8);
      bridge.resetCamera();
      expect(instance.tick).toHaveBeenCalledTimes(baseTicks + 9);
      bridge.unmount();
    } finally {
      if (originalIO === undefined) delete globalThis.IntersectionObserver;
      else globalThis.IntersectionObserver = originalIO;
    }
  });
});
