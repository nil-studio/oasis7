//! Rule-gated Phase-4 factory pit-stop stability-window (`W`) state helpers and
//! `native_regional_supply_use` reciprocal recognition ledger (`#11107`).
//!
//! Guarantees:
//! - Under `Phase4PlayabilityRuleModeV1::LegacyDisabled`, pausing or maintaining a factory
//!   preserves legacy `W = 0` reset behavior so historical snapshots and replays stay
//!   100% byte-identical.
//! - Under `Phase4PlayabilityRuleModeV1::ActiveV1`, planned maintenance in the healthy
//!   durability band (`>= 300_000 ppm`) retains `100%` of `same_recipe_repeat_count`
//!   (and `50%` `floor` in `150_000..300_000 ppm`) across pause/repair/resume — applying
//!   the retention reduction once per pit-stop without double-halving across pause +
//!   maintenance — while emitting a single auditable `MaintenanceTurnaroundReceiptV1`.
//! - When downstream recipient `B` actually consumes a matched regional supply delivery
//!   from supplier `A` in manufacturing settlement (`supplier != consumer`), records
//!   replay-idempotent, per-epoch capped regional supply recognition credit and emits a
//!   privacy-redacted echo fact with zero `OC` minting and zero counterparty identity leak.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use oasis7_agent_api::phase4_playability_escort::{
    FACTORY_MAX_DURABILITY_PPM, HARDWARE_PART_REPAIR_STEP_PPM, MaintenanceTurnaroundReceiptV1,
    PITSTOP_RETENTION_FULL_BPS, PITSTOP_RETENTION_ZERO_BPS, Phase4PlayabilityRuleModeV1,
    pitstop_stability_retention_bps, retained_stability_window_after_pitstop,
};
use serde::{Deserialize, Serialize};

use crate::state::industry_transition::factory_service::pause_factory_fields;
use crate::{FactoryProductionState, FactoryProductionStatus, WorldState};

/// Canonical `WorldState::module_states` key storing [`RegionalSupplyRecognitionLedgerV1`].
pub const M4_REGIONAL_SUPPLY_RECOGNITION_STATE_KEY: &str = "m4.regional_supply_recognition.v1";

/// Contextual recognition domain credited when a regional supply delivery is consumed downstream.
pub const REGIONAL_SUPPLY_RECOGNITION_DOMAIN: &str = "regional_supply_utility";

/// Default contextual recognition credit per verified downstream-consumed unit.
pub const REGIONAL_SUPPLY_DEFAULT_CREDIT_PER_UNIT: u32 = 2;

/// Maximum credited units per `(region_id, epoch, supplier_owner_id, consumer_owner_id)` pair.
pub const REGIONAL_SUPPLY_MAX_CREDITED_UNITS_PER_EPOCH_PAIR: u64 = 12;

/// Reads the active [`Phase4PlayabilityRuleModeV1`] from `state.module_states`
/// (defaulting to [`Phase4PlayabilityRuleModeV1::LegacyDisabled`] when absent).
pub fn world_phase4_playability_rule_mode(state: &WorldState) -> Phase4PlayabilityRuleModeV1 {
    state
        .module_states
        .get(M4_REGIONAL_SUPPLY_RECOGNITION_STATE_KEY)
        .and_then(|raw| serde_json::from_slice::<RegionalSupplyRecognitionLedgerV1>(raw).ok())
        .map(|ledger| ledger.mode)
        .unwrap_or_default()
}

