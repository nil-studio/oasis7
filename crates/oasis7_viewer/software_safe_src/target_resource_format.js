import { isLocaleZh } from "./domain_models/viewer_state_selectors.js";
import { formatBilingualResourceToken } from "./pixel_world_bilingual_labels.js";

export const TARGET_RESOURCE_LABELS_ZH = Object.freeze({
  electricity: "电力",
  repair_kit: "维修组件",
  iron_ingot: "精炼铁锭",
  iron_ore: "铁矿石",
  iron: "铁材",
  water_ice: "水冰",
  water: "水资源",
  alloy_plate: "合金板",
  alloy: "合金",
  carbon_fuel: "碳燃料",
  rare_earth_oxide: "稀土氧化物",
  sulfide_ore: "硫化物矿",
  copper_wire: "铜导线",
  data: "数据单元",
  slag: "冶炼炉渣",
  smelter_slag: "冶炼炉渣",
  structural_frame: "结构框架",
  polymer_resin: "聚合物树脂",
  ore: "原矿",
});

export function unwrapResourceAmountsRecord(resources) {
  if (!resources || typeof resources !== "object" || Array.isArray(resources)) {
    return null;
  }
  const keys = Object.keys(resources);
  if (
    keys.length === 1
    && keys[0] === "amounts"
    && resources.amounts
    && typeof resources.amounts === "object"
    && !Array.isArray(resources.amounts)
  ) {
    return resources.amounts;
  }
  return resources;
}

function formatStructuredResourceValue(value) {
  if (!value || typeof value !== "object" || Array.isArray(value)) {
    return String(value ?? "");
  }
  const cur = value.available ?? value.current ?? value.remaining ?? value.balance;
  const cap = value.capacity ?? value.limit ?? value.max ?? value.total;
  if (cur !== undefined && cap !== undefined) {
    return `${cur}/${cap}`;
  }
  const amt = value.amount ?? value.count ?? value.quantity ?? value.units ?? cur;
  if (amt !== undefined) {
    return `×${amt}`;
  }
  const pairs = Object.entries(value)
    .filter(([, v]) => v !== null && v !== undefined && typeof v !== "object")
    .map(([k, v]) => `${k.replace(/_/g, " ")}: ${v}`);
  return pairs.length > 0 ? `(${pairs.join(", ")})` : "";
}

export function formatLocalizedTargetResources(resources, locale, fallbackRenderer) {
  const normalized = unwrapResourceAmountsRecord(resources);
  if (!isLocaleZh(locale)) {
    return typeof fallbackRenderer === "function" ? fallbackRenderer(normalized) : "-";
  }
  const entries = normalized ? Object.entries(normalized) : [];
  const nonZero = entries.filter(([, value]) => value !== null && value !== undefined);
  if (!nonZero.length) return "暂无库存";
  return nonZero
    .map(([kind, value]) => {
      const label = TARGET_RESOURCE_LABELS_ZH[kind] || kind.replace(/_/g, " ");
      if (value && typeof value === "object") {
        const formatted = formatStructuredResourceValue(value);
        return formatted.startsWith("×") ? `${label} ${formatted}` : `${label} ${formatted}`.trim();
      }
      return `${label} ×${value}`;
    })
    .join(" · ");
}

export function formatReadableCardResources(resources, locale, fallbackRenderer) {
  if (isLocaleZh(locale)) {
    return formatLocalizedTargetResources(resources, locale, fallbackRenderer);
  }
  const normalized = unwrapResourceAmountsRecord(resources);
  const entries = normalized ? Object.entries(normalized) : [];
  const nonZero = entries.filter(([, value]) => value !== null && value !== undefined);
  if (!nonZero.length) {
    const fallback = typeof fallbackRenderer === "function" ? fallbackRenderer(normalized) : "";
    return !fallback || fallback === "-" ? "No resources reported" : fallback;
  }
  return nonZero
    .map(([kind, value]) => {
      if (value && typeof value === "object") {
        const label = formatBilingualResourceToken(kind, NaN, false);
        const formatted = formatStructuredResourceValue(value);
        return formatted ? `${label} ${formatted}` : label;
      }
      return formatBilingualResourceToken(kind, value, false, false);
    })
    .join(" · ");
}
