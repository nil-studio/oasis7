import { tr } from "./viewer_i18n.js";
import { readSafeStorageItem, writeSafeStorageItem } from "./runtime_primitives/safe_storage_primitive.js";
import { For, Index, Show, createEffect, createSignal, onCleanup, onMount } from "solid-js";
import { resolveEffectiveSiteBeacons, resolveEffectiveSpatialCrises } from "./pixel_world_beacons_crises.js";
import { filterNonRedundantVisualHotspots } from "./pixel_world_redundancy_hygiene.js";
import * as core from "./domain_models/viewer_state_selectors.js";
import { pixelWorldEntityMarkerCode, pixelWorldReadableAgentLabel, pixelWorldReadableModuleLabel, pixelWorldSelectionMatches } from "./pixel_world_identity.js";
import { pixelWorldSparseScenePresentation } from "./pixel_world_presentation.js";
import {
  PIXEL_WORLD_HOTSPOT_TOUCH_TARGET_PX,
  normalizeLegendFilterLayer,
  observeCorePixelWorldCamera,
  projectWorldEntityPoint,
  readRetainedLegendFilter,
  retainLegendFilterConsumer,
  syncRetainedLegendFilter,
} from "./pixel_world_hotspot_projection.js";

const FRAGMENT_TERRAIN_PALETTE = {
  silicate_matrix: [126, 144, 99], iron_nickel_alloy: [176, 184, 196], water_ice: [125, 211, 252],
  hydrated_mineral: [96, 165, 250], carbonaceous_organic: [120, 113, 108], sulfide_ore: [202, 138, 4],
  rare_earth_oxide: [167, 139, 250], uranium_bearing_ore: [132, 204, 22], thorium_bearing_ore: [244, 114, 182],
  unknown: [148, 163, 184],
};

const COLOCATED_CLUSTER_RADIUS_PX = 24;
const AGENT_MARKER_OFFSETS = [[-18, -18], [18, -18], [-18, 18], [18, 18], [0, -30], [0, 30], [-30, 0], [30, 0], [-28, -28], [28, 28]];
const MODULE_MARKER_OFFSETS = [[0, 0], [-12, -12], [12, -12], [-12, 12], [12, 12], [-24, 0], [24, 0], [0, -24], [0, 24]];

