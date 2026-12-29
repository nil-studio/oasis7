import { createPixelWorldModule } from "./pixel_world_bridge_bindgen.js";

export const PIXEL_WORLD_RUNTIME_SOURCE = "wasm_bindgen_runtime";
const DRAG_CLICK_SUPPRESSION_THRESHOLD_PX = 4;
const HOTSPOT_TEST_READBACK_CONTRACT = "oasis7_hotspot_pointer_evidence_v1";
const AMBIENT_FRAME_INTERVAL_MS = 1000 / 12;
const LOCATION_TEST_READBACK_CONTRACT = "oasis7_location_frame_evidence_v1";

let runtimeInitPromise = null;
let activeModule = null;
let activeLinearMemory = null;
let mountedMemoryLease = null;
let memoryLeaseSequence = 0;
const DOWNLOAD_BUDGET_MS = 30000;
const PREPARE_BUDGET_MS = 10000;

function timeoutError(stage) {
  const error = new Error(`pixel world ${stage} timed out`);
  error.code = `pixel_world_${stage}_timeout`;
  return error;
}

function cumulativeBudget(milliseconds, stage) {
  let remaining = milliseconds;
  return async (operation, onTimeout) => {
    if (remaining <= 0) throw timeoutError(stage);
    const allowance = remaining;
    const started = performance.now();
    let timer;
    const expired = new Promise((_, reject) => {
      timer = setTimeout(() => { onTimeout?.(); reject(timeoutError(stage)); }, allowance);
    });
    try {
      const result = await Promise.race([Promise.resolve().then(operation), expired]);
      // A synchronous wasm start may prevent timer dispatch until it returns.
      if (performance.now() - started >= allowance) {
        onTimeout?.();
        throw timeoutError(stage);
      }
      return result;
    } catch (error) {
      if (performance.now() - started >= allowance) {
        onTimeout?.();
        throw timeoutError(stage);
      }
      throw error;
    } finally {
      remaining -= performance.now() - started;
      clearTimeout(timer);
    }
  };
}
let resourceStage = "descriptor";
let resourceStageStarted = performance.now();
const resourceStageDurations = {};
const resourceStageListeners = new Set();
function publishResourceStage(stage) {
  const now = performance.now();
  if (stage === "descriptor") {
    for (const key of Object.keys(resourceStageDurations)) delete resourceStageDurations[key];
  } else {
    resourceStageDurations[resourceStage] = (resourceStageDurations[resourceStage] || 0) + now - resourceStageStarted;
  }
  resourceStageStarted = now;
  resourceStage = stage;
  for (const listener of resourceStageListeners) listener(stage);
}

const PIXEL_WORLD_WASM_PAYLOAD_NAME = "pixel_world_bridge_bindgen_bg.wasm";
const PIXEL_WORLD_OPTIONAL_PAYLOAD_MANIFEST_NAME = "optional-payloads.json";
const PIXEL_WORLD_OPTIONAL_PAYLOAD_MISSING_CODE = "pixel_world_optional_payload_missing";
const PIXEL_WORLD_OPTIONAL_PAYLOAD_INTEGRITY_CODE = "pixel_world_optional_payload_integrity_failed";
const PIXEL_WORLD_OPTIONAL_PAYLOAD_FETCH_CODE = "pixel_world_optional_payload_fetch_failed";

function legacyPixelWorldWasmUrl(moduleUrl = import.meta.url) {
  return new URL(PIXEL_WORLD_WASM_PAYLOAD_NAME, moduleUrl);
}

function optionalPayloadManifestUrl(moduleUrl = import.meta.url) {
  // The generated bridge lives at pixel-world-bridge/webgl2/. The manifest is
  // written at the primary viewer-dist root by copy-viewer-web-dist.sh.
  return new URL(`../../${PIXEL_WORLD_OPTIONAL_PAYLOAD_MANIFEST_NAME}`, moduleUrl);
}

function configuredOptionalPayloadBaseUrl(manifestUrl) {
  const configured = globalThis.__OASIS7_VIEWER_OPTIONAL_PAYLOAD_BASE_URL__;
  if (typeof configured === "string" && configured.trim()) {
    return new URL(configured, manifestUrl);
  }
  if (typeof window !== "undefined" && window.location) {
    const queryBase = new URL(window.location.href).searchParams.get("optional_payload_base");
    if (queryBase) {
      return new URL(queryBase, manifestUrl);
    }
  }
  return manifestUrl;
}

function optionalPayloadMissingError(reason = "source_missing") {
  const error = new Error(`optional pixel world WASM payload is unavailable: ${reason}`);
  error.code = PIXEL_WORLD_OPTIONAL_PAYLOAD_MISSING_CODE;
  return error;
}

