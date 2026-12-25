use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use oasis7_world_state::commitment_envelope::{
    AuthorizationRootCommitmentView, ControlContinuationCommitmentView, Digest32,
    GovernanceSidecarCommitmentView, WORLD_COMMITMENT_ENVELOPE_FILE, WorldCommitmentEnvelope,
    compute_authorization_root_hex, compute_business_state_root_digest32, digest32_from_hex,
};

use super::super::util::hash_json;
use super::super::{Journal, Snapshot, SnapshotRecord, SnapshotRetentionPolicy, WorldError};
use super::World;

impl World {
    // ---------------------------------------------------------------------
    // Snapshot management & WorldCommitmentEnvelope recovery bindings
    // ---------------------------------------------------------------------

    pub fn set_snapshot_retention(&mut self, policy: SnapshotRetentionPolicy) {
        self.snapshot_catalog.retention = policy;
        self.apply_snapshot_retention();
    }

    pub fn create_snapshot(&mut self) -> Result<Snapshot, WorldError> {
        let snapshot = self.snapshot();
        self.record_snapshot(&snapshot)?;
        Ok(snapshot)
    }

    pub fn record_snapshot(&mut self, snapshot: &Snapshot) -> Result<SnapshotRecord, WorldError> {
        let snapshot_hash = oasis7_world_state::codec::snapshot_json_hash(snapshot)?;
        let manifest_hash = hash_json(&snapshot.manifest)?;
        let record = SnapshotRecord {
            snapshot_hash,
            journal_len: snapshot.journal_len,
            created_at: snapshot.state.time,
            manifest_hash,
        };
        self.snapshot_catalog.records.push(record.clone());
        self.apply_snapshot_retention();
        Ok(record)
    }

    pub fn save_snapshot_to_dir(
        &mut self,
        dir: impl AsRef<Path>,
    ) -> Result<SnapshotRecord, WorldError> {
        let snapshot = self.snapshot();
        let record = self.record_snapshot(&snapshot)?;

        let dir = dir.as_ref().join("snapshots");
        fs::create_dir_all(&dir)?;
        let path = dir.join(format!("{}.json", record.snapshot_hash));
        oasis7_world_state::codec::snapshot_write_json(&snapshot, &path)?;

        self.prune_snapshot_files(&dir)?;
        Ok(record)
    }