function agentMarkerOffset(index) {
  return AGENT_MARKER_OFFSETS[index % AGENT_MARKER_OFFSETS.length] || [0, 0];
}
function moduleMarkerOffset(index) {
  return MODULE_MARKER_OFFSETS[index % MODULE_MARKER_OFFSETS.length] || [0, 0];
}
function clusterAnchorTag(pos, worldBounds, cameraState, stageSize) {
  if (!pos || !worldBounds) return undefined;
  const projected = projectWorldEntityPoint(pos, worldBounds, cameraState || { zoom: 1, pan_x_px: 0, pan_y_px: 0 }, stageSize);
  return projected ? `${Math.round(projected.anchorX)},${Math.round(projected.anchorY)}` : undefined;
}
function safeNumber(value, fallback = 0) { const number = Number(value); return Number.isFinite(number) ? number : fallback; }
function colorToCss(color, alpha = 0.36) {
  const [red, green, blue] = Array.isArray(color) ? color : FRAGMENT_TERRAIN_PALETTE.unknown;
  return `rgba(${red}, ${green}, ${blue}, ${alpha})`;
}
function clampRatio(value) { return Math.min(1, Math.max(0, Number(value) || 0)); }
export function toWorldPercentStyle(pos, worldBounds, fallbackStyle) {
  if (!pos || !worldBounds) return fallbackStyle;
  const point = worldPercentPoint(pos, worldBounds, 8, 10);
  return { left: `${point.x.toFixed(1)}%`, top: `${point.y.toFixed(1)}%` };
}
export function agentMarkerStyle(agent, index, worldBounds, cameraState = null, stageSize = undefined) {
  const offset = agentMarkerOffset(index);
  if (cameraState && agent?.pos && worldBounds) {
    const projected = projectWorldEntityPoint(agent.pos, worldBounds, cameraState, stageSize, offset);
    if (projected) return projected.style;
  }
  const base = toWorldPercentStyle(agent.pos, worldBounds, { left: `${18 + ((index % 5) * 15)}%`, top: `${14 + (Math.floor(index / 5) * 22)}%` });
  const [x, y] = offset;
  return { ...base, transform: `translate(${x}px, ${y}px)` };
}
export function moduleMarkerStyle(module, index, worldBounds, cameraState = null, stageSize = undefined) {
  const offset = moduleMarkerOffset(index);
  if (cameraState && module?.pos && worldBounds) {
    const projected = projectWorldEntityPoint(module.pos, worldBounds, cameraState, stageSize, offset);
    if (projected) return projected.style;
  }
  const base = toWorldPercentStyle(module.pos, worldBounds, { left: `${18 + ((index % 5) * 15)}%`, top: `${14 + (Math.floor(index / 5) * 22)}%` });
  const [x, y] = offset;
  return { ...base, transform: `translate(${x}px, ${y}px)` };
}
function locationMarkerStyle(location, index, worldBounds, cameraState = null, stageSize = undefined) {
  if (cameraState && location?.pos && worldBounds) {
    const projected = projectWorldEntityPoint(location.pos, worldBounds, cameraState, stageSize);
    if (projected) return { ...projected.style, opacity: location.marker_alpha };
  }
  return { ...toWorldPercentStyle(location?.pos, worldBounds, { left: `${12 + ((index % 4) * 21)}%`, top: `${18 + (Math.floor(index / 4) * 26)}%` }), opacity: location?.marker_alpha };
}
function worldPercentPoint(pos, worldBounds, fallbackX = 50, fallbackY = 50) {
  if (!pos || !worldBounds) return { x: fallbackX, y: fallbackY };
  return { x: 8 + (clampRatio(pos.x_cm / Math.max(1, worldBounds.width_cm)) * 84), y: 10 + (clampRatio(pos.y_cm / Math.max(1, worldBounds.depth_cm)) * 78) };
}
const FALLBACK_ROUTE_HEIGHT_TO_WIDTH_RATIO = 9 / 16;
export function routeStyle(link, worldBounds, index) {
  const fallbackFrom = { x: 14 + ((index % 5) * 15), y: 18 + (Math.floor(index / 5) * 14) };
  const fallbackTo = { x: fallbackFrom.x + 14, y: fallbackFrom.y + 8 };
  const from = worldPercentPoint(link.from, worldBounds, fallbackFrom.x, fallbackFrom.y);
  const to = worldPercentPoint(link.to, worldBounds, fallbackTo.x, fallbackTo.y);
  const deltaX = to.x - from.x; const deltaY = to.y - from.y;
  const scaledDeltaY = deltaY * FALLBACK_ROUTE_HEIGHT_TO_WIDTH_RATIO;
  const length = Math.max(4, Math.hypot(deltaX, scaledDeltaY));
  const angle = Math.atan2(scaledDeltaY, deltaX) * (180 / Math.PI);
  return { left: `${from.x.toFixed(1)}%`, top: `${from.y.toFixed(1)}%`, width: `${length.toFixed(1)}%`, opacity: `${0.32 + (clampRatio(link.emphasis ?? 0.72) * 0.38)}`, transform: `rotate(${angle.toFixed(1)}deg)`, "transform-origin": "0 50%" };
}
export function fragmentTerrainStyle(patch, worldBounds, index) {
  const sizePx = Math.max(12, Math.min(48, safeNumber(patch.footprint_cm, 1) / 840));
  return { ...toWorldPercentStyle(patch.pos, worldBounds, { left: `${12 + ((index % 6) * 13)}%`, top: `${16 + (Math.floor(index / 6) * 13)}%` }), width: `${sizePx.toFixed(1)}px`, height: `${sizePx.toFixed(1)}px`, "background-color": colorToCss(patch.color), transform: "translate(-50%, -50%)" };
}
export function routeWaypointStyle(link, worldBounds, index, stop) {
  const fallbackFrom = { x: 14 + ((index % 5) * 15), y: 18 + (Math.floor(index / 5) * 14) };
  const fallbackTo = { x: fallbackFrom.x + 14, y: fallbackFrom.y + 8 };
  const from = worldPercentPoint(link.from, worldBounds, fallbackFrom.x, fallbackFrom.y);
  const to = worldPercentPoint(link.to, worldBounds, fallbackTo.x, fallbackTo.y);
  const ratio = stop === "to" ? 1 : 0.52;
  return { left: `${(from.x + ((to.x - from.x) * ratio)).toFixed(1)}%`, top: `${(from.y + ((to.y - from.y) * ratio)).toFixed(1)}%` };
}
export function fieldValue(value, snakeName, camelName, fallback = undefined) {
  if (!value || typeof value !== "object") return fallback;
  if (value[snakeName] !== undefined) return value[snakeName];
  if (camelName && value[camelName] !== undefined) return value[camelName];
  return fallback;
}
const AUTHORITATIVE_LINK_KINDS = new Set([
  "agent_assignment", "route", "logistics", "logistics_route", "supply_route",
  "delivery_route", "resource_flow", "resource_transfer", "material_transfer", "material_transit",
]);
function hasCurrentRuntimeLinkAuthority(link) {
  const kind = String(fieldValue(link, "kind", "kind", "")).trim();
  return AUTHORITATIVE_LINK_KINDS.has(kind)
    && fieldValue(link, "status", "status", null) === "active"
    && fieldValue(link, "source_class", "sourceClass", null) === "runtime_projection"
    && fieldValue(link, "freshness", "freshness", null) === "current";
}
function explicitLinkEndpointIds(link) {
  if (!link || typeof link !== "object") return { agent: [], location: [] };
  const endpoint = (names) => names.map((name) => fieldValue(link, name, name.replace(/_([a-z])/g, (_, character) => character.toUpperCase()), null)).filter((value) => value != null && String(value).trim()).map((value) => String(value).trim());
  return {
    agent: endpoint(["agent_id", "source_agent_id", "target_agent_id", "from_agent_id", "to_agent_id"]),
    location: endpoint(["location_id", "source_location_id", "target_location_id", "from_location_id", "to_location_id"]),
  };
}
function hasCurrentRuntimeRelation(agent, expectedKind) {
  const envelope = [agent?.relation, agent?.assignment].find((candidate) => candidate && typeof candidate === "object");
  return fieldValue(envelope, "kind", "kind", null) === expectedKind
    && envelope?.status === "active"
    && envelope?.source_class === "runtime_projection"
    && envelope?.freshness === "current";
}
function linkReferencesSelection(link, selection, agents) {
  if (!selection?.id || !selection?.kind) return false;
  if (!hasCurrentRuntimeLinkAuthority(link)) return false;
  const endpointIds = explicitLinkEndpointIds(link);
  if ((selection.kind === "agent" ? endpointIds.agent : endpointIds.location).includes(String(selection.id))) return true;
  const linkKind = fieldValue(link, "kind", "kind", null);
  return agents.some((agent) => {
    const agentId = String(agent?.id || "").trim();
    const locationId = String(fieldValue(agent, "location_id", "locationId", "")).trim();
    if (!agentId || !locationId || !hasCurrentRuntimeRelation(agent, linkKind)) return false;
    if (link.id !== `link:${agentId}:${locationId}`) return false;
    return selection.kind === "agent" ? selection.id === agentId : selection.id === locationId;
  });
}
function terrainReferencesSelection(patch, selection) {
  return selection?.kind === "location" && String(fieldValue(patch, "location_id", "locationId", "")).trim() === String(selection.id);
}
export function arrayField(value, snakeName, camelName) {
  const candidate = fieldValue(value, snakeName, camelName, []);
  return Array.isArray(candidate) ? candidate : [];
}
function normalizeVisualEntity(entry) {
  if (!entry || typeof entry !== "object") return entry;
  return { ...entry, location_id: fieldValue(entry, "location_id", "locationId", null), marker_role: fieldValue(entry, "marker_role", "markerRole", null), marker_alpha: fieldValue(entry, "marker_alpha", "markerAlpha", undefined), position_source: fieldValue(entry, "position_source", "positionSource", null), dominant_compound: fieldValue(entry, "dominant_compound", "dominantCompound", undefined), footprint_cm: fieldValue(entry, "footprint_cm", "footprintCm", undefined), module_id: fieldValue(entry, "module_id", "moduleId", null), anchor: fieldValue(entry, "anchor", "anchor", null) };
}
export function pixelWorldVisualState(renderState) {
  const state = renderState || {};
  return { worldBounds: fieldValue(state, "world_bounds", "worldBounds", null), fragmentTerrain: arrayField(state, "fragment_terrain", "fragmentTerrain").map(normalizeVisualEntity), links: arrayField(state, "links", "links"), locations: arrayField(state, "locations", "locations").map(normalizeVisualEntity), agents: arrayField(state, "agents", "agents").map(normalizeVisualEntity), moduleVisualEntities: arrayField(state, "module_visual_entities", "moduleVisualEntities").map(normalizeVisualEntity), selection: fieldValue(state, "selection", "selection", null), goalHighlight: fieldValue(state, "goal_highlight", "goalHighlight", null), blockerHighlight: fieldValue(state, "blocker_highlight", "blockerHighlight", null), visualHotspots: arrayField(state, "visual_hotspots", "visualHotspots").map(normalizeVisualEntity), microDepotFacilities: arrayField(state, "micro_depot_facilities", "microDepotFacilities"), industryAggregates: arrayField(state, "industry_aggregates", "industryAggregates").map(normalizeVisualEntity), worldEvents: arrayField(state, "world_events", "worldEvents").map(normalizeVisualEntity), spatialCrises: arrayField(state, "spatial_crises", "spatialCrises").map(normalizeVisualEntity), siteBeacons: arrayField(state, "site_beacons", "siteBeacons").map(normalizeVisualEntity), commercialSurface: fieldValue(state, "commercial_surface", "commercialSurface", null) };
}

