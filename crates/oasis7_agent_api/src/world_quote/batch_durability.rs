//! Deterministic batch duration ladder `D = ceil(b / K)`, 3-tier liquidity quote
//! presets, and progressive `durability_ppm` step contracts.

use super::{
    AgentDelegationAuthorizationV1, BuiltinRecipeStartPreview, NativeBuiltinRecipeQuote,
    RejectReason,
};
use serde::{Deserialize, Serialize};

/// Tag prefix configuring an explicit `throughput_quantum_k` (`K >= 1`) on a
/// recipe or factory profile (`pacing:throughput_quantum_k:<K>`).
pub const THROUGHPUT_QUANTUM_TAG_PREFIX: &str = "pacing:throughput_quantum_k:";

/// Tag enabling the canonical per-recipe batch pacing ladder on a recipe or
/// factory profile (`pacing:batch_ladder:v1`).
pub const BATCH_LADDER_ACTIVE_TAG: &str = "pacing:batch_ladder:v1";

/// Tag prefix configuring degraded electricity surcharge basis points on a
/// recipe or factory profile (`durability:surcharge_bps:<BPS>`).
pub const DEGRADED_POWER_SURCHARGE_BPS_TAG_PREFIX: &str = "durability:surcharge_bps:";

/// Maximum normalized factory durability (`100% = 1_000_000 ppm`).
pub const FACTORY_DURABILITY_MAX_PPM: i64 = 1_000_000;

/// Lower inclusive threshold (`50%`) for normal zero-surcharge factory operation.
pub const FACTORY_DURABILITY_NORMAL_FLOOR_PPM: i64 = 500_000;

/// Lower inclusive threshold (`20%`) before concurrent job slots clamp to `1`.
pub const FACTORY_DURABILITY_CRITICAL_FLOOR_PPM: i64 = 200_000;

/// Exhausted factory durability threshold (`0%`) blocking new recipe starts.
pub const FACTORY_DURABILITY_EXHAUSTED_PPM: i64 = 0;

/// Default mild/critical power surcharge (`+25% = 2_500 bps`).
pub const DEFAULT_DEGRADED_POWER_SURCHARGE_BPS: u32 = 2_500;

/// Durability restored per `hardware_part` consumed by `MaintainFactory`.
pub const HARDWARE_PART_DURABILITY_RECOVERY_PPM: i64 = 25_000;

/// Canonical machine-readable rejection code prefix emitted when `durability_ppm == 0`.
pub const FACTORY_DURABILITY_EXHAUSTED_CODE: &str = "FactoryDurabilityExhausted";

/// Canonical starter follow-up factory construction electricity cost (`Assembler MK1 = 10`).
pub const STARTER_NEXT_FACTORY_BUILD_COST_ELECTRICITY: i64 = 10;

/// Reference electricity reserve covering a follow-up logistics/transfer step.
pub const STARTER_FOLLOWUP_TRANSFER_RESERVE_ELECTRICITY: i64 = 4;

/// Canonical 3-tier batch liquidity choice exposed across Runtime, Viewer, and pure API.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BatchPreset {
    Small,
    Balanced,
    FullLoad,
}

impl BatchPreset {
    pub const ALL: [Self; 3] = [Self::Small, Self::Balanced, Self::FullLoad];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Small => "small",
            Self::Balanced => "balanced",
            Self::FullLoad => "full_load",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "small" => Some(Self::Small),
            "balanced" => Some(Self::Balanced),
            "full_load" | "fullload" => Some(Self::FullLoad),
            _ => None,
        }
    }
}

/// Authoritative batch count and duration ladder entry for one [`BatchPreset`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecipeBatchPresetSpec {
    pub preset: BatchPreset,
    pub batches: u32,
    pub throughput_quantum_k: u32,
    pub effective_duration_ticks: u32,
}

/// Computes `effective_duration_ticks = ceil(batches / throughput_quantum_k)`.
/// Returns `None` if either `batches` or `throughput_quantum_k` is `0`.
pub const fn effective_batch_duration_ticks(
    batches: u32,
    throughput_quantum_k: u32,
) -> Option<u32> {
    if batches == 0 || throughput_quantum_k == 0 {
        None
    } else {
        Some(batches.div_ceil(throughput_quantum_k))
    }
}