/// Applies a factory pause transition with rule-gated stability-window (`W`) retention.
///
/// If the factory is already `Paused` under `ActiveV1`, repeated pause calls do not
/// re-apply the warning-band `50%` factor (only breakdown `< 150_000 ppm` zeros `W`).
///
/// Returns `(next_production_state, stability_window_retained_bps)`.
pub fn pause_factory_production_with_pitstop_mode(
    production: &FactoryProductionState,
    durability_before_ppm: i64,
    mode: Phase4PlayabilityRuleModeV1,
) -> (FactoryProductionState, u32) {
    if !mode.is_active() {
        let mut legacy = production.clone();
        pause_factory_fields(&mut legacy);
        return (legacy, 0);
    }

    let (retained_w, retained_bps) = if production.status == FactoryProductionStatus::Paused {
        let bps = pitstop_stability_retention_bps(mode, durability_before_ppm);
        if bps == PITSTOP_RETENTION_ZERO_BPS {
            (0, PITSTOP_RETENTION_ZERO_BPS)
        } else {
            (production.same_recipe_repeat_count, bps)
        }
    } else {
        retained_stability_window_after_pitstop(
            mode,
            durability_before_ppm,
            production.same_recipe_repeat_count,
        )
    };
    let keep_recipe_lineage = retained_w > 0;
    let next = FactoryProductionState {
        status: FactoryProductionStatus::Paused,
        active_jobs: production.active_jobs,
        current_job_id: None,
        current_recipe_id: None,
        last_started_at: production.last_started_at,
        last_completed_at: production.last_completed_at,
        last_blocked_at: production.last_blocked_at,
        last_resumed_at: production.last_resumed_at,
        current_blocker_kind: None,
        current_blocker_detail: None,
        current_blocker_action_id: production.current_blocker_action_id,
        completed_jobs: production.completed_jobs,
        last_completed_recipe_id: if keep_recipe_lineage {
            production.last_completed_recipe_id.clone()
        } else {
            None
        },
        same_recipe_repeat_count: retained_w,
        last_completed_canonical_snapshot: if keep_recipe_lineage {
            production.last_completed_canonical_snapshot.clone()
        } else {
            None
        },
    };
    (next, retained_bps)
}

/// Authoritative input bundle for [`evaluate_maintenance_turnaround_v1`].
#[derive(Debug, Clone)]
pub struct MaintenanceTurnaroundInputV1<'a> {
    pub factory_id: &'a str,
    pub operator_agent_id: &'a str,
    pub production_before: &'a FactoryProductionState,
    /// Optional pre-pause `same_recipe_repeat_count` captured when entering `Paused` for this
    /// pit-stop so `MaintenanceTurnaroundReceiptV1` reports the original pre-pitstop window.
    /// When `None` and `production_before.status == Paused`, the pause step already applied any
    /// yellow-band reduction, so maintenance preserves the paused window without halving again.
    pub pre_pause_stability_window: Option<u32>,
    pub durability_before_ppm: i64,
    pub parts_consumed: i64,
    pub settled_at_tick: u64,
    pub mode: Phase4PlayabilityRuleModeV1,
}

