import { resolveKeyboardPanDelta } from "./pixel_world_camera_gesture.js";
import { tr } from "./viewer_i18n.js";
import { PixelWorldFocusCommandSurface } from "./pixel_world_focus_command_surface.jsx";
import { notifyPixelWorldSpatialInspectionChanged, registerPixelWorldSpatialInspection } from "./pixel_world_spatial_inspection.jsx";
import { buildPixelWorldRenderInput } from "./pixel_world_host_input.js";
import { projectPixelWorldRenderInput } from "./pixel_world_render_input.js";
import { createPixelWorldSpatialController } from "./pixel_world_spatial_controller.js";
import { createPixelWorldHostSelection } from './pixel_world_host_selection.js';
import { PixelWorldSpatialExplorer } from "./pixel_world_spatial_explorer.jsx";
import { createPixelWorldScopeGuard } from "./pixel_world_scope.js";
import { createPixelWorldHostAdapter } from "./pixel_world_host_adapter.js";
import { createEffect, createMemo, createSignal, Index, Show, onCleanup, onMount, untrack } from "solid-js";
import * as core from "./domain_models/viewer_state_selectors.js";
import { createScopedEpochTracker } from "./domain_models/scoped_epoch_tracker.js";
import { createPixelWorldFocusController } from "./pixel_world_focus_controller.js";
import { createPixelWorldRendererRouteSignals, resolvePixelWorldRendererRoute } from "./pixel_world_renderer_route.js";
import { installPixelWorldRenderDtoProbe, installPixelWorldVisualFixtureHook, pixelWorldTestApiEnabled } from "./pixel_world_visual_fixture.js";
import { pixelWorldSelectedBlockerVisualFixture } from "./pixel_world_visual_fixture_data.js";
import { isPixelWorldFacilityKind, pixelWorldReadableAgentLabel, pixelWorldReadableEntityText, pixelWorldSelectedEntityLabel, pixelWorldSelectionMatches } from "./pixel_world_identity.js";
import { PixelWorldCanvasAgentHitTargets, PixelWorldCanvasLegend, PixelWorldHostVisualLayer, PixelWorldSparseSceneGuidance, pixelWorldVisualState } from "./pixel_world_visual_clarity.jsx";
import { applyPixelWorldMobileSelectionSafeArea, installPixelWorldMobileSelectionSafeArea } from "./pixel_world_mobile_safe_area.js";
import { createHotspotFocusRestoration, PixelWorldHotspot, PixelWorldHotspotTooltip } from "./pixel_world_hotspot.jsx";
import { resolvePixelWorldReadoutStatus } from "./pixel_world_readout.js";
import { formatReadableAgencyActionLabel } from "./outcome_dispatch_model.js";
import { pixelWorldBlockerPresentation, pixelWorldConnectionPresentation, pixelWorldFeedFreshnessPresentation } from "./pixel_world_presentation.js";
import { pixelWorldHotspotGlyphSize, pixelWorldHotspotStyle } from "./pixel_world_hotspot_projection.js";
import { PixelWorldRendererTargets } from './pixel_world_renderer_targets.jsx';
import { focusViewerAnchor, focusViewerPanel } from "./viewer_navigation.jsx";
import { PixelWorldHostDiagnostics, describePixelWorldStageFallback } from "./pixel_world_host_diagnostics.jsx";
import { PixelWorldFocusMinimapCard, PixelWorldFocusRail, PixelWorldTacticalRadar, PixelWorldZoomTierControls, formatPixelWorldEntitySpatialTag, formatPixelWorldHoverLabel } from "./pixel_world_radar_minimap.jsx";
import { createPixelWorldHostRuntimeController } from "./pixel_world_host_runtime.js";
import { adoptRetainedPixelWorldCanvas, observePixelWorldStageCanvasSlot } from "./pixel_world_canvas_surface_slot.js";
import { settledLandmarkSummaryFromStage } from "./pixel_world_settled_landmark_stamps.js";
import { PixelWorldObjectiveProgressMeter } from "./pixel_world_objective_vitals.jsx";
import { filterNonRedundantVisualHotspots, isSelectionStaleAgainstWorld } from "./pixel_world_redundancy_hygiene.js";
function pixelWorldAgentIdentity(agent, fallbackId = "", isLocaleZh = false) {
  return pixelWorldReadableAgentLabel(agent, fallbackId, isLocaleZh) || "Agent";
}
export const PIXEL_WORLD_RUNTIME_CANVAS_ID = "pixel-world-embedded-runtime-canvas";