/// Canonical throughput quantum `K` (`K >= 1`) for an exact built-in recipe ID.
pub fn canonical_recipe_throughput_quantum_k(recipe_id: &str) -> Option<u32> {
    match recipe_id {
        "recipe.smelter.iron_ingot" | "recipe.smelter.copper_wire" => Some(2),
        "recipe.smelter.polymer_resin"
        | "recipe.smelter.alloy_plate"
        | "recipe.assembler.gear"
        | "recipe.assembler.control_chip"
        | "recipe.assembler.motor_mk1"
        | "recipe.assembler.logistics_drone"
        | "recipe.assembler.sensor_pack"
        | "recipe.assembler.module_rack"
        | "recipe.assembler.factory_core" => Some(1),
        _ => super::progression_mining_recipe_throughput_quantum_k(recipe_id)
            .or_else(|| super::supply_chain_progression_recipe_throughput_quantum_k(recipe_id)),
    }
}

/// Canonical `[Small, Balanced, FullLoad]` batch counts for an exact built-in recipe ID.
pub fn canonical_recipe_batch_preset_counts(recipe_id: &str) -> Option<[u32; 3]> {
    match recipe_id {
        "recipe.smelter.iron_ingot" | "recipe.smelter.copper_wire" => Some([2, 6, 12]),
        "recipe.smelter.polymer_resin"
        | "recipe.smelter.alloy_plate"
        | "recipe.assembler.gear"
        | "recipe.assembler.control_chip"
        | "recipe.assembler.motor_mk1"
        | "recipe.assembler.sensor_pack" => Some([1, 2, 4]),
        "recipe.assembler.logistics_drone"
        | "recipe.assembler.module_rack"
        | "recipe.assembler.factory_core" => Some([1, 2, 3]),
        _ => super::progression_mining_recipe_batch_preset_counts(recipe_id)
            .or_else(|| super::supply_chain_progression_recipe_batch_preset_counts(recipe_id)),
    }
}

/// Resolves the 3 canonical preset specifications (`Small`, `Balanced`, `FullLoad`)
/// for an exact built-in recipe ID.
pub fn resolve_recipe_batch_preset_specs(
    recipe_id: &str,
    throughput_quantum_override: Option<u32>,
) -> Option<[RecipeBatchPresetSpec; 3]> {
    let counts = canonical_recipe_batch_preset_counts(recipe_id)?;
    let quantum = match throughput_quantum_override {
        Some(0) => return None,
        Some(k) => k,
        None => canonical_recipe_throughput_quantum_k(recipe_id)?,
    };
    Some([
        RecipeBatchPresetSpec {
            preset: BatchPreset::Small,
            batches: counts[0],
            throughput_quantum_k: quantum,
            effective_duration_ticks: effective_batch_duration_ticks(counts[0], quantum)?,
        },
        RecipeBatchPresetSpec {
            preset: BatchPreset::Balanced,
            batches: counts[1],
            throughput_quantum_k: quantum,
            effective_duration_ticks: effective_batch_duration_ticks(counts[1], quantum)?,
        },
        RecipeBatchPresetSpec {
            preset: BatchPreset::FullLoad,
            batches: counts[2],
            throughput_quantum_k: quantum,
            effective_duration_ticks: effective_batch_duration_ticks(counts[2], quantum)?,
        },
    ])
}

/// Resolves the batch count for one [`BatchPreset`] on an exact built-in recipe ID.
pub fn canonical_recipe_preset_batches(recipe_id: &str, preset: BatchPreset) -> Option<u32> {
    let counts = canonical_recipe_batch_preset_counts(recipe_id)?;
    Some(match preset {
        BatchPreset::Small => counts[0],
        BatchPreset::Balanced => counts[1],
        BatchPreset::FullLoad => counts[2],
    })
}

