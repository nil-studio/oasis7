import { pixelWorldDisplayProfile } from "./pixel_world_display_profile.js";
import { $RAW } from "solid-js/store";
const raw = value => value?.[$RAW] || value;
const MAX_SOURCE = 10000;
const CHUNK_CM = 2000000;
const fail = () => { throw Error("pixel world display capacity exceeded"); };
const key = (kind, id) => `${kind}:${id}`;
const compare = (a,b) => a < b ? -1 : a > b ? 1 : 0;
const num = v => typeof v === "number" ? v : typeof v === "string" && v.trim() !== "" ? Number(v) : NaN;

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
  const space = raw(view ? view.world_bounds : snapshot.config?.space);
  const width = num(space?.width_cm), depth = num(space?.depth_cm);
  const hasBounds = Number.isFinite(width) && Number.isFinite(depth) && width > 0 && depth > 0;
  const inPoint = p => {
    p = raw(p); const x = num(p?.x_cm), y = num(p?.y_cm), z = num(p?.z_cm ?? 0);
    return Number.isFinite(x) && Number.isFinite(y) && Number.isFinite(z) && x >= 0 && y >= 0 && (!hasBounds || (x <= width && y <= depth));
  };
  const inChunk = c => {
    c = raw(c); const x = num(c?.x), y = num(c?.y), z = num(c?.z ?? 0);
    return Number.isInteger(x) && Number.isInteger(y) && Number.isInteger(z) && x >= 0 && y >= 0 && (!hasBounds || (x * CHUNK_CM <= width && y * CHUNK_CM <= depth));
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
  const hasLoc = id => {
    const loc = id && candidates.get(key("location", id))?.get();
    return inPoint(view ? raw(loc?.render_record)?.pos : loc?.pos);
  };
  const renderableOverlay = (v, isBeacon) => {
    if (!v || (v.phase ?? v.status) === "resolved" || (v.phase ?? v.status) === "expired") return false;
    const anc = raw(v.anchor), edge = anc?.anchor_kind === "logistics_edge" ? String(anc.target || "").split("->") : [];
    return inPoint(v.pos) || inPoint(v.position) || inChunk(v.chunk_coord)
      || (anc?.anchor_kind === "chunk" && inChunk(anc.target))
      || (anc?.type === "absolute" && inPoint(raw(anc.data)?.pos))
      || hasLoc(v.location_id || raw(anc?.data)?.location_id || (isBeacon && facilityLoc.get(v.site_id)))
      || (edge.length === 2 && hasLoc(edge[0]) && hasLoc(edge[1]));
  };
  const crises = raw(gameplay.visibleSpatialCrises ?? gameplay.visible_spatial_crises ?? pg.visible_spatial_crises);
  const beacons = raw(gameplay.readableSiteBeacons ?? gameplay.readable_site_beacons ?? pg.readable_site_beacons);
  if (crises !== undefined) list(crises, "spatial_crisis", "spatial_crises", "crisis_id", 1, v => renderableOverlay(v, false));
  if (beacons !== undefined) list(beacons, "site_beacon", "site_beacons", "beacon_id", 2, v => renderableOverlay(v, true));
  const required = new Set();
  const dilemmaIds = raw(gameplay.dilemmaTargetAgentIds ?? gameplay.dilemma_target_agent_ids) || [];
  if (!Array.isArray(dilemmaIds) || dilemmaIds.length > MAX_SOURCE) fail();
  const wanted = [key(input.selectedKind,input.selectedId), key(input.navigation?.target?.kind,input.navigation?.target?.id),
    ...[gameplay.recommendedAction?.targetAgentId,gameplay.receiptTargetAgentId,gameplay.recentFeedback?.agentId,
      pg.primary_intent?.agent_id,...dilemmaIds].filter(Boolean).map(id=>key("agent",id))];
  function closure(item, result = new Set()) {
    if (!item || result.has(item.key)) return result;
    result.add(item.key);
    const value = item.get();
    const record = view && (item.kind === "agent" || item.kind === "location" || item.kind === "factory") ? raw(value.render_record) : value;
    const anc = raw(record?.anchor);
    const location = record?.location_id || raw(anc?.data)?.location_id || facilityLoc.get(record?.site_id);
    const agent = raw(anc?.data)?.agent_id;
    if (location) closure(candidates.get(key("location",location)),result);
    if (anc?.anchor_kind === "logistics_edge") for (const ep of String(anc.target || "").split("->")) closure(candidates.get(key("location",ep)),result);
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
  return {selected,retained, metadata:{source_counts:sourceCounts,projected_markers:selected.length,
    omitted_markers:candidates.size-selected.length,required_entities:[...required].sort(),
    reason:candidates.size>selected.length ? "marker_budget" : null}};
}