/// Evaluates a `MaintainFactory` pit-stop turnaround, computing the updated
/// [`FactoryProductionState`], clamped `durability_after_ppm`, and [`MaintenanceTurnaroundReceiptV1`].
pub fn evaluate_maintenance_turnaround_v1(
    input: &MaintenanceTurnaroundInputV1<'_>,
) -> Result<(FactoryProductionState, i64, MaintenanceTurnaroundReceiptV1), &'static str> {
    if input.parts_consumed <= 0 {
        return Err("consumed_parts_must_be_positive");
    }
    if !(0..=FACTORY_MAX_DURABILITY_PPM).contains(&input.durability_before_ppm) {
        return Err("durability_before_out_of_range");
    }
    let repair_delta = input
        .parts_consumed
        .checked_mul(HARDWARE_PART_REPAIR_STEP_PPM)
        .ok_or("repair_durability_overflow")?;
    let durability_after_ppm = input
        .durability_before_ppm
        .saturating_add(repair_delta)
        .min(FACTORY_MAX_DURABILITY_PPM);

    let (stability_window_before, retained_w, retained_bps) =
        if let Some(pre_pause_w) = input.pre_pause_stability_window {
            let (w_after, bps) = retained_stability_window_after_pitstop(
                input.mode,
                input.durability_before_ppm,
                pre_pause_w,
            );
            (pre_pause_w, w_after, bps)
        } else if input.production_before.status == FactoryProductionStatus::Paused {
            let paused_w = input.production_before.same_recipe_repeat_count;
            let bps = pitstop_stability_retention_bps(input.mode, input.durability_before_ppm);
            if bps == PITSTOP_RETENTION_ZERO_BPS {
                (paused_w, 0, PITSTOP_RETENTION_ZERO_BPS)
            } else {
                let effective_bps = if paused_w > 0 {
                    PITSTOP_RETENTION_FULL_BPS
                } else {
                    bps
                };
                (paused_w, paused_w, effective_bps)
            }
        } else {
            let before_w = input.production_before.same_recipe_repeat_count;
            let (w_after, bps) = retained_stability_window_after_pitstop(
                input.mode,
                input.durability_before_ppm,
                before_w,
            );
            (before_w, w_after, bps)
        };

    let keep_recipe_lineage = retained_w > 0;
    let mut production_after = input.production_before.clone();
    production_after.same_recipe_repeat_count = retained_w;
    if !keep_recipe_lineage {
        production_after.last_completed_recipe_id = None;
        production_after.last_completed_canonical_snapshot = None;
    }

    let receipt = MaintenanceTurnaroundReceiptV1 {
        factory_id: input.factory_id.to_string(),
        operator_agent_id: input.operator_agent_id.to_string(),
        durability_before_ppm: input.durability_before_ppm,
        durability_after_ppm,
        parts_consumed: input.parts_consumed,
        stability_window_before,
        stability_window_after: retained_w,
        stability_window_retained_bps: retained_bps,
        settled_at_tick: input.settled_at_tick,
    };
    Ok((production_after, durability_after_ppm, receipt))
}

/// Authoritative input describing downstream manufacturing consumption of a matched regional supply lot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegionalSupplyDownstreamUseInputV1<'a> {
    pub supply_delivery_id: &'a str,
    pub downstream_completion_id: &'a str,
    pub supplier_owner_id: &'a str,
    pub consumer_owner_id: &'a str,
    pub region_id: &'a str,
    pub site_id: &'a str,
    pub epoch: u64,
    pub supplied_material: &'a str,
    pub consumed_qty: u64,
    pub downstream_product_kind: &'a str,
    pub settled_at_tick: u64,
}

/// Privacy-redacted relief echo fact derived from verified downstream manufacturing consumption.
///
/// Physically excludes `consumer_owner_id`, private balances, and downstream routes,
/// and never issues `OC` or governance weight (`issues_ledger_reward == false`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegionalSupplyRedactedEchoFactV1 {
    pub settlement_id: String,
    pub region_id: String,
    pub site_id: String,
    pub supplied_material: String,
    pub consumed_qty: u64,
    pub downstream_product_kind: String,
    pub cumulative_unique_assisted_count: u32,
    pub settled_at_tick: u64,
    pub issues_ledger_reward: bool,
}

/// Deterministic receipt emitted when recording one downstream regional supply consumption event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegionalSupplyRecognitionReceiptV1 {
    pub settlement_id: String,
    pub supply_delivery_id: String,
    pub downstream_completion_id: String,
    pub supplier_owner_id: String,
    pub region_id: String,
    pub site_id: String,
    pub epoch: u64,
    pub supplied_material: String,
    pub consumed_qty: u64,
    pub downstream_product_kind: String,
    pub recognition_credit_awarded: u32,
    pub recognition_domain: String,
    pub redacted_echo: RegionalSupplyRedactedEchoFactV1,
}

/// Deterministic rejection errors for `native_regional_supply_use` reciprocal recognition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "error", rename_all = "snake_case")]
pub enum RegionalSupplyRecognitionError {
    LegacyDisabled,
    EmptyIdentifier {
        field: String,
    },
    ZeroConsumedQty,
    SelfSupplyIneligible {
        owner_id: String,
    },
    DuplicateSupplyOriginConsumed {
        supply_delivery_id: String,
        prior_downstream_completion_id: String,
    },
}