/// Formats an explicit `pacing:throughput_quantum_k:<K>` profile tag (`K >= 1`).
pub fn encode_throughput_quantum_tag(throughput_quantum_k: u32) -> Option<String> {
    (throughput_quantum_k > 0)
        .then(|| format!("{THROUGHPUT_QUANTUM_TAG_PREFIX}{throughput_quantum_k}"))
}

/// Parses an explicit `pacing:throughput_quantum_k:<K>` profile tag (`K >= 1`).
pub fn decode_throughput_quantum_tag(tag: &str) -> Option<u32> {
    let raw = tag.trim().strip_prefix(THROUGHPUT_QUANTUM_TAG_PREFIX)?;
    let parsed = raw.parse::<u32>().ok()?;
    (parsed > 0).then_some(parsed)
}

/// Resolves an active `throughput_quantum_k` (`Some(K)`) from recipe and factory
/// profile tag slices, returning `None` when legacy 1-tick unpaced rules apply.
pub fn resolve_profile_throughput_quantum_k(
    recipe_id: &str,
    recipe_tag_lists: &[&[String]],
    factory_tag_lists: &[&[String]],
) -> Option<u32> {
    for list in recipe_tag_lists {
        for tag in *list {
            if let Some(k) = decode_throughput_quantum_tag(tag) {
                return Some(k);
            }
        }
    }
    for list in factory_tag_lists {
        for tag in *list {
            if let Some(k) = decode_throughput_quantum_tag(tag) {
                return Some(k);
            }
        }
    }
    let ladder_enabled = recipe_tag_lists
        .iter()
        .chain(factory_tag_lists.iter())
        .any(|list| {
            list.iter()
                .any(|tag| tag.trim().eq_ignore_ascii_case(BATCH_LADDER_ACTIVE_TAG))
        });
    if ladder_enabled {
        return canonical_recipe_throughput_quantum_k(recipe_id);
    }
    None
}

/// Formats an explicit `durability:surcharge_bps:<BPS>` profile tag.
pub fn encode_degraded_power_surcharge_tag(surcharge_bps: u32) -> String {
    format!("{DEGRADED_POWER_SURCHARGE_BPS_TAG_PREFIX}{surcharge_bps}")
}

/// Parses an explicit `durability:surcharge_bps:<BPS>` profile tag.
pub fn decode_degraded_power_surcharge_tag(tag: &str) -> Option<u32> {
    tag.trim()
        .strip_prefix(DEGRADED_POWER_SURCHARGE_BPS_TAG_PREFIX)?
        .parse::<u32>()
        .ok()
}

/// Resolves the degraded power surcharge basis points from recipe/factory tags,
/// defaulting to [`DEFAULT_DEGRADED_POWER_SURCHARGE_BPS`] (`2_500 bps = +25%`).
pub fn resolve_degraded_power_surcharge_bps(
    recipe_tag_lists: &[&[String]],
    factory_tag_lists: &[&[String]],
) -> u32 {
    for list in recipe_tag_lists.iter().chain(factory_tag_lists.iter()) {
        for tag in *list {
            if let Some(bps) = decode_degraded_power_surcharge_tag(tag) {
                return bps;
            }
        }
    }
    DEFAULT_DEGRADED_POWER_SURCHARGE_BPS
}

/// Deterministic factory performance step derived from `durability_ppm`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FactoryDurabilityTier {
    /// `durability_ppm >= 500_000`: `0` power surcharge, full unlocked slots.
    Normal,
    /// `200_000 <= durability_ppm < 500_000`: ceiling power surcharge, full unlocked slots.
    MildDegradation,
    /// `1 <= durability_ppm < 200_000`: ceiling power surcharge, concurrent job slots clamped to `1`.
    CriticalWear,
    /// `durability_ppm == 0`: new `ScheduleRecipe` blocked (`FactoryDurabilityExhausted`).
    Exhausted,
}

