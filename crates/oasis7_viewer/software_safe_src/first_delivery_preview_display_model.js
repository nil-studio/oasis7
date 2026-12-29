import { formatChineseMaterialLabel } from "./pixel_world_bilingual_labels.js";
import { isZhLocale } from "./viewer_i18n.js";

const LEVERAGE_CLASS_ZH = {
  regional_material_supplier: "区域原料供应商",
  regional_component_builder: "区域构件建造者",
  industrial_module_supplier: "工业模块供应商",
  regional_capacity_builder: "区域产能建设者",
  throughput_expansion: "产能吞吐扩充",
  input_resilience: "上游原料韧性",
  logistics_reach: "区域物流覆盖",
  local_conversion_specialist: "本地转化专精",
  regional_service_specialist: "区域服务专精",
  regional_supply_specialization: "区域补给专精",
  self_sustaining_power_loop: "自持供电循环",
  automated_component_assembly: "自动化构件装配",
};

function displayableStrings(value) {
  return Array.isArray(value)
    ? value
      .filter((entry) => typeof entry === "string")
      .map((entry) => entry.trim())
      .filter(Boolean)
    : [];
}

function displayableString(value) {
  return typeof value === "string" && value.trim() ? value.trim() : null;
}

function toSnakeToken(value) {
  return String(value || "")
    .trim()
    .toLowerCase()
    .replace(/[\s-]+/g, "_");
}

function humanizeIdentifier(value) {
  const humanized = value.split("_").filter(Boolean).join(" ");
  return humanized ? `${humanized[0].toUpperCase()}${humanized.slice(1)}` : humanized;
}

function localizeLeverageClass(value, zh) {
  if (!value) return null;
  if (!zh) return humanizeIdentifier(value);
  const slug = toSnakeToken(value);
  return LEVERAGE_CLASS_ZH[slug] || value;
}

function formatRequiredInput(value, zh) {
  const separator = " × ";
  const quantityAt = value.indexOf(separator);
  const rawName = quantityAt === -1 ? value : value.slice(0, quantityAt);
  const suffix = quantityAt === -1 ? "" : value.slice(quantityAt);
  if (!zh) {
    return `${humanizeIdentifier(rawName)}${suffix}`;
  }
  const slug = toSnakeToken(rawName);
  const localizedName = formatChineseMaterialLabel(slug);
  const finalName = localizedName !== slug ? localizedName : rawName;
  return `${finalName}${suffix}`;
}

export function normalizeFirstDeliveryPreview(value, locale = "en", localizeProse = null) {
  if (value == null || typeof value !== "object" || Array.isArray(value)) {
    return null;
  }
  const zh = isZhLocale(locale);
  const mapText = (raw) => {
    const cleaned = displayableString(raw);
    if (!cleaned || typeof localizeProse !== "function") return cleaned;
    return localizeProse(cleaned, locale);
  };
  const leverageRaw = displayableString(value.leverage_class_unlocked || value.leverageClassUnlocked);
  return {
    localNeed: mapText(value.local_need || value.localNeed),
    expectedOutput: mapText(value.expected_output || value.expectedOutput),
    requiredInputs: displayableStrings(value.required_inputs || value.requiredInputs).map((item) => formatRequiredInput(item, zh)),
    valueTiming: mapText(value.value_timing || value.valueTiming),
    leverageClassUnlocked: localizeLeverageClass(leverageRaw, zh),
    returnVisitHook: mapText(value.return_visit_hook || value.returnVisitHook),
  };
}
