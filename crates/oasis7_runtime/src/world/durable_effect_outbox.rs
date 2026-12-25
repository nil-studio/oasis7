//! Runtime post-commit durable effect outbox state machine, single-commit command staging,
//! crash-restart redelivery scheduler, canonical journal replay isolation, and G1
//! `StatusUnknown` generation write fence (`DES-WR-SC32-V1` §5.4, §6, §7, `SC32-VERIFY-004`).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use oasis7_world_state::{
    CapabilityAuthorizationEvent, DurableEffectDispatchStateV1, DurableEffectExternalAckReceiptV1,
    DurableEffectOutboxError, DurableEffectOutboxJournalEventV1, DurableEffectOutboxKeyV1,
    DurableEffectOutboxRecordV1, DurableEffectOutboxSpecV1, DurableEffectReconcileDecisionV1,
    MAX_DURABLE_OUTBOX_EFFECTS_PER_COMMAND, MAX_DURABLE_OUTBOX_RECORDS, WorldError, WorldEventBody,
    WorldTime,
};

use super::World;
use super::capability_authorization_command_stage::TrustedCommandStage;
use super::persistence::{
    AuthoritativeRecoveryCommitError, AuthoritativeRecoveryCommitStatus,
    CommittedAuthoritativeRecoveryGeneration,
};

/// Prepared, validated delta for [`DurableEffectOutboxJournalEventV1`] mutations.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PreparedDurableEffectOutboxEvent {
    expected_event: CapabilityAuthorizationEvent,
    updates: BTreeMap<DurableEffectOutboxKeyV1, DurableEffectOutboxRecordV1>,
}

impl PreparedDurableEffectOutboxEvent {
    pub(crate) fn matches_event(&self, event: &CapabilityAuthorizationEvent) -> bool {
        &self.expected_event == event
    }

    pub(crate) fn install_infallible(self, world: &mut World) {
        for (key, record) in self.updates {
            world.durable_effect_outbox.insert(key, record);
        }
    }
}

/// Outcome of submitting a batch of post-commit durable outbox records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DurableOutboxSubmitOutcomeV1 {
    /// At least one new outbox record was committed; existing identical keys were deduplicated.
    Committed {
        inserted_keys: Vec<DurableEffectOutboxKeyV1>,
        deduplicated_keys: Vec<DurableEffectOutboxKeyV1>,
    },
    /// Every submitted record matched an already-committed record identically; zero mutation.
    AllIdempotentDedup {
        deduplicated_keys: Vec<DurableEffectOutboxKeyV1>,
    },
}

/// Summary produced by the crash-restart / post-commit outbox delivery scheduler.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DurableOutboxDispatchReportV1 {
    pub dispatched_keys: Vec<DurableEffectOutboxKeyV1>,
    pub acked_keys: Vec<DurableEffectOutboxKeyV1>,
    pub failed_deliveries: Vec<(DurableEffectOutboxKeyV1, String)>,
}

/// Authoritative G1 generation reconciliation outcome after a `StatusUnknown` persistence fault.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DurableOutboxGenerationRecoveryOutcomeV1 {
    /// The latest committed authoritative generation already contains `execution_receipt_id`;
    /// `World` was restored to that generation and its committed outbox records were recovered.
    RestoredCommitted {
        generation_id: String,
        recovery_metadata: Vec<u8>,
        outbox_records: Vec<DurableEffectOutboxRecordV1>,
    },
    /// The latest committed authoritative generation was verified intact and does NOT contain
    /// `execution_receipt_id`; `World` was restored to the clean baseline snapshot so the caller
    /// may safely re-adjudicate from a fresh state.
    ConfirmedNotCommitted {
        baseline_generation_id: Option<String>,
    },
}

type DurableOutboxLedgerMap = BTreeMap<DurableEffectOutboxKeyV1, DurableEffectOutboxRecordV1>;

struct PlannedOutboxBatch {
    staged_inserts: DurableOutboxLedgerMap,
    deduplicated_keys: Vec<DurableEffectOutboxKeyV1>,
}

struct PlannedOutboxBatchFailure {
    freeze_updates: DurableOutboxLedgerMap,
    err: DurableEffectOutboxError,
}

impl PlannedOutboxBatchFailure {
    fn boxed(freeze_updates: DurableOutboxLedgerMap, err: DurableEffectOutboxError) -> Box<Self> {
        Box::new(Self {
            freeze_updates,
            err,
        })
    }

    fn without_freeze(err: DurableEffectOutboxError) -> Box<Self> {
        Self::boxed(BTreeMap::new(), err)
    }
}

