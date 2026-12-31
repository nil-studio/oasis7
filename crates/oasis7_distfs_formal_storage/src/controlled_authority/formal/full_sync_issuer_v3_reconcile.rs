use super::*;

impl DurableFullSyncIssuerV3 {
    pub(super) fn synchronize_v3(
        &mut self,
        witness: &mut dyn FullSyncIssuerWitnessV3,
    ) -> Result<VerifiedFullSyncIssuerStateV3, FormalError> {
        self.synchronize_v3_at(witness, self.minimum_anchor.clone(), random_nonce()?)
            .map(|(state, _)| state)
    }

    pub(super) fn synchronize_v3_at(
        &mut self,
        witness: &mut dyn FullSyncIssuerWitnessV3,
        minimum: FullSyncIssuerAnchorV3,
        nonce: [u8; 32],
    ) -> Result<
        (
            VerifiedFullSyncIssuerStateV3,
            SignedFullSyncIssuerObservationV3,
        ),
        FormalError,
    > {
        self.ensure_healthy()?;
        let local = read_local_ledger(&self.directory)?;
        let pending = read_pending_any(&self.directory)?;
        let observation = self.observe_v3(witness, minimum, nonce)?;
        let history = witness.history_v3(&observation)?;
        enforce_remote_bounds(&history)?;
        let remote = VerifiedFullSyncIssuerStateV3::from_witness_observation(
            self.v2_policy.clone(),
            self.policy.clone(),
            history,
            &observation,
        )?;
        verify_minimum_prefix(&remote, &self.minimum_anchor)?;
        let requested_minimum = &observation.body.query.body.minimum_anchor;
        if requested_minimum != &self.minimum_anchor {
            verify_minimum_prefix(&remote, requested_minimum)?;
        }
        verify_local_prefix(local.as_ref(), &remote)?;
        self.reconcile_pending_v3(pending.as_ref(), &remote)?;
        let repair = local
            .as_ref()
            .is_none_or(|ledger| !ledger_equals_state(ledger, &remote));
        if repair {
            self.persist_history(remote.v2_prefix(), remote.entries())?;
        }
        if pending_needs_clear(pending.as_ref(), &remote)? {
            clear_pending_v3(&self.directory)?;
        }
        Ok((remote, observation))
    }

    pub(super) fn reconcile_pending_v3(
        &self,
        pending: Option<&ReadPendingFile>,
        state: &VerifiedFullSyncIssuerStateV3,
    ) -> Result<(), FormalError> {
        let Some(pending) = pending else {
            return Ok(());
        };
        let pending = match pending {
            ReadPendingFile::V3(pending) => pending.as_ref(),
            ReadPendingFile::V2(pending) => {
                return self.validate_legacy_pending_after_migration(state, pending);
            }
        };
        validate_pending_schema(pending)?;
        match pending {
            PendingIntentV3::Migration {
                record,
                migration,
                original_v2_query,
                original_v2_observation,
                ..
            } => {
                migration::verify_migration_pending(
                    &self.v2_policy,
                    &self.policy,
                    original_v2_query,
                    original_v2_observation,
                    migration,
                    record,
                )?;
                let committed_entry = state.entries().iter().find(|entry| {
                    entry.record.event
                        == FullSyncIssuerEventV3::Migration(Box::new(migration.as_ref().clone()))
                        && entry.record == *record.as_ref()
                });
                let committed = committed_entry.is_some();
                if let Some(entry) = committed_entry
                    && entry.receipt.body.observation
                        != FullSyncIssuerReceiptObservationV3::Migration(
                            original_v2_observation.as_ref().clone(),
                        )
                {
                    return Err(FormalError::Conflict(
                        "committed migration receipt differs from the original pending observation"
                            .into(),
                    ));
                }
                if !committed {
                    return Err(FormalError::Conflict(
                        "V3 open cannot resolve an uncommitted migration; use migration resume"
                            .into(),
                    ));
                }
            }
            PendingIntentV3::Management {
                command,
                record,
                observation,
                ..
            } => {
                self.validate_event_pending(state, pending, observation)?;
                if let Some(entry) = find_event_by_request_id(state, &command.body.request_id)?
                    && (entry.record.event
                        != FullSyncIssuerEventV3::Management(Box::new(command.as_ref().clone()))
                        || entry.record != *record.as_ref())
                {
                    return Err(FormalError::Conflict(
                        "V3 pending request identity conflicts with witness history".into(),
                    ));
                }
            }
            PendingIntentV3::Lease {
                request,
                record,
                observation,
                ..
            } => {
                self.validate_event_pending(state, pending, observation)?;
                if !matches!(
                    &record.event,
                    FullSyncIssuerEventV3::Lease { request: candidate, .. }
                        if candidate.as_ref() == request.as_ref()
                ) {
                    return Err(invalid("pending lease candidate has wrong event/request"));
                }
                if let Some(entry) = find_event_by_request_id(state, &request.body.request_id)?
                    && entry.record != *record.as_ref()
                {
                    return Err(FormalError::Conflict(
                        "V3 pending lease identity conflicts with witness history".into(),
                    ));
                }
            }
        }
        Ok(())
    }