function optionalPayloadIntegrityError(reason = "integrity_mismatch") {
  const error = new Error(`optional pixel world WASM payload integrity verification failed: ${reason}`);
  error.code = PIXEL_WORLD_OPTIONAL_PAYLOAD_INTEGRITY_CODE;
  return error;
}

function optionalPayloadFetchError(reason = "payload_fetch_failed") {
  const error = new Error(`optional pixel world WASM payload fetch failed: ${reason}`);
  error.code = PIXEL_WORLD_OPTIONAL_PAYLOAD_FETCH_CODE;
  return error;
}

function normalizeOptionalPayloadIntegrity(payload) {
  const sizeBytes = payload?.size_bytes;
  const sha256 = typeof payload?.sha256 === "string" ? payload.sha256.trim().toLowerCase() : "";
  if (!Number.isSafeInteger(sizeBytes) || sizeBytes < 0) {
    throw optionalPayloadIntegrityError("invalid_size_bytes");
  }
  if (!/^[0-9a-f]{64}$/.test(sha256)) {
    throw optionalPayloadIntegrityError("invalid_sha256");
  }
  return { sizeBytes, sha256 };
}

async function resolvePixelWorldWasmDescriptor({ moduleUrl = import.meta.url, signal } = {}) {
  const fallbackUrl = legacyPixelWorldWasmUrl(moduleUrl);
  // Node/jsdom unit tests and source-tree development do not serve a JSON
  // manifest. Keep the legacy adjacent-WASM path in those environments.
  if (typeof window === "undefined" || typeof fetch !== "function") {
    return { url: fallbackUrl, integrity: null };
  }

  const manifestUrl = optionalPayloadManifestUrl(moduleUrl);
  if (manifestUrl.protocol !== "http:" && manifestUrl.protocol !== "https:") {
    return { url: fallbackUrl, integrity: null };
  }
  let response;
  try {
    response = await fetch(manifestUrl, { cache: "no-store", ...(signal ? {signal} : {}) });
  } catch (error) {
    throw optionalPayloadMissingError(error instanceof Error ? error.message : "manifest_fetch_failed");
  }
  if (response.status === 404) {
    return { url: fallbackUrl, integrity: null };
  }
  if (!response.ok) {
    throw optionalPayloadMissingError(`manifest_http_${response.status}`);
  }

  let manifest;
  try {
    manifest = await response.json();
  } catch (error) {
    throw optionalPayloadMissingError(error instanceof Error ? error.message : "manifest_invalid_json");
  }
  const payload = manifest?.[PIXEL_WORLD_WASM_PAYLOAD_NAME];
  if (payload?.available !== true || typeof payload.path !== "string" || !payload.path.trim()) {
    throw optionalPayloadMissingError(payload?.reason || "source_missing");
  }

  if (payload.render_input_schema_version !== undefined && payload.render_input_schema_version !== 1) {
    throw optionalPayloadIntegrityError("unsupported_render_input_schema");
  }

  let url;
  try {
    url = new URL(payload.path, configuredOptionalPayloadBaseUrl(manifestUrl));
  } catch {
    throw optionalPayloadMissingError("invalid_payload_path");
  }
  return {
    url,
    integrity: normalizeOptionalPayloadIntegrity(payload),
  };
}

async function resolvePixelWorldWasmUrl({ moduleUrl = import.meta.url } = {}) {
  const descriptor = await resolvePixelWorldWasmDescriptor({ moduleUrl });
  return descriptor.url;
}

function bytesToHex(bytes) {
  return Array.from(new Uint8Array(bytes), (value) => value.toString(16).padStart(2, "0")).join("");
}

async function downloadPayload(url, cache, downloadBudget) {
  const controller = new AbortController();
  publishResourceStage("download");
  return downloadBudget(async () => {
    try {
      const response = await fetch(url, { cache, signal: controller.signal });
      if (!response?.ok) throw optionalPayloadFetchError(`http_${response?.status ?? "unknown"}`);
      return new Uint8Array(await response.arrayBuffer());
    } catch (error) {
      if (error?.code) throw error;
      throw optionalPayloadFetchError(error instanceof Error ? error.message : "network_error");
    }
  }, () => controller.abort());
}

async function verifyPayload(bytes, integrity) {
  publishResourceStage("verify");
  if (bytes.byteLength !== integrity.sizeBytes) throw optionalPayloadIntegrityError("size_mismatch");
  if (!globalThis.crypto?.subtle?.digest) throw optionalPayloadIntegrityError("crypto_unavailable");
  let digest;
  try { digest = await globalThis.crypto.subtle.digest("SHA-256", bytes); }
  catch { throw optionalPayloadIntegrityError("digest_failed"); }
  if (bytesToHex(digest) !== integrity.sha256) throw optionalPayloadIntegrityError("sha256_mismatch");
}