impl FactoryDurabilityTier {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::MildDegradation => "mild_degradation",
            Self::CriticalWear => "critical_wear",
            Self::Exhausted => "exhausted",
        }
    }

    pub fn classify(durability_ppm: i64) -> Self {
        let clamped =
            durability_ppm.clamp(FACTORY_DURABILITY_EXHAUSTED_PPM, FACTORY_DURABILITY_MAX_PPM);
        if clamped >= FACTORY_DURABILITY_NORMAL_FLOOR_PPM {
            Self::Normal
        } else if clamped >= FACTORY_DURABILITY_CRITICAL_FLOOR_PPM {
            Self::MildDegradation
        } else if clamped > FACTORY_DURABILITY_EXHAUSTED_PPM {
            Self::CriticalWear
        } else {
            Self::Exhausted
        }
    }
}

/// Complete deterministic evaluation of a factory's `durability_ppm` step for one recipe run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FactoryDurabilityStepEvaluation {
    pub durability_ppm: i64,
    pub tier: FactoryDurabilityTier,
    pub unlocked_concurrent_job_slots: u16,
    pub effective_concurrent_job_slots: u16,
    pub power_surcharge_bps: u32,
    pub base_electricity_cost: i64,
    pub durability_power_surcharge: i64,
    pub effective_electricity_cost: i64,
    pub admission_allowed: bool,
}

/// Applies `div_ceil(base_electricity_cost * (10_000 + surcharge_bps), 10_000)`
/// without intermediate `i64` overflow.
pub fn apply_durability_power_surcharge(
    base_electricity_cost: i64,
    surcharge_bps: u32,
) -> Option<i64> {
    if base_electricity_cost < 0 {
        return None;
    }
    if base_electricity_cost == 0 || surcharge_bps == 0 {
        return Some(base_electricity_cost);
    }
    let multiplier = 10_000_i128.checked_add(i128::from(surcharge_bps))?;
    let scaled = i128::from(base_electricity_cost).checked_mul(multiplier)?;
    let ceiled = scaled.checked_add(9_999)? / 10_000;
    i64::try_from(ceiled).ok()
}

/// Evaluates the deterministic `durability_ppm` (`0..=1_000_000`) step table for
/// `builtin_recipe_quote` and `ScheduleRecipe` admission.
pub fn evaluate_factory_durability_step(
    durability_ppm: i64,
    unlocked_concurrent_job_slots: u16,
    base_electricity_cost: i64,
    degraded_power_surcharge_bps: u32,
) -> Option<FactoryDurabilityStepEvaluation> {
    if base_electricity_cost < 0 {
        return None;
    }
    let clamped =
        durability_ppm.clamp(FACTORY_DURABILITY_EXHAUSTED_PPM, FACTORY_DURABILITY_MAX_PPM);
    let tier = FactoryDurabilityTier::classify(clamped);
    let power_surcharge_bps = match tier {
        FactoryDurabilityTier::Normal => 0,
        FactoryDurabilityTier::MildDegradation
        | FactoryDurabilityTier::CriticalWear
        | FactoryDurabilityTier::Exhausted => degraded_power_surcharge_bps,
    };
    let effective_electricity_cost =
        apply_durability_power_surcharge(base_electricity_cost, power_surcharge_bps)?;
    let durability_power_surcharge =
        effective_electricity_cost.checked_sub(base_electricity_cost)?;
    let (effective_concurrent_job_slots, admission_allowed) = match tier {
        FactoryDurabilityTier::Normal | FactoryDurabilityTier::MildDegradation => (
            unlocked_concurrent_job_slots,
            unlocked_concurrent_job_slots > 0,
        ),
        FactoryDurabilityTier::CriticalWear => (
            unlocked_concurrent_job_slots.min(1),
            unlocked_concurrent_job_slots > 0,
        ),
        FactoryDurabilityTier::Exhausted => (0, false),
    };
    Some(FactoryDurabilityStepEvaluation {
        durability_ppm: clamped,
        tier,
        unlocked_concurrent_job_slots,
        effective_concurrent_job_slots,
        power_surcharge_bps,
        base_electricity_cost,
        durability_power_surcharge,
        effective_electricity_cost,
        admission_allowed,
    })
}

