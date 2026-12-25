import { tr } from "./viewer_i18n.js";
import { For, Show } from "solid-js";
import * as core from "./legacy_core.js";
import { Badge, EmptyState } from "./viewer_ui_primitives.jsx";
import {
  describeSiteBeaconSummary,
  describeSpatialCrisisSummary,
} from "./pixel_world_beacons_crises.js";
import { formatWorldAxisDistance } from "./pixel_world_radar_minimap.jsx";
import { focusViewerPanel } from "./viewer_navigation.jsx";


function formatPositionTag(pos) {
  if (!pos || typeof pos !== "object") return "";
  const xDist = formatWorldAxisDistance(pos.x_cm ?? pos.xCm);
  const yDist = formatWorldAxisDistance(pos.y_cm ?? pos.yCm);
  return xDist && yDist ? `${xDist}, ${yDist}` : "";
}

export function TargetsBeaconsCrisesSection(props) {
  const locale = () => props.locale();
  const isZh = () => core.isLocaleZh(locale());
  const showBeacons = () =>
    props.hasBeacons()
    && (props.activeCategory() === "all" || props.activeCategory() === "beacon");
  const showCrises = () =>
    props.hasCrises()
    && (props.activeCategory() === "all" || props.activeCategory() === "alerts" || props.activeCategory() === "beacon");

  return (
    <Show when={showBeacons() || showCrises()}>
      <div class="stack" data-testid="targets-beacons-crises-section">
        <Show when={showCrises()}>
          <div>
            <div class="panel__title panel__title--spaced">
              {tr(locale(), "空间危机锋面", "Spatial Crises")}
            </div>
            <div class="list">
              <Show
                when={props.displayedCrises().length > 0}
                fallback={(
                  <EmptyState class="filter-empty-state">
                    <span>{tr(locale(), "没有匹配当前筛选条件的空间危机。", "No spatial crises match the current filter.")}</span>
                    <button
                      type="button"
                      class="route-handoff-btn"
                      data-testid="viewer-clear-crises-filter"
                      onClick={props.onClearFilter}
                    >
                      {tr(locale(), "清空筛选", "Clear filter")}
                    </button>
                  </EmptyState>
                )}
              >
                <For each={props.displayedCrises()}>
                  {(crisis) => {
                    const meta = () => describeSpatialCrisisSummary(crisis, isZh());
                    const coords = () => formatPositionTag(crisis.pos);
                    const hostLabel = () => (crisis.location_id ? props.resolveLocationLabel(crisis.location_id) : "");
                    const selected = () => props.isSelectedTarget("spatial_crisis", crisis.id);
                    return (
                      <button
                        type="button"
                        class="list-item"
                        data-testid={`viewer-select-crisis-${crisis.id}`}
                        data-select-kind="spatial_crisis"
                        data-select-id={crisis.id}
                        data-selected={selected()}
                        aria-pressed={selected() ? "true" : "false"}
                        onClick={() => core.applySelection({ kind: "spatial_crisis", id: crisis.id })}
                        onDblClick={() => { core.applySelection({ kind: "spatial_crisis", id: crisis.id }); focusViewerPanel("viewer-details-panel"); }}
                      >
                        <div class="list-item__header">
                          <div class="list-item__title">{meta().name}</div>
                          <div class="target-card__header-pills">
                            <Show when={coords()}>
                              <span class="target-card__coords-pill" data-testid="target-card-coords">{coords()}</span>
                            </Show>
                            <Show when={selected()}>
                              <span class="list-item__selected-label">{tr(locale(), "已选中", "Selected")}</span>
                              <span role="link" tabIndex={0} class="list-item__quick-command" data-testid="target-card-open-command" onClick={(e) => { e.stopPropagation(); focusViewerPanel("viewer-details-panel"); }} onKeyDown={(e) => { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); e.stopPropagation(); focusViewerPanel("viewer-details-panel"); } }}>{tr(locale(), "核查 →", "Inspect →")}</span>
                            </Show>
                          </div>
                        </div>
                        <div class="badge-row">
                          <span class={meta().name !== crisis.id ? "entity-id sr-only" : "entity-id"}>{crisis.id}</span>
                          <Badge class="badge badge--warn">{meta().chip}</Badge>
                          <Show when={meta().detail}>
                            <Badge>{meta().detail}</Badge>
                          </Show>
                        </div>
                        <Show when={hostLabel()}>
                          <div class="list-item__meta">
                            {tr(locale(), `关联扇区: ${hostLabel()}`, `Affected Sector: ${hostLabel()}`)}
                          </div>
                        </Show>
                      </button>
                    );
                  }}
                </For>
              </Show>
            </div>
          </div>
        </Show>

        <Show when={showBeacons()}>
          <div>
            <div class="panel__title panel__title--spaced">
              {tr(locale(), "供需信标挂单", "Trade Beacons")}
            </div>
            <div class="list">
              <Show
                when={props.displayedBeacons().length > 0}
                fallback={(
                  <EmptyState class="filter-empty-state">
                    <span>{tr(locale(), "没有匹配当前筛选条件的供需信标。", "No trade beacons match the current filter.")}</span>
                    <button
                      type="button"
                      class="route-handoff-btn"
                      data-testid="viewer-clear-beacons-filter"
                      onClick={props.onClearFilter}
                    >
                      {tr(locale(), "清空筛选", "Clear filter")}
                    </button>
                  </EmptyState>
                )}
              >
                <For each={props.displayedBeacons()}>
                  {(bcn) => {
                    const summary = () => describeSiteBeaconSummary(bcn, isZh());
                    const coords = () => formatPositionTag(bcn.pos);
                    const hostId = () => bcn.location_id || bcn.site_id || "";
                    const hostLabel = () => (hostId() ? props.resolveLocationLabel(hostId()) : "");
                    const selected = () => props.isSelectedTarget("site_beacon", bcn.id);
                    const title = () => {
                      const raw = String(bcn.label || "").trim();
                      if (raw && raw !== bcn.id && raw !== bcn.material_kind) return raw;
                      return summary().chip;
                    };
                    return (
                      <button
                        type="button"
                        class="list-item"
                        data-testid={`viewer-select-beacon-${bcn.id}`}
                        data-select-kind="site_beacon"
                        data-select-id={bcn.id}
                        data-selected={selected()}
                        aria-pressed={selected() ? "true" : "false"}
                        onClick={() => core.applySelection({ kind: "site_beacon", id: bcn.id })}
                        onDblClick={() => { core.applySelection({ kind: "site_beacon", id: bcn.id }); focusViewerPanel("viewer-details-panel"); }}
                      >
                        <div class="list-item__header">
                          <div class="list-item__title">{title()}</div>
                          <div class="target-card__header-pills">
                            <Show when={coords()}>
                              <span class="target-card__coords-pill" data-testid="target-card-coords">{coords()}</span>
                            </Show>
                            <Show when={selected()}>
                              <span class="list-item__selected-label">{tr(locale(), "已选中", "Selected")}</span>
                              <span role="link" tabIndex={0} class="list-item__quick-command" data-testid="target-card-open-command" onClick={(e) => { e.stopPropagation(); focusViewerPanel("viewer-details-panel"); }} onKeyDown={(e) => { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); e.stopPropagation(); focusViewerPanel("viewer-details-panel"); } }}>{tr(locale(), "核查 →", "Inspect →")}</span>
                            </Show>
                          </div>
                        </div>
                        <div class="badge-row">
                          <span class={title() !== bcn.id ? "entity-id sr-only" : "entity-id"}>{bcn.id}</span>
                          <Badge class={summary().isBuy ? "badge badge--good" : "badge badge--warn"}>
                            {summary().chip}
                          </Badge>
                          <Show when={bcn.co_located_fulfillable}>
                            <Badge class="badge badge--accent">
                              {tr(locale(), "✓ 同址可交割", "✓ Co-located")}
                            </Badge>
                          </Show>
                        </div>
                        <div class="list-item__meta">
                          {[
                            hostLabel() ? tr(locale(), `宿主微仓: ${hostLabel()}`, `Host Depot: ${hostLabel()}`) : "",
                            summary().detail,
                          ].filter(Boolean).join(" · ")}
                        </div>
                      </button>
                    );
                  }}
                </For>
              </Show>
            </div>
          </div>
        </Show>
      </div>
    </Show>
  );
}
