import { tr } from "./viewer_i18n.js";
import { Show } from "solid-js";
import { TargetListWindow } from "./target_list_window.jsx";
import * as core from "./domain_models/viewer_state_selectors.js";
import { Badge, EmptyState } from "./viewer_ui_primitives.jsx";
import {
  describeSiteBeaconSummary,
  describeSpatialCrisisSummary,
} from "./pixel_world_beacons_crises.js";
import { formatWorldAxisDistance } from "./pixel_world_radar_minimap.jsx";
import { focusViewerPanel } from "./viewer_navigation.jsx";
import { SelectableActionCard } from "./surfaces/selectable_action_card.jsx";
import { dispatchStagePanToTarget } from "./viewer_command_tactical_cards.jsx";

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
                <TargetListWindow
                  items={props.displayedCrises()}
                  filterKey={props.filterKey?.() || ""}
                  scopeKey={props.scopeKey?.() || ""}
                  locale={locale()}
                  kind="crisis"
                  selectedId={() => (core.state.selectedKind === "spatial_crisis" ? core.state.selectedId : null)}
                >
                  {(crisisEntry) => {
                    const crisis = () => crisisEntry();
                    const meta = () => describeSpatialCrisisSummary(crisis(), isZh());
                    const coords = () => formatPositionTag(crisis().pos);
                    const hostLabel = () => (crisis().location_id ? props.resolveLocationLabel(crisis().location_id) : "");
                    const selected = () => props.isSelectedTarget("spatial_crisis", crisis().id);
                    return (
                      <SelectableActionCard
                        testId={`viewer-select-crisis-${crisis().id}`}
                        selectKind="spatial_crisis"
                        selectId={crisis().id}
                        selected={selected()}
                        title={meta().name}
                        coords={coords()}
                        selectedLabel={tr(locale(), "已选中", "Selected")}
                        quickActionLabel={tr(locale(), "核查 →", "Inspect →")}
                        onSelect={() => {
                          const ref = { kind: "spatial_crisis", id: crisis().id };
                          core.applySelection(ref);
                          dispatchStagePanToTarget(ref, { focusStage: false });
                        }}
                        onOpenSelected={() => focusViewerPanel("viewer-details-panel")}
                      >
                        <div class="badge-row">
                          <span class={meta().name !== crisis().id ? "entity-id sr-only" : "entity-id"}>{crisis().id}</span>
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
                      </SelectableActionCard>
                    );
                  }}
                </TargetListWindow>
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
                <TargetListWindow
                  items={props.displayedBeacons()}
                  filterKey={props.filterKey?.() || ""}
                  scopeKey={props.scopeKey?.() || ""}
                  locale={locale()}
                  kind="beacon"
                  selectedId={() => (core.state.selectedKind === "site_beacon" ? core.state.selectedId : null)}
                >
                  {(bcnEntry) => {
                    const bcn = () => bcnEntry();
                    const summary = () => describeSiteBeaconSummary(bcn(), isZh());
                    const coords = () => formatPositionTag(bcn().pos);
                    const hostId = () => bcn().location_id || bcn().site_id || "";
                    const hostLabel = () => (hostId() ? props.resolveLocationLabel(hostId()) : "");
                    const selected = () => props.isSelectedTarget("site_beacon", bcn().id);
                    const title = () => {
                      const raw = String(bcn().label || "").trim();
                      if (raw && raw !== bcn().id && raw !== bcn().material_kind) return raw;
                      return summary().chip;
                    };
                    return (
                      <SelectableActionCard
                        testId={`viewer-select-beacon-${bcn().id}`}
                        selectKind="site_beacon"
                        selectId={bcn().id}
                        selected={selected()}
                        title={title()}
                        coords={coords()}
                        selectedLabel={tr(locale(), "已选中", "Selected")}
                        quickActionLabel={tr(locale(), "核查 →", "Inspect →")}
                        onSelect={() => {
                          const ref = { kind: "site_beacon", id: bcn().id };
                          core.applySelection(ref);
                          dispatchStagePanToTarget(ref, { focusStage: false });
                        }}
                        onOpenSelected={() => focusViewerPanel("viewer-details-panel")}
                      >
                        <div class="badge-row">
                          <span class={title() !== bcn().id ? "entity-id sr-only" : "entity-id"}>{bcn().id}</span>
                          <Badge class={summary().isBuy ? "badge badge--good" : "badge badge--warn"}>
                            {summary().chip}
                          </Badge>
                          <Show when={bcn().co_located_fulfillable}>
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
                      </SelectableActionCard>
                    );
                  }}
                </TargetListWindow>
              </Show>
            </div>
          </div>
        </Show>
      </div>
    </Show>
  );
}
