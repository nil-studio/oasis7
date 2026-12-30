import { untrack } from "solid-js";
import * as core from "./legacy_core.js";
import { probePixelWorldWebgl2Surface } from "./pixel_world_runtime_loader.js";
import { installPixelWorldHotspotPointerProbe } from "./pixel_world_hotspot_probe.js";
import { applyPixelWorldRendererRoute } from "./pixel_world_renderer_route.js";
import { pixelWorldTestApiEnabled } from "./pixel_world_visual_fixture.js";
import {
  invalidateBoundPixelWorldWebglCanvas,
  recordBoundPixelWorldWebglSingleton,
  rememberBoundPixelWorldWebglCanvas,
} from "./pixel_world_canvas_surface_slot.js";

const PIXEL_WORLD_RUNTIME_CANVAS_ID = "pixel-world-embedded-runtime-canvas";
const DEFAULT_FIRST_FRAME_TIMEOUT_MS = 4500;
const DEFAULT_SCOPE_RETRY_DELAYS_MS = [250, 750, 1500];

function resolveFirstFrameTimeoutMs(overrideMs) {
  const globalOverride = Number(globalThis.__OASIS7_PIXEL_WORLD_FIRST_FRAME_TIMEOUT_MS__);
  if (Number.isFinite(globalOverride) && globalOverride > 0) {
    return Math.max(25, Math.floor(globalOverride));
  }
  const localOverride = Number(overrideMs);
  if (Number.isFinite(localOverride) && localOverride > 0) {
    return Math.max(25, Math.floor(localOverride));
  }
  return DEFAULT_FIRST_FRAME_TIMEOUT_MS;
}

function resolveScopeRetryDelaysMs() {
  const custom = globalThis.__OASIS7_PIXEL_WORLD_SCOPE_RETRY_DELAYS_MS__;
  if (Array.isArray(custom)) {
    return custom.map((v) => Math.max(10, Math.floor(Number(v) || 10)));
  }
  return DEFAULT_SCOPE_RETRY_DELAYS_MS;
}

function isActiveRuntimeCanvasConnected(canvas) {
  return Boolean(canvas?.isConnected && document.getElementById(PIXEL_WORLD_RUNTIME_CANVAS_ID) === canvas);
}

function isCanvasVisiblyRenderable(canvas) {
  if (!isActiveRuntimeCanvasConnected(canvas)) {
    return false;
  }
  if (typeof document !== "undefined" && (document.hidden === true || document.visibilityState === "hidden")) {
    return false;
  }
  for (let node = canvas; node && node.nodeType === 1; node = node.parentElement) {
    if (node.hidden === true || node.getAttribute?.("hidden") !== null) {
      return false;
    }
    if (node.style?.display === "none" || node.style?.visibility === "hidden") {
      return false;
    }
    if (typeof getComputedStyle === "function") {
      const computed = getComputedStyle(node);
      if (computed?.display === "none" || computed?.visibility === "hidden") {
        return false;
      }
    }
  }
  const hasRealLayoutEngine = (document.body?.getBoundingClientRect?.().width || 0) > 0;
  if (hasRealLayoutEngine && typeof canvas.getBoundingClientRect === "function") {
    const rect = canvas.getBoundingClientRect();
    const dpr = Number(globalThis.devicePixelRatio) > 0 ? Number(globalThis.devicePixelRatio) : 1;
    if (!(Math.floor(rect.width * dpr) >= 1 && Math.floor(rect.height * dpr) >= 1)) {
      return false;
    }
  }
  return true;
}

async function waitForRuntimeCanvasAttachment(canvas) {
  for (let attempt = 0; attempt < 12; attempt += 1) {
    if (isActiveRuntimeCanvasConnected(canvas)) {
      return true;
    }
    await new Promise((resolve) => requestAnimationFrame(() => resolve()));
  }
  return false;
}

function writeRuntimeMeta(meta) {
  untrack(() => {
    core.updatePixelWorldRuntimeMeta(meta);
  });
}

function clearHostOwnedLastError() {
  if (typeof core.state?.lastError === "string" && core.state.lastError.startsWith("pixel_world_host:")) {
    core.state.lastError = null;
  }
}

