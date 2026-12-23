import { $RAW } from "solid-js/store";

const raw = value => value?.[$RAW] || value;

export const CRITICAL_DURABILITY_WEAR_PPM = 200_000;

export const SETTLED_LANDMARK_STAMP_BITS = Object.freeze({
  active_smelter_hearth: 1 << 0,
  slag_subgrade_backfilled: 1 << 1,
  critical_durability_wear: 1 << 2,
  subsurface_pocket_revealed: 1 << 3,
});

export const SETTLED_LANDMARK_STAMP_SPECS = Object.freeze([
  Object.freeze({
    bit: SETTLED_LANDMARK_STAMP_BITS.active_smelter_hearth,
    key: "active_smelter_hearth",
    badge_shape: "hearth_arch",
    outline_glyph: "⌂",
    label_zh: "炉口已激活",
    label_en: "Smelter hearth active",
  }),
  Object.freeze({
    bit: SETTLED_LANDMARK_STAMP_BITS.slag_subgrade_backfilled,
    key: "slag_subgrade_backfilled",
    badge_shape: "subgrade_grid",
    outline_glyph: "▦",
    label_zh: "金属路基已回填",
    label_en: "Metallic subgrade backfilled",
  }),
  Object.freeze({
    bit: SETTLED_LANDMARK_STAMP_BITS.critical_durability_wear,
    key: "critical_durability_wear",
    badge_shape: "wear_chevron",
    outline_glyph: "△",
    label_zh: "临界磨损(<20%)",
    label_en: "Critical wear (<20%)",
  }),
  Object.freeze({
    bit: SETTLED_LANDMARK_STAMP_BITS.subsurface_pocket_revealed,
    key: "subsurface_pocket_revealed",
    badge_shape: "pocket_hex",
    outline_glyph: "⬡",
    label_zh: "富矿袋已揭晓",
    label_en: "Rich pocket revealed",
  }),
]);

const KNOWN_MASK = 0x0f;
const DECIMAL_INT_RE = /^-?\d+$/;
const isZh = locale => typeof locale === "string" && locale.toLowerCase().startsWith("zh");

function parseCanonicalInt(value) {
  if (typeof value === "number") {
    return Number.isInteger(value) && Number.isSafeInteger(value) ? value : NaN;
  }
  if (typeof value === "string" && DECIMAL_INT_RE.test(value)) {
    const parsed = Number(value);
    return Number.isSafeInteger(parsed) ? parsed : NaN;
  }
  return NaN;
}

function parseFiniteNumeric(value) {
  if (typeof value === "number") {
    return Number.isFinite(value) ? value : NaN;
  }
  if (typeof value === "string" && DECIMAL_INT_RE.test(value)) {
    const parsed = Number(value);
    return Number.isSafeInteger(parsed) ? parsed : NaN;
  }
  return NaN;
}

const validPos = value => {
  const p = raw(value);
  if (!p || typeof p !== "object") return null;
  const x = parseFiniteNumeric(p.x_cm);
  const y = parseFiniteNumeric(p.y_cm);
  const z = p.z_cm === undefined ? 0 : parseFiniteNumeric(p.z_cm);
  if (!Number.isFinite(x) || !Number.isFinite(y) || !Number.isFinite(z) || x < 0 || y < 0) return null;
  return { x_cm: x, y_cm: y, z_cm: z };
};

export function deriveSettledLandmarkStampBits(entity) {
  const record = raw(entity);
  if (!record || typeof record !== "object") return 0;
  let bits = 0;
  const explicit = parseCanonicalInt(record.settled_landmark_stamp_bits);
  if (Number.isInteger(explicit) && explicit >= 0) {
    bits |= explicit & KNOWN_MASK;
  }
  const kind = String(record.factory_kind ?? record.kind ?? "").toLowerCase();
  const isThermalFacility = kind.includes("smelter") || kind.includes("generator") || kind.includes("hearth");
  const powerState = String(raw(record.power)?.state ?? "").toLowerCase();
  if (record.active_smelter_hearth === true || record.hearth_active === true || (isThermalFacility && powerState === "active")) {
    bits |= SETTLED_LANDMARK_STAMP_BITS.active_smelter_hearth;
  }
  if (record.slag_subgrade_backfilled === true || record.subgrade_backfilled === true) {
    bits |= SETTLED_LANDMARK_STAMP_BITS.slag_subgrade_backfilled;
  }
  const durabilityPpm = parseFiniteNumeric(record.durability_ppm);
  if (durabilityPpm >= 0 && durabilityPpm < CRITICAL_DURABILITY_WEAR_PPM) {
    bits |= SETTLED_LANDMARK_STAMP_BITS.critical_durability_wear;
  }
  const revealedTier = String(raw(record.revealed_discovery)?.reward_tier ?? "").toLowerCase();
  const isRevealedTier = revealedTier === "rich_ore_pocket" || revealedTier === "ancient_salvage_cache";
  if ((record.subsurface_pocket_revealed === true || isRevealedTier) && record.pocket_visibility !== "hidden") {
    bits |= SETTLED_LANDMARK_STAMP_BITS.subsurface_pocket_revealed;
  }
  return bits;
}

