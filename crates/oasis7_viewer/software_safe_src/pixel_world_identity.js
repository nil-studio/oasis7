import {
  describeSiteBeaconSummary,
  describeSpatialCrisisSummary,
  resolveEffectiveSiteBeacons,
  resolveEffectiveSpatialCrises,
} from "./pixel_world_beacons_crises.js";

export function isPixelWorldFacilityKind(kind) {
  return kind === "module_visual" || kind === "factory";
}

export function pixelWorldSelectionMatches(selection, kind, id) {
  if (!selection?.kind || !selection?.id || selection.id !== id) return false;
  if (isPixelWorldFacilityKind(kind)) return isPixelWorldFacilityKind(selection.kind);
  return selection.kind === kind;
}

function agentIdentityParts(agent, fallbackId = "") {
  const id = String(agent?.id || fallbackId || "").trim();
  const explicitLabel = String(agent?.name || agent?.label || "").trim();
  return {
    id,
    explicitLabel,
    hasExplicitLabel: Boolean(explicitLabel && explicitLabel !== id),
  };
}

function humanizeAgentId(id) {
  const slug = id.match(/^agent[-_](.+)$/i)?.[1] || "";
  if (!slug) return "";
  const words = slug
    .replace(/[-_]+/g, " ")
    .trim()
    .split(/\s+/)
    .filter(Boolean)
    .map((word) => `${word.slice(0, 1).toUpperCase()}${word.slice(1)}`);
  return words.length > 0 ? `Agent ${words.join(" ")}` : "";
}

function stableMarkerHash(value) {
  let hash = 2166136261;
  for (const character of String(value)) {
    hash ^= character.codePointAt(0);
    hash = Math.imul(hash, 16777619);
  }
  return (hash >>> 0).toString(36).toUpperCase().padStart(4, "0").slice(-4);
}

/**
 * Return a compact, deterministic marker code for a rendered entity.
 *
 * The visible token is deliberately short, while the stable hash keeps
 * same-label entities distinguishable without depending on array order.
 */
export function pixelWorldEntityMarkerCode(entity, fallbackId = "", kind = "agent") {
  const id = String(entity?.id || fallbackId || "unknown").trim() || "unknown";
  const prefix = kind === "location" ? "L" : isPixelWorldFacilityKind(kind) ? "M" : "A";
  // The runtime entity domain uses `agent-<n>` and `loc-<n>`. Keep those
  // compact codes, while preserving distinct codes for compatibility-shaped
  // IDs such as `agent_0` that are not the canonical runtime spelling.
  const numericId = kind === "location"
    ? id.match(/^loc-(\d+)$/i)?.[1]
    : id.match(/^agent-(\d+)$/i)?.[1];
  if (numericId) {
    return `${prefix}${numericId}`;
  }
  const token = id
    .replace(/^(?:agent|location|loc)[-_]?/i, "")
    .replace(/[^a-z0-9]+/gi, "")
    .toUpperCase()
    .slice(0, 4) || "X";
  return `${prefix}${token}-${stableMarkerHash(`${kind}:${id}`)}`;
}

export function pixelWorldReadableModuleLabel(module, fallbackId = "", isLocaleZh = false) {
  const id = String(module?.id || module?.entity_id || fallbackId || "").trim();
  const explicitLabel = String(module?.name || module?.label || "").trim();
  if (explicitLabel && explicitLabel !== id) return explicitLabel;
  const kind = String(module?.kind || "artifact").trim() || "artifact";
  return isLocaleZh ? `模块 ${kind}:${id}` : `${kind}:${id}`;
}

