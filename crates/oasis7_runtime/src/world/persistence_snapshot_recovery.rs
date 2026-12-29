use super::*;

impl World {
    pub fn from_snapshot(snapshot: Snapshot, journal: Journal) -> Result<Self, WorldError> {
        Self::from_snapshot_mode(snapshot, journal, false)
    }

    pub fn from_snapshot_with_release_security_policy(
        snapshot: Snapshot,
        journal: Journal,
        policy: crate::world::ReleaseSecurityPolicy,
    ) -> Result<Self, WorldError> {
        Self::from_snapshot_with_participant_context(
            snapshot,
            journal,
            false,
            None,
            Some(policy),
            None,
        )
    }
    pub fn from_snapshot_with_devlocal_participant_authority(
        snapshot: Snapshot,
        journal: Journal,
        authority: crate::world::DevLocalParticipantAuthority,
    ) -> Result<Self, WorldError> {
        Self::from_snapshot_with_participant_context(
            snapshot,
            journal,
            false,
            None,
            Some(authority.release_security_policy().clone()),
            Some(authority),
        )
    }

    pub(super) fn from_snapshot_mode(
        snapshot: Snapshot,
        journal: Journal,
        observer: bool,
    ) -> Result<Self, WorldError> {
        Self::from_snapshot_mode_with_history(snapshot, journal, observer, None)
    }

    /// Restore only an exact qualified formal checkpoint. Its authenticated
    /// cold reader is attached before Tick validation; no queues/journal are
    /// trimmed and no extra journal suffix is replayed.
    pub fn from_verified_formal_snapshot(
        snapshot: Snapshot,
        journal: Journal,
        parent: crate::VerifiedFormalRetainedHistoryParentV1,
        reader:Arc<dyn oasis7_formal_protocol::controlled_authority::formal::business_index::BusinessIndexNodeReader + Send + Sync>,
    ) -> Result<Self, WorldError> {
        Self::from_snapshot_mode_with_history(snapshot, journal, true, Some((parent, reader)))
    }