function PixelWorldHostHotspotLayer(props) {
  const visualState = () => pixelWorldVisualState(props.renderState());
  const activeHotspots = () => filterNonRedundantVisualHotspots(props.renderState()).slice(0, 8);
  return <Index each={activeHotspots()}>{(hotspot, index) => (
    <PixelWorldHotspot locale={props.locale()} hotspot={hotspot()}
      style={pixelWorldHotspotStyle(hotspot(), visualState().worldBounds, index, props.cameraState?.(), props.stageSize?.())}
      rendererProjection={props.rendererProjection?.()}
      activeLegendFilter={props.activeLegendFilter}
      explanationOpen={props.activeHotspotId ? props.activeHotspotId() === hotspot().id : undefined}
      glyphSize={pixelWorldHotspotGlyphSize(hotspot())}
      onHover={props.onHover}
      onHotspotInspect={props.onHotspotInspect} onHotspotClear={props.onHotspotClear}
      onHotspotHoverIntent={props.onHotspotHoverIntent}
      onHotspotTrigger={props.onHotspotTrigger} onHotspotRestoreFocus={props.onHotspotRestoreFocus} />
  )}</Index>;
}
export function PixelWorldCanvasRenderer(props) {
  let canvasRef;
  const [stageSize, setStageSize] = createSignal({ width: 960, height: 540 });
  const [rendererDimensions, setRendererDimensions] = createSignal({ width: 960, height: 540 });
  const metricRefreshEpoch = createScopedEpochTracker();
  let metricRefreshRafId = 0;
  let safeAreaRafId = 0;
  let zoomAnnounceTimer = 0;
  const [announcedZoomText, setAnnouncedZoomText] = createSignal("");
  onCleanup(() => {
    metricRefreshEpoch.dispose();
    if (metricRefreshRafId) { cancelAnimationFrame(metricRefreshRafId); metricRefreshRafId = 0; }
    if (safeAreaRafId) { cancelAnimationFrame(safeAreaRafId); safeAreaRafId = 0; }
    if (zoomAnnounceTimer) { clearTimeout(zoomAnnounceTimer); zoomAnnounceTimer = 0; }
  });
  const updateCanvasMetrics = () => {
    const rect = canvasRef?.getBoundingClientRect();
    if (!rect?.width || !rect?.height) return;
    const nextStage = { width: rect.width, height: rect.height };
    const nextRenderer = {
      width: Number(canvasRef?.dataset?.logicalWidth) || Number(canvasRef?.width) || rect.width,
      height: Number(canvasRef?.dataset?.logicalHeight) || Number(canvasRef?.height) || rect.height,
    };
    setStageSize((previous) => previous.width === nextStage.width && previous.height === nextStage.height ? previous : nextStage);
    setRendererDimensions((previous) => previous.width === nextRenderer.width && previous.height === nextRenderer.height ? previous : nextRenderer);
  };
  const scheduleCanvasMetricsRefresh = () => {
    const isCurrent = metricRefreshEpoch.next();
    if (metricRefreshRafId) { cancelAnimationFrame(metricRefreshRafId); metricRefreshRafId = 0; }
    let remainingFrames = 2;
    const refresh = () => {
      metricRefreshRafId = 0;
      if (!isCurrent()) return;
      updateCanvasMetrics();
      remainingFrames -= 1;
      if (remainingFrames > 0) metricRefreshRafId = requestAnimationFrame(refresh);
    };
    metricRefreshRafId = requestAnimationFrame(refresh);
  };
  const scheduleMobileSelectionSafeAreaSync = () => {
    if (safeAreaRafId) return;
    safeAreaRafId = requestAnimationFrame(() => {
      safeAreaRafId = 0;
      const root = canvasRef?.closest?.(".pixel-world-canvas");
      if (root && (!("isConnected" in root) || root.isConnected)) applyPixelWorldMobileSelectionSafeArea(root);
    });
  };
  const rendererSize = () => rendererDimensions();
  let stageContainerRef;
  onMount(() => {
    let resizeObserver = typeof ResizeObserver !== "undefined" ? new ResizeObserver(updateCanvasMetrics) : null;
    const mutationObserver = typeof MutationObserver === "undefined" ? null : new MutationObserver(updateCanvasMetrics);
    const bindCanvasObservers = (target) => {
      resizeObserver?.disconnect();
      mutationObserver?.disconnect();
      if (target) {
        resizeObserver?.observe(target);
        mutationObserver?.observe(target, { attributes: true, attributeFilter: ["width", "height"] });
      }
    };
    bindCanvasObservers(canvasRef);
    updateCanvasMetrics();
    const frame = requestAnimationFrame(updateCanvasMetrics);
    const stopSlotObserver = observePixelWorldStageCanvasSlot(stageContainerRef, () => canvasRef, {
      onReplace(nextCanvas) {
        canvasRef = nextCanvas;
        nextCanvas.onkeydown = handleCanvasKeyDown;
        bindCanvasObservers(nextCanvas);
        updateCanvasMetrics();
        props.onCanvasMount?.(nextCanvas);
      },
      onDetach(detachedCanvas) {
        props.onCanvasDetach?.(detachedCanvas);
      },
    });
    onCleanup(() => {
      metricRefreshEpoch.dispose();
      cancelAnimationFrame(frame);
      stopSlotObserver();
      resizeObserver?.disconnect();
      mutationObserver?.disconnect();
      props.onCanvasCleanup?.(canvasRef);
    });
  });
  const hotspotFocus = createHotspotFocusRestoration();
  const visualState = () => pixelWorldVisualState(props.renderState());
  const [inspectedHotspot, setInspectedHotspot] = createSignal(null);
  const [hoverDismissed, setHoverDismissed] = createSignal(false);
  const activeHotspot = () => {
    const inspected = inspectedHotspot();
    if (inspected?.kind === "hotspot") {
      return visualState().visualHotspots.find((hotspot) => hotspot.id === inspected.id) || null;
    }
    return hoverDismissed() ? null : props.hoveredHotspot?.() || null;
  };
  const activeSelection = () => { const sel = visualState().selection; return (sel && (sel.kind === "site_beacon" || sel.kind === "spatial_crisis") && isSelectionStaleAgainstWorld(sel, props.renderState?.())) ? null : sel; };
  const selectedEntityLabel = () => pixelWorldSelectedEntityLabel(visualState(), activeSelection(), core.isLocaleZh(props.locale()));
  const selectedSpatialTag = () => formatPixelWorldEntitySpatialTag(visualState(), activeSelection(), core.isLocaleZh(props.locale()));
  const cyclableTargets = () => {
    const vs = visualState();
    return [
      ...(vs.agents || []).map((a) => ({ kind: "agent", id: a.id })),
      ...(vs.locations || []).map((l) => ({ kind: "location", id: l.id })),
      ...(vs.moduleVisualEntities || []).map((m) => ({ kind: "module_visual", id: m.id })),
      ...(vs.siteBeacons || []).map((b) => ({ kind: "site_beacon", id: b.id })),
      ...(vs.spatialCrises || []).map((c) => ({ kind: "spatial_crisis", id: c.id })),
    ].filter((item) => Boolean(item.id));
  };
  const activeCycleIndex = () => {
    const sel = props.selection?.() || visualState().selection;
    if (!sel?.kind || !sel?.id) return -1;
    return cyclableTargets().findIndex((t) => pixelWorldSelectionMatches(sel, t.kind, t.id));
  };
  const cycleSelectionBy = (delta) => {
    const list = cyclableTargets();
    if (list.length < 2 || typeof props.onSelect !== "function") return;
    const cur = activeCycleIndex();
    const nextIdx = cur < 0 ? 0 : (cur + delta + list.length) % list.length;
    props.onSelect(list[nextIdx]);
  };
  const hoverReadout = () => {
    const hover = props.hoveredEntity?.();
    if (!hover || hover.kind === "hotspot") return null;
    const sel = visualState().selection;
    if (sel && pixelWorldSelectionMatches(sel, hover.kind, hover.id)) return null;
    return formatPixelWorldHoverLabel(visualState(), hover, props.locale());
  };
  const zoomPercent = () => Math.max(1, Math.round((Number(props.cameraState?.()?.zoom) || 1) * 100));
  const maxZoomPercent = () => (props.renderState?.()?.exploration_mode ? 6553600 : 350);
  const handleCanvasKeyDown = (event) => {
    if (
      event.defaultPrevented
      || event.ctrlKey
      || event.metaKey
      || event.altKey
      || event.isComposing
      || event.keyCode === 229
      || props.rendererStatus?.() !== "ready"
    ) {
      return;
    }
    const panDelta = typeof props.onPanBy === "function" ? resolveKeyboardPanDelta(event) : null;
    if (panDelta) {
      event.preventDefault();
      props.onPanBy(panDelta.dx, panDelta.dy, stageSize());
      return;
    }
    if ((event.key === "+" || event.key === "=") && props.onZoomIn && zoomPercent() < maxZoomPercent()) {
      event.preventDefault();
      props.onZoomIn();
    } else if ((event.key === "-" || event.key === "_") && props.onZoomOut && zoomPercent() > 50) {
      event.preventDefault();
      props.onZoomOut();
    } else if (event.key === "0" && props.onResetCamera) {
      event.preventDefault();
      props.onResetCamera();
    } else if ((event.key === "f" || event.key === "F") && props.onFitWorld) {
      event.preventDefault();
      props.onFitWorld();
    } else if (event.key === "[" && cyclableTargets().length > 1 && typeof props.onSelect === "function") {
      event.preventDefault();
      cycleSelectionBy(-1);
    } else if (event.key === "]" && cyclableTargets().length > 1 && typeof props.onSelect === "function") {
      event.preventDefault();
      cycleSelectionBy(1);
    } else if (event.key === "Escape" && !activeHotspot() && (activeSelection() || props.selectionStatus?.() === "unavailable") && props.onClearSelection) {
      event.preventDefault();
      event.stopPropagation();
      props.onClearSelection();
    }
  };
  let initialZoomSnapshot = null;
  createEffect(() => {
    const pct = zoomPercent();
    if (initialZoomSnapshot === null) {
      initialZoomSnapshot = pct;
      return;
    }
    if (pct === initialZoomSnapshot && !announcedZoomText()) return;
    initialZoomSnapshot = pct;
    if (zoomAnnounceTimer) clearTimeout(zoomAnnounceTimer);
    zoomAnnounceTimer = setTimeout(() => {
      zoomAnnounceTimer = 0;
      setAnnouncedZoomText(`${pct}%`);
    }, 350);
  });
  onMount(() => onCleanup(installPixelWorldMobileSelectionSafeArea(() => canvasRef?.closest(".pixel-world-canvas"))));
  createEffect(() => {
    props.cameraState?.();
    props.rendererStatus?.();
    props.renderState?.();
    stageSize();
    updateCanvasMetrics();
    scheduleCanvasMetricsRefresh();
    scheduleMobileSelectionSafeAreaSync();
  });
  createEffect(() => {
    if (!canvasRef) {
      return;
    }
    props.onCanvasMount?.(canvasRef);
  });
  createEffect(() => {
    props.renderInput?.();
    if (!canvasRef) return;
    props.onCanvasUpdate?.();
    scheduleMobileSelectionSafeAreaSync();
  });
  createEffect(() => {
    const label = tr(props.locale(), "世界 Canvas 概览", "World canvas overview");
    if (canvasRef) canvasRef.setAttribute("aria-label", label);
  });
  return (
    <div ref={stageContainerRef} class="pixel-world-canvas pixel-world-canvas--rendered" data-renderer-projection={props.rendererProjection?.() ? 'true' : undefined} data-renderer-ready={props.rendererStatus?.() === "ready" ? "true" : undefined}>
      <canvas
        ref={(el) => { canvasRef = adoptRetainedPixelWorldCanvas(el, handleCanvasKeyDown); }}
        id={PIXEL_WORLD_RUNTIME_CANVAS_ID}
        class="pixel-world-canvas__surface"
        tabIndex="0"
        role="img"
        aria-keyshortcuts={typeof props.onPanBy === "function" ? "ArrowUp ArrowDown ArrowLeft ArrowRight w a s d + = - _ 0 f F [ ] Escape" : "+ = - _ 0 f F [ ] Escape"}
        aria-label={tr(props.locale(), "世界 Canvas 概览", "World canvas overview")}
        aria-describedby="pixel-world-canvas-accessible-summary"
        width="960"
        height="540"
      />
      <div id="pixel-world-canvas-accessible-summary" class="sr-only">
        {tr(
          props.locale(),
          "Canvas 提供当前世界的只读概览；相邻 HUD、焦点栏和命令抽屉提供当前 Agent、阻塞、回执与命令路径。",
          "The canvas provides a read-only overview of the current world; adjacent HUD, focus rail, and command drawer expose the current agent, blocker, receipt, and command path.",
        )}
        <Show when={settledLandmarkSummaryFromStage(props.renderState?.(), props.renderInput?.(), props.locale())}>
          {(summary) => ` ${summary()}`}
        </Show>
      </div>
      <div class="pixel-world-canvas__overlay">
        <Show when={props.rendererProjection?.()} fallback={<>
          <PixelWorldCanvasAgentHitTargets locale={props.locale} renderState={props.renderState} selection={props.selection} hovered={props.hoveredEntity} cameraState={props.cameraState} stageSize={stageSize} activeLegendFilter={props.legendFilter} onSelect={props.onSelect} onHover={props.onHover} />
          <PixelWorldHostVisualLayer enabled={props.visualOverlayEnabled} locale={props.locale} renderState={props.renderState} selection={props.selection} hovered={props.hoveredEntity} cameraState={props.cameraState} stageSize={stageSize} activeLegendFilter={props.legendFilter} onSelect={props.onSelect} onHover={props.onHover} />
        </>}>
          <PixelWorldRendererTargets locale={props.locale} renderState={props.renderState} selection={props.selection} cameraState={props.cameraState} stageSize={stageSize} rendererSize={rendererSize} onSelect={props.onSelect} onZoomInspectSelection={props.onZoomInspectSelection} onHover={props.onHover} />
        </Show>
        <PixelWorldHostHotspotLayer locale={props.locale} renderState={props.renderState} cameraState={props.cameraState}
          activeLegendFilter={props.legendFilter}
          activeHotspotId={() => activeHotspot()?.id || null}
          rendererProjection={props.rendererProjection} stageSize={() => props.rendererProjection?.() ? stageSize() : undefined}
          onHover={props.onHover} onHotspotInspect={(selection) => { setHoverDismissed(false); setInspectedHotspot(selection); }}
          onHotspotHoverIntent={() => setHoverDismissed(false)}
          onHotspotClear={() => { setHoverDismissed(true); setInspectedHotspot(null); }}
          onHotspotTrigger={hotspotFocus.remember} onHotspotRestoreFocus={hotspotFocus.restore} />
        <Show when={visualState().goalHighlight}>
          <div class="pixel-world-canvas__callout pixel-world-canvas__callout--goal">
            {`${tr(props.locale(), "目标", "Goal")}: ${visualState().goalHighlight.title}`}
          </div>
        </Show>
        <Show when={visualState().blockerHighlight}>
          <div class="pixel-world-canvas__callout pixel-world-canvas__callout--blocker">
            {`${tr(props.locale(), "阻塞", "Blocker")}: ${pixelWorldBlockerPresentation(visualState().blockerHighlight.kind, props.locale()).label}`}
          </div>
        </Show>
        <Show when={activeHotspot()}>
            <PixelWorldHotspotTooltip
              locale={props.locale()}
              hotspot={activeHotspot()}
              onHoverLeave={() => props.onHover(null)}
              onClose={() => {
                setHoverDismissed(true);
                setInspectedHotspot(null);
                props.onHover(null);
                hotspotFocus.restore();
              }}
            />
        </Show>
      </div>
      <Show when={activeSelection() || props.selectionStatus?.()}>
        <div class="pixel-world-canvas__selection"
          data-world-feedback-intent={props.selectionFeedback?.()?.intent_generation}
          data-world-feedback-kind={props.selectionFeedback?.()?.ref.kind}
          data-world-feedback-id={props.selectionFeedback?.()?.ref.id}
          data-world-feedback-world={props.selectionFeedback?.()?.world_id}
          data-world-feedback-scope={props.selectionFeedback?.()?.scope_generation}
          data-world-feedback-phase={props.selectionFeedback?.()?.phase}>
          <Show when={activeSelection()}>
            <span>{`${tr(props.locale(), "已选中", "Selected")}: ${selectedEntityLabel()}`}</span>
            <Show when={selectedSpatialTag()}>
              <span class="pixel-world-canvas__selection-spatial" data-testid="pixel-world-selection-spatial">{selectedSpatialTag()}</span>
            </Show>
            <Show when={!props.selectionStatus?.() && props.onSelect && cyclableTargets().length > 1}>
              <span class="pixel-world-canvas__selection-cycle" data-testid="pixel-world-selection-cycle" role="group" aria-label={tr(props.locale(), "快速切换场上目标", "Cycle stage targets")}>
                <button type="button" class="pixel-world-canvas__selection-step" data-testid="pixel-world-selection-prev" aria-keyshortcuts="[" title={tr(props.locale(), "上一个目标 ([)", "Previous target ([)")} aria-label={tr(props.locale(), "切换到上一个目标", "Previous stage target")} onClick={() => cycleSelectionBy(-1)}>‹</button>
                <span class="pixel-world-canvas__selection-count" data-testid="pixel-world-selection-index">{activeCycleIndex() >= 0 ? `${activeCycleIndex() + 1}/${cyclableTargets().length}` : `1/${cyclableTargets().length}`}</span>
                <button type="button" class="pixel-world-canvas__selection-step" data-testid="pixel-world-selection-next" aria-keyshortcuts="]" title={tr(props.locale(), "下一个目标 (])", "Next target (])")} aria-label={tr(props.locale(), "切换到下一个目标", "Next stage target")} onClick={() => cycleSelectionBy(1)}>›</button>
              </span>
            </Show>
            <Show when={!props.selectionStatus?.() && props.onCenterSelection}>
              <button type="button" class="pixel-world-canvas__selection-locate" data-testid="pixel-world-selection-center" title={tr(props.locale(), "将世界视角居中至当前选中目标", "Center camera on selected target")} onClick={() => props.onCenterSelection(activeSelection())}>{tr(props.locale(), "⊕ 定位", "⊕ Center")}</button>
              <Show when={props.onZoomInspectSelection}><button type="button" class="pixel-world-canvas__selection-locate pixel-world-canvas__selection-zoom" data-testid="pixel-world-selection-zoom-inspect" title={tr(props.locale(), "居中并阶梯放大检视目标 (详查 2× / 蓝图 2.8×)", "Center and step zoom on selected target (2× / 2.8×)")} onClick={() => props.onZoomInspectSelection(activeSelection())}>{tr(props.locale(), "🔍 详查", "🔍 Zoom")}</button></Show>
            </Show>
            <Show when={!props.selectionStatus?.() && props.onInspectSelection}>
              <button type="button" class="pixel-world-canvas__selection-action" data-testid="pixel-world-selection-open-command" onClick={() => props.onInspectSelection(activeSelection())}>{activeSelection()?.kind === "agent" ? tr(props.locale(), "指令 →", "Command →") : tr(props.locale(), "核查 →", "Inspect →")}</button>
            </Show>
            <Show when={!props.selectionStatus?.() && props.onClearSelection}>
              <button type="button" class="pixel-world-canvas__selection-clear" data-testid="pixel-world-selection-clear" title={tr(props.locale(), "取消选中 (Esc)", "Clear selection (Esc)")} aria-label={tr(props.locale(), "取消当前选中目标", "Clear selected target")} onClick={() => props.onClearSelection()}>×</button>
            </Show>
          </Show>
          <Show when={props.selectionStatus?.()}>
            <div class="pixel-world-selection-status" role="status" aria-live="polite" data-world-selection-status={props.selectionStatus()}>
              {props.selectionStatus() === "pending" ? tr(props.locale(), "正在确认所选对象…", "Checking the selected object…") : tr(props.locale(), "当前无法确认该对象，请重新选择。", "This object could not be confirmed. Select again.")}
            </div>
            <Show when={props.selectionStatus() === "unavailable" && props.onClearSelection}>
              <button type="button" class="pixel-world-canvas__selection-clear" data-testid="pixel-world-selection-clear" title={tr(props.locale(), "关闭提示 (Esc)", "Dismiss notice (Esc)")} aria-label={tr(props.locale(), "关闭无法确认对象提示", "Dismiss unconfirmed object notice")} onClick={() => props.onClearSelection()}>×</button>
            </Show>
          </Show>
        </div>
      </Show>
      <Show when={hoverReadout()}>
        {(info) => (
          <div class="pixel-world-canvas__hover-readout" data-testid="pixel-world-hover-readout">
            <span class="pixel-world-canvas__hover-badge">{info().kindBadge}</span>
            <strong>{info().name}</strong>
            <Show when={info().statusChip}>
              <span class={`pixel-world-canvas__hover-status pixel-world-canvas__hover-status--${info().statusTone || "accent"}`} data-testid="pixel-world-hover-status">{info().statusChip}</span>
            </Show>
            <Show when={info().spatial}>
              <span class="pixel-world-canvas__hover-spatial">{info().spatial}</span>
            </Show>
          </div>
        )}
      </Show>
      <Show when={props.rendererStatus?.() === "ready" && !props.maximized?.()}>
        <PixelWorldTacticalRadar locale={props.locale} focusMode={props.focusMode} autoCollapseInFocus={props.focusMinimapActive} renderState={props.renderState} selection={props.selection} cameraState={props.cameraState} onPanToRatio={props.onPanToRatio} onSetZoom={props.onSetZoom} onSelect={props.onSelect} />
      </Show>
      <Show when={props.rendererStatus?.() === "ready" && props.onZoomIn && props.onZoomOut && props.onResetCamera}>
        <div class="pixel-world-canvas__camera-controls" data-testid="pixel-world-camera-controls" data-camera-modified={props.cameraModified?.() ? "true" : "false"} role="toolbar" aria-label={tr(props.locale(), "画布视角控制", "Canvas camera controls")}>
          <button type="button" class="pixel-world-canvas__camera-btn" data-testid="pixel-world-camera-zoom-out" aria-keyshortcuts="- _" title={tr(props.locale(), "缩小世界画面 (−)", "Zoom out (−)")} aria-label={tr(props.locale(), "缩小世界画面", "Zoom out world view")} disabled={zoomPercent() <= 50} onClick={props.onZoomOut}>−</button>
          <span class="pixel-world-canvas__camera-readout" data-testid="pixel-world-camera-zoom-readout">{`${zoomPercent()}%`}</span>
          <span class="sr-only" data-testid="pixel-world-camera-zoom-live" role="status" aria-live="polite">{announcedZoomText()}</span>
          <button type="button" class="pixel-world-canvas__camera-btn" data-testid="pixel-world-camera-zoom-in" aria-keyshortcuts="+ =" title={tr(props.locale(), "放大世界画面 (+)", "Zoom in (+)")} aria-label={tr(props.locale(), "放大世界画面", "Zoom in world view")} disabled={zoomPercent() >= maxZoomPercent()} onClick={props.onZoomIn}>+</button>
          <PixelWorldZoomTierControls locale={props.locale} cameraState={props.cameraState} renderState={props.renderState} densityMode={props.densityMode} onChangeDensityMode={props.onChangeDensityMode} focusMode={props.focusMode} maximized={props.maximized} onSetZoom={props.onSetZoom} onFitWorld={props.onFitWorld} onDirectorShot={props.onDirectorShot} onTogglePureTheater={props.onTogglePureTheater} />
          <button type="button" class="pixel-world-canvas__camera-reset" data-testid="pixel-world-camera-reset" tabIndex={props.cameraModified?.() ? 0 : -1} aria-hidden={props.cameraModified?.() ? undefined : "true"} aria-keyshortcuts="0" title={tr(props.locale(), "重置世界视角 (0)", "Reset world view (0)")} aria-label={tr(props.locale(), "重置世界视角", "Reset world view")} onClick={props.onResetCamera}>
            <span>{tr(props.locale(), "重置视角", "Reset")}</span>
            <kbd class="pixel-world-canvas__camera-kbd" aria-hidden="true">0</kbd>
          </button>
        </div>
      </Show>
    </div>
  );
}