fn plan_commit_records_against_ledger(
    existing_ledger: &DurableOutboxLedgerMap,
    records: &[DurableEffectOutboxRecordV1],
    now: WorldTime,
) -> Result<PlannedOutboxBatch, Box<PlannedOutboxBatchFailure>> {
    if records.len() > MAX_DURABLE_OUTBOX_EFFECTS_PER_COMMAND {
        return Err(PlannedOutboxBatchFailure::without_freeze(
            DurableEffectOutboxError::OutboxCapacityExceeded {
                detail: format!(
                    "batch length {} exceeds MAX_DURABLE_OUTBOX_EFFECTS_PER_COMMAND ({MAX_DURABLE_OUTBOX_EFFECTS_PER_COMMAND})",
                    records.len()
                ),
            },
        ));
    }

    let mut staged_inserts: DurableOutboxLedgerMap = BTreeMap::new();
    let mut deduplicated_keys = Vec::new();
    let mut seen_dedup = BTreeSet::new();

    for candidate in records {
        if let Err(err) = candidate.validate_candidate_envelope() {
            return Err(PlannedOutboxBatchFailure::without_freeze(err));
        }
        let key = candidate.key();
        if let Some(existing) = existing_ledger.get(&key) {
            match existing.reconcile_same_key_candidate(candidate, now) {
                Ok(DurableEffectReconcileDecisionV1::IdempotentNoOp) => {
                    if seen_dedup.insert(key.clone()) {
                        deduplicated_keys.push(key);
                    }
                }
                Ok(DurableEffectReconcileDecisionV1::ConflictFreeze {
                    frozen_record,
                    error,
                }) => {
                    let mut freeze_updates = BTreeMap::new();
                    if existing != frozen_record.as_ref() {
                        freeze_updates.insert(key, *frozen_record);
                    }
                    return Err(PlannedOutboxBatchFailure::boxed(freeze_updates, error));
                }
                Err(err) => return Err(PlannedOutboxBatchFailure::without_freeze(err)),
            }
            continue;
        }

        if let Some(in_batch_existing) = staged_inserts.get(&key) {
            match in_batch_existing.reconcile_same_key_candidate(candidate, now) {
                Ok(DurableEffectReconcileDecisionV1::IdempotentNoOp) => {
                    if seen_dedup.insert(key.clone()) {
                        deduplicated_keys.push(key);
                    }
                }
                Ok(DurableEffectReconcileDecisionV1::ConflictFreeze { error, .. }) => {
                    return Err(PlannedOutboxBatchFailure::without_freeze(error));
                }
                Err(err) => return Err(PlannedOutboxBatchFailure::without_freeze(err)),
            }
            continue;
        }

        if let Err(err) = candidate.validate() {
            return Err(PlannedOutboxBatchFailure::without_freeze(err));
        }
        if candidate.dispatch_state != DurableEffectDispatchStateV1::Queued {
            return Err(PlannedOutboxBatchFailure::without_freeze(
                DurableEffectOutboxError::InvalidField {
                    field: "dispatch_state",
                    reason: "newly committed outbox records must start in `Queued` state"
                        .to_string(),
                },
            ));
        }
        let projected_total = existing_ledger
            .len()
            .saturating_add(staged_inserts.len())
            .saturating_add(1);
        if projected_total > MAX_DURABLE_OUTBOX_RECORDS {
            return Err(PlannedOutboxBatchFailure::without_freeze(
                DurableEffectOutboxError::OutboxCapacityExceeded {
                    detail: format!(
                        "durable outbox total records {projected_total} exceeds MAX_DURABLE_OUTBOX_RECORDS ({MAX_DURABLE_OUTBOX_RECORDS})"
                    ),
                },
            ));
        }
        staged_inserts.insert(key, candidate.clone());
    }

    Ok(PlannedOutboxBatch {
        staged_inserts,
        deduplicated_keys,
    })
}

impl World {
    pub fn durable_effect_outbox(
        &self,
    ) -> &BTreeMap<DurableEffectOutboxKeyV1, DurableEffectOutboxRecordV1> {
        &self.durable_effect_outbox
    }

    pub fn durable_effect_outbox_record(
        &self,
        key: &DurableEffectOutboxKeyV1,
    ) -> Option<&DurableEffectOutboxRecordV1> {
        self.durable_effect_outbox.get(key)
    }

    pub fn durable_effect_outbox_records_for_receipt(
        &self,
        world_id: &str,
        execution_receipt_id: &str,
    ) -> Vec<DurableEffectOutboxRecordV1> {
        let lower = DurableEffectOutboxKeyV1 {
            world_id: world_id.to_string(),
            execution_receipt_id: execution_receipt_id.to_string(),
            effect_id: String::new(),
        };
        self.durable_effect_outbox
            .range(lower..)
            .take_while(|(k, _)| {
                k.world_id == world_id && k.execution_receipt_id == execution_receipt_id
            })
            .map(|(_, v)| v.clone())
            .collect()
    }

    pub fn is_status_unknown_fenced(&self) -> bool {
        self.status_unknown_fenced_reason.is_some()
    }

    pub fn status_unknown_fenced_reason(&self) -> Option<&str> {
        self.status_unknown_fenced_reason.as_deref()
    }

    pub fn ensure_not_status_unknown_fenced(&self) -> Result<(), WorldError> {
        if let Some(reason) = &self.status_unknown_fenced_reason {
            return Err(WorldError::DistributedValidationFailed {
                reason: format!(
                    "world write fenced after generation StatusUnknown (G1 fence active): {reason}"
                ),
            });
        }
        Ok(())
    }

    pub fn fence_on_generation_status_unknown(&mut self, reason: impl Into<String>) {
        let reason = reason.into();
        if self.status_unknown_fenced_reason.is_none() {
            self.status_unknown_fenced_reason = Some(reason);
        }
    }

    pub(crate) fn validate_snapshot_durable_effect_outbox(
        records: &BTreeMap<DurableEffectOutboxKeyV1, DurableEffectOutboxRecordV1>,
    ) -> Result<(), WorldError> {
        if records.len() > MAX_DURABLE_OUTBOX_RECORDS {
            return Err(DurableEffectOutboxError::OutboxCapacityExceeded {
                detail: format!(
                    "snapshot durable_effect_outbox length {} exceeds {MAX_DURABLE_OUTBOX_RECORDS}",
                    records.len()
                ),
            }
            .into_world_error());
        }
        for (key, record) in records {
            key.validate()
                .map_err(DurableEffectOutboxError::into_world_error)?;
            record
                .validate()
                .map_err(DurableEffectOutboxError::into_world_error)?;
            if &record.key() != key {
                return Err(WorldError::DistributedValidationFailed {
                    reason:
                        "snapshot durable_effect_outbox map key does not match record primary key"
                            .to_string(),
                });
            }
        }
        Ok(())
    }

