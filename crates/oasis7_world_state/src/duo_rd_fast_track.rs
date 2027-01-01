//! Rule-gated Phase-4 Wave P4-1 `duo-expedition-rd-preset-v1` 2-3 principal co-research
//! fast-track ledger (`#11108`):
//! - Dual isolated metering holds (`rd_fast_operational_hold = 25` transitions +
//!   `rd_fast_closure_hold = 32` transitions = `58_710 Data + 456 Electricity`).
//! - Unanimous `[N, C)` co-sign producing `RdAllocationSourceV1 (handoff_ready)` without
//!   locking a 64-person random jury panel, settling closure from `rd_fast_closure_hold`,
//!   and refunding unused operational/closure balances to the real payer.
//! - Post-`C` neutral-tail expiry settlement (`settle_expired_notice_window_neutral_tail_v1`)
//!   preserving verified baseline without requiring absent signers and releasing all unused holds.
//! - Same-transaction on-demand dispute escalation hold (`rd_dispute_escalation_hold`).
//! - Immutable `BlueprintEditionV1` (`0..=1000` bps) and `consideration_oc > 0 ->
//!   unsupported_paid_transfer_v1` whole-slot transfer boundary.

use std::collections::{BTreeMap, BTreeSet};

use oasis7_agent_api::phase4_duo_rd_and_frontier::{
    BlueprintEditionV1, DuoRdContractErrorV1, DuoRdWeightTemplateV1, Phase4DuoRdFrontierRuleModeV1,
    RD_TWO_INVOKE_DATA_PER_TRANSITION, RD_TWO_INVOKE_ELECTRICITY_PER_TRANSITION,
    RdAllocationSourceV1,
};
use serde::{Deserialize, Serialize};

use crate::WorldState;

/// Canonical `WorldState::module_states` key storing [`DuoRdFastTrackLedgerV1`].
pub const M4_PHASE4_DUO_RD_FAST_TRACK_STATE_KEY: &str = "m4.phase4_duo_rd_fast_track.v1";

/// Reads the active [`Phase4DuoRdFrontierRuleModeV1`] for `duo-expedition-rd-preset-v1`.
pub fn world_phase4_duo_rd_fast_track_rule_mode(
    state: &WorldState,
) -> Phase4DuoRdFrontierRuleModeV1 {
    state
        .module_states
        .get(M4_PHASE4_DUO_RD_FAST_TRACK_STATE_KEY)
        .and_then(|raw| serde_json::from_slice::<DuoRdFastTrackLedgerV1>(raw).ok())
        .map(|ledger| ledger.mode)
        .unwrap_or_default()
}

/// Free metering balance tracked per payer for dual-bucket RD hold conservation checks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PayerMeteringBalanceV1 {
    pub data: u64,
    pub electricity: u64,
}

/// Activation parameters for `duo-expedition-rd-preset-v1`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivateDuoRdCharterInputV1 {
    pub charter_id: String,
    pub lineage_id: String,
    pub preset_id: String,
    pub epoch: u32,
    pub principals: Vec<String>,
    pub accepted_principals: BTreeSet<String>,
    pub weights_bps: Vec<u32>,
    pub work_units_cap: u32,
    pub work_window_ticks: u64,
    pub current_body_bytes: usize,
    pub terms_digest: String,
    pub payer_id: String,
    pub quote_tick: u64,
    pub activated_at_tick: u64,
}

/// Immutable activation receipt for semantic replay idempotency.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DuoRdActivationReceiptV1 {
    pub charter_id: String,
    pub lineage_id: String,
    pub template: DuoRdWeightTemplateV1,
    pub payer_id: String,
    pub locked_operational_data: u64,
    pub locked_operational_electricity: u64,
    pub locked_closure_data: u64,
    pub locked_closure_electricity: u64,
    pub activated_at_tick: u64,
}

/// Per-unit lifecycle inside a `duo-expedition-rd-preset-v1` charter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum DuoRdWorkUnitStatusV1 {
    Unexecuted,
    InProgress {
        principal_id: String,
        started_at_tick: u64,
    },
    Completed {
        principal_id: String,
        started_at_tick: u64,
        completed_at_tick: u64,
        result_digest: String,
        source_verified: bool,
    },
}

/// Lifecycle phase of a `duo-expedition-rd-preset-v1` charter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DuoRdCharterPhaseV1 {
    WorkOpen,
    NoticeWindowOpen,
    ClosedHandoffReady,
    ClosedHandoffBlocked,
    DisputeEscalated,
}

