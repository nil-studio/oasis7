import { createPixelWorldRuntimeBridge } from "./pixel_world_runtime_loader.js";
function snapshotTick(snapshot) {
  if (!snapshot || typeof snapshot !== "object") {
    return null;
  }
  const tick = Number(snapshot.time);
  return Number.isFinite(tick) ? Math.max(0, Math.floor(tick)) : null;
}
function normalizeBridgeStatus(rawStatus, fatal = null) {
  if (fatal || rawStatus === "fallback" || rawStatus === "unavailable") {
    return "unavailable";
  }
  if (rawStatus === "booting" || rawStatus === "detached") {
    return rawStatus;
  }
  return "ready";
}
export function createPixelWorldHostAdapter({
  onSelectEntity,
  onHoverEntity,
  onFatal,
  onResourceStage,
  onNavigationResult,
  onFirstFramePresented,
}) {
  let bridge = null;
  let mountedCanvasEl = null;
  let generation = 0;
  const detached = () => ({ status: "detached", renderState: null, selection: null, fatal: null });
  let runtimeSource = "detached";
  let runtimeModuleUrl = null;
  let activeBackend = null;
  let awaitingFirstFrameConfirm = false;
  let deriveRenderState = null;
  let lastSignature = null, lastReady = null;
  function displaySignature(input) {
    if (input?.schema_version !== 1 || input.fatal) return null;
    // Social-edge expiry depends on logical time; other geometry does not.
    const timeSensitive = Object.keys(input.snapshot?.model?.social_edges || {}).length > 0;
    return JSON.stringify({...input, display_budget:undefined, snapshot:{...input.snapshot,
      time:timeSensitive ? input.snapshot?.time : undefined}});
  }
  function remember(input, result) {
    const signature = displaySignature(input);
    if (signature !== null && result.status === "ready" && !result.fatal && result.renderState) {
      lastSignature = signature; lastReady = result;
    } else { lastSignature = null; lastReady = null; }
    return result;
  }
  function withWorldTickReadout(renderState, renderInput) {
    if (!renderState || !renderInput) {
      return renderState;
    }
    const worldTick = snapshotTick(renderInput.snapshot);
    if (worldTick === null && !renderInput.display_budget) {
      return renderState;
    }
    const hadClipping = renderInput.display_budget?.omitted_markers > 0 || renderState.display_budget?.omitted_markers > 0;
    return {
      ...renderState,
      ...(renderInput.display_budget ? {display_budget:{...renderState.display_budget,...renderInput.display_budget}} : {}),
      ...(worldTick !== null ? {world_tick:worldTick} : {}),
      commercial_surface: renderState.commercial_surface
        ? {
          ...renderState.commercial_surface,
          world_read: {
            ...(renderState.commercial_surface.world_read || {}),
            ...(worldTick !== null ? {tick:worldTick} : {}),
            ...(hadClipping && Number.isSafeInteger(renderInput.display_budget?.source_counts?.agents) ? {agents:renderInput.display_budget.source_counts.agents} : {}),
          },
        }
        : renderState.commercial_surface,
    };
  }
  function deriveRenderStateOrUnavailable(renderInput) {
    if (renderInput?.fatal) return { renderState: null, fatal: renderInput.fatal };
    if (!deriveRenderState || !renderInput) {
      return {
        renderState: null,
        fatal: {
          code: "pixel_world_render_state_unavailable",
          message: "pixel world Rust render-state derivation is unavailable",
        },
      };
    }
    try {
      const nextRenderState = deriveRenderState(renderInput);
      if (nextRenderState?.fatal) {
        onFatal?.(nextRenderState.fatal);
        return {
          renderState: null,
          fatal: nextRenderState.fatal,
        };
      }
      return {
        renderState: withWorldTickReadout(nextRenderState, renderInput) || null,
        fatal: null,
      };
    } catch (error) {
      const fatal = {
        code: "pixel_world_rust_render_state_failed",
        message: error instanceof Error ? error.message : String(error || "Rust render state derivation failed"),
      };
      onFatal?.(fatal);
      return {
        renderState: null,
        fatal,
      };
    }
  }
  return {
    async mount(canvas, renderInput) {
      const attempt = ++generation;
      lastSignature = null; lastReady = null; activeBackend = null; awaitingFirstFrameConfirm = false;
      mountedCanvasEl = canvas || null;
      bridge?.unmount();
      bridge = null;
      deriveRenderState = null;
      const isCurrent = () => attempt === generation;
      const runtime = await createPixelWorldRuntimeBridge({
        onEvent(event) {
          if (!isCurrent()) return;
          if (event?.type === "resource_stage") { onResourceStage?.(event.stage); return; }
          if (event?.type === "navigation_result") { onNavigationResult?.(event); return; }
          if (event?.type === "first_frame_presented") { onFirstFramePresented?.(event); return; }
          if (event?.type === "canvas_ready") {
            if (event?.backend) activeBackend = event.backend;
            return;
          }
          if (event?.type === "select_entity") {
            onSelectEntity?.(event.selection);
            return;
          }
          if (event?.type === "hover_entity") {
            onHoverEntity?.(event.selection || null);
            return;
          }
          if (event?.type === "camera_state_changed") {
            onFatal?.(null, event.camera || null);
          }
        },
        onFatal: (...args) => { if (isCurrent()) onFatal?.(...args); },
      });
      if (!isCurrent()) { runtime.bridge.unmount(); return detached(); }
      bridge = runtime.bridge;
      deriveRenderState = runtime.deriveRenderState || null;
      runtimeSource = runtime.source;
      runtimeModuleUrl = runtime.moduleUrl || null;
      const derived = deriveRenderStateOrUnavailable(renderInput);
      if (!derived.renderState) {
        const fatal = derived.fatal || runtime.fatal || {
          code: "pixel_world_render_state_unavailable",
          message: "pixel world Rust render-state derivation is unavailable",
        };
        onFatal?.(fatal);
        return {
          status: "unavailable",
          selection: null,
          fatal,
          renderState: null,
          backend: null,
          runtimeSource,
          runtimeModuleUrl,
        };
      }
      const mountedRenderState = derived.renderState;
      try {
        const result = await runtime.bridge.mount(canvas, mountedRenderState);
        if (!isCurrent()) { runtime.bridge.unmount(); return detached(); }
        const fatal = result?.fatal || null;
        const normalizedStatus = normalizeBridgeStatus(result?.status, fatal);
        activeBackend = result?.backend || activeBackend || canvas?.getAttribute?.("data-renderer-backend") || null;
        const awaitingFirstFrame = normalizedStatus === "ready" && !fatal && result?.first_frame_presented === false;
        awaitingFirstFrameConfirm = awaitingFirstFrame;
        return remember(renderInput, {
          status: awaitingFirstFrame ? "booting" : normalizedStatus,
          awaitingFirstFrame,
          mountEpoch: result?.mount_epoch ?? null,
          backend: activeBackend,
          selection: mountedRenderState.selection,
          fatal,
          renderState: fatal ? null : mountedRenderState,
          runtimeSource,
          runtimeModuleUrl,
        });
      } catch (error) {
        if (!isCurrent()) { runtime.bridge.unmount(); return detached(); }
        const fatal = { code: "pixel_world_webgl2_unavailable", message: error instanceof Error ? error.message : String(error || "embedded WebGL2 renderer mount failed") };
        onFatal?.(fatal);
        return { status: "unavailable", selection: null, fatal, renderState: null, backend: null, runtimeSource, runtimeModuleUrl };
      }
    },
    confirmFirstFrame(renderInput, readyResult) {
      awaitingFirstFrameConfirm = false;
      if (readyResult?.backend) activeBackend = readyResult.backend;
      return remember(renderInput, readyResult);
    },
    update(renderInput) {
      if (!awaitingFirstFrameConfirm && lastReady && displaySignature(renderInput) === lastSignature) {
        return {...lastReady, renderState:withWorldTickReadout(lastReady.renderState, renderInput)};
      }
      lastSignature = null; lastReady = null;
      const derived = deriveRenderStateOrUnavailable(renderInput);
      if (!derived.renderState) {
        const result = bridge?.update(null) || { status: "unavailable", fatal: derived.fatal };
        const fatal = result?.fatal || derived.fatal;
        return {
          status: normalizeBridgeStatus(result?.status, fatal),
          selection: null,
          fatal,
          renderState: null,
          backend: activeBackend,
          runtimeSource,
          runtimeModuleUrl,
        };
      }
      const nextRenderState = derived.renderState;
      const result = bridge?.update(nextRenderState) || { status: "detached" };
      const fatal = result?.fatal || null;
      const normalized = normalizeBridgeStatus(result?.status, fatal);
      const status = awaitingFirstFrameConfirm && normalized === "ready" && !fatal ? "booting" : normalized;
      return remember(renderInput, {
        status,
        awaitingFirstFrame: status === "booting" && awaitingFirstFrameConfirm,
        selection: nextRenderState.selection,
        fatal,
        renderState: fatal ? null : nextRenderState,
        backend: result?.backend || activeBackend,
        runtimeSource,
        runtimeModuleUrl,
      });
    },
    unmount() {
      lastSignature = null; lastReady = null; activeBackend = null; awaitingFirstFrameConfirm = false;
      generation += 1;
      const result = bridge?.unmount() || { status: "detached" };
      bridge = null;
      mountedCanvasEl = null;
      deriveRenderState = null;
      runtimeSource = "detached";
      runtimeModuleUrl = null;
      return result;
    },
    zoomIn() { bridge?.zoomIn?.(); },
    zoomOut() { bridge?.zoomOut?.(); },
    setZoom(z) {
      if (typeof bridge?.setZoom === "function") { bridge.setZoom(z); return; }
      const target = Math.max(0.5, Math.min(65536, Number(z) || 1));
      if (Math.abs(target - 1) < 0.04) { bridge?.resetCamera?.(); return; }
      for (let i = 0; i < 7; i += 1) { if (target > 1) bridge?.zoomIn?.(); else bridge?.zoomOut?.(); }
    },
    resetCamera() { bridge?.resetCamera?.(); },
    panBy(dx, dy, currentCam = null, viewport = null) {
      if (typeof bridge?.panBy === "function") { bridge.panBy(dx, dy); return; }
      if (typeof bridge?.panToRatio === "function") {
        const rect = mountedCanvasEl?.getBoundingClientRect?.();
        const rawW = Number(viewport?.width) || Number(rect?.width) || 960;
        const rawH = Number(viewport?.height) || Number(rect?.height) || 540;
        const w = rawW > 0 ? rawW : 960;
        const h = rawH > 0 ? rawH : 540;
        const z = Math.max(0.5, Number(currentCam?.zoom) || 1);
        const nextPanX = (Number(currentCam?.pan_x_px) || 0) + (Number(dx) || 0);
        const nextPanY = (Number(currentCam?.pan_y_px) || 0) + (Number(dy) || 0);
        const rx = Math.min(1, Math.max(0, ((-nextPanX) / z + w / 2 - 20) / Math.max(1, w - 40)));
        const ry = Math.min(1, Math.max(0, ((-nextPanY) / z + h / 2 - 20) / Math.max(1, h - 40)));
        bridge.panToRatio(rx, ry);
      }
    },
    panToRatio(rx, ry) { bridge?.panToRatio?.(rx, ry); },
    centerOnSelection(selection) { return bridge?.centerOnSelection?.(selection) ?? false; },
    zoomInspectSelection(selection) { return bridge?.zoomInspectSelection?.(selection) ?? false; },
    fitWorldBounds() { return bridge?.fitWorldBounds?.() ?? false; },
    frameCinematicShot(kind) { return bridge?.frameCinematicShot?.(kind) ?? false; },
    simulateSelect(selection) {
      if (!selection?.kind || !selection?.id) {
        return;
      }
      onSelectEntity?.(selection);
    },
    simulateHover(selection) {
      onHoverEntity?.(selection || null);
    },
    simulateFatal(message) { onFatal?.(typeof message === "object" ? message : { code: "pixel_world_renderer_fatal", message: String(message || "renderer fatal") }); },
    runtimeSource() {
      return runtimeSource;
    },
    runtimeBackend() {
      return activeBackend;
    },
    runtimeModuleUrl() {
      return runtimeModuleUrl;
    },
    hotspotTestHitTargets() {
      return bridge?.hotspotTestHitTargets?.() || [];
    },
    locationTestHitTargets() { return bridge?.locationTestHitTargets?.() || []; },
    deriveRenderState(renderInput) {
      return deriveRenderStateOrUnavailable(renderInput).renderState;
    },
  };
}