impl fmt::Display for RegionalSupplyRecognitionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::LegacyDisabled => {
                write!(
                    f,
                    "regional supply reciprocal recognition is disabled under legacy mode"
                )
            }
            Self::EmptyIdentifier { field } => {
                write!(
                    f,
                    "regional supply recognition missing required identifier: {field}"
                )
            }
            Self::ZeroConsumedQty => {
                write!(
                    f,
                    "regional supply consumed quantity must be greater than zero"
                )
            }
            Self::SelfSupplyIneligible { owner_id } => {
                write!(
                    f,
                    "self-supplied regional material consumption is ineligible for reciprocal recognition: {owner_id}"
                )
            }
            Self::DuplicateSupplyOriginConsumed {
                supply_delivery_id,
                prior_downstream_completion_id,
            } => write!(
                f,
                "regional supply delivery {supply_delivery_id} already consumed by {prior_downstream_completion_id}"
            ),
        }
    }
}

impl std::error::Error for RegionalSupplyRecognitionError {}

/// Replay-deterministic ledger for `native_regional_supply_use` reciprocal recognition
/// and privacy-redacted downstream manufacturing echoes.
///
/// Counterparty deduplication uses domain-separated BLAKE3 digests so serialized snapshots
/// never persist raw `consumer_owner_id` strings while keeping `100%` replay equivalence.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegionalSupplyRecognitionLedgerV1 {
    #[serde(default)]
    pub mode: Phase4PlayabilityRuleModeV1,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub receipts_by_settlement_id: BTreeMap<String, RegionalSupplyRecognitionReceiptV1>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub consumed_supply_origins: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub recognition_credit_by_supplier: BTreeMap<String, u64>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub rewarded_epoch_pair_digests: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub unique_assisted_digests_by_site_supplier: BTreeMap<String, BTreeSet<String>>,
}

impl RegionalSupplyRecognitionLedgerV1 {
    /// Creates a new ledger configured with `mode`.
    pub fn new(mode: Phase4PlayabilityRuleModeV1) -> Self {
        Self {
            mode,
            ..Self::default()
        }
    }