async function loadPixelWorldWasmInput({ moduleUrl = import.meta.url, initialize = null } = {}) {
  publishResourceStage("descriptor");
  const downloadBudget = cumulativeBudget(DOWNLOAD_BUDGET_MS, "download");
  const prepareBudget = cumulativeBudget(PREPARE_BUDGET_MS, "prepare");
  const descriptorController = new AbortController();
  const descriptor = await downloadBudget(() => resolvePixelWorldWasmDescriptor({ moduleUrl, signal: descriptorController.signal }), () => descriptorController.abort());
  const hashed = descriptor.integrity && descriptor.url.pathname.endsWith(`/${descriptor.integrity.sha256}.wasm`);
  let bytes = await downloadPayload(descriptor.url, hashed ? "default" : "no-store", downloadBudget);
  // Verification, compilation and init share a budget separate from all downloads.
  // A late non-abortable digest/compile/init never owns the published module.
  let abandoned = false;
  const prepare = async () => {
    if (descriptor.integrity) await verifyPayload(bytes, descriptor.integrity);
    if (abandoned) throw new Error("abandoned pixel world preparation");
    if (!initialize) return bytes;
    publishResourceStage("compile");
    const compiled = await WebAssembly.compile(bytes);
    if (abandoned) throw new Error("abandoned pixel world preparation");
    publishResourceStage("prepare");
    const result = await initialize(compiled);
    return result;
  };
  try { return await prepareBudget(prepare, () => { abandoned = true; }); }
  catch (error) {
    if (!hashed || error?.code !== PIXEL_WORLD_OPTIONAL_PAYLOAD_INTEGRITY_CODE
        || !/size_mismatch|sha256_mismatch/.test(error.message)) throw error;
    bytes = await downloadPayload(descriptor.url, "reload", downloadBudget);
    return prepareBudget(prepare, () => { abandoned = true; });
  }
}

function pixelWorldTestApiEnabled() {
  return new URLSearchParams(window.location.search || "").get("test_api") === "1";
}

function ensurePixelWorldBridgeModule() {
  if (!runtimeInitPromise) {
    // The generated factory gives each attempt private wasm-bindgen mutable
    // state. Abandoned initialization cannot overwrite a later attempt.
    const candidate = createPixelWorldModule();
    const attempt = loadPixelWorldWasmInput({ initialize: bytes => candidate.default({ module_or_path: bytes }) })
      .then(exports => {
        if (runtimeInitPromise !== attempt) return;
        activeModule = candidate;
        activeLinearMemory = exports?.memory instanceof WebAssembly.Memory ? exports.memory : null;
        publishResourceStage("ready");
      });
    runtimeInitPromise = attempt;
    attempt.catch(() => { if (runtimeInitPromise === attempt) { runtimeInitPromise = null; publishResourceStage("unavailable"); } });
  }
  return runtimeInitPromise;
}

function toCanvasPoint(canvas, event) {
  const rect = canvas.getBoundingClientRect();
  if (!rect.width || !rect.height) {
    return null;
  }
  return {
    x: event.clientX - rect.left,
    y: event.clientY - rect.top,
  };
}

