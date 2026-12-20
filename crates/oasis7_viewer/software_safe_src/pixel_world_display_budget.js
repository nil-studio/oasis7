import { pixelWorldDisplayProfile } from "./pixel_world_display_profile.js";
import { $RAW } from "solid-js/store";
const raw = value => value?.[$RAW] || value;
const MAX_SOURCE = 10000;
const fail = () => { throw Error("pixel world display capacity exceeded"); };
const key = (kind, id) => `${kind}:${id}`;
const compare = (a,b) => a < b ? -1 : a > b ? 1 : 0;

// Read identity/anchor fields only while choosing a bounded display subset.
// Priority tiers: 0 required selection/Dilemma closure > 1 spatial crises > 2 site beacons > 3 ambient.
export function budgetPixelWorldDisplay(input, limit) {
  input = raw(input) || {};
  const profile = pixelWorldDisplayProfile(input);
  limit ??= profile.markers;
  if (!Number.isSafeInteger(limit) || limit < 0 || limit > profile.markers) fail();
  const view = raw(input.worldView);
  const snapshot = raw(input.snapshot) || {};
  const model = raw(snapshot.model) || {};
  const gameplay = raw(input.gameplay) || {};
  const pg = raw(snapshot.player_gameplay) || {};
  const candidates = new Map();
  const counts = {agents:0,locations:0,modules:0,aggregates:0,events:0,spatial_crises:0,site_beacons:0};
  function add(kind, id, get, group, tier = 3) {
    if (candidates.size >= MAX_SOURCE) fail();
    id = String(id ?? "");
    const identity = key(kind, id);
    if (candidates.has(identity)) fail();
    candidates.set(identity, {kind, id, key: identity, get, group, tier});
    counts[group]++;
  }
  function list(values, kind, group, idField = "id", tier = 3, altIdField = "id") {
    values = raw(values) || [];
    if (!Array.isArray(values) || values.length > MAX_SOURCE) fail();
    for (const item of values) {
      const value = raw(item);
      add(kind, value?.[idField] ?? value?.[altIdField], () => value, group, tier);
    }
  }
  if (view) {
    const entities = raw(view.entities) || [];
    if (!Array.isArray(entities) || entities.length > MAX_SOURCE) fail();
    for (const item of entities) {
      const value = raw(item), kind = value?.kind;
      if (kind === "agent" || kind === "location" || kind === "factory") add(kind, value.entity_id, () => value, kind === "agent" ? "agents" : kind === "location" ? "locations" : "modules", 3);
    }
    list(view.aggregates, "aggregate", "aggregates", "aggregate_id", 3);
    list(view.events, "event", "events", "event_id", 3);
  } else {
    list(input.lists?.agents, "agent", "agents", "id", 3);
    list(input.lists?.locations, "location", "locations", "id", 3);
    const modules = raw(model.module_visual_entities) || {};
    const ids = Object.keys(modules);
    if (ids.length > MAX_SOURCE) fail();
    for (const id of ids) add("module_visual", id, () => raw(modules[id]), "modules", 3);
  }
  const crises = raw(gameplay.visibleSpatialCrises ?? gameplay.visible_spatial_crises ?? pg.visible_spatial_crises);
  const beacons = raw(gameplay.readableSiteBeacons ?? gameplay.readable_site_beacons ?? pg.readable_site_beacons);
  if (crises !== undefined) list(crises, "spatial_crisis", "spatial_crises", "crisis_id", 1, "id");
  if (beacons !== undefined) list(beacons, "site_beacon", "site_beacons", "beacon_id", 2, "id");

  const required = new Set();
  const dilemmaIds = raw(gameplay.dilemmaTargetAgentIds ?? gameplay.dilemma_target_agent_ids) || [];
  if (!Array.isArray(dilemmaIds) || dilemmaIds.length > MAX_SOURCE) fail();
  const wanted = [
    key(input.selectedKind, input.selectedId),
    key(input.navigation?.target?.kind, input.navigation?.target?.id),
    ...[
      gameplay.recommendedAction?.targetAgentId,
      gameplay.receiptTargetAgentId,
      gameplay.recentFeedback?.agentId,
      pg.primary_intent?.agent_id,
      ...dilemmaIds,
    ].filter(Boolean).map(id => key("agent", id)),
  ];
  function closure(item, result = new Set()) {
    if (!item || result.has(item.key)) return result;
    result.add(item.key);
    const value = item.get();
    const record = view && (item.kind === "agent" || item.kind === "location" || item.kind === "factory") ? raw(value.render_record) : value;
    const location = record?.location_id || raw(record?.anchor)?.data?.location_id;
    const agent = raw(record?.anchor)?.data?.agent_id;
    if (location) closure(candidates.get(key("location", location)), result);
    if (agent) closure(candidates.get(key("agent", agent)), result);
    return result;
  }
  for (const id of wanted) for (const dependent of closure(candidates.get(id))) required.add(dependent);
  if (required.size > limit) fail();
  const retained = new Set(required);
  const prioritized = [...candidates.values()].sort((a, b) => (a.tier - b.tier) || compare(a.key, b.key));
  for (const item of prioritized) {
    const needed = [...closure(item)].filter(id => !retained.has(id));
    if (retained.size + needed.length <= limit) for (const id of needed) retained.add(id);
  }
  const ordered = [...candidates.values()].sort((a, b) => compare(a.key, b.key));
  const selected = ordered.filter(item => retained.has(item.key));
  const countsOut = crises === undefined && beacons === undefined
    ? {agents:counts.agents,locations:counts.locations,modules:counts.modules,aggregates:counts.aggregates,events:counts.events}
    : counts;
  return {selected, retained, metadata: {source_counts: countsOut, projected_markers: selected.length,
    omitted_markers: candidates.size - selected.length, required_entities: [...required].sort(),
    reason: candidates.size > selected.length ? "marker_budget" : null}};
}