/// Computes `(consumed_parts, resulting_durability_ppm)` for `MaintainFactory`
/// using `min(requested_parts, ceil((1_000_000 - current) / 25_000))`.
pub fn maintain_factory_parts_to_consume(
    current_durability_ppm: i64,
    requested_parts: u32,
) -> (u32, i64) {
    let clamped =
        current_durability_ppm.clamp(FACTORY_DURABILITY_EXHAUSTED_PPM, FACTORY_DURABILITY_MAX_PPM);
    let deficit = FACTORY_DURABILITY_MAX_PPM - clamped;
    if requested_parts == 0 || deficit <= 0 {
        return (0, clamped);
    }
    let needed_i64 = (deficit + HARDWARE_PART_DURABILITY_RECOVERY_PPM - 1)
        / HARDWARE_PART_DURABILITY_RECOVERY_PPM;
    let needed = u32::try_from(needed_i64).unwrap_or(u32::MAX);
    let consumed = requested_parts.min(needed);
    let recovered = clamped
        .saturating_add(i64::from(consumed).saturating_mul(HARDWARE_PART_DURABILITY_RECOVERY_PPM))
        .min(FACTORY_DURABILITY_MAX_PPM);
    (consumed, recovered)
}

/// Formats the canonical `FactoryDurabilityExhausted` rejection note when `durability_ppm == 0`.
pub fn factory_durability_exhausted_note(factory_id: &str) -> String {
    format!(
        "{FACTORY_DURABILITY_EXHAUSTED_CODE}: factory_id={factory_id} durability_ppm=0; maintain factory before scheduling recipes"
    )
}

/// Builds the canonical [`RejectReason`] for an exhausted factory (`durability_ppm == 0`).
pub fn factory_durability_exhausted_rejection(factory_id: &str) -> RejectReason {
    RejectReason::RuleDenied {
        notes: vec![factory_durability_exhausted_note(factory_id)],
    }
}

/// Extracts `factory_id` if `reason` is a canonical `FactoryDurabilityExhausted` rejection.
pub fn is_factory_durability_exhausted_rejection(reason: &RejectReason) -> Option<&str> {
    let RejectReason::RuleDenied { notes } = reason else {
        return None;
    };
    for note in notes {
        let rest = note
            .trim()
            .strip_prefix(FACTORY_DURABILITY_EXHAUSTED_CODE)?
            .trim_start_matches(':')
            .trim();
        for token in rest.split_whitespace() {
            if let Some(factory_id) = token.strip_prefix("factory_id=") {
                let cleaned = factory_id.trim_end_matches(';');
                if !cleaned.is_empty() {
                    return Some(cleaned);
                }
            }
        }
    }
    None
}

/// Downstream follow-up affordability summary after committing one batch preset's power sink.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuiltinRecipeDownstreamAffordability {
    pub next_factory_build_electricity_cost: i64,
    pub can_afford_next_factory_build: bool,
    pub followup_transfer_reserve_electricity: i64,
    pub can_afford_followup_transfer: bool,
    pub can_afford_build_and_transfer: bool,
}

impl BuiltinRecipeDownstreamAffordability {
    pub const fn evaluate(
        electricity_after: Option<i64>,
        next_factory_build_electricity_cost: i64,
        followup_transfer_reserve_electricity: i64,
    ) -> Self {
        let Some(remaining) = electricity_after else {
            return Self {
                next_factory_build_electricity_cost,
                can_afford_next_factory_build: false,
                followup_transfer_reserve_electricity,
                can_afford_followup_transfer: false,
                can_afford_build_and_transfer: false,
            };
        };
        let build_cost = if next_factory_build_electricity_cost < 0 {
            0
        } else {
            next_factory_build_electricity_cost
        };
        let transfer_cost = if followup_transfer_reserve_electricity < 0 {
            0
        } else {
            followup_transfer_reserve_electricity
        };
        let combined = build_cost.saturating_add(transfer_cost);
        Self {
            next_factory_build_electricity_cost: build_cost,
            can_afford_next_factory_build: remaining >= build_cost,
            followup_transfer_reserve_electricity: transfer_cost,
            can_afford_followup_transfer: remaining >= transfer_cost,
            can_afford_build_and_transfer: remaining >= combined,
        }
    }
}

