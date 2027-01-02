import { computeWheelZoomFactor, isNonPrimaryMousePointer, mapLetterboxedSvgPoint } from "./pixel_world_camera_gesture.js";
import { tr, trPlural } from "./viewer_i18n.js";
import { readSafeStorageItem, writeSafeStorageItem } from "./runtime_primitives/safe_storage_primitive.js";
import { cycleDensityMode, describeDensityModeBadge, normalizeDensityMode } from "./pixel_world_info_density.js";
import { resolveWorldDevelopmentStage } from "./pixel_world_stage_density.js";
import { describeZoomTierBadge, resolveSemanticZoomProfile } from "./pixel_world_zoom_lod.js";
import { createEffect, createSignal, createUniqueId, For, Show } from "solid-js";
import { PixelWorldRadarVitalStrip } from "./pixel_world_objective_vitals.jsx";
import * as core from "./domain_models/viewer_state_selectors.js";
import {
  pixelWorldReadableAgentLabel,
  pixelWorldReadableLocationLabel,
  pixelWorldReadableModuleLabel,
  pixelWorldSelectedEntityLabel,
  pixelWorldSelectionMatches,
} from "./pixel_world_identity.js";
import { pixelWorldHotspotKindLabel } from "./pixel_world_hotspot.jsx";
import { classifyFacilityVisualRole, describeFacilityRoleChip } from "./pixel_world_facility_hazards.js";
import { isDepotDegraded } from "./pixel_world_tactical_units.js";
import { isCinematicFocusModeActive } from "./pixel_world_cinematic_director.js";
import { computeRadarCameraViewport, computeRadarViewportFovLabel, computeUnifiedActiveAlertCount, filterNonRedundantVisualHotspots } from "./pixel_world_redundancy_hygiene.js";
import { resolveSubsurfaceDiscoverySummary } from "./outcome_dispatch_model.js";
import {
  describeSubsurfaceHoverBadge,
  resolveLocationSubsurfaceState,
  syncSubsurfaceStrataOverlay,
} from "./pixel_world_subsurface_strata.js";
import {
  describeSiteBeaconSummary,
  describeSpatialCrisisSummary,
  resolveEffectiveSiteBeacons,
  resolveEffectiveSpatialCrises,
  syncGameplayBeaconsCrisesCallsign,
} from "./pixel_world_beacons_crises.js";

import { clamp, computeRadarSquadronLayout, describeDepotChip, formatPixelWorldEntitySpatialTag, formatPixelWorldHoverLabel, formatWorldAxisDistance, radarCoord, radarHexPoints } from "./pixel_world_radar_hover_labels.js";
export { formatPixelWorldEntitySpatialTag, formatPixelWorldHoverLabel, formatWorldAxisDistance };