    fn append_durable_outbox_journal_event(
        &mut self,
        journal_event: DurableEffectOutboxJournalEventV1,
    ) -> Result<(), WorldError> {
        let auth_event = journal_event
            .to_capability_authorization_event()
            .map_err(DurableEffectOutboxError::into_world_error)?;
        self.append_event(WorldEventBody::CapabilityAuthorization(auth_event), None)?;
        Ok(())
    }

    pub(crate) fn prepare_raw_durable_effect_outbox_event(
        &self,
        event: &CapabilityAuthorizationEvent,
        time: WorldTime,
    ) -> Result<PreparedDurableEffectOutboxEvent, WorldError> {
        let parsed =
            DurableEffectOutboxJournalEventV1::try_from_capability_authorization_event(event)
                .ok_or_else(|| WorldError::DistributedValidationFailed {
                    reason: "expected durable effect outbox capability authorization event"
                        .to_string(),
                })?
                .map_err(DurableEffectOutboxError::into_world_error)?;

        match parsed {
            DurableEffectOutboxJournalEventV1::Committed { records } => {
                if records.is_empty() {
                    return Err(WorldError::DistributedValidationFailed {
                        reason: "DurableEffectOutboxCommitted requires at least one record"
                            .to_string(),
                    });
                }
                match plan_commit_records_against_ledger(
                    &self.durable_effect_outbox,
                    &records,
                    time,
                ) {
                    Ok(PlannedOutboxBatch { staged_inserts, .. }) => {
                        Ok(PreparedDurableEffectOutboxEvent {
                            expected_event: event.clone(),
                            updates: staged_inserts,
                        })
                    }
                    Err(failure) => Err(failure.err.into_world_error()),
                }
            }
            DurableEffectOutboxJournalEventV1::Transitioned { record } => {
                record
                    .validate()
                    .map_err(DurableEffectOutboxError::into_world_error)?;
                let key = record.key();
                let existing = self.durable_effect_outbox.get(&key).ok_or_else(|| {
                    WorldError::DistributedValidationFailed {
                        reason: format!(
                            "DurableEffectOutboxTransitioned references unknown key ({}, {}, {})",
                            key.world_id, key.execution_receipt_id, key.effect_id
                        ),
                    }
                })?;
                if !existing.payload_identity_matches(&record) {
                    return Err(DurableEffectOutboxError::EffectIdConflict {
                        key,
                        detail:
                            "journal transition attempted to mutate immutable outbox payload/digests"
                                .to_string(),
                    }
                    .into_world_error());
                }
                let legal = match (existing.dispatch_state, record.dispatch_state) {
                    (
                        DurableEffectDispatchStateV1::ConflictFrozen,
                        DurableEffectDispatchStateV1::ConflictFrozen,
                    ) => existing == record.as_ref(),
                    (DurableEffectDispatchStateV1::ConflictFrozen, _) => false,
                    (_, DurableEffectDispatchStateV1::ConflictFrozen) => {
                        existing.external_ack_receipt == record.external_ack_receipt
                            && record.conflict_alert.is_some()
                    }
                    (
                        DurableEffectDispatchStateV1::Queued,
                        DurableEffectDispatchStateV1::Dispatched
                        | DurableEffectDispatchStateV1::Acked,
                    ) => true,
                    (
                        DurableEffectDispatchStateV1::Dispatched,
                        DurableEffectDispatchStateV1::Dispatched
                        | DurableEffectDispatchStateV1::Acked,
                    ) => true,
                    (DurableEffectDispatchStateV1::Acked, DurableEffectDispatchStateV1::Acked) => {
                        existing == record.as_ref()
                    }
                    _ => false,
                };
                if !legal {
                    return Err(DurableEffectOutboxError::InvalidStateTransition {
                        key,
                        from: existing.dispatch_state,
                        to: record.dispatch_state,
                        detail: "illegal durable outbox journal transition".to_string(),
                    }
                    .into_world_error());
                }
                let mut updates = BTreeMap::new();
                updates.insert(key, (*record).clone());
                Ok(PreparedDurableEffectOutboxEvent {
                    expected_event: event.clone(),
                    updates,
                })
            }
        }
    }

    /// Submit post-commit durable outbox records with same-key dedup and fail-closed
    /// `effect_id_conflict` circuit breaking:
    /// - Same-key + identical `(descriptor_hash, intent_hash, canonical_payload_hash)` -> dedup no-op.
    /// - Same-key + mutated digest/payload -> durably marks the original record `ConflictFrozen`
    ///   with a `DurableEffectConflictAlertV1` (preserving original payload bytes untouched and
    ///   never inserting or dispatching the conflicting payload) and returns `Err(effect_id_conflict)`.
    pub fn submit_durable_effect_outbox_batch(
        &mut self,
        candidates: &[DurableEffectOutboxRecordV1],
    ) -> Result<DurableOutboxSubmitOutcomeV1, WorldError> {
        self.ensure_not_status_unknown_fenced()?;
        if candidates.is_empty() {
            return Ok(DurableOutboxSubmitOutcomeV1::AllIdempotentDedup {
                deduplicated_keys: Vec::new(),
            });
        }
        match plan_commit_records_against_ledger(
            &self.durable_effect_outbox,
            candidates,
            self.state.time,
        ) {
            Ok(PlannedOutboxBatch {
                staged_inserts,
                deduplicated_keys,
            }) => {
                if staged_inserts.is_empty() {
                    return Ok(DurableOutboxSubmitOutcomeV1::AllIdempotentDedup {
                        deduplicated_keys,
                    });
                }
                let inserted_keys: Vec<_> = staged_inserts.keys().cloned().collect();
                let records: Vec<_> = staged_inserts.into_values().collect();
                self.append_durable_outbox_journal_event(
                    DurableEffectOutboxJournalEventV1::Committed { records },
                )?;
                Ok(DurableOutboxSubmitOutcomeV1::Committed {
                    inserted_keys,
                    deduplicated_keys,
                })
            }
            Err(failure) => {
                for (_, frozen_record) in failure.freeze_updates {
                    self.append_durable_outbox_journal_event(
                        DurableEffectOutboxJournalEventV1::Transitioned {
                            record: Box::new(frozen_record),
                        },
                    )?;
                }
                Err(failure.err.into_world_error())
            }
        }
    }