/// Authoritative quote row for one [`BatchPreset`] within a 3-tier liquidity comparison.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BuiltinRecipePresetOptionQuote {
    pub preset: BatchPreset,
    pub batches: u32,
    pub throughput_quantum_k: u32,
    pub effective_duration_ticks: u32,
    pub base_electricity_cost: i64,
    pub durability_power_surcharge: i64,
    pub total_electricity_cost: i64,
    pub electricity_after: Option<i64>,
    pub downstream_affordability: BuiltinRecipeDownstreamAffordability,
    pub authorization: Option<AgentDelegationAuthorizationV1>,
    pub rejection: Option<RejectReason>,
    pub preview: Option<BuiltinRecipeStartPreview>,
    pub quote: Option<NativeBuiltinRecipeQuote>,
}

/// Single-snapshot 3-tier (`Small / Balanced / FullLoad`) recipe liquidity quote.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NativeBuiltinRecipeLiquidityQuote {
    pub requester_agent_id: String,
    pub factory_id: String,
    pub recipe_id: String,
    pub quoted_at_tick: u64,
    pub electricity_before: i64,
    pub throughput_quantum_k: u32,
    pub durability_ppm: i64,
    pub durability_tier: FactoryDurabilityTier,
    pub degraded_power_surcharge_bps: u32,
    pub unlocked_concurrent_job_slots: u16,
    pub effective_concurrent_job_slots: u16,
    pub presets: [BuiltinRecipePresetOptionQuote; 3],
}

