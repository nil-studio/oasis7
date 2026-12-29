import { Show, createSignal } from "solid-js";
import * as core from "./domain_models/viewer_state_selectors.js";
import { tr } from "./viewer_i18n.js";
import { isPixelWorldFacilityKind } from "./pixel_world_identity.js";
import { worldViewAggregatePosition } from "./pixel_world_world_view.js";
import { formatCompactPositionPair } from "./pixel_world_world_view_inspector.jsx";

const [spatialInspectionRevision, setSpatialInspectionRevision] = createSignal(0);
let activeInspectionGetter = null;

export function registerPixelWorldSpatialInspection(getter) {
  activeInspectionGetter = typeof getter === "function" ? getter : null;
  setSpatialInspectionRevision((n) => n + 1);
  return () => {
    if (activeInspectionGetter === getter) {
      activeInspectionGetter = null;
      setSpatialInspectionRevision((n) => n + 1);
    }
  };
}

export function notifyPixelWorldSpatialInspectionChanged() {
  setSpatialInspectionRevision((n) => n + 1);
}

export function readPixelWorldSpatialInspection() {
  spatialInspectionRevision();
  return typeof activeInspectionGetter === "function" ? activeInspectionGetter() : null;
}

function normalizeNumericPos(rawPos) {
  if (!rawPos || typeof rawPos !== "object") return null;
  const x = Number(rawPos.x_cm);
  const y = Number(rawPos.y_cm);
  if (!Number.isFinite(x) || !Number.isFinite(y)) return null;
  const z = Number.isFinite(Number(rawPos.z_cm)) ? Number(rawPos.z_cm) : 0;
  return { x_cm: x, y_cm: y, z_cm: z };
}

export function resolveSpatialOverlayModule(selection, renderState, worldView) {
  if (!isPixelWorldFacilityKind(selection?.kind) || !selection?.id) return null;
  const raw = core.state.snapshot?.model?.module_visual_entities?.[selection.id] || null;
  if (raw) return { ...raw, id: raw.entity_id || raw.id || selection.id };
  const fromRender = (renderState?.module_visual_entities || []).find((m) => m?.id === selection.id) || null;
  const fromView = (worldView?.entities || []).find(
    (e) => isPixelWorldFacilityKind(e?.kind) && e?.entity_id === selection.id,
  ) || null;
  if (!fromRender && !fromView) return null;
  const record = fromView?.render_record && typeof fromView.render_record === "object" ? fromView.render_record : {};
  const label = [fromRender?.name, fromRender?.label, fromView?.label, record.name, record.label]
    .map((v) => String(v || "").trim())
    .find((v) => v && v !== selection.id) || selection.id;
  return {
    ...record,
    ...(fromRender || {}),
    id: selection.id,
    kind: fromRender?.kind || record.kind || "factory",
    label,
    pos: normalizeNumericPos(fromRender?.pos) || normalizeNumericPos(fromView?.position) || normalizeNumericPos(record.pos) || undefined,
  };
}

export function resolveSpatialOverlayTarget(selection, renderState, worldView, worldViewStale = false) {
  const kind = selection?.kind;
  const id = selection?.id;
  if ((kind !== "industry_aggregate" && kind !== "world_event") || !id) return null;
  if (kind === "industry_aggregate") {
    const raw = (worldView?.aggregates || []).find((a) => a?.aggregate_id === id) || null;
    const projected = (renderState?.industry_aggregates || []).find((a) => a?.id === id) || null;
    if (!raw && !projected) return null;
    const trustedPos = raw ? worldViewAggregatePosition(raw, worldView, worldViewStale) : null;
    const pos = normalizeNumericPos(projected?.pos) || trustedPos || null;
    return {
      kind: "industry_aggregate",
      id,
      raw,
      label: String(raw?.label || projected?.label || id).trim() || id,
      memberCount: raw?.member_count ?? projected?.member_count ?? null,
      freshness: raw?.provenance?.freshness || (worldViewStale ? "last_known" : "current"),
      canDrilldown: Boolean(raw?.drilldown?.bounds),
      canLocate: Boolean(pos),
      pos,
    };
  }
  const raw = (worldView?.events || []).find((e) => e?.event_id === id) || null;
  const projected = (renderState?.world_events || []).find((e) => e?.id === id) || null;
  if (!raw && !projected) return null;
  const pos = normalizeNumericPos(projected?.pos) || (!worldViewStale ? normalizeNumericPos(raw?.position) : null);
  return {
    kind: "world_event",
    id,
    raw,
    label: String(raw?.label || projected?.label || id).trim() || id,
    logicalTime: raw?.logical_time ?? null,
    historical: Boolean(projected?.historical || worldViewStale || raw?.freshness === "last_known"),
    freshness: raw?.freshness || (projected?.historical ? "last_known" : "current"),
    canOpenFeed: Boolean(raw),
    canLocate: Boolean(pos),
    pos,
  };
}