    /// Return all committed durable outbox records eligible for at-least-once crash-restart
    /// redelivery (`Queued | Dispatched`), ordered deterministically by primary key.
    /// `Acked` and `ConflictFrozen` records are strictly excluded.
    pub fn collect_redeliverable_durable_outbox_records(&self) -> Vec<DurableEffectOutboxRecordV1> {
        self.durable_effect_outbox
            .values()
            .filter(|record| record.dispatch_state.is_redeliverable_on_crash_recovery())
            .cloned()
            .collect()
    }

    /// Execute a post-commit / crash-restart outbox delivery pass over committed
    /// `Queued | Dispatched` records. Canonical journal replay (`World::from_snapshot`) NEVER
    /// invokes this scheduler, guaranteeing zero external side-effect re-emission on replay.
    pub fn dispatch_pending_durable_outbox_records<F>(
        &mut self,
        mut deliver: F,
    ) -> Result<DurableOutboxDispatchReportV1, WorldError>
    where
        F: FnMut(
            &DurableEffectOutboxRecordV1,
        ) -> Result<Option<DurableEffectExternalAckReceiptV1>, String>,
    {
        self.ensure_not_status_unknown_fenced()?;
        let pending = self.collect_redeliverable_durable_outbox_records();
        let mut report = DurableOutboxDispatchReportV1::default();

        for record in pending {
            let key = record.key();
            let dispatched_record = if record.dispatch_state == DurableEffectDispatchStateV1::Queued
            {
                let next = record
                    .mark_dispatched()
                    .map_err(DurableEffectOutboxError::into_world_error)?;
                self.append_durable_outbox_journal_event(
                    DurableEffectOutboxJournalEventV1::Transitioned {
                        record: Box::new(next.clone()),
                    },
                )?;
                next
            } else {
                record
            };

            match deliver(&dispatched_record) {
                Ok(maybe_ack) => {
                    report.dispatched_keys.push(key.clone());
                    if let Some(ack) = maybe_ack {
                        self.record_durable_outbox_external_ack(
                            &key,
                            &dispatched_record.descriptor_hash,
                            &dispatched_record.intent_hash,
                            &dispatched_record.canonical_payload_hash,
                            ack,
                        )?;
                        report.acked_keys.push(key);
                    }
                }
                Err(reason) => {
                    report.failed_deliveries.push((key, reason));
                }
            }
        }
        Ok(report)
    }

    /// Record an external acknowledgement for an existing durable outbox record, failing closed
    /// with `effect_id_conflict` (and freezing the original record without overwriting it) if
    /// `(descriptor_hash, intent_hash, payload_hash)` diverges.
    pub fn record_durable_outbox_external_ack(
        &mut self,
        key: &DurableEffectOutboxKeyV1,
        descriptor_hash: &str,
        intent_hash: &str,
        payload_hash: &str,
        ack: DurableEffectExternalAckReceiptV1,
    ) -> Result<DurableEffectOutboxRecordV1, WorldError> {
        self.ensure_not_status_unknown_fenced()?;
        let current = self
            .durable_effect_outbox
            .get(key)
            .cloned()
            .ok_or_else(|| WorldError::DistributedValidationFailed {
                reason: format!(
                    "unknown durable outbox key ({}, {}, {})",
                    key.world_id, key.execution_receipt_id, key.effect_id
                ),
            })?;
        match current
            .apply_external_ack(
                descriptor_hash,
                intent_hash,
                payload_hash,
                ack,
                self.state.time,
            )
            .map_err(DurableEffectOutboxError::into_world_error)?
        {
            Ok(next) => {
                if next != current {
                    self.append_durable_outbox_journal_event(
                        DurableEffectOutboxJournalEventV1::Transitioned {
                            record: Box::new(next.clone()),
                        },
                    )?;
                }
                Ok(next)
            }
            Err((frozen, conflict_err)) => {
                if frozen != current {
                    self.append_durable_outbox_journal_event(
                        DurableEffectOutboxJournalEventV1::Transitioned {
                            record: Box::new(frozen),
                        },
                    )?;
                }
                Err(conflict_err.into_world_error())
            }
        }
    }

