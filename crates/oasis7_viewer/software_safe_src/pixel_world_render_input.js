import { pixelWorldDisplayProfile } from "./pixel_world_display_profile.js";
import { budgetPixelWorldDisplay } from "./pixel_world_display_budget.js";
import {
  CRITICAL_DURABILITY_WEAR_PPM,
  SETTLED_LANDMARK_STAMP_BITS,
  SETTLED_LANDMARK_STAMP_SPECS,
  deriveSettledLandmarkStampBits,
  describeSettledLandmarkStamps,
  formatSettledLandmarkFallbackSummary,
  projectSettledLandmarkStamps,
  settledLandmarkSummaryFromStage,
} from "./pixel_world_settled_landmark_stamps.js";
import { $RAW } from "solid-js/store";

export {
  CRITICAL_DURABILITY_WEAR_PPM,
  SETTLED_LANDMARK_STAMP_BITS,
  SETTLED_LANDMARK_STAMP_SPECS,
  deriveSettledLandmarkStampBits,
  describeSettledLandmarkStamps,
  formatSettledLandmarkFallbackSummary,
  settledLandmarkSummaryFromStage,
};
export const PIXEL_WORLD_RENDER_INPUT_VERSION = 1;
export const PIXEL_WORLD_RENDER_INPUT_MAX_BYTES = 256 * 1024;
const MAX_ITEMS = 500;
const raw = value => value?.[$RAW] || value;
const capacity = () => { throw new Error("pixel world display capacity exceeded"); };
const fields = names => Object.fromEntries(names.split(" ").map(key => [key, true]));
const position = fields("x_cm y_cm z_cm");
const relation = fields("kind status source_class freshness label");
const stampFields = fields("settled_landmark_stamp_bits active_smelter_hearth hearth_active slag_subgrade_backfilled subgrade_backfilled durability_ppm subsurface_pocket_revealed pocket_visibility");
const entity = {
  ...fields("id name label kind location_id"), ...stampFields, pos: position,
  resources: true, power: fields("state"), relation, assignment: relation,
  profile: fields("radius_cm"), fragment_profile: { blocks: { blocks: true } },
};
const moduleVisual = { ...fields("entity_id module_id kind factory_kind label"), ...stampFields, power: fields("state"), anchor: true };
const spatialCrisis = { ...fields("crisis_id id kind severity phase status forecast_tick active_from_tick active_until_tick remaining_lead_ticks expected_active_duration_ticks current_tick_inflicts_loss visibility_source location_id label"), pos: position, position, chunk_coord: fields("x y z"), anchor: true, future_or_active_modifier: true, local_stop_loss_preflight: true };
const siteBeacon = { ...fields("beacon_id id site_id location_id is_micro_depot maker_owner_id side material_kind remaining_qty unit_price_electricity_or_oc settlement_currency revision expires_at_tick remaining_ttl_ticks observer_colocated co_located_fulfillable label"), pos: position, position, chunk_coord: fields("x y z") };
const gameplay = {
  ...fields("acceptedIntentDetail acceptedIntentId acceptedIntentScope acceptedIntentSummary acceptedIntentTarget blockerDetail blockerKind blockerLabel executionCauseDetail executionCauseKind executionState executionStateLabel executionSummary goalKind goalTitle lastWorldChange narrativeBlockerDetail narrativeNextStep nextStepHint objective progressDetail progressPercent receiptTargetAgentId"),
  availableActions: true, dilemmaTargetAgentIds: true, recentFeedback: true, recommendedAction: true,
  microDepotFacilities: true, micro_depot_facilities: true,
};