export function PixelWorldRadarSvg(props) {
  const rs = () => props.renderState?.() || {};
  const isZh = () => core.isLocaleZh(props.locale());
  const stageInfo = () => resolveWorldDevelopmentStage(rs(), isZh());
  const bounds = () => rs().world_bounds || rs().worldBounds || { width_cm: 10000000, depth_cm: 5000000 };
  const locations = () => rs().locations || [];
  const agents = () => rs().agents || [];
  const links = () => rs().links || [];
  const fragments = () => rs().fragment_terrain || rs().fragmentTerrain || [];
  const modules = () => rs().module_visual_entities || rs().moduleVisualEntities || [];
  const hotspots = () => filterNonRedundantVisualHotspots(rs());
  const depots = () => rs().micro_depot_facilities || rs().microDepotFacilities || [];
  const selection = () => props.selection?.() || rs().selection;
  const depotForLoc = (loc) => {
    if (!loc) return null;
    return depots().find((d) => {
      const did = d?.location_id || d?.locationId;
      if (did && did === loc.id) return true;
      if (!d?.pos || !loc?.pos) return false;
      return Math.hypot(Number(d.pos.x_cm) - Number(loc.pos.x_cm), Number(d.pos.y_cm) - Number(loc.pos.y_cm)) < 50_000;
    }) || null;
  };
  const maxRadarZoom = () => (rs().exploration_mode ? 65536 : 3.5);
  const viewportBox = () => computeRadarCameraViewport(props.cameraState?.(), 200, 106, maxRadarZoom());

  const panToWorldPos = (pos) => {
    if (!pos || typeof props.onPanToRatio !== "function") return;
    const bw = Math.max(1, Number(bounds().width_cm ?? bounds().widthCm) || 1);
    const bd = Math.max(1, Number(bounds().depth_cm ?? bounds().depthCm) || 1);
    props.onPanToRatio(clamp(Number(pos.x_cm) / bw, 0, 1), clamp(Number(pos.y_cm) / bd, 0, 1));
  };

  let activeRadarPointerId = null, suppressBackdropClick = false;
  const endRadarDrag = (e) => {
    if (activeRadarPointerId === null || (e?.pointerId != null && e.pointerId !== activeRadarPointerId)) return;
    const pid = activeRadarPointerId;
    activeRadarPointerId = null;
    if (e?.type !== "pointerup") suppressBackdropClick = false;
    if (pid != null && e?.type !== "lostpointercapture") {
      try { e?.currentTarget?.releasePointerCapture?.(pid); } catch {}
    }
  };
  const panFromSvgPointer = (event, svg) => {
    if (typeof props.onPanToRatio !== "function" || !svg) return;
    const { svgX, svgY } = mapLetterboxedSvgPoint(event.clientX, event.clientY, svg.getBoundingClientRect?.(), 200, 106);
    props.onPanToRatio(clamp((svgX - 12) / (200 - 24), 0, 1), clamp((svgY - 12) / (106 - 24), 0, 1));
  };
  const handleBackdropClick = (event) => {
    if (isNonPrimaryMousePointer(event)) return;
    if (suppressBackdropClick) { suppressBackdropClick = false; return; }
    if (!event.target?.closest?.('.pixel-world-radar-svg__node')) panFromSvgPointer(event, event.currentTarget);
  };
  const handleRadarWheel = (event) => {
    if (typeof props.onSetZoom !== "function") return;
    const factor = computeWheelZoomFactor(event, 1.15, 0.87);
    if (factor === null) return;
    event.preventDefault();
    const cap = maxRadarZoom();
    const cur = clamp(Number(props.cameraState?.()?.zoom) || 1, 0.5, cap);
    props.onSetZoom(Number(clamp(cur * factor, 0.5, cap).toFixed(3)));
  };
  const handleNodeKeyDown = (event, onActivate, pos) => {
    if (event.key === "Enter" || event.key === " ") {
      event.preventDefault();
      event.stopPropagation();
      onActivate?.();
      if (event.shiftKey && pos) panToWorldPos(pos);
    }
  };

  return (
    <svg
      class={`pixel-world-radar-svg${props.onPanToRatio ? " pixel-world-radar-svg--interactive" : ""}`}
      data-testid={props.testId || "focus-minimap-radar"}
      viewBox="0 0 200 106"
      role="group"
      aria-label={tr(props.locale(), "世界战术雷达缩略图（点击任意扇区可快速平移视角）", "World tactical radar overview (click any sector to pan view)")}
      onClick={handleBackdropClick}
      onPointerDown={(e) => {
        if (isNonPrimaryMousePointer(e) || activeRadarPointerId !== null) return;
        if (!e.target?.closest?.('.pixel-world-radar-svg__node')) {
          activeRadarPointerId = e.pointerId ?? 1;
          suppressBackdropClick = true;
          try { e.currentTarget.setPointerCapture?.(activeRadarPointerId); } catch {}
          panFromSvgPointer(e, e.currentTarget);
        }
      }}
      onPointerMove={(e) => { if (activeRadarPointerId !== null && (e.pointerId ?? 1) === activeRadarPointerId) panFromSvgPointer(e, e.currentTarget); }}
      onPointerUp={endRadarDrag}
      onPointerCancel={endRadarDrag}
      onLostPointerCapture={(e) => { if (activeRadarPointerId !== null && (e.pointerId == null || e.pointerId === activeRadarPointerId)) { activeRadarPointerId = null; suppressBackdropClick = false; } }}
      onWheel={handleRadarWheel}
      onMouseLeave={() => { props.onHoverNode?.(null); }}
    >
      <rect x="1" y="1" width="198" height="104" rx="6" fill="rgba(5, 13, 20, 0.94)" stroke="rgba(110, 231, 183, 0.32)" stroke-width="1" />
      <path d="M 6 13 L 6 6 L 13 6 M 187 6 L 194 6 L 194 13 M 6 93 L 6 100 L 13 100 M 187 100 L 194 100 L 194 93" fill="none" stroke="rgba(94, 234, 212, 0.36)" stroke-width="1" />
      <circle cx="100" cy="53" r="21" fill="none" stroke="rgba(94, 234, 212, 0.11)" stroke-width="0.8" stroke-dasharray="2 2.5" />
      <circle cx="100" cy="53" r="40" fill="none" stroke="rgba(56, 189, 248, 0.1)" stroke-width="0.8" stroke-dasharray="3 3" />
      <line x1="100" y1="6" x2="100" y2="100" stroke="rgba(99, 179, 255, 0.14)" stroke-dasharray="2 3" />
      <line x1="8" y1="53" x2="192" y2="53" stroke="rgba(99, 179, 255, 0.14)" stroke-dasharray="2 3" />
      <Show when={stageInfo().stage === "pioneer" && locations()[0]?.pos}>
        {(_) => {
          const hubPt = () => radarCoord(locations()[0]?.pos, bounds());
          const bw = () => Math.max(1, Number(bounds().width_cm ?? bounds().widthCm) || 10_000_000);
          const reconR = () => clamp((1_150_000 / bw()) * 176, 16, 42);
          return hubPt() ? (
            <g pointer-events="none" data-testid="radar-pioneer-recon-ring">
              <circle cx={hubPt().x} cy={hubPt().y} r={reconR() * 0.45} fill="none" stroke="rgba(56, 189, 248, 0.2)" stroke-width="0.75" stroke-dasharray="1.5 2.5" />
              <circle cx={hubPt().x} cy={hubPt().y} r={reconR()} fill="rgba(56, 189, 248, 0.04)" stroke="rgba(94, 234, 212, 0.34)" stroke-width="0.9" stroke-dasharray="3 2.5" />
            </g>
          ) : null;
        }}
      </Show>
      <For each={fragments().slice(0, 24)}>
        {(patch) => {
          const pt = radarCoord(patch.pos, bounds());
          const rgb = Array.isArray(patch.color) && patch.color.length >= 3 ? patch.color : [148, 163, 184];
          return pt ? (
            <polygon
              points={`${pt.x},${pt.y - 2.9} ${pt.x + 2.9},${pt.y} ${pt.x},${pt.y + 2.9} ${pt.x - 2.9},${pt.y}`}
              fill={`rgba(${rgb[0]}, ${rgb[1]}, ${rgb[2]}, 0.48)`}
              stroke={`rgba(${Math.min(255, rgb[0] + 55)}, ${Math.min(255, rgb[1] + 55)}, ${Math.min(255, rgb[2] + 55)}, 0.8)`}
              stroke-width="0.65"
            />
          ) : null;
        }}
      </For>
      <For each={links().slice(0, 16)}>
        {(link) => {
          const from = radarCoord(link.from, bounds());
          const to = radarCoord(link.to, bounds());
          const status = String(link.status || "").toLowerCase();
          const srcLoc = locations().find((l) => l.id === link.source_location_id);
          const dstLoc = locations().find((l) => l.id === (link.target_location_id || link.location_id));
          const endpointDeg = isDepotDegraded(depotForLoc(srcLoc)) || isDepotDegraded(depotForLoc(dstLoc));
          const isHazard = status === "blocked" || status === "degraded" || endpointDeg;
          const isArterial = stageInfo().stage !== "metropolis"
            || isHazard
            || (Number(link.emphasis) || 0) >= 0.84
            || (srcLoc?.marker_role === "primary_hub" && dstLoc?.marker_role === "primary_hub");
          const glowStroke = status === "blocked"
            ? "rgba(248, 113, 113, 0.24)"
            : (status === "degraded" || endpointDeg)
              ? "rgba(251, 146, 60, 0.26)"
              : "rgba(56, 189, 248, 0.2)";
          const stroke = status === "blocked"
            ? "rgba(248, 113, 113, 0.9)"
            : (status === "degraded" || endpointDeg)
              ? "rgba(251, 146, 60, 0.92)"
              : isArterial
                ? "rgba(110, 231, 183, 0.82)"
                : "rgba(110, 231, 183, 0.36)";
          return from && to ? (
            <g data-radar-route-tier={isArterial ? "arterial" : "feeder"}>
              <Show when={isArterial}>
                <line x1={from.x} y1={from.y} x2={to.x} y2={to.y} stroke={glowStroke} stroke-width="3.2" />
              </Show>
              <line
                x1={from.x}
                y1={from.y}
                x2={to.x}
                y2={to.y}
                stroke={stroke}
                stroke-width={isHazard ? "1.8" : isArterial ? "1.5" : "0.95"}
                stroke-dasharray={isArterial ? "3 2" : "1.8 2.6"}
              />
            </g>
          ) : null;
        }}
      </For>
      <For each={modules().slice(0, 12)}>
        {(mod) => {
          const pos = mod.pos || mod.anchor?.data?.pos;
          const pt = radarCoord(pos, bounds());
          const isSel = () => pixelWorldSelectionMatches(selection(), "module_visual", mod.id);
          const facRole = classifyFacilityVisualRole(mod);
          const fill = () => (isSel() ? "#fde68a" : facRole === "beacon_relay" ? "#34d399" : facRole === "power_array" ? "#38bdf8" : "#d97706");
          const hoverMeta = () => describeFacilityRoleChip(mod, isZh());
          const modLabel = () => pixelWorldReadableModuleLabel(mod, mod.id, isZh());
          const emitHover = () => props.onHoverNode?.({ badge: hoverMeta().chip, label: modLabel(), tone: hoverMeta().tone });
          return pt ? (
            <g
              class="pixel-world-radar-svg__node"
              data-radar-target={`module_visual:${mod.id}`}
              data-radar-facility-role={facRole}
              role="button"
              tabIndex={0}
              aria-label={`${hoverMeta().chip}: ${modLabel()}`}
              aria-pressed={isSel() ? "true" : "false"}
              onMouseOver={emitHover}
              onFocus={emitHover}
              onBlur={() => props.onHoverNode?.(null)}
              onKeyDown={(e) => handleNodeKeyDown(e, () => props.onSelect?.({ kind: "module_visual", id: mod.id }), pos)}
              onClick={(e) => {
                e.stopPropagation();
                props.onSelect?.({ kind: "module_visual", id: mod.id });
              }}
              onDblClick={(e) => {
                e.stopPropagation();
                props.onSelect?.({ kind: "module_visual", id: mod.id });
                panToWorldPos(pos);
              }}
            >
              <rect x={pt.x - 3.5} y={pt.y - 3} width="7" height="6" rx="1" fill={fill()} stroke="#fef3c7" stroke-width="0.9" />
              <Show when={isSel()}>
                <circle cx={pt.x} cy={pt.y} r="7.5" fill="none" stroke="#fbbf24" stroke-width="1.3" />
              </Show>
            </g>
          ) : null;
        }}
      </For>
      <For each={locations().slice(0, 16)}>
        {(loc) => {
          const pt = radarCoord(loc.pos, bounds());
          const isSel = () => selection()?.kind === "location" && selection()?.id === loc.id;
          const depotMeta = () => describeDepotChip(depotForLoc(loc), props.locale());
          const isDeg = () => Boolean(depotMeta()?.degraded);
          const subState = () => resolveLocationSubsurfaceState(loc, rs());
          const subBadge = () => describeSubsurfaceHoverBadge(subState(), isZh());
          const locBadge = () => (depotMeta()?.chip
            ? (subBadge() ? `${depotMeta().chip} · ${subBadge().chip}` : depotMeta().chip)
            : (subBadge()?.chip || tr(props.locale(), "地点", "Hub")));
          const locLabel = () => pixelWorldReadableLocationLabel(loc, loc.id, isZh());
          const emitHover = () => props.onHoverNode?.({ badge: locBadge(), label: locLabel(), tone: isDeg() ? "warn" : (subBadge()?.tone || "good") });
          return pt ? (
            <g
              class="pixel-world-radar-svg__node"
              data-radar-target={`location:${loc.id}`}
              data-radar-degraded={isDeg() ? "true" : undefined}
              data-radar-subsurface={subState().mode !== "none" ? subState().mode : undefined}
              role="button"
              tabIndex={0}
              aria-label={`${locBadge()}: ${locLabel()}`}
              aria-pressed={isSel() ? "true" : "false"}
              onMouseOver={emitHover}
              onFocus={emitHover}
              onBlur={() => props.onHoverNode?.(null)}
              onKeyDown={(e) => handleNodeKeyDown(e, () => props.onSelect?.({ kind: "location", id: loc.id }), loc.pos)}
              onClick={(e) => {
                e.stopPropagation();
                props.onSelect?.({ kind: "location", id: loc.id });
              }}
              onDblClick={(e) => {
                e.stopPropagation();
                props.onSelect?.({ kind: "location", id: loc.id });
                panToWorldPos(loc.pos);
              }}
            >
              <Show when={subState().mode === "revealed"}>
                <circle cx={pt.x} cy={pt.y} r="8.2" fill="rgba(192, 132, 252, 0.22)" stroke="#c084fc" stroke-width="1.15" />
              </Show>
              <Show when={subState().mode === "masked"}>
                <circle cx={pt.x} cy={pt.y} r="8" fill="rgba(56, 189, 248, 0.14)" stroke="#38bdf8" stroke-width="1.05" stroke-dasharray="2.5 1.8" />
              </Show>
              <Show when={isDeg()}>
                <circle cx={pt.x} cy={pt.y} r="7.2" fill="rgba(251, 146, 60, 0.2)" stroke="rgba(251, 146, 60, 0.7)" stroke-width="0.95" />
              </Show>
              <Show
                when={loc.marker_role === "primary_hub" || locations().length === 1}
                fallback={
                  <rect
                    data-radar-hub-tier="satellite"
                    x={pt.x - 3.1}
                    y={pt.y - 3.1}
                    width="6.2"
                    height="6.2"
                    rx="1.2"
                    fill={isSel() ? "#fbbf24" : (isDeg() ? "#fb923c" : "#34d399")}
                    stroke="#071318"
                    stroke-width="0.95"
                  />
                }
              >
                <polygon
                  data-radar-hub-tier="primary"
                  points={radarHexPoints(pt.x, pt.y, 5.4)}
                  fill={isSel() ? "#fbbf24" : (isDeg() ? "#fb923c" : "#10b981")}
                  stroke="#ecfdf5"
                  stroke-width="1.05"
                />
                <circle cx={pt.x} cy={pt.y} r="1.45" fill="#fef3c7" />
              </Show>
              <Show when={isSel()}>
                <circle cx={pt.x} cy={pt.y} r="8.4" fill="none" stroke="#fde68a" stroke-width="1.3" />
              </Show>
            </g>
          ) : null;
        }}
      </For>
      <For each={hotspots().slice(0, 10)}>
        {(hs) => {
          const pt = radarCoord(hs.pos, bounds());
          const isBlocker = hs.kind === "blocker";
          const hsBadge = () => pixelWorldHotspotKindLabel(props.locale(), hs.kind);
          const hsLabel = () => hs.label || hs.id;
          const emitHover = () => props.onHoverNode?.({ badge: hsBadge(), label: hsLabel(), tone: isBlocker ? "danger" : "warn" });
          return pt ? (
            <g
              class="pixel-world-radar-svg__node"
              data-radar-hotspot={hs.id}
              role="button"
              tabIndex={0}
              aria-label={`${hsBadge()}: ${hsLabel()}`}
              onMouseOver={emitHover}
              onFocus={emitHover}
              onBlur={() => props.onHoverNode?.(null)}
              onKeyDown={(e) => handleNodeKeyDown(e, () => panToWorldPos(hs.pos), null)}
              onClick={(e) => {
                e.stopPropagation();
                panToWorldPos(hs.pos);
              }}
            >
              <Show when={isBlocker}>
                <circle cx={pt.x} cy={pt.y} r="10.5" fill="rgba(239, 68, 68, 0.15)" stroke="rgba(248, 113, 113, 0.36)" stroke-width="0.8" stroke-dasharray="2 2" />
              </Show>
              <circle cx={pt.x} cy={pt.y} r="6.2" fill="rgba(0,0,0,0.01)" stroke={isBlocker ? "rgba(248, 113, 113, 0.58)" : "rgba(251, 191, 36, 0.52)"} stroke-width="0.95" />
              <polygon
                points={`${pt.x},${pt.y - 3.8} ${pt.x + 3.8},${pt.y} ${pt.x},${pt.y + 3.8} ${pt.x - 3.8},${pt.y}`}
                fill={isBlocker ? "#ef4444" : "#f59e0b"}
                stroke="#fffbeb"
                stroke-width="0.75"
              />
            </g>
          ) : null;
        }}
      </For>
      <For each={(() => resolveEffectiveSpatialCrises(rs()).slice(0, 10))()}>
        {(crisis) => {
          const pt = radarCoord(crisis.pos, bounds());
          const meta = () => describeSpatialCrisisSummary(crisis, isZh());
          const isSel = () => pixelWorldSelectionMatches(selection(), "spatial_crisis", crisis.id);
          const emitHover = () => props.onHoverNode?.({ badge: meta().chip, label: meta().name, tone: meta().tone });
          return pt ? (
            <g
              class="pixel-world-radar-svg__node"
              data-radar-target={`spatial_crisis:${crisis.id}`}
              role="button"
              tabIndex={0}
              aria-label={`${meta().chip}: ${meta().name}`}
              aria-pressed={isSel() ? "true" : "false"}
              onMouseOver={emitHover}
              onFocus={emitHover}
              onBlur={() => props.onHoverNode?.(null)}
              onKeyDown={(e) => handleNodeKeyDown(e, () => props.onSelect?.({ kind: "spatial_crisis", id: crisis.id }), crisis.pos)}
              onClick={(e) => { e.stopPropagation(); props.onSelect?.({ kind: "spatial_crisis", id: crisis.id }); }}
              onDblClick={(e) => { e.stopPropagation(); props.onSelect?.({ kind: "spatial_crisis", id: crisis.id }); panToWorldPos(crisis.pos); }}
            >
              <circle cx={pt.x} cy={pt.y} r="8.5" fill={meta().isForecast ? "rgba(245, 158, 11, 0.16)" : "rgba(239, 68, 68, 0.18)"} stroke={meta().isForecast ? "#fbbf24" : "#f87171"} stroke-width="0.95" stroke-dasharray="2.5 1.8" />
              <rect x={pt.x - 2.6} y={pt.y - 2.6} width="5.2" height="5.2" fill={meta().isForecast ? "#f59e0b" : "#ef4444"} stroke="#fffbeb" stroke-width="0.7" />
            </g>
          ) : null;
        }}
      </For>
      <For each={(() => resolveEffectiveSiteBeacons(rs()).slice(0, 14))()}>
        {(bcn) => {
          const pt = radarCoord(bcn.pos, bounds());
          const sum = () => describeSiteBeaconSummary(bcn, isZh());
          const isSel = () => pixelWorldSelectionMatches(selection(), "site_beacon", bcn.id);
          const bcnLabel = () => ((bcn.label && bcn.label !== bcn.material_kind) ? bcn.label : bcn.id);
          const emitHover = () => props.onHoverNode?.({ badge: sum().chip, label: bcnLabel(), tone: sum().tone });
          return pt ? (
            <g
              class="pixel-world-radar-svg__node"
              data-radar-target={`site_beacon:${bcn.id}`}
              role="button"
              tabIndex={0}
              aria-label={`${sum().chip}: ${bcnLabel()}`}
              aria-pressed={isSel() ? "true" : "false"}
              onMouseOver={emitHover}
              onFocus={emitHover}
              onBlur={() => props.onHoverNode?.(null)}
              onKeyDown={(e) => handleNodeKeyDown(e, () => props.onSelect?.({ kind: "site_beacon", id: bcn.id }), bcn.pos)}
              onClick={(e) => { e.stopPropagation(); props.onSelect?.({ kind: "site_beacon", id: bcn.id }); }}
              onDblClick={(e) => { e.stopPropagation(); props.onSelect?.({ kind: "site_beacon", id: bcn.id }); panToWorldPos(bcn.pos); }}
            >
              <polygon
                points={`${pt.x},${pt.y - 4.2} ${pt.x + 4.2},${pt.y} ${pt.x},${pt.y + 4.2} ${pt.x - 4.2},${pt.y}`}
                fill={sum().isBuy ? "#10b981" : "#f59e0b"}
                stroke="#ecfdf5"
                stroke-width="0.8"
              />
            </g>
          ) : null;
        }}
      </For>
      <For each={agents().slice(0, 20)}>
        {(agent) => {
          const sqMap = () => computeRadarSquadronLayout(
            agents(),
            bounds(),
            rs().commercial_surface?.active_agent_id,
            selection(),
          );
          const sq = () => sqMap().get(agent.id);
          const pt = () => sq() || radarCoord(agent.pos, bounds());
          const isSel = () => selection()?.kind === "agent" && selection()?.id === agent.id;
          const isWingman = () => Boolean(sq()?.isWingman) && !isSel();
          const wingCount = () => Number(sq()?.wingmanCount) || 0;
          const agBadge = () => (wingCount() > 0
            ? tr(props.locale(), `编队 ×${1 + wingCount()}`, `Fleet ×${1 + wingCount()}`)
            : tr(props.locale(), "行动体", "Agent"));
          const agLabel = () => pixelWorldReadableAgentLabel(agent, agent.id, isZh());
          const emitHover = () => props.onHoverNode?.({ badge: agBadge(), label: agLabel(), tone: "accent" });
          return pt() ? (
            <g
              class="pixel-world-radar-svg__node"
              data-radar-target={`agent:${agent.id}`}
              data-radar-squadron-size={wingCount() > 0 ? String(1 + wingCount()) : undefined}
              role="button"
              tabIndex={0}
              aria-label={`${agBadge()}: ${agLabel()}`}
              aria-pressed={isSel() ? "true" : "false"}
              onMouseOver={emitHover}
              onFocus={emitHover}
              onBlur={() => props.onHoverNode?.(null)}
              onKeyDown={(e) => handleNodeKeyDown(e, () => props.onSelect?.({ kind: "agent", id: agent.id }), agent.pos)}
              onClick={(e) => {
                e.stopPropagation();
                props.onSelect?.({ kind: "agent", id: agent.id });
              }}
              onDblClick={(e) => {
                e.stopPropagation();
                props.onSelect?.({ kind: "agent", id: agent.id });
                panToWorldPos(agent.pos);
              }}
            >
              <Show when={wingCount() > 0}>
                <circle
                  cx={pt().x}
                  cy={pt().y}
                  r="6.8"
                  fill="rgba(56, 189, 248, 0.1)"
                  stroke="rgba(56, 189, 248, 0.72)"
                  stroke-width="0.95"
                  stroke-dasharray="2.8 1.6"
                />
              </Show>
              <circle
                cx={pt().x}
                cy={pt().y}
                r={isSel() ? "4" : isWingman() ? "1.95" : "3.1"}
                fill={isSel() ? "#f59e0b" : isWingman() ? "#38bdf8" : "#60a5fa"}
                stroke="#fffbeb"
                stroke-width={isWingman() ? "0.65" : "0.9"}
              />
              <Show when={isSel()}>
                <circle cx={pt().x} cy={pt().y} r="8.5" fill="none" stroke="#fbbf24" stroke-width="1.4" stroke-dasharray="3 2" />
              </Show>
            </g>
          ) : null;
        }}
      </For>
      <Show when={viewportBox()}>
        {(box) => {
          const stroke = () => (box().isCloseUp ? "#fbbf24" : box().isMacro ? "#a78bfa" : "#38bdf8");
          const x0 = () => box().x;
          const y0 = () => box().y;
          const x1 = () => box().x + box().width;
          const y1 = () => box().y + box().height;
          return (
            <g pointer-events="none">
              <rect
                data-testid="radar-camera-viewport"
                x={x0()}
                y={y0()}
                width={box().width}
                height={box().height}
                rx="2"
                fill={box().isCloseUp ? "rgba(251, 191, 36, 0.09)" : "rgba(56, 189, 248, 0.08)"}
                stroke={stroke()}
                stroke-width="1.15"
                stroke-dasharray="3 2"
              />
              <path
                d={`M ${x0()} ${y0() + 5} L ${x0()} ${y0()} L ${x0() + 5} ${y0()} M ${x1() - 5} ${y0()} L ${x1()} ${y0()} L ${x1()} ${y0() + 5} M ${x0()} ${y1() - 5} L ${x0()} ${y1()} L ${x0() + 5} ${y1()} M ${x1() - 5} ${y1()} L ${x1()} ${y1()} L ${x1()} ${y1() - 5}`}
                fill="none"
                stroke={stroke()}
                stroke-width="1.7"
              />
              <path
                data-testid="radar-viewport-crosshair"
                d={`M ${(x0() + x1()) / 2 - 2.6} ${(y0() + y1()) / 2} L ${(x0() + x1()) / 2 + 2.6} ${(y0() + y1()) / 2} M ${(x0() + x1()) / 2} ${(y0() + y1()) / 2 - 2.6} L ${(x0() + x1()) / 2} ${(y0() + y1()) / 2 + 2.6}`}
                fill="none"
                stroke={stroke()}
                stroke-width="0.95"
                opacity="0.78"
              />
              <rect x="136" y="5" width="58" height="13" rx="3" fill="rgba(5, 13, 20, 0.92)" stroke={stroke()} stroke-width="0.8" />
              <text x="165" y="14" text-anchor="middle" fill="#f8fafc" font-size="7.1" font-weight="700" data-testid="radar-viewport-fov-label">
                {computeRadarViewportFovLabel(props.cameraState?.(), bounds(), isZh(), maxRadarZoom())}
              </text>
            </g>
          );
        }}
      </Show>
    </svg>
  );
}

