// Pure read-only model helpers for OutcomeDispatchV1, HarvestUnpackHeaderV1,
// and player-readable agency action labels.
// Mirrors oasis7_world_projection::outcome_dispatch without mutating world state.

import { pickLocalizedEchoText } from "./preflight_intent_echo_model.js";

const RAW_MACHINE_ACTION_RULES = [
  [/build_factory_smelter_mk1|smelter_mk1/i, "排产建造初阶冶炼厂", "Queue Smelter Mk1 Construction"],
  [/m4_factory_miner_mk1|miner_mk1/i, "建造初阶采矿厂", "Build Miner Mk1 Facility"],
  [/refine_iron_ingot/i, "精炼铁锭批次", "Refine Iron Ingot Batch"],
  [/clearbyproducttosink|clear_byproduct_to_sink/i, "清理副产物至处置槽", "Clear Byproduct to Sink"],
  [/backfillslagsubgrade|backfill_slag_subgrade/i, "炉渣回填金属路基", "Backfill Slag Subgrade"],
  [/build_power_plant/i, "建造发电设施", "Build Power Plant"],
  [/mine_ore/i, "开采矿石批次", "Mine Ore Batch"],
];

export function formatReadableAgencyActionLabel(rawActionOrHint, locale = "en") {
  const trimmed = String(rawActionOrHint || "").trim();
  if (!trimmed) return "";
  const zh = String(locale || "en").startsWith("zh");
  for (const [pattern, zhLabel, enLabel] of RAW_MACHINE_ACTION_RULES) {
    if (pattern.test(trimmed)) return zh ? zhLabel : enLabel;
  }
  const cleaned = trimmed.replace(/^queue\s+/i, "");
  if (/[a-z0-9]+_[a-z0-9]+/i.test(cleaned) && !cleaned.includes(" ")) {
    const readable = cleaned.replace(/_/g, " ");
    return zh ? `执行受控行动：${readable}` : `Execute Agency Action: ${readable}`;
  }
  return trimmed;
}

const MATERIAL_STACK_ZH = {
  iron_ingot: "精炼铁锭",
  refined_iron: "精炼铁锭",
  iron_ore: "铁矿石",
  water_ice: "水冰",
  rare_earth_oxide: "稀土氧化物",
  alloy_plate: "合金板",
  electricity: "电力",
  hardware_part: "五金构件",
  repair_kit: "维修组件",
  carbon_fuel: "碳燃料",
  sulfide_ore: "硫化物矿",
};

export function formatNetMaterialStacks(stacks, locale = "en") {
  if (!Array.isArray(stacks) || stacks.length === 0) return "";
  const zh = String(locale || "en").toLowerCase().startsWith("zh");
  return stacks
    .filter((s) => s && s.kind && Number(s.amount || 0) !== 0)
    .map((s) => {
      const amt = Number(s.amount);
      const kindLabel = zh ? (MATERIAL_STACK_ZH[s.kind] || s.kind) : s.kind;
      return `${kindLabel} ${amt > 0 ? `+${amt}` : amt}`;
    })
    .join(" · ");
}

export function resolveHarvestUnpackView(playerGameplay, locale = "en") {
  const raw = playerGameplay?.harvest_unpack_header;
  if (!raw || typeof raw !== "object") return null;
  const yielded = Boolean(raw.yielded_to_safety_reconciliation);
  const displayPriority = yielded
    ? "deferred_behind_safety_reconciliation"
    : String(raw.display_priority || "top_harvest_first");
  return {
    displayPriority,
    yieldedToSafetyReconciliation: yielded,
    windowCompleteness: String(raw.window_completeness || "complete_since_ack"),
    lastAckSeq: raw.last_acknowledged_seq ?? null,
    headline: pickLocalizedEchoText(raw.headline, locale),
    stacksSummary: formatNetMaterialStacks(raw.net_outcome_stacks, locale),
    revealedSubsurfaceCount: Number(raw.revealed_subsurface_count || 0),
    reliefBeaconAckCount: Number(raw.relief_beacon_ack_count || 0),
    preservedElectricity: Number(raw.total_preserved_electricity_units || 0),
    avoidedDurabilityPpm: Number(raw.total_avoided_durability_loss_ppm || 0),
    avoidedTransitLoss: Number(raw.total_avoided_transit_loss_units || 0),
    issuesLedgerReward: false,
  };
}