export function resolveColocatedClickTarget(clickedRef, candidates, currentSelection, options = false) {
  if (!clickedRef?.kind || !clickedRef?.id || !Array.isArray(candidates) || candidates.length === 0) {
    return clickedRef;
  }
  const opts = typeof options === "boolean" ? { reverse: options } : (options || {});
  if (opts.keyboard || opts.repeatedSameTarget === false) {
    return clickedRef;
  }
  const origin = candidates.find((entry) => entry.kind === clickedRef.kind && entry.id === clickedRef.id);
  if (!origin?.point) return clickedRef;
  const cluster = candidates.filter((entry) => {
    if (!entry.point) return false;
    if (Math.hypot(entry.point.x - origin.point.x, entry.point.y - origin.point.y) <= COLOCATED_CLUSTER_RADIUS_PX) {
      return true;
    }
    if (entry.buttonPoint && origin.buttonPoint) {
      return Math.hypot(entry.buttonPoint.x - origin.buttonPoint.x, entry.buttonPoint.y - origin.buttonPoint.y) < PIXEL_WORLD_HOTSPOT_TOUCH_TARGET_PX;
    }
    return false;
  });
  if (cluster.length <= 1) return clickedRef;
  const selIdx = currentSelection
    ? cluster.findIndex((entry) => pixelWorldSelectionMatches(currentSelection, entry.kind, entry.id))
    : -1;
  if (selIdx < 0) return clickedRef;
  const step = opts.reverse ? -1 : 1;
  const next = cluster[(selIdx + step + cluster.length) % cluster.length];
  return { kind: next.kind, id: next.id };
}

