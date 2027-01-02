import { createSignal, createUniqueId, For, Show } from 'solid-js';
import { pixelWorldSelectionMatches } from './pixel_world_identity.js';
import { worldViewAggregatePosition, worldViewPosition, worldViewRelations } from './pixel_world_world_view.js';

function formatMetricCoordinateCm(rawCm) {
  const numeric = Number(rawCm);
  if (!Number.isFinite(numeric)) {
    return null;
  }
  const abs = Math.abs(numeric);
  if (abs >= 100000) {
    return `${(numeric / 100000).toFixed(1)} km`;
  }
  return `${(numeric / 100).toFixed(1).replace(/\.0$/, '')} m`;
}

export function formatCompactPositionPair(point) {
  if (!point) return null;
  const xNum = Number(point.x_cm);
  const yNum = Number(point.y_cm);
  if (!Number.isFinite(xNum) || !Number.isFinite(yNum)) return null;
  if (Math.max(Math.abs(xNum), Math.abs(yNum)) >= 100000) {
    return `${(xNum / 100000).toFixed(1)}, ${(yNum / 100000).toFixed(1)} km`;
  }
  return `${(xNum / 100).toFixed(1).replace(/\.0$/, '')}, ${(yNum / 100).toFixed(1).replace(/\.0$/, '')} m`;
}

function formatReadablePositionSummary(point) {
  if (!point) return null;
  const x = formatMetricCoordinateCm(point.x_cm);
  const y = formatMetricCoordinateCm(point.y_cm);
  if (!x || !y) return null;
  const zNumeric = Number(point.z_cm);
  const zPart = Number.isFinite(zNumeric) && zNumeric !== 0
    ? ` · Z ${formatMetricCoordinateCm(zNumeric)}`
    : '';
  return `X ${x} · Y ${y}${zPart}`;
}

export function PixelWorldEntityInspector(props) {
  const entity = () => props.view?.entities?.find(value => pixelWorldSelectionMatches(props.selection, value.kind, value.entity_id));
  const point = () => worldViewPosition(entity(),props.view,props.stale,true);
  const readablePosition = () => formatReadablePositionSummary(point());
  return <Show when={entity()}><section aria-label={props.text('对象检查','Object inspection')} class="pixel-world-entity-inspection" tabindex="-1">
    <div class="pixel-world-entity-inspection__head">
      <strong>{entity().label || entity().entity_id}</strong>
      <span class="pixel-world-entity-inspection__badge">{props.text('只读观察','Read-only observation')}</span>
    </div>
    <p class="pixel-world-entity-inspection__meta">{props.kindLabel ? `${props.kindLabel(entity().kind)} · ` : ''}{props.geometryLabel(entity().provenance?.geometry_source)} · {props.freshnessLabel(entity().provenance?.freshness)}</p>
    <Show when={point()} fallback={<p>{props.text('没有当前可信位置；不提供地图定位。','No current trusted position; map location unavailable.')}</p>}>
      <Show when={readablePosition()}>
        {(metric) => <p class="pixel-world-entity-inspection__metric" data-testid="inspector-metric-position">{props.text('世界位置：','World position: ')}{metric()}</p>}
      </Show>
      <details class="pixel-world-entity-inspection__raw-disclosure" data-testid="inspector-raw-cm-disclosure">
        <summary>{props.text('查看原始厘米坐标','View raw cm coordinates')}</summary>
        <p class="pixel-world-entity-inspection__raw">{props.text('显示坐标：','Display coordinates: ')}{point()?.x_cm}, {point()?.y_cm}, {point()?.z_cm} cm</p>
      </details>
    </Show>
  </section></Show>;
}

export function PixelWorldRouteExplorer(props) {
  const [inspected,setInspected] = createSignal(null);
  const routes = () => worldViewRelations(props.view);
  const entity = ref => ref.kind === 'aggregate' ? props.view.aggregates?.find(value=>value.aggregate_id === ref.id) : props.view.entities.find(value => value.kind === ref.kind && value.entity_id === ref.id);
  const label = ref => entity(ref)?.label || ref.id;
  const route = () => routes().find(value => value.relation_id === inspected());
  const point = ref => ref.kind === 'aggregate' ? worldViewAggregatePosition(entity(ref),props.view,props.stale) : worldViewPosition(entity(ref),props.view,props.stale,true);
  const selection = ref => ({kind:ref.kind === 'aggregate' ? 'industry_aggregate' : ref.kind,id:ref.id});
  return <Show when={routes().length}><section class="pixel-world-route-explorer" aria-label={props.text('授权路线','Authorized routes')}>
    <h4>{props.text('路线与端点','Routes and endpoints')}</h4>
    <ul><For each={routes()}>{value=><li class="pixel-world-route-explorer__item">
      <button
        type="button"
        class="pixel-world-exploration__entity-btn"
        aria-pressed={inspected() === value.relation_id ? "true" : "false"}
        onClick={() => setInspected((prev) => (prev === value.relation_id ? null : value.relation_id))}
      >
        {value.label || value.relation_id}
      </button>
      <span class="pixel-world-exploration__entity-meta">{value.status === 'active' ? props.text('可用','Available') : props.text('不可用','Unavailable')} · {props.freshnessLabel(value.freshness)}</span>
      <Show when={value.kind === 'industry_route'}><span class="pixel-world-exploration__entity-meta"> · {Number(value.route_count) === 1 ? props.text('1 条路线汇总','1 route summarized') : `${value.route_count} ${props.text('条路线汇总','routes summarized')}`}</span></Show>
      <span class="pixel-world-route-explorer__endpoints">{label(value.from)} → {label(value.to)}</span>
    </li>}</For></ul>
    <Show when={route()}><div class="pixel-world-route-explorer__detail" role="region" aria-label={props.text('路线检查','Route inspection')}>
      <p>{props.text('路线仅供观察，不会提交行动。','Routes are read-only and do not submit actions.')}</p>
      <For each={[route().from,route().to]}>{ref=>{
        const untrustedId = `route-endpoint-untrusted-${createUniqueId()}`;
        return <div class="pixel-world-exploration__entity-actions">
          <button type="button" onClick={()=>props.onSelect?.(selection(ref))}>{props.text('检查','Inspect')} {label(ref)}</button>
          <button
            type="button"
            disabled={!point(ref)}
            aria-describedby={!point(ref) ? untrustedId : undefined}
            onClick={()=>props.onLocate?.(selection(ref),point(ref))}
          >{props.text('定位','Locate')} {label(ref)}</button>
          <Show when={!point(ref)}>
            <span id={untrustedId} class="pixel-world-exploration__entity-meta">{props.text('无当前可信位置','No current trusted position')}</span>
          </Show>
        </div>;
      }}</For>
    </div></Show>
  </section></Show>;
}
