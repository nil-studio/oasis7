//! Rule-gated Phase-4 Wave P4-2 contracts (`#11109`):
//! - 6-slot (`<= 384 B` per card, within `4096 B` memory budget) `OperationalDoctrineCardV1`
//!   with `owner_generation` isolation and zero wake/action-slot privilege (`A-01`);
//! - Jury-free `2..=4` checkpoint `<= 25%` collateral `CorridorTemplateV1` / `PowerCorridorPresetV1`
//!   (`<= 4096 B` Stage S1 envelope, `deterministic_corridor_auto` tail settlement) (`A-03`);
//! - Per-asset-leg `600`-tick anti-wash netting & three orthogonal merit reputation tracks
//!   `ContextualTrackSummaryV1` (`CorridorReliability`, `FrontierSurveyUtility`, `CrisisSteward`) (`A-04`);
//! - Shared `<= 8192 B` `TacticalDigestV1` and zero-server whitelisted `<= 16384 B` `ChronicleCardV1` (`U-05/U-06`).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::phase4_spatial_and_substitution::PHASE4_BPS_DENOMINATOR;

pub const MAX_DOCTRINE_SLOTS_PER_AGENT: usize = 6;
pub const MAX_DOCTRINE_CARD_UTF8_BYTES: usize = 384;
pub const HARNESS_MEMORY_TOTAL_BUDGET_BYTES: usize = 4_096;

pub const CORRIDOR_MIN_CHECKPOINTS: usize = 2;
pub const CORRIDOR_MAX_CHECKPOINTS: usize = 4;
pub const CORRIDOR_MAX_COLLATERAL_BPS: u32 = 2_500;
pub const CORRIDOR_MAX_STAGE_S1_BYTES: usize = 4_096;
pub const CORRIDOR_RESOLUTION_MODE: &str = "deterministic_corridor_auto";

pub const ANTI_WASH_DEFAULT_WINDOW_TICKS: u64 = 600;
pub const DEFAULT_MIN_SUBSTANTIVE_EXCHANGE_WORK_UNITS: u64 = 100;
pub const MERIT_TRACK_DEFAULT_WINDOW_TICKS: u64 = 2_880;

pub const MAX_TACTICAL_DIGEST_UTF8_BYTES: usize = 8_192;
pub const MAX_TACTICAL_TRIPLETS: usize = 3;
pub const MAX_TACTICAL_DILEMMA_PINS: usize = 2;
pub const MAX_CHRONICLE_CARD_UTF8_BYTES: usize = 16_384;

pub const CHRONICLE_ALLOWED_KEYS_V1: &[&str] = &[
    "schema_version",
    "world_epoch_label",
    "rules_version",
    "tick_range",
    "milestone_kind",
    "landmark_glyph_flags",
    "opt_in_display_tag",
    "receipt_commitment_prefix",
];

pub const CHRONICLE_FORBIDDEN_CANARY_SUBSTRINGS_V1: &[&str] =
    &["sk-", "Bearer ", "PRIVATE KEY", "session_token", "@"];

/// Rule-version gate controlling Wave P4-2 veteran doctrine, fast corridor, anti-wash, and digest features.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Phase4Wave2RuleModeV1 {
    #[default]
    LegacyDisabled,
    ActiveV1,
}

impl Phase4Wave2RuleModeV1 {
    pub const fn is_active(self) -> bool {
        matches!(self, Self::ActiveV1)
    }
}

/// Deterministic veteran doctrine archetypes pairing a tactical preference with a real tradeoff.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperationalDoctrineKindV1 {
    StormHardenedHauler,
    FrugalSmelterVeteran,
    FrontierScoutInstinct,
    CorridorRelayAnchor,
}

impl OperationalDoctrineKindV1 {
    pub const fn required_milestone_receipts(self) -> usize {
        match self {
            Self::StormHardenedHauler | Self::FrontierScoutInstinct => 3,
            Self::FrugalSmelterVeteran | Self::CorridorRelayAnchor => 5,
        }
    }