const RADAR_COLLAPSED_STORAGE_KEY = "oasis7.viewer.hud.radar_collapsed";

export function PixelWorldTacticalRadar(props) {
  const radarBodyId = `pixel-world-tactical-radar-body-${createUniqueId()}`;
  const initialStored = readSafeStorageItem(globalThis, RADAR_COLLAPSED_STORAGE_KEY);
  const [userCollapsed, setUserCollapsed] = createSignal(initialStored === "1" ? true : initialStored === "0" ? false : null);
  const collapsed = () => (userCollapsed() !== null ? userCollapsed() : Boolean(props.autoCollapseInFocus?.()));
  const toggleCollapsed = () => {
    const next = !collapsed();
    setUserCollapsed(next);
    writeSafeStorageItem(globalThis, RADAR_COLLAPSED_STORAGE_KEY, next ? "1" : "0");
  };
  const [radarHover, setRadarHover] = createSignal(null);
  const rs = () => props.renderState?.();
  createEffect(() => {
    core.state.revision;
    const gp = core.state.snapshot?.player_gameplay;
    const sub = resolveSubsurfaceDiscoverySummary(gp, props.locale?.() || "en");
    syncSubsurfaceStrataOverlay({ reveals: sub.items, maskedSiteIds: sub.maskedSiteIds });
    const rec = gp?.agent_service_record;
    syncGameplayBeaconsCrisesCallsign({
      siteBeacons: gp?.readable_site_beacons || [],
      spatialCrises: gp?.visible_spatial_crises || [],
      ownerAgentId: rec?.agent_id || core.state.auth?.boundAgentId || "",
      ownerCustomCallsign: rec?.visible_custom_callsign || "",
    });
  });
  const hasEntities = () => Boolean((rs()?.locations?.length || 0) + (rs()?.agents?.length || 0) > 0);
  const alertCount = () => computeUnifiedActiveAlertCount(rs());
  return (
    <Show when={rs() && hasEntities()}>
      <aside
        class={`pixel-world-tactical-radar${collapsed() ? " pixel-world-tactical-radar--collapsed" : ""}`}
        data-testid="pixel-world-tactical-radar"
        aria-label={tr(props.locale(), "战术小地图雷达", "Tactical radar minimap")}
      >
        <div class="pixel-world-tactical-radar__head">
          <span class="pixel-world-tactical-radar__title">{tr(props.locale(), "战术雷达", "Tactical Radar")}</span>
          <Show when={!collapsed() && alertCount() > 0}>
            <span class="pixel-world-tactical-radar__alert-pill" data-testid="tactical-radar-hotspot-count">
              {trPlural(props.locale(), alertCount(), { zh: "# 热点", one: "# alert", other: "# alerts" })}
            </span>
          </Show>
          <button
            type="button"
            class="pixel-world-tactical-radar__toggle"
            data-testid="pixel-world-tactical-radar-toggle"
            aria-expanded={collapsed() ? "false" : "true"}
            aria-controls={radarBodyId}
            onClick={toggleCollapsed}
          >
            {collapsed() ? tr(props.locale(), "展开", "Show") : tr(props.locale(), "收起", "Hide")}
          </button>
        </div>
        <Show when={!collapsed()}>
          <div id={radarBodyId} style="display:contents">
            <PixelWorldRadarSvg
              locale={props.locale}
              renderState={props.renderState}
              selection={props.selection}
              cameraState={props.cameraState}
              onPanToRatio={props.onPanToRatio}
              onSetZoom={props.onSetZoom}
              onSelect={props.onSelect}
              onHoverNode={setRadarHover}
              testId="tactical-radar-svg"
            />
            <Show when={radarHover()}>
              {(info) => (
                <div
                  class={`pixel-world-tactical-radar__hover pixel-world-tactical-radar__hover--${info().tone || "accent"}`}
                  data-testid="tactical-radar-hover-readout"
                >
                  <span class="pixel-world-tactical-radar__hover-badge">{info().badge}</span>
                  <strong>{info().label}</strong>
                </div>
              )}
            </Show>
            <PixelWorldRadarVitalStrip locale={props.locale} renderState={props.renderState} />
            <div class="pixel-world-tactical-radar__meta">
              {(() => {
                const st = () => resolveWorldDevelopmentStage(rs(), core.isLocaleZh(props.locale()));
                return (
                  <span
                    class={`pixel-world-stage-badge pixel-world-stage-badge--${st().stage}`}
                    data-testid="pixel-world-stage-badge"
                    data-world-stage={st().stage}
                  >
                    {st().label}
                  </span>
                );
              })()}
              <span class="sr-only">{trPlural(props.locale(), rs().locations?.length || 0, { zh: "# 地点", one: "# loc", other: "# locs" })}</span>
              <span class={Boolean(props.focusMode?.() ?? isCinematicFocusModeActive(rs())) ? undefined : "sr-only"}>{trPlural(props.locale(), rs().agents?.length || 0, { zh: "# 行动体", one: "# agent", other: "# agents" })}</span>
              <span class="sr-only">{trPlural(props.locale(), rs().links?.length || 0, { zh: "# 路线", one: "# route", other: "# routes" })}</span>
              <span>{trPlural(props.locale(), rs().fragment_terrain?.length || 0, { zh: "# 矿脉", one: "# ore", other: "# ores" })}</span>
            </div>
          </div>
        </Show>
      </aside>
    </Show>
  );
}

