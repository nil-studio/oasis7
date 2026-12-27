//! Rule-gated Phase-4 Wave P4-1 frontier anomaly survey & pioneer window ledger (`#11108`):
//! - 6-face-adjacent frontier chunk admission (`|dx| + |dy| + |dz| == 1` with reachable logistics/comms)
//!   deriving `<= 1` deterministic `BeltSurveySiteV1` across 4 spatial anomaly archetypes.
//! - First `SensorPack` deep survey settlement issuing `PioneerWindowV1`.
//! - Single-use `PioneerWindowV1` consumption isolated from tenure/sovereignty, and at-most-once
//!   whole-window transfer re-verifying recipient eligibility while keeping `expires_at_tick` unchanged.

use std::collections::{BTreeMap, BTreeSet};

use oasis7_agent_api::phase4_duo_rd_and_frontier::{
    BeltSurveySiteV1, ChunkCoord3iV1, FrontierSurveyErrorV1, Phase4DuoRdFrontierRuleModeV1,
    PioneerAllowedStepV1, PioneerWindowV1, derive_belt_survey_site_v1,
};
use serde::{Deserialize, Serialize};

use crate::WorldState;

/// Canonical `WorldState::module_states` key storing [`FrontierSurveyLedgerV1`].
pub const M4_PHASE4_FRONTIER_SURVEY_STATE_KEY: &str = "m4.phase4_frontier_survey.v1";

/// Formats a JSON-object-key-safe canonical coordinate key `"x:y:z"`.
pub fn chunk_coord_storage_key_v1(coord: ChunkCoord3iV1) -> String {
    format!("{}:{}:{}", coord.x, coord.y, coord.z)
}

/// Reads the active [`Phase4DuoRdFrontierRuleModeV1`] for frontier anomaly sites & pioneer windows.
pub fn world_phase4_frontier_survey_rule_mode(state: &WorldState) -> Phase4DuoRdFrontierRuleModeV1 {
    state
        .module_states
        .get(M4_PHASE4_FRONTIER_SURVEY_STATE_KEY)
        .and_then(|raw| serde_json::from_slice::<FrontierSurveyLedgerV1>(raw).ok())
        .map(|ledger| ledger.mode)
        .unwrap_or_default()
}

/// Lifecycle state of a `PioneerWindowV1`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum PioneerWindowLifecycleV1 {
    Active,
    Consumed {
        consumed_at_tick: u64,
        consumed_by_owner_id: String,
        executed_step: PioneerAllowedStepV1,
    },
    ExpiredToPublicBaseline {
        expired_at_tick: u64,
    },
}

/// Stored pioneer window record pairing the frozen contract struct with lifecycle disposition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PioneerWindowRecordV1 {
    pub window: PioneerWindowV1,
    pub lifecycle: PioneerWindowLifecycleV1,
}

/// Input parameters for first `SensorPack` deep survey settlement on an admitted frontier chunk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettleDeepSurveyInputV1 {
    pub request_id: String,
    pub chunk_coord: ChunkCoord3iV1,
    pub explorer_owner_id: String,
    pub has_valid_sensor_pack: bool,
    pub allowed_step: PioneerAllowedStepV1,
    pub settled_at_tick: u64,
    pub window_duration_ticks: u64,
}

/// Input parameters for at-most-once `PioneerWindowV1` whole-window transfer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferPioneerWindowInputV1 {
    pub request_id: String,
    pub chunk_coord: ChunkCoord3iV1,
    pub current_holder_owner_id: String,
    pub recipient_owner_id: String,
    pub recipient_adjacent_logistics_and_step_eligible: bool,
    pub current_tick: u64,
}

/// Receipt emitted when a `PioneerWindowV1` single-step priority is consumed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PioneerWindowConsumeReceiptV1 {
    pub site_id: String,
    pub chunk_coord: ChunkCoord3iV1,
    pub consumed_by_owner_id: String,
    pub executed_step: PioneerAllowedStepV1,
    pub consumed_at_tick: u64,
    pub tenure_or_sovereignty_granted: bool,
    pub public_baseline_published: bool,
}