    /// Records downstream manufacturing consumption of a matched regional supply delivery.
    pub fn record_downstream_supply_use_v1(
        &mut self,
        input: &RegionalSupplyDownstreamUseInputV1<'_>,
    ) -> Result<RegionalSupplyRecognitionReceiptV1, RegionalSupplyRecognitionError> {
        if !self.mode.is_active() {
            return Err(RegionalSupplyRecognitionError::LegacyDisabled);
        }
        for (field, value) in [
            ("supply_delivery_id", input.supply_delivery_id),
            ("downstream_completion_id", input.downstream_completion_id),
            ("supplier_owner_id", input.supplier_owner_id),
            ("consumer_owner_id", input.consumer_owner_id),
            ("region_id", input.region_id),
            ("site_id", input.site_id),
            ("supplied_material", input.supplied_material),
            ("downstream_product_kind", input.downstream_product_kind),
        ] {
            if value.trim().is_empty() {
                return Err(RegionalSupplyRecognitionError::EmptyIdentifier {
                    field: field.to_string(),
                });
            }
        }
        if input.consumed_qty == 0 {
            return Err(RegionalSupplyRecognitionError::ZeroConsumedQty);
        }
        if input.supplier_owner_id == input.consumer_owner_id {
            return Err(RegionalSupplyRecognitionError::SelfSupplyIneligible {
                owner_id: input.supplier_owner_id.to_string(),
            });
        }

        let settlement_id = format!(
            "reg-supply-use:{}:{}",
            input.supply_delivery_id, input.downstream_completion_id
        );
        if let Some(existing) = self.receipts_by_settlement_id.get(&settlement_id) {
            return Ok(existing.clone());
        }
        if let Some(prior_completion) = self.consumed_supply_origins.get(input.supply_delivery_id) {
            return Err(
                RegionalSupplyRecognitionError::DuplicateSupplyOriginConsumed {
                    supply_delivery_id: input.supply_delivery_id.to_string(),
                    prior_downstream_completion_id: prior_completion.clone(),
                },
            );
        }

        let epoch_pair_digest = hash_domain_tuple(
            b"oasis7.m4.regional_supply.epoch_pair.v1",
            &[
                input.region_id.as_bytes(),
                &input.epoch.to_le_bytes(),
                input.supplier_owner_id.as_bytes(),
                input.consumer_owner_id.as_bytes(),
            ],
        );
        let recognition_credit_awarded =
            if self.rewarded_epoch_pair_digests.insert(epoch_pair_digest) {
                let capped_units = input
                    .consumed_qty
                    .min(REGIONAL_SUPPLY_MAX_CREDITED_UNITS_PER_EPOCH_PAIR);
                let credit =
                    capped_units.saturating_mul(u64::from(REGIONAL_SUPPLY_DEFAULT_CREDIT_PER_UNIT));
                *self
                    .recognition_credit_by_supplier
                    .entry(input.supplier_owner_id.to_string())
                    .or_insert(0) += credit;
                u32::try_from(credit).unwrap_or(u32::MAX)
            } else {
                0
            };

        let site_supplier_key = format!("{}:{}", input.site_id, input.supplier_owner_id);
        let consumer_site_digest = hash_domain_tuple(
            b"oasis7.m4.regional_supply.assisted_counterparty.v1",
            &[
                input.site_id.as_bytes(),
                input.supplier_owner_id.as_bytes(),
                input.consumer_owner_id.as_bytes(),
            ],
        );
        let assisted_set = self
            .unique_assisted_digests_by_site_supplier
            .entry(site_supplier_key)
            .or_default();
        assisted_set.insert(consumer_site_digest);
        let cumulative_unique_assisted_count =
            u32::try_from(assisted_set.len()).unwrap_or(u32::MAX);

        let redacted_echo = RegionalSupplyRedactedEchoFactV1 {
            settlement_id: settlement_id.clone(),
            region_id: input.region_id.to_string(),
            site_id: input.site_id.to_string(),
            supplied_material: input.supplied_material.to_string(),
            consumed_qty: input.consumed_qty,
            downstream_product_kind: input.downstream_product_kind.to_string(),
            cumulative_unique_assisted_count,
            settled_at_tick: input.settled_at_tick,
            issues_ledger_reward: false,
        };

        let receipt = RegionalSupplyRecognitionReceiptV1 {
            settlement_id: settlement_id.clone(),
            supply_delivery_id: input.supply_delivery_id.to_string(),
            downstream_completion_id: input.downstream_completion_id.to_string(),
            supplier_owner_id: input.supplier_owner_id.to_string(),
            region_id: input.region_id.to_string(),
            site_id: input.site_id.to_string(),
            epoch: input.epoch,
            supplied_material: input.supplied_material.to_string(),
            consumed_qty: input.consumed_qty,
            downstream_product_kind: input.downstream_product_kind.to_string(),
            recognition_credit_awarded,
            recognition_domain: REGIONAL_SUPPLY_RECOGNITION_DOMAIN.to_string(),
            redacted_echo,
        };

        self.consumed_supply_origins.insert(
            input.supply_delivery_id.to_string(),
            input.downstream_completion_id.to_string(),
        );
        self.receipts_by_settlement_id
            .insert(settlement_id, receipt.clone());
        Ok(receipt)
    }
}

fn hash_domain_tuple(domain: &[u8], parts: &[&[u8]]) -> String {
    let mut hasher = blake3::Hasher::new();
    hasher.update(domain);
    for part in parts {
        hasher.update(b":");
        hasher.update(&(part.len() as u64).to_le_bytes());
        hasher.update(b":");
        hasher.update(part);
    }
    hasher.finalize().to_hex().to_string()
}

#[cfg(test)]
mod tests;