export async function createPixelWorldBridge({ onEvent, onFatal } = {}) {
  const progress = stage => onEvent?.({type:"resource_stage", stage, durations_ms: {...resourceStageDurations}});
  resourceStageListeners.add(progress);
  progress(resourceStage);
  try { await ensurePixelWorldBridgeModule(); }
  finally { resourceStageListeners.delete(progress); }

  let mountedCanvas = null;
  let lastRenderState = null;
  let pendingPostResetState = null;
  let pendingResetRequestId = null;
  let lastCamera = { zoom: 1, pan_x_px: 0, pan_y_px: 0 };
  let resetSequence = 0;

  function hasValidPoint(pos) {
    return Boolean(pos && Number.isFinite(pos.x_cm) && Number.isFinite(pos.y_cm));
  }

  function hasAutoFitPoints(state) {
    const bounds = state?.world_bounds;
    if (!bounds || !(Number(bounds.width_cm) > 0) || !(Number(bounds.depth_cm) > 0)) {
      return false;
    }
    const locationIdsWithPos = new Set();
    for (const loc of state.locations || []) {
      if (hasValidPoint(loc?.pos)) {
        locationIdsWithPos.add(loc.id);
        return true;
      }
    }
    for (const agent of state.agents || []) {
      if (hasValidPoint(agent?.pos) || (agent?.location_id && locationIdsWithPos.has(agent.location_id))) {
        return true;
      }
    }
    for (const mod of state.module_visual_entities || []) {
      if (hasValidPoint(mod?.pos)) return true;
    }
    for (const beacon of state.site_beacons || []) {
      if (hasValidPoint(beacon?.pos)) return true;
    }
    return false;
  }
  let memoryLease = null;
  let animationFrameId = null;
  let removeCanvasListeners = () => {};
  let dragState = null;
  let suppressNextClick = false;
  let lastHoveredEntity = null;
  let lastClickSelectedEntity = null;
  let lastAmbientTickMs = Number.NEGATIVE_INFINITY;
  let reducedMotion = false;
  let documentVisible = true;
  let canvasVisible = true;
  let firstFrameConfirmed = false;
  let visibilityObserver = null;
  let removeLifecycleListeners = () => {};
  let animationGeneration = 0;

  const runtime = new activeModule.PixelWorldBridge(
    (event) => {
      if (event?.type === "hover_entity") {
        lastHoveredEntity = event.selection && event.selection.kind !== "hotspot" ? event.selection : null;
        if (mountedCanvas) mountedCanvas.style.cursor = event.selection ? "pointer" : "grab";
      }
      if (event?.type === "select_entity" && event.selection?.kind && event.selection?.id) {
        lastClickSelectedEntity = event.selection;
      }
      if (event?.type === "first_frame_presented") {
        firstFrameConfirmed = true;
        clearPostMountWakeTimer();
        if (!canvasVisible) stopAnimationLoop();
      }
      if (event?.type === "camera_state_changed" && event.camera) {
        lastCamera = {
          zoom: Number(event.camera.zoom) || 1,
          pan_x_px: Number(event.camera.pan_x_px) || 0,
          pan_y_px: Number(event.camera.pan_y_px) || 0,
        };
        if (pendingResetRequestId && pendingPostResetState) {
          const restoreState = pendingPostResetState;
          pendingResetRequestId = null;
          pendingPostResetState = null;
          queueMicrotask(() => {
            if (mountedCanvas && lastRenderState === restoreState) {
              runtime.update(restoreState);
              syncRuntime({ allowOffscreen: true });
            }
          });
        }
      }
      onEvent?.(event);
    },
    (fatal) => {
      if (mountedMemoryLease === memoryLease) mountedMemoryLease = null;
      onFatal?.(fatal);
    },
  );

  function stopAnimationLoop() {
    animationGeneration += 1;
    if (animationFrameId !== null) {
      cancelAnimationFrame(animationFrameId);
      animationFrameId = null;
    }
  }

  function canTick() {
    return documentVisible && (canvasVisible || !firstFrameConfirmed);
  }

  function syncRuntime({ allowOffscreen = false } = {}) {
    if (!documentVisible) return false;
    if (!canvasVisible && !allowOffscreen && firstFrameConfirmed) return false;
    runtime.tick(performance.now());
    return true;
  }

  let wakingWebglLoop = false;
  let postMountWakeTimer = null;
  function clearPostMountWakeTimer() {
    if (postMountWakeTimer !== null) {
      clearTimeout(postMountWakeTimer);
      postMountWakeTimer = null;
    }
  }
  function wakeWebglLoop() {
    if (wakingWebglLoop || typeof Event !== "function") return;
    wakingWebglLoop = true;
    try {
      globalThis.dispatchEvent?.(new Event("resize"));
    } finally {
      wakingWebglLoop = false;
    }
  }

  function targetExistsInRenderState(state, target) {
    if (!state || !target?.kind || !target?.id) return false;
    const listMap = {
      agent: state.agents,
      location: state.locations,
      module_visual: state.module_visual_entities,
      factory: state.module_visual_entities,
      industry_aggregate: state.industry_aggregates,
      site_beacon: state.site_beacons,
      spatial_crisis: state.spatial_crises,
      world_event: state.world_events,
    };
    const items = listMap[target.kind];
    return Array.isArray(items) && items.some((item) => item?.id === target.id);
  }

  function startAnimationLoop() {
    stopAnimationLoop();
    reducedMotion = globalThis.matchMedia?.("(prefers-reduced-motion: reduce)")?.matches === true;
    runtime.set_reduced_motion(reducedMotion);
    if (reducedMotion || !canTick()) return;
    const generation = animationGeneration;
    const tick = (animationMs) => {
      animationFrameId = null;
      if (generation !== animationGeneration || !canTick()) return;
      try {
        if (animationMs - lastAmbientTickMs >= AMBIENT_FRAME_INTERVAL_MS) {
          runtime.tick(animationMs);
          lastAmbientTickMs = animationMs;
        }
        if (generation === animationGeneration && canTick()) animationFrameId = requestAnimationFrame(tick);
      } catch (error) {
        stopAnimationLoop();
        onFatal?.({
          code: "pixel_world_renderer_fatal",
          message: error instanceof Error ? error.message : String(error || "renderer fatal"),
        });
      }
    };
    animationFrameId = requestAnimationFrame(tick);
  }

  function attachLifecycleHooks(canvas) {
    removeLifecycleListeners();
    documentVisible = document.hidden !== true;
    canvasVisible = true;
    const mediaQuery = globalThis.matchMedia?.("(prefers-reduced-motion: reduce)");
    const onMotionChange = (event) => {
      reducedMotion = event.matches === true;
      runtime.set_reduced_motion(reducedMotion);
      if (reducedMotion) stopAnimationLoop(); else resume();
    };
    mediaQuery?.addEventListener?.("change", onMotionChange);
    const resume = () => {
      if (!canTick()) return;
      try {
        syncRuntime();
        wakeWebglLoop();
        startAnimationLoop();
      } catch (error) {
        onFatal?.({ code: "pixel_world_renderer_fatal", message: error instanceof Error ? error.message : String(error) });
      }
    };
    const onVisibilityChange = () => {
      documentVisible = document.hidden !== true;
      if (documentVisible) resume(); else stopAnimationLoop();
    };
    document.addEventListener("visibilitychange", onVisibilityChange);
    const disposers = [
      () => document.removeEventListener("visibilitychange", onVisibilityChange),
      () => mediaQuery?.removeEventListener?.("change", onMotionChange),
    ];
    let lastResizeSignature = (() => {
      const rect = canvas.getBoundingClientRect?.();
      return `${rect?.width ?? 0}x${rect?.height ?? 0}@${globalThis.devicePixelRatio ?? 1}`;
    })();
    const onResize = () => {
      const rect = canvas.getBoundingClientRect?.();
      const nextSignature = `${rect?.width ?? 0}x${rect?.height ?? 0}@${globalThis.devicePixelRatio ?? 1}`;
      if (nextSignature === lastResizeSignature) return;
      if (!syncRuntime({ allowOffscreen: true })) return;
      lastResizeSignature = nextSignature;
      wakeWebglLoop();
    };
    globalThis.addEventListener?.("resize", onResize);
    disposers.push(() => globalThis.removeEventListener?.("resize", onResize));
    if (globalThis.ResizeObserver) {
      const resizeObserver = new ResizeObserver(onResize);
      resizeObserver.observe(canvas);
      disposers.push(() => resizeObserver.disconnect());
    }
    if (globalThis.IntersectionObserver) {
      visibilityObserver = new IntersectionObserver((entries) => {
        const nextVisible = entries.some((entry) => entry.isIntersecting);
        if (nextVisible === canvasVisible) return;
        canvasVisible = nextVisible;
        if (canvasVisible) resume();
        else if (!canTick()) stopAnimationLoop();
      });
      visibilityObserver.observe(canvas);
      disposers.push(() => visibilityObserver?.disconnect());
    }
    removeLifecycleListeners = () => {
      for (const dispose of disposers.splice(0)) dispose();
      visibilityObserver = null;
    };
  }

  function cleanupCanvasListeners() {
    removeCanvasListeners();
    removeCanvasListeners = () => {};
    dragState = null;
    if (mountedCanvas) {
      mountedCanvas.style.cursor = "default";
    }
  }

  function attachCanvasListeners(canvas) {
    cleanupCanvasListeners();
    const disposers = [];

    const onPointerDown = (event) => {
      const point = toCanvasPoint(canvas, event);
      if (!point) {
        return;
      }
      dragState = {
        pointerId: event.pointerId,
        startX: point.x,
        startY: point.y,
        moved: false,
      };
      suppressNextClick = false;
      lastClickSelectedEntity = null;
      canvas.style.cursor = "grabbing";
      canvas.setPointerCapture?.(event.pointerId);
      pendingResetRequestId = null;
      pendingPostResetState = null;
      runtime.pointer_down(point.x, point.y, event.pointerId);
      syncRuntime();
    };

    const onPointerMove = (event) => {
      const point = toCanvasPoint(canvas, event);
      if (!point) {
        return;
      }
      if (dragState && dragState.pointerId === event.pointerId) {
        const deltaX = point.x - dragState.startX;
        const deltaY = point.y - dragState.startY;
        dragState.moved = Math.hypot(deltaX, deltaY) > DRAG_CLICK_SUPPRESSION_THRESHOLD_PX;
      }
      runtime.pointer_move(point.x, point.y, false, event.pointerId);
      syncRuntime();
    };

    const onPointerLeave = (event) => {
      canvas.style.cursor = "default";
      runtime.pointer_move(0, 0, true, event.pointerId ?? -1);
      syncRuntime();
      // Accessible DOM controls can set hover without changing Rust's hover
      // key. Leaving the canvas clears that presentation state as well.
      lastHoveredEntity = null;
      onEvent?.({ type: "hover_entity", selection: null });
    };

    const safeReleaseCapture = (pointerId) => {
      try {
        if (!canvas.hasPointerCapture || canvas.hasPointerCapture(pointerId)) {
          canvas.releasePointerCapture?.(pointerId);
        }
      } catch {}
    };

    const onPointerUp = (event) => {
      const moved = dragState?.pointerId === event.pointerId && dragState?.moved === true;
      // A cancelled pointer sequence cannot produce the compatibility click
      // emitted after a completed drag, so it must not suppress a later user click.
      suppressNextClick = event.type === "pointerup" && moved;
      dragState = null;
      canvas.style.cursor = "grab";
      runtime.pointer_up(event.pointerId);
      syncRuntime();
      safeReleaseCapture(event.pointerId);
    };

    const onLostPointerCapture = (event) => {
      if (!dragState || (event?.pointerId != null && dragState.pointerId !== event.pointerId)) return;
      dragState = null;
      suppressNextClick = false;
      canvas.style.cursor = "grab";
      runtime.pointer_up(event.pointerId);
      syncRuntime();
    };

    const onWheel = (event) => {
      event.preventDefault();
      pendingResetRequestId = null;
      pendingPostResetState = null;
      runtime.wheel(event.deltaY);
      syncRuntime();
    };

    const onClick = (event) => {
      const point = toCanvasPoint(canvas, event);
      if (!point) {
        return;
      }
      if (suppressNextClick) {
        suppressNextClick = false;
        return;
      }
      runtime.click(point.x, point.y);
      syncRuntime();
    };

    const onDblClick = (event) => {
      const point = toCanvasPoint(canvas, event);
      if (!point || suppressNextClick) return;
      const target = lastHoveredEntity || lastClickSelectedEntity;
      if (!target?.kind || !target?.id || target.kind === "hotspot") return;
      if (applyZoomInspectSelection(target)) {
        event.preventDefault();
      }
    };

    const bind = (name, handler, options) => {
      canvas.addEventListener(name, handler, options);
      disposers.push(() => canvas.removeEventListener(name, handler, options));
    };

    bind("pointerdown", onPointerDown);
    bind("pointermove", onPointerMove);
    bind("pointerleave", onPointerLeave);
    bind("pointerup", onPointerUp);
    bind("pointercancel", onPointerUp);
    bind("lostpointercapture", onLostPointerCapture);
    bind("wheel", onWheel, { passive: false });
    bind("click", onClick);
    bind("dblclick", onDblClick);

    canvas.style.cursor = "grab";
    removeCanvasListeners = () => {
      for (const dispose of disposers.splice(0)) {
        dispose();
      }
      suppressNextClick = false;
    };
  }

  function applyZoomInspectSelection(selection) {
    const target = selection?.kind && selection?.id ? selection : lastRenderState?.selection;
    if (!mountedCanvas || !targetExistsInRenderState(lastRenderState, target)) return false;
    pendingResetRequestId = null;
    pendingPostResetState = null;
    const currentZoom = Number(lastCamera.zoom) || 1;
    const nextZoom = currentZoom < 1.85 ? 2.0 : currentZoom < 2.65 ? 2.8 : 1.0;
    if (typeof runtime.focus_selection === "function") {
      runtime.focus_selection(target.kind, target.id, nextZoom);
    }
    syncRuntime({ allowOffscreen: true });
    wakeWebglLoop();
    return true;
  }

  return {
    mount(canvas, renderState) {
      mountedMemoryLease = null;
      mountedCanvas = canvas;
      lastRenderState = renderState;
      pendingResetRequestId = null;
      pendingPostResetState = null;
      lastCamera = { zoom: 1, pan_x_px: 0, pan_y_px: 0 };
      lastHoveredEntity = null;
      lastClickSelectedEntity = null;
      firstFrameConfirmed = false;
      const result = runtime.mount(canvas, renderState);
      if (result?.status === "ready" || result?.status === "booting") {
        firstFrameConfirmed = result?.first_frame_presented !== false;
        memoryLease = {sequence:++memoryLeaseSequence};
        mountedMemoryLease = memoryLease;
        attachCanvasListeners(canvas);
        attachLifecycleHooks(canvas);
        clearPostMountWakeTimer();
        syncRuntime({ allowOffscreen: true });
        wakeWebglLoop();
        if (result?.first_frame_presented === false) {
          postMountWakeTimer = setTimeout(() => {
            postMountWakeTimer = null;
            if (mountedCanvas === canvas) wakeWebglLoop();
          }, 24);
        }
        lastAmbientTickMs = performance.now();
        startAnimationLoop();
      } else {
        stopAnimationLoop();
        cleanupCanvasListeners();
        mountedCanvas = null;
        lastRenderState = null;
      }
      return result;
    },
    update(renderState) {
      lastRenderState = renderState;
      const incomingMode = renderState?.navigation?.mode;
      const overridesPendingReset = Boolean(
        !renderState
        || renderState.exploration_mode
        || (incomingMode && incomingMode !== "stop")
        || !hasAutoFitPoints(renderState),
      );
      if (pendingResetRequestId && !overridesPendingReset) {
        pendingPostResetState = renderState;
        const result = runtime.update({
          ...renderState,
          exploration_mode: true,
          navigation: {
            request_id: pendingResetRequestId,
            mode: "overview",
          },
        });
        syncRuntime({ allowOffscreen: true });
        wakeWebglLoop();
        return result;
      }
      pendingResetRequestId = null;
      pendingPostResetState = null;
      const result = runtime.update(renderState);
      syncRuntime({ allowOffscreen: true });
      wakeWebglLoop();
      return result;
    },
    unmount() {
      firstFrameConfirmed = false;
      if (mountedMemoryLease === memoryLease) mountedMemoryLease = null;
      clearPostMountWakeTimer();
      stopAnimationLoop();
      removeLifecycleListeners();
      cleanupCanvasListeners();
      const result = runtime.unmount();
      if (mountedMemoryLease === memoryLease) mountedMemoryLease = null;
      mountedCanvas = null;
      lastRenderState = null;
      pendingResetRequestId = null;
      pendingPostResetState = null;
      return result;
    },
    zoomIn() {
      if (!mountedCanvas) return;
      pendingResetRequestId = null;
      pendingPostResetState = null;
      runtime.wheel(-120);
      syncRuntime({ allowOffscreen: true });
      wakeWebglLoop();
    },
    zoomOut() {
      if (!mountedCanvas) return;
      pendingResetRequestId = null;
      pendingPostResetState = null;
      runtime.wheel(120);
      syncRuntime({ allowOffscreen: true });
      wakeWebglLoop();
    },
    setZoom(targetZoom) {
      if (!mountedCanvas) return;
      pendingResetRequestId = null;
      pendingPostResetState = null;
      const nextZoom = Number(targetZoom);
      if (!Number.isFinite(nextZoom)) return;
      if (typeof runtime.set_zoom === "function") {
        runtime.set_zoom(nextZoom);
      }
      syncRuntime({ allowOffscreen: true });
      wakeWebglLoop();
    },
    panToRatio(ratioX, ratioY) {
      if (!mountedCanvas) return;
      pendingResetRequestId = null;
      pendingPostResetState = null;
      if (typeof runtime.pan_to_ratio === "function") {
        runtime.pan_to_ratio(Number(ratioX) ?? 0.5, Number(ratioY) ?? 0.5);
      }
      syncRuntime({ allowOffscreen: true });
      wakeWebglLoop();
    },
    centerOnSelection(selection) {
      const target = selection?.kind && selection?.id ? selection : lastRenderState?.selection;
      if (!mountedCanvas || !targetExistsInRenderState(lastRenderState, target)) return false;
      pendingResetRequestId = null;
      pendingPostResetState = null;
      if (typeof runtime.focus_selection === "function") {
        runtime.focus_selection(target.kind, target.id, undefined);
      }
      syncRuntime({ allowOffscreen: true });
      wakeWebglLoop();
      return true;
    },
    zoomInspectSelection(selection) {
      return applyZoomInspectSelection(selection);
    },
    fitWorldBounds() {
      if (!mountedCanvas || !lastRenderState) return false;
      pendingResetRequestId = null;
      pendingPostResetState = null;
      if (typeof runtime.fit_world === "function") {
        runtime.fit_world();
      }
      syncRuntime({ allowOffscreen: true });
      wakeWebglLoop();
      return true;
    },
    frameCinematicShot(shotKind = "hero") {
      if (!mountedCanvas || !lastRenderState) return false;
      const crisisTarget = lastRenderState.spatial_crises?.[0]
        ? { kind: "spatial_crisis", id: lastRenderState.spatial_crises[0].id }
        : lastRenderState.site_beacons?.[0]
          ? { kind: "site_beacon", id: lastRenderState.site_beacons[0].id }
          : null;
      const heroTarget = (lastRenderState.selection?.kind && lastRenderState.selection?.id)
        ? lastRenderState.selection
        : lastRenderState.agents?.[0]?.id
          ? { kind: "agent", id: lastRenderState.agents[0].id }
          : lastRenderState.locations?.[0]?.id
            ? { kind: "location", id: lastRenderState.locations[0].id }
            : null;
      const target = shotKind === "crisis" ? (crisisTarget || heroTarget) : heroTarget;
      if (!targetExistsInRenderState(lastRenderState, target)) return false;
      pendingResetRequestId = null;
      pendingPostResetState = null;
      if (typeof runtime.focus_selection === "function") {
        runtime.focus_selection(target.kind, target.id, shotKind === "crisis" ? 1.48 : 1.72);
      }
      onEvent?.({ type: "select_entity", selection: { kind: target.kind, id: target.id } });
      syncRuntime({ allowOffscreen: true });
      wakeWebglLoop();
      return true;
    },
    resetCamera() {
      // Exploration-mode worlds must reset through the query-aware spatial.overview() controller.
      if (!mountedCanvas || !lastRenderState || lastRenderState.exploration_mode) return;
      if (hasAutoFitPoints(lastRenderState)) {
        pendingResetRequestId = `viewer-camera-reset-${++resetSequence}`;
        pendingPostResetState = lastRenderState;
        runtime.update({
          ...lastRenderState,
          exploration_mode: true,
          navigation: {
            request_id: pendingResetRequestId,
            mode: "overview",
          },
        });
        syncRuntime({ allowOffscreen: true });
        wakeWebglLoop();
        return;
      }
      pendingResetRequestId = null;
      pendingPostResetState = null;
      if (Math.abs(lastCamera.pan_x_px) > 0.5 || Math.abs(lastCamera.pan_y_px) > 0.5) {
        runtime.pointer_down(0, 0, -99);
        runtime.pointer_move(-lastCamera.pan_x_px, -lastCamera.pan_y_px, false, -99);
        runtime.pointer_up(-99);
      }
      const currentZoom = Number(lastCamera.zoom) || 1;
      if (Math.abs(currentZoom - 1) > 0.06) {
        if (typeof runtime.set_zoom === "function") {
          runtime.set_zoom(1.0);
        } else {
          const factor = currentZoom > 1 ? 0.89 : 1.12;
          const deltaY = currentZoom > 1 ? 120 : -120;
          const steps = Math.min(24, Math.max(0, Math.round(Math.log(1 / currentZoom) / Math.log(factor))));
          for (let step = 0; step < steps; step += 1) {
            runtime.wheel(deltaY);
          }
        }
      }
      syncRuntime({ allowOffscreen: true });
      wakeWebglLoop();
    },
    hotspotTestHitTargets() {
      if (!pixelWorldTestApiEnabled()) {
        return [];
      }
      return runtime.hotspot_test_hit_targets(HOTSPOT_TEST_READBACK_CONTRACT) || [];
    },
    locationTestHitTargets() {
      if (!pixelWorldTestApiEnabled()) {
        return [];
      }
      return runtime.location_test_hit_targets(LOCATION_TEST_READBACK_CONTRACT) || [];
    },
  };
}