export function shouldRenderHarvestAboveSafety(harvestView) {
  return Boolean(
    harvestView
    && harvestView.displayPriority === "top_harvest_first"
    && !harvestView.yieldedToSafetyReconciliation,
  );
}

export function resolveOutcomeDispatchView(playerGameplay, locale = "en") {
  const raw = playerGameplay?.latest_outcome_dispatch;
  if (!raw || typeof raw !== "object") return null;
  const policyCredit = raw.policy_credit && typeof raw.policy_credit === "object"
    ? pickLocalizedEchoText(raw.policy_credit.summary, locale)
    : "";
  const postureTradeoff = raw.posture_tradeoff && typeof raw.posture_tradeoff === "object"
    ? pickLocalizedEchoText(raw.posture_tradeoff.summary, locale)
    : "";
  return {
    receiptId: String(raw.receipt_id || ""),
    primaryCausalPivot: String(raw.primary_causal_pivot || "steady_batch_completed"),
    headline: pickLocalizedEchoText(raw.headline, locale),
    causalPivotLine: pickLocalizedEchoText(raw.causal_pivot_line, locale),
    stacksSummary: formatNetMaterialStacks(raw.net_outcome_stacks, locale),
    policyCreditLine: policyCredit,
    postureTradeoffLine: postureTradeoff,
    issuesLedgerReward: false,
  };
}

const SUBSURFACE_TIER_LABELS = {
  rich_ore_pocket: ["富矿袋", "Rich ore pocket"],
  ancient_salvage_cache: ["古遗打捞箱", "Ancient salvage cache"],
  decoy_empty: ["空岩层", "Empty rock layer"],
};

export function resolveSubsurfaceDiscoverySummary(playerGameplay, locale = "en") {
  const zh = String(locale || "en").startsWith("zh");
  const reveals = Array.isArray(playerGameplay?.subsurface_pocket_reveals)
    ? playerGameplay.subsurface_pocket_reveals
    : [];
  const masks = playerGameplay?.subsurface_site_masks && typeof playerGameplay.subsurface_site_masks === "object"
    ? playerGameplay.subsurface_site_masks
    : {};
  const maskedSiteIds = Object.keys(masks)
    .sort()
    .filter((id) => masks[id]?.unrevealed_subsurface_layer === true);
  const items = reveals
    .filter((r) => r && typeof r === "object" && r.site_id)
    .map((r) => {
      const tier = String(r.reward_tier || "decoy_empty");
      const [zhLabel, enLabel] = SUBSURFACE_TIER_LABELS[tier] || SUBSURFACE_TIER_LABELS.decoy_empty;
      const delivered = Array.isArray(r.delivered_to_container) ? r.delivered_to_container : [];
      const held = Array.isArray(r.held_in_output_buffer) ? r.held_in_output_buffer : [];
      return {
        siteId: String(r.site_id),
        rewardTier: tier,
        label: zh ? zhLabel : enLabel,
        deliveredSummary: formatNetMaterialStacks(delivered, locale),
        heldInBufferSummary: formatNetMaterialStacks(held, locale),
        hasStamp: tier === "rich_ore_pocket" || tier === "ancient_salvage_cache",
      };
    });
  return {
    revealedCount: items.length,
    maskedSiteIds,
    items,
  };
}

export function buildSubsurfaceSurveyCommand(siteId, targetFactoryId) {
  return {
    operation: "survey_subsurface_pocket",
    site_id: String(siteId || "").trim(),
    target_factory_id: String(targetFactoryId || "").trim(),
  };
}

export async function dispatchSubsurfaceSurvey(core, agentId, siteId, targetFactoryId, options = { awaitAck: true }) {
  const cmd = buildSubsurfaceSurveyCommand(siteId, targetFactoryId);
  if (core && typeof core.sendAgencyControl === "function") {
    return core.sendAgencyControl(String(agentId || "").trim(), cmd, options?.requestId || null, options);
  }
  return cmd;
}
