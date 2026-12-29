import { tr } from "./viewer_i18n.js";
import { PixelWorldFocusCommandSurface } from "./pixel_world_focus_command_surface.jsx";
import { notifyPixelWorldSpatialInspectionChanged, registerPixelWorldSpatialInspection } from "./pixel_world_spatial_inspection.jsx";
import { buildPixelWorldRenderInput } from "./pixel_world_host_input.js";
export { buildPixelWorldRenderInput } from "./pixel_world_host_input.js";
import { projectPixelWorldRenderInput } from "./pixel_world_render_input.js";
import { createPixelWorldSpatialController } from "./pixel_world_spatial_controller.js";
import { createPixelWorldHostSelection } from './pixel_world_host_selection.js';
import { PixelWorldSpatialExplorer } from "./pixel_world_spatial_explorer.jsx";
import { createPixelWorldScopeGuard } from "./pixel_world_scope.js";
import { createPixelWorldHostAdapter } from "./pixel_world_host_adapter.js";
import { createEffect, createMemo, createSignal, Index, Show, onCleanup, onMount, untrack } from "solid-js";
import * as core from "./legacy_core.js";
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
export { pixelWorldSelectedBlockerVisualFixture };
function pixelWorldAgentIdentity(agent, fallbackId = "", isLocaleZh = false) {
  return pixelWorldReadableAgentLabel(agent, fallbackId, isLocaleZh) || "Agent";
}
const PIXEL_WORLD_RUNTIME_CANVAS_ID = "pixel-world-embedded-runtime-canvas"; const PIXEL_WORLD_RENDERER_UNAVAILABLE_MESSAGE_ID = "pixel-world-renderer-unavailable-message";
const pixelWorldFocusUiSessionState = { focusMode: false, commandDrawerOpen: false, diagnosticsDrawerOpen: false, maximized: false };
function PixelWorldHostHotspotLayer(props) {
  const visualState = () => pixelWorldVisualState(props.renderState());
  const activeHotspots = () => filterNonRedundantVisualHotspots(props.renderState()).slice(0, 8);
  return <Index each={activeHotspots()}>{(hotspot, index) => (
    <PixelWorldHotspot locale={props.locale()} hotspot={hotspot()}
      style={pixelWorldHotspotStyle(hotspot(), visualState().worldBounds, index, props.cameraState?.(), props.stageSize?.())}
      rendererProjection={props.rendererProjection?.()}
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
  let metricRefreshGeneration = 0;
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
    const generation = ++metricRefreshGeneration;
    let remainingFrames = 2;
    const refresh = () => {
      if (generation !== metricRefreshGeneration) return;
      updateCanvasMetrics();
      remainingFrames -= 1;
      if (remainingFrames > 0) requestAnimationFrame(refresh);
    };
    requestAnimationFrame(refresh);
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
      metricRefreshGeneration += 1;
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
    } else if (event.key === "Escape" && !activeHotspot() && (activeSelection() || props.selectionStatus?.() === "unavailable") && props.onClearSelection) {
      event.preventDefault();
      event.stopPropagation();
      props.onClearSelection();
    }
  };
  onMount(() => onCleanup(installPixelWorldMobileSelectionSafeArea(() => canvasRef?.closest(".pixel-world-canvas"))));
  createEffect(() => {
    props.cameraState?.();
    props.rendererStatus?.();
    props.renderState?.();
    stageSize();
    updateCanvasMetrics();
    scheduleCanvasMetricsRefresh();
    requestAnimationFrame(() => applyPixelWorldMobileSelectionSafeArea(canvasRef?.closest('.pixel-world-canvas')));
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
    requestAnimationFrame(() => applyPixelWorldMobileSelectionSafeArea(canvasRef?.closest(".pixel-world-canvas")));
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
        aria-keyshortcuts="+ = - _ 0 f F"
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
          <PixelWorldCanvasAgentHitTargets locale={props.locale} renderState={props.renderState} selection={props.selection} hovered={props.hoveredEntity} onSelect={props.onSelect} onHover={props.onHover} />
          <PixelWorldHostVisualLayer enabled={props.visualOverlayEnabled} locale={props.locale} renderState={props.renderState} selection={props.selection} hovered={props.hoveredEntity} onSelect={props.onSelect} onHover={props.onHover} />
        </>}>
          <PixelWorldRendererTargets locale={props.locale} renderState={props.renderState} selection={props.selection} cameraState={props.cameraState} stageSize={stageSize} rendererSize={rendererSize} onSelect={props.onSelect} onZoomInspectSelection={props.onZoomInspectSelection} onHover={props.onHover} />
        </Show>
        <PixelWorldHostHotspotLayer locale={props.locale} renderState={props.renderState} cameraState={props.cameraState}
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
                <button type="button" class="pixel-world-canvas__selection-step" data-testid="pixel-world-selection-prev" title={tr(props.locale(), "上一个目标", "Previous target")} aria-label={tr(props.locale(), "切换到上一个目标", "Previous stage target")} onClick={() => cycleSelectionBy(-1)}>‹</button>
                <span class="pixel-world-canvas__selection-count" data-testid="pixel-world-selection-index">{activeCycleIndex() >= 0 ? `${activeCycleIndex() + 1}/${cyclableTargets().length}` : `1/${cyclableTargets().length}`}</span>
                <button type="button" class="pixel-world-canvas__selection-step" data-testid="pixel-world-selection-next" title={tr(props.locale(), "下一个目标", "Next target")} aria-label={tr(props.locale(), "切换到下一个目标", "Next stage target")} onClick={() => cycleSelectionBy(1)}>›</button>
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
          <div class="pixel-world-canvas__hover-readout" data-testid="pixel-world-hover-readout" role="status" aria-live="polite">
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
        <PixelWorldTacticalRadar locale={props.locale} focusMode={props.focusMode} renderState={props.renderState} selection={props.selection} cameraState={props.cameraState} onPanToRatio={props.onPanToRatio} onSetZoom={props.onSetZoom} onSelect={props.onSelect} />
      </Show>
      <Show when={props.rendererStatus?.() === "ready" && props.onZoomIn && props.onZoomOut && props.onResetCamera}>
        <div class="pixel-world-canvas__camera-controls" data-testid="pixel-world-camera-controls" data-camera-modified={props.cameraModified?.() ? "true" : "false"} role="toolbar" aria-label={tr(props.locale(), "画布视角控制", "Canvas camera controls")}>
          <button type="button" class="pixel-world-canvas__camera-btn" data-testid="pixel-world-camera-zoom-out" aria-keyshortcuts="- _" title={tr(props.locale(), "缩小世界画面 (−)", "Zoom out (−)")} aria-label={tr(props.locale(), "缩小世界画面", "Zoom out world view")} disabled={zoomPercent() <= 50} onClick={props.onZoomOut}>−</button>
          <span class="pixel-world-canvas__camera-readout" data-testid="pixel-world-camera-zoom-readout" aria-live="polite">{`${zoomPercent()}%`}</span>
          <button type="button" class="pixel-world-canvas__camera-btn" data-testid="pixel-world-camera-zoom-in" aria-keyshortcuts="+ =" title={tr(props.locale(), "放大世界画面 (+)", "Zoom in (+)")} aria-label={tr(props.locale(), "放大世界画面", "Zoom in world view")} disabled={zoomPercent() >= maxZoomPercent()} onClick={props.onZoomIn}>+</button>
          <PixelWorldZoomTierControls locale={props.locale} cameraState={props.cameraState} renderState={props.renderState} densityMode={props.densityMode} onChangeDensityMode={props.onChangeDensityMode} focusMode={props.focusMode} maximized={props.maximized} onSetZoom={props.onSetZoom} onFitWorld={props.onFitWorld} onDirectorShot={props.onDirectorShot} onTogglePureTheater={props.onTogglePureTheater} />
          <button type="button" class="pixel-world-canvas__camera-reset" data-testid="pixel-world-camera-reset" aria-keyshortcuts="0" title={tr(props.locale(), "重置世界视角 (0)", "Reset world view (0)")} aria-label={tr(props.locale(), "重置世界视角", "Reset world view")} onClick={props.onResetCamera}>
            <span>{tr(props.locale(), "重置视角", "Reset")}</span>
            <kbd class="pixel-world-canvas__camera-kbd" aria-hidden="true">0</kbd>
          </button>
        </div>
      </Show>
    </div>
  );
}
function PixelWorldActionReceipt(props) {
  const receipt = () => props.surface().action_receipt;
  const receiptChanges = () => [
    receipt().delta_logical_time == null ? null : `${tr(props.locale(), "世界 Tick 变化", "World tick change")} ${receipt().delta_logical_time}`,
    receipt().delta_event_seq == null ? null : `${tr(props.locale(), "事件序列变化", "Event sequence change")} ${receipt().delta_event_seq}`,
  ].filter(Boolean);
  return (
    <div
      id={props.id}
      class={`pixel-world-action-receipt pixel-world-action-receipt--${receipt().state || "unknown"} pixel-world-action-receipt--${receipt().confidence || "none"} ${props.class ?? ""}`} data-viewer-overlay="receipt"
      data-receipt-present={receipt().present ? "true" : "false"}
      data-receipt-state={receipt().state}
      data-receipt-confidence={receipt().confidence}
    >
      <div class="pixel-world-action-receipt__label">
        {tr(props.locale(), "行动回执", "Action Receipt")}
      </div>
      <div class="pixel-world-action-receipt__body">
        <div class="pixel-world-action-receipt__title">
          {receipt().title}
        </div>
        <div class="pixel-world-action-receipt__summary">
          {receipt().summary}
        </div>
        <Show when={receipt().detail}>
          <div class="pixel-world-action-receipt__detail">
            {receipt().detail}
          </div>
        </Show>
        <Show when={receiptChanges().length > 0}>
          <div class="pixel-world-action-receipt__changes" data-receipt-changes="true">
            {receiptChanges().join(" · ")}
          </div>
        </Show>
      </div>
      <Show when={receipt().present}>
        <div class="pixel-world-action-receipt__meta">
          <span>{receiptConfidenceLabel(receipt().confidence, props.locale(), receipt().state)}</span>
          <Show when={receipt().target_agent_id}>
            <span class={props.selection?.()?.kind === "agent" && props.selection?.()?.id === receipt().target_agent_id ? "sr-only" : undefined}>{(() => {
              const targetId = receipt().target_agent_id;
              const agentList = props.agents?.() || Object.values(core.state.snapshot?.model?.agents || {});
              const matched = Array.isArray(agentList) ? agentList.find((a) => a?.id === targetId) : null;
              return pixelWorldReadableAgentLabel(matched, targetId, core.isLocaleZh(props.locale()));
            })()}</span>
          </Show>
        </div>
      </Show>
    </div>
  );
}
function receiptConfidenceLabel(confidence, locale, state) {
  const value = String(confidence || "").trim().toLowerCase(); const receiptState = String(state || "").trim().toLowerCase();
  if (receiptState === "blocked") return tr(locale, "行动被阻塞", "Action blocked");
  if (receiptState === "rejected") return tr(locale, "行动已拒绝", "Action rejected");
  return value === "world_delta" ? tr(locale, "世界变化已确认", "World change confirmed") : value === "accepted_intent" ? tr(locale, "行动已接受", "Action accepted") : value === "none" ? tr(locale, "等待确认", "Waiting for confirmation") : tr(locale, "状态已记录", "Status recorded");
}
function worldReadoutStatus(locale, renderState) {
  renderState?.();
  return resolvePixelWorldReadoutStatus(locale, core.state.connectionStatus, core.state.worldFeed);
}
const DIRECT_PIXEL_WORLD_NEXT_MOVE_KINDS = new Set(["claim_first_agent", "claim_starter_oc"]);
const PIXEL_WORLD_PENDING_GAMEPLAY_STAGES = new Set(["accepted", "submitted", "queued", "ack", "registering", "signing", "sent"]);
const PIXEL_WORLD_BUSY_GAMEPLAY_STAGES = new Set(["queued", "registering", "signing", "sent"]);
function pixelWorldGameplayActionKey(action) { if (!action) return ""; const actionId = String(action.actionId || action.action_id || action.protocolAction || action.protocol_action || action.executeKind || "").trim().toLowerCase(); const targetAgentId = String(action.targetAgentId || action.target_agent_id || action.actorAgentId || action.actor_agent_id || "").trim().toLowerCase(); return `${actionId}::${targetAgentId}`; }
function pixelWorldGameplayActionMatches(action, feedback) { if (!action || !feedback || feedback.kind !== "gameplay_action") return false; const actionId = String(action.actionId || action.action_id || action.protocolAction || action.protocol_action || action.executeKind || "").trim().toLowerCase(); const feedbackAction = String(feedback.action || "").trim().toLowerCase(); const targetAgentId = String(action.targetAgentId || action.target_agent_id || action.actorAgentId || action.actor_agent_id || "").trim().toLowerCase(); const feedbackAgentId = String(feedback.agentId || feedback.targetAgentId || "").trim().toLowerCase(); return Boolean(actionId && feedbackAction && feedbackAction.includes(actionId) && (!targetAgentId || !feedbackAgentId || targetAgentId === feedbackAgentId)); }
function pixelWorldNextMoveDisabledReason(action, gameplay, locale) {
  if (!action) return null; if (action.disabledReason) return action.disabledReason;
  const feedback = core.snapshotSemanticFeedback(core.state.lastGameplayActionFeedback) || gameplay?.recentFeedback; const feedbackStage = String(feedback?.stage || "").trim().toLowerCase();
  if (pixelWorldGameplayActionMatches(action, feedback) && PIXEL_WORLD_PENDING_GAMEPLAY_STAGES.has(feedbackStage)) return tr(locale, "动作已提交，正在等待世界确认。", "Action submitted; waiting for world confirmation.");
  const actionId = String(action.actionId || action.action_id || "").trim().toLowerCase(); const protocolAction = String(action.protocolAction || action.protocol_action || "").trim().toLowerCase(); const targetAgentId = String(action.targetAgentId || action.target_agent_id || "").trim(); const boundAgentId = String(core.state.auth.boundAgentId || "").trim();
  if (targetAgentId && actionId !== "claim_first_agent" && !["request_snapshot", "live_control.step", "live_control.play"].includes(protocolAction)) { if (!boundAgentId) return tr(locale, "当前账号尚未绑定 Agent，不能执行共享快照动作。", "The current account has no bound Agent for this shared-snapshot action."); if (targetAgentId !== boundAgentId) return tr(locale, `这个动作目标是 ${targetAgentId}，但当前账号绑定的是 ${boundAgentId}。`, `This action targets ${targetAgentId}, but the current account is bound to ${boundAgentId}.`); }
  return null;
}
function pixelWorldNextMovePending(action, gameplay) { if (!action) return false; const feedback = core.snapshotSemanticFeedback(core.state.lastGameplayActionFeedback) || gameplay?.recentFeedback; const feedbackStage = String(feedback?.stage || "").trim().toLowerCase(); const key = pixelWorldGameplayActionKey(action); return Boolean((key && core.state.gameplayActionPending?.actionKey === key) || (pixelWorldGameplayActionMatches(action, feedback) && PIXEL_WORLD_BUSY_GAMEPLAY_STAGES.has(feedbackStage))); }
export function resolvePixelWorldDirectNextMoveAction(gameplay, executeKind, targetAgentId = gameplay?.recommendedAction?.targetAgentId ?? null) {
  if (!DIRECT_PIXEL_WORLD_NEXT_MOVE_KINDS.has(executeKind)) {
    return null;
  }
  const actions = Array.isArray(gameplay?.availableActions) ? gameplay.availableActions : [];
  return actions.find((action) => (
    action?.executeKind === executeKind
    && (action.targetAgentId ?? action.target_agent_id ?? null) === targetAgentId
    && !action?.disabledReason
  )) || actions.find((action) => (
    String(action?.actionId || action?.action_id || "") === executeKind
    && (action.targetAgentId ?? action.target_agent_id ?? null) === targetAgentId
    && !action?.disabledReason
  )) || null;
}
function PixelWorldCommercialHud(props) {
  const [decisionCollapsed, setDecisionCollapsed] = createSignal(false);
  const surface = () => props.renderState().commercial_surface; const readoutStatus = () => worldReadoutStatus(props.locale(), props.renderState);
  const readoutFeedStatus = () => String(core.state.worldFeed?.status || "loading").trim().toLowerCase() || "loading";
  const worldConnection = () => pixelWorldConnectionPresentation(core.state.connectionStatus, props.locale());
  const feedFreshness = () => pixelWorldFeedFreshnessPresentation(readoutFeedStatus(), core.state.worldFeed?.stale, props.locale());
  const playerBlockerLabel = () => {
    const candidate = String(surface().blocker?.label || "").trim();
    const kind = String(gameplay()?.blockerKind || "").trim();
    if (kind) return pixelWorldBlockerPresentation(kind, props.locale()).label;
    return candidate || null;
  };
  const activeAgentId = () => String(surface()?.active_agent_id || "").trim(); const activeAgent = () => props.renderState().agents.find((agent) => agent.id === activeAgentId()); const activeAgentLabel = () => pixelWorldReadableAgentLabel(activeAgent(), activeAgentId(), core.isLocaleZh(props.locale())) || tr(props.locale(), "未选择 Agent", "No Agent selected");
  const executableNextMoveKinds = new Set([
    "gameplay_action",
    "claim_first_agent",
    "claim_starter_oc",
    "step",
    "play",
    "request_snapshot",
  ]);
  const nextMoveRoutesToGameplayDetails = () => executableNextMoveKinds.has(surface().next_action.execute_kind);
  const nextMoveRoute = () => nextMoveRoutesToGameplayDetails() ? "gameplay_details" : "command";
  const nextMoveHref = () => nextMoveRoutesToGameplayDetails() ? "#viewer-gameplay-details" : "#viewer-details-panel";
  const directNextMoveAction = () => resolvePixelWorldDirectNextMoveAction(
    core.buildGameplaySummary(props.locale()),
    surface().next_action.execute_kind,
    surface().next_action.target_agent_id ?? null,
  ) || (surface().next_action.execute_kind === "gameplay_action"
    ? (core.buildGameplaySummary(props.locale())?.availableActions || []).find((action) => (
      DIRECT_PIXEL_WORLD_NEXT_MOVE_KINDS.has(action?.actionId)
      && (action.targetAgentId ?? action.target_agent_id ?? null) === (surface().next_action.target_agent_id ?? null)
      && action?.label === surface().next_action.label
      && !action?.disabledReason
    ))
    : null);
  const gameplay = () => core.buildGameplaySummary(props.locale());
  const nextMoveDisabledReason = () => pixelWorldNextMoveDisabledReason(directNextMoveAction(), gameplay(), props.locale());
  const nextMovePending = () => pixelWorldNextMovePending(directNextMoveAction(), gameplay());
  const openGameplayDetails = () => {
    if (!nextMoveRoutesToGameplayDetails()) {
      return;
    }
    const details = document.getElementById("viewer-gameplay-details");
    if (details) {
      details.open = true;
    }
  };
  const activateNextMove = (event) => {
    event?.preventDefault?.();
    event?.stopPropagation?.();
    if (nextMoveDisabledReason()) {
      return;
    }
    openGameplayDetails();
    const action = directNextMoveAction();
    if (action) {
      core.sendGameplayAction(action);
    } else if (nextMoveHref().startsWith("#")) {
      window.location.hash = nextMoveHref();
    }
  };
  const isActiveAgentSelected = () => Boolean(activeAgentId() && props.renderState()?.selection?.kind === "agent" && props.renderState()?.selection?.id === activeAgentId());
  return (
    <Show when={surface()}>
      <div id="viewer-decision-area" class="pixel-world-decision-area" data-viewer-decision-area="true" data-decision-collapsed={decisionCollapsed() ? "true" : "false"}>
        <div class="pixel-world-command-strip" data-viewer-overlay="next-move" data-active-agent={activeAgentId()} data-leverage-state={surface().player_leverage.state}>
        <div
          class="pixel-world-command-cell pixel-world-command-cell--next pixel-world-shell-region pixel-world-shell-region--primary"
          data-shell-region="next-move-primary"
          data-next-move-route={nextMoveRoute()}
          data-execute-kind={surface().next_action.execute_kind || "none"}
          data-blocker-present={playerBlockerLabel() ? "true" : "false"}
        >
          <div class="pixel-world-command-cell__header">
            <div class="pixel-world-command-cell__label">{tr(props.locale(), "下一步", "Next Move")}</div>
            <Show when={playerBlockerLabel()}>
              <span class="pixel-world-command-cell__blocker-chip">{`${tr(props.locale(), "阻塞", "Blocker")}: ${playerBlockerLabel()}`}</span>
            </Show>
          </div>
          <div class="pixel-world-command-cell__value">{surface().next_action.label}</div>
          <Show when={surface().next_action.detail}>
            <div class="pixel-world-command-cell__detail">{surface().next_action.detail}</div>
          </Show>
          <a
            class="pixel-world-command-cell__action"
            data-primary-action="true"
            href={nextMoveHref()}
            aria-label={`${tr(props.locale(), "下一步", "Next Move")}: ${surface().next_action.label}`}
            aria-disabled={nextMoveDisabledReason() ? "true" : undefined}
            aria-busy={nextMovePending() ? "true" : "false"}
            aria-live="polite"
            tabIndex={nextMoveDisabledReason() ? -1 : undefined}
            onClick={activateNextMove}
          >
            {directNextMoveAction()
              ? surface().next_action.label
              : nextMoveRoutesToGameplayDetails()
                ? tr(props.locale(), "打开玩法明细", "Open Gameplay Details")
              : tr(props.locale(), "去指挥面板", "Go to Command")}
          </a>
          <Show when={nextMovePending() || (props.focusMode?.() && surface().action_receipt?.present)}>
            <div class="pixel-world-command-cell__feedback" data-primary-action-feedback="true" aria-live="polite">
              {nextMovePending()
                ? tr(props.locale(), "动作已提交，等待世界确认。", "Action submitted; waiting for world confirmation.")
                : surface().action_receipt?.title}
            </div>
          </Show>
        </div>
        <div class="pixel-world-command-cell pixel-world-shell-region pixel-world-shell-region--supporting" data-shell-region="supporting-context">
          <div class="pixel-world-shell-context-group pixel-world-shell-context-group--objective">
            <div class="pixel-world-command-cell__label">{tr(props.locale(), "目标", "Objective")}</div>
            <div class="pixel-world-command-cell__value">{surface().objective.title}</div><PixelWorldObjectiveProgressMeter locale={props.locale} objective={() => surface().objective} /><div class="pixel-world-command-cell__detail">{surface().objective.detail}</div>
          </div>
          <div class="pixel-world-shell-context-group pixel-world-shell-context-group--leverage">
            <div class="pixel-world-command-cell__label">{tr(props.locale(), "玩家杠杆", "Player Leverage")}</div>
            <div class="pixel-world-command-cell__value">{pixelWorldReadableEntityText(surface().player_leverage.summary, props.renderState(), core.isLocaleZh(props.locale()))}</div><div class="pixel-world-command-cell__detail">{formatReadableAgencyActionLabel(surface().player_leverage.label, props.locale())}</div>
            <div class={`pixel-world-shell-context-group__agent${isActiveAgentSelected() ? " sr-only" : ""}`} data-selected-agent-label={activeAgentLabel()}><span class="pixel-world-command-cell__label">{tr(props.locale(), "主控行动体", "Selected Agent")}</span><strong>{activeAgentLabel()}</strong></div>
          </div>
        </div>
        </div>
        <Show when={!props.focusMode?.()}><PixelWorldActionReceipt id="viewer-action-receipt" locale={props.locale} surface={surface} agents={() => props.renderState().agents} selection={() => props.renderState().selection} /></Show>
        <div class="pixel-world-readout badge-row" aria-label={tr(props.locale(), "世界连接与动态新鲜度", "World connection and feed freshness")}>
          <span class={worldConnection().className} data-world-connection-status={worldConnection().state}>{worldConnection().label}</span>
          <span class={feedFreshness().className} data-world-feed-readout-status={readoutFeedStatus()}>{feedFreshness().label}</span>
          <Show when={surface().world_read.tick !== null && surface().world_read.tick !== undefined}>
            <span class="badge badge--accent" data-world-tick={String(surface().world_read.tick)}>{core.isLocaleZh(props.locale()) ? `世界 Tick ${surface().world_read.tick}` : `tick=${surface().world_read.tick}`}</span>
          </Show>
          <span class={surface().world_read.agents !== (props.renderState().agents?.length ?? -1) ? "badge badge--accent" : "sr-only"}>{core.isLocaleZh(props.locale()) ? `总行动体 ${surface().world_read.agents}` : `agents=${surface().world_read.agents}`}</span>
          <button type="button" class="pixel-world-decision-collapse-btn" data-testid="pixel-world-decision-collapse-toggle" aria-expanded={decisionCollapsed() ? "false" : "true"} onClick={() => setDecisionCollapsed((prev) => !prev)}>
            {decisionCollapsed() ? tr(props.locale(), "展开简报 ▴", "Expand ▴") : tr(props.locale(), "收起简报 ▾", "Compact ▾")}
          </button>
        </div>
        <PixelWorldSparseSceneGuidance locale={props.locale} renderState={props.renderState} />
        <PixelWorldCanvasLegend locale={props.locale} renderState={props.renderState} activeFilter={props.legendFilter} onChangeFilter={props.onChangeLegendFilter} />
      </div>
    </Show>
  );
}
function PixelWorldFocusHud(props) {
  const surface = () => props.renderState().commercial_surface;
  const closeMoreControls = (event) => {
    event?.currentTarget?.closest?.("details")?.removeAttribute("open");
  };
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
        <div class="pixel-world-focus-controls" aria-label={tr(props.locale(), "电影视图控制", "Cinematic controls")}>
          <Show when={props.legendFilter?.()}>
            <button type="button" class="pixel-world-focus-control pixel-world-focus-control--filter" data-testid="pixel-world-focus-legend-reset" onClick={() => props.onClearLegendFilter?.()}>
              {tr(props.locale(), "✕ 全部图层", "✕ All Layers")}
            </button>
          </Show>
          <button type="button" class="pixel-world-focus-control pixel-world-focus-control--primary" aria-expanded={props.commandOpen?.() ? "true" : "false"} onClick={props.onOpenCommand}>{tr(props.locale(), "命令与目标", "Command & Target")}</button>
          <button id="viewer-focus-exit" type="button" class="pixel-world-focus-control pixel-world-focus-control--quiet" onClick={props.onExit}>{tr(props.locale(), "退出电影视图", "Exit Cinematic")}</button>
          <details class="pixel-world-focus-more-controls">
            <summary>{tr(props.locale(), "更多控制", "More controls")}</summary>
            <button type="button" class="pixel-world-focus-control pixel-world-focus-control--secondary" aria-expanded={props.diagnosticsOpen?.() ? "true" : "false"} onClick={(event) => { closeMoreControls(event); props.onOpenDiagnostics(event); }}>{tr(props.locale(), "世界状态", "World Status")}</button>
            <button type="button" class="pixel-world-focus-control pixel-world-focus-control--secondary" onClick={(event) => { closeMoreControls(event); props.onToggleMaximized(event); }}>{props.maximized() ? tr(props.locale(), "还原布局", "Restore Layout") : tr(props.locale(), "最大化", "Maximize")}</button>
          </details>
        </div>
      </div>
    </Show>
  );
}
function PixelWorldFocusCinematicBanner(props) {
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
function shouldShowFocusCinematic(renderState) {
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
export function PixelWorldHost(props) {
  const locale = () => props.locale ?? core.state.uiLocale;
  const visualFixtureName = installPixelWorldVisualFixtureHook();
  const rendererRoute = resolvePixelWorldRendererRoute();
  const [coreRevision, setCoreRevision] = createSignal(0);
  const [worldRevision, setWorldRevision] = createSignal(0);
  const [legendFilter, setLegendFilter] = createSignal(null);
  const [densityMode, setDensityMode] = createSignal("auto");
  const spatial = createPixelWorldSpatialController({core,enabled:()=>core.state.viewerProtocol?.capabilities?.includes("world_view"),
    getLocale:locale,getRenderState:()=>rustRenderState()});
  if (pixelWorldTestApiEnabled()) {
    const readRetention = (expectedSourceCut, measure = true) => spatial.readStatistics(expectedSourceCut, measure);
    window.__OASIS7_WORLD_VIEW_RETENTION__ = readRetention;
    onCleanup(() => {
      if (window.__OASIS7_WORLD_VIEW_RETENTION__ === readRetention) delete window.__OASIS7_WORLD_VIEW_RETENTION__;
    });
  }
  const selectedEntity = createPixelWorldHostSelection(coreRevision, spatial);
  const worldViewState = spatial.state, navigation = spatial.navigation;
  const spatialSupported = () => {
    coreRevision();
    return core.state.viewerProtocol?.capabilities?.includes("world_view");
  };
  const renderInput = createMemo(() => {
    worldRevision();
    const spatialState = worldViewState();
    const currentLocale = locale();
    const currentSelection = spatial.selection();
    const currentNavigation = navigation();
    const activeLegendFilter = legendFilter();
    const activeDensityMode = densityMode();
    try { return untrack(() => {
      const baseInput = buildPixelWorldRenderInput(currentLocale);
      const extraPresentation = {
        ...(activeLegendFilter ? { legend_filter: activeLegendFilter } : {}),
        ...(activeDensityMode && activeDensityMode !== "auto" ? { density_mode: activeDensityMode } : {}),
      };
      return projectPixelWorldRenderInput({...baseInput,
        presentation: { ...baseInput.presentation, ...extraPresentation },
        ...(spatialState.view ? {worldView:spatialState.view,worldViewStale:spatialState.stale} : {}),
        ...(currentSelection ? {selectedKind:currentSelection.kind,selectedId:currentSelection.id} : {}),
        navigation:currentNavigation});
    });
    } catch (error) {
      return {fatal:{code:"pixel_world_display_capacity",message:String(error?.message || error)}};
    }
  });
  const scopeGuard = createPixelWorldScopeGuard(core.state);
  const [retainedSurface, setRetainedSurface] = createSignal(null);
  const [rustRenderState, setRustRenderState] = createSignal(null);
  const [resourceStage, setResourceStage] = createSignal("descriptor");
  const renderState = () => rustRenderState();
  const visualState = () => pixelWorldVisualState(renderState());
  const [rendererStatus, setRendererStatus, rendererFatal, setRendererFatal, runtimeSource, setRuntimeSource] = createPixelWorldRendererRouteSignals(rendererRoute, createSignal);
  const [rendererBackend, setRendererBackend] = createSignal(null);
  const [hoverSelection, setHoverSelection] = createSignal(null);
  const [cameraState, setCameraState] = createSignal(null);
  const [baselineCamera, setBaselineCamera] = createSignal(null);
  let userAdjustedCamera = false;
  let resetCameraGeneration = 0;
  let pendingResetOverviewGeneration = 0;
  const lockBaselineBeforeManualCamera = () => {
    if (!baselineCamera()) setBaselineCamera(cameraState() || { zoom: 1, pan_x_px: 0, pan_y_px: 0 });
    userAdjustedCamera = true;
    pendingResetOverviewGeneration = 0;
  };
  const cameraModified = () => {
    const current = cameraState();
    if (!current) return false;
    const base = baselineCamera() || { zoom: 1, pan_x_px: 0, pan_y_px: 0 };
    return Math.abs((Number(current.zoom) || 1) - (Number(base.zoom) || 1)) > 0.01
      || Math.hypot((Number(current.pan_x_px) || 0) - (Number(base.pan_x_px) || 0), (Number(current.pan_y_px) || 0) - (Number(base.pan_y_px) || 0)) > 1;
  };
  const [renderDtoOpen, setRenderDtoOpen] = createSignal(false);
  const [focusMode, setFocusMode] = createSignal(pixelWorldFocusUiSessionState.focusMode);
  const [commandDrawerOpen, setCommandDrawerOpen] = createSignal(pixelWorldFocusUiSessionState.commandDrawerOpen);
  const [diagnosticsDrawerOpen, setDiagnosticsDrawerOpen] = createSignal(pixelWorldFocusUiSessionState.diagnosticsDrawerOpen);
  const [maximized, setMaximized] = createSignal(pixelWorldFocusUiSessionState.maximized);
  installPixelWorldRenderDtoProbe(visualFixtureName, renderState, onCleanup);
  const visualOverlayEnabled = () => {
    coreRevision();
    return Boolean(visualFixtureName || document.body?.getAttribute("data-viewer-visual-fixture"));
  };
  const hoveredHotspot = () => {
    const hover = hoverSelection();
    if (hover?.kind !== "hotspot") {
      return null;
    }
    return visualState().visualHotspots.find((hotspot) => hotspot.id === hover.id) || null;
  };
  function setPersistentFocusMode(next) {
    pixelWorldFocusUiSessionState.focusMode = next;
    setFocusMode(next);
  }
  function setPersistentCommandDrawerOpen(next) {
    pixelWorldFocusUiSessionState.commandDrawerOpen = next;
    setCommandDrawerOpen(next);
  }
  function setPersistentDiagnosticsDrawerOpen(next) {
    pixelWorldFocusUiSessionState.diagnosticsDrawerOpen = next;
    setDiagnosticsDrawerOpen(next);
  }
  function setPersistentMaximized(next) {
    pixelWorldFocusUiSessionState.maximized = next;
    setMaximized(next);
  }
  function toggleMaximized() {
    setPersistentMaximized(!maximized());
    queueMicrotask(() => {
      const anchor = document.getElementById("viewer-focus-maximize")
        || document.querySelector(".pixel-world-focus-more-controls > summary");
      anchor?.focus?.();
    });
  }
  const focusController = createPixelWorldFocusController({
    focusMode,
    commandDrawerOpen,
    diagnosticsDrawerOpen,
    setFocusMode: setPersistentFocusMode,
    setCommandDrawerOpen: setPersistentCommandDrawerOpen,
    setDiagnosticsDrawerOpen: setPersistentDiagnosticsDrawerOpen,
    setMaximized: setPersistentMaximized,
  });
  const adapter = createMemo(() => createPixelWorldHostAdapter({
    onResourceStage: setResourceStage,
    onNavigationResult(event) {
      spatial.navigationResult(event);
      if (pendingResetOverviewGeneration > 0 && pendingResetOverviewGeneration === resetCameraGeneration && !userAdjustedCamera) {
        const expectedGen = pendingResetOverviewGeneration;
        pendingResetOverviewGeneration = 0;
        if (event?.status !== "applied") {
          queueMicrotask(() => { if (expectedGen === resetCameraGeneration && !userAdjustedCamera) adapter().fitWorldBounds(); });
        }
      }
    },
    onFirstFramePresented: (event) => runtimeController.onFirstFramePresented(event),
    onSelectEntity(selection) {
      if (["site_beacon", "spatial_crisis"].includes(selection?.kind)) core.applySelection?.(selection);
      const applied = spatial.selectPresented(selection);
      if (isPixelWorldFacilityKind(applied?.kind) || ["site_beacon", "spatial_crisis", "industry_aggregate", "world_event"].includes(applied?.kind)) {
        if (focusMode()) focusController.openCommandDrawer();
        else focusViewerPanel("viewer-details-panel");
      }
    },
    onHoverEntity(selection) {
      setHoverSelection(selection);
    },
    onFatal(fatal, nextCameraState) {
      if (nextCameraState) {
        if (!baselineCamera() || !userAdjustedCamera) setBaselineCamera(nextCameraState);
        setCameraState(nextCameraState);
        spatial.cameraChanged(nextCameraState);
        untrack(() => core.updatePixelWorldRuntimeMeta({ runtimeStatus: rendererStatus(), runtimeSource: runtimeSource(), runtimeModuleUrl: adapter().runtimeModuleUrl(), camera: nextCameraState, fatal: rendererFatal() }));
        return;
      }
      setRetainedSurface(previous => untrack(renderState)?.commercial_surface || previous);
      runtimeController.bumpGeneration();
      adapter().unmount();
      userAdjustedCamera = false;
      setHoverSelection(null); setBaselineCamera(null); setCameraState(null);
      const detachedCode = fatal?.code === "pixel_world_renderer_mount_missing_canvas" || fatal?.code === "pixel_world_renderer_canvas_detached";
      setRendererFatal(fatal); setRendererStatus("unavailable"); setRendererBackend(null);
      setRuntimeSource(fatal?.code === "pixel_world_webgl2_unavailable" ? "surface_unavailable" : detachedCode ? "detached" : runtimeSource());
      setRustRenderState(null); spatial.present(null, null);
      untrack(() => core.updatePixelWorldRuntimeMeta({ runtimeStatus: "unavailable", runtimeSource: runtimeSource(), runtimeModuleUrl: adapter().runtimeModuleUrl(), camera: null, fatal }));
      // Scope invalidation clears display data while the transport stays live.
      if (fatal?.code !== "pixel_world_scope_changed") {
        core.reportFatalError(fatal.message, "pixel_world_host");
      }
    },
  }));
  const runtimeController = createPixelWorldHostRuntimeController({
    adapter, spatial, scopeGuard, worldViewState, renderInput, rendererRoute,
    visualFixtureName, focusController, rendererStatus, setRendererStatus,
    rendererFatal, setRendererFatal, runtimeSource, setRuntimeSource, setRendererBackend,
    cameraState, setCameraState, setRetainedSurface, setRustRenderState,
    setWorldRevision, setCoreRevision, hoverSelection, hoveredHotspot,
    onScopeChangedReset: () => setLegendFilter(null),
  });
  const { rendererNeedsReload, requestReadyMode } = runtimeController;
  const rendererReloadLabel = () => tr(locale(), "重新加载页面恢复图形", "Reload page to restore graphics");
  const stageFallback = () => describePixelWorldStageFallback({ locale: locale(), rendererStatus: rendererStatus(), rendererFatal: rendererFatal(), rendererNeedsReload: rendererNeedsReload(), rendererReloadLabel: rendererReloadLabel(), resourceStage: resourceStage() });
  function simulateFatal() {
    adapter().simulateFatal("simulated embedded renderer fatal");
  }
  function handleZoomIn() {
    lockBaselineBeforeManualCamera();
    spatial.pauseFollow();
    adapter().zoomIn();
  }
  function handleZoomOut() {
    lockBaselineBeforeManualCamera();
    spatial.pauseFollow();
    adapter().zoomOut();
  }
  function handleResetCamera() {
    const generation = ++resetCameraGeneration;
    pendingResetOverviewGeneration = 0;
    userAdjustedCamera = false;
    setBaselineCamera(null);
    spatial.pauseFollow();
    if (spatialSupported()) {
      void Promise.resolve(spatial.query({})).catch(() => null).then((view) => {
        if (generation !== resetCameraGeneration || userAdjustedCamera) return;
        if (view) {
          pendingResetOverviewGeneration = generation;
          spatial.overview();
          if (spatial.overviewStatus?.() !== "unavailable") return;
          pendingResetOverviewGeneration = 0;
        }
        adapter().fitWorldBounds();
      });
      return;
    }
    adapter().resetCamera();
  }
  let detachManualCameraCanvas = null;
  function handleCanvasMount(canvas) {
    detachManualCameraCanvas?.();
    detachManualCameraCanvas = null;
    if (canvas) {
      let dragOrigin = null;
      const clearOrigin = () => { dragOrigin = null; };
      const onDown = (e) => { dragOrigin = { id: e.pointerId, x: e.clientX, y: e.clientY }; };
      const onMove = (e) => { if (dragOrigin && dragOrigin.id === e.pointerId && Math.hypot(e.clientX - dragOrigin.x, e.clientY - dragOrigin.y) > 4) { dragOrigin = null; lockBaselineBeforeManualCamera(); } };
      const onDbl = () => { if (hoverSelection() && hoverSelection().kind !== "hotspot") { lockBaselineBeforeManualCamera(); spatial.pauseFollow(); } };
      const pairs = [["wheel", lockBaselineBeforeManualCamera], ["pointerdown", onDown], ["pointermove", onMove], ["pointerup", clearOrigin], ["pointercancel", clearOrigin], ["lostpointercapture", clearOrigin], ["dblclick", onDbl]];
      for (const [ev, fn] of pairs) canvas.addEventListener(ev, fn, { passive: true });
      detachManualCameraCanvas = () => { for (const [ev, fn] of pairs) canvas.removeEventListener(ev, fn, { passive: true }); };
    }
    runtimeController.onCanvasMount(canvas);
  }
  onMount(() => {
    runtimeController.mountRuntimeLifecycle(onCleanup);
    const onPanToEntity = (ev) => {
      const detail = ev?.detail;
      if (!detail) return;
      if (!detail.pos && detail.kind && detail.id) {
        lockBaselineBeforeManualCamera(); spatial.pauseFollow(); adapter().centerOnSelection(detail);
        return;
      }
      const bounds = renderState()?.world_bounds;
      if (!detail.pos || !bounds) return;
      const bw = Math.max(1, Number(bounds.width_cm ?? bounds.widthCm) || 1), bd = Math.max(1, Number(bounds.depth_cm ?? bounds.depthCm) || 1);
      lockBaselineBeforeManualCamera(); spatial.pauseFollow();
      adapter().panToRatio(Math.min(1, Math.max(0, Number(detail.pos.x_cm) / bw)), Math.min(1, Math.max(0, Number(detail.pos.y_cm) / bd)));
      if (detail.ref?.kind && detail.ref?.id) adapter().simulateSelect(detail.ref);
    };
    const onLegendFilter = (ev) => {
      const next = typeof ev?.detail?.layer === "string" && ev.detail.layer.trim() ? ev.detail.layer.trim() : null;
      setLegendFilter(next === "all" ? null : next);
    };
    const onDensityMode = (ev) => {
      const rawMode = typeof ev?.detail?.mode === "string" ? ev.detail.mode.trim().toLowerCase() : "auto";
      setDensityMode(rawMode === "clean" || rawMode === "rich" ? rawMode : "auto");
    };
    window.addEventListener("oasis7:pixel-world-pan-to-entity", onPanToEntity);
    window.addEventListener("oasis7:pixel-world-legend-filter", onLegendFilter);
    window.addEventListener("oasis7:pixel-world-density-mode", onDensityMode);
    onCleanup(() => {
      detachManualCameraCanvas?.(); detachManualCameraCanvas = null;
      window.removeEventListener("oasis7:pixel-world-pan-to-entity", onPanToEntity);
      window.removeEventListener("oasis7:pixel-world-legend-filter", onLegendFilter);
      window.removeEventListener("oasis7:pixel-world-density-mode", onDensityMode);
    });
  });
  if (props.onAdmissionSurface) {
    // Report readiness from the same controller that authorizes map selection.
    const surface = {
      failed: () => rendererStatus() === "unavailable" && rendererFatal()?.code !== "pixel_world_scope_changed",
      presents: (world, id) => !visualFixtureName && rendererStatus() === "ready"
        && !rendererFatal() && spatial.presentsAgent(world, id),
      focus: id => spatial.selectPresented({ kind: "agent", id })?.id === id,
    };
    createEffect(() => {
      spatial.presentationRevision(); rendererStatus(); rendererFatal();
      untrack(() => props.onAdmissionSurface(surface));
    });
    onCleanup(() => props.onAdmissionSurface(null));
  }
  createEffect(() => {
    const active = focusMode();
    const pure = active && maximized();
    document.body.classList.toggle("pixel-world-focus-active", active);
    document.body.classList.toggle("pixel-world-focus-maximized", pure);
    window.dispatchEvent(new CustomEvent("oasis7:pixel-world-cinematic-state", { detail: { active, maximized: pure } }));
  });
  createEffect(() => {
    const fatalCode = rendererFatal()?.code;
    if (focusMode() && rendererStatus() === "unavailable" && fatalCode && fatalCode !== "pixel_world_scope_changed") {
      untrack(() => focusController.exitFocusMode());
    }
  });
  const unregisterSpatialInspection = registerPixelWorldSpatialInspection(() => ({
    selection: spatial.selection(), renderState: renderState(), worldView: worldViewState()?.view || null, worldViewStale: Boolean(worldViewState()?.stale),
    clearOverlay: () => { spatial.clearOverlaySelection?.(); notifyPixelWorldSpatialInspectionChanged(); },
    locate: (ref) => { lockBaselineBeforeManualCamera(); spatial.pauseFollow(); spatial.locate?.(ref); adapter().centerOnSelection(ref); },
    drilldown: (agg) => spatial.drilldown?.(agg), eventFeed: (ev) => spatial.eventFeed?.(ev),
  }));
  createEffect(() => { spatial.selection(); renderState(); worldViewState(); notifyPixelWorldSpatialInspectionChanged(); });
  onCleanup(() => {
    unregisterSpatialInspection();
    document.body.classList.remove("pixel-world-focus-active");
    document.body.classList.remove("pixel-world-focus-maximized");
    runtimeController.dispose();
  });
  const handleClearSelection = () => { setHoverSelection(null); spatial.clearSelection?.(); core.clearSelection?.(); setCoreRevision((n) => n + 1); setWorldRevision((n) => n + 1); };
  createEffect(() => { const rs = renderState(), sel = rs?.selection; if (rs && sel && (sel.kind === "site_beacon" || sel.kind === "spatial_crisis") && selectedEntity()?.kind === sel.kind && selectedEntity()?.id === sel.id && isSelectionStaleAgainstWorld(sel, rs)) untrack(handleClearSelection); });
  createEffect(() => {
    locale(); legendFilter(); densityMode(); worldViewState(); navigation(); spatial.selection();
    untrack(() => runtimeController.scheduleIfMountedReady());
  });
  return (
    <div
      class={`pixel-world-host stack ${focusMode() ? "pixel-world-host--focus" : ""} ${focusMode() && maximized() ? "pixel-world-host--focus-maximized" : ""}`}
      data-viewer-overlay="world-hud"
      data-world-focus={focusMode() ? "true" : "false"}
      data-world-focus-maximized={focusMode() && maximized() ? "true" : "false"}
      data-visual-fixture={visualFixtureName || ""}
      data-focus-comparable={shouldShowFocusCinematic(renderState()) ? "false" : "true"}
    >
      <Show when={!focusMode() || !maximized()}>
        <div class="pixel-world-host__summary">
          <div class="pixel-world-host__summary-copy">
            <div class="pixel-world-host__headline">
              {tr(locale(), "世界指挥棋盘", "World Command Board")}
            </div>
            <div class="feedback-detail">
              {renderState()?.commercial_surface?.objective?.detail
                || tr(locale(), "等待 Rust bridge 生成世界显示状态。", "Waiting for the Rust bridge to derive the world display state.")}
            </div>
          </div>
        </div>
      </Show>
      <Show when={spatialSupported()}><details class="pixel-world-exploration-disclosure">
        <summary>
          <span>{tr(locale(), "探索世界", "Explore world")}</span>
          <Show when={spatial.state()?.view?.entities?.length}>{(count) => <span class="pixel-world-exploration-disclosure__count" data-testid="exploration-entity-count">{count()}</span>}</Show>
        </summary>
        <PixelWorldSpatialExplorer controller={spatial} locale={locale()} /></details></Show>
      <div
        class="pixel-world-focus-entry"
        data-viewer-overlay="cinematic-entry"
        hidden={focusMode()}
      >
          <div id="pixel-world-focus-entry-hint" class="pixel-world-focus-entry__hint">
            {tr(locale(), "拖动、缩放并检查世界", "Pan, zoom, and inspect the world")}
          </div>
          <button
            type="button"
            class="pixel-world-focus-entry__button"
            disabled={!renderState()}
            onClick={focusController.enterFocusMode}
            aria-pressed="false"
            aria-describedby={rendererStatus() === "unavailable" ? PIXEL_WORLD_RENDERER_UNAVAILABLE_MESSAGE_ID : "pixel-world-focus-entry-hint"}
          >
            {rendererStatus() === "unavailable"
              ? tr(locale(), "电影视图（当前不可用）", "Cinematic View (unavailable)")
              : tr(locale(), "电影视图", "Cinematic View")}
          </button>
      </div>
      <Show when={focusMode() && renderState()}>
        <Show when={!maximized() && shouldShowFocusCinematic(renderState())}><PixelWorldFocusCinematicBanner locale={locale} renderState={renderState} /></Show>
        <PixelWorldFocusHud locale={locale} renderState={renderState} legendFilter={legendFilter} onClearLegendFilter={() => setLegendFilter(null)} commandOpen={commandDrawerOpen} diagnosticsOpen={diagnosticsDrawerOpen} onExit={focusController.exitFocusMode} onOpenCommand={focusController.toggleCommandDrawer} onOpenDiagnostics={focusController.toggleDiagnosticsDrawer} onToggleMaximized={toggleMaximized} maximized={maximized} />
        <Show when={!maximized()}>
          <PixelWorldFocusRail locale={locale} renderState={renderState} />
          <PixelWorldFocusMinimapCard locale={locale} renderState={renderState} cameraState={cameraState} onPanToRatio={(rx, ry) => { lockBaselineBeforeManualCamera(); spatial.pauseFollow(); adapter().panToRatio(rx, ry); }} onSelect={(selection) => adapter().simulateSelect(selection)} variant="immersive" />
        </Show>
      </Show>
      <Show when={renderState()}>
        <PixelWorldCommercialHud locale={locale} renderState={renderState} focusMode={focusMode} legendFilter={legendFilter} onChangeLegendFilter={setLegendFilter} />
      </Show>
      <Show when={rendererStatus() !== "unavailable"}>
        <PixelWorldCanvasRenderer
          locale={locale} rendererStatus={rendererStatus}
          rendererProjection={() => runtimeSource() === 'wasm_bindgen_runtime' && cameraState() !== null}
          cameraState={cameraState} cameraModified={cameraModified}
          densityMode={densityMode} onChangeDensityMode={setDensityMode}
          focusMode={focusMode} maximized={() => focusMode() && maximized()}
          onTogglePureTheater={toggleMaximized}
          onDirectorShot={(kind) => { lockBaselineBeforeManualCamera(); spatial.pauseFollow(); adapter().frameCinematicShot?.(kind); }}
          onZoomIn={handleZoomIn}
          onZoomOut={handleZoomOut}
          onResetCamera={handleResetCamera}
          onSetZoom={(z) => { lockBaselineBeforeManualCamera(); spatial.pauseFollow(); adapter().setZoom(z); }}
          onFitWorld={() => { lockBaselineBeforeManualCamera(); spatial.pauseFollow(); adapter().fitWorldBounds(); }}
          onPanToRatio={(rx, ry) => { lockBaselineBeforeManualCamera(); spatial.pauseFollow(); adapter().panToRatio(rx, ry); }}
          onCenterSelection={(selection) => { lockBaselineBeforeManualCamera(); spatial.pauseFollow(); adapter().centerOnSelection(selection); }}
          onZoomInspectSelection={(selection) => { lockBaselineBeforeManualCamera(); spatial.pauseFollow(); adapter().zoomInspectSelection(selection); }}
          renderInput={renderInput}
          renderState={renderState}
          selection={selectedEntity}
          selectionStatus={spatial.selectionStatus}
          selectionFeedback={spatial.selectionFeedback}
          hoveredEntity={hoverSelection}
          visualOverlayEnabled={visualOverlayEnabled}
          onSelect={(selection) => adapter().simulateSelect(selection)}
          onHover={(selection) => adapter().simulateHover(selection)}
          hoveredHotspot={hoveredHotspot}
          onFatal={(message) => adapter().simulateFatal(message)}
          onClearSelection={handleClearSelection}
          onInspectSelection={() => focusMode() ? focusController.openCommandDrawer() : focusViewerPanel("viewer-details-panel")}
          onCanvasMount={handleCanvasMount}
          onCanvasCleanup={(canvas) => runtimeController.onCanvasCleanup(canvas)}
          onCanvasDetach={(canvas) => runtimeController.onCanvasDetach(canvas)}
        />
      </Show>
      <Show when={focusMode() && !renderState()}>
        <div class="pixel-world-focus-controls" aria-label={tr(locale(), "电影视图控制", "Cinematic controls")}>
          <button id="viewer-focus-exit" type="button" class="pixel-world-focus-control pixel-world-focus-control--quiet" onClick={focusController.exitFocusMode}>{tr(locale(), "退出电影视图", "Exit Cinematic")}</button>
        </div>
      </Show>
      <Show when={!renderState()}>
        <div
          id={rendererStatus() === "unavailable" ? PIXEL_WORLD_RENDERER_UNAVAILABLE_MESSAGE_ID : undefined}
          class="empty pixel-world-render-unavailable"
          data-viewer-overlay="renderer-unavailable"
          data-renderer-state={rendererStatus()}
          data-renderer-tone={stageFallback().tone}
        >
          <Show when={retainedSurface()}>{(surface) => <>
            <p>{surface().objective?.title}</p><p>{surface().objective?.detail}</p>
            <PixelWorldActionReceipt locale={locale} surface={surface} />
          </>}</Show>
          <div class="pixel-world-render-unavailable__header"><span class={`pixel-world-render-unavailable__badge pixel-world-render-unavailable__badge--${stageFallback().tone}`}>{stageFallback().badge}</span></div>
          {rendererStatus() === "unavailable" ? <><div class="pixel-world-render-unavailable__title">{stageFallback().title}</div><Show when={stageFallback().detail}><div class="pixel-world-render-unavailable__detail">{stageFallback().detail}</div></Show><Show when={settledLandmarkSummaryFromStage(renderState(), renderInput(), locale())}>{(summary) => <div class="pixel-world-render-unavailable__detail" data-testid="pixel-world-landmark-fallback-summary">{summary()}</div>}</Show><div class="pixel-world-render-unavailable__actions"><Show when={stageFallback().tone === "degraded"}><a class="pixel-world-render-unavailable__action-link" data-testid="pixel-world-degraded-open-targets" href="#viewer-targets-panel" onClick={(e) => { if (focusMode()) focusController.exitFocusMode(); focusViewerAnchor(e); }}>{stageFallback().targetsLabel}</a></Show><button type="button" class="pixel-world-render-unavailable__retry" onClick={requestReadyMode}>{stageFallback().retryLabel}</button></div></> : <><div class="pixel-world-render-unavailable__title" role="status" aria-live="polite" data-world-resource-stage={resourceStage()}>{stageFallback().resourceCopy}</div><div class="pixel-world-render-unavailable__detail">{stageFallback().derivingCopy}</div></>}
        </div>
      </Show>
      <Show when={focusMode() && renderState()?.commercial_surface}>
        <div class="pixel-world-focus-receipt">
          <PixelWorldActionReceipt
            class="pixel-world-action-receipt--focus-compact"
            locale={locale}
            surface={() => renderState().commercial_surface}
            agents={() => renderState()?.agents}
            selection={() => renderState()?.selection}
          />
        </div>
      </Show>
      <Show when={focusMode()}>
        <details
          id="viewer-focus-command-drawer"
          class="pixel-world-focus-drawer pixel-world-focus-drawer--command"
          open={commandDrawerOpen()}
          onToggle={(event) => {
            const open = event.currentTarget.open;
            if (open) {
              setPersistentCommandDrawerOpen(true);
            } else {
              focusController.closeCommandDrawer({ returnFocus: true });
            }
          }}
        >
          <summary class="pixel-world-focus-drawer__summary">
            <span>{tr(locale(), "命令与目标", "Command and Target")}</span>
            <button
              type="button"
              class="pixel-world-focus-drawer__close"
              data-testid="focus-command-drawer-close"
              aria-label={tr(locale(), "收起命令与目标抽屉", "Close command drawer")}
              onClick={(event) => {
                event.preventDefault();
                event.stopPropagation();
                focusController.closeCommandDrawer({ returnFocus: true });
              }}
            >
              {tr(locale(), "收起", "Close")}
            </button>
          </summary>
          <div class="pixel-world-focus-drawer__body">
            <PixelWorldFocusCommandSurface locale={locale} selection={selectedEntity} renderState={renderState} worldView={() => worldViewState()?.view || null} worldViewStale={() => Boolean(worldViewState()?.stale)} onLocate={(ref) => { lockBaselineBeforeManualCamera(); spatial.pauseFollow(); spatial.locate?.(ref); adapter().centerOnSelection(ref); }} onDrilldown={(agg) => spatial.drilldown?.(agg)} onEventFeed={(ev) => spatial.eventFeed?.(ev)} onSelect={(sel) => adapter().simulateSelect(sel)} onCloseDrawer={() => focusController.closeCommandDrawer({ returnFocus: true })} />
          </div>
        </details>
      </Show>
      <PixelWorldHostDiagnostics
        locale={locale} renderState={renderState} visualState={visualState}
        rendererStatus={rendererStatus} runtimeSource={runtimeSource} rendererBackend={rendererBackend} cameraState={cameraState}
        hoverSelection={hoverSelection} rendererFatal={rendererFatal}
        rendererNeedsReload={rendererNeedsReload} rendererReloadLabel={rendererReloadLabel}
        requestReadyMode={requestReadyMode} simulateFatal={simulateFatal}
        focusMode={focusMode} maximized={maximized} diagnosticsDrawerOpen={diagnosticsDrawerOpen}
        setPersistentDiagnosticsDrawerOpen={setPersistentDiagnosticsDrawerOpen}
        focusController={focusController} renderDtoOpen={renderDtoOpen} setRenderDtoOpen={setRenderDtoOpen}
      />
    </div>
  );
}