function createMarkerActivationTracker() {
  let lastPointerTargetKey = null;
  let pendingKeyboardKey = null;
  return {
    noteKeyDown(ref, event) {
      if (event?.key === "Enter" || event?.key === " ") {
        pendingKeyboardKey = `${ref.kind}:${ref.id}`;
      }
    },
    notePointerDown() {
      pendingKeyboardKey = null;
    },
    resolveActivation(clickedRef, candidates, currentSelection, event) {
      const targetKey = `${clickedRef.kind}:${clickedRef.id}`;
      const isKeyboard = pendingKeyboardKey === targetKey;
      pendingKeyboardKey = null;
      if (isKeyboard) {
        lastPointerTargetKey = null;
        return clickedRef;
      }
      const repeatedSameTarget = lastPointerTargetKey === targetKey;
      lastPointerTargetKey = targetKey;
      return resolveColocatedClickTarget(clickedRef, candidates, currentSelection, {
        reverse: Boolean(event?.shiftKey),
        keyboard: false,
        repeatedSameTarget,
      });
    },
  };
}

function useOverlayCameraAndLegendState(props) {
  const [eventCamera, setEventCamera] = createSignal(null);
  const [coreCamera, setCoreCamera] = createSignal(core.state?.pixelWorldCamera ?? null);
  const [measuredStageSize, setMeasuredStageSize] = createSignal(undefined);
  let probeEl = null;

  createEffect(() => {
    const rs = typeof props.renderState === "function" ? props.renderState() : props.renderState;
    if (rs && typeof rs.presentation === "object" && rs.presentation !== null) {
      syncRetainedLegendFilter(rs.presentation.legend_filter ?? null);
    } else if (rs && "active_legend_filter" in rs) {
      syncRetainedLegendFilter(rs.active_legend_filter ?? null);
    }
  });

  onMount(() => {
    const releaseLegend = retainLegendFilterConsumer();
    const unobserveCamera = observeCorePixelWorldCamera(core.state, setCoreCamera);
    const stageTarget = probeEl?.parentElement
      || (typeof document !== "undefined" ? document.getElementById("pixel-world-embedded-runtime-canvas") : null);
    const updateSize = () => {
      const rect = stageTarget?.getBoundingClientRect?.();
      if (rect?.width > 0 && rect?.height > 0) {
        setMeasuredStageSize((prev) => (prev?.width === rect.width && prev?.height === rect.height ? prev : { width: rect.width, height: rect.height }));
      }
    };
    updateSize();
    const resizeObserver = stageTarget && typeof ResizeObserver !== "undefined" ? new ResizeObserver(updateSize) : null;
    resizeObserver?.observe(stageTarget);
    const onCam = (ev) => { if (ev?.detail) setEventCamera(ev.detail); };
    if (typeof window !== "undefined") {
      window.addEventListener("oasis7:pixel-world-camera-state", onCam);
    }
    onCleanup(() => {
      releaseLegend();
      unobserveCamera();
      resizeObserver?.disconnect();
      if (typeof window !== "undefined") {
        window.removeEventListener("oasis7:pixel-world-camera-state", onCam);
      }
    });
  });

  const bindProbe = (el) => { if (el && !probeEl) probeEl = el; };
  const camera = () => {
    const explicit = typeof props.cameraState === "function" ? props.cameraState() : props.cameraState;
    return explicit !== undefined ? explicit : (eventCamera() ?? coreCamera());
  };
  const stageSize = () => {
    const explicit = typeof props.stageSize === "function" ? props.stageSize() : props.stageSize;
    return explicit !== undefined ? explicit : measuredStageSize();
  };
  const legendFilter = () => {
    const explicit = typeof props.activeLegendFilter === "function" ? props.activeLegendFilter() : props.activeLegendFilter;
    if (explicit !== undefined) return normalizeLegendFilterLayer(explicit);
    const rs = typeof props.renderState === "function" ? props.renderState() : props.renderState;
    const fromState = rs?.presentation?.legend_filter ?? rs?.active_legend_filter;
    return normalizeLegendFilterLayer(readRetainedLegendFilter() ?? fromState ?? null);
  };
  const isLayerEnabled = (layerKey) => {
    const active = legendFilter();
    return !active || active === layerKey;
  };
  return { camera, stageSize, legendFilter, isLayerEnabled, bindProbe };
}

function buildClusterCandidates(vs, cam, stageSize, isLayerEnabled, includeLocations) {
  const bounds = vs.worldBounds;
  if (!bounds) return [];
  const entries = [];
  const pushItem = (kind, layerKey, item, offsetPx = [0, 0]) => {
    if (!item?.id || !item?.pos || !isLayerEnabled(layerKey)) return;
    const projected = projectWorldEntityPoint(item.pos, bounds, cam || { zoom: 1, pan_x_px: 0, pan_y_px: 0 }, stageSize, offsetPx);
    if (projected && (!cam || projected.visible)) {
      entries.push({
        kind,
        id: item.id,
        point: { x: projected.anchorX, y: projected.anchorY },
        buttonPoint: { x: projected.x, y: projected.y },
      });
    }
  };
  vs.agents.slice(0, 64).forEach((agent, idx) => pushItem("agent", "agent", agent, agentMarkerOffset(idx)));
  if (includeLocations) {
    vs.locations.slice(0, 64).forEach((loc) => pushItem("location", "location", loc, [0, 0]));
  }
  vs.moduleVisualEntities.slice(0, 96).forEach((mod, idx) => pushItem("module_visual", "facility", mod, moduleMarkerOffset(idx)));
  return entries;
}

