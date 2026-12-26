import { untrack } from "solid-js";
import * as core from "./legacy_core.js";
import { probePixelWorldWebgl2Surface } from "./pixel_world_runtime_loader.js";
import { installPixelWorldHotspotPointerProbe } from "./pixel_world_hotspot_probe.js";
import { applyPixelWorldRendererRoute } from "./pixel_world_renderer_route.js";
import { pixelWorldTestApiEnabled } from "./pixel_world_visual_fixture.js";
import {
  invalidateBoundPixelWorldWebglCanvas,
  rememberBoundPixelWorldWebglCanvas,
} from "./pixel_world_canvas_surface_slot.js";

const PIXEL_WORLD_RUNTIME_CANVAS_ID = "pixel-world-embedded-runtime-canvas";
const DEFAULT_FIRST_FRAME_TIMEOUT_MS = 4500;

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

function isActiveRuntimeCanvasConnected(canvas) {
  return Boolean(canvas?.isConnected && document.getElementById(PIXEL_WORLD_RUNTIME_CANVAS_ID) === canvas);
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
  cameraState,
  setCameraState,
  setRetainedSurface,
  setRustRenderState,
  setWorldRevision,
  setCoreRevision,
  hoverSelection,
  hoveredHotspot,
  firstFrameTimeoutMs,
}) {
  let mountedCanvas = null;
  let removeContextListener = () => {};
  let scopeReadPending = null;
  let hostActive = true;
  let rendererAttemptGeneration = 0;
  let rendererUpdatePending = false;
  let rendererUpdateFrame = null;
  let pendingFirstFrame = null;
  let firstFrameTimer = null;

  const rendererAttemptIsCurrent = (canvas, generation) => (
    generation === rendererAttemptGeneration && mountedCanvas === canvas
  );

  function clearFirstFrameWatch() {
    if (firstFrameTimer !== null) {
      clearTimeout(firstFrameTimer);
      firstFrameTimer = null;
    }
    pendingFirstFrame = null;
  }

  function bumpGeneration() {
    clearFirstFrameWatch();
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
    const down = (event) => { start = { id: event.pointerId, x: event.clientX, y: event.clientY }; };
    const move = (event) => {
      if (start && start.id === event.pointerId && Math.hypot(event.clientX - start.x, event.clientY - start.y) > 4) {
        start = null;
        stopFollow();
      }
    };
    const up = () => { start = null; };
    const events = [["webglcontextlost", lost], ["pointerdown", down], ["pointermove", move], ["pointerup", up], ["pointercancel", up], ["wheel", stopFollow]];
    for (const [type, listener] of events) canvas.addEventListener(type, listener);
    removeContextListener = () => {
      for (const [type, listener] of events) canvas.removeEventListener(type, listener);
    };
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
    if (result?.fatal) setRendererFatal(result.fatal);
    if (result?.renderState) setRetainedSurface(null);
    setRustRenderState(result?.renderState || null);
    spatial.present(presentedView, result?.status === "ready" && !result?.fatal ? result?.renderState : null, presentedScope);
    setRendererStatus(result?.status || "ready");
    setRuntimeSource(result?.runtimeSource || adapter().runtimeSource());
    core.updatePixelWorldRuntimeMeta({
      runtimeStatus: result?.status || "ready",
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
          setRendererFatal(latestResult.fatal);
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
    if (result?.status === "ready" && !result?.fatal && (backend === "webgl2" || canvas?.getAttribute?.("data-renderer-backend") === "webgl2")) {
      rememberBoundPixelWorldWebglCanvas(canvas, backend);
    }
    if (result?.fatal) setRendererFatal(result.fatal);
    if (result?.renderState) setRetainedSurface(null);
    setRustRenderState(result?.renderState || null);
    spatial.present(presentedView, result?.status === "ready" && !result?.fatal ? result?.renderState : null, presentedScope);
    setRendererStatus(result?.status || "ready");
    const nextSource = result?.runtimeSource || adapter().runtimeSource();
    const nextUrl = result?.runtimeModuleUrl || adapter().runtimeModuleUrl();
    setRuntimeSource(nextSource);
    core.updatePixelWorldRuntimeMeta({
      runtimeStatus: result?.status || "ready",
      runtimeSource: nextSource,
      runtimeModuleUrl: nextUrl,
      camera: cameraState(),
      fatal: result?.fatal || null,
    });
    if (result?.status === "ready" && !result?.fatal && rendererUpdatePending) {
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
    if (!isActiveRuntimeCanvasConnected(pending.canvas) || !(pending.canvas.width > 0) || !(pending.canvas.height > 0)) {
      onCanvasDetach(pending.canvas);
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

  async function setReadyMode(canvas = mountedCanvas, generation = rendererAttemptGeneration) {
    if (scopeGuard.check().blocked || !rendererAttemptIsCurrent(canvas, generation)) return;
    clearFirstFrameWatch();
    if (!canvas) {
      const fatal = { code: "pixel_world_renderer_mount_missing_canvas", message: "pixel world canvas is not mounted yet" };
      setRendererFatal(fatal); setRendererStatus("unavailable"); setRuntimeSource("detached");
      setRustRenderState(null); spatial.present(null, null);
      core.updatePixelWorldRuntimeMeta({ runtimeStatus: "unavailable", runtimeSource: "detached", runtimeModuleUrl: null, camera: null, fatal });
      return;
    }
    setRendererFatal(null); setRendererStatus("booting"); setRuntimeSource("loading");
    const attached = await waitForRuntimeCanvasAttachment(canvas);
    if (!rendererAttemptIsCurrent(canvas, generation)) return;
    if (!attached) {
      const fatal = { code: "pixel_world_renderer_canvas_detached", message: "pixel world runtime canvas never became queryable in document" };
      setRendererFatal(fatal); setRendererStatus("unavailable"); setRuntimeSource("detached");
      setRustRenderState(null); spatial.present(null, null);
      core.updatePixelWorldRuntimeMeta({ runtimeStatus: "unavailable", runtimeSource: "detached", runtimeModuleUrl: null, camera: cameraState(), fatal });
      return;
    }
    const surfaceFatal = probePixelWorldWebgl2Surface(canvas);
    if (surfaceFatal) { adapter().simulateFatal(surfaceFatal); return; }
    const presentedScope = spatial.scope();
    const presentedView = worldViewState().view;
    const input = renderInput();
    const result = await adapter().mount(canvas, input);
    if (!rendererAttemptIsCurrent(canvas, generation)) return;
    if (!isActiveRuntimeCanvasConnected(canvas)) {
      onCanvasDetach(canvas);
      return;
    }
    if (!result?.fatal && (result?.backend === "webgl2" || canvas?.getAttribute?.("data-renderer-backend") === "webgl2")) {
      rememberBoundPixelWorldWebglCanvas(canvas, result?.backend || null);
    }
    if (result?.awaitingFirstFrame && !result?.fatal) {
      const nextSource = result?.runtimeSource || adapter().runtimeSource();
      const nextUrl = result?.runtimeModuleUrl || adapter().runtimeModuleUrl();
      setRustRenderState(null);
      setRendererStatus("booting");
      setRuntimeSource(nextSource);
      core.updatePixelWorldRuntimeMeta({
        runtimeStatus: "booting",
        runtimeSource: nextSource,
        runtimeModuleUrl: nextUrl,
        camera: cameraState(),
        fatal: null,
      });
      pendingFirstFrame = {
        generation,
        canvas,
        mountEpoch: result.mountEpoch,
        input,
        result,
        presentedView,
        presentedScope,
      };
      if (rendererUpdatePending) {
        rendererUpdatePending = false;
        const latestInput = renderInput();
        const latestResult = adapter().update(latestInput);
        if (latestResult?.fatal) {
          clearFirstFrameWatch();
          setRendererFatal(latestResult.fatal);
          return;
        }
        pendingFirstFrame = {
          ...pendingFirstFrame,
          input: latestInput,
          result: { ...pendingFirstFrame.result, ...latestResult, status: "booting", awaitingFirstFrame: true },
          presentedView: worldViewState().view,
          presentedScope: spatial.scope(),
        };
      }
      const timeoutMs = resolveFirstFrameTimeoutMs(firstFrameTimeoutMs);
      firstFrameTimer = setTimeout(() => {
        firstFrameTimer = null;
        if (!hostActive || pendingFirstFrame?.generation !== generation || !rendererAttemptIsCurrent(canvas, generation)) {
          return;
        }
        pendingFirstFrame = null;
        adapter().simulateFatal({
          code: "pixel_world_first_frame_timeout",
          message: `pixel world canvas did not present its first frame within ${timeoutMs}ms`,
        });
      }, timeoutMs);
      return;
    }
    finalizeReadyPresentation({
      canvas,
      input,
      result,
      presentedView,
      presentedScope,
      backend: result?.backend || null,
    });
  }

  const rendererNeedsReload = () => rendererFatal()?.code === "pixel_world_context_lost";

  function requestReadyMode() {
    if (rendererNeedsReload()) { window.location.reload(); return; }
    if (scopeGuard.check().blocked) { scopeReadPending = null; core.requestRender(); return; }
    clearFirstFrameWatch();
    const canvas = isActiveRuntimeCanvasConnected(mountedCanvas) ? mountedCanvas : null;
    mountedCanvas = canvas;
    if (rendererUpdateFrame !== null) cancelAnimationFrame(rendererUpdateFrame);
    rendererUpdateFrame = null;
    const generation = ++rendererAttemptGeneration;
    setRendererFatal(null); setRendererStatus("booting"); setRuntimeSource("loading");
    if (canvas) void setReadyMode(canvas, generation);
  }

  function onCanvasMount(canvas) {
    if (mountedCanvas === canvas) return;
    clearFirstFrameWatch();
    const replacingReadyCanvas = mountedCanvas !== null && untrack(rendererStatus) === "ready";
    mountedCanvas = canvas;
    attachContextListener(canvas);
    if (rendererUpdateFrame !== null) cancelAnimationFrame(rendererUpdateFrame);
    rendererUpdateFrame = null;
    const generation = ++rendererAttemptGeneration;
    if (replacingReadyCanvas || untrack(rendererStatus) !== "ready") {
      if (replacingReadyCanvas) {
        setRendererStatus("booting");
        setRustRenderState(null);
        spatial.present(null, null);
      }
      void setReadyMode(canvas, generation);
    }
  }

  function onCanvasDetach(canvas) {
    if (!hostActive || canvas !== mountedCanvas) return;
    const status = untrack(rendererStatus);
    if (status === "unavailable" || status === "fallback") return;
    clearFirstFrameWatch();
    mountedCanvas = null;
    removeContextListener();
    adapter().simulateFatal({
      code: "pixel_world_renderer_canvas_detached",
      message: "pixel world runtime canvas detached from stage",
    });
  }

  function mountRuntimeLifecycle(registerCleanup) {
    applyPixelWorldRendererRoute(rendererRoute, core.updatePixelWorldRuntimeMeta);
    const handleKeyDown = (event) => focusController.handleKeyDown(event);
    window.addEventListener("keydown", handleKeyDown);
    registerCleanup(() => window.removeEventListener("keydown", handleKeyDown));
    const unsubscribeRenderHook = core.subscribeRenderHook?.((invalidation) => {
      const scope = scopeGuard.check();
      if (scope.scope !== spatial.scope()) {
        if (scope.changed) { clearFirstFrameWatch(); setRendererStatus("unavailable"); setRustRenderState(null); spatial.present(null, null); }
        spatial.resetScope();
      }
      if (scope.changed) {
        clearFirstFrameWatch();
        core.state.selectedKind = null; core.state.selectedId = null; core.state.selectedObject = null;
        adapter().simulateFatal({ code: "pixel_world_scope_changed", message: "Display authorization changed. Waiting for a new authorized snapshot." });
        setRetainedSurface(null); setCameraState(null);
      }
      setCoreRevision((revision) => revision + 1);
      if (scope.blocked) {
        if (core.state.viewerProtocol?.capabilities?.includes("world_view") && scopeReadPending !== scope.scope) {
          scopeReadPending = scope.scope;
          const expected = scope.scope;
          void core.requestScopeSnapshot().then((snapshot) => {
            if (!hostActive || !scopeGuard.authorize(expected, scope.generation)) return;
            scopeReadPending = null;
            core.acceptScopeSnapshot(snapshot);
            requestReadyMode();
          }).catch(() => {});
        }
        return;
      }
      spatial.refresh(core.state.snapshot);
      if (invalidation?.pixelWorldChanged === false) return;
      scheduleRendererUpdate();
    });
    registerCleanup(unsubscribeRenderHook);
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
    clearFirstFrameWatch();
    if (rendererUpdateFrame !== null) cancelAnimationFrame(rendererUpdateFrame);
    rendererUpdateFrame = null;
    rendererAttemptGeneration += 1;
    removeContextListener();
    adapter().unmount();
    core.updatePixelWorldRuntimeMeta({ runtimeStatus: "detached", runtimeSource: "detached", runtimeModuleUrl: null, camera: null, fatal: null });
  }

  function scheduleIfMountedReady() {
    if (mountedCanvas && (rendererStatus() === "ready" || pendingFirstFrame !== null)) {
      scheduleRendererUpdate();
    }
  }

  return {
    bumpGeneration,
    rendererNeedsReload,
    requestReadyMode,
    onCanvasMount,
    onCanvasDetach,
    onFirstFramePresented,
    mountRuntimeLifecycle,
    dispose,
    scheduleIfMountedReady,
  };
}