/// Outcome of post-`C` neutral-tail settlement when `[N, C)` closes without unanimity or dispute.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum DuoRdNeutralTailOutcomeV1 {
    VerifiedBaselineHandoffReady { allocation: RdAllocationSourceV1 },
    ClosedHandoffBlocked { charter_id: String, reason: String },
}

/// On-demand dispute case instantiated only when `rd_dispute_escalation_hold` is locked in `[N, C)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DuoRdAttributionCaseV1 {
    pub case_id: String,
    pub charter_id: String,
    pub challenger_principal_id: String,
    pub escalation_payer_id: String,
    pub reason_digest: String,
    pub locked_data_hold: u64,
    pub locked_electricity_hold: u64,
    pub registered_at_tick: u64,
    pub jury_panel_draw_pending: bool,
}

/// Compact closed-epoch archive entry produced from `rd_fast_closure_hold`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompactClosedEpochArchiveV1 {
    pub charter_id: String,
    pub lineage_id: String,
    pub epoch: u32,
    pub catalog_digest: String,
    pub closure_transitions_spent: u64,
    pub operational_data_refunded: u64,
    pub operational_electricity_refunded: u64,
    pub closure_data_refunded: u64,
    pub closure_electricity_refunded: u64,
    pub archived_at_tick: u64,
}

/// Authoritative charter record for `duo-expedition-rd-preset-v1`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DuoRdCharterRecordV1 {
    pub charter_id: String,
    pub lineage_id: String,
    pub preset_id: String,
    pub principals: Vec<String>,
    pub stopped_principals: BTreeSet<String>,
    pub template: DuoRdWeightTemplateV1,
    pub terms_digest: String,
    pub payer_id: String,
    pub activated_at_tick: u64,
    pub work_deadline_tick: u64,
    pub work_units: Vec<DuoRdWorkUnitStatusV1>,
    pub phase: DuoRdCharterPhaseV1,
    pub operational_transitions_remaining: u64,
    pub operational_data_hold: u64,
    pub operational_electricity_hold: u64,
    pub closure_transitions_remaining: u64,
    pub closure_data_hold: u64,
    pub closure_electricity_hold: u64,
    pub dispute_data_hold: u64,
    pub dispute_electricity_hold: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice_tick_n: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub close_deadline_c: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog_digest: Option<String>,
    pub cosigned_principals: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finalizing_cosigner_id: Option<String>,
}

/// Input parameters for registering an on-demand `[N, C)` dispute objection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegisterDuoRdDisputeInputV1 {
    pub case_id: String,
    pub charter_id: String,
    pub challenger_principal_id: String,
    pub escalation_payer_id: String,
    pub reason_digest: String,
    pub escalation_transitions: u64,
    pub registered_at_tick: u64,
}

/// Input parameters for minting an immutable `BlueprintEditionV1`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssueBlueprintEditionInputV1 {
    pub request_id: String,
    pub charter_id: String,
    pub lineage_id: String,
    pub admitted_recipe_id: String,
    pub requested_discount_bps: u32,
    pub profile_max_discount_bps: u32,
}

/// Input parameters for whole-slot RD benefit transfer (`consideration_oc == 0` in v1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitRdSlotTransferInputV1 {
    pub request_id: String,
    pub charter_id: String,
    pub slot_index: u8,
    pub current_holder_id: String,
    pub recipient_principal_id: String,
    pub expected_rights_revision: u64,
    pub consideration_oc: u128,
}

/// Deterministic ledger for `duo-expedition-rd-preset-v1` & `BlueprintEditionV1`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DuoRdFastTrackLedgerV1 {
    pub mode: Phase4DuoRdFrontierRuleModeV1,
    pub payer_balances: BTreeMap<String, PayerMeteringBalanceV1>,
    pub total_data_fee_spent: u64,
    pub total_electricity_fee_spent: u64,
    pub charters: BTreeMap<String, DuoRdCharterRecordV1>,
    pub activation_receipts: BTreeMap<String, (String, DuoRdActivationReceiptV1)>,
    pub initial_handoff_sources: BTreeMap<String, RdAllocationSourceV1>,
    pub neutral_tail_receipts: BTreeMap<String, DuoRdNeutralTailOutcomeV1>,
    pub allocation_sources: BTreeMap<String, RdAllocationSourceV1>,
    pub allocated_lineages: BTreeMap<String, String>,
    pub closed_epoch_archives: BTreeMap<String, CompactClosedEpochArchiveV1>,
    pub dispute_cases: BTreeMap<String, DuoRdAttributionCaseV1>,
    pub dispute_case_receipts: BTreeMap<String, (String, DuoRdAttributionCaseV1)>,
    pub blueprint_editions: BTreeMap<String, BlueprintEditionV1>,
    pub blueprint_request_receipts: BTreeMap<String, (String, BlueprintEditionV1)>,
    pub slot_transfer_receipts: BTreeMap<String, (String, RdAllocationSourceV1)>,
    pub next_blueprint_edition_serial: u64,
}