export function PixelWorldCanvasAgentHitTargets(props) {
  const visualState = () => pixelWorldVisualState(props.renderState());
  const overlay = useOverlayCameraAndLegendState(props);
  const tracker = createMarkerActivationTracker();
  const candidates = () => buildClusterCandidates(visualState(), overlay.camera(), overlay.stageSize(), overlay.isLayerEnabled, false);
  const markerVisible = (layerKey, pos, offset) => {
    if (!overlay.isLayerEnabled(layerKey)) return false;
    const cam = overlay.camera();
    if (!cam || !pos || !visualState().worldBounds) return true;
    return projectWorldEntityPoint(pos, visualState().worldBounds, cam, overlay.stageSize(), offset)?.visible !== false;
  };
  return <>
    <span ref={overlay.bindProbe} hidden aria-hidden="true" />
    <For each={visualState().agents.slice(0, 64)}>{(agent, index) => {
      const label = () => pixelWorldReadableAgentLabel(agent, agent.id, core.isLocaleZh(props.locale()));
      const active = () => markerVisible("agent", agent.pos, agentMarkerOffset(index()));
      const refObj = () => ({ kind: "agent", id: agent.id });
      return <button type="button" class="pixel-world-entity pixel-world-entity--agent pixel-world-entity--canvas-hit-target" data-pixel-world-agent-marker="true" data-agent-id={agent.id} data-cluster-anchor={clusterAnchorTag(agent.pos, visualState().worldBounds, overlay.camera(), overlay.stageSize())} data-marker-code={pixelWorldEntityMarkerCode(agent, agent.id, "agent")} data-position-source={agent.position_source} data-selected={props.selection()?.kind === "agent" && props.selection()?.id === agent.id ? "true" : "false"} disabled={!active()} tabIndex={active() ? 0 : -1} aria-hidden={active() ? undefined : "true"} aria-pressed={props.selection()?.kind === "agent" && props.selection()?.id === agent.id ? "true" : "false"} aria-label={`${tr(props.locale(), "选择 Agent", "Select Agent")} ${label()}`} style={{ ...agentMarkerStyle(agent, index(), visualState().worldBounds, overlay.camera(), overlay.stageSize()), display: active() ? undefined : "none", "pointer-events": active() ? undefined : "none" }} title={label()} onPointerDown={tracker.notePointerDown} onKeyDown={(ev) => tracker.noteKeyDown(refObj(), ev)} onMouseEnter={() => active() && props.onHover({ kind: "agent", id: agent.id })} onMouseLeave={() => props.onHover(null)} onClick={(ev) => { ev.stopPropagation(); props.onSelect(tracker.resolveActivation(refObj(), candidates(), props.selection?.(), ev)); }}>
      <span class="pixel-world-entity__code">{pixelWorldEntityMarkerCode(agent, agent.id, "agent")}</span>
      </button>;
    }}</For>
    <For each={visualState().moduleVisualEntities.slice(0, 96)}>{(module, index) => {
      const label = () => pixelWorldReadableModuleLabel(module, module.id, core.isLocaleZh(props.locale()));
      const active = () => markerVisible("facility", module.pos, moduleMarkerOffset(index()));
      const refObj = () => ({ kind: "module_visual", id: module.id });
      return <button type="button" class="pixel-world-entity pixel-world-entity--module pixel-world-entity--canvas-hit-target" data-pixel-world-module-marker="true" data-module-id={module.id} data-module-kind={module.kind} data-module-label={module.label || undefined} data-cluster-anchor={clusterAnchorTag(module.pos, visualState().worldBounds, overlay.camera(), overlay.stageSize())} data-marker-code={pixelWorldEntityMarkerCode(module, module.id, "module_visual")} data-selected={pixelWorldSelectionMatches(props.selection(), "module_visual", module.id) ? "true" : "false"} disabled={!active()} tabIndex={active() ? 0 : -1} aria-hidden={active() ? undefined : "true"} aria-pressed={pixelWorldSelectionMatches(props.selection(), "module_visual", module.id) ? "true" : "false"} aria-label={`${tr(props.locale(), "选择模块", "Select Module")} ${label()}`} style={{ ...moduleMarkerStyle(module, index(), visualState().worldBounds, overlay.camera(), overlay.stageSize()), display: active() ? undefined : "none", "pointer-events": active() ? undefined : "none" }} title={label()} onPointerDown={tracker.notePointerDown} onKeyDown={(ev) => tracker.noteKeyDown(refObj(), ev)} onMouseEnter={() => active() && props.onHover({ kind: "module_visual", id: module.id })} onMouseLeave={() => props.onHover(null)} onClick={(ev) => { ev.stopPropagation(); props.onSelect(tracker.resolveActivation(refObj(), candidates(), props.selection?.(), ev)); }}>
        <span class="pixel-world-entity__code">{pixelWorldEntityMarkerCode(module, module.id, "module_visual")}</span>
      </button>;
    }}</For>
  </>;
}