impl NativeBuiltinRecipeLiquidityQuote {
    pub fn preset(&self, preset: BatchPreset) -> &BuiltinRecipePresetOptionQuote {
        match preset {
            BatchPreset::Small => &self.presets[0],
            BatchPreset::Balanced => &self.presets[1],
            BatchPreset::FullLoad => &self.presets[2],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batch_duration_ladder_div_ceil_and_three_tier_presets_are_exact() {
        assert_eq!(effective_batch_duration_ticks(0, 2), None);
        assert_eq!(effective_batch_duration_ticks(2, 0), None);
        assert_eq!(effective_batch_duration_ticks(1, 2), Some(1));
        assert_eq!(effective_batch_duration_ticks(2, 2), Some(1));
        assert_eq!(effective_batch_duration_ticks(3, 2), Some(2));
        assert_eq!(effective_batch_duration_ticks(6, 2), Some(3));
        assert_eq!(effective_batch_duration_ticks(11, 2), Some(6));
        assert_eq!(effective_batch_duration_ticks(12, 2), Some(6));

        let specs =
            resolve_recipe_batch_preset_specs("recipe.smelter.iron_ingot", None).expect("iron");
        assert_eq!(specs[0].preset, BatchPreset::Small);
        assert_eq!(specs[0].batches, 2);
        assert_eq!(specs[0].effective_duration_ticks, 1);
        assert_eq!(specs[1].preset, BatchPreset::Balanced);
        assert_eq!(specs[1].batches, 6);
        assert_eq!(specs[1].effective_duration_ticks, 3);
        assert_eq!(specs[2].preset, BatchPreset::FullLoad);
        assert_eq!(specs[2].batches, 12);
        assert_eq!(specs[2].effective_duration_ticks, 6);
    }

    #[test]
    fn durability_step_thresholds_and_ceiling_surcharge_cover_all_boundaries() {
        let full = evaluate_factory_durability_step(1_000_000, 2, 17, 2_500).unwrap();
        assert_eq!(full.tier, FactoryDurabilityTier::Normal);
        assert_eq!(full.durability_power_surcharge, 0);
        assert_eq!(full.effective_electricity_cost, 17);
        assert_eq!(full.effective_concurrent_job_slots, 2);
        assert!(full.admission_allowed);

        let floor_normal = evaluate_factory_durability_step(500_000, 2, 17, 2_500).unwrap();
        assert_eq!(floor_normal.tier, FactoryDurabilityTier::Normal);
        assert_eq!(floor_normal.durability_power_surcharge, 0);
        assert_eq!(floor_normal.effective_electricity_cost, 17);
        assert_eq!(floor_normal.effective_concurrent_job_slots, 2);

        // 499_999 crosses into MildDegradation: ceil(17 * 12_500 / 10_000) = ceil(21.25) = 22.
        let mild = evaluate_factory_durability_step(499_999, 2, 17, 2_500).unwrap();
        assert_eq!(mild.tier, FactoryDurabilityTier::MildDegradation);
        assert_eq!(mild.durability_power_surcharge, 5);
        assert_eq!(mild.effective_electricity_cost, 22);
        assert_eq!(mild.effective_concurrent_job_slots, 2);
        assert!(mild.admission_allowed);

        let floor_mild = evaluate_factory_durability_step(200_000, 2, 16, 2_500).unwrap();
        assert_eq!(floor_mild.tier, FactoryDurabilityTier::MildDegradation);
        assert_eq!(floor_mild.durability_power_surcharge, 4);
        assert_eq!(floor_mild.effective_electricity_cost, 20);
        assert_eq!(floor_mild.effective_concurrent_job_slots, 2);

        // 199_999 crosses into CriticalWear: clamps concurrent job slots from 2 -> 1.
        let critical = evaluate_factory_durability_step(199_999, 2, 16, 2_500).unwrap();
        assert_eq!(critical.tier, FactoryDurabilityTier::CriticalWear);
        assert_eq!(critical.durability_power_surcharge, 4);
        assert_eq!(critical.effective_electricity_cost, 20);
        assert_eq!(critical.effective_concurrent_job_slots, 1);
        assert!(critical.admission_allowed);

        let min_live = evaluate_factory_durability_step(1, 3, 8, 2_500).unwrap();
        assert_eq!(min_live.tier, FactoryDurabilityTier::CriticalWear);
        assert_eq!(min_live.effective_concurrent_job_slots, 1);
        assert_eq!(min_live.effective_electricity_cost, 10);
        assert!(min_live.admission_allowed);

        // 0 crosses into Exhausted: rejects new ScheduleRecipe admissions.
        let exhausted = evaluate_factory_durability_step(0, 2, 16, 2_500).unwrap();
        assert_eq!(exhausted.tier, FactoryDurabilityTier::Exhausted);
        assert_eq!(exhausted.effective_concurrent_job_slots, 0);
        assert!(!exhausted.admission_allowed);
    }

    #[test]
    fn maintenance_parts_and_exhausted_rejection_round_trip_cleanly() {
        assert_eq!(maintain_factory_parts_to_consume(0, 1), (1, 25_000));
        assert_eq!(maintain_factory_parts_to_consume(0, 8), (8, 200_000));
        assert_eq!(maintain_factory_parts_to_consume(199_999, 1), (1, 224_999));
        assert_eq!(maintain_factory_parts_to_consume(499_999, 1), (1, 524_999));
        assert_eq!(
            maintain_factory_parts_to_consume(980_000, 5),
            (1, 1_000_000)
        );

        let reason = factory_durability_exhausted_rejection("factory.smelter.mk1");
        assert_eq!(
            is_factory_durability_exhausted_rejection(&reason),
            Some("factory.smelter.mk1")
        );
    }

    #[test]
    fn profile_tags_keep_legacy_unpaced_until_opted_in() {
        let empty: &[String] = &[];
        assert_eq!(
            resolve_profile_throughput_quantum_k("recipe.smelter.iron_ingot", &[empty], &[empty]),
            None
        );
        let ladder = vec![BATCH_LADDER_ACTIVE_TAG.to_string()];
        assert_eq!(
            resolve_profile_throughput_quantum_k(
                "recipe.smelter.iron_ingot",
                &[ladder.as_slice()],
                &[empty]
            ),
            Some(2)
        );
        let custom_k = vec![encode_throughput_quantum_tag(4).unwrap()];
        assert_eq!(
            resolve_profile_throughput_quantum_k(
                "recipe.smelter.iron_ingot",
                &[custom_k.as_slice()],
                &[ladder.as_slice()]
            ),
            Some(4)
        );
        let custom_bps = vec![encode_degraded_power_surcharge_tag(3_000)];
        assert_eq!(
            resolve_degraded_power_surcharge_bps(&[empty], &[custom_bps.as_slice()]),
            3_000
        );
    }
}