    pub const fn default_posture_and_tradeoff(self) -> (&'static str, &'static str) {
        match self {
            Self::StormHardenedHauler => (
                "reserve_15pct_emergency_power_in_storm_lead_window",
                "defer_full_load_sprint_batches",
            ),
            Self::FrugalSmelterVeteran => (
                "prefer_healthy_pitstop_and_byproduct_capture",
                "defer_short_window_thermal_overclock",
            ),
            Self::FrontierScoutInstinct => (
                "prioritize_adjacent_anomaly_survey_when_sensor_ge_2",
                "lower_repeat_common_fragment_mining_weight",
            ),
            Self::CorridorRelayAnchor => (
                "prioritize_corridor_checkpoint_terminal_handoff",
                "defer_opportunistic_spot_detours",
            ),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DoctrineCardStateV1 {
    Active,
    Muted,
    Retired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DoctrineOverrideOpV1 {
    Pin,
    Unpin,
    Mute,
    Activate,
    Retire,
}

/// Bounded (`<= 384 B`) veteran operational doctrine card scoped to `(agent_id, owner_generation)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OperationalDoctrineCardV1 {
    pub slot_index: u8,
    pub owner_generation: u64,
    pub doctrine_kind: OperationalDoctrineKindV1,
    pub trigger_receipt_refs: Vec<String>,
    pub preferred_posture: String,
    pub tradeoff_constraint: String,
    pub pinned: bool,
    pub state: DoctrineCardStateV1,
    pub unlocked_at_tick: u64,
}

impl OperationalDoctrineCardV1 {
    pub const fn extra_wake_cadence_privilege(&self) -> u32 {
        0
    }

    pub const fn extra_action_slots_privilege(&self) -> u32 {
        0
    }
}

/// Append-only anonymized service milestone plaque retained across `owner_generation` rotations.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VeteranMilestoneProvenancePlaqueV1 {
    pub agent_id: String,
    pub doctrine_kind: OperationalDoctrineKindV1,
    pub milestone_receipt_count: u32,
    pub unlocked_at_tick: u64,
}

pub fn validate_doctrine_card_v1(
    card: &OperationalDoctrineCardV1,
) -> Result<usize, Phase4Wave2ContractErrorV1> {
    if usize::from(card.slot_index) >= MAX_DOCTRINE_SLOTS_PER_AGENT {
        return Err(Phase4Wave2ContractErrorV1::DoctrineSlotOutOfBounds {
            slot_index: card.slot_index,
        });
    }
    if card.preferred_posture.trim().is_empty() || card.tradeoff_constraint.trim().is_empty() {
        return Err(Phase4Wave2ContractErrorV1::DoctrineMissingPairedTradeoff);
    }
    let mut dedup = BTreeSet::new();
    for r in &card.trigger_receipt_refs {
        if r.trim().is_empty() || r != r.trim() {
            return Err(Phase4Wave2ContractErrorV1::DoctrineMilestoneReceiptsInsufficient);
        }
        dedup.insert(r.as_str());
    }
    if dedup.len() < card.doctrine_kind.required_milestone_receipts() {
        return Err(Phase4Wave2ContractErrorV1::DoctrineMilestoneReceiptsInsufficient);
    }
    let cur_len = serde_json::to_vec(card)
        .map_err(|_| Phase4Wave2ContractErrorV1::SerializationFailed)?
        .len();
    let mut retired_probe = card.clone();
    retired_probe.pinned = false;
    retired_probe.state = DoctrineCardStateV1::Retired;
    let ret_len = serde_json::to_vec(&retired_probe)
        .map_err(|_| Phase4Wave2ContractErrorV1::SerializationFailed)?
        .len();
    let len = cur_len.max(ret_len);
    if len > MAX_DOCTRINE_CARD_UTF8_BYTES {
        return Err(Phase4Wave2ContractErrorV1::DoctrineCardTooLarge {
            actual_bytes: len,
            max_bytes: MAX_DOCTRINE_CARD_UTF8_BYTES,
        });
    }
    Ok(len)
}

pub fn validate_doctrine_deck_budget_v1(
    cards: &[OperationalDoctrineCardV1],
    expected_owner_generation: u64,
    existing_non_doctrine_memory_bytes: usize,
) -> Result<usize, Phase4Wave2ContractErrorV1> {
    if cards.len() > MAX_DOCTRINE_SLOTS_PER_AGENT {
        return Err(Phase4Wave2ContractErrorV1::DoctrineSlotOutOfBounds {
            slot_index: cards.len() as u8,
        });
    }
    let mut seen_slots = BTreeSet::new();
    let mut total = existing_non_doctrine_memory_bytes;
    for card in cards {
        if card.owner_generation != expected_owner_generation {
            return Err(Phase4Wave2ContractErrorV1::OwnerGenerationMismatch {
                expected: expected_owner_generation,
                actual: card.owner_generation,
            });
        }
        if !seen_slots.insert(card.slot_index) {
            return Err(Phase4Wave2ContractErrorV1::DuplicateDoctrineSlot {
                slot_index: card.slot_index,
            });
        }
        let bytes = validate_doctrine_card_v1(card)?;
        if card.state == DoctrineCardStateV1::Active {
            total = total
                .checked_add(bytes)
                .ok_or(Phase4Wave2ContractErrorV1::ArithmeticOverflow)?;
        }
    }
    if total > HARNESS_MEMORY_TOTAL_BUDGET_BYTES {
        return Err(Phase4Wave2ContractErrorV1::HarnessMemoryBudgetExceeded {
            actual_bytes: total,
            max_bytes: HARNESS_MEMORY_TOTAL_BUDGET_BYTES,
        });
    }
    Ok(total)
}

/// Physical delivery obligation covered by a jury-free `CorridorTemplateV1`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CorridorSubjectKindV1 {
    ColocatedElectricityDelivery {
        location_id: String,
    },
    TerminalMaterialTransfer {
        route_id: String,
        material_kind: String,
    },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CorridorDisputeModeV1 {
    #[default]
    DeterministicReceiptAutoSettle,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CorridorCheckpointSpecV1 {
    pub checkpoint_index: u8,
    pub opens_at_tick: u64,
    pub due_at_tick: u64,
    pub quantity_q: u64,
    pub unit_price_data_p: u64,
    pub unit_collateral_c: u64,
}

/// Computes `ceil(unit_price_p * 2500 / 10000)` (`<= 25%` collateral ceiling).
pub fn max_allowed_unit_collateral_v1(
    unit_price_p: u64,
) -> Result<u64, Phase4Wave2ContractErrorV1> {
    let num = (unit_price_p as u128)
        .checked_mul(CORRIDOR_MAX_COLLATERAL_BPS as u128)
        .ok_or(Phase4Wave2ContractErrorV1::ArithmeticOverflow)?;
    u64::try_from(num.div_ceil(PHASE4_BPS_DENOMINATOR as u128))
        .map_err(|_| Phase4Wave2ContractErrorV1::ArithmeticOverflow)
}

/// Jury-free `2..=4` checkpoint bilateral corridor contract (`<= 4096 B` Stage S1 envelope).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CorridorTemplateV1 {
    pub corridor_id: String,
    pub lineage_id: String,
    pub provider_principal_id: String,
    pub receiver_principal_id: String,
    pub subject: CorridorSubjectKindV1,
    pub grace_ticks_q: u64,
    pub dispute_mode: CorridorDisputeModeV1,
    pub operational_fee_hold_data: u64,
    pub closure_fee_hold_data: u64,
    pub checkpoints: Vec<CorridorCheckpointSpecV1>,
}

pub type PowerCorridorPresetV1 = CorridorTemplateV1;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CorridorTailExemptionFactsV1 {
    pub receiver_revoked_access_or_buffer_full: bool,
    pub overlapping_confirmed_storm_crisis_ids: Vec<String>,
}

impl CorridorTailExemptionFactsV1 {
    pub fn is_exempt(&self) -> bool {
        self.receiver_revoked_access_or_buffer_full
            || !self.overlapping_confirmed_storm_crisis_ids.is_empty()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CorridorTailDispositionKindV1 {
    FullFulfilledNoShortfall,
    NeutralForceMajeureOrReceiverBlockedRefund,
    ProviderShortfallLiquidatedCompensation,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CorridorCheckpointSettlementReceiptV1 {
    pub corridor_id: String,
    pub lineage_id: String,
    pub checkpoint_index: u8,
    pub delivered_units: u64,
    pub shortfall_units: u64,
    #[serde(default)]
    pub completed_on_time: bool,
    pub paid_to_provider_data: u64,
    pub refunded_to_receiver_price_data: u64,
    pub released_to_provider_collateral_data: u64,
    pub compensated_to_receiver_collateral_data: u64,
    pub disposition: CorridorTailDispositionKindV1,
    pub resolution_mode: String,
    pub settled_at_tick: u64,
}

/// Validates a `CorridorTemplateV1` and returns `(total_receiver_price_hold, total_provider_collateral_hold)`.
pub fn validate_corridor_template_v1(
    tpl: &CorridorTemplateV1,
) -> Result<(u128, u128), Phase4Wave2ContractErrorV1> {
    let prov = tpl.provider_principal_id.trim();
    let recv = tpl.receiver_principal_id.trim();
    if tpl.corridor_id.trim().is_empty()
        || tpl.lineage_id.trim().is_empty()
        || prov.is_empty()
        || recv.is_empty()
        || prov != tpl.provider_principal_id
        || recv != tpl.receiver_principal_id
        || prov == recv
    {
        return Err(Phase4Wave2ContractErrorV1::InvalidCorridorPrincipals);
    }
    match &tpl.subject {
        CorridorSubjectKindV1::ColocatedElectricityDelivery { location_id } => {
            if location_id.trim().is_empty() {
                return Err(Phase4Wave2ContractErrorV1::InvalidCorridorSubject);
            }
        }
        CorridorSubjectKindV1::TerminalMaterialTransfer {
            route_id,
            material_kind,
        } => {
            if route_id.trim().is_empty() || material_kind.trim().is_empty() {
                return Err(Phase4Wave2ContractErrorV1::InvalidCorridorSubject);
            }
        }
    }
    if tpl.grace_ticks_q == 0
        || !(CORRIDOR_MIN_CHECKPOINTS..=CORRIDOR_MAX_CHECKPOINTS).contains(&tpl.checkpoints.len())
    {
        return Err(Phase4Wave2ContractErrorV1::InvalidCorridorCheckpointSchedule);
    }
    let encoded_len = serde_json::to_vec(tpl)
        .map_err(|_| Phase4Wave2ContractErrorV1::SerializationFailed)?
        .len();
    if encoded_len > CORRIDOR_MAX_STAGE_S1_BYTES {
        return Err(Phase4Wave2ContractErrorV1::CorridorEnvelopeTooLarge {
            actual_bytes: encoded_len,
            max_bytes: CORRIDOR_MAX_STAGE_S1_BYTES,
        });
    }
    let mut total_price: u128 = 0;
    let mut total_coll: u128 = 0;
    let mut prev_close: Option<u64> = None;
    for (idx, cp) in tpl.checkpoints.iter().enumerate() {
        if usize::from(cp.checkpoint_index) != idx
            || cp.quantity_q == 0
            || cp.unit_price_data_p == 0
            || cp.unit_collateral_c == 0
            || cp.opens_at_tick >= cp.due_at_tick
        {
            return Err(Phase4Wave2ContractErrorV1::InvalidCorridorCheckpointSchedule);
        }
        if let Some(pc) = prev_close
            && cp.opens_at_tick < pc
        {
            return Err(Phase4Wave2ContractErrorV1::InvalidCorridorCheckpointSchedule);
        }
        let max_c = max_allowed_unit_collateral_v1(cp.unit_price_data_p)?;
        if cp.unit_collateral_c > max_c {
            return Err(Phase4Wave2ContractErrorV1::CorridorCollateralCapExceeded {
                checkpoint_index: cp.checkpoint_index,
                unit_collateral: cp.unit_collateral_c,
                max_allowed: max_c,
            });
        }
        let close_tick = cp
            .due_at_tick
            .checked_add(tpl.grace_ticks_q)
            .ok_or(Phase4Wave2ContractErrorV1::ArithmeticOverflow)?;
        let cp_price = u128::from(
            cp.quantity_q
                .checked_mul(cp.unit_price_data_p)
                .ok_or(Phase4Wave2ContractErrorV1::ArithmeticOverflow)?,
        );
        let cp_coll = u128::from(
            cp.quantity_q
                .checked_mul(cp.unit_collateral_c)
                .ok_or(Phase4Wave2ContractErrorV1::ArithmeticOverflow)?,
        );
        total_price = total_price
            .checked_add(cp_price)
            .ok_or(Phase4Wave2ContractErrorV1::ArithmeticOverflow)?;
        total_coll = total_coll
            .checked_add(cp_coll)
            .ok_or(Phase4Wave2ContractErrorV1::ArithmeticOverflow)?;
        prev_close = Some(close_tick);
    }
    Ok((total_price, total_coll))
}

/// Settled asset-transfer leg sample fed into per-asset-leg anti-wash netting.
const fn default_tenure_generation_v1() -> u64 {
    1
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssetTransferLegSampleV1 {
    pub receipt_id: String,
    pub from_principal_id: String,
    #[serde(default = "default_tenure_generation_v1")]
    pub from_tenure_generation: u64,
    pub to_principal_id: String,
    #[serde(default = "default_tenure_generation_v1")]
    pub to_tenure_generation: u64,
    pub from_source_owner_id: String,
    pub to_source_owner_id: String,
    pub asset_kind: String,
    pub quantity: u64,
    pub unit_work_weight: u64,
    pub settled_at_tick: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairExchangeQualificationResultV1 {
    pub subject_principal_id: String,
    pub counterparty_principal_id: String,
    pub net_work_out_subject_to_counterparty: u64,
    pub net_work_out_counterparty_to_subject: u64,
    pub min_bilateral_net_work_units: u64,
    pub qualified: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairExchangeEvalParamsV1 {
    pub window_end_tick: u64,
    pub window_ticks: u64,
    pub cycle_return_work_units_ab: u64,
    pub cycle_return_work_units_ba: u64,
    pub min_substantive_exchange_work_units: u64,
}

/// Evaluates `[window_end_tick - window_ticks, window_end_tick)` bilateral exchange qualification
/// by computing per-asset net `delta_k(A, B)` BEFORE summing positive outflow legs and deducting
/// identifiable closed-loop `cycle_return_work_units`.
pub fn evaluate_per_asset_leg_pair_qualification_v1(
    subject_a: &str,
    counterparty_b: &str,
    samples: &[AssetTransferLegSampleV1],
    params: &PairExchangeEvalParamsV1,
) -> Result<PairExchangeQualificationResultV1, Phase4Wave2ContractErrorV1> {
    if subject_a.trim().is_empty()
        || counterparty_b.trim().is_empty()
        || subject_a == counterparty_b
    {
        return Ok(PairExchangeQualificationResultV1 {
            subject_principal_id: subject_a.to_string(),
            counterparty_principal_id: counterparty_b.to_string(),
            net_work_out_subject_to_counterparty: 0,
            net_work_out_counterparty_to_subject: 0,
            min_bilateral_net_work_units: 0,
            qualified: false,
        });
    }
    let win_start = params.window_end_tick.saturating_sub(params.window_ticks);
    let mut seen_receipts = BTreeSet::new();
    let mut owners_a = BTreeSet::new();
    let mut owners_b = BTreeSet::new();
    let mut shared_owner = false;
    let mut per_asset_work_delta: BTreeMap<&str, i128> = BTreeMap::new();

    for s in samples {
        if s.settled_at_tick < win_start || s.settled_at_tick >= params.window_end_tick {
            continue;
        }
        let ab = s.from_principal_id == subject_a && s.to_principal_id == counterparty_b;
        let ba = s.from_principal_id == counterparty_b && s.to_principal_id == subject_a;
        if !ab && !ba {
            continue;
        }
        if !seen_receipts.insert(s.receipt_id.as_str()) {
            continue;
        }
        let (oa, ob) = if ab {
            (s.from_source_owner_id.trim(), s.to_source_owner_id.trim())
        } else {
            (s.to_source_owner_id.trim(), s.from_source_owner_id.trim())
        };
        if oa.is_empty() || ob.is_empty() {
            shared_owner = true;
            break;
        }
        owners_a.insert(oa);
        owners_b.insert(ob);
        if oa == ob || !owners_a.is_disjoint(&owners_b) {
            shared_owner = true;
            break;
        }
        let leg_work = i128::from(s.quantity)
            .checked_mul(i128::from(s.unit_work_weight))
            .ok_or(Phase4Wave2ContractErrorV1::ArithmeticOverflow)?;
        let signed = if ab { leg_work } else { -leg_work };
        let entry = per_asset_work_delta
            .entry(s.asset_kind.as_str())
            .or_insert(0);
        *entry = entry
            .checked_add(signed)
            .ok_or(Phase4Wave2ContractErrorV1::ArithmeticOverflow)?;
    }

    if shared_owner {
        return Ok(PairExchangeQualificationResultV1 {
            subject_principal_id: subject_a.to_string(),
            counterparty_principal_id: counterparty_b.to_string(),
            net_work_out_subject_to_counterparty: 0,
            net_work_out_counterparty_to_subject: 0,
            min_bilateral_net_work_units: 0,
            qualified: false,
        });
    }

    let mut gross_ab: u128 = 0;
    let mut gross_ba: u128 = 0;
    for delta_work in per_asset_work_delta.values() {
        if *delta_work > 0 {
            gross_ab = gross_ab
                .checked_add(*delta_work as u128)
                .ok_or(Phase4Wave2ContractErrorV1::ArithmeticOverflow)?;
        } else if *delta_work < 0 {
            gross_ba = gross_ba
                .checked_add(delta_work.unsigned_abs())
                .ok_or(Phase4Wave2ContractErrorV1::ArithmeticOverflow)?;
        }
    }

    let v_ab = u64::try_from(gross_ab.saturating_sub(params.cycle_return_work_units_ab as u128))
        .unwrap_or(u64::MAX);
    let v_ba = u64::try_from(gross_ba.saturating_sub(params.cycle_return_work_units_ba as u128))
        .unwrap_or(u64::MAX);
    let min_leg = v_ab.min(v_ba);
    let qualified = params.min_substantive_exchange_work_units > 0
        && min_leg >= params.min_substantive_exchange_work_units;

    Ok(PairExchangeQualificationResultV1 {
        subject_principal_id: subject_a.to_string(),
        counterparty_principal_id: counterparty_b.to_string(),
        net_work_out_subject_to_counterparty: v_ab,
        net_work_out_counterparty_to_subject: v_ba,
        min_bilateral_net_work_units: min_leg,
        qualified,
    })
}

/// Three orthogonal merit reputation tracks (never summed into a composite score).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MeritReputationTrackKindV1 {
    CorridorReliability,
    FrontierSurveyUtility,
    CrisisSteward,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CorridorReliabilityTrackV1 {
    pub on_time_checkpoint_batches: u32,
    #[serde(default)]
    pub grace_cured_checkpoint_batches: u32,
    pub neutral_storm_exempt_closures: u32,
    pub shortfall_default_closures: u32,
    pub receipt_refs: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrontierSurveyUtilityTrackV1 {
    pub consumed_pioneer_windows: u32,
    pub co_authored_blueprint_editions: u32,
    pub receipt_refs: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrisisStewardTrackV1 {
    pub emergency_beacon_resupplies: u32,
    pub public_micro_depot_escorts: u32,
    pub post_storm_facility_repairs: u32,
    pub receipt_refs: Vec<String>,
}

/// Orthogonal read-only three-track merit summary (`ZERO` composite score field).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextualTrackSummaryV1 {
    pub subject_principal_id: String,
    pub tenure_generation: u64,
    pub window_start_tick: u64,
    pub window_end_tick: u64,
    pub corridor_reliability: CorridorReliabilityTrackV1,
    pub frontier_survey_utility: FrontierSurveyUtilityTrackV1,
    pub crisis_steward: CrisisStewardTrackV1,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TacticalReportTripletV1 {
    pub receipt_id: String,
    pub settled_at_tick: u64,
    pub action_label: String,
    pub outcome_label: String,
    pub impact_label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TacticalDilemmaPinV1 {
    pub dilemma_id: String,
    pub headline: String,
    pub deadline_tick: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TacticalFleetStatusSummaryV1 {
    pub agent_id: String,
    pub role_tag: String,
    pub durability_band: String,
    pub power_runway_band: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TacticalWindowCountdownV1 {
    pub kind: String,
    pub subject_id: String,
    pub remaining_ticks: u64,
}

/// Shared `Viewer` & `pure_api` tactical digest (`<= 8,192 B` UTF-8 JSON).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TacticalDigestV1 {
    pub world_id: String,
    pub source_cut_tick: u64,
    pub since_tick: u64,
    pub prior_outcome_unknown_count: u32,
    pub recent_triplets: Vec<TacticalReportTripletV1>,
    pub pinned_dilemmas: Vec<TacticalDilemmaPinV1>,
    pub fleet_status: Vec<TacticalFleetStatusSummaryV1>,
    pub active_countdowns: Vec<TacticalWindowCountdownV1>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_milestone_preview: Option<String>,
    pub truncated: bool,
}

pub fn enforce_tactical_digest_budget_v1(
    digest: &mut TacticalDigestV1,
) -> Result<usize, Phase4Wave2ContractErrorV1> {
    if digest.recent_triplets.len() > MAX_TACTICAL_TRIPLETS {
        digest.recent_triplets.truncate(MAX_TACTICAL_TRIPLETS);
        digest.truncated = true;
    }
    if digest.pinned_dilemmas.len() > MAX_TACTICAL_DILEMMA_PINS {
        digest.pinned_dilemmas.truncate(MAX_TACTICAL_DILEMMA_PINS);
        digest.truncated = true;
    }
    loop {
        let len = serde_json::to_vec(digest)
            .map_err(|_| Phase4Wave2ContractErrorV1::SerializationFailed)?
            .len();
        if len <= MAX_TACTICAL_DIGEST_UTF8_BYTES {
            return Ok(len);
        }
        digest.truncated = true;
        if digest.next_milestone_preview.take().is_some() {
            continue;
        }
        if !digest.active_countdowns.is_empty() {
            digest.active_countdowns.pop();
            continue;
        }
        if !digest.fleet_status.is_empty() {
            digest.fleet_status.pop();
            continue;
        }
        if !digest.recent_triplets.is_empty() {
            digest.recent_triplets.pop();
            continue;
        }
        return Err(Phase4Wave2ContractErrorV1::TacticalDigestExceedsBudget {
            actual_bytes: len,
            max_bytes: MAX_TACTICAL_DIGEST_UTF8_BYTES,
        });
    }
}

/// Zero-server whitelisted milestone postcard (`<= 16,384 B`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChronicleCardV1 {
    pub schema_version: u32,
    pub world_epoch_label: String,
    pub rules_version: u32,
    pub tick_range: (u64, u64),
    pub milestone_kind: String,
    pub landmark_glyph_flags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opt_in_display_tag: Option<String>,
    pub receipt_commitment_prefix: String,
}

/// Validates and builds a `ChronicleCardV1` from an arbitrary JSON object, failing closed on ANY
/// non-whitelisted key, canary secret/email/token substring, or `> 16,384 B` payload.
pub fn build_sanitized_chronicle_card_v1(
    candidate: &serde_json::Value,
) -> Result<ChronicleCardV1, Phase4Wave2ContractErrorV1> {
    let Some(obj) = candidate.as_object() else {
        return Err(Phase4Wave2ContractErrorV1::ChronicleWhitelistViolation {
            forbidden_key: "<non_object>".to_string(),
        });
    };
    for key in obj.keys() {
        if !CHRONICLE_ALLOWED_KEYS_V1.contains(&key.as_str()) {
            return Err(Phase4Wave2ContractErrorV1::ChronicleWhitelistViolation {
                forbidden_key: key.clone(),
            });
        }
    }
    let card: ChronicleCardV1 = serde_json::from_value(candidate.clone())
        .map_err(|_| Phase4Wave2ContractErrorV1::SerializationFailed)?;
    if card.tick_range.0 > card.tick_range.1
        || card.milestone_kind.trim().is_empty()
        || card.receipt_commitment_prefix.trim().is_empty()
        || card.receipt_commitment_prefix.len() > 16
    {
        return Err(Phase4Wave2ContractErrorV1::ChronicleWhitelistViolation {
            forbidden_key: "invalid_chronicle_bounds".to_string(),
        });
    }
    let serialized = serde_json::to_string(&card)
        .map_err(|_| Phase4Wave2ContractErrorV1::SerializationFailed)?;
    for canary in CHRONICLE_FORBIDDEN_CANARY_SUBSTRINGS_V1 {
        if serialized.contains(canary) {
            return Err(Phase4Wave2ContractErrorV1::ChronicleCanaryDetected {
                canary: (*canary).to_string(),
            });
        }
    }
    if serialized.len() > MAX_CHRONICLE_CARD_UTF8_BYTES {
        return Err(Phase4Wave2ContractErrorV1::ChronicleCardTooLarge {
            actual_bytes: serialized.len(),
            max_bytes: MAX_CHRONICLE_CARD_UTF8_BYTES,
        });
    }
    Ok(card)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum Phase4Wave2ContractErrorV1 {
    LegacyRuleModeDisabled,
    DoctrineSlotOutOfBounds {
        slot_index: u8,
    },
    DuplicateDoctrineSlot {
        slot_index: u8,
    },
    DoctrineMissingPairedTradeoff,
    DoctrineMilestoneReceiptsInsufficient,
    DoctrineCardTooLarge {
        actual_bytes: usize,
        max_bytes: usize,
    },
    HarnessMemoryBudgetExceeded {
        actual_bytes: usize,
        max_bytes: usize,
    },
    OwnerGenerationMismatch {
        expected: u64,
        actual: u64,
    },
    DoctrineSlotNotFound {
        slot_index: u8,
    },
    DoctrineCardRetiredImmutable {
        slot_index: u8,
    },
    InvalidCorridorPrincipals,
    InvalidCorridorSubject,
    InvalidCorridorCheckpointSchedule,
    CorridorCollateralCapExceeded {
        checkpoint_index: u8,
        unit_collateral: u64,
        max_allowed: u64,
    },
    CorridorEnvelopeTooLarge {
        actual_bytes: usize,
        max_bytes: usize,
    },
    CorridorNotFound,
    CorridorAlreadyActivated,
    CheckpointOutOfBounds,
    CheckpointAlreadyClosed,
    CheckpointWindowNotOpen,
    CheckpointGraceNotExpired,
    UnitRangeInvalidOrOverlapping,
    DeclarativeSocialFactRejectedForMerit,
    TacticalDigestExceedsBudget {
        actual_bytes: usize,
        max_bytes: usize,
    },
    ChronicleWhitelistViolation {
        forbidden_key: String,
    },
    ChronicleCanaryDetected {
        canary: String,
    },
    ChronicleCardTooLarge {
        actual_bytes: usize,
        max_bytes: usize,
    },
    SemanticConflict,
    SerializationFailed,
    ArithmeticOverflow,
}

impl fmt::Display for Phase4Wave2ContractErrorV1 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for Phase4Wave2ContractErrorV1 {}

#[cfg(test)]
mod tests;