export function pixelWorldReadableAgentLabel(agent, fallbackId = "", isLocaleZh = false) {
  const { id, explicitLabel, hasExplicitLabel } = agentIdentityParts(agent, fallbackId);
  const numericAgentId = id.match(/^agent[-_](\d+)$/i);
  const label = hasExplicitLabel
    ? explicitLabel
    : numericAgentId
      ? `Agent ${numericAgentId[1]}`
      : humanizeAgentId(id) || explicitLabel || id;
  if (!isLocaleZh) return label;
  if (hasExplicitLabel) {
    const explicitNumericAgent = label.match(/^Agent (\d+)$/i);
    return explicitNumericAgent ? `行动体 ${explicitNumericAgent[1]}` : label;
  }
  const generatedAgent = label.match(/^Agent (.+)$/i);
  return generatedAgent ? `行动体 ${generatedAgent[1]}` : label;
}

export function pixelWorldReadableLocationLabel(location, fallbackId = "", isLocaleZh = false) {
  const id = String(location?.id || fallbackId || "").trim();
  const explicitLabel = String(location?.name || location?.label || "").trim();
  if (explicitLabel && explicitLabel !== id) return explicitLabel;
  const numericLocationId = id.match(/^(?:location|loc)[-_](\d+)$/i);
  if (numericLocationId) return isLocaleZh ? `地点 ${numericLocationId[1]}` : `Location ${numericLocationId[1]}`;
  return explicitLabel || id;
}

export function pixelWorldReadableEntityText(text, visualState, isLocaleZh = false) {
  return String(text || "").replace(/\bagent[-_][a-z0-9]+(?:[-_][a-z0-9]+)*\b/gi, (id) => {
    const agent = visualState?.agents?.find((candidate) => candidate.id === id);
    if (!agent) return id;
    return pixelWorldReadableAgentLabel(agent, id, isLocaleZh);
  });
}

export function pixelWorldSelectedEntityLabel(visualState, selection, isLocaleZh = false) {
  if (!selection) return "";
  if (selection.kind === "agent") {
    const agent = (visualState?.agents || []).find((candidate) => candidate.id === selection.id);
    return pixelWorldReadableAgentLabel(agent, selection.id, isLocaleZh);
  }
  if (isPixelWorldFacilityKind(selection.kind)) {
    const modules = visualState?.moduleVisualEntities || visualState?.module_visual_entities || [];
    const module = modules.find((candidate) => (candidate?.id || candidate?.entity_id) === selection.id);
    return pixelWorldReadableModuleLabel(module, selection.id, isLocaleZh);
  }
  if (selection.kind === "industry_aggregate") {
    const aggregates = visualState?.industryAggregates || visualState?.industry_aggregates || [];
    const agg = aggregates.find((candidate) => (candidate?.id || candidate?.aggregate_id) === selection.id);
    return String(agg?.label || "").trim() || selection.id;
  }
  if (selection.kind === "world_event") {
    const events = visualState?.worldEvents || visualState?.world_events || [];
    const ev = events.find((candidate) => (candidate?.id || candidate?.event_id) === selection.id);
    return String(ev?.label || "").trim() || selection.id;
  }
  if (selection.kind === "site_beacon") {
    const pool = [...(visualState?.siteBeacons || []), ...resolveEffectiveSiteBeacons(visualState)];
    const bcn = pool.find((candidate) => (candidate?.id || candidate?.beacon_id) === selection.id);
    if (!bcn) return selection.id;
    const explicit = String(bcn.label || "").trim();
    if (explicit && explicit !== bcn.id && explicit !== bcn.material_kind) return explicit;
    return describeSiteBeaconSummary(bcn, isLocaleZh).chip;
  }
  if (selection.kind === "spatial_crisis") {
    const pool = [...(visualState?.spatialCrises || []), ...resolveEffectiveSpatialCrises(visualState)];
    const crisis = pool.find((candidate) => (candidate?.id || candidate?.crisis_id) === selection.id);
    if (!crisis) return selection.id;
    return describeSpatialCrisisSummary(crisis, isLocaleZh).name;
  }
  const location = (visualState?.locations || []).find((candidate) => candidate.id === selection.id);
  return pixelWorldReadableLocationLabel(location, selection.id, isLocaleZh);
}