// Only display-owned subtrees reach the bridge. Never enumerate a snapshot or
// an Agent: genomes, decision history, auth and unknown fields stay in the host.
function projectOnce(input, markerLimit) {
  const profile = pixelWorldDisplayProfile(raw(input));
  let nodes = 0;
  function copy(value, schema = true, depth = 0) {
    value = raw(value);
    if (++nodes > profile.nodes) throw new RangeError("pixel world projection budget exceeded");
    if (depth > 16) capacity();
    if (value === undefined) return undefined;
    if (value === null || typeof value === "boolean") return value;
    if (typeof value === "number") { if (!Number.isFinite(value)) capacity(); return value; }
    if (typeof value === "string") { if (value.length > 8192) capacity(); return value; }
    if (Array.isArray(value)) {
      if (value.length > profile.markers) capacity();
      return value.map(item => copy(item, schema, depth + 1));
    }
    if (typeof value !== "object") capacity();
    const result = {};
    const keys = schema === true ? Object.keys(value) : Object.keys(schema);
    if (keys.length > MAX_ITEMS) capacity();
    for (const key of keys) {
      if (key.length > 8192) capacity();
      if (key === "__proto__" || key === "constructor" || key === "prototype") continue;
      let sourceItem = value[key];
      if ((key === "name" || key === "label") && typeof sourceItem === "string") {
        let bounded = "", scalars = 0;
        for (const scalar of sourceItem) { if (scalars++ === 128) break; bounded += scalar; }
        sourceItem = bounded;
      }
      const item = copy(sourceItem, schema === true ? true : schema[key], depth + 1);
      if (item !== undefined) result[key] = item;
    }
    return result;
  }
  const source = raw(input) || {};
  const snapshot = raw(source.snapshot) || {};
  const model = raw(snapshot.model) || {};
  const gpSource = raw(source.gameplay) || {};
  const pgSource = raw(snapshot.player_gameplay) || {};
  const facilities = gpSource.microDepotFacilities || gpSource.micro_depot_facilities || [];
  const reserve = Array.isArray(raw(facilities)) ? raw(facilities).length : 0;
  const budget = budgetPixelWorldDisplay(source, Math.max(0,markerLimit-reserve));
  const pick = group => budget.selected.filter(item=>item.group===group);
  const lists = {agents:[],locations:[]};
  if (!source.worldView) {
    lists.agents = pick("agents").map(item=>copy(item.get(),entity));
    lists.locations = pick("locations").map(item=>copy(item.get(),entity));
  }
  const moduleVisuals = source.worldView ? {} : Object.fromEntries(pick("modules").map(item=>[item.id,copy(item.get(),moduleVisual)]));
  let overlayLabels = 0;
  const capLabel = (row, fallbackKey) => {
    const candidate = typeof row?.label === "string" && row.label.trim() ? row.label : typeof row?.[fallbackKey] === "string" && row[fallbackKey].trim() ? row[fallbackKey] : "";
    let bounded = "", scalars = 0;
    for (const scalar of candidate) { if (scalars++ === 128) break; bounded += scalar; }
    if (!bounded) { delete row.label; return row; }
    if (overlayLabels < profile.labels) { overlayLabels++; row.label = bounded; }
    else row.label = "";
    return row;
  };
  const crisisRoutes = new Set();
  const withEdgePos = row => {
    if (row.anchor?.anchor_kind === "logistics_edge" && typeof row.anchor.target === "string") {
      crisisRoutes.add(row.anchor.target);
      crisisRoutes.add(`logistics_route:${row.anchor.target}`);
      crisisRoutes.add(`route:${row.anchor.target}`);
      if (!source.worldView && !row.pos && !row.position) {
        const mid = budget.edgeMidpoint(row.anchor.target);
        if (mid) row.pos = copy(mid, position);
      }
    }
    return row;
  };
  const priorityOverlayKeys = new Set();
  if ((source.selectedKind === "spatial_crisis" || source.selectedKind === "site_beacon") && typeof source.selectedId === "string" && source.selectedId) {
    priorityOverlayKeys.add(`${source.selectedKind}:${source.selectedId}`);
  }
  const navTarget = raw(source.navigation?.target);
  if ((navTarget?.kind === "spatial_crisis" || navTarget?.kind === "site_beacon") && typeof navTarget?.id === "string" && navTarget.id) {
    priorityOverlayKeys.add(`${navTarget.kind}:${navTarget.id}`);
  }
  const crisisRows = pick("spatial_crises").map(item => [item.key, withEdgePos(copy(item.get(), spatialCrisis))]);
  const beaconRows = pick("site_beacons").map(item => [item.key, copy(item.get(), siteBeacon)]);
  for (const [k, row] of crisisRows) if (priorityOverlayKeys.has(k)) capLabel(row, "kind");
  for (const [k, row] of beaconRows) if (priorityOverlayKeys.has(k)) capLabel(row, "material_kind");
  for (const [k, row] of crisisRows) if (!priorityOverlayKeys.has(k)) capLabel(row, "kind");
  for (const [k, row] of beaconRows) if (!priorityOverlayKeys.has(k)) capLabel(row, "material_kind");
  const crisesOut = crisisRows.map(([, row]) => row);
  const beaconsOut = beaconRows.map(([, row]) => row);
  const hasCrises = (gpSource.visibleSpatialCrises ?? gpSource.visible_spatial_crises ?? pgSource.visible_spatial_crises) !== undefined;
  const hasBeacons = (gpSource.readableSiteBeacons ?? gpSource.readable_site_beacons ?? pgSource.readable_site_beacons) !== undefined;
  const provenance = fields("geometry_source freshness valid_at_source_cut");
  const identity = fields("world_id reorg_epoch event_seq");
  const relationEndpoint = fields("kind id");
  const relations = raw(source.worldView?.relations) || [];
  if (!Array.isArray(relations) || relations.length > 10000) capacity();
  const retainedRelations = source.worldView ? relations.filter(item=>budget.retained.has(`${item.from?.kind}:${item.from?.id}`) && budget.retained.has(`${item.to?.kind}:${item.to?.id}`)) : [];
  if (crisisRoutes.size > 0) retainedRelations.sort((a,b)=>(crisisRoutes.has(b?.relation_id)?1:0)-(crisisRoutes.has(a?.relation_id)?1:0));
  const worldView = source.worldView ? {
    ...copy(source.worldView,fields("schema_version world_id scope_id source_cut request_generation completeness reorg_epoch source_frozen")),
    ...source.worldView.source_binding && {source_binding:copy(source.worldView.source_binding,{version:{
      ...fields("visibility_scope projection_revision"),commit:{world:fields("world_id genesis_digest"),
        binding:fields("provider_world_id branch_id reorg_generation authority_generation permission_generation governing_manifest_ref")}}})},
    ...source.worldView.world_bounds && {world_bounds:copy(source.worldView.world_bounds,fields("width_cm depth_cm height_cm"))},
    entities: budget.selected.filter(item=>["agents","locations","modules"].includes(item.group)).map(item=>copy(item.get(),{...fields("entity_id kind"),render_record:entity,provenance})),
    aggregates:pick("aggregates").map(item=>copy(item.get(),{...fields("aggregate_id label member_count"),position,bounds:fields("min_x_cm max_x_cm min_y_cm max_y_cm min_z_cm max_z_cm"),provenance})),
    events:pick("events").map(item=>copy(item.get(),{...fields("event_id source_class source_cut freshness label"),identity,feed_ref:identity,position})),
    relations: copy(retainedRelations.slice(0,profile.markers),{...fields("relation_id kind source_class status freshness valid_at_source_cut label route_count"),from:relationEndpoint,to:relationEndpoint}),
  } : null;
  const social = raw(model.social_edges) || {};
  const socialKeys = Object.keys(social).sort();
  if (socialKeys.length > 10000) capacity();
  const visibleOwner = owner => {
    owner = raw(owner);
    const kind = owner?.type === "Agent" ? "agent" : owner?.type === "Location" ? "location" : null;
    const id = kind === "agent" ? raw(owner?.data)?.agent_id : raw(owner?.data)?.location_id;
    return kind && budget.retained.has(`${kind}:${id}`);
  };
  const owner = {...fields("type"),data:fields("agent_id location_id")};
  const socialEdges = {};
  for (const id of socialKeys) {
    const edge = raw(social[id]);
    if (!visibleOwner(edge?.from) || !visibleOwner(edge?.to)) continue;
    if (Object.keys(socialEdges).length >= MAX_ITEMS) break;
    socialEdges[id] = copy(edge,{...fields("edge_id lifecycle expires_at_tick relation_kind schema_id weight_bps"),from:owner,to:owner});
  }
  const gameplayDto = copy(gpSource, gameplay);
  if (hasCrises) gameplayDto.visible_spatial_crises = crisesOut;
  if (hasBeacons) gameplayDto.readable_site_beacons = beaconsOut;
  const budgetMeta = copy(budget.metadata);
  if (hasCrises || hasBeacons) budgetMeta.projected_overlay_labels = overlayLabels;
  const settledLandmarkStamps = projectSettledLandmarkStamps(source, budget.retained, profile);
  const dto = {
    schema_version: PIXEL_WORLD_RENDER_INPUT_VERSION,
    display_profile: profile.name,
    ...copy(source, fields("locale selectedKind selectedId worldViewStale")),
    snapshot: {
      ...copy(snapshot, fields("time")),
      ...snapshot.config && { config: copy(snapshot.config, { space: fields("width_cm depth_cm height_cm") }) },
      model: {
        ...!source.worldView && model.module_visual_entities && { module_visual_entities: moduleVisuals },
        ...model.social_edges && { social_edges: socialEdges },
      },
      ...snapshot.player_gameplay && { player_gameplay: copy(snapshot.player_gameplay, { primary_intent: fields("schema_version source_class freshness control_state status intent_id agent_id world_id reorg_epoch logical_time event_seq updated_at") }) },
    },
    lists,
    display_budget: budgetMeta,
    gameplay: gameplayDto,
    ...source.selected && { selected: copy(source.selected, entity) },
    ...source.presentation && { presentation: copy(source.presentation, fields("world_bounds_label marker_truth_note legend_filter density_mode")) },
    ...worldView && { worldView },
    ...source.navigation && { navigation: copy(source.navigation) },
    ...settledLandmarkStamps.length > 0 && { settled_landmark_stamps: settledLandmarkStamps },
  };
  const markerCount = dto.lists.agents.length + dto.lists.locations.length + (worldView?.entities.length || 0) + crisesOut.length + beaconsOut.length;
  if (markerCount > profile.markers) capacity();
  // Validate before crossing WASM; encoded byte count also bounds Unicode data.
  if (new TextEncoder().encode(JSON.stringify(dto)).byteLength > profile.bytes) {
    throw new RangeError("pixel world projection budget exceeded");
  }
  return dto;
}

export function projectPixelWorldRenderInput(input, markerLimit) {
  const profile = pixelWorldDisplayProfile(raw(input));
  if (markerLimit !== undefined && (!Number.isSafeInteger(markerLimit) || markerLimit < 1 || markerLimit > profile.markers)) capacity();
  for (let limit = markerLimit ?? profile.markers; limit >= 1; limit = Math.floor(limit * 0.75)) {
    try { return projectOnce(input, limit); }
    catch (error) {
      if (!(error instanceof RangeError) || error.message !== "pixel world projection budget exceeded") throw error;
    }
  }
  capacity();
}

export function encodePixelWorldRenderInput(input) {
  return JSON.stringify(projectPixelWorldRenderInput(input));
}