/// Deterministic JSON-round-trippable ledger for 6-adjacent frontier anomaly sites & `PioneerWindowV1`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrontierSurveyLedgerV1 {
    pub mode: Phase4DuoRdFrontierRuleModeV1,
    pub world_seed: u64,
    pub rules_version: u32,
    pub active_core_chunks: BTreeSet<ChunkCoord3iV1>,
    pub admitted_site_receipts: BTreeMap<String, BeltSurveySiteV1>,
    pub frontier_sites: BTreeMap<String, BeltSurveySiteV1>,
    pub pioneer_windows: BTreeMap<String, PioneerWindowRecordV1>,
    pub deep_survey_receipts: BTreeMap<String, (String, PioneerWindowV1)>,
    pub window_transfer_receipts: BTreeMap<String, (String, PioneerWindowV1)>,
    pub window_consume_receipts: BTreeMap<String, (String, PioneerWindowConsumeReceiptV1)>,
}

impl FrontierSurveyLedgerV1 {
    /// Creates an active frontier anomaly survey ledger anchored to `(world_seed, rules_version)`.
    pub fn new_active(world_seed: u64, rules_version: u32) -> Self {
        Self {
            mode: Phase4DuoRdFrontierRuleModeV1::ActiveV1,
            world_seed,
            rules_version,
            ..Self::default()
        }
    }

    /// Looks up the authoritative `BeltSurveySiteV1` for `coord`.
    pub fn frontier_site(&self, coord: ChunkCoord3iV1) -> Option<&BeltSurveySiteV1> {
        self.frontier_sites.get(&chunk_coord_storage_key_v1(coord))
    }

    /// Looks up the authoritative `PioneerWindowRecordV1` for `coord`.
    pub fn pioneer_window(&self, coord: ChunkCoord3iV1) -> Option<&PioneerWindowRecordV1> {
        self.pioneer_windows.get(&chunk_coord_storage_key_v1(coord))
    }

    /// Admits a 6-face-adjacent frontier chunk linked to `anchor_active_chunk` and derives `<= 1` `BeltSurveySiteV1`.
    pub fn admit_adjacent_frontier_chunk_v1(
        &mut self,
        frontier_chunk: ChunkCoord3iV1,
        anchor_active_chunk: ChunkCoord3iV1,
        has_logistics_and_comms_link_from_anchor: bool,
    ) -> Result<BeltSurveySiteV1, FrontierSurveyErrorV1> {
        if !self.mode.is_active() {
            return Err(FrontierSurveyErrorV1::LegacyRuleModeDisabled);
        }
        if self.active_core_chunks.contains(&frontier_chunk) {
            return Err(FrontierSurveyErrorV1::ChunkAlreadyActiveCore);
        }
        if !self.active_core_chunks.contains(&anchor_active_chunk)
            || !frontier_chunk.is_six_face_adjacent_to(anchor_active_chunk)
        {
            return Err(FrontierSurveyErrorV1::NonAdjacentLeapfrogRejected);
        }
        if !has_logistics_and_comms_link_from_anchor {
            return Err(FrontierSurveyErrorV1::LogisticsOrCommsLinkMissing);
        }
        let key = chunk_coord_storage_key_v1(frontier_chunk);
        if let Some(receipt) = self.admitted_site_receipts.get(&key) {
            return Ok(receipt.clone());
        }
        let derived =
            derive_belt_survey_site_v1(self.world_seed, frontier_chunk, self.rules_version);
        self.admitted_site_receipts
            .insert(key.clone(), derived.clone());
        self.frontier_sites.insert(key, derived.clone());
        Ok(derived)
    }