export function PixelWorldFocusRail(props) {
  const surface = () => props.renderState().commercial_surface;
  const selected = () => props.renderState().selection;
  const activeAgent = () => surface()?.active_agent_id || props.renderState().agents[0]?.id || null;
  const activeAgentEntity = () => props.renderState().agents.find((agent) => agent.id === activeAgent());
  const activeAgentName = () => pixelWorldReadableAgentLabel(activeAgentEntity(), activeAgent(), core.isLocaleZh(props.locale()));
  const selectedName = () => pixelWorldSelectedEntityLabel(props.renderState(), selected(), core.isLocaleZh(props.locale()));
  const routeCount = () => props.renderState().links.length;
  const hasFocusItems = () => Boolean(activeAgent() || selected() || routeCount() > 0);
  return (
    <Show when={surface() && hasFocusItems()}>
      <div class="pixel-world-focus-rail" data-focus-rail="true">
        <div class="pixel-world-focus-rail__label">{tr(props.locale(), "焦点", "Focus")}</div>
        <Show when={surface()?.blocker?.label}>
          <div class="pixel-world-focus-rail__item pixel-world-focus-rail__item--blocker" data-focus-priority="blocker">
            <span>{tr(props.locale(), "阻塞", "Blocker")}</span>
            <strong>{surface()?.blocker?.label}</strong>
          </div>
        </Show>
        <Show when={activeAgent()}>
          <div class="pixel-world-focus-rail__item">
            <span>{tr(props.locale(), "行动体", "Agent")}</span>
            <strong>{activeAgentName()}</strong>
          </div>
        </Show>
        <Show when={selected()}>
          <div class={`pixel-world-focus-rail__item${selected()?.kind === "agent" && selected()?.id === activeAgent() ? " sr-only" : ""}`}>
            <span>{tr(props.locale(), "选中", "Selected")}</span>
            <strong>{selectedName()}</strong>
          </div>
        </Show>
        <Show when={routeCount() > 0}>
          <div class="pixel-world-focus-rail__item">
            <span>{tr(props.locale(), "路线", "Routes")}</span>
            <strong>{routeCount()}</strong>
          </div>
        </Show>
      </div>
    </Show>
  );
}