export function describeSettledLandmarkStamps(stampBits, locale = "en-US") {
  const parsed = parseCanonicalInt(stampBits);
  const bits = Number.isInteger(parsed) && parsed >= 0 ? parsed & KNOWN_MASK : 0;
  const zh = isZh(locale);
  const items = [];
  for (const spec of SETTLED_LANDMARK_STAMP_SPECS) {
    if ((bits & spec.bit) !== 0) {
      items.push({
        bit: spec.bit,
        key: spec.key,
        badge_shape: spec.badge_shape,
        outline_glyph: spec.outline_glyph,
        text: zh ? spec.label_zh : spec.label_en,
      });
    }
  }
  return items;
}

export function formatSettledLandmarkFallbackSummary(stamps, locale = "en-US") {
  const list = Array.isArray(stamps) ? stamps : [];
  if (list.length === 0) return "";
  const zh = isZh(locale);
  const parts = [];
  for (const entry of list) {
    const item = raw(entry);
    const id = typeof item?.id === "string" && item.id ? item.id : "site";
    const desc = describeSettledLandmarkStamps(item?.stamp_bits ?? 0, locale);
    if (desc.length === 0) continue;
    const labels = desc.map(d => `${d.outline_glyph}[${d.badge_shape}] ${d.text}`).join(zh ? "、" : ", ");
    parts.push(`${id}: ${labels}`);
  }
  if (parts.length === 0) return "";
  const prefix = zh ? "定格地貌印记（静态）" : "Settled landmark stamps (static)";
  return `${prefix} — ${parts.join(" | ")}`;
}

export function settledLandmarkSummaryFromStage(renderState, renderInput, locale = "en-US") {
  const rs = raw(renderState);
  if (Array.isArray(rs?.settled_landmark_stamps) && rs.settled_landmark_stamps.length > 0) {
    return formatSettledLandmarkFallbackSummary(rs.settled_landmark_stamps, locale);
  }
  const ri = raw(renderInput);
  if (Array.isArray(ri?.settled_landmark_stamps) && ri.settled_landmark_stamps.length > 0) {
    return formatSettledLandmarkFallbackSummary(ri.settled_landmark_stamps, locale);
  }
  return "";
}

export function projectSettledLandmarkStamps(source, retainedKeys, profile) {
  source = raw(source) || {};
  const view = raw(source.worldView);
  const locale = typeof source.locale === "string" ? source.locale : "en-US";
  const snapshot = raw(source.snapshot) || {};
  const model = raw(snapshot.model) || {};
  const currentCut = view && source.worldViewStale !== true && typeof view.source_cut === "string" && view.source_cut.length > 0 ? view.source_cut : null;
  const locationPos = new Map();
  const candidates = [];

  if (view) {
    if (source.worldViewStale === true || !currentCut) return [];
    const entities = raw(view.entities) || [];
    for (const item of entities) {
      const entity = raw(item);
      const prov = raw(entity?.provenance);
      const isCurrent = (prov?.geometry_source === "authoritative" || prov?.geometry_source === "location_derived")
        && prov?.freshness === "current"
        && prov?.valid_at_source_cut === currentCut;
      if (!isCurrent) continue;
      const entityKey = `${entity.kind}:${entity.entity_id}`;
      if (retainedKeys && !retainedKeys.has(entityKey)) continue;
      const rec = raw(entity.render_record);
      const pos = validPos(rec?.pos);
      if (entity.kind === "location" && pos) locationPos.set(entity.entity_id, pos);
      const bits = deriveSettledLandmarkStampBits(rec);
      if (bits > 0 && pos) {
        candidates.push({ id: String(entity.entity_id), bits, pos });
      }
    }
  } else {
    const locations = raw(source.lists?.locations) || [];
    for (const loc of locations) {
      const record = raw(loc);
      const pos = validPos(record?.pos);
      if (record?.id && pos) locationPos.set(record.id, pos);
      if (retainedKeys && !retainedKeys.has(`location:${record?.id}`)) continue;
      const bits = deriveSettledLandmarkStampBits(record);
      if (bits > 0 && pos) {
        candidates.push({ id: String(record.id), bits, pos });
      }
    }
    const modules = raw(model.module_visual_entities) || {};
    for (const id of Object.keys(modules).sort()) {
      if (retainedKeys && !retainedKeys.has(`module_visual:${id}`)) continue;
      const mod = raw(modules[id]);
      const bits = deriveSettledLandmarkStampBits(mod);
      if (bits === 0) continue;
      const anc = raw(mod?.anchor);
      const pos = anc?.type === "absolute"
        ? validPos(raw(anc?.data)?.pos)
        : anc?.type === "location"
          ? locationPos.get(raw(anc?.data)?.location_id) || null
          : validPos(mod?.pos);
      if (pos) candidates.push({ id, bits, pos });
    }
  }

  candidates.sort((a, b) => (a.id < b.id ? -1 : a.id > b.id ? 1 : 0));
  const out = [];
  let labelCount = 0;
  for (const item of candidates) {
    if (out.length >= profile.markers) break;
    const specs = describeSettledLandmarkStamps(item.bits, locale);
    const primary = specs[0];
    const includeLabel = labelCount < profile.labels;
    if (includeLabel) labelCount++;
    out.push({
      id: item.id,
      pos: item.pos,
      stamp_bits: item.bits,
      badge_shape: primary.badge_shape,
      outline_glyph: primary.outline_glyph,
      label: includeLabel ? specs.map(s => `${s.outline_glyph} ${s.text}`).join(" · ").slice(0, 128) : "",
      reduced_motion_static: true,
    });
  }
  return out;
}