    pub(super) fn validate_legacy_pending_after_migration(
        &self,
        state: &VerifiedFullSyncIssuerStateV3,
        pending: &super::PendingIntent,
    ) -> Result<(), FormalError> {
        if pending.schema_version != 2
            || pending.command != pending.record.command
            || pending.record.previous_anchor != pending.command.body.expected_head
        {
            return Err(invalid(
                "legacy V2 pending schema/command/predecessor mismatch",
            ));
        }
        let same_id: Vec<_> = state
            .v2_prefix()
            .iter()
            .filter(|entry| entry.record.command.body.request_id == pending.command.body.request_id)
            .collect();
        match same_id.as_slice() {
            [entry] => {
                if entry.record.command != pending.command || entry.record != pending.record {
                    return Err(FormalError::Conflict(
                        "V2 witness history conflicts with legacy pending identity".into(),
                    ));
                }
            }
            [] => {
                let revision = usize::try_from(pending.record.previous_anchor.revision)
                    .map_err(|_| invalid("legacy V2 pending revision conversion"))?;
                if revision > state.v2_prefix().len() {
                    return Err(FormalError::Rollback(
                        "legacy V2 pending head is ahead of migrated witness history".into(),
                    ));
                }
                let prefix = VerifiedFullSyncIssuerStateV2::from_committed_records(
                    self.v2_policy.clone(),
                    state.v2_prefix()[..revision].to_vec(),
                )?;
                let prepared = prefix.prepare(pending.command.clone())?;
                if prefix.anchor() != &pending.record.previous_anchor
                    || prepared.record() != Some(&pending.record)
                {
                    return Err(FormalError::Conflict(
                        "legacy V2 pending is not a valid candidate at its proven prefix".into(),
                    ));
                }
            }
            _ => {
                return Err(invalid(
                    "V2 witness repeats legacy pending request identity",
                ));
            }
        }
        // Migration atomically fences all future V2 commits, so after the full
        // V3 chain proves this prefix, an absent request is definitely retired.
        Ok(())
    }

    pub(super) fn validate_event_pending(
        &self,
        remote: &VerifiedFullSyncIssuerStateV3,
        pending: &PendingIntentV3,
        observation: &SignedFullSyncIssuerObservationV3,
    ) -> Result<(), FormalError> {
        let record =
            pending_record(pending).ok_or_else(|| invalid("V3 pending event record missing"))?;
        let prefix_history = history_at_previous(remote, &record.previous_anchor)?;
        let prefix_state = VerifiedFullSyncIssuerStateV3::from_witness_observation(
            self.v2_policy.clone(),
            self.policy.clone(),
            prefix_history,
            observation,
        )?;
        let reproduced = match pending {
            PendingIntentV3::Management { command, .. } => {
                prefix_state.prepare_management(command.as_ref().clone(), observation)?
            }
            PendingIntentV3::Lease { request, .. } => prefix_state.prepare_lease(
                request.as_ref().clone(),
                observation,
                &self.lease_signer,
            )?,
            PendingIntentV3::Migration { .. } => {
                return Err(invalid("migration is not a V3 suffix event"));
            }
        };
        if reproduced.record() != Some(record) {
            return Err(FormalError::Conflict(
                "pending V3 event does not reproduce at its signed observed prefix".into(),
            ));
        }
        Ok(())
    }

