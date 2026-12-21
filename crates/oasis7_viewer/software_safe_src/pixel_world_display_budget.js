import { pixelWorldDisplayProfile } from "./pixel_world_display_profile.js";
import { $RAW } from "solid-js/store";
const raw = value => value?.[$RAW] || value;
const MAX_SOURCE = 10000;
const CHUNK_CM = 2000000;
const fail = () => { throw Error("pixel world display capacity exceeded"); };
const key = (kind, id) => `${kind}:${id}`;
const compare = (a,b) => a < b ? -1 : a > b ? 1 : 0;
const num = v => {
  const n = typeof v === "number" ? v : typeof v === "string" && v.trim() !== "" ? Number(v) : NaN;
  return Number.isFinite(n) && Math.abs(n) <= Number.MAX_SAFE_INTEGER ? n : NaN;
};
const viewNum = v => typeof v === "number" ? num(v) : typeof v === "string" && /^-?\d+$/.test(v) ? num(v) : NaN;
const ROUTE_KINDS = new Set(["route","logistics_route","supply_route","delivery_route"]);

export function resolveLogisticsEdgeRoute(input, routeId) {
  if (typeof routeId !== "string" || !routeId) return null;
  input = raw(input) || {};
  const view = raw(input.worldView);
  if (view) {
    if (input.worldViewStale === true || typeof view.source_cut !== "string" || !view.source_cut) return null;
    const relations = raw(view.relations) || [];
    if (!Array.isArray(relations) || relations.length > MAX_SOURCE) return null;
    const rel = relations.map(raw).find(r => (r?.relation_id === routeId || r?.relation_id === `logistics_route:${routeId}` || r?.relation_id === `route:${routeId}`)
      && ROUTE_KINDS.has(r?.kind) && r?.source_class === "runtime_projection" && r?.status === "active" && r?.freshness === "current"
      && typeof r?.valid_at_source_cut === "string" && r.valid_at_source_cut === view.source_cut
      && ["agent","location","factory"].includes(raw(r.from)?.kind) && ["agent","location","factory"].includes(raw(r.to)?.kind));
    if (rel) return [key(raw(rel.from).kind, raw(rel.from).id), key(raw(rel.to).kind, raw(rel.to).id)];
    const split = routeId.split("->");
    return split.length === 2 && split[0] && split[1] ? [key("location", split[0]), key("location", split[1])] : null;
  }
  const snapshot = raw(input.snapshot) || {}, model = raw(snapshot.model) || {}, gameplay = raw(input.gameplay) || {};
  const routes = raw(model.logistics_routes ?? snapshot.logistics_routes ?? gameplay.logistics_routes);
  const route = routes && !Array.isArray(routes) ? raw(routes[routeId]) : Array.isArray(routes) ? routes.map(raw).find(r => r?.route_id === routeId) : null;
  if (!route || route.available === false) return null;
  const facilities = raw(gameplay.microDepotFacilities ?? gameplay.micro_depot_facilities) || [];
  const siteAuths = raw(model.factory_site_authorities) || {};
  const siteLoc = sid => {
    const auth = raw(siteAuths[sid]);
    if (auth && auth.active !== false && auth.location_id) return auth.location_id;
    const fac = Array.isArray(facilities) ? facilities.map(raw).find(f => (f?.facility_id ?? f?.facilityId) === sid) : null;
    return fac?.location_id ?? fac?.locationId ?? null;
  };
  const ledgerKey = ledger => {
    if (typeof ledger !== "string") return null;
    if (ledger.startsWith("agent:")) return key("agent", ledger.slice(6));
    if (ledger.startsWith("location:")) return key("location", ledger.slice(9));
    if (ledger.startsWith("factory:")) return model.module_visual_entities && raw(model.module_visual_entities)[ledger.slice(8)] ? key("module_visual", ledger.slice(8)) : siteLoc(raw(raw(model.factories)?.[ledger.slice(8)])?.site_id) ? key("location", siteLoc(raw(raw(model.factories)?.[ledger.slice(8)])?.site_id)) : null;
    if (ledger.startsWith("site:")) { const lid = siteLoc(ledger.slice(5)); return lid ? key("location", lid) : null; }
    return null;
  };
  const fromKey = ledgerKey(route.from_ledger), toKey = ledgerKey(route.to_ledger);
  if (fromKey && toKey) return [fromKey, toKey];
  const split = routeId.split("->");
  return split.length === 2 && split[0] && split[1] ? [key("location", split[0]), key("location", split[1])] : null;
}