export function PixelWorldFocusMinimapCard(props) {
  const [focusRadarHover, setFocusRadarHover] = createSignal(null);
  const surface = () => props.renderState().commercial_surface;
  const selected = () => props.renderState().selection;
  const isZh = () => core.isLocaleZh(props.locale());
  const activeAgent = () => surface()?.active_agent_id || props.renderState().agents[0]?.id || null;
  const activeAgentEntity = () => props.renderState().agents.find((agent) => agent.id === activeAgent());
  const activeAgentName = () => pixelWorldReadableAgentLabel(activeAgentEntity(), activeAgent(), isZh());
  const selectedName = () => pixelWorldSelectedEntityLabel(props.renderState(), selected(), isZh());
  const primaryLocation = () => props.renderState().locations[0] || null;
  return (
    <Show when={surface()}>
      <div class="pixel-world-focus-minimap" data-focus-minimap="true">
        <div class="pixel-world-focus-minimap__label">{tr(props.locale(), "任务地图", "Mission Map")}</div>
        <Show when={focusRadarHover()}>
          {(info) => (
            <div class="pixel-world-focus-minimap__hover" data-testid="focus-minimap-hover-readout">
              <span>{info().badge}</span>
              <strong>{info().label}</strong>
            </div>
          )}
        </Show>
        <Show when={primaryLocation()}>
          <span class="sr-only">{`${tr(props.locale(), "参照", "Reference")}: ${primaryLocation().label || primaryLocation().id}`}</span>
        </Show>
        <div class="pixel-world-focus-minimap__grid" />
        <div class="pixel-world-focus-minimap__radar-wrap">
          <PixelWorldRadarSvg
            locale={props.locale}
            renderState={props.renderState}
            selection={selected}
            cameraState={props.cameraState}
            onPanToRatio={props.onPanToRatio}
            onSetZoom={props.onSetZoom}
            onSelect={props.onSelect}
            onHoverNode={(info) => { setFocusRadarHover(info); props.onHoverNode?.(info); }}
            testId="focus-minimap-radar"
          />
        </div>
        <div class="pixel-world-focus-minimap__route" data-routes={props.renderState().links.length} />
        <div class="pixel-world-focus-minimap__node pixel-world-focus-minimap__node--target sr-only">
          <span>{tr(props.locale(), "目标", "Target")}</span>
          <strong>{surface().next_action.label}</strong>
        </div>
        <div class="pixel-world-focus-minimap__node pixel-world-focus-minimap__node--agent sr-only">
          <span>{tr(props.locale(), "行动体", "Agent")}</span>
          <strong>{activeAgent() ? activeAgentName() : tr(props.locale(), "待分配", "Unassigned")}</strong>
        </div>
        <Show when={selected()}>
          <div class={`pixel-world-focus-minimap__node pixel-world-focus-minimap__node--selected${selected()?.kind === "agent" && selected()?.id === activeAgent() ? " sr-only" : ""}`} data-selected="true">
            <span>{tr(props.locale(), "选中", "Selected")}</span>
            <strong>{selectedName()}</strong>
          </div>
        </Show>
        <div class="pixel-world-focus-minimap__meta" role="group" aria-label={tr(props.locale(), "世界摘要", "World summary")}>
          <span>{isZh() ? `行动体 ${props.renderState().agents.length}` : `Agents ${props.renderState().agents.length}`}</span>
          <span>{isZh() ? `地点 ${props.renderState().locations.length}` : `Locations ${props.renderState().locations.length}`}</span>
          <span>{isZh() ? `路线 ${props.renderState().links.length}` : `Routes ${props.renderState().links.length}`}</span>
          <span>{isZh() ? `矿脉 ${props.renderState().fragment_terrain.length}` : `Veins ${props.renderState().fragment_terrain.length}`}</span>
        </div>
      </div>
    </Show>
  );
}