    /// Settles first `SensorPack` deep survey on an admitted frontier site and issues `PioneerWindowV1`.
    pub fn settle_deep_survey_and_issue_pioneer_window_v1(
        &mut self,
        input: SettleDeepSurveyInputV1,
    ) -> Result<PioneerWindowV1, FrontierSurveyErrorV1> {
        if !self.mode.is_active() {
            return Err(FrontierSurveyErrorV1::LegacyRuleModeDisabled);
        }
        let fp = semantic_fingerprint(&input);
        if let Some((saved_fp, saved_win)) = self.deep_survey_receipts.get(&input.request_id) {
            if saved_fp == &fp {
                return Ok(saved_win.clone());
            }
            return Err(FrontierSurveyErrorV1::SemanticConflict);
        }
        let explorer = input.explorer_owner_id.trim();
        if input.request_id.trim().is_empty()
            || explorer.is_empty()
            || explorer != input.explorer_owner_id
        {
            return Err(FrontierSurveyErrorV1::InvalidWindowDuration);
        }
        if !input.has_valid_sensor_pack {
            return Err(FrontierSurveyErrorV1::SensorPackRequired);
        }
        if input.window_duration_ticks == 0 {
            return Err(FrontierSurveyErrorV1::InvalidWindowDuration);
        }
        let expires_at_tick = input
            .settled_at_tick
            .checked_add(input.window_duration_ticks)
            .ok_or(FrontierSurveyErrorV1::ArithmeticOverflow)?;
        let key = chunk_coord_storage_key_v1(input.chunk_coord);
        let Some(site) = self.frontier_sites.get_mut(&key) else {
            return Err(FrontierSurveyErrorV1::ChunkNotAdmitted);
        };
        if site.deep_survey_settled {
            return Err(FrontierSurveyErrorV1::SiteAlreadySurveyed);
        }
        site.deep_survey_settled = true;
        let window = PioneerWindowV1 {
            site_id: site.site_id.clone(),
            chunk_coord: site.chunk_coord,
            anomaly_kind: site.hidden_anomaly_kind,
            holder_owner_id: input.explorer_owner_id,
            allowed_step: input.allowed_step,
            issued_at_tick: input.settled_at_tick,
            expires_at_tick,
            transfer_remaining: 1,
        };
        self.pioneer_windows.insert(
            key,
            PioneerWindowRecordV1 {
                window: window.clone(),
                lifecycle: PioneerWindowLifecycleV1::Active,
            },
        );
        self.deep_survey_receipts
            .insert(input.request_id, (fp, window.clone()));
        Ok(window)
    }

    /// Transfers an unexpired, unconsumed `PioneerWindowV1` at most once (`transfer_remaining: 1 -> 0`)
    /// after re-verifying recipient eligibility, keeping `expires_at_tick` strictly unchanged.
    pub fn transfer_pioneer_window_v1(
        &mut self,
        input: TransferPioneerWindowInputV1,
    ) -> Result<PioneerWindowV1, FrontierSurveyErrorV1> {
        if !self.mode.is_active() {
            return Err(FrontierSurveyErrorV1::LegacyRuleModeDisabled);
        }
        let fp = semantic_fingerprint(&input);
        if let Some((saved_fp, saved_win)) = self.window_transfer_receipts.get(&input.request_id) {
            if saved_fp == &fp {
                return Ok(saved_win.clone());
            }
            return Err(FrontierSurveyErrorV1::SemanticConflict);
        }
        let recipient = input.recipient_owner_id.trim();
        if input.request_id.trim().is_empty()
            || recipient.is_empty()
            || recipient != input.recipient_owner_id
        {
            return Err(FrontierSurveyErrorV1::RecipientIneligibleForFrontierStep);
        }
        let key = chunk_coord_storage_key_v1(input.chunk_coord);
        let Some(record) = self.pioneer_windows.get_mut(&key) else {
            return Err(FrontierSurveyErrorV1::PioneerWindowNotFound);
        };
        if !matches!(record.lifecycle, PioneerWindowLifecycleV1::Active) {
            return Err(FrontierSurveyErrorV1::PioneerWindowNotActive);
        }
        if input.current_tick >= record.window.expires_at_tick {
            return Err(FrontierSurveyErrorV1::PioneerWindowExpired);
        }
        if record.window.holder_owner_id != input.current_holder_owner_id {
            return Err(FrontierSurveyErrorV1::NotWindowHolder);
        }
        if record.window.holder_owner_id == input.recipient_owner_id {
            return Err(FrontierSurveyErrorV1::SelfTransferRejected);
        }
        if record.window.transfer_remaining == 0 {
            return Err(FrontierSurveyErrorV1::TransferLimitExhausted);
        }
        if !input.recipient_adjacent_logistics_and_step_eligible {
            return Err(FrontierSurveyErrorV1::RecipientIneligibleForFrontierStep);
        }

        record.window.holder_owner_id = input.recipient_owner_id;
        record.window.transfer_remaining = 0;
        let snapshot = record.window.clone();
        self.window_transfer_receipts
            .insert(input.request_id, (fp, snapshot.clone()));
        Ok(snapshot)
    }