// Read identity/anchor fields only while choosing a bounded display subset.
// Authorization, viewport queries and complete Targets lists remain upstream.
export function budgetPixelWorldDisplay(input, limit) {
  input = raw(input) || {};
  const profile=pixelWorldDisplayProfile(input);
  limit ??= profile.markers;
  if (!Number.isSafeInteger(limit) || limit<0 || limit>profile.markers) fail();
  const view = raw(input.worldView);
  const snapshot = raw(input.snapshot) || {};
  const model = raw(snapshot.model) || {};
  const useViewSpace = Boolean(view && raw(view.world_bounds)?.width_cm !== undefined);
  const space = raw(useViewSpace ? view.world_bounds : snapshot.config?.space);
  const sNum = useViewSpace ? viewNum : (v => typeof v === "number" ? num(v) : NaN);
  const width = sNum(space?.width_cm), depth = sNum(space?.depth_cm), height = sNum(space?.height_cm);
  const hasBounds = Number.isFinite(width) && Number.isFinite(depth) && Number.isFinite(height) && width > 0 && depth > 0 && height > 0;
  const parsePoint = p => {
    p = raw(p); const x = num(p?.x_cm), y = num(p?.y_cm), z = num(p?.z_cm ?? 0);
    return Number.isFinite(x) && Number.isFinite(y) && Number.isFinite(z) && x >= 0 && y >= 0 && (!hasBounds || (x <= width && y <= depth)) ? {x_cm: x, y_cm: y, z_cm: z} : null;
  };
  const parseEntityPos = (p, isViewEntity) => {
    p = raw(p);
    if (!p || typeof p !== "object") return null;
    const f = isViewEntity ? viewNum : (v => typeof v === "number" ? num(v) : NaN);
    const x = f(p.x_cm), y = f(p.y_cm), z = f(p.z_cm);
    return Number.isFinite(x) && Number.isFinite(y) && Number.isFinite(z) && x >= 0 && y >= 0 && (!hasBounds || (x <= width && y <= depth)) ? {x_cm: x, y_cm: y, z_cm: z} : null;
  };
  const inPoint = p => parsePoint(p) !== null;
  const inChunk = c => {
    c = raw(c); const x = num(c?.x), y = num(c?.y), z = num(c?.z ?? 0);
    return Number.isInteger(x) && Number.isInteger(y) && Number.isInteger(z) && x >= 0 && y >= 0 && (!hasBounds || (x * CHUNK_CM <= width && y * CHUNK_CM <= depth));
  };
  const currentCut = view && input.worldViewStale !== true && typeof view.source_cut === "string" && view.source_cut.length > 0 ? view.source_cut : null;
  const isCurrentViewEntity = v => {
    const rec = raw(v?.render_record), prov = raw(v?.provenance);
    return Boolean(currentCut && rec && typeof rec === "object" && !Array.isArray(rec)
      && (prov?.geometry_source === "authoritative" || prov?.geometry_source === "location_derived")
      && prov?.freshness === "current" && prov?.valid_at_source_cut === currentCut);
  };
  const candidates = new Map();
  const counts = {agents:0,locations:0,modules:0,aggregates:0,events:0,spatial_crises:0,site_beacons:0};
  function add(kind, id, get, group, tier = 3) {
    if (candidates.size >= MAX_SOURCE) fail();
    id = String(id ?? "");
    const identity = key(kind,id);
    if (candidates.has(identity)) fail();
    candidates.set(identity,{kind,id,key:identity,get,group,tier});
    counts[group]++;
  }
  function list(values, kind, group, idField = "id", tier = 3, pred = null) {
    values = raw(values) || [];
    if (!Array.isArray(values) || values.length > MAX_SOURCE) fail();
    for (const item of values) {
      const value = raw(item);
      if (pred && !pred(value)) continue;
      add(kind, value?.[idField] ?? value?.id, ()=>value, group, tier);
    }
  }
  if (view) {
    const entities = raw(view.entities) || [];
    if (!Array.isArray(entities) || entities.length > MAX_SOURCE) fail();
    for (const item of entities) {
      const value = raw(item), kind = value?.kind;
      if (kind === "agent" || kind === "location" || kind === "factory") add(kind,value.entity_id,()=>value,kind === "agent" ? "agents" : kind === "location" ? "locations" : "modules");
    }
    list(view.aggregates,"aggregate","aggregates","aggregate_id");
    list(view.events,"event","events","event_id");
  } else {
    list(input.lists?.agents,"agent","agents");
    list(input.lists?.locations,"location","locations");
    const modules = raw(model.module_visual_entities) || {};
    const ids = Object.keys(modules);
    if (ids.length > MAX_SOURCE) fail();
    for (const id of ids) add("module_visual",id,()=>raw(modules[id]),"modules");
  }
  const gameplay = raw(input.gameplay) || {};
  const pg = raw(snapshot.player_gameplay) || {};
  const facilities = raw(gameplay.microDepotFacilities ?? gameplay.micro_depot_facilities) || [];
  const facilityLoc = new Map(Array.isArray(facilities) ? facilities.map(f => { f = raw(f); return [f?.facility_id ?? f?.facilityId, f?.location_id ?? f?.locationId]; }).filter(([a,b]) => a && b) : []);
  const candidatePoint = (idKey, depth = 0) => {
    if (!idKey || depth > 3) return null;
    const item = candidates.get(idKey); if (!item) return null;
    const v = item.get(), isViewEntity = Boolean(view && (item.kind === "agent" || item.kind === "location" || item.kind === "factory"));
    if (isViewEntity && !isCurrentViewEntity(v)) return null;
    const rec = isViewEntity ? raw(v?.render_record) : v;
    if (item.kind === "module_visual") {
      const anc = raw(rec?.anchor), data = raw(anc?.data);
      if (anc?.type === "absolute") return parseEntityPos(data?.pos, false);
      if (anc?.type === "location") return data?.location_id ? candidatePoint(key("location", data.location_id), depth + 1) : null;
      if (anc?.type === "agent") return data?.agent_id ? candidatePoint(key("agent", data.agent_id), depth + 1) : null;
      return null;
    }
    const direct = parseEntityPos(rec?.pos, isViewEntity);
    if (direct || item.kind === "location") return direct;
    return rec?.location_id ? candidatePoint(key("location", rec.location_id), depth + 1) : null;
  };
  const edgeMidpoint = routeId => {
    const eps = resolveLogisticsEdgeRoute(input, routeId);
    if (!eps) return null;
    const a = candidatePoint(eps[0]), b = candidatePoint(eps[1]);
    return a && b ? {x_cm: 0.5 * (a.x_cm + b.x_cm), y_cm: 0.5 * (a.y_cm + b.y_cm), z_cm: 0.5 * (a.z_cm + b.z_cm)} : null;
  };
  const hasLoc = id => id && candidatePoint(key("location", id)) !== null;
  const renderableOverlay = (v, isBeacon) => {
    if (!v) return false;
    const state = isBeacon ? v.status : (v.phase ?? v.status);
    if (isBeacon ? ["resolved","expired","cancelled","closed"].includes(state) : ["resolved","expired"].includes(state)) return false;
    const anc = raw(v.anchor);
    return inPoint(v.pos) || inPoint(v.position) || inChunk(v.chunk_coord)
      || (anc?.anchor_kind === "chunk" && inChunk(anc.target))
      || (anc?.type === "absolute" && inPoint(raw(anc.data)?.pos))
      || hasLoc(v.location_id || raw(anc?.data)?.location_id || (isBeacon && facilityLoc.get(v.site_id)))
      || (anc?.anchor_kind === "logistics_edge" && edgeMidpoint(anc.target) !== null);
  };
  const crises = raw(gameplay.visibleSpatialCrises ?? gameplay.visible_spatial_crises ?? pg.visible_spatial_crises);
  const beacons = raw(gameplay.readableSiteBeacons ?? gameplay.readable_site_beacons ?? pg.readable_site_beacons);
  if (crises !== undefined) list(crises, "spatial_crisis", "spatial_crises", "crisis_id", 1, v => renderableOverlay(v, false));
  if (beacons !== undefined) list(beacons, "site_beacon", "site_beacons", "beacon_id", 2, v => renderableOverlay(v, true));
  const required = new Set();
  const inbox = raw(pg.dilemma_inbox ?? pg.dilemmaInbox ?? gameplay.dilemma_inbox ?? gameplay.dilemmaInbox);
  const inboxCards = raw(inbox?.cards) || [];
  if (!Array.isArray(inboxCards) || inboxCards.length > MAX_SOURCE) fail();
  const explicitDilemmaIds = raw(gameplay.dilemmaTargetAgentIds ?? gameplay.dilemma_target_agent_ids) || [];
  if (!Array.isArray(explicitDilemmaIds) || explicitDilemmaIds.length > MAX_SOURCE) fail();
  const dilemmaIds = [
    ...inboxCards.map(c => { c = raw(c); const cause = raw(c?.escalation_cause ?? c?.escalationCause); return c?.agent_id ?? c?.agentId ?? cause?.agent_id ?? cause?.agentId; }),
    ...explicitDilemmaIds,
  ].filter(id => typeof id === "string" && id.length > 0);
  const wanted = [key(input.selectedKind,input.selectedId), key(input.navigation?.target?.kind,input.navigation?.target?.id),
    ...[gameplay.recommendedAction?.targetAgentId,gameplay.receiptTargetAgentId,gameplay.recentFeedback?.agentId,
      pg.primary_intent?.agent_id,...dilemmaIds].filter(Boolean).map(id=>key("agent",id))];
  function closure(item, result = new Set()) {
    if (!item || result.has(item.key)) return result;
    result.add(item.key);
    const value = item.get();
    const isViewEntity = Boolean(view && (item.kind === "agent" || item.kind === "location" || item.kind === "factory"));
    if (isViewEntity && !isCurrentViewEntity(value)) return result;
    const record = isViewEntity ? raw(value.render_record) : value;
    const isOverlay = item.kind === "spatial_crisis" || item.kind === "site_beacon";
    const anc = raw(record?.anchor);
    const location = record?.location_id || raw(anc?.data)?.location_id || (!isViewEntity ? facilityLoc.get(record?.site_id) : null);
    const agent = !isViewEntity ? raw(anc?.data)?.agent_id : null;
    if (location && (!isOverlay || hasLoc(location))) closure(candidates.get(key("location",location)),result);
    if (anc?.anchor_kind === "logistics_edge") {
      const eps = resolveLogisticsEdgeRoute(input, anc.target);
      if (eps && (!isOverlay || (candidatePoint(eps[0]) && candidatePoint(eps[1])))) for (const ep of eps) closure(candidates.get(ep),result);
    }
    if (agent) closure(candidates.get(key("agent",agent)),result);
    return result;
  }
  for (const id of wanted) for (const dependent of closure(candidates.get(id))) required.add(dependent);
  if (required.size > limit) fail();
  const retained = new Set(required);
  const prioritized = [...candidates.values()].sort((a,b)=>(a.tier-b.tier) || compare(a.key,b.key));
  for (const item of prioritized) {
    const needed = [...closure(item)].filter(id=>!retained.has(id));
    if (retained.size + needed.length <= limit) for (const id of needed) retained.add(id);
  }
  const ordered = [...candidates.values()].sort((a,b)=>compare(a.key,b.key));
  const selected = ordered.filter(item=>retained.has(item.key));
  const sourceCounts = crises === undefined && beacons === undefined
    ? {agents:counts.agents,locations:counts.locations,modules:counts.modules,aggregates:counts.aggregates,events:counts.events} : counts;
  return {selected,retained,edgeMidpoint,metadata:{source_counts:sourceCounts,projected_markers:selected.length,
    omitted_markers:candidates.size-selected.length,required_entities:[...required].sort(),
    reason:candidates.size>selected.length ? "marker_budget" : null}};
}