export function PixelWorldHostVisualLayer(props) {
  const enabled = () => typeof props.enabled === "function" ? props.enabled() : props.enabled;
  const visualState = () => pixelWorldVisualState(props.renderState());
  const selection = () => props.selection?.() || visualState().selection;
  const projectedAgents = () => visualState().agents;
  const overlay = useOverlayCameraAndLegendState(props);
  const tracker = createMarkerActivationTracker();
  const candidates = () => buildClusterCandidates(visualState(), overlay.camera(), overlay.stageSize(), overlay.isLayerEnabled, true);
  const markerVisible = (layerKey, pos, offset = [0, 0]) => {
    if (!overlay.isLayerEnabled(layerKey)) return false;
    const cam = overlay.camera();
    if (!cam || !pos || !visualState().worldBounds) return true;
    return projectWorldEntityPoint(pos, visualState().worldBounds, cam, overlay.stageSize(), offset)?.visible !== false;
  };
  return <Show when={enabled()}>
    <div ref={overlay.bindProbe} class="pixel-world-canvas__grid" /><div class="pixel-world-canvas__terrain-band pixel-world-canvas__terrain-band--one" /><div class="pixel-world-canvas__terrain-band pixel-world-canvas__terrain-band--two" />
    <For each={visualState().fragmentTerrain.slice(0, 96)}>{(patch, index) => <div class={`pixel-world-fragment-terrain${terrainReferencesSelection(patch, selection()) ? " pixel-world-fragment-terrain--associated" : selection() ? " pixel-world-fragment-terrain--muted" : ""}`} data-compound={patch.dominant_compound} data-associated={terrainReferencesSelection(patch, selection()) ? "true" : "false"} style={fragmentTerrainStyle(patch, visualState().worldBounds, index())} title={`${patch.location_id}:${patch.dominant_compound}`} />}</For>
    <For each={visualState().links.slice(0, 10)}>{(link, index) => <>
      <div class={`pixel-world-route${linkReferencesSelection(link, selection(), projectedAgents()) ? " pixel-world-route--associated" : selection() ? " pixel-world-route--muted" : ""}`} data-route-id={link.id} data-route-kind={link.kind} data-associated={linkReferencesSelection(link, selection(), projectedAgents()) ? "true" : "false"} style={routeStyle(link, visualState().worldBounds, index())} title={`${link.kind}:${link.id}`} />
      <div class={`pixel-world-route-waypoint pixel-world-route-waypoint--mid${linkReferencesSelection(link, selection(), projectedAgents()) ? " pixel-world-route-waypoint--associated" : selection() ? " pixel-world-route-waypoint--muted" : ""}`} data-route-id={link.id} data-route-kind={link.kind} data-associated={linkReferencesSelection(link, selection(), projectedAgents()) ? "true" : "false"} style={routeWaypointStyle(link, visualState().worldBounds, index(), "mid")} title={`${link.kind}:waypoint`} />
      <div class={`pixel-world-route-waypoint pixel-world-route-waypoint--target${linkReferencesSelection(link, selection(), projectedAgents()) ? " pixel-world-route-waypoint--associated" : selection() ? " pixel-world-route-waypoint--muted" : ""}`} data-route-id={link.id} data-route-kind={link.kind} data-associated={linkReferencesSelection(link, selection(), projectedAgents()) ? "true" : "false"} style={routeWaypointStyle(link, visualState().worldBounds, index(), "to")} title={`${link.kind}:target`} />
    </>}</For>
    <Index each={visualState().locations.slice(0, 64)}>{(location, index) => { const active = () => markerVisible("location", location().pos); const refObj = () => ({ kind: "location", id: location().id }); return <button type="button" class="pixel-world-entity pixel-world-entity--location" data-pixel-world-location-marker="true" data-location-id={location().id} data-cluster-anchor={clusterAnchorTag(location().pos, visualState().worldBounds, overlay.camera(), overlay.stageSize())} data-selected={selection()?.kind === "location" && selection()?.id === location().id ? "true" : "false"} data-marker-code={pixelWorldEntityMarkerCode(location(), location().id, "location")} disabled={!active()} tabIndex={active() ? 0 : -1} aria-hidden={active() ? undefined : "true"} aria-pressed={selection()?.kind === "location" && selection()?.id === location().id ? "true" : "false"} aria-label={`${tr(props.locale(), "选择地点", "Select Location")} ${location().label || location().id}`} data-marker-role={location().marker_role} style={{ ...locationMarkerStyle(location(), index, visualState().worldBounds, overlay.camera(), overlay.stageSize()), display: active() ? undefined : "none", "pointer-events": active() ? undefined : "none" }} title={location().label} onPointerDown={tracker.notePointerDown} onKeyDown={(ev) => tracker.noteKeyDown(refObj(), ev)} onMouseEnter={() => active() && props.onHover({ kind: "location", id: location().id })} onMouseLeave={() => props.onHover(null)} onClick={(ev) => { ev.stopPropagation(); props.onSelect(tracker.resolveActivation(refObj(), candidates(), selection(), ev)); }}>
      <span class="pixel-world-entity__code">{pixelWorldEntityMarkerCode(location(), location().id, "location")}</span>
    </button>; }}</Index>
    <Index each={visualState().agents.slice(0, 64)}>{(agent, index) => { const label = () => pixelWorldReadableAgentLabel(agent(), agent().id, core.isLocaleZh(props.locale())); const active = () => markerVisible("agent", agent().pos, agentMarkerOffset(index)); const refObj = () => ({ kind: "agent", id: agent().id }); return <button type="button" class="pixel-world-entity pixel-world-entity--agent" data-pixel-world-agent-marker="true" data-agent-id={agent().id} data-cluster-anchor={clusterAnchorTag(agent().pos, visualState().worldBounds, overlay.camera(), overlay.stageSize())} data-selected={selection()?.kind === "agent" && selection()?.id === agent().id ? "true" : "false"} data-marker-code={pixelWorldEntityMarkerCode(agent(), agent().id, "agent")} data-position-source={agent().position_source} disabled={!active()} tabIndex={active() ? 0 : -1} aria-hidden={active() ? undefined : "true"} aria-pressed={selection()?.kind === "agent" && selection()?.id === agent().id ? "true" : "false"} aria-label={`${tr(props.locale(), "选择 Agent", "Select Agent")} ${label()}`} style={{ ...agentMarkerStyle(agent(), index, visualState().worldBounds, overlay.camera(), overlay.stageSize()), display: active() ? undefined : "none", "pointer-events": active() ? undefined : "none" }} title={label()} onPointerDown={tracker.notePointerDown} onKeyDown={(ev) => tracker.noteKeyDown(refObj(), ev)} onMouseEnter={() => active() && props.onHover({ kind: "agent", id: agent().id })} onMouseLeave={() => props.onHover(null)} onClick={(ev) => { ev.stopPropagation(); props.onSelect(tracker.resolveActivation(refObj(), candidates(), selection(), ev)); }}>
      <span class="pixel-world-entity__code">{pixelWorldEntityMarkerCode(agent(), agent().id, "agent")}</span>
    </button>; }}</Index>
    <Index each={visualState().moduleVisualEntities.slice(0, 96)}>{(module, index) => { const label = () => pixelWorldReadableModuleLabel(module(), module().id, core.isLocaleZh(props.locale())); const active = () => markerVisible("facility", module().pos, moduleMarkerOffset(index)); const refObj = () => ({ kind: "module_visual", id: module().id }); return <button type="button" class="pixel-world-entity pixel-world-entity--module" data-pixel-world-module-marker="true" data-module-id={module().id} data-module-kind={module().kind} data-module-label={module().label || undefined} data-cluster-anchor={clusterAnchorTag(module().pos, visualState().worldBounds, overlay.camera(), overlay.stageSize())} data-selected={pixelWorldSelectionMatches(selection(), "module_visual", module().id) ? "true" : "false"} data-marker-code={pixelWorldEntityMarkerCode(module(), module().id, "module_visual")} disabled={!active()} tabIndex={active() ? 0 : -1} aria-hidden={active() ? undefined : "true"} aria-pressed={pixelWorldSelectionMatches(selection(), "module_visual", module().id) ? "true" : "false"} aria-label={`${tr(props.locale(), "选择模块", "Select Module")} ${label()}`} style={{ ...moduleMarkerStyle(module(), index, visualState().worldBounds, overlay.camera(), overlay.stageSize()), display: active() ? undefined : "none", "pointer-events": active() ? undefined : "none" }} title={label()} onPointerDown={tracker.notePointerDown} onKeyDown={(ev) => tracker.noteKeyDown(refObj(), ev)} onMouseEnter={() => active() && props.onHover({ kind: "module_visual", id: module().id })} onMouseLeave={() => props.onHover(null)} onClick={(ev) => { ev.stopPropagation(); props.onSelect(tracker.resolveActivation(refObj(), candidates(), selection(), ev)); }}>
      <span class="pixel-world-entity__code">{pixelWorldEntityMarkerCode(module(), module().id, "module_visual")}</span>
    </button>; }}</Index>
  </Show>;
}