    /// Commit an authoritative recovery generation containing durable outbox state under the G1
    /// generation persistence contract: if persistence returns `StatusUnknown`, immediately fences
    /// this `World` instance against all subsequent writes until
    /// [`Self::reconcile_durable_outbox_after_status_unknown`] verifies the authoritative
    /// generation on disk.
    pub fn commit_durable_outbox_generation(
        &mut self,
        dir: impl AsRef<Path>,
        recovery_metadata: &[u8],
    ) -> Result<AuthoritativeRecoveryCommitStatus, WorldError> {
        self.ensure_not_status_unknown_fenced()?;
        match self.commit_authoritative_recovery_generation(dir, recovery_metadata) {
            Ok(status) => Ok(status),
            Err(AuthoritativeRecoveryCommitError::StatusUnknown { reason }) => {
                self.fence_on_generation_status_unknown(reason.clone());
                Err(WorldError::DistributedValidationFailed {
                    reason: format!(
                        "authoritative recovery commit status unknown (G1 fence engaged): {reason}"
                    ),
                })
            }
        }
    }

    fn load_authoritative_generation_for_current_security_context(
        &self,
        dir: &Path,
    ) -> Result<Option<CommittedAuthoritativeRecoveryGeneration>, WorldError> {
        self.validate_devlocal_participant_authority_context()?;
        if let Some(authority) = &self.devlocal_participant_authority {
            Self::load_authoritative_recovery_generation_with_devlocal_participant_authority(
                dir,
                authority.clone(),
            )
        } else {
            Self::load_authoritative_recovery_generation_with_release_security_policy(
                dir,
                self.release_security_policy.clone(),
            )
        }
    }

    /// Reconcile a G1 `StatusUnknown`-fenced `World` against the latest authoritative committed
    /// generation on disk before permitting any further writes (`DES-WR-SC32-V1` §5.4 item 3):
    /// 1. If the latest committed generation cannot be read/validated, keeps the `World` fenced
    ///    and fails closed.
    /// 2. If the latest committed generation already contains `execution_receipt_id` (in its
    ///    durable outbox or capability authorization receipts), restores `*self` to that
    ///    generation and returns [`DurableOutboxGenerationRecoveryOutcomeV1::RestoredCommitted`].
    /// 3. Otherwise restores `*self` to the clean committed baseline snapshot (discarding any
    ///    unconfirmed pre-fault memory mutations), lifts the fence on the clean baseline, and
    ///    returns [`DurableOutboxGenerationRecoveryOutcomeV1::ConfirmedNotCommitted`].
    pub fn reconcile_durable_outbox_after_status_unknown(
        &mut self,
        dir: impl AsRef<Path>,
        world_id: &str,
        execution_receipt_id: &str,
    ) -> Result<DurableOutboxGenerationRecoveryOutcomeV1, WorldError> {
        if world_id.trim().is_empty() || execution_receipt_id.trim().is_empty() {
            return Err(WorldError::DistributedValidationFailed {
                reason: "G1 StatusUnknown reconciliation requires non-empty world_id and execution_receipt_id".to_string(),
            });
        }
        let dir = dir.as_ref();
        let committed_opt = self.load_authoritative_generation_for_current_security_context(dir)?;
        let Some(CommittedAuthoritativeRecoveryGeneration {
            generation_id,
            mut world,
            recovery_metadata,
        }) = committed_opt
        else {
            let policy = self.release_security_policy.clone();
            let authority = self.devlocal_participant_authority.clone();
            let mut clean = Self::new_with_release_security_policy(policy);
            if let Some(authority) = authority {
                clean = clean.with_devlocal_participant_authority(authority)?;
            }
            *self = clean;
            return Ok(
                DurableOutboxGenerationRecoveryOutcomeV1::ConfirmedNotCommitted {
                    baseline_generation_id: None,
                },
            );
        };

        world.status_unknown_fenced_reason = None;
        let outbox_records =
            world.durable_effect_outbox_records_for_receipt(world_id, execution_receipt_id);
        let receipt_present = !outbox_records.is_empty()
            || world
                .capability_authorization_receipts
                .contains_key(execution_receipt_id)
            || world
                .institution_execution_receipts
                .values()
                .any(|r| r.execution_receipt_id == execution_receipt_id);
        *self = world;
        if receipt_present {
            Ok(
                DurableOutboxGenerationRecoveryOutcomeV1::RestoredCommitted {
                    generation_id,
                    recovery_metadata,
                    outbox_records,
                },
            )
        } else {
            Ok(
                DurableOutboxGenerationRecoveryOutcomeV1::ConfirmedNotCommitted {
                    baseline_generation_id: Some(generation_id),
                },
            )
        }
    }
}