function canAttemptPassiveScopeRecovery() {
  return Boolean(
    core.state.viewerProtocol?.negotiated === true
    || core.state.viewerProtocol?.capabilities?.includes("world_view"),
  );
}

export function createPixelWorldHostRuntimeController({
  adapter,
  spatial,
  scopeGuard,
  worldViewState,
  renderInput,
  rendererRoute,
  visualFixtureName,
  focusController,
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
  hoverSelection,
  hoveredHotspot,
  onScopeChangedReset,
  firstFrameTimeoutMs,
}) {
  let mountedCanvas = null;
  let mountInFlight = false;
  let removeContextListener = () => {};
  let scopeReadPending = null;
  let scopeRetryTimer = null;
  let scopeRetryScope = null;
  let scopeRetryCount = 0;
  let scopeReadExhausted = false;
  let hostActive = true;
  let rendererAttemptGeneration = 0;
  let rendererUpdatePending = false;
  let rendererUpdateFrame = null;
  let pendingFirstFrame = null;
  let firstFrameTimer = null;
  let disposeFirstFrameVisibilityWatch = () => {};

  const rendererAttemptIsCurrent = (canvas, generation) => (
    generation === rendererAttemptGeneration && mountedCanvas === canvas
  );

  function syncBootingRuntimeMeta() {
    untrack(() => {
      setRendererFatal(null);
      setRendererStatus("booting");
      setRuntimeSource("loading");
      setRendererBackend?.(null);
      writeRuntimeMeta({
        runtimeStatus: "booting",
        runtimeSource: "loading",
        runtimeModuleUrl: adapter().runtimeModuleUrl(),
        camera: cameraState(),
        fatal: null,
      });
    });
  }

  function clearScopeRetryTimer() {
    if (scopeRetryTimer !== null) {
      clearTimeout(scopeRetryTimer);
      scopeRetryTimer = null;
    }
  }

  function clearFirstFrameWatch() {
    if (firstFrameTimer !== null) {
      clearTimeout(firstFrameTimer);
      firstFrameTimer = null;
    }
    disposeFirstFrameVisibilityWatch();
    disposeFirstFrameVisibilityWatch = () => {};
    pendingFirstFrame = null;
  }

  function releaseMountedCanvasBinding() {
    removeContextListener();
    removeContextListener = () => {};
    mountedCanvas = null;
  }

  function bumpGeneration() {
    clearFirstFrameWatch();
    releaseMountedCanvasBinding();
    mountInFlight = false;
    rendererAttemptGeneration += 1;
    return rendererAttemptGeneration;
  }

  function attachContextListener(canvas) {
    removeContextListener();
    const lost = (event) => {
      event.preventDefault();
      invalidateBoundPixelWorldWebglCanvas(canvas);
      adapter().simulateFatal({
        code: "pixel_world_context_lost",
        message: "World graphics context lost. Reload the page to rebuild graphics.",
      });
    };
    let start = null;
    const stopFollow = spatial.pauseFollow;
    const down = (event) => {
      if ((event.pointerType === "mouse" || event.pointerType == null) && typeof event.button === "number" && event.button !== 0) return;
      start = { id: event.pointerId, x: event.clientX, y: event.clientY };
    };
    const move = (event) => {
      if (start && start.id === event.pointerId && Math.hypot(event.clientX - start.x, event.clientY - start.y) > 4) {
        start = null;
        stopFollow();
      }
    };
    const wheel = (event) => { if (Number.isFinite(event.deltaY) && event.deltaY !== 0) stopFollow(); };
    const up = () => { start = null; };
    const events = [["webglcontextlost", lost], ["pointerdown", down], ["pointermove", move], ["pointerup", up], ["pointercancel", up], ["lostpointercapture", up], ["wheel", wheel]];
    for (const [type, listener] of events) canvas.addEventListener(type, listener);
    if (typeof window !== "undefined") window.addEventListener("blur", up);
    removeContextListener = () => {
      for (const [type, listener] of events) canvas.removeEventListener(type, listener);
      if (typeof window !== "undefined") window.removeEventListener("blur", up);
    };
  }

  function resolveActiveBackend(canvas, resultBackend = null) {
    return resultBackend
      || adapter().runtimeBackend?.()
      || canvas?.getAttribute?.("data-renderer-backend")
      || null;
  }

  function applyRendererUpdate() {
    if (rendererStatus() === "unavailable") return;
    if (mountedCanvas && !isActiveRuntimeCanvasConnected(mountedCanvas)) {
      onCanvasDetach(mountedCanvas);
      return;
    }
    const generation = rendererAttemptGeneration;
    const presentedScope = spatial.scope();
    const presentedView = worldViewState().view;
    const input = renderInput();
    const result = adapter().update(input);
    if (generation !== rendererAttemptGeneration) return;
    const nextStatus = result?.status || "ready";
    const isHealthyReady = nextStatus === "ready" && !result?.fatal;
    if (isHealthyReady) {
      clearHostOwnedLastError();
    }
    if (result?.fatal) setRendererFatal(result.fatal);
    if (result?.renderState) setRetainedSurface(null);
    setRustRenderState(result?.renderState || null);
    spatial.present(presentedView, isHealthyReady ? result?.renderState : null, presentedScope);
    setRendererStatus(nextStatus);
    setRuntimeSource(result?.runtimeSource || adapter().runtimeSource());
    setRendererBackend?.(isHealthyReady ? resolveActiveBackend(mountedCanvas, result?.backend) : null);
    writeRuntimeMeta({
      runtimeStatus: nextStatus,
      runtimeSource: result?.runtimeSource || adapter().runtimeSource(),
      runtimeModuleUrl: result?.runtimeModuleUrl || adapter().runtimeModuleUrl(),
      camera: cameraState(),
      fatal: result?.fatal || rendererFatal(),
    });
  }

  function scheduleRendererUpdate() {
    if (rendererUpdateFrame !== null) return;
    const generation = rendererAttemptGeneration;
    rendererUpdateFrame = requestAnimationFrame(() => {
      rendererUpdateFrame = null;
      if (!hostActive || generation !== rendererAttemptGeneration || scopeGuard.check().blocked) return;
      setWorldRevision((revision) => revision + 1);
      if (rendererStatus() === "ready") applyRendererUpdate();
      else if (pendingFirstFrame !== null) {
        const latestInput = renderInput();
        const latestResult = adapter().update(latestInput);
        if (latestResult?.fatal) {
          clearFirstFrameWatch();
          adapter().simulateFatal(latestResult.fatal);
          return;
        }
        pendingFirstFrame = {
          ...pendingFirstFrame,
          input: latestInput,
          result: { ...pendingFirstFrame.result, ...latestResult, status: "booting", awaitingFirstFrame: true },
          presentedView: worldViewState().view,
          presentedScope: spatial.scope(),
        };
      } else rendererUpdatePending = true;
    });
  }

  function finalizeReadyPresentation({
    canvas,
    input,
    result,
    presentedView,
    presentedScope,
    backend,
  }) {
    const nextStatus = result?.status || "ready";
    const isHealthyReady = nextStatus === "ready" && !result?.fatal;
    const resolvedBackend = resolveActiveBackend(canvas, backend);
    if (isHealthyReady) {
      clearHostOwnedLastError();
      if (resolvedBackend === "webgl2") {
        rememberBoundPixelWorldWebglCanvas(canvas, resolvedBackend);
      }
    }
    if (result?.fatal) setRendererFatal(result.fatal);
    if (result?.renderState) setRetainedSurface(null);
    setRustRenderState(result?.renderState || null);
    spatial.present(presentedView, isHealthyReady ? result?.renderState : null, presentedScope);
    setRendererStatus(nextStatus);
    const nextSource = result?.runtimeSource || adapter().runtimeSource();
    const nextUrl = result?.runtimeModuleUrl || adapter().runtimeModuleUrl();
    setRuntimeSource(nextSource);
    setRendererBackend?.(isHealthyReady ? resolvedBackend : null);
    writeRuntimeMeta({
      runtimeStatus: nextStatus,
      runtimeSource: nextSource,
      runtimeModuleUrl: nextUrl,
      camera: cameraState(),
      fatal: result?.fatal || null,
    });
    if (isHealthyReady && rendererUpdatePending) {
      rendererUpdatePending = false;
      applyRendererUpdate();
    }
  }

  function onFirstFramePresented(event) {
    const pending = pendingFirstFrame;
    if (!pending || !hostActive || scopeGuard.check().blocked) return;
    if (!rendererAttemptIsCurrent(pending.canvas, pending.generation)) return;
    if (pending.mountEpoch != null && event?.mount_epoch != null && event.mount_epoch < pending.mountEpoch) {
      return;
    }
    if (!isActiveRuntimeCanvasConnected(pending.canvas)) {
      onCanvasDetach(pending.canvas);
      return;
    }
    if (!(pending.canvas.width > 0) || !(pending.canvas.height > 0)) {
      if (firstFrameTimer !== null) {
        clearTimeout(firstFrameTimer);
        firstFrameTimer = null;
      }
      pending.pausedWhileHidden = true;
      return;
    }
    clearFirstFrameWatch();
    const readyResult = {
      ...pending.result,
      status: "ready",
      awaitingFirstFrame: false,
      backend: event?.backend || pending.result?.backend || null,
    };
    adapter().confirmFirstFrame?.(pending.input, readyResult);
    finalizeReadyPresentation({
      canvas: pending.canvas,
      input: pending.input,
      result: readyResult,
      presentedView: pending.presentedView,
      presentedScope: pending.presentedScope,
      backend: readyResult.backend,
    });
  }

  function installFirstFrameWatchdog(canvas, generation, timeoutMs) {
    const syncWatchdog = () => {
      if (!hostActive || pendingFirstFrame?.generation !== generation || !rendererAttemptIsCurrent(canvas, generation)) {
        return;
      }
      if (!isCanvasVisiblyRenderable(canvas) || !(canvas.width > 0) || !(canvas.height > 0)) {
        if (firstFrameTimer !== null) {
          clearTimeout(firstFrameTimer);
          firstFrameTimer = null;
        }
        pendingFirstFrame.pausedWhileHidden = true;
        return;
      }
      if (pendingFirstFrame.pausedWhileHidden) {
        pendingFirstFrame.pausedWhileHidden = false;
        scheduleRendererUpdate();
        if (typeof Event === "function") {
          globalThis.dispatchEvent?.(new Event("resize"));
        }
      }
      if (firstFrameTimer === null) {
        firstFrameTimer = setTimeout(() => {
          firstFrameTimer = null;
          if (!hostActive || pendingFirstFrame?.generation !== generation || !rendererAttemptIsCurrent(canvas, generation)) {
            return;
          }
          if (!isCanvasVisiblyRenderable(canvas) || !(canvas.width > 0) || !(canvas.height > 0)) {
            pendingFirstFrame.pausedWhileHidden = true;
            return;
          }
          const timedOutBackend = resolveActiveBackend(canvas, pendingFirstFrame?.result?.backend);
          if (timedOutBackend === "webgl2") {
            invalidateBoundPixelWorldWebglCanvas(canvas);
          }
          clearFirstFrameWatch();
          adapter().simulateFatal({
            code: "pixel_world_first_frame_timeout",
            message: `pixel world canvas did not present its first frame within ${timeoutMs}ms`,
          });
        }, timeoutMs);
      }
    };

    const cleanupCallbacks = [];
    if (typeof document !== "undefined") {
      document.addEventListener("visibilitychange", syncWatchdog);
      cleanupCallbacks.push(() => document.removeEventListener("visibilitychange", syncWatchdog));
    }
    if (typeof ResizeObserver !== "undefined") {
      const ro = new ResizeObserver(syncWatchdog);
      ro.observe(canvas);
      cleanupCallbacks.push(() => ro.disconnect());
    }
    if (typeof MutationObserver !== "undefined") {
      const mo = new MutationObserver(syncWatchdog);
      for (let node = canvas; node && node.nodeType === 1; node = node.parentElement) {
        mo.observe(node, { attributes: true, attributeFilter: ["hidden", "style", "class"] });
      }
      cleanupCallbacks.push(() => mo.disconnect());
    }
    disposeFirstFrameVisibilityWatch = () => {
      for (const fn of cleanupCallbacks.splice(0)) fn();
    };
    syncWatchdog();
  }

  async function setReadyMode(canvas = mountedCanvas, generation = rendererAttemptGeneration) {
    if (untrack(() => scopeGuard.check()).blocked || !rendererAttemptIsCurrent(canvas, generation)) return;
    clearFirstFrameWatch();
    if (!canvas) {
      adapter().simulateFatal({
        code: "pixel_world_renderer_mount_missing_canvas",
        message: "pixel world canvas is not mounted yet",
      });
      return;
    }
    syncBootingRuntimeMeta();
    mountInFlight = true;
    try {
      const attached = await waitForRuntimeCanvasAttachment(canvas);
      if (!rendererAttemptIsCurrent(canvas, generation)) return;
      if (!attached) {
        adapter().simulateFatal({
          code: "pixel_world_renderer_canvas_detached",
          message: "pixel world runtime canvas never became queryable in document",
        });
        return;
      }
      const surfaceFatal = probePixelWorldWebgl2Surface(canvas);
      if (surfaceFatal) { adapter().simulateFatal(surfaceFatal); return; }
      let activeScope = spatial.scope();
      let activeView = worldViewState().view;
      let activeInput = renderInput();
      let activeResult = await adapter().mount(canvas, activeInput);
      if (!rendererAttemptIsCurrent(canvas, generation)) return;
      if (!isActiveRuntimeCanvasConnected(canvas)) {
        onCanvasDetach(canvas);
        return;
      }
      const mountedBackend = resolveActiveBackend(canvas, activeResult?.backend);
      if (!activeResult?.fatal && mountedBackend === "webgl2") {
        recordBoundPixelWorldWebglSingleton(canvas, mountedBackend);
      }
      if (!activeResult?.fatal) {
        const latestScope = spatial.scope();
        const latestView = worldViewState().view;
        const latestInput = renderInput();
        if (rendererUpdatePending || latestInput !== activeInput || latestView !== activeView || latestScope !== activeScope) {
          rendererUpdatePending = false;
          const latestResult = adapter().update(latestInput);
          if (latestResult?.fatal) {
            clearFirstFrameWatch();
            adapter().simulateFatal(latestResult.fatal);
            return;
          }
          activeScope = latestScope;
          activeView = latestView;
          activeInput = latestInput;
          activeResult = activeResult?.awaitingFirstFrame
            ? { ...activeResult, ...latestResult, status: "booting", awaitingFirstFrame: true }
            : { ...activeResult, ...latestResult };
        }
      }
      if (activeResult?.awaitingFirstFrame && !activeResult?.fatal) {
        pendingFirstFrame = {
          generation,
          canvas,
          mountEpoch: activeResult.mountEpoch,
          input: activeInput,
          result: activeResult,
          presentedView: activeView,
          presentedScope: activeScope,
          pausedWhileHidden: false,
        };
        const nextSource = activeResult?.runtimeSource || adapter().runtimeSource();
        const nextUrl = activeResult?.runtimeModuleUrl || adapter().runtimeModuleUrl();
        setRustRenderState(null);
        setRendererStatus("booting");
        setRuntimeSource(nextSource);
        setRendererBackend?.(mountedBackend);
        writeRuntimeMeta({
          runtimeStatus: "booting",
          runtimeSource: nextSource,
          runtimeModuleUrl: nextUrl,
          camera: cameraState(),
          fatal: null,
        });
        const timeoutMs = resolveFirstFrameTimeoutMs(firstFrameTimeoutMs);
        installFirstFrameWatchdog(canvas, generation, timeoutMs);
        return;
      }
      finalizeReadyPresentation({
        canvas,
        input: activeInput,
        result: activeResult,
        presentedView: activeView,
        presentedScope: activeScope,
        backend: mountedBackend,
      });
    } finally {
      if (generation === rendererAttemptGeneration) mountInFlight = false;
    }
  }

  function attemptScopeSnapshotRecovery(scope, { manual = false } = {}) {
    if (!hostActive || !scope.blocked || (!manual && scopeReadExhausted)) return;
    if (!manual && !canAttemptPassiveScopeRecovery()) return;
    if (scopeReadPending === scope.scope || scopeRetryTimer !== null) return;
    if (scopeRetryScope !== scope.scope) {
      scopeRetryScope = scope.scope;
      scopeRetryCount = 0;
      scopeReadExhausted = false;
    }
    const expected = scope.scope;
    const expectedGeneration = scope.generation;
    scopeReadPending = expected;
    void core.requestScopeSnapshot().then((snapshot) => {
      if (scopeReadPending === expected) {
        scopeReadPending = null;
      }
      if (!hostActive || !scopeGuard.authorize(expected, expectedGeneration)) return;
      clearScopeRetryTimer();
      scopeRetryCount = 0;
      scopeReadExhausted = false;
      core.acceptScopeSnapshot(snapshot);
      requestReadyMode();
    }).catch((error) => {
      if (scopeReadPending === expected) {
        scopeReadPending = null;
      }
      if (!hostActive) return;
      const latest = scopeGuard.check();
      if (!latest.blocked || latest.scope !== expected || latest.generation !== expectedGeneration) {
        return;
      }
      const connStatus = core.state.connectionStatus;
      if (!manual && connStatus === "connecting") {
        return;
      }
      const delays = resolveScopeRetryDelaysMs();
      if (!manual && (!connStatus || connStatus === "connected") && scopeRetryCount < delays.length) {
        const delayMs = delays[scopeRetryCount];
        scopeRetryCount += 1;
        scopeRetryTimer = setTimeout(() => {
          scopeRetryTimer = null;
          if (!hostActive) return;
          attemptScopeSnapshotRecovery(scopeGuard.check());
        }, delayMs);
        return;
      }
      scopeReadExhausted = true;
      adapter().simulateFatal({
        code: "pixel_world_scope_snapshot_failed",
        message: error instanceof Error ? error.message : String(error || "Authorized scope snapshot recovery failed."),
      });
    });
  }

  const rendererNeedsReload = () => rendererFatal()?.code === "pixel_world_context_lost";

  function requestReadyMode() {
    if (rendererNeedsReload()) { window.location.reload(); return; }
    const blockedScope = scopeGuard.check();
    if (blockedScope.blocked) {
      clearScopeRetryTimer();
      scopeReadPending = null;
      scopeRetryCount = 0;
      scopeReadExhausted = false;
      if (rendererFatal()?.code === "pixel_world_scope_snapshot_failed") {
        const syncingFatal = {
          code: "pixel_world_scope_changed",
          message: "Display authorization changed. Waiting for a new authorized snapshot.",
        };
        setRendererFatal(syncingFatal);
        writeRuntimeMeta({
          runtimeStatus: "unavailable",
          runtimeSource: runtimeSource(),
          runtimeModuleUrl: adapter().runtimeModuleUrl(),
          camera: cameraState(),
          fatal: syncingFatal,
        });
      }
      attemptScopeSnapshotRecovery(blockedScope, { manual: true });
      core.requestRender();
      return;
    }
    clearFirstFrameWatch();
    const domCanvas = typeof document !== "undefined" ? document.getElementById(PIXEL_WORLD_RUNTIME_CANVAS_ID) : null;
    const canvas = isActiveRuntimeCanvasConnected(mountedCanvas)
      ? mountedCanvas
      : (isActiveRuntimeCanvasConnected(domCanvas) ? domCanvas : null);
    mountedCanvas = canvas;
    if (canvas) attachContextListener(canvas);
    if (rendererUpdateFrame !== null) cancelAnimationFrame(rendererUpdateFrame);
    rendererUpdateFrame = null;
    mountInFlight = false;
    const generation = ++rendererAttemptGeneration;
    syncBootingRuntimeMeta();
    if (canvas) void setReadyMode(canvas, generation);
  }

  function onCanvasMount(canvas) {
    untrack(() => {
      if (mountedCanvas === canvas && (mountInFlight || rendererStatus() === "ready" || pendingFirstFrame !== null)) {
        return;
      }
      clearFirstFrameWatch();
      const replacingReadyCanvas = mountedCanvas !== null && mountedCanvas !== canvas && rendererStatus() === "ready";
      mountedCanvas = canvas;
      attachContextListener(canvas);
      if (rendererUpdateFrame !== null) cancelAnimationFrame(rendererUpdateFrame);
      rendererUpdateFrame = null;
      mountInFlight = false;
      const generation = ++rendererAttemptGeneration;
      if (replacingReadyCanvas || rendererStatus() !== "ready") {
        if (replacingReadyCanvas) {
          syncBootingRuntimeMeta();
          setRustRenderState(null);
          spatial.present(null, null);
        }
        void setReadyMode(canvas, generation);
      }
    });
  }

  function onCanvasCleanup(canvas) {
    if (canvas && mountedCanvas === canvas) {
      clearFirstFrameWatch();
      releaseMountedCanvasBinding();
    }
  }

  function onCanvasDetach(canvas) {
    if (!hostActive || canvas !== mountedCanvas) return;
    if (untrack(rendererStatus) === "unavailable") return;
    clearFirstFrameWatch();
    releaseMountedCanvasBinding();
    adapter().simulateFatal({
      code: "pixel_world_renderer_canvas_detached",
      message: "pixel world runtime canvas detached from stage",
    });
  }

  function mountRuntimeLifecycle(registerCleanup) {
    applyPixelWorldRendererRoute(rendererRoute, writeRuntimeMeta);
    const handleKeyDown = (event) => focusController.handleKeyDown(event);
    window.addEventListener("keydown", handleKeyDown);
    registerCleanup(() => window.removeEventListener("keydown", handleKeyDown));
    const unsubscribeRenderHook = core.subscribeRenderHook?.((invalidation) => {
      const scope = scopeGuard.check();
      if (scope.scope !== spatial.scope()) {
        if (scope.changed) { clearFirstFrameWatch(); setRendererFatal({ code: "pixel_world_scope_changed", message: "Display authorization changed. Waiting for a new authorized snapshot." }); setRendererStatus("unavailable"); setRendererBackend?.(null); setRustRenderState(null); spatial.present(null, null); }
        spatial.resetScope();
      }
      if (scope.changed) {
        clearFirstFrameWatch();
        clearScopeRetryTimer();
        scopeReadPending = null;
        scopeRetryScope = scope.scope;
        scopeRetryCount = 0;
        scopeReadExhausted = false;
        core.state.selectedKind = null; core.state.selectedId = null; core.state.selectedObject = null;
        adapter().simulateFatal({ code: "pixel_world_scope_changed", message: "Display authorization changed. Waiting for a new authorized snapshot." });
        setRetainedSurface(null); setCameraState(null); onScopeChangedReset?.();
      }
      setCoreRevision((revision) => revision + 1);
      if (scope.blocked) {
        attemptScopeSnapshotRecovery(scope);
        return;
      }
      spatial.refresh(core.state.snapshot);
      if (invalidation?.pixelWorldChanged === false) return;
      scheduleRendererUpdate();
    });
    if (typeof unsubscribeRenderHook === "function") registerCleanup(unsubscribeRenderHook);
    if (pixelWorldTestApiEnabled()) {
      registerCleanup(installPixelWorldHotspotPointerProbe({
        fixtureName: visualFixtureName,
        getCanvas: () => mountedCanvas,
        getRendererStatus: rendererStatus,
        getHotspotHitTargets: () => adapter().hotspotTestHitTargets(),
        getLocationHitTargets: () => adapter().locationTestHitTargets(),
        getHoverSelection: hoverSelection,
        getHoveredHotspot: hoveredHotspot,
      }));
    }
  }

  function dispose() {
    hostActive = false;
    mountInFlight = false;
    clearFirstFrameWatch();
    clearScopeRetryTimer();
    scopeReadPending = null;
    if (rendererUpdateFrame !== null) cancelAnimationFrame(rendererUpdateFrame);
    rendererUpdateFrame = null;
    rendererAttemptGeneration += 1;
    releaseMountedCanvasBinding();
    setRendererBackend?.(null);
    adapter().unmount();
    writeRuntimeMeta({ runtimeStatus: "detached", runtimeSource: "detached", runtimeModuleUrl: null, camera: null, fatal: null });
  }

  function scheduleIfMountedReady() {
    if (mountedCanvas && (rendererStatus() === "ready" || pendingFirstFrame !== null || mountInFlight)) {
      scheduleRendererUpdate();
    }
  }

  return {
    bumpGeneration,
    rendererNeedsReload,
    requestReadyMode,
    onCanvasMount,
    onCanvasCleanup,
    onCanvasDetach,
    onFirstFramePresented,
    isFirstFramePausedWhileHidden: () => Boolean(pendingFirstFrame?.pausedWhileHidden),
    mountRuntimeLifecycle,
    dispose,
    scheduleIfMountedReady,
  };
}