export function PixelWorldCanvasLegend(props) {
  const [localActiveFilter, setLocalActiveFilter] = createSignal(null);
  const activeFilter = () => (typeof props.activeFilter === "function" ? props.activeFilter() : localActiveFilter());
  const LEGEND_COLLAPSED_STORAGE_KEY = "oasis7.viewer.hud.legend_collapsed";
  const [collapsed, setCollapsed] = createSignal(readSafeStorageItem(globalThis, LEGEND_COLLAPSED_STORAGE_KEY) === "1");
  createEffect(() => {
    if (typeof props.activeFilter === "function") {
      syncRetainedLegendFilter(props.activeFilter());
    }
  });
  onMount(() => {
    const releaseLegend = retainLegendFilterConsumer();
    if (typeof window === "undefined") {
      onCleanup(releaseLegend);
      return;
    }
    const onExternalFilter = (ev) => {
      const next = syncRetainedLegendFilter(ev?.detail?.layer);
      setLocalActiveFilter(next);
      props.onChangeFilter?.(next);
    };
    window.addEventListener("oasis7:pixel-world-legend-filter", onExternalFilter);
    onCleanup(() => {
      releaseLegend();
      window.removeEventListener("oasis7:pixel-world-legend-filter", onExternalFilter);
    });
  });
  const readState = () => (typeof props.renderState === "function" ? props.renderState() : props.renderState) || null;
  const countFor = (layer) => {
    const rs = readState();
    if (!rs) return null;
    if (layer === "location") return (rs.locations || []).length;
    if (layer === "agent") return (rs.agents || []).length;
    if (layer === "facility") return (rs.module_visual_entities || []).length;
    if (layer === "route") return (rs.links || []).length;
    if (layer === "goal") return filterNonRedundantVisualHotspots(rs).filter((h) => h?.kind !== "blocker").length;
    if (layer === "blocker") return filterNonRedundantVisualHotspots(rs).filter((h) => h?.kind === "blocker").length + resolveEffectiveSpatialCrises(rs).length;
    if (layer === "beacon") return resolveEffectiveSiteBeacons(rs).length;
    if (layer === "resource") return (rs.fragment_terrain || []).length;
    return null;
  };
  const toggleLayer = (layer) => {
    const next = activeFilter() === layer ? null : layer;
    setLocalActiveFilter(next);
    syncRetainedLegendFilter(next);
    props.onChangeFilter?.(next);
    if (typeof window !== "undefined") {
      window.dispatchEvent(new CustomEvent("oasis7:pixel-world-legend-filter", { detail: { layer: next } }));
    }
  };
  const items = () => [
    { key: "location", swatchClass: " pixel-world-canvas__legend-swatch--location", glyph: "▣", label: tr(props.locale(), "地点微仓", "Location") },
    { key: "agent", swatchClass: " pixel-world-canvas__legend-swatch--agent", glyph: "●", label: tr(props.locale(), "行动体", "Agent") },
    { key: "facility", swatchClass: " pixel-world-canvas__legend-swatch--facility", glyph: "⚙", label: tr(props.locale(), "工业设施", "Facility") },
    ...((countFor("beacon") || 0) > 0 ? [{ key: "beacon", swatchClass: " pixel-world-canvas__legend-swatch--beacon", glyph: "◈", label: tr(props.locale(), "供需信标", "Trade beacon") }] : []),
    { key: "route", swatchClass: "", glyph: "", label: tr(props.locale(), "路线", "Route") },
    { key: "goal", swatchClass: "", glyph: "◆", label: tr(props.locale(), "目标", "Goal") },
    { key: "blocker", swatchClass: "", glyph: "!", label: tr(props.locale(), "阻塞", "Blocker") },
    { key: "resource", swatchClass: "", glyph: "▪", label: tr(props.locale(), "资源地形", "Resource terrain") },
  ];
  return (
    <div
      class={`pixel-world-canvas__legend${activeFilter() ? " pixel-world-canvas__legend--filtering" : ""}${collapsed() ? " pixel-world-canvas__legend--collapsed" : ""}`}
      data-pixel-world-legend="true"
      data-legend-collapsed={collapsed() ? "true" : "false"}
      data-active-legend-filter={activeFilter() || undefined}
      role="group"
      aria-label={tr(props.locale(), "世界图例", "World legend")}
    >
      <button
        type="button"
        class="pixel-world-canvas__legend-title pixel-world-canvas__legend-toggle"
        data-testid="pixel-world-legend-toggle"
        aria-expanded={collapsed() ? "false" : "true"}
        title={collapsed() ? tr(props.locale(), "展开图层图例", "Expand layer legend") : tr(props.locale(), "收起图层图例", "Collapse layer legend")}
        onClick={() => setCollapsed((v) => { const next = !v; writeSafeStorageItem(globalThis, LEGEND_COLLAPSED_STORAGE_KEY, next ? "1" : "0"); return next; })}
      >
        <span>{tr(props.locale(), "图例", "Legend")}</span>
        <span aria-hidden="true">{` ${collapsed() ? "▸" : "▾"}`}</span>
      </button>
      <For each={items()}>
        {(item) => {
          const isActive = () => activeFilter() === item.key;
          const cnt = () => countFor(item.key);
          const hideVisually = () => collapsed() || (cnt() === 0 && !isActive());
          return (
            <button
              type="button"
              role="button"
              tabIndex={hideVisually() ? -1 : 0}
              aria-hidden={hideVisually() ? "true" : undefined}
              class={`pixel-world-canvas__legend-item pixel-world-canvas__legend-item--${item.key}${isActive() ? " pixel-world-canvas__legend-item--active" : ""}${hideVisually() ? " sr-only" : ""}`}
              data-legend-filter={item.key}
              data-legend-zero={cnt() === 0 ? "true" : undefined}
              aria-pressed={isActive() ? "true" : "false"}
              onClick={() => toggleLayer(item.key)}
            >
              <span class={`pixel-world-canvas__legend-swatch${item.swatchClass}`} aria-hidden="true">{item.glyph}</span>
              <span>{item.label}</span>
              <Show when={cnt() !== null}>
                <span class="pixel-world-canvas__legend-count" data-testid={`legend-count-${item.key}`}>{cnt()}</span>
              </Show>
            </button>
          );
        }}
      </For>
      <Show when={activeFilter()}>
        <button
          type="button"
          class="pixel-world-canvas__legend-reset"
          data-testid="pixel-world-legend-reset"
          onClick={() => toggleLayer(activeFilter())}
        >
          {tr(props.locale(), "✕ 全部", "✕ All")}
        </button>
      </Show>
    </div>
  );
}