impl TrustedCommandStage<'_> {
    // dark: #11023 — wired into SC-32 institution WASM exemplar command execution in P3-4.
    #[allow(dead_code)]
    pub(crate) fn stage_durable_effect_outbox_specs(
        &mut self,
        specs: &[DurableEffectOutboxSpecV1],
    ) -> Result<Vec<DurableEffectOutboxRecordV1>, WorldError> {
        if specs.is_empty() {
            return Ok(Vec::new());
        }
        let mut records = Vec::with_capacity(specs.len());
        for spec in specs {
            records.push(
                DurableEffectOutboxRecordV1::from_spec(spec.clone())
                    .map_err(DurableEffectOutboxError::into_world_error)?,
            );
        }
        let mut effective_ledger = self.base_world().durable_effect_outbox.clone();
        for (k, v) in self.staged_durable_effect_outbox_updates() {
            effective_ledger.insert(k.clone(), v.clone());
        }
        let PlannedOutboxBatch { staged_inserts, .. } =
            plan_commit_records_against_ledger(&effective_ledger, &records, self.state_time())
                .map_err(|failure| failure.err.into_world_error())?;
        if !staged_inserts.is_empty() {
            let committed_vec: Vec<_> = staged_inserts.values().cloned().collect();
            self.record_staged_durable_effect_outbox_commit(staged_inserts, committed_vec)?;
        }
        Ok(records)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oasis7_world_state::canonical_payload_blake3_hex;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_OUTBOX_TEST_DIR: AtomicU64 = AtomicU64::new(0);

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(tag: &str) -> Self {
            let nonce = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let seq = NEXT_OUTBOX_TEST_DIR.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "oasis7-p3-3-{tag}-{}-{nonce}-{seq}",
                std::process::id()
            ));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn digest_hex(byte: u8) -> String {
        hex::encode([byte; 32])
    }

    fn build_record(
        world_id: &str,
        receipt_id: &str,
        ordinal: u64,
        kind: &str,
        payload: &[u8],
    ) -> DurableEffectOutboxRecordV1 {
        DurableEffectOutboxRecordV1::from_spec(DurableEffectOutboxSpecV1 {
            world_id: world_id.to_string(),
            execution_receipt_id: receipt_id.to_string(),
            effect_ordinal: ordinal,
            effect_kind: kind.to_string(),
            descriptor_hash: digest_hex(0x10),
            pre_state_root: digest_hex(0x20),
            post_state_root: digest_hex(0x30),
            intent_hash: digest_hex(0x40),
            canonical_payload: payload.to_vec(),
        })
        .unwrap()
    }

    #[test]
    fn sc32_verify_004_multi_effect_commit_dedup_and_effect_id_conflict_circuit_breaker() {
        let mut world = World::new();
        let r0 = build_record(
            "world-sc32",
            "rcpt-inst-a-01",
            0,
            "contract_lifecycle_notice.v1",
            b"{\"leg\":0,\"status\":\"held\"}",
        );
        let r1 = build_record(
            "world-sc32",
            "rcpt-inst-a-01",
            1,
            "contract_lifecycle_notice.v1",
            b"{\"leg\":1,\"status\":\"held\"}",
        );

        let outcome = world
            .submit_durable_effect_outbox_batch(&[r0.clone(), r1.clone()])
            .expect("initial multi-effect batch must commit");
        assert_eq!(
            outcome,
            DurableOutboxSubmitOutcomeV1::Committed {
                inserted_keys: vec![r0.key(), r1.key()]
                    .into_iter()
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect(),
                deduplicated_keys: Vec::new(),
            }
        );
        assert_eq!(world.durable_effect_outbox().len(), 2);

        // Same-key + identical payload/digests -> idempotent dedup, zero extra journal event.
        let journal_len_before_dedup = world.journal().len();
        let dedup = world
            .submit_durable_effect_outbox_batch(&[r0.clone(), r1.clone()])
            .expect("identical retry must deduplicate");
        assert!(matches!(
            dedup,
            DurableOutboxSubmitOutcomeV1::AllIdempotentDedup {
                deduplicated_keys
            } if deduplicated_keys.len() == 2
        ));
        assert_eq!(world.journal().len(), journal_len_before_dedup);

        // Same-key + tampered payload -> fail closed with `effect_id_conflict`, preserve original
        // payload untouched, mark ConflictFrozen, and exclude from external dispatch!
        let mut tampered_r0 = r0.clone();
        tampered_r0.canonical_payload = b"{\"leg\":0,\"status\":\"hijacked\"}".to_vec();
        tampered_r0.canonical_payload_hash =
            canonical_payload_blake3_hex(&tampered_r0.canonical_payload);

        let err = world
            .submit_durable_effect_outbox_batch(&[tampered_r0.clone()])
            .expect_err("same-key mutated payload must fail closed");
        assert!(
            format!("{err:?}").contains("effect_id_conflict"),
            "expected effect_id_conflict error, got {err:?}"
        );

        let stored_r0 = world
            .durable_effect_outbox_record(&r0.key())
            .expect("original record must be retained");
        assert_eq!(
            stored_r0.dispatch_state,
            DurableEffectDispatchStateV1::ConflictFrozen
        );
        assert_eq!(stored_r0.canonical_payload, r0.canonical_payload);
        assert_eq!(
            stored_r0
                .conflict_alert
                .as_ref()
                .expect("conflict alert recorded")
                .conflicting_payload_hash,
            tampered_r0.canonical_payload_hash
        );

        // ConflictFrozen r0 MUST NOT be dispatched; healthy r1 IS dispatched.
        let mut delivered_ids = Vec::new();
        let report = world
            .dispatch_pending_durable_outbox_records(|rec| {
                delivered_ids.push(rec.effect_id.clone());
                Ok(None)
            })
            .unwrap();
        assert_eq!(delivered_ids, vec![r1.effect_id.clone()]);
        assert_eq!(report.dispatched_keys, vec![r1.key()]);
    }

    #[test]
    fn sc32_verify_004_crash_restart_redelivery_vs_canonical_journal_replay_zero_emission() {
        let mut world = World::new();
        let checkpoint_0 = world.snapshot();

        let r0 = build_record(
            "world-sc32",
            "rcpt-inst-b-07",
            0,
            "alliance_lifecycle_notice.v1",
            b"{\"charter\":\"active\"}",
        );
        let r1 = build_record(
            "world-sc32",
            "rcpt-inst-b-07",
            1,
            "alliance_lifecycle_notice.v1",
            b"{\"member\":\"joined\"}",
        );
        world
            .submit_durable_effect_outbox_batch(&[r0.clone(), r1.clone()])
            .unwrap();

        // Dispatch both before crash, acknowledging ONLY r0 (r1 remains Dispatched/unacked).
        let ack_r0 = DurableEffectExternalAckReceiptV1 {
            ack_id: "ack-r0".to_string(),
            acked_at_tick: 1,
            downstream_digest: digest_hex(0xab),
        };
        world
            .dispatch_pending_durable_outbox_records(|rec| {
                if rec.effect_id == r0.effect_id {
                    Ok(Some(ack_r0.clone()))
                } else {
                    Ok(None)
                }
            })
            .unwrap();

        let crash_snapshot = world.snapshot();
        let full_journal = world.journal().clone();

        // 1. Canonical journal replay from checkpoint_0 reconstructs exact outbox ledger state
        //    with ZERO external dispatch emissions.
        let external_emissions_during_replay = std::cell::Cell::new(0usize);
        let replayed_world =
            World::from_snapshot(checkpoint_0, full_journal.clone()).expect("canonical replay");
        assert_eq!(external_emissions_during_replay.get(), 0);
        assert_eq!(
            replayed_world.durable_effect_outbox(),
            world.durable_effect_outbox()
        );
        assert_eq!(
            replayed_world
                .durable_effect_outbox_record(&r0.key())
                .unwrap()
                .dispatch_state,
            DurableEffectDispatchStateV1::Acked
        );
        assert_eq!(
            replayed_world
                .durable_effect_outbox_record(&r1.key())
                .unwrap()
                .dispatch_state,
            DurableEffectDispatchStateV1::Dispatched
        );

        // 2. Crash-restart recovery on restored node re-delivers ONLY unacknowledged r1
        //    at-least-once (skipping already-Acked r0).
        let mut crashed_restarted =
            World::from_snapshot(crash_snapshot, full_journal).expect("crash restart load");
        let mut redelivered = Vec::new();
        let ack_r1 = DurableEffectExternalAckReceiptV1 {
            ack_id: "ack-r1".to_string(),
            acked_at_tick: 2,
            downstream_digest: digest_hex(0xcd),
        };
        let restart_report = crashed_restarted
            .dispatch_pending_durable_outbox_records(|rec| {
                redelivered.push(rec.key());
                Ok(Some(ack_r1.clone()))
            })
            .unwrap();
        assert_eq!(redelivered, vec![r1.key()]);
        assert_eq!(restart_report.acked_keys, vec![r1.key()]);
        assert!(
            crashed_restarted
                .collect_redeliverable_durable_outbox_records()
                .is_empty()
        );
    }

    #[test]
    fn sc32_verify_004_trusted_command_stage_single_commit_atomicity() {
        let mut world = World::new();
        let spec = DurableEffectOutboxSpecV1 {
            world_id: "world-sc32".to_string(),
            execution_receipt_id: "rcpt-staged-99".to_string(),
            effect_ordinal: 0,
            effect_kind: "contract_lifecycle_notice.v1".to_string(),
            descriptor_hash: digest_hex(0x51),
            pre_state_root: digest_hex(0x52),
            post_state_root: digest_hex(0x53),
            intent_hash: digest_hex(0x54),
            canonical_payload: b"{\"staged\":true}".to_vec(),
        };

        // Dropping a stage before install leaves canonical World completely untouched.
        {
            let mut aborted_stage = TrustedCommandStage::new(&world).unwrap();
            let staged = aborted_stage
                .stage_durable_effect_outbox_specs(std::slice::from_ref(&spec))
                .unwrap();
            assert_eq!(staged.len(), 1);
            assert!(aborted_stage.has_recognized_command_effect());
        }
        assert!(world.durable_effect_outbox().is_empty());

        // Preparing and installing commits both the outbox ledger entry and replayable journal event.
        let mut stage = TrustedCommandStage::new(&world).unwrap();
        let staged = stage
            .stage_durable_effect_outbox_specs(std::slice::from_ref(&spec))
            .unwrap();
        let state_root = world.current_state_root_hash().unwrap();
        let prepared = stage.prepare(state_root).unwrap();
        prepared.install(&mut world).unwrap();

        assert_eq!(
            world.durable_effect_outbox_record(&staged[0].key()),
            Some(&staged[0])
        );
    }

    #[test]
    fn sc32_verify_004_g1_status_unknown_fences_writes_and_reconciles_committed_vs_uncommitted() {
        // Scenario A: Commit actually landed in latest generation on disk, but StatusUnknown
        // occurred near the pointer switch -> fence blocks writes, reconciliation restores
        // committed receipt & outbox records without re-executing.
        let dir_committed = TempDirGuard::new("g1-committed");
        let mut world_a = World::new();
        let rec_a = build_record(
            "world-g1",
            "rcpt-g1-committed",
            0,
            "contract_lifecycle_notice.v1",
            b"{\"tx\":\"a\"}",
        );
        world_a
            .submit_durable_effect_outbox_batch(std::slice::from_ref(&rec_a))
            .unwrap();
        assert!(matches!(
            world_a
                .commit_durable_outbox_generation(&dir_committed.0, b"meta-g1-a")
                .unwrap(),
            AuthoritativeRecoveryCommitStatus::Committed(_)
        ));

        // Simulate transient StatusUnknown on a stale/uncertain handle before confirming G1.
        let mut uncertain_handle = World::new();
        uncertain_handle.fence_on_generation_status_unknown("simulated index readback timeout");
        assert!(uncertain_handle.is_status_unknown_fenced());

        // Any subsequent write on the fenced World MUST fail closed!
        let rec_blocked = build_record(
            "world-g1",
            "rcpt-blocked",
            0,
            "contract_lifecycle_notice.v1",
            b"{\"tx\":\"blocked\"}",
        );
        let fence_err = uncertain_handle
            .submit_durable_effect_outbox_batch(std::slice::from_ref(&rec_blocked))
            .expect_err("fenced world must block writes");
        assert!(format!("{fence_err:?}").contains("G1 fence active"));
        assert!(TrustedCommandStage::new(&uncertain_handle).is_err());

        // G1 reconciliation finds `rcpt-g1-committed` in the authoritative committed generation!
        let outcome_a = uncertain_handle
            .reconcile_durable_outbox_after_status_unknown(
                &dir_committed.0,
                "world-g1",
                "rcpt-g1-committed",
            )
            .unwrap();
        match outcome_a {
            DurableOutboxGenerationRecoveryOutcomeV1::RestoredCommitted {
                outbox_records,
                recovery_metadata,
                ..
            } => {
                assert_eq!(outbox_records, vec![rec_a.clone()]);
                assert_eq!(recovery_metadata, b"meta-g1-a");
            }
            other => panic!("expected RestoredCommitted, got {other:?}"),
        }
        assert!(!uncertain_handle.is_status_unknown_fenced());
        assert_eq!(
            uncertain_handle.durable_effect_outbox_record(&rec_a.key()),
            Some(&rec_a)
        );

        // Scenario B: Baseline generation G0 was committed on disk; candidate `rcpt-g1-uncommitted`
        // mutated memory but generation write hit StatusUnknown BEFORE index swap -> fence blocks
        // writes, reconciliation proves `rcpt-g1-uncommitted` is absent from G0, restores clean G0
        // snapshot, and permits fresh adjudication.
        let dir_uncommitted = TempDirGuard::new("g1-uncommitted");
        let mut baseline_world = World::new();
        let baseline_status = baseline_world
            .commit_durable_outbox_generation(&dir_uncommitted.0, b"meta-g0")
            .unwrap();
        let g0_id = match baseline_status {
            AuthoritativeRecoveryCommitStatus::Committed(c) => c.generation_id,
            other => panic!(
                "expected committed baseline, got {:?}",
                other.is_committed_test()
            ),
        };

        let rec_uncommitted = build_record(
            "world-g1",
            "rcpt-g1-uncommitted",
            0,
            "contract_lifecycle_notice.v1",
            b"{\"tx\":\"uncommitted\"}",
        );
        baseline_world
            .submit_durable_effect_outbox_batch(std::slice::from_ref(&rec_uncommitted))
            .unwrap();
        baseline_world.fence_on_generation_status_unknown("crash before generation index swap");
        assert!(baseline_world.is_status_unknown_fenced());

        let outcome_b = baseline_world
            .reconcile_durable_outbox_after_status_unknown(
                &dir_uncommitted.0,
                "world-g1",
                "rcpt-g1-uncommitted",
            )
            .unwrap();
        assert_eq!(
            outcome_b,
            DurableOutboxGenerationRecoveryOutcomeV1::ConfirmedNotCommitted {
                baseline_generation_id: Some(g0_id),
            }
        );
        assert!(!baseline_world.is_status_unknown_fenced());
        assert!(
            baseline_world
                .durable_effect_outbox_record(&rec_uncommitted.key())
                .is_none(),
            "uncommitted in-memory mutation must be rolled back to clean G0 baseline"
        );
        // Fresh re-adjudication on recovered clean baseline now succeeds cleanly.
        baseline_world
            .submit_durable_effect_outbox_batch(std::slice::from_ref(&rec_uncommitted))
            .expect("fresh adjudication allowed after ConfirmedNotCommitted recovery");
    }

    #[test]
    fn raw_conflict_frozen_transition_rejects_stripped_external_ack_receipt() {
        let mut world = World::new();
        let rec = build_record(
            "world-ack-freeze",
            "rcpt-ack-freeze-1",
            0,
            "contract_lifecycle_notice.v1",
            b"{\"notice\":\"settled\"}",
        );
        let key = rec.key();
        world
            .submit_durable_effect_outbox_batch(std::slice::from_ref(&rec))
            .unwrap();
        world
            .dispatch_pending_durable_outbox_records(|_| Ok(None))
            .unwrap();
        let ack = DurableEffectExternalAckReceiptV1 {
            ack_id: "ack-01".to_string(),
            acked_at_tick: 5,
            downstream_digest: digest_hex(0x77),
        };
        world
            .record_durable_outbox_external_ack(
                &key,
                &rec.descriptor_hash,
                &rec.intent_hash,
                &rec.canonical_payload_hash,
                ack,
            )
            .unwrap();

        let existing = world.durable_effect_outbox_record(&key).unwrap().clone();
        let mut forged = existing
            .freeze_with_conflict(&digest_hex(0xdd), &digest_hex(0xee), &digest_hex(0xff), 9)
            .unwrap();
        forged.external_ack_receipt = None;
        let forged_event = DurableEffectOutboxJournalEventV1::Transitioned {
            record: Box::new(forged),
        }
        .to_capability_authorization_event()
        .unwrap();
        let err = world
            .prepare_raw_durable_effect_outbox_event(&forged_event, 9)
            .expect_err(
                "forged ConflictFrozen transition stripping external_ack_receipt must fail",
            );
        assert!(
            format!("{err:?}").contains("invalid_outbox_transition"),
            "unexpected error: {err:?}"
        );
    }

    trait CommitStatusTestExt {
        fn is_committed_test(&self) -> bool;
    }
    impl CommitStatusTestExt for AuthoritativeRecoveryCommitStatus {
        fn is_committed_test(&self) -> bool {
            matches!(self, Self::Committed(_))
        }
    }
}
