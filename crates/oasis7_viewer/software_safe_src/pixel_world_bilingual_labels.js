// Shared bilingual (English Title-Case & Simplified Chinese) material/crisis/callsign
// formatters, visual-width-aware Canvas2D pill truncation, and per-frame pill collision
// de-confliction so neither English nor Chinese labels truncate mid-token or overlap.

const MATERIAL_LABELS = {
  electricity: ["电力", "Electricity"],
  power: ["电力", "Power"],
  data: ["数据单元", "Data Units"],
  repair_kit: ["维修组件", "Repair Kit"],
  hardware_part: ["五金构件", "Hardware Part"],
  maintenance_part: ["维护备件", "Maintenance Part"],
  iron_ingot: ["精炼铁锭", "Iron Ingot"],
  refined_iron: ["精炼铁锭", "Refined Iron"],
  iron_ore: ["铁矿石", "Iron Ore"],
  iron: ["铁材", "Iron"],
  iron_nickel_alloy: ["铁镍合金", "Fe-Ni Alloy"],
  alloy_plate: ["合金板", "Alloy Plate"],
  alloy: ["合金", "Alloy"],
  copper_wire: ["铜导线", "Copper Wire"],
  water_ice: ["水冰", "Water Ice"],
  water: ["水资源", "Water"],
  carbon_fuel: ["碳燃料", "Carbon Fuel"],
  rare_earth_oxide: ["稀土氧化物", "Rare-Earth Oxide"],
  sulfide_ore: ["硫化物矿", "Sulfide Ore"],
  silicate_matrix: ["硅酸盐基质", "Silicate Matrix"],
  hydrated_mineral: ["含水矿物", "Hydrated Mineral"],
  carbonaceous_organic: ["碳质有机矿", "Carbonaceous Ore"],
  uranium_bearing_ore: ["含铀矿石", "Uranium Ore"],
  thorium_bearing_ore: ["含钍矿石", "Thorium Ore"],
  smelter_slag: ["冶炼炉渣", "Smelter Slag"],
  slag: ["冶炼炉渣", "Slag"],
  structural_frame: ["结构框架", "Structural Frame"],
  polymer_resin: ["聚合物树脂", "Polymer Resin"],
  ore: ["原矿", "Raw Ore"],
};

const CRISIS_KIND_LABELS_EN = {
  solar_storm: "Solar Storm",
  radiation_storm: "Radiation Storm",
  dust_squall: "Dust Squall",
  power_brownout: "Power Brownout",
  corridor_blockade: "Corridor Blockade",
};

const FACILITY_KIND_LABELS_EN = {
  factory: "Factory",
  smelter: "Smelter Foundry",
  power: "Power Array",
  relay: "Comms Relay",
  beacon: "Signal Beacon",
  depot: "Micro-Depot",
  artifact: "Module Facility",
};

function humanizeAsciiSlug(raw) {
  const cleaned = String(raw || "").trim();
  if (!cleaned) return "";
  return cleaned
    .replace(/[-_]+/g, " ")
    .replace(/\s+/g, " ")
    .trim()
    .split(" ")
    .map((word) => {
      if (!word) return "";
      if (/^mk\d+$/i.test(word)) return `Mk${word.slice(2)}`;
      if (/^(oc|pu|id|uv|ai)$/i.test(word)) return word.toUpperCase();
      return `${word.slice(0, 1).toUpperCase()}${word.slice(1)}`;
    })
    .join(" ");
}

export function formatEnglishMaterialLabel(kind) {
  const raw = String(kind || "").trim();
  if (!raw) return "Material";
  const hit = MATERIAL_LABELS[raw.toLowerCase()];
  if (hit) return hit[1];
  return /[a-z0-9]_[a-z0-9]/i.test(raw) || /^[a-z0-9-]+$/.test(raw)
    ? humanizeAsciiSlug(raw)
    : raw;
}

export function formatChineseMaterialLabel(kind) {
  const raw = String(kind || "").trim();
  if (!raw) return "物资";
  const hit = MATERIAL_LABELS[raw.toLowerCase()];
  return hit ? hit[0] : raw;
}

export function formatBilingualResourceToken(kind, amount, isZh, signed = false) {
  const label = isZh ? formatChineseMaterialLabel(kind) : formatEnglishMaterialLabel(kind);
  const num = Number(amount);
  if (!Number.isFinite(num)) return label;
  if (signed) {
    return `${label} ${num > 0 ? `+${num}` : num}`;
  }
  return `${label} ×${num}`;
}

export function humanizeStackSummaryForUi(summary, isZh) {
  const str = String(summary || "").trim();
  if (!str || isZh) return str;
  return str
    .replace(/\b([a-z][a-z0-9_]+)\s*:\s*(\d+)/gi, (_, slug, qty) => `${formatEnglishMaterialLabel(slug)} ×${qty}`)
    .replace(/\b([a-z][a-z0-9]*(?:_[a-z0-9]+)+)(?=\s*(?:[+-]?\d|[×x]\s*\d))/gi, (slug) => formatEnglishMaterialLabel(slug));
}

export function formatBilingualStackList(stacks, isZh) {
  if (!Array.isArray(stacks) || stacks.length === 0) return "";
  return stacks
    .filter((s) => s && s.kind && Number(s.amount || 0) !== 0)
    .map((s) => formatBilingualResourceToken(s.kind, s.amount, isZh, true))
    .join(" · ");
}