export function PixelWorldSparseSceneGuidance(props) {
  const visualState = () => pixelWorldVisualState(typeof props.renderState === "function" ? props.renderState() : props.renderState);
  const presentation = () => pixelWorldSparseScenePresentation({
    routeCount: visualState().links.length,
    terrainCount: visualState().fragmentTerrain.length,
    locationCount: visualState().locations.length,
    agentCount: visualState().agents.length,
    worldBounds: visualState().worldBounds,
  }, typeof props.locale === "function" ? props.locale() : props.locale);
  return (
    <Show when={presentation().hasSparseTopology}>
      <div
        class="pixel-world-canvas__sparse-guidance"
        data-pixel-world-sparse-guidance="true"
        role="group"
        aria-label={tr(typeof props.locale === "function" ? props.locale() : props.locale, "当前世界的已发布数据范围", "Published data coverage for this world")}
      >
        <div class="pixel-world-canvas__sparse-title">{tr(typeof props.locale === "function" ? props.locale() : props.locale, "已发布数据范围", "Published data coverage")}</div>
        <div data-sparse-field="entities">{presentation().entities}</div>
        <div data-sparse-field="routes">{presentation().routes}</div>
        <div data-sparse-field="terrain">{presentation().terrain}</div>
        <div data-sparse-field="bounds">{presentation().bounds}</div>
      </div>
    </Show>
  );
}