export function derivePixelWorldRenderState(input) {
  if (!activeModule) {
    throw new Error("pixel world bridge module is not initialized");
  }
  if (input?.schema_version !== 1) throw new Error("unsupported pixel world render input version");
  return activeModule.build_pixel_world_render_state_json(JSON.stringify(input));
}

// Observe the already mounted instance. Reading must never initialize a second
// WASM instance, mount a bridge, or change the selected entity/authority.
export function readPixelWorldDisplayMetrics() {
  if (!pixelWorldTestApiEnabled()) return {status:"disabled"};
  if (!activeModule?.display_metrics) return {status:"uninitialized"};
  return JSON.parse(activeModule.display_metrics());
}

export {
  PIXEL_WORLD_OPTIONAL_PAYLOAD_MANIFEST_NAME,
  PIXEL_WORLD_OPTIONAL_PAYLOAD_MISSING_CODE,
  PIXEL_WORLD_OPTIONAL_PAYLOAD_INTEGRITY_CODE,
  PIXEL_WORLD_OPTIONAL_PAYLOAD_FETCH_CODE,
  PIXEL_WORLD_WASM_PAYLOAD_NAME,
  loadPixelWorldWasmInput as loadPixelWorldWasmInputForTest,
  resolvePixelWorldWasmUrl as resolvePixelWorldWasmUrlForTest,
};

// Linear capacity only: not used allocator heap, retained client roots or GPU memory.
export function readPixelWorldLinearMemoryCapacity() {
  if (!pixelWorldTestApiEnabled()) return {status:"disabled"};
  if (!mountedMemoryLease) return {status:"unmounted"};
  if (!activeLinearMemory) return {status:"unavailable",reason:"active_memory_export_missing"};
  return {status:"observed",instanceSequence:mountedMemoryLease.sequence,linearCapacityBytes:activeLinearMemory.buffer.byteLength,semantics:"wasm_linear_capacity_not_used_heap"};
}