export function PixelWorldSpatialTargetCard(props) {
  const locale = () => (typeof props.locale === "function" ? props.locale() : props.locale);
  const target = () => (typeof props.target === "function" ? props.target() : props.target);
  const coordsLabel = () => formatCompactPositionPair(target()?.pos);
  return (
    <Show when={target()}>
      {(item) => (
        <div
          class="panel panel--nested"
          data-testid="spatial-overlay-inspector-card"
          data-spatial-target-kind={item().kind}
        >
          <div class="panel__header">
            <div class="panel__eyebrow">
              {item().kind === "industry_aggregate"
                ? tr(locale(), "工业聚落核查", "Industrial Cluster Inspection")
                : tr(locale(), "空间事件核查", "Spatial Event Inspection")}
            </div>
            <div class="panel__title">{item().label}</div>
          </div>
          <div class="panel__body stack">
            <div class="badge-row">
              <span class="badge badge--accent">{tr(locale(), "只读观察", "Read-only observation")}</span>
              <Show when={item().kind === "industry_aggregate" && item().memberCount != null}>
                <span class="badge">{tr(locale(), `${item().memberCount} 个对象汇总`, `${item().memberCount} objects summarized`)}</span>
              </Show>
              <Show when={item().kind === "world_event" && item().logicalTime != null}>
                <span class="badge">{tr(locale(), `逻辑时间 ${item().logicalTime}`, `Logical time ${item().logicalTime}`)}</span>
              </Show>
              <Show when={item().coordsLabel || coordsLabel()}>
                <span class="badge badge--diagnostic">{coordsLabel()}</span>
              </Show>
            </div>
            <p class="feedback-detail">
              {item().kind === "industry_aggregate"
                ? tr(locale(), "该区域为空间密度汇总锚点，可居中定位或展开区域检视内部行动体与设施。", "This cluster summarizes dense spatial objects. Center the camera or explore the area to inspect individual entities.")
                : tr(locale(), "该锚点为近期获准空间事件记录，仅供观察与核对世界动态，不直接接收行动指令。", "This anchor marks a recent authorized spatial event for read-only inspection and world-feed cross-checking.")}
            </p>
            <div class="toolbar">
              <Show when={item().canLocate && typeof props.onLocate === "function"}>
                <button
                  type="button"
                  data-testid="spatial-target-card-locate"
                  onClick={() => props.onLocate({ kind: item().kind, id: item().id }, item().pos)}
                >
                  {tr(locale(), "⊕ 视野居中", "⊕ Center View")}
                </button>
              </Show>
              <Show when={item().kind === "industry_aggregate" && item().canDrilldown && typeof props.onDrilldown === "function"}>
                <button
                  type="button"
                  data-testid="spatial-target-card-drilldown"
                  onClick={() => props.onDrilldown(item().raw)}
                >
                  {tr(locale(), "展开区域", "Explore area")}
                </button>
              </Show>
              <Show when={item().kind === "world_event" && item().canOpenFeed && typeof props.onEventFeed === "function"}>
                <button
                  type="button"
                  data-testid="spatial-target-card-feed"
                  onClick={() => props.onEventFeed(item().raw)}
                >
                  {tr(locale(), "查看世界动态", "View world feed")}
                </button>
              </Show>
              <Show when={typeof props.onViewMap === "function"}>
                <button type="button" onClick={() => props.onViewMap()}>
                  {tr(locale(), "返回地图", "View Map")}
                </button>
              </Show>
            </div>
          </div>
        </div>
      )}
    </Show>
  );
}