export function PixelWorldFocusHud(props) {
  let moreControlsRef = null;
  const surface = () => props.renderState().commercial_surface;
  const [drawerTargets, setDrawerTargets] = createSignal({ command: false, diagnostics: false });
  const syncDrawerTargets = () => {
    if (typeof document === "undefined") return;
    setDrawerTargets({
      command: Boolean(document.getElementById("viewer-focus-command-drawer")),
      diagnostics: Boolean(document.getElementById("viewer-focus-diagnostics-drawer")),
    });
  };
  onMount(syncDrawerTargets);
  createEffect(() => { props.commandOpen?.(); props.diagnosticsOpen?.(); syncDrawerTargets(); });
  const closeMoreControls = (event, { returnFocus = false } = {}) => {
    const details = event?.currentTarget?.closest?.("details") || moreControlsRef;
    if (!details) return;
    details.removeAttribute("open");
    if (returnFocus) details.querySelector("summary")?.focus();
  };
  onMount(() => {
    if (typeof document === "undefined") return;
    const handleOutsidePointerDown = (event) => {
      if (!moreControlsRef?.hasAttribute("open")) return;
      if (event.target instanceof Node && moreControlsRef.contains(event.target)) return;
      moreControlsRef.removeAttribute("open");
    };
    document.addEventListener("pointerdown", handleOutsidePointerDown);
    onCleanup(() => document.removeEventListener("pointerdown", handleOutsidePointerDown));
  });
  return (
    <Show when={surface()}>
      <div class="pixel-world-focus-hud" data-focus-hud="true">
        <div class="pixel-world-focus-hud__identity">
          <div class="pixel-world-focus-hud__eyebrow">{tr(props.locale(), "电影视图", "Cinematic View")}</div>
          <div class="pixel-world-focus-hud__title sr-only">{tr(props.locale(), "世界指挥棋盘", "World Command Board")}</div>
        </div>
        <div class="pixel-world-focus-hud__cell pixel-world-focus-hud__cell--prompt">
          <span>{tr(props.locale(), "当前目标", "Current Objective")}</span>
          <strong>{surface().objective.title}</strong>
          <em>{surface().next_action.label}</em>
        </div>
        <div class="pixel-world-focus-hud__cell pixel-world-focus-hud__cell--mission">
          <span>{tr(props.locale(), "任务进度", "Mission Progress")}</span>
          <strong>
            {surface().objective.progress_percent == null
              ? tr(props.locale(), "进行中", "In Progress")
              : `${surface().objective.progress_percent}%`}
          </strong>
          <em>{surface().next_action.detail || surface().objective.detail}</em>
        </div>
        <Show when={surface().world_read.tick !== null && surface().world_read.tick !== undefined}>
          <div
            class="pixel-world-focus-hud__cell pixel-world-focus-hud__cell--tick"
            data-world-tick={String(surface().world_read.tick)}
            data-hud-priority="telemetry"
          >
            <span>{tr(props.locale(), "世界 Tick", "World Tick")}</span>
            <strong>{surface().world_read.tick}</strong>
            <em class="sr-only">{core.isLocaleZh(props.locale()) ? "实时节拍" : `tick=${surface().world_read.tick}`}</em>
          </div>
        </Show>
        <div
          class="pixel-world-focus-hud__cell pixel-world-focus-hud__cell--blocker"
          data-blocker-present={surface().blocker?.label ? "true" : "false"}
          data-hud-priority={surface().blocker?.label ? "critical" : "clear"}
        >
          <span>{tr(props.locale(), "阻塞", "Blocker")}</span>
          <strong>{surface().blocker?.label || tr(props.locale(), "暂无阻塞", "No blocker")}</strong>
        </div>
        <div class="pixel-world-focus-controls" role="group" aria-label={tr(props.locale(), "电影视图控制", "Cinematic controls")}>
          <Show when={props.legendFilter?.()}>
            <button type="button" class="pixel-world-focus-control pixel-world-focus-control--filter" data-testid="pixel-world-focus-legend-reset" onClick={() => props.onClearLegendFilter?.()}>
              {tr(props.locale(), "✕ 全部图层", "✕ All Layers")}
            </button>
          </Show>
          <button type="button" class="pixel-world-focus-control pixel-world-focus-control--primary" aria-expanded={props.commandOpen?.() ? "true" : "false"} aria-controls={drawerTargets().command ? "viewer-focus-command-drawer" : undefined} onClick={props.onOpenCommand}>{tr(props.locale(), "命令与目标", "Command & Target")}</button>
          <button id="viewer-focus-exit" type="button" class="pixel-world-focus-control pixel-world-focus-control--quiet" onClick={props.onExit}>{tr(props.locale(), "退出电影视图", "Exit Cinematic")}</button>
          <details
            ref={(el) => { moreControlsRef = el; }}
            class="pixel-world-focus-more-controls"
            onKeyDown={(event) => {
              if (event.key === "Escape" && moreControlsRef?.hasAttribute("open")) {
                event.preventDefault();
                event.stopPropagation();
                closeMoreControls(event, { returnFocus: true });
              }
            }}
          >
            <summary>{tr(props.locale(), "更多控制", "More controls")}</summary>
            <div class="pixel-world-focus-more-controls__menu" role="group" aria-label={tr(props.locale(), "更多电影视图控制", "More cinematic controls")}>
              <button type="button" class="pixel-world-focus-control pixel-world-focus-control--secondary" aria-expanded={props.diagnosticsOpen?.() ? "true" : "false"} aria-controls={drawerTargets().diagnostics ? "viewer-focus-diagnostics-drawer" : undefined} onClick={(event) => { closeMoreControls(event); props.onOpenDiagnostics(event); }}>{tr(props.locale(), "世界状态", "World Status")}</button>
              <button type="button" class="pixel-world-focus-control pixel-world-focus-control--secondary" onClick={(event) => { closeMoreControls(event); props.onToggleMaximized(event); }}>{props.maximized() ? tr(props.locale(), "还原布局", "Restore Layout") : tr(props.locale(), "最大化", "Maximize")}</button>
            </div>
          </details>
        </div>
      </div>
    </Show>
  );
}
export function PixelWorldFocusCinematicBanner(props) {
  const surface = () => props.renderState().commercial_surface;
  return (
    <Show when={surface()}>
      <div class="pixel-world-focus-cinematic" data-focus-cinematic="true">
        <div class="pixel-world-focus-cinematic__eyebrow">
          {tr(props.locale(), "电影化首屏", "Cinematic Opening")}
        </div>
        <div class="pixel-world-focus-cinematic__title">
          {tr(props.locale(), "工业世界指挥台", "Industrial World Command Board")}
        </div>
        <div class="pixel-world-focus-cinematic__body">
          {surface().objective.detail}
        </div>
        <div class="badge-row">
          <span class="badge badge--accent">{surface().objective.title}</span>
          <Show when={surface().blocker?.label}>
            <span class="badge badge--warn">{surface().blocker?.label}</span>
          </Show>
        </div>
      </div>
    </Show>
  );
}
export function shouldShowFocusCinematic(renderState) {
  const surface = renderState?.commercial_surface;
  if (!surface) {
    return false;
  }
  const hasComparableFocusState = Boolean(
    renderState.selection
      || surface.active_agent_id
      || renderState.links?.length
      || renderState.fragment_terrain?.length
      || surface.blocker?.label
      || surface.action_receipt?.present,
  );
  return !hasComparableFocusState;
}