    pub fn prune_snapshot_files(&self, dir: impl AsRef<Path>) -> Result<(), WorldError> {
        let dir = dir.as_ref();
        if !dir.exists() {
            return Ok(());
        }

        let keep: BTreeSet<String> = self
            .snapshot_catalog
            .records
            .iter()
            .map(|record| format!("{}.json", record.snapshot_hash))
            .collect();

        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let file_name = match entry.file_name().into_string() {
                Ok(name) => name,
                Err(_) => continue,
            };
            if file_name.ends_with(".json") && !keep.contains(&file_name) {
                let _ = fs::remove_file(entry.path());
            }
        }
        Ok(())
    }

    /// Build the legacy `v1` compatibility `WorldCommitmentEnvelope` (`business_state_root` +
    /// `authorization_root`) directly from borrowed `World` state without cloning a `Snapshot`.
    pub fn commitment_envelope_v1(&self) -> Result<WorldCommitmentEnvelope, WorldError> {
        let business_state_root =
            compute_business_state_root_digest32(&self.state, &self.manifest, &self.policies)?;
        let authorization_root = self.verified_authorization_root_digest32()?;
        Ok(WorldCommitmentEnvelope::new_v1(
            business_state_root,
            authorization_root,
        ))
    }

    /// Build the full `v2` `WorldCommitmentEnvelope` (`business_state_root`, `authorization_root`,
    /// `governance_sidecar_root`, `control_continuation_root`) from borrowed `World` state without
    /// cloning a full `Snapshot`.
    pub fn commitment_envelope_v2(&self) -> Result<WorldCommitmentEnvelope, WorldError> {
        let business_state_root =
            compute_business_state_root_digest32(&self.state, &self.manifest, &self.policies)?;
        let authorization_root = self.verified_authorization_root_digest32()?;
        let governance_sidecar_root = self.governance_sidecar_commitment_digest32()?;
        let control_continuation_root = self.control_continuation_commitment_digest32()?;
        Ok(WorldCommitmentEnvelope::new_v2(
            business_state_root,
            authorization_root,
            governance_sidecar_root,
            control_continuation_root,
        ))
    }

    /// Verify a `WorldCommitmentEnvelope` (`v1` or `v2`) against the live `World` state.
    pub fn verify_commitment_envelope(
        &self,
        envelope: &WorldCommitmentEnvelope,
    ) -> Result<(), WorldError> {
        envelope.validate_structure()?;
        let expected_v2 = self.commitment_envelope_v2()?;
        if envelope.business_state_root != expected_v2.business_state_root {
            return Err(WorldError::DistributedValidationFailed {
                reason: "WorldCommitmentEnvelope business_state_root mismatch against live World"
                    .to_string(),
            });
        }
        if envelope.authorization_root != expected_v2.authorization_root {
            return Err(WorldError::DistributedValidationFailed {
                reason: "WorldCommitmentEnvelope authorization_root mismatch against live World"
                    .to_string(),
            });
        }
        if envelope.schema_version == oasis7_world_state::WORLD_COMMITMENT_ENVELOPE_SCHEMA_V2 {
            if envelope.governance_sidecar_root != expected_v2.governance_sidecar_root {
                return Err(WorldError::DistributedValidationFailed {
                    reason:
                        "WorldCommitmentEnvelope governance_sidecar_root mismatch against live World"
                            .to_string(),
                });
            }
            if envelope.control_continuation_root != expected_v2.control_continuation_root {
                return Err(WorldError::DistributedValidationFailed {
                    reason:
                        "WorldCommitmentEnvelope control_continuation_root mismatch against live World"
                            .to_string(),
                });
            }
        }
        Ok(())
    }

    /// Restore a `World` from `snapshot` at checkpoint `C` (or `T`) and `journal`, validating the
    /// optional versioned `WorldCommitmentEnvelope` against `snapshot` before any `C -> T` suffix
    /// replay.
    ///
    /// - When `envelope` is `Some(env)`, `env.verify_against_snapshot(&snapshot)` must succeed
    ///   (rejecting unknown `schema_version`, missing `v2` sidecar roots, or tampered business,
    ///   authorization, governance, or J1/J2 control continuation state).
    /// - When `envelope` is `None`, legacy `v1` snapshot recovery compatibility is preserved.
    pub fn from_snapshot_with_commitment_envelope(
        snapshot: Snapshot,
        journal: Journal,
        envelope: Option<&WorldCommitmentEnvelope>,
    ) -> Result<Self, WorldError> {
        if let Some(envelope) = envelope {
            envelope.verify_against_snapshot(&snapshot)?;
        }
        Self::from_snapshot(snapshot, journal)
    }

    /// Persist `WorldCommitmentEnvelope v2` into `dir/world-commitment-envelope.json`.
    pub fn save_commitment_envelope_v2_to_dir(
        &self,
        dir: impl AsRef<Path>,
    ) -> Result<WorldCommitmentEnvelope, WorldError> {
        let dir = dir.as_ref();
        fs::create_dir_all(dir)?;
        let envelope = self.commitment_envelope_v2()?;
        envelope.save_json(dir.join(WORLD_COMMITMENT_ENVELOPE_FILE))?;
        Ok(envelope)
    }

    /// Save the world directory along with its `WorldCommitmentEnvelope v2` recovery file.
    pub fn save_to_dir_with_commitment_envelope_v2(
        &self,
        dir: impl AsRef<Path>,
    ) -> Result<WorldCommitmentEnvelope, WorldError> {
        let dir = dir.as_ref();
        self.save_to_dir(dir)?;
        self.save_commitment_envelope_v2_to_dir(dir)
    }

    /// Load a `World` from `dir`, validating `world-commitment-envelope.json` against the
    /// checkpoint `Snapshot` before replaying any journal suffix when the envelope file is present.
    ///
    /// Directories without `world-commitment-envelope.json` follow the legacy `v1` recovery path
    /// and return `(world, None)`.
    pub fn load_from_dir_with_commitment_envelope(
        dir: impl AsRef<Path>,
    ) -> Result<(Self, Option<WorldCommitmentEnvelope>), WorldError> {
        let dir = dir.as_ref();
        let envelope_path = dir.join(WORLD_COMMITMENT_ENVELOPE_FILE);
        let envelope = if envelope_path.exists() {
            let loaded = WorldCommitmentEnvelope::load_json(&envelope_path)?;
            let checkpoint_snapshot = Snapshot::load_json(dir.join("snapshot.json"))?;
            loaded.verify_against_snapshot(&checkpoint_snapshot)?;
            Some(loaded)
        } else {
            None
        };
        let world = Self::load_from_dir(dir)?;
        Ok((world, envelope))
    }

    fn verified_authorization_root_digest32(&self) -> Result<Digest32, WorldError> {
        let computed_hex = compute_authorization_root_hex(&AuthorizationRootCommitmentView {
            grants: &self.capability_grants_v2,
            revocation: &self.capability_revocation_state,
            invocation_contexts: &self.capability_invocation_contexts,
            budget_accounts: &self.capability_budget_accounts,
            nonce_records: &self.capability_nonce_records,
            receipts: &self.capability_authorization_receipts,
            effect_receipt_links: &self.capability_effect_receipt_links,
        })?;
        if !self.capability_authorization_root.is_empty()
            && self.capability_authorization_root != computed_hex
        {
            return Err(WorldError::CapabilityAuthorizationDenied {
                reason: "capability authorization root does not match durable state".to_string(),
            });
        }
        digest32_from_hex(&computed_hex)
    }

    pub(crate) fn governance_sidecar_commitment_digest32(&self) -> Result<Digest32, WorldError> {
        GovernanceSidecarCommitmentView {
            proposals: &self.proposals,
            next_proposal_id: self.next_proposal_id,
            proposal_id_era: self.next_proposal_id_era,
            governance_execution_policy: &self.governance_execution_policy,
            governance_finality_epoch_snapshots: &self.governance_finality_epoch_snapshots,
            governance_emergency_brake_until_tick: self.governance_emergency_brake_until_tick,
            governance_identity_penalties: &self.governance_identity_penalties,
            next_governance_identity_penalty_id: self.next_governance_identity_penalty_id,
            rollback_authority_registry: &self.rollback_authority_registry,
            consumed_rollback_nonces: &self.consumed_rollback_nonces,
            rollback_nonce_outcomes: &self.rollback_nonce_outcomes,
        }
        .digest32()
    }

    fn control_continuation_commitment_digest32(&self) -> Result<Digest32, WorldError> {
        let pending_actions: Vec<_> = self.pending_actions.iter().cloned().collect();
        let pending_effects: Vec<_> = self.pending_effects.iter().cloned().collect();
        let last_event_id = self
            .journal
            .events
            .last()
            .map(|event| event.id)
            .unwrap_or_else(|| self.next_event_id.saturating_sub(1));
        ControlContinuationCommitmentView {
            journal_len: self.journal.len(),
            last_event_id,
            event_id_era: self.next_event_id_era,
            next_action_id: self.next_action_id,
            action_id_era: self.next_action_id_era,
            next_intent_id: self.next_intent_id,
            intent_id_era: self.next_intent_id_era,
            pending_actions: &pending_actions,
            pending_effects: &pending_effects,
            inflight_effects: &self.inflight_effects,
            module_tick_schedule: &self.module_tick_schedule,
            scheduler_cursor: self.scheduler_cursor.as_deref(),
        }
        .digest32()
    }

    fn apply_snapshot_retention(&mut self) {
        let max = self.snapshot_catalog.retention.max_snapshots;
        if max == 0 {
            self.snapshot_catalog.records.clear();
            return;
        }
        if self.snapshot_catalog.records.len() > max {
            let excess = self.snapshot_catalog.records.len() - max;
            self.snapshot_catalog.records.drain(0..excess);
        }
    }
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "snapshot_tests.rs"]
mod tests;