    pub(super) fn from_snapshot_mode_with_history(
        snapshot: Snapshot,
        journal: Journal,
        observer: bool,
        history:Option<(crate::VerifiedFormalRetainedHistoryParentV1,Arc<dyn oasis7_formal_protocol::controlled_authority::formal::business_index::BusinessIndexNodeReader + Send + Sync>)>,
    ) -> Result<Self, WorldError> {
        Self::from_snapshot_with_participant_context(
            snapshot, journal, observer, history, None, None,
        )
    }
    pub(super) fn from_snapshot_with_participant_context(
        snapshot: Snapshot,
        journal: Journal,
        observer: bool,
        history:Option<(crate::VerifiedFormalRetainedHistoryParentV1,Arc<dyn oasis7_formal_protocol::controlled_authority::formal::business_index::BusinessIndexNodeReader + Send + Sync>)>,
        release: Option<crate::world::ReleaseSecurityPolicy>,
        authority: Option<crate::world::DevLocalParticipantAuthority>,
    ) -> Result<Self, WorldError> {
        if observer && authority.is_some() {
            return Err(WorldError::DistributedValidationFailed {
                reason: "formal observer rejects DevLocal participant authority".into(),
            });
        }
        if snapshot.tick_consensus_archived_record_count > 0
            && snapshot.tick_consensus_records.is_empty()
        {
            return Err(WorldError::DistributedValidationFailed {
                reason: "Tick prefix must retain a nonempty hot tail".into(),
            });
        }
        if history.is_none() && snapshot.tick_consensus_archived_record_count > 0 {
            return Err(WorldError::DistributedValidationFailed { reason: "qualified Tick prefix requires typed history reader (legacy sidecar must hydrate first)".into() });
        }
        if (snapshot.tick_consensus_total_record_count != 0
            || snapshot.tick_consensus_archived_record_count != 0)
            && snapshot
                .tick_consensus_archived_record_count
                .checked_add(snapshot.tick_consensus_records.len() as u64)
                != Some(snapshot.tick_consensus_total_record_count)
        {
            return Err(WorldError::DistributedValidationFailed {
                reason: "Tick Snapshot count mismatch".into(),
            });
        }
        if let Some((parent, _)) = &history {
            let bytes = oasis7_world_state::codec::snapshot_cbor(&snapshot).map_err(|e| {
                WorldError::DistributedValidationFailed {
                    reason: e.to_string(),
                }
            })?;
            if blake3::hash(&bytes).to_hex().as_str() != parent.after_snapshot_root()
                || snapshot.state.retained_history_root.as_ref() != Some(parent.root())
                || parent
                    .logical_tick()
                    .is_some_and(|tick| snapshot.state.time != tick)
            {
                return Err(WorldError::DistributedValidationFailed {
                    reason: "formal snapshot differs from verified retained-history parent".into(),
                });
            }
        }
        if observer && snapshot.journal_len != journal.len() {
            return Err(WorldError::DistributedValidationFailed {
                reason: "RecoveryRequired: observer needs a complete checkpoint".to_string(),
            });
        }
        let _prefix = validate_recovery_journal_prefix(&snapshot, &journal)?;
        snapshot.rollback_authority_registry.validate()?;
        if let Some(root) = snapshot.state.retained_history_root.as_ref() {
            root.validate()
                .map_err(|reason| WorldError::DistributedValidationFailed {
                    reason: format!("invalid retained-history snapshot descriptor: {reason}"),
                })?;
        }

        let mut world = Self::new_with_state_for_restore(snapshot.state);
        if let Some(release) = release {
            world.release_security_policy = release;
        }
        if let Some(authority) = authority {
            world = world.with_devlocal_participant_authority(authority)?;
        }
        world.rollback_authority_registry = snapshot.rollback_authority_registry;
        world.consumed_rollback_nonces = snapshot.consumed_rollback_nonces;
        world.rollback_nonce_outcomes = snapshot.rollback_nonce_outcomes;
        world.journal = journal;
        world.manifest = snapshot.manifest;
        world.active_rule_binding = None;
        world.cognition = snapshot.cognition;
        // Every reconstruction path, including direct checkpoint/replay
        // installation, must validate the typed economy before exposing the
        // candidate world. Directory recovery performs the same check after
        // cognition projection repair; this call closes the public restore
        // path that bypasses that post-load hook.
        world.cognition_economy()?;
        world.module_registry = snapshot.module_registry;
        world.module_artifacts = snapshot.module_artifacts;
        let module_artifact_bytes = snapshot.module_artifact_bytes;
        for (wasm_hash, bytes) in &module_artifact_bytes {
            let actual_hash = crate::util::sha256_hex(bytes);
            if actual_hash != *wasm_hash {
                return Err(WorldError::ModuleChangeInvalid {
                    reason: format!(
                        "snapshot module artifact hash mismatch expected {wasm_hash} found {actual_hash}"
                    ),
                });
            }
        }
        if !module_artifact_bytes.is_empty() {
            for record in world.module_registry.records.values() {
                if !module_artifact_bytes.contains_key(&record.manifest.wasm_hash) {
                    return Err(WorldError::ModuleStoreArtifactMissing {
                        wasm_hash: record.manifest.wasm_hash.clone(),
                    });
                }
            }
        }
        world.module_artifact_bytes = module_artifact_bytes
            .into_iter()
            .map(|(wasm_hash, bytes)| (wasm_hash, bytes.into()))
            .collect();
        world.module_cache = ModuleCache::default();
        world.module_limits_max = snapshot.module_limits_max;
        world.snapshot_catalog = snapshot.snapshot_catalog;
        world.chain_resource_manifest = snapshot.chain_resource_manifest;
        world.latest_chain_resource_delta = snapshot.latest_chain_resource_delta;
        if snapshot.journal_len > 0 && snapshot.last_event_id == u64::MAX {
            // A checkpoint whose retained prefix ends at the rolling maximum
            // resumes in the next event-id era.  Keep the legacy synthetic
            // empty-journal fixture behavior (first allocation is MAX), but
            // make a real rollover tail replayable and deterministic.
            world.next_event_id = 1;
            world.next_event_id_era = snapshot.event_id_era;
        } else {
            world.next_event_id = snapshot.last_event_id.saturating_add(1).max(1);
            world.next_event_id_era = snapshot.event_id_era;
        }
        world.next_action_id = snapshot.next_action_id.max(1);
        world.next_action_id_era = snapshot.action_id_era;
        world.next_intent_id = snapshot.next_intent_id.max(1);
        world.next_intent_id_era = snapshot.intent_id_era;
        world.next_proposal_id = snapshot.next_proposal_id.max(1);
        world.next_proposal_id_era = snapshot.proposal_id_era;
        world.pending_actions = VecDeque::from(snapshot.pending_actions);
        world.pending_effects = VecDeque::from(snapshot.pending_effects);
        world.inflight_effects = snapshot.inflight_effects;
        world.module_tick_schedule = snapshot.module_tick_schedule;
        world.module_tick_routing_metrics = ModuleTickRoutingMetrics::from_deterministic_snapshot(
            snapshot.module_tick_routing_metrics,
        );
        world.capabilities = snapshot.capabilities;
        world.capability_grants_v2 = snapshot.capability_grants_v2;
        world.capability_revocation_state = snapshot.capability_revocation_state;
        // Result receipts are excluded from the authorization root; validate
        // their immutable signed identities before accepting a checkpoint.
        for (key, result) in &world.capability_revocation_state.world_service_results {
            crate::world::world_service::validate_receipt(
                &world,
                &world.capability_revocation_state,
                key,
                result,
                crate::world::capability_authorization::deny,
            )?;
        }
        world.capability_nonce_records = snapshot.capability_nonce_records;
        world.capability_authorization_receipts = snapshot.capability_authorization_receipts;
        world.capability_invocation_contexts = snapshot.capability_invocation_contexts;
        world.capability_authorization_root = snapshot.capability_authorization_root;
        world.capability_budget_accounts = snapshot.capability_budget_accounts;
        world.capability_effect_receipt_links = snapshot.capability_effect_receipt_links;
        Self::validate_snapshot_durable_effect_outbox(&snapshot.durable_effect_outbox)?;
        world.durable_effect_outbox = snapshot.durable_effect_outbox;
        Self::validate_snapshot_institution_sidecars(
            &snapshot.escrow_holds,
            snapshot.sc32_pilot_activation.as_ref(),
            &snapshot.institution_execution_receipts,
        )?;
        world.escrow_holds = snapshot.escrow_holds;
        world.sc32_pilot_activation = snapshot.sc32_pilot_activation;
        world.institution_execution_receipts = snapshot.institution_execution_receipts;
        if world.capability_authorization_root.is_empty() {
            let has_v2_authorization_state = !world.capability_grants_v2.is_empty()
                || world.capability_revocation_state != CapabilityRevocationState::default()
                || !world.capability_nonce_records.is_empty()
                || !world.capability_authorization_receipts.is_empty()
                || !world.capability_invocation_contexts.is_empty()
                || !world.capability_budget_accounts.is_empty()
                || !world.capability_effect_receipt_links.is_empty();
            if has_v2_authorization_state {
                return Err(crate::world::capability_authorization::deny(
                    "capability authorization root is required when v2 state is populated",
                ));
            }
            world.refresh_capability_authorization_root()?;
        } else {
            world.verify_capability_authorization_root()?;
        }
        world.validate_safe_alternative_history()?;
        world.policies = snapshot.policies;
        world.proposals = snapshot.proposals;
        world.scheduler_cursor = snapshot.scheduler_cursor;
        world.runtime_memory_limits = snapshot.runtime_memory_limits;
        world.runtime_backpressure_stats = snapshot.runtime_backpressure_stats;
        world.formal_archived_tick_consensus_count = snapshot.tick_consensus_archived_record_count;
        world.tick_consensus_records = snapshot.tick_consensus_records;
        world.tick_consensus_authority_source =
            snapshot.tick_consensus_authority_source.trim().to_string();
        if world.tick_consensus_authority_source.is_empty() {
            world.tick_consensus_authority_source =
                crate::world::BUILTIN_MODULE_SIGNER_NODE_ID.to_string();
        }
        world.tick_consensus_rejection_audit_events =
            snapshot.tick_consensus_rejection_audit_events;
        world.governance_execution_policy = snapshot.governance_execution_policy;
        world.governance_finality_epoch_snapshots = snapshot.governance_finality_epoch_snapshots;
        Self::validate_governance_execution_policy(&world.governance_execution_policy)?;
        world.governance_emergency_brake_until_tick =
            snapshot.governance_emergency_brake_until_tick;
        world.governance_identity_penalties = snapshot.governance_identity_penalties;
        world.next_governance_identity_penalty_id =
            snapshot.next_governance_identity_penalty_id.max(1);
        for (issuer_id, record) in &world.capability_revocation_state.authority_records {
            let proof = world
                .capability_revocation_state
                .authority_finality_proofs
                .get(issuer_id)
                .ok_or_else(|| {
                    crate::world::capability_authorization::deny(
                        "authority record is missing its replayable finality proof",
                    )
                })?;
            if proof.binding.issuer_id != *issuer_id {
                return Err(crate::world::capability_authorization::deny(
                    "authority finality proof issuer binding is invalid",
                ));
            }
            world.verify_capability_authority_finality_proof(record, proof)?;
        }
        // Hydrate the complete checkpoint before checking the exact qualified
        // parent. Task-chain validation may need cold predecessors immediately.
        if let Some((parent, reader)) = history {
            world
                .attach_verified_formal_history(parent, reader)
                .map_err(|reason| WorldError::DistributedValidationFailed { reason })?;
        }
        // Validate controllers only after the exact qualified parent has
        // been attached. Raw checkpoints still have no publication authority.
        crate::service_admission::participant::validate_registry(&world)
            .map_err(|reason| crate::world::capability_authorization::deny(&reason))?;
        world.validate_participant_policy_history()?;
        crate::service_admission::game_task::validate_history(&world)
            .map_err(|reason| crate::world::capability_authorization::deny(&reason))?;
        if observer {
            let limits = &world.runtime_memory_limits;
            if world.pending_actions.len() > limits.max_pending_actions.max(1)
                || world.pending_effects.len() > limits.max_pending_effects.max(1)
                || world.inflight_effects.len() > limits.max_inflight_effects.max(1)
                || world.journal.len() > limits.max_journal_events.max(1)
            {
                return Err(WorldError::DistributedValidationFailed {
                    reason: "ResourceLimited: observer cannot trim checkpoint queues".to_string(),
                });
            }
        } else {
            world.enforce_pending_action_limit();
            world.enforce_pending_effect_limit();
            world.enforce_inflight_effect_limit();
            let has_journal_tail = snapshot.journal_len < world.journal.len();
            world.replay_from(snapshot.journal_len)?;
            if has_journal_tail {
                // Individually valid tail receipts may still consume a missing
                // or already-consumed task predecessor. Validate the replayed
                // chain before publishing the recovered world or trimming its
                // journal. With no tail, the pre-replay history is unchanged.
                world.validate_participant_policy_history()?;
                crate::service_admission::participant::validate_registry(&world)
                    .map_err(|reason| crate::world::capability_authorization::deny(&reason))?;
                crate::service_admission::game_task::validate_history(&world)
                    .map_err(|reason| crate::world::capability_authorization::deny(&reason))?;
            }
            world.enforce_journal_event_limit();
        }
        if !world.state.governance_finality_key_rotations.is_empty()
            || !world
                .state
                .governance_bootstrap_finality_key_rotations
                .is_empty()
        {
            world.resolve_governance_effective_finality_signer_registry()?;
        }
        world.verify_tick_consensus_chain()?;
        Ok(world)
    }