    pub(super) fn observe_v3(
        &self,
        witness: &mut dyn FullSyncIssuerWitnessV3,
        minimum: FullSyncIssuerAnchorV3,
        nonce: [u8; 32],
    ) -> Result<SignedFullSyncIssuerObservationV3, FormalError> {
        if minimum.policy_digest != self.policy.policy_digest()
            || minimum.signer_generation != self.policy.body().signer_generation
        {
            return Err(invalid("V3 read evidence minimum policy binding"));
        }
        let query =
            SignedFullSyncIssuerQueryV3::sign(&self.policy, minimum, nonce, &self.lease_signer)?;
        let observation = witness.observe_v3(&query)?;
        if observation.body.query != query {
            return Err(invalid("V3 witness response does not bind fresh query"));
        }
        observation.verify(&self.policy)?;
        Ok(observation)
    }

    pub(super) fn observe_v3_for_head(
        &self,
        witness: &mut dyn FullSyncIssuerWitnessV3,
        head: &FullSyncIssuerAnchorV3,
    ) -> Result<SignedFullSyncIssuerObservationV3, FormalError> {
        let query = SignedFullSyncIssuerQueryV3::sign(
            &self.policy,
            head.clone(),
            random_nonce()?,
            &self.lease_signer,
        )?;
        let observation = witness.observe_v3(&query)?;
        if observation.body.query != query {
            return Err(invalid("V3 witness response does not bind fresh query"));
        }
        observation.verify(&self.policy)?;
        if observation.body.current_anchor != *head {
            return Err(FormalError::Conflict(
                "V3 witness head changed before intent CAS".into(),
            ));
        }
        Ok(observation)
    }

    pub(super) fn preflight_projected_ledger(
        &self,
        v2_entries: &[FullSyncIssuerCommittedEntryV2],
        v3_entries: &[FullSyncIssuerCommittedEntryV3],
        record: &FullSyncIssuerRecordV3,
        observation: &SignedFullSyncIssuerObservationV3,
    ) -> Result<(), FormalError> {
        let mut projected = v3_entries.to_vec();
        projected.push(FullSyncIssuerCommittedEntryV3 {
            record: record.clone(),
            receipt: placeholder_receipt(record, observation)?,
        });
        enforce_count(v2_entries.len(), projected.len())?;
        let ledger = LedgerFileV3 {
            schema_version: LEDGER_SCHEMA_V3,
            v2_entries: v2_entries.to_vec(),
            v3_entries: projected,
        };
        let _ = serialize_bounded(&ledger, self.ledger_byte_limit())?;
        Ok(())
    }

    pub(super) fn persist_history(
        &self,
        v2_entries: &[FullSyncIssuerCommittedEntryV2],
        v3_entries: &[FullSyncIssuerCommittedEntryV3],
    ) -> Result<(), FormalError> {
        enforce_count(v2_entries.len(), v3_entries.len())?;
        let ledger = LedgerFileV3 {
            schema_version: LEDGER_SCHEMA_V3,
            v2_entries: v2_entries.to_vec(),
            v3_entries: v3_entries.to_vec(),
        };
        let bytes = serialize_bounded(&ledger, self.ledger_byte_limit())?;
        #[cfg(test)]
        if self.fail_next_local_sync.replace(false) {
            return Err(FormalError::Io(
                "simulated V3 local ledger fsync failure after witness decision".into(),
            ));
        }
        atomic_bounded(
            &self.directory,
            &self.directory.join(LEDGER_FILE),
            &bytes,
            MAX_LEDGER_BYTES,
        )
    }

    pub(super) fn persist_pending_v3(
        &mut self,
        pending: PendingIntentV3,
    ) -> Result<(), FormalError> {
        validate_pending_schema(&pending)?;
        let bytes = serialize_bounded(&pending, MAX_LEDGER_BYTES)?;
        if let Err(error) = atomic_bounded(
            &self.directory,
            &self.directory.join(PENDING_FILE),
            &bytes,
            MAX_LEDGER_BYTES,
        ) {
            self.poisoned = true;
            return Err(error);
        }
        Ok(())
    }

    pub(super) fn ledger_byte_limit(&self) -> usize {
        #[cfg(test)]
        {
            self.ledger_byte_limit
        }
        #[cfg(not(test))]
        {
            MAX_LEDGER_BYTES
        }
    }

    pub(super) fn ensure_healthy(&self) -> Result<(), FormalError> {
        if self.poisoned {
            Err(FormalError::Io(
                "V3 full-sync issuer requires reopen and original-request reconciliation".into(),
            ))
        } else {
            Ok(())
        }
    }
}