    /// Consumes a `PioneerWindowV1` for its single `allowed_step` without granting tenure/sovereignty,
    /// immediately transitioning the site's geological summary into the public baseline.
    pub fn consume_pioneer_window_v1(
        &mut self,
        request_id: &str,
        chunk_coord: ChunkCoord3iV1,
        actor_owner_id: &str,
        requested_step: PioneerAllowedStepV1,
        current_tick: u64,
    ) -> Result<PioneerWindowConsumeReceiptV1, FrontierSurveyErrorV1> {
        if !self.mode.is_active() {
            return Err(FrontierSurveyErrorV1::LegacyRuleModeDisabled);
        }
        let fp = semantic_fingerprint(&(
            request_id,
            chunk_coord,
            actor_owner_id,
            requested_step,
            current_tick,
        ));
        if let Some((saved_fp, saved_rec)) = self.window_consume_receipts.get(request_id) {
            if saved_fp == &fp {
                return Ok(saved_rec.clone());
            }
            return Err(FrontierSurveyErrorV1::SemanticConflict);
        }
        if request_id.trim().is_empty() {
            return Err(FrontierSurveyErrorV1::PioneerWindowNotActive);
        }
        let key = chunk_coord_storage_key_v1(chunk_coord);
        let Some(record) = self.pioneer_windows.get_mut(&key) else {
            return Err(FrontierSurveyErrorV1::PioneerWindowNotFound);
        };
        if !matches!(record.lifecycle, PioneerWindowLifecycleV1::Active) {
            return Err(FrontierSurveyErrorV1::PioneerWindowNotActive);
        }
        if current_tick >= record.window.expires_at_tick {
            return Err(FrontierSurveyErrorV1::PioneerWindowExpired);
        }
        if record.window.holder_owner_id != actor_owner_id {
            return Err(FrontierSurveyErrorV1::NotWindowHolder);
        }
        if record.window.allowed_step != requested_step {
            return Err(FrontierSurveyErrorV1::AllowedStepMismatch);
        }

        record.lifecycle = PioneerWindowLifecycleV1::Consumed {
            consumed_at_tick: current_tick,
            consumed_by_owner_id: actor_owner_id.to_string(),
            executed_step: requested_step,
        };
        if let Some(site) = self.frontier_sites.get_mut(&key) {
            site.public_baseline_published = true;
        }
        let receipt = PioneerWindowConsumeReceiptV1 {
            site_id: record.window.site_id.clone(),
            chunk_coord,
            consumed_by_owner_id: actor_owner_id.to_string(),
            executed_step: requested_step,
            consumed_at_tick: current_tick,
            tenure_or_sovereignty_granted: false,
            public_baseline_published: true,
        };
        self.window_consume_receipts
            .insert(request_id.to_string(), (fp, receipt.clone()));
        Ok(receipt)
    }

    /// Transitions an expired `PioneerWindowV1` (`current_tick >= expires_at_tick`) to the public baseline.
    pub fn expire_pioneer_window_to_public_baseline_v1(
        &mut self,
        chunk_coord: ChunkCoord3iV1,
        current_tick: u64,
    ) -> Result<(), FrontierSurveyErrorV1> {
        if !self.mode.is_active() {
            return Err(FrontierSurveyErrorV1::LegacyRuleModeDisabled);
        }
        let key = chunk_coord_storage_key_v1(chunk_coord);
        let Some(record) = self.pioneer_windows.get_mut(&key) else {
            return Err(FrontierSurveyErrorV1::PioneerWindowNotFound);
        };
        if current_tick < record.window.expires_at_tick {
            return Err(FrontierSurveyErrorV1::PioneerWindowNotActive);
        }
        if matches!(record.lifecycle, PioneerWindowLifecycleV1::Active) {
            record.lifecycle = PioneerWindowLifecycleV1::ExpiredToPublicBaseline {
                expired_at_tick: current_tick,
            };
            if let Some(site) = self.frontier_sites.get_mut(&key) {
                site.public_baseline_published = true;
            }
        }
        Ok(())
    }
}

fn semantic_fingerprint<T: Serialize>(value: &T) -> String {
    let bytes = serde_json::to_vec(value).unwrap_or_default();
    let mut h = blake3::Hasher::new();
    h.update(b"oasis7.m4.phase4_frontier_survey.semantic_key.v1:");
    h.update(&bytes);
    h.finalize().to_hex().to_string()
}

#[cfg(test)]
mod tests;