    pub(in crate::world) fn save_distfs_sidecar(
        &self,
        dir: &Path,
        snapshot: &Snapshot,
        tick_consensus_archive_bytes: Option<&[u8]>,
        recovery_metadata: Option<&[u8]>,
    ) -> Result<(), WorldError> {
        let inherited_recovery_metadata = if recovery_metadata.is_none() {
            Self::load_authoritative_recovery_metadata(dir)?
        } else {
            None
        };
        let recovery_metadata = recovery_metadata.or(inherited_recovery_metadata.as_deref());
        let store_root = dir.join(DISTFS_STATE_DIR);
        fs::create_dir_all(store_root.as_path())?;
        let store = LocalCasStore::new(store_root.as_path());
        let config = SegmentConfig::default();
        let world_id = distfs_world_id(dir);
        let epoch = snapshot.state.time;
        let manifest = segment_snapshot(snapshot, world_id.as_str(), epoch, &store, config)?;
        let journal_segments = segment_journal(&self.journal, &store, config)?;

        let restored_snapshot: Snapshot = assemble_snapshot(&manifest, &store)?;
        if restored_snapshot != *snapshot {
            return Err(WorldError::DistributedValidationFailed {
                reason: "distfs snapshot assemble verification mismatch".to_string(),
            });
        }

        let restored_events: Vec<WorldEvent> = assemble_journal(&journal_segments, &store)?;
        if restored_events != self.journal.events {
            return Err(WorldError::DistributedValidationFailed {
                reason: "distfs journal assemble verification mismatch".to_string(),
            });
        }

        persist_sidecar_generation_index(
            store_root.as_path(),
            &manifest,
            journal_segments.as_slice(),
            tick_consensus_archive_bytes,
            recovery_metadata,
        )?;
        let snapshot_manifest_path = dir.join(DISTFS_SNAPSHOT_MANIFEST_FILE);
        let journal_segments_path = dir.join(DISTFS_JOURNAL_SEGMENTS_FILE);
        write_json_to_path(&manifest, snapshot_manifest_path.as_path())?;
        write_json_to_path(&journal_segments, journal_segments_path.as_path())?;
        Ok(())
    }
}

pub(in crate::world) fn validate_journal_event_sequence(
    journal: &Journal,
) -> Result<(), WorldError> {
    for pair in journal.events.windows(2) {
        let previous = pair[0].id;
        let expected = if previous == u64::MAX {
            1
        } else {
            previous.saturating_add(1)
        };
        if pair[1].id != expected {
            return Err(WorldError::JournalMismatch);
        }
    }
    Ok(())
}