export function formatEnglishCrisisKindLabel(kind) {
  const raw = String(kind || "").trim();
  if (!raw) return "Spatial Crisis";
  return CRISIS_KIND_LABELS_EN[raw.toLowerCase()] || humanizeAsciiSlug(raw);
}

export function formatEnglishFacilityKindLabel(kind) {
  const raw = String(kind || "artifact").trim();
  if (!raw) return "Facility";
  return FACILITY_KIND_LABELS_EN[raw.toLowerCase()] || humanizeAsciiSlug(raw);
}

export function formatCallsignDisplay(callsign, isZh) {
  const clean = String(callsign || "").trim();
  if (!clean) return "";
  return isZh ? `「${clean}」` : `"${clean}"`;
}

function charVisualUnits(ch) {
  const code = ch.codePointAt(0) || 0;
  if (
    (code >= 0x2E80 && code <= 0x9FFF)
    || (code >= 0xAC00 && code <= 0xD7AF)
    || (code >= 0xF900 && code <= 0xFAFF)
    || (code >= 0xFF01 && code <= 0xFF60)
  ) {
    return 2;
  }
  return 1;
}

export function measureVisualTextUnits(text) {
  let units = 0;
  for (const ch of Array.from(String(text || ""))) {
    units += charVisualUnits(ch);
  }
  return units;
}

/**
 * Truncate Canvas2D pill labels by visual display width instead of raw UTF-16 length.
 * Budget 44 units = 22 CJK characters (matching historical Chinese pill width) OR up to
 * 44 Latin/ASCII characters so English route metrics ("! Degraded · 19% · 30.2 km"),
 * beacon chips ("◈ ASK Rare-Earth Oxide ×12"), and edge wayfinders ("East Ridge M… · 47.4 km ▶")
 * render intact without mid-number or mid-arrow slicing.
 */
export function truncateCanvasPillText(rawText, maxUnits = 44) {
  const str = String(rawText || "").trim();
  if (!str) return "";
  if (measureVisualTextUnits(str) <= maxUnits) return str;

  const chars = Array.from(str);
  let used = 0;
  let cutIndex = 0;
  const targetUnits = Math.max(8, maxUnits - 1);
  for (let i = 0; i < chars.length; i += 1) {
    const w = charVisualUnits(chars[i]);
    if (used + w > targetUnits) break;
    used += w;
    cutIndex = i + 1;
  }
  let head = chars.slice(0, cutIndex).join("").trimEnd();
  // Prefer clean word boundary on ASCII/English text when within last 7 chars
  const lastSpace = head.lastIndexOf(" ");
  if (lastSpace >= Math.max(8, head.length - 8) && /[A-Za-z]$/.test(head)) {
    head = head.slice(0, lastSpace).trimEnd();
  }
  return `${head}…`;
}

function rectOverlapArea(a, b, padX = 4, padY = 2) {
  const ix = Math.min(a.right + padX, b.right) - Math.max(a.left - padX, b.left);
  const iy = Math.min(a.bottom + padY, b.bottom) - Math.max(a.top - padY, b.top);
  return ix > 0 && iy > 0 ? ix * iy : 0;
}

export function resolveDeconflictedPillSlot(
  centerX,
  topY,
  boxW,
  boxH,
  placedRects,
  stageWidth = 1440,
  stageHeight = 900,
  rightSafeLimit = null,
) {
  const maxRight = Math.max(boxW + 12, (rightSafeLimit ?? (stageWidth - 16)) - 2);
  const minLeft = 8;
  const minTop = 26;
  const maxTop = Math.max(minTop + boxH, stageHeight - boxH - 18);

  const clampCenter = (cx) => {
    const half = boxW / 2;
    return Math.round(Math.max(minLeft + half, Math.min(maxRight - half, cx)));
  };
  const clampTop = (ty) => Math.round(Math.max(minTop, Math.min(maxTop, ty)));

  if (!Array.isArray(placedRects)) {
    const cx = clampCenter(centerX);
    const ty = clampTop(topY);
    return { centerX: cx, topY: ty, left: Math.round(cx - boxW / 2), top: ty };
  }

  const candidateOffsets = [
    [0, 0],
    [0, 21],
    [0, -21],
    [0, 41],
    [0, -41],
    [22, 20],
    [-22, 20],
    [22, -20],
    [-22, -20],
    [0, 63],
    [0, -63],
    [0, 85],
    [0, -85],
    [-78, 0],
    [-78, 22],
    [-78, -22],
    [78, 0],
    [78, -22],
    [78, 22],
    [0, 108],
    [0, -108],
    [-128, 0],
    [-128, 22],
  ];

  let bestSlot = null;
  let bestPenalty = Infinity;

  for (const [dx, dy] of candidateOffsets) {
    const cx = clampCenter(centerX + dx);
    const ty = clampTop(topY + dy);
    const left = Math.round(cx - boxW / 2);
    const rect = { left, top: ty, right: left + boxW, bottom: ty + boxH };

    let overlap = 0;
    for (const prev of placedRects) {
      overlap += rectOverlapArea(rect, prev);
    }
    const distancePenalty = Math.abs(dy) * 0.35 + Math.abs(dx) * 0.25;
    const totalPenalty = overlap * 100 + distancePenalty;

    if (overlap === 0) {
      bestSlot = { centerX: cx, topY: ty, left, top: ty, rect };
      break;
    }
    if (totalPenalty < bestPenalty) {
      bestPenalty = totalPenalty;
      bestSlot = { centerX: cx, topY: ty, left, top: ty, rect };
    }
  }

  placedRects.push(bestSlot.rect);
  return bestSlot;
}