impl DuoRdFastTrackLedgerV1 {
    /// Creates an active `duo-expedition-rd-preset-v1` ledger.
    pub fn new_active() -> Self {
        Self {
            mode: Phase4DuoRdFrontierRuleModeV1::ActiveV1,
            ..Self::default()
        }
    }

    /// Computes total Data + Electricity across all free payer balances, active holds, and fee sink.
    pub fn total_accounted_metering(&self) -> Result<(u128, u128), DuoRdContractErrorV1> {
        let mut total_data = self.total_data_fee_spent as u128;
        let mut total_elec = self.total_electricity_fee_spent as u128;
        for bal in self.payer_balances.values() {
            total_data = total_data
                .checked_add(bal.data as u128)
                .ok_or(DuoRdContractErrorV1::ArithmeticOverflow)?;
            total_elec = total_elec
                .checked_add(bal.electricity as u128)
                .ok_or(DuoRdContractErrorV1::ArithmeticOverflow)?;
        }
        for ch in self.charters.values() {
            total_data = total_data
                .checked_add(ch.operational_data_hold as u128)
                .and_then(|v| v.checked_add(ch.closure_data_hold as u128))
                .and_then(|v| v.checked_add(ch.dispute_data_hold as u128))
                .ok_or(DuoRdContractErrorV1::ArithmeticOverflow)?;
            total_elec = total_elec
                .checked_add(ch.operational_electricity_hold as u128)
                .and_then(|v| v.checked_add(ch.closure_electricity_hold as u128))
                .and_then(|v| v.checked_add(ch.dispute_electricity_hold as u128))
                .ok_or(DuoRdContractErrorV1::ArithmeticOverflow)?;
        }
        Ok((total_data, total_elec))
    }

    fn ensure_active(&self) -> Result<(), DuoRdContractErrorV1> {
        if !self.mode.is_active() {
            return Err(DuoRdContractErrorV1::LegacyRuleModeDisabled);
        }
        Ok(())
    }

    fn checked_transition_fees(&self, steps: u64) -> Result<(u64, u64), DuoRdContractErrorV1> {
        let next_data = self
            .total_data_fee_spent
            .checked_add(steps * RD_TWO_INVOKE_DATA_PER_TRANSITION)
            .ok_or(DuoRdContractErrorV1::ArithmeticOverflow)?;
        let next_elec = self
            .total_electricity_fee_spent
            .checked_add(steps * RD_TWO_INVOKE_ELECTRICITY_PER_TRANSITION)
            .ok_or(DuoRdContractErrorV1::ArithmeticOverflow)?;
        Ok((next_data, next_elec))
    }
}

mod lifecycle;
mod settlement;

fn spend_operational_transitions(
    charter: &mut DuoRdCharterRecordV1,
    steps: u64,
) -> Result<(), DuoRdContractErrorV1> {
    if charter.operational_transitions_remaining < steps {
        return Err(DuoRdContractErrorV1::OperationalHoldExhausted);
    }
    let data_cost = steps * RD_TWO_INVOKE_DATA_PER_TRANSITION;
    let elec_cost = steps * RD_TWO_INVOKE_ELECTRICITY_PER_TRANSITION;
    if charter.operational_data_hold < data_cost || charter.operational_electricity_hold < elec_cost
    {
        return Err(DuoRdContractErrorV1::OperationalHoldExhausted);
    }
    charter.operational_transitions_remaining -= steps;
    charter.operational_data_hold -= data_cost;
    charter.operational_electricity_hold -= elec_cost;
    Ok(())
}

fn compute_work_catalog_digest(charter_id: &str, units: &[DuoRdWorkUnitStatusV1]) -> String {
    let bytes = serde_json::to_vec(&(charter_id, units)).unwrap_or_default();
    let mut h = blake3::Hasher::new();
    h.update(b"oasis7.duo_rd.catalog_digest.v1:");
    h.update(&bytes);
    h.finalize().to_hex().to_string()
}

fn semantic_fingerprint<T: Serialize>(value: &T) -> String {
    let bytes = serde_json::to_vec(value).unwrap_or_default();
    let mut h = blake3::Hasher::new();
    h.update(b"oasis7.m4.phase4_duo_rd_fast_track.semantic_key.v1:");
    h.update(&bytes);
    h.finalize().to_hex().to_string()
}

#[cfg(test)]
mod tests;