export function PixelWorldZoomTierControls(props) {
  const [localDensity, setLocalDensity] = createSignal("auto");
  const densityMode = () => normalizeDensityMode(props.densityMode?.() ?? localDensity());
  const isZh = () => core.isLocaleZh(props.locale?.());
  const profile = () => resolveSemanticZoomProfile(props.cameraState?.());
  const badge = () => describeZoomTierBadge(props.cameraState?.(), isZh());
  const stageInfo = () => props.renderState?.() ? resolveWorldDevelopmentStage(props.renderState(), isZh()) : null;
  const densityBadge = () => describeDensityModeBadge(densityMode(), isZh(), stageInfo());
  const handleCycleDensity = () => {
    const next = cycleDensityMode(densityMode());
    setLocalDensity(next);
    props.onChangeDensityMode?.(next);
    if (typeof window !== "undefined") {
      window.dispatchEvent(new CustomEvent("oasis7:pixel-world-density-mode", { detail: { mode: next } }));
    }
  };
  return (
    <Show when={typeof props.onSetZoom === "function"}>
      <span
        class={`pixel-world-zoom-tier-badge pixel-world-zoom-tier-badge--${badge().tier}`}
        data-testid="pixel-world-zoom-tier-badge"
        data-zoom-tier={badge().tier}
      >
        {badge().label}
      </span>
      <button
        type="button"
        class={`pixel-world-zoom-preset-btn${profile().isMacro ? " pixel-world-zoom-preset-btn--active" : ""}`}
        data-testid="pixel-world-zoom-preset-macro"
        aria-pressed={profile().isMacro ? "true" : "false"}
        title={isZh() ? "切换至广角全域战略视角 (52%)" : "Switch to Wide Macro overview (52%)"}
        onClick={() => props.onSetZoom(0.52)}
      >
        0.5×
      </button>
      <button
        type="button"
        class={`pixel-world-zoom-preset-btn${profile().tier === "closeup" ? " pixel-world-zoom-preset-btn--active" : ""}`}
        data-testid="pixel-world-zoom-preset-closeup"
        aria-pressed={profile().tier === "closeup" ? "true" : "false"}
        title={isZh() ? "切换至近距详查视角 (200%)" : "Switch to Close-Up inspection (200%)"}
        onClick={() => props.onSetZoom(2)}
      >
        2×
      </button>
      <button
        type="button"
        class={`pixel-world-zoom-preset-btn${profile().isBlueprint ? " pixel-world-zoom-preset-btn--active" : ""}`}
        data-testid="pixel-world-zoom-preset-blueprint"
        aria-pressed={profile().isBlueprint ? "true" : "false"}
        title={isZh() ? "切换至深距工业蓝图视角 (280%)" : "Switch to Deep Blueprint view (280%)"}
        onClick={() => props.onSetZoom(2.8)}
      >
        3×
      </button>
      <Show when={typeof props.onFitWorld === "function"}>
        <button
          type="button"
          class="pixel-world-zoom-preset-btn pixel-world-zoom-preset-btn--fit"
          data-testid="pixel-world-zoom-fit-all"
          aria-keyshortcuts="f F"
          title={isZh() ? "自动缩放适配全部场上目标 (F)" : "Auto-fit all world entities into view (F)"}
          onClick={() => props.onFitWorld()}
        >
          {isZh() ? "全景" : "Fit"}
        </button>
      </Show>
      <button
        type="button"
        class={`pixel-world-zoom-preset-btn pixel-world-zoom-preset-btn--density pixel-world-zoom-preset-btn--density-${densityBadge().mode}`}
        data-testid="pixel-world-density-cycle"
        data-density-mode={densityBadge().mode}
        title={densityBadge().title}
        onClick={handleCycleDensity}
      >
        {densityBadge().label}
      </button>
      <Show when={props.focusMode?.()}>
        <span class="pixel-world-director-sep" aria-hidden="true" />
        <Show when={typeof props.onDirectorShot === "function"}>
          <button
            type="button"
            class="pixel-world-zoom-preset-btn pixel-world-director-btn"
            data-testid="cinematic-director-shot-hero"
            title={isZh() ? "导演镜头：聚焦主角行动体 (1.72×)" : "Director Shot: Focus Hero Rover (1.72×)"}
            onClick={() => props.onDirectorShot("hero")}
          >
            {isZh() ? "★ 主角" : "★ Hero"}
          </button>
          <button
            type="button"
            class="pixel-world-zoom-preset-btn pixel-world-director-btn pixel-world-director-btn--crisis"
            data-testid="cinematic-director-shot-crisis"
            title={isZh() ? "导演镜头：切入关键危机或前沿目标 (1.48×)" : "Director Shot: Cut to Crisis / Frontier Goal (1.48×)"}
            onClick={() => props.onDirectorShot("crisis")}
          >
            {(() => {
              const rsVal = props.renderState?.() || {};
              const hasCrisis = resolveEffectiveSpatialCrises(rsVal).length > 0
                || (rsVal.visual_hotspots || []).some((h) => h?.kind === "blocker")
                || (rsVal.micro_depot_facilities || []).some((d) => isDepotDegraded(d));
              return hasCrisis
                ? (isZh() ? "⚡ 危机" : "⚡ Crisis")
                : (isZh() ? "◎ 勘探" : "◎ Frontier");
            })()}
          </button>
        </Show>
        <Show when={typeof props.onTogglePureTheater === "function"}>
          <button
            id="viewer-focus-maximize"
            type="button"
            class={`pixel-world-zoom-preset-btn pixel-world-director-btn${props.maximized?.() ? " pixel-world-director-btn--pure-active" : ""}`}
            data-testid="cinematic-director-pure-toggle"
            aria-pressed={props.maximized?.() ? "true" : "false"}
            title={isZh() ? "切换纯净剧场画幅（收起侧栏与雷达）" : "Toggle Pure Theater Frame (hide radar & side chrome)"}
            onClick={() => props.onTogglePureTheater()}
          >
            {props.maximized?.()
              ? (isZh() ? "✦ 退出纯净" : "✦ Exit Pure")
              : (isZh() ? "✦ 纯净" : "✦ Pure")}
          </button>
        </Show>
      </Show>
    </Show>
  );
}
