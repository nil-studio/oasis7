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
    BlueprintEditionV1, DUO_EXPEDITION_RD_PRESET_ID_V1, DUO_RD_FIXED_EPOCH,
    DUO_RD_MAX_CURRENT_BODY_BYTES, DUO_RD_MAX_WORK_UNITS, DUO_RD_MAX_WORK_WINDOW_TICKS,
    DUO_RD_NOTICE_WINDOW_TICKS, DUO_RD_QUOTE_ACCEPT_WINDOW_TICKS, DuoDisputeEscalationHoldQuoteV1,
    DuoRdBenefitSlotV1, DuoRdContractErrorV1, DuoRdWeightTemplateV1,
    MAX_BLUEPRINT_EFFICIENCY_DISCOUNT_BPS, Phase4DuoRdFrontierRuleModeV1,
    RD_FAST_CLOSURE_DATA_HOLD, RD_FAST_CLOSURE_ELECTRICITY_HOLD, RD_FAST_CLOSURE_TRANSITIONS,
    RD_FAST_OPERATIONAL_DATA_HOLD, RD_FAST_OPERATIONAL_ELECTRICITY_HOLD,
    RD_FAST_OPERATIONAL_TRANSITIONS, RD_FAST_TOTAL_DATA_HOLD, RD_FAST_TOTAL_ELECTRICITY_HOLD,
    RD_TWO_INVOKE_DATA_PER_TRANSITION, RD_TWO_INVOKE_ELECTRICITY_PER_TRANSITION,
    RdAllocationSourceV1, preflight_rd_share_transfer_consideration_v1,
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

    /// Activates a `duo-expedition-rd-preset-v1` charter and locks the `58_710 Data + 456 Electricity` dual hold.
    pub fn activate_duo_rd_charter_v1(
        &mut self,
        input: ActivateDuoRdCharterInputV1,
    ) -> Result<DuoRdActivationReceiptV1, DuoRdContractErrorV1> {
        if !self.mode.is_active() {
            return Err(DuoRdContractErrorV1::LegacyRuleModeDisabled);
        }
        let fp = semantic_fingerprint(&input);
        if let Some((saved_fp, saved_receipt)) = self.activation_receipts.get(&input.charter_id) {
            if saved_fp == &fp {
                return Ok(saved_receipt.clone());
            }
            return Err(DuoRdContractErrorV1::SemanticConflict);
        }
        if input.preset_id != DUO_EXPEDITION_RD_PRESET_ID_V1 {
            return Err(DuoRdContractErrorV1::InvalidPresetIdentifier);
        }
        if input.charter_id.trim().is_empty()
            || input.lineage_id.trim().is_empty()
            || input.terms_digest.trim().is_empty()
            || input.payer_id.trim().is_empty()
            || input.epoch != DUO_RD_FIXED_EPOCH
            || !(1..=DUO_RD_MAX_WORK_UNITS).contains(&input.work_units_cap)
            || !(1..=DUO_RD_MAX_WORK_WINDOW_TICKS).contains(&input.work_window_ticks)
            || input.current_body_bytes > DUO_RD_MAX_CURRENT_BODY_BYTES
        {
            return Err(DuoRdContractErrorV1::InvalidEpochOrEnvelopeBounds);
        }

        let mut dedup = BTreeSet::new();
        for p in &input.principals {
            if p.trim().is_empty() || p != p.trim() || !dedup.insert(p.as_str()) {
                return Err(DuoRdContractErrorV1::InvalidPrincipalRoster);
            }
        }
        let Some(template) = DuoRdWeightTemplateV1::from_bps_slice(&input.weights_bps) else {
            return Err(DuoRdContractErrorV1::UnsupportedWeightTemplate);
        };
        if template.principal_count() != input.principals.len() {
            return Err(DuoRdContractErrorV1::UnsupportedWeightTemplate);
        }

        let quote_expiry = input
            .quote_tick
            .checked_add(DUO_RD_QUOTE_ACCEPT_WINDOW_TICKS)
            .ok_or(DuoRdContractErrorV1::ArithmeticOverflow)?;
        if input.activated_at_tick < input.quote_tick
            || input.activated_at_tick >= quote_expiry
            || !input
                .principals
                .iter()
                .all(|p| input.accepted_principals.contains(p))
        {
            return Err(DuoRdContractErrorV1::AcceptanceIncompleteOrExpired);
        }
        if self.allocated_lineages.contains_key(&input.lineage_id) {
            return Err(DuoRdContractErrorV1::LineageAllocationAlreadyExists);
        }

        let work_deadline_tick = input
            .activated_at_tick
            .checked_add(input.work_window_ticks)
            .ok_or(DuoRdContractErrorV1::ArithmeticOverflow)?;
        let next_data_spent = self
            .total_data_fee_spent
            .checked_add(RD_TWO_INVOKE_DATA_PER_TRANSITION)
            .ok_or(DuoRdContractErrorV1::ArithmeticOverflow)?;
        let next_elec_spent = self
            .total_electricity_fee_spent
            .checked_add(RD_TWO_INVOKE_ELECTRICITY_PER_TRANSITION)
            .ok_or(DuoRdContractErrorV1::ArithmeticOverflow)?;

        let payer = self
            .payer_balances
            .get_mut(&input.payer_id)
            .ok_or(DuoRdContractErrorV1::InsufficientPayerHoldBalance)?;
        if payer.data < RD_FAST_TOTAL_DATA_HOLD
            || payer.electricity < RD_FAST_TOTAL_ELECTRICITY_HOLD
        {
            return Err(DuoRdContractErrorV1::InsufficientPayerHoldBalance);
        }
        payer.data -= RD_FAST_TOTAL_DATA_HOLD;
        payer.electricity -= RD_FAST_TOTAL_ELECTRICITY_HOLD;
        self.total_data_fee_spent = next_data_spent;
        self.total_electricity_fee_spent = next_elec_spent;

        let record = DuoRdCharterRecordV1 {
            charter_id: input.charter_id.clone(),
            lineage_id: input.lineage_id.clone(),
            preset_id: input.preset_id,
            principals: input.principals,
            stopped_principals: BTreeSet::new(),
            template,
            terms_digest: input.terms_digest,
            payer_id: input.payer_id.clone(),
            activated_at_tick: input.activated_at_tick,
            work_deadline_tick,
            work_units: vec![DuoRdWorkUnitStatusV1::Unexecuted; input.work_units_cap as usize],
            phase: DuoRdCharterPhaseV1::WorkOpen,
            operational_transitions_remaining: RD_FAST_OPERATIONAL_TRANSITIONS - 1,
            operational_data_hold: RD_FAST_OPERATIONAL_DATA_HOLD
                - RD_TWO_INVOKE_DATA_PER_TRANSITION,
            operational_electricity_hold: RD_FAST_OPERATIONAL_ELECTRICITY_HOLD
                - RD_TWO_INVOKE_ELECTRICITY_PER_TRANSITION,
            closure_transitions_remaining: RD_FAST_CLOSURE_TRANSITIONS,
            closure_data_hold: RD_FAST_CLOSURE_DATA_HOLD,
            closure_electricity_hold: RD_FAST_CLOSURE_ELECTRICITY_HOLD,
            dispute_data_hold: 0,
            dispute_electricity_hold: 0,
            notice_tick_n: None,
            close_deadline_c: None,
            catalog_digest: None,
            cosigned_principals: BTreeSet::new(),
            finalizing_cosigner_id: None,
        };
        let receipt = DuoRdActivationReceiptV1 {
            charter_id: input.charter_id.clone(),
            lineage_id: input.lineage_id,
            template,
            payer_id: input.payer_id,
            locked_operational_data: RD_FAST_OPERATIONAL_DATA_HOLD,
            locked_operational_electricity: RD_FAST_OPERATIONAL_ELECTRICITY_HOLD,
            locked_closure_data: RD_FAST_CLOSURE_DATA_HOLD,
            locked_closure_electricity: RD_FAST_CLOSURE_ELECTRICITY_HOLD,
            activated_at_tick: input.activated_at_tick,
        };
        self.charters.insert(input.charter_id.clone(), record);
        self.activation_receipts
            .insert(input.charter_id, (fp, receipt.clone()));
        Ok(receipt)
    }

    /// Starts a work unit (`BeginRDWork`) using 1 operational transition without touching closure hold.
    pub fn begin_duo_rd_work_v1(
        &mut self,
        charter_id: &str,
        principal_id: &str,
        unit_index: u32,
        current_tick: u64,
    ) -> Result<(), DuoRdContractErrorV1> {
        if !self.mode.is_active() {
            return Err(DuoRdContractErrorV1::LegacyRuleModeDisabled);
        }
        let next_data = self
            .total_data_fee_spent
            .checked_add(RD_TWO_INVOKE_DATA_PER_TRANSITION)
            .ok_or(DuoRdContractErrorV1::ArithmeticOverflow)?;
        let next_elec = self
            .total_electricity_fee_spent
            .checked_add(RD_TWO_INVOKE_ELECTRICITY_PER_TRANSITION)
            .ok_or(DuoRdContractErrorV1::ArithmeticOverflow)?;
        let charter = self
            .charters
            .get_mut(charter_id)
            .ok_or(DuoRdContractErrorV1::InvalidCharterLifecycleState)?;
        if charter.phase != DuoRdCharterPhaseV1::WorkOpen
            || current_tick < charter.activated_at_tick
            || current_tick >= charter.work_deadline_tick
        {
            return Err(DuoRdContractErrorV1::InvalidCharterLifecycleState);
        }
        if !charter.principals.iter().any(|p| p == principal_id)
            || charter.stopped_principals.contains(principal_id)
        {
            return Err(DuoRdContractErrorV1::InvalidPrincipalRoster);
        }
        let Some(existing_slot) = charter.work_units.get(unit_index as usize) else {
            return Err(DuoRdContractErrorV1::InvalidWorkUnitTransition);
        };
        if !matches!(existing_slot, DuoRdWorkUnitStatusV1::Unexecuted) {
            return Err(DuoRdContractErrorV1::InvalidWorkUnitTransition);
        }
        spend_operational_transitions(charter, 1)?;
        charter.work_units[unit_index as usize] = DuoRdWorkUnitStatusV1::InProgress {
            principal_id: principal_id.to_string(),
            started_at_tick: current_tick,
        };
        self.total_data_fee_spent = next_data;
        self.total_electricity_fee_spent = next_elec;
        Ok(())
    }

    /// Records the authoritative result of a previously started work unit (`RecordRDResult`).
    pub fn record_duo_rd_result_v1(
        &mut self,
        charter_id: &str,
        unit_index: u32,
        result_digest: &str,
        source_verified: bool,
        completed_at_tick: u64,
    ) -> Result<(), DuoRdContractErrorV1> {
        if !self.mode.is_active() {
            return Err(DuoRdContractErrorV1::LegacyRuleModeDisabled);
        }
        if result_digest.trim().is_empty() {
            return Err(DuoRdContractErrorV1::InvalidWorkUnitTransition);
        }
        let next_data = self
            .total_data_fee_spent
            .checked_add(RD_TWO_INVOKE_DATA_PER_TRANSITION)
            .ok_or(DuoRdContractErrorV1::ArithmeticOverflow)?;
        let next_elec = self
            .total_electricity_fee_spent
            .checked_add(RD_TWO_INVOKE_ELECTRICITY_PER_TRANSITION)
            .ok_or(DuoRdContractErrorV1::ArithmeticOverflow)?;
        let charter = self
            .charters
            .get_mut(charter_id)
            .ok_or(DuoRdContractErrorV1::InvalidCharterLifecycleState)?;
        if charter.phase != DuoRdCharterPhaseV1::WorkOpen {
            return Err(DuoRdContractErrorV1::InvalidCharterLifecycleState);
        }
        let Some(slot) = charter.work_units.get(unit_index as usize) else {
            return Err(DuoRdContractErrorV1::InvalidWorkUnitTransition);
        };
        let DuoRdWorkUnitStatusV1::InProgress {
            principal_id,
            started_at_tick,
        } = slot.clone()
        else {
            return Err(DuoRdContractErrorV1::InvalidWorkUnitTransition);
        };
        if completed_at_tick < started_at_tick {
            return Err(DuoRdContractErrorV1::InvalidWorkUnitTransition);
        }
        spend_operational_transitions(charter, 1)?;
        charter.work_units[unit_index as usize] = DuoRdWorkUnitStatusV1::Completed {
            principal_id,
            started_at_tick,
            completed_at_tick,
            result_digest: result_digest.to_string(),
            source_verified,
        };
        self.total_data_fee_spent = next_data;
        self.total_electricity_fee_spent = next_elec;
        Ok(())
    }

    /// Disables future `BeginRDWork` for `principal_id` without forfeiting prior results or slot share.
    pub fn stop_principal_future_work_v1(
        &mut self,
        charter_id: &str,
        principal_id: &str,
    ) -> Result<(), DuoRdContractErrorV1> {
        if !self.mode.is_active() {
            return Err(DuoRdContractErrorV1::LegacyRuleModeDisabled);
        }
        let next_data = self
            .total_data_fee_spent
            .checked_add(RD_TWO_INVOKE_DATA_PER_TRANSITION)
            .ok_or(DuoRdContractErrorV1::ArithmeticOverflow)?;
        let next_elec = self
            .total_electricity_fee_spent
            .checked_add(RD_TWO_INVOKE_ELECTRICITY_PER_TRANSITION)
            .ok_or(DuoRdContractErrorV1::ArithmeticOverflow)?;
        let charter = self
            .charters
            .get_mut(charter_id)
            .ok_or(DuoRdContractErrorV1::InvalidCharterLifecycleState)?;
        if charter.phase != DuoRdCharterPhaseV1::WorkOpen {
            return Err(DuoRdContractErrorV1::InvalidCharterLifecycleState);
        }
        if !charter.principals.iter().any(|p| p == principal_id)
            || charter.stopped_principals.contains(principal_id)
        {
            return Err(DuoRdContractErrorV1::InvalidPrincipalRoster);
        }
        spend_operational_transitions(charter, 1)?;
        charter.stopped_principals.insert(principal_id.to_string());
        self.total_data_fee_spent = next_data;
        self.total_electricity_fee_spent = next_elec;
        Ok(())
    }

    /// Closes work (`CloseRDWork`), publishes attribution notice `N`, and computes canonical catalog digest.
    pub fn close_duo_rd_work_v1(
        &mut self,
        charter_id: &str,
        close_tick_n: u64,
    ) -> Result<String, DuoRdContractErrorV1> {
        if !self.mode.is_active() {
            return Err(DuoRdContractErrorV1::LegacyRuleModeDisabled);
        }
        let deadline_c = close_tick_n
            .checked_add(DUO_RD_NOTICE_WINDOW_TICKS)
            .ok_or(DuoRdContractErrorV1::ArithmeticOverflow)?;
        let next_data = self
            .total_data_fee_spent
            .checked_add(RD_TWO_INVOKE_DATA_PER_TRANSITION)
            .ok_or(DuoRdContractErrorV1::ArithmeticOverflow)?;
        let next_elec = self
            .total_electricity_fee_spent
            .checked_add(RD_TWO_INVOKE_ELECTRICITY_PER_TRANSITION)
            .ok_or(DuoRdContractErrorV1::ArithmeticOverflow)?;
        let charter = self
            .charters
            .get_mut(charter_id)
            .ok_or(DuoRdContractErrorV1::InvalidCharterLifecycleState)?;
        if charter.phase != DuoRdCharterPhaseV1::WorkOpen
            || close_tick_n < charter.activated_at_tick
        {
            return Err(DuoRdContractErrorV1::InvalidCharterLifecycleState);
        }
        if charter
            .work_units
            .iter()
            .any(|u| matches!(u, DuoRdWorkUnitStatusV1::InProgress { .. }))
        {
            return Err(DuoRdContractErrorV1::InvalidWorkUnitTransition);
        }
        spend_operational_transitions(charter, 1)?;
        let digest = compute_work_catalog_digest(&charter.charter_id, &charter.work_units);
        charter.phase = DuoRdCharterPhaseV1::NoticeWindowOpen;
        charter.notice_tick_n = Some(close_tick_n);
        charter.close_deadline_c = Some(deadline_c);
        charter.catalog_digest = Some(digest.clone());
        self.total_data_fee_spent = next_data;
        self.total_electricity_fee_spent = next_elec;
        Ok(digest)
    }

    /// Submits `CoSignUncontestedAttributionV1` in `[N, C)`. Once all `m` principals co-sign with
    /// verified sources, produces `RdAllocationSourceV1 (handoff_ready)` without locking a 64-person
    /// jury, settles closure from `rd_fast_closure_hold`, and refunds unused holds to the payer.
    pub fn cosign_uncontested_attribution_v1(
        &mut self,
        charter_id: &str,
        principal_id: &str,
        expected_catalog_digest: &str,
        current_tick: u64,
    ) -> Result<Option<RdAllocationSourceV1>, DuoRdContractErrorV1> {
        if !self.mode.is_active() {
            return Err(DuoRdContractErrorV1::LegacyRuleModeDisabled);
        }
        let charter_ro = self
            .charters
            .get(charter_id)
            .ok_or(DuoRdContractErrorV1::InvalidCharterLifecycleState)?;
        let (Some(n), Some(c), Some(actual_digest)) = (
            charter_ro.notice_tick_n,
            charter_ro.close_deadline_c,
            charter_ro.catalog_digest.as_deref(),
        ) else {
            return Err(DuoRdContractErrorV1::InvalidCharterLifecycleState);
        };
        if current_tick < n || current_tick >= c {
            return Err(DuoRdContractErrorV1::NoticeWindowClosedOrNotStarted);
        }
        if actual_digest != expected_catalog_digest {
            return Err(DuoRdContractErrorV1::CatalogDigestMismatch);
        }
        if !charter_ro.principals.iter().any(|p| p == principal_id) {
            return Err(DuoRdContractErrorV1::InvalidPrincipalRoster);
        }
        if charter_ro.phase == DuoRdCharterPhaseV1::ClosedHandoffReady
            && charter_ro.cosigned_principals.contains(principal_id)
        {
            if charter_ro.finalizing_cosigner_id.as_deref() == Some(principal_id) {
                return Ok(self.initial_handoff_sources.get(charter_id).cloned());
            }
            return Ok(None);
        }
        if charter_ro.phase != DuoRdCharterPhaseV1::NoticeWindowOpen {
            return Err(DuoRdContractErrorV1::InvalidCharterLifecycleState);
        }
        if charter_ro.cosigned_principals.contains(principal_id) {
            return Ok(None);
        }

        let will_complete = charter_ro.cosigned_principals.len() + 1 == charter_ro.principals.len();
        if will_complete {
            if self.allocated_lineages.contains_key(&charter_ro.lineage_id) {
                return Err(DuoRdContractErrorV1::LineageAllocationAlreadyExists);
            }
            if !all_completed_sources_verified(&charter_ro.work_units) {
                return Err(DuoRdContractErrorV1::UnverifiedContributionSource);
            }
        }

        let op_steps_needed = if will_complete { 2 } else { 1 };
        if charter_ro.operational_transitions_remaining < op_steps_needed {
            return Err(DuoRdContractErrorV1::OperationalHoldExhausted);
        }
        let op_data_fee = op_steps_needed * RD_TWO_INVOKE_DATA_PER_TRANSITION;
        let op_elec_fee = op_steps_needed * RD_TWO_INVOKE_ELECTRICITY_PER_TRANSITION;

        if !will_complete {
            let next_data = self
                .total_data_fee_spent
                .checked_add(op_data_fee)
                .ok_or(DuoRdContractErrorV1::ArithmeticOverflow)?;
            let next_elec = self
                .total_electricity_fee_spent
                .checked_add(op_elec_fee)
                .ok_or(DuoRdContractErrorV1::ArithmeticOverflow)?;
            let charter = self
                .charters
                .get_mut(charter_id)
                .ok_or(DuoRdContractErrorV1::InvalidCharterLifecycleState)?;
            spend_operational_transitions(charter, 1)?;
            charter.cosigned_principals.insert(principal_id.to_string());
            self.total_data_fee_spent = next_data;
            self.total_electricity_fee_spent = next_elec;
            return Ok(None);
        }

        let allocation = self.finalize_uncontested_closure_and_refund(
            charter_id,
            Some(principal_id),
            op_steps_needed,
            n,
            current_tick,
            true,
        )?;
        Ok(allocation)
    }

    /// Settles an expired `[N, C)` notice window (`current_tick >= C`) where no funded dispute
    /// was registered, preserving the verified baseline without requiring absent signers and
    /// releasing all unused operational and closure holds back to the real payer.
    pub fn settle_expired_notice_window_neutral_tail_v1(
        &mut self,
        charter_id: &str,
        current_tick: u64,
    ) -> Result<DuoRdNeutralTailOutcomeV1, DuoRdContractErrorV1> {
        if !self.mode.is_active() {
            return Err(DuoRdContractErrorV1::LegacyRuleModeDisabled);
        }
        if let Some(saved) = self.neutral_tail_receipts.get(charter_id) {
            return Ok(saved.clone());
        }
        let charter_ro = self
            .charters
            .get(charter_id)
            .ok_or(DuoRdContractErrorV1::InvalidCharterLifecycleState)?;
        let (Some(n), Some(c)) = (charter_ro.notice_tick_n, charter_ro.close_deadline_c) else {
            return Err(DuoRdContractErrorV1::InvalidCharterLifecycleState);
        };
        if current_tick < c {
            return Err(DuoRdContractErrorV1::NoticeWindowClosedOrNotStarted);
        }
        if charter_ro.phase != DuoRdCharterPhaseV1::NoticeWindowOpen {
            return Err(DuoRdContractErrorV1::InvalidCharterLifecycleState);
        }

        let lineage_conflict = self.allocated_lineages.contains_key(&charter_ro.lineage_id);
        let sources_ok = all_completed_sources_verified(&charter_ro.work_units);
        let has_handoff_op = charter_ro.operational_transitions_remaining >= 1;
        let can_handoff = !lineage_conflict && sources_ok && has_handoff_op;
        let op_steps = if can_handoff { 1 } else { 0 };

        let maybe_alloc = self.finalize_uncontested_closure_and_refund(
            charter_id,
            None,
            op_steps,
            n,
            current_tick,
            can_handoff,
        )?;
        let outcome = if let Some(allocation) = maybe_alloc {
            DuoRdNeutralTailOutcomeV1::VerifiedBaselineHandoffReady { allocation }
        } else {
            let reason = if lineage_conflict {
                "lineage_allocation_already_exists"
            } else if !sources_ok {
                "unverified_or_empty_contribution_baseline"
            } else {
                "operational_hold_exhausted_for_handoff"
            };
            DuoRdNeutralTailOutcomeV1::ClosedHandoffBlocked {
                charter_id: charter_id.to_string(),
                reason: reason.to_string(),
            }
        };
        self.neutral_tail_receipts
            .insert(charter_id.to_string(), outcome.clone());
        Ok(outcome)
    }

    fn finalize_uncontested_closure_and_refund(
        &mut self,
        charter_id: &str,
        finalizing_cosigner: Option<&str>,
        op_steps_needed: u64,
        notice_tick_n: u64,
        current_tick: u64,
        emit_handoff_ready: bool,
    ) -> Result<Option<RdAllocationSourceV1>, DuoRdContractErrorV1> {
        let charter_ro = self
            .charters
            .get(charter_id)
            .ok_or(DuoRdContractErrorV1::InvalidCharterLifecycleState)?;
        if charter_ro.operational_transitions_remaining < op_steps_needed {
            return Err(DuoRdContractErrorV1::OperationalHoldExhausted);
        }
        let op_data_fee = op_steps_needed * RD_TWO_INVOKE_DATA_PER_TRANSITION;
        let op_elec_fee = op_steps_needed * RD_TWO_INVOKE_ELECTRICITY_PER_TRANSITION;

        let completed_units = charter_ro
            .work_units
            .iter()
            .filter(|u| matches!(u, DuoRdWorkUnitStatusV1::Completed { .. }))
            .count() as u64;
        let m = charter_ro.principals.len() as u64;
        let closure_steps = (completed_units * 2 + m * 3 + 5).min(RD_FAST_CLOSURE_TRANSITIONS);
        if charter_ro.closure_transitions_remaining < closure_steps {
            return Err(DuoRdContractErrorV1::ClosureHoldExhausted);
        }
        let cl_data_fee = closure_steps * RD_TWO_INVOKE_DATA_PER_TRANSITION;
        let cl_elec_fee = closure_steps * RD_TWO_INVOKE_ELECTRICITY_PER_TRANSITION;

        let op_data_refund = charter_ro.operational_data_hold - op_data_fee;
        let op_elec_refund = charter_ro.operational_electricity_hold - op_elec_fee;
        let cl_data_refund = charter_ro.closure_data_hold - cl_data_fee;
        let cl_elec_refund = charter_ro.closure_electricity_hold - cl_elec_fee;

        let total_data_refund = op_data_refund
            .checked_add(cl_data_refund)
            .ok_or(DuoRdContractErrorV1::ArithmeticOverflow)?;
        let total_elec_refund = op_elec_refund
            .checked_add(cl_elec_refund)
            .ok_or(DuoRdContractErrorV1::ArithmeticOverflow)?;
        let payer_id = charter_ro.payer_id.clone();
        let payer_ro = self
            .payer_balances
            .get(&payer_id)
            .ok_or(DuoRdContractErrorV1::InsufficientPayerHoldBalance)?;
        let new_payer_data = payer_ro
            .data
            .checked_add(total_data_refund)
            .ok_or(DuoRdContractErrorV1::ArithmeticOverflow)?;
        let new_payer_elec = payer_ro
            .electricity
            .checked_add(total_elec_refund)
            .ok_or(DuoRdContractErrorV1::ArithmeticOverflow)?;
        let next_data_spent = self
            .total_data_fee_spent
            .checked_add(op_data_fee)
            .and_then(|v| v.checked_add(cl_data_fee))
            .ok_or(DuoRdContractErrorV1::ArithmeticOverflow)?;
        let next_elec_spent = self
            .total_electricity_fee_spent
            .checked_add(op_elec_fee)
            .and_then(|v| v.checked_add(cl_elec_fee))
            .ok_or(DuoRdContractErrorV1::ArithmeticOverflow)?;

        let charter = self
            .charters
            .get_mut(charter_id)
            .ok_or(DuoRdContractErrorV1::InvalidCharterLifecycleState)?;
        if let Some(signer) = finalizing_cosigner {
            charter.cosigned_principals.insert(signer.to_string());
            charter.finalizing_cosigner_id = Some(signer.to_string());
        }
        charter.operational_transitions_remaining = 0;
        charter.operational_data_hold = 0;
        charter.operational_electricity_hold = 0;
        charter.closure_transitions_remaining = 0;
        charter.closure_data_hold = 0;
        charter.closure_electricity_hold = 0;
        charter.phase = if emit_handoff_ready {
            DuoRdCharterPhaseV1::ClosedHandoffReady
        } else {
            DuoRdCharterPhaseV1::ClosedHandoffBlocked
        };

        let catalog_digest = charter.catalog_digest.clone().unwrap_or_default();
        let lineage_id = charter.lineage_id.clone();
        let maybe_allocation = if emit_handoff_ready {
            let weights = charter.template.weights_bps();
            let slots = charter
                .principals
                .iter()
                .enumerate()
                .map(|(idx, p)| DuoRdBenefitSlotV1 {
                    slot_index: idx as u8,
                    initial_principal_id: p.clone(),
                    current_holder_id: p.clone(),
                    share_bps: weights[idx],
                })
                .collect();
            Some(RdAllocationSourceV1 {
                charter_id: charter.charter_id.clone(),
                lineage_id: lineage_id.clone(),
                preset_id: charter.preset_id.clone(),
                terms_digest: charter.terms_digest.clone(),
                catalog_digest: catalog_digest.clone(),
                notice_tick_n,
                handoff_ready_at_tick: current_tick,
                slots,
                rights_revision: 1,
                handoff_ready: true,
                jury_panel_locked: false,
            })
        } else {
            None
        };
        let archive = CompactClosedEpochArchiveV1 {
            charter_id: charter.charter_id.clone(),
            lineage_id: lineage_id.clone(),
            epoch: DUO_RD_FIXED_EPOCH,
            catalog_digest,
            closure_transitions_spent: closure_steps,
            operational_data_refunded: op_data_refund,
            operational_electricity_refunded: op_elec_refund,
            closure_data_refunded: cl_data_refund,
            closure_electricity_refunded: cl_elec_refund,
            archived_at_tick: current_tick,
        };

        if let Some(payer) = self.payer_balances.get_mut(&payer_id) {
            payer.data = new_payer_data;
            payer.electricity = new_payer_elec;
        }
        self.total_data_fee_spent = next_data_spent;
        self.total_electricity_fee_spent = next_elec_spent;
        self.closed_epoch_archives
            .insert(charter_id.to_string(), archive);
        if let Some(ref allocation) = maybe_allocation {
            self.allocated_lineages
                .insert(lineage_id, charter_id.to_string());
            self.initial_handoff_sources
                .insert(charter_id.to_string(), allocation.clone());
            self.allocation_sources
                .insert(charter_id.to_string(), allocation.clone());
        }
        Ok(maybe_allocation)
    }

    /// Registers an `[N, C)` objection ONLY if `rd_dispute_escalation_hold` is locked in the same transaction.
    pub fn register_duo_rd_dispute_case_v1(
        &mut self,
        input: RegisterDuoRdDisputeInputV1,
    ) -> Result<DuoRdAttributionCaseV1, DuoRdContractErrorV1> {
        if !self.mode.is_active() {
            return Err(DuoRdContractErrorV1::LegacyRuleModeDisabled);
        }
        let fp = semantic_fingerprint(&input);
        if let Some((saved_fp, saved_case)) = self.dispute_case_receipts.get(&input.case_id) {
            if saved_fp == &fp {
                return Ok(saved_case.clone());
            }
            return Err(DuoRdContractErrorV1::SemanticConflict);
        }
        if input.case_id.trim().is_empty() || input.reason_digest.trim().is_empty() {
            return Err(DuoRdContractErrorV1::InvalidCharterLifecycleState);
        }
        let quote =
            DuoDisputeEscalationHoldQuoteV1::from_transitions(input.escalation_transitions)?;
        let charter_ro = self
            .charters
            .get(&input.charter_id)
            .ok_or(DuoRdContractErrorV1::InvalidCharterLifecycleState)?;
        if charter_ro.phase != DuoRdCharterPhaseV1::NoticeWindowOpen {
            return Err(DuoRdContractErrorV1::InvalidCharterLifecycleState);
        }
        let (Some(n), Some(c)) = (charter_ro.notice_tick_n, charter_ro.close_deadline_c) else {
            return Err(DuoRdContractErrorV1::InvalidCharterLifecycleState);
        };
        if input.registered_at_tick < n || input.registered_at_tick >= c {
            return Err(DuoRdContractErrorV1::NoticeWindowClosedOrNotStarted);
        }
        if !charter_ro
            .principals
            .iter()
            .any(|p| p == &input.challenger_principal_id)
        {
            return Err(DuoRdContractErrorV1::InvalidPrincipalRoster);
        }

        let payer = self
            .payer_balances
            .get_mut(&input.escalation_payer_id)
            .ok_or(DuoRdContractErrorV1::DisputeEscalationHoldInsufficient)?;
        if payer.data < quote.data_hold || payer.electricity < quote.electricity_hold {
            return Err(DuoRdContractErrorV1::DisputeEscalationHoldInsufficient);
        }
        payer.data -= quote.data_hold;
        payer.electricity -= quote.electricity_hold;

        let charter = self
            .charters
            .get_mut(&input.charter_id)
            .ok_or(DuoRdContractErrorV1::InvalidCharterLifecycleState)?;
        charter.dispute_data_hold = quote.data_hold;
        charter.dispute_electricity_hold = quote.electricity_hold;
        charter.phase = DuoRdCharterPhaseV1::DisputeEscalated;

        let case = DuoRdAttributionCaseV1 {
            case_id: input.case_id.clone(),
            charter_id: input.charter_id.clone(),
            challenger_principal_id: input.challenger_principal_id,
            escalation_payer_id: input.escalation_payer_id,
            reason_digest: input.reason_digest,
            locked_data_hold: quote.data_hold,
            locked_electricity_hold: quote.electricity_hold,
            registered_at_tick: input.registered_at_tick,
            jury_panel_draw_pending: true,
        };
        self.dispute_cases.insert(input.charter_id, case.clone());
        self.dispute_case_receipts
            .insert(input.case_id, (fp, case.clone()));
        Ok(case)
    }

    /// Mints an immutable `BlueprintEditionV1` (`0..=1000` bps) from a `handoff_ready` allocation source.
    pub fn issue_blueprint_edition_v1(
        &mut self,
        input: IssueBlueprintEditionInputV1,
    ) -> Result<BlueprintEditionV1, DuoRdContractErrorV1> {
        if !self.mode.is_active() {
            return Err(DuoRdContractErrorV1::LegacyRuleModeDisabled);
        }
        let fp = semantic_fingerprint(&input);
        if let Some((saved_fp, saved_ed)) = self.blueprint_request_receipts.get(&input.request_id) {
            if saved_fp == &fp {
                return Ok(saved_ed.clone());
            }
            return Err(DuoRdContractErrorV1::SemanticConflict);
        }
        if input.request_id.trim().is_empty() || input.admitted_recipe_id.trim().is_empty() {
            return Err(DuoRdContractErrorV1::InvalidCharterLifecycleState);
        }
        let effective_cap = input
            .profile_max_discount_bps
            .min(MAX_BLUEPRINT_EFFICIENCY_DISCOUNT_BPS);
        if input.profile_max_discount_bps > MAX_BLUEPRINT_EFFICIENCY_DISCOUNT_BPS
            || input.requested_discount_bps > effective_cap
        {
            return Err(DuoRdContractErrorV1::BlueprintDiscountExceedsCap {
                requested_bps: input
                    .requested_discount_bps
                    .max(input.profile_max_discount_bps),
                max_bps: effective_cap,
            });
        }
        let Some(allocation) = self.allocation_sources.get(&input.charter_id) else {
            return Err(DuoRdContractErrorV1::InvalidCharterLifecycleState);
        };
        if !allocation.handoff_ready || allocation.lineage_id != input.lineage_id {
            return Err(DuoRdContractErrorV1::InvalidCharterLifecycleState);
        }
        if self.blueprint_editions.contains_key(&input.lineage_id) {
            return Err(DuoRdContractErrorV1::SemanticConflict);
        }

        let next_serial = self
            .next_blueprint_edition_serial
            .checked_add(1)
            .ok_or(DuoRdContractErrorV1::ArithmeticOverflow)?;
        let co_authors = allocation
            .slots
            .iter()
            .map(|s| s.initial_principal_id.clone())
            .collect();
        let edition = BlueprintEditionV1 {
            charter_id: input.charter_id,
            lineage_id: input.lineage_id.clone(),
            co_author_principals: co_authors,
            efficiency_discount_bps: input.requested_discount_bps,
            edition_serial: next_serial,
        };
        self.next_blueprint_edition_serial = next_serial;
        self.blueprint_editions
            .insert(input.lineage_id, edition.clone());
        self.blueprint_request_receipts
            .insert(input.request_id, (fp, edition.clone()));
        Ok(edition)
    }

    /// Commits an unpaid whole-slot RD share transfer (`consideration_oc > 0 -> unsupported_paid_transfer_v1`).
    pub fn commit_rd_slot_transfer_v1(
        &mut self,
        input: CommitRdSlotTransferInputV1,
    ) -> Result<RdAllocationSourceV1, DuoRdContractErrorV1> {
        if !self.mode.is_active() {
            return Err(DuoRdContractErrorV1::LegacyRuleModeDisabled);
        }
        preflight_rd_share_transfer_consideration_v1(input.consideration_oc)?;
        let fp = semantic_fingerprint(&input);
        if let Some((saved_fp, saved_alloc)) = self.slot_transfer_receipts.get(&input.request_id) {
            if saved_fp == &fp {
                return Ok(saved_alloc.clone());
            }
            return Err(DuoRdContractErrorV1::SemanticConflict);
        }
        let recipient = input.recipient_principal_id.trim();
        if input.request_id.trim().is_empty()
            || recipient.is_empty()
            || recipient != input.recipient_principal_id
        {
            return Err(DuoRdContractErrorV1::InvalidSlotTransferRequest);
        }
        let Some(alloc) = self.allocation_sources.get_mut(&input.charter_id) else {
            return Err(DuoRdContractErrorV1::InvalidSlotTransferRequest);
        };
        if !alloc.handoff_ready || alloc.rights_revision != input.expected_rights_revision {
            return Err(DuoRdContractErrorV1::InvalidSlotTransferRequest);
        }
        if alloc
            .slots
            .iter()
            .any(|s| s.current_holder_id == input.recipient_principal_id)
        {
            return Err(DuoRdContractErrorV1::InvalidSlotTransferRequest);
        }
        let Some(slot) = alloc
            .slots
            .iter_mut()
            .find(|s| s.slot_index == input.slot_index)
        else {
            return Err(DuoRdContractErrorV1::InvalidSlotTransferRequest);
        };
        if slot.current_holder_id != input.current_holder_id {
            return Err(DuoRdContractErrorV1::InvalidSlotTransferRequest);
        }
        let next_rev = alloc
            .rights_revision
            .checked_add(1)
            .ok_or(DuoRdContractErrorV1::ArithmeticOverflow)?;
        slot.current_holder_id = input.recipient_principal_id;
        alloc.rights_revision = next_rev;
        let snapshot = alloc.clone();
        self.slot_transfer_receipts
            .insert(input.request_id, (fp, snapshot.clone()));
        Ok(snapshot)
    }
}

fn all_completed_sources_verified(units: &[DuoRdWorkUnitStatusV1]) -> bool {
    let mut completed_count = 0usize;
    for unit in units {
        if let DuoRdWorkUnitStatusV1::Completed {
            source_verified, ..
        } = unit
        {
            if !*source_verified {
                return false;
            }
            completed_count += 1;
        }
    }
    completed_count > 0
}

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
