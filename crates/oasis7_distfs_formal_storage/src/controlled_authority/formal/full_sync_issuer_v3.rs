//! Durable V3 provider-lease history over the same V2 witness scope and files.
//!
//! Migration and normal V3 operation are separate entry points. Migration
//! returns only the exact committed event for external pinning; `open_v3`
//! requires that externally pinned V3 floor and is the only serving adapter.
use super::*;
use ed25519_dalek::SigningKey;
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    path::{Path, PathBuf},
    time::Instant,
};

const LEDGER_SCHEMA_V3: u32 = 3;
const PENDING_SCHEMA_V3: u32 = 3;
/// The V3 file deliberately reuses the original V2 ledger path. The V2 prefix
/// is retained byte-for-byte as signed entries; V3 begins with migration.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LedgerFileV3 {
    schema_version: u32,
    v2_entries: Vec<FullSyncIssuerCommittedEntryV2>,
    v3_entries: Vec<FullSyncIssuerCommittedEntryV3>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum ReadLedgerFile {
    V3(LedgerFileV3),
    V2(super::LedgerFile),
}

#[derive(Deserialize)]
#[serde(untagged)]
enum ReadPendingFile {
    V3(Box<PendingIntentV3>),
    V2(Box<super::PendingIntent>),
}

/// Pending contains the exact candidate and signed observation. Retrying an
/// uncertain CAS must never refresh protected time or re-sign a lease.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum PendingIntentV3 {
    Migration {
        schema_version: u32,
        original_v2_query: Box<SignedFullSyncIssuerQueryV2>,
        original_v2_observation: Box<SignedFullSyncIssuerObservationV2>,
        migration: Box<SignedFullSyncIssuerMigrationV3>,
        record: Box<FullSyncIssuerRecordV3>,
    },
    Management {
        schema_version: u32,
        observation: Box<SignedFullSyncIssuerObservationV3>,
        command: Box<SignedFullSyncIssuerCommandV3>,
        record: Box<FullSyncIssuerRecordV3>,
    },
    Lease {
        schema_version: u32,
        observation: Box<SignedFullSyncIssuerObservationV3>,
        request: Box<SignedFullSyncProviderLeaseRequestV3>,
        record: Box<FullSyncIssuerRecordV3>,
    },
}

/// Result of the non-serving migration-recovery entry point.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FullSyncIssuerMigrationResumeV3 {
    Committed(Box<FullSyncIssuerCommittedEntryV3>),
    NotCommittedV2 {
        current_anchor: FullSyncIssuerAnchorV2,
        migration_head_conflict: bool,
    },
}

/// Inputs needed to explicitly migrate the existing V2 issuer store. The
/// witness operation still uses the same scope, lock, ledger and CAS as V2.
pub struct FullSyncIssuerV2MigrationConfig {
    pub directory: PathBuf,
    pub v2_policy: VerifiedFullSyncIssuerPolicyV2,
    pub policy: VerifiedFullSyncIssuerPolicyV3,
    pub v2_issuer_key: SigningKey,
    pub lease_signer: SigningKey,
    pub minimum_v2_anchor: FullSyncIssuerAnchorV2,
}

/// Local durable coordinator after a V3 floor has been externally pinned.
pub struct DurableFullSyncIssuerV3 {
    directory: PathBuf,
    v2_policy: VerifiedFullSyncIssuerPolicyV2,
    policy: VerifiedFullSyncIssuerPolicyV3,
    lease_signer: SigningKey,
    minimum_anchor: FullSyncIssuerAnchorV3,
    _lock: IssuerStoreLock,
    poisoned: bool,
    #[cfg(test)]
    ledger_byte_limit: usize,
    #[cfg(test)]
    fail_next_local_sync: std::cell::Cell<bool>,
}

/// Serving lifecycle for the provisioned V3 issuer. A failed uncertain write
/// is returned to the caller; a subsequent authorized request may cold-open
/// the same directory with the same external minimum and signer. No lease is
/// silently retried, re-signed, or rebased by the service.
pub struct RecoveringFullSyncIssuerV3 {
    directory: PathBuf,
    v2_policy: VerifiedFullSyncIssuerPolicyV2,
    policy: VerifiedFullSyncIssuerPolicyV3,
    lease_signer: SigningKey,
    minimum_anchor: FullSyncIssuerAnchorV3,
    store: Option<DurableFullSyncIssuerV3>,
}

// This is only a software deadline fence around the provisioned witness.
// It cannot interrupt a blocked remote call or establish protected UTC.
// A late CAS receipt is an uncertain outcome; the durable pending intent
// must remain available for the next independently authorized recovery.
struct DeadlineWitnessV3<'a> {
    inner: &'a mut dyn FullSyncIssuerWitnessV3,
    deadline: Instant,
}

fn check_serving_deadline(deadline: Instant) -> Result<(), FormalError> {
    if Instant::now() >= deadline {
        return Err(FormalError::Io("V3 issuer request deadline elapsed".into()));
    }
    Ok(())
}

impl DeadlineWitnessV3<'_> {
    fn call<T>(
        &mut self,
        operation: impl FnOnce(&mut dyn FullSyncIssuerWitnessV3) -> Result<T, FormalError>,
    ) -> Result<T, FormalError> {
        check_serving_deadline(self.deadline)?;
        let result = operation(&mut *self.inner)?;
        check_serving_deadline(self.deadline)?;
        Ok(result)
    }
}

impl FullSyncIssuerWitnessV2 for DeadlineWitnessV3<'_> {
    fn observe(
        &mut self,
        query: &SignedFullSyncIssuerQueryV2,
    ) -> Result<SignedFullSyncIssuerObservationV2, FormalError> {
        self.call(|witness| witness.observe(query))
    }

    fn records_after(
        &mut self,
        after: &FullSyncIssuerAnchorV2,
        through: &FullSyncIssuerAnchorV2,
    ) -> Result<Vec<FullSyncIssuerCommittedEntryV2>, FormalError> {
        self.call(|witness| witness.records_after(after, through))
    }

    fn commit(
        &mut self,
        observation: &SignedFullSyncIssuerObservationV2,
        record: &FullSyncIssuerRecordV2,
    ) -> Result<SignedFullSyncIssuerReceiptV2, FormalError> {
        self.call(|witness| witness.commit(observation, record))
    }
}

impl FullSyncIssuerWitnessV3 for DeadlineWitnessV3<'_> {
    fn commit_migration_v3(
        &mut self,
        observation: &SignedFullSyncIssuerObservationV2,
        record: &FullSyncIssuerRecordV3,
    ) -> Result<SignedFullSyncIssuerReceiptV3, FormalError> {
        self.call(|witness| witness.commit_migration_v3(observation, record))
    }

    fn observe_v3(
        &mut self,
        query: &SignedFullSyncIssuerQueryV3,
    ) -> Result<SignedFullSyncIssuerObservationV3, FormalError> {
        self.call(|witness| witness.observe_v3(query))
    }

    fn history_v3(
        &mut self,
        observation: &SignedFullSyncIssuerObservationV3,
    ) -> Result<FullSyncIssuerHistoryV3, FormalError> {
        self.call(|witness| witness.history_v3(observation))
    }

    fn commit_v3(
        &mut self,
        observation: &SignedFullSyncIssuerObservationV3,
        record: &FullSyncIssuerRecordV3,
    ) -> Result<SignedFullSyncIssuerReceiptV3, FormalError> {
        self.call(|witness| witness.commit_v3(observation, record))
    }

    fn resume_migration_v3(
        &mut self,
        query: &SignedFullSyncIssuerMigrationResumeQueryV3,
    ) -> Result<FullSyncIssuerMigrationResumeBundleV3, FormalError> {
        self.call(|witness| witness.resume_migration_v3(query))
    }
}

impl RecoveringFullSyncIssuerV3 {
    pub fn open(
        directory: &Path,
        v2_policy: VerifiedFullSyncIssuerPolicyV2,
        policy: VerifiedFullSyncIssuerPolicyV3,
        lease_signer: SigningKey,
        minimum_anchor: FullSyncIssuerAnchorV3,
        witness: &mut dyn FullSyncIssuerWitnessV3,
    ) -> Result<Self, FormalError> {
        let store = DurableFullSyncIssuerV3::open_v3(
            directory,
            v2_policy.clone(),
            policy.clone(),
            lease_signer.clone(),
            minimum_anchor.clone(),
            witness,
        )?;
        Ok(Self {
            directory: directory.into(),
            v2_policy,
            policy,
            lease_signer,
            minimum_anchor,
            store: Some(store),
        })
    }

    /// Only independently authenticated, policy-valid queries can trigger
    /// recovery. The transport must additionally enforce its deadline on the
    /// external witness itself. Never turn an unknown outcome into success.
    pub fn read_evidence_for_provider(
        &mut self,
        access: &FullSyncIssuerHistoryAccessV3<'_>,
        request: FullSyncReadEvidenceQueryV3,
        deadline: Instant,
        witness: &mut dyn FullSyncIssuerWitnessV3,
    ) -> Result<FullSyncIssuerReadEvidenceV3, FormalError> {
        request.verify_provider(access, &self.policy)?;
        check_serving_deadline(deadline)?;
        let mut witness = DeadlineWitnessV3 {
            inner: witness,
            deadline,
        };
        if self.store.as_ref().is_some_and(|store| store.poisoned) {
            // Release the original lock before the same cold-open path used
            // after a process restart. An unavailable or competing owner
            // must fail closed; never initialize a replacement ledger.
            drop(self.store.take());
        }
        if self.store.is_none() {
            self.store = Some(DurableFullSyncIssuerV3::open_v3(
                &self.directory,
                self.v2_policy.clone(),
                self.policy.clone(),
                self.lease_signer.clone(),
                self.minimum_anchor.clone(),
                &mut witness,
            )?);
        }
        check_serving_deadline(deadline)?;
        let store = self
            .store
            .as_mut()
            .ok_or_else(|| FormalError::Io("V3 issuer store unavailable after recovery".into()))?;
        let evidence = store.read_evidence_for_provider(access, request, &mut witness)?;
        check_serving_deadline(deadline)?;
        Ok(evidence)
    }
}

impl DurableFullSyncIssuerV3 {
    /// Opens an already migrated store. This path never initializes migration
    /// and refuses a V2 minimum; callers must pin a V3 anchor first.
    pub fn open_v3(
        directory: &Path,
        v2_policy: VerifiedFullSyncIssuerPolicyV2,
        policy: VerifiedFullSyncIssuerPolicyV3,
        lease_signer: SigningKey,
        minimum_anchor: FullSyncIssuerAnchorV3,
        witness: &mut dyn FullSyncIssuerWitnessV3,
    ) -> Result<Self, FormalError> {
        validate_v3_open_inputs(&v2_policy, &policy, &lease_signer, &minimum_anchor)?;
        let lock = acquire_store_lock(directory)?;
        let mut store = Self {
            directory: directory.into(),
            v2_policy,
            policy,
            lease_signer,
            minimum_anchor,
            _lock: lock,
            poisoned: false,
            #[cfg(test)]
            ledger_byte_limit: MAX_LEDGER_BYTES,
            #[cfg(test)]
            fail_next_local_sync: std::cell::Cell::new(false),
        };
        store.synchronize_v3(witness)?;
        Ok(store)
    }

    /// Performs one explicit V2→V3 migration and returns its exact signed
    /// witness decision. The returned anchor still must be pinned externally;
    /// this function does not return a serving V3 adapter.
    pub fn migrate_from_v2(
        config: FullSyncIssuerV2MigrationConfig,
        migration: SignedFullSyncIssuerMigrationV3,
        witness: &mut dyn FullSyncIssuerWitnessV3,
    ) -> Result<FullSyncIssuerCommittedEntryV3, FormalError> {
        validate_v2_migration_inputs(
            &config.v2_policy,
            &config.policy,
            &config.v2_issuer_key,
            &config.lease_signer,
            &config.minimum_v2_anchor,
            &migration,
        )?;
        let lock = acquire_store_lock(&config.directory)?;
        let coordinator = MigrationCoordinator::new(
            config.directory,
            config.v2_policy,
            config.policy,
            config.v2_issuer_key,
            config.lease_signer,
            config.minimum_v2_anchor,
            lock,
        );
        coordinator.migrate(migration, witness)
    }

    /// Reconciles an uncertain migration using the exact pending migration.
    /// This never constructs or returns a serving issuer.
    pub fn resume_migration_v3(
        directory: &Path,
        v2_policy: VerifiedFullSyncIssuerPolicyV2,
        policy: VerifiedFullSyncIssuerPolicyV3,
        lease_signer: SigningKey,
        migration: SignedFullSyncIssuerMigrationV3,
        witness: &mut dyn FullSyncIssuerWitnessV3,
    ) -> Result<FullSyncIssuerMigrationResumeV3, FormalError> {
        validate_resume_inputs(&v2_policy, &policy, &lease_signer, &migration)?;
        let lock = acquire_store_lock(directory)?;
        // Resume uses the persisted V2 query and does not sign V2 commands.
        let coordinator = MigrationCoordinator::new(
            directory.into(),
            v2_policy,
            policy,
            lease_signer.clone(),
            lease_signer,
            migration.body.expected_v2_head.clone(),
            lock,
        );
        coordinator.resume(migration, witness)
    }

    pub fn minimum_anchor(&self) -> &FullSyncIssuerAnchorV3 {
        &self.minimum_anchor
    }

    /// Applies a signed governance event through the shared witness CAS.
    pub fn manage(
        &mut self,
        command: SignedFullSyncIssuerCommandV3,
        witness: &mut dyn FullSyncIssuerWitnessV3,
    ) -> Result<FullSyncIssuerCommittedEntryV3, FormalError> {
        self.ensure_healthy()?;
        let state = self.synchronize_v3(witness)?;
        let pending = match read_pending_any(&self.directory)? {
            Some(ReadPendingFile::V3(pending)) => Some(*pending),
            Some(ReadPendingFile::V2(_)) => {
                return Err(FormalError::Conflict(
                    "unresolved V2 intent must be recovered through the V2 migration path".into(),
                ));
            }
            None => None,
        };
        if let Some(PendingIntentV3::Management {
            command: original, ..
        }) = &pending
            && original.as_ref() != &command
        {
            return Err(FormalError::Conflict(
                "unresolved V3 intent only accepts the original signed request".into(),
            ));
        }
        if pending
            .as_ref()
            .is_some_and(|pending| !pending_matches_management(pending, &command))
        {
            return Err(FormalError::Conflict(
                "another V3 event is pending witness reconciliation".into(),
            ));
        }

        let observation = match &pending {
            Some(PendingIntentV3::Management { observation, .. }) => observation.as_ref().clone(),
            _ => self.observe_v3_for_head(witness, state.anchor())?,
        };
        let prepared = state.prepare_management(command.clone(), &observation)?;
        if let Some(existing) = prepared.existing() {
            return Ok(existing.clone());
        }
        let record = prepared
            .record()
            .cloned()
            .ok_or_else(|| invalid("V3 command has no candidate"))?;
        self.preflight_projected_ledger(state.v2_prefix(), state.entries(), &record, &observation)?;
        self.persist_pending_v3(PendingIntentV3::Management {
            schema_version: PENDING_SCHEMA_V3,
            observation: Box::new(observation.clone()),
            command: Box::new(command),
            record: Box::new(record.clone()),
        })?;
        self.commit_v3(witness, &state, prepared, observation, record)
    }

    /// Serve a management-only original revocation result from the CURRENT
    /// independently witnessed V3 history, never a cached local phase/ACK.
    /// The caller must separately authenticate management access and provide
    /// original protected receipts or retain them through `retain_revocation_fence`.
    /// Retained files are untrusted caches; this does not issue a cutoff.
    /// The full exact lease set is rebuilt on every query, including cold open.
    pub fn read_revocation_status(
        &mut self,
        revoke_record_digest: &str,
        protected_inventory: &FullSyncRevocationInventoryV1,
        witness: &mut dyn FullSyncIssuerWitnessV3,
    ) -> Result<FullSyncRevocationSummaryV1, FormalError> {
        let state = self.synchronize_v3(witness)?;
        if protected_inventory.revocation_record_digest != revoke_record_digest {
            return Err(FormalError::Conflict(
                "V3 revocation query differs from original request".into(),
            ));
        }
        retained_revocation::read_inventory(&self.directory, &state, protected_inventory)?
            .summary_verified(&state)
    }

    /// Issues a provider lease only through the shared V3 event CAS. The exact
    /// pending signed time observation is reused after any uncertain response.
    pub fn issue_lease(
        &mut self,
        request: SignedFullSyncProviderLeaseRequestV3,
        witness: &mut dyn FullSyncIssuerWitnessV3,
    ) -> Result<FullSyncIssuerCommittedEntryV3, FormalError> {
        self.issue_lease_at(request, None, witness)
    }

    fn issue_lease_at(
        &mut self,
        request: SignedFullSyncProviderLeaseRequestV3,
        requested_minimum: Option<&FullSyncIssuerAnchorV3>,
        witness: &mut dyn FullSyncIssuerWitnessV3,
    ) -> Result<FullSyncIssuerCommittedEntryV3, FormalError> {
        let minimum = requested_minimum.unwrap_or(&self.minimum_anchor).clone();
        let (state, _) = self.synchronize_v3_at(witness, minimum, random_nonce()?)?;
        let pending = match read_pending_any(&self.directory)? {
            Some(ReadPendingFile::V3(pending)) => Some(*pending),
            Some(ReadPendingFile::V2(_)) => {
                return Err(FormalError::Conflict(
                    "unresolved V2 intent must be recovered through the V2 migration path".into(),
                ));
            }
            None => None,
        };
        if pending
            .as_ref()
            .is_some_and(|pending| !pending_matches_lease(pending, &request))
        {
            return Err(FormalError::Conflict(
                "unresolved V3 intent only accepts the original signed request".into(),
            ));
        }
        let observation = match &pending {
            Some(PendingIntentV3::Lease { observation, .. }) => observation.as_ref().clone(),
            _ => self.observe_v3_for_head(witness, state.anchor())?,
        };
        let prepared = state.prepare_lease(request.clone(), &observation, &self.lease_signer)?;
        if let Some(existing) = prepared.existing() {
            return Ok(existing.clone());
        }
        let record = prepared
            .record()
            .cloned()
            .ok_or_else(|| invalid("V3 lease has no candidate"))?;
        self.preflight_projected_ledger(state.v2_prefix(), state.entries(), &record, &observation)?;
        self.persist_pending_v3(PendingIntentV3::Lease {
            schema_version: PENDING_SCHEMA_V3,
            observation: Box::new(observation.clone()),
            request: Box::new(request),
            record: Box::new(record.clone()),
        })?;
        self.commit_v3(witness, &state, prepared, observation, record)
    }

    fn commit_v3(
        &mut self,
        witness: &mut dyn FullSyncIssuerWitnessV3,
        _state: &VerifiedFullSyncIssuerStateV3,
        prepared: PreparedFullSyncIssuerEventV3,
        observation: SignedFullSyncIssuerObservationV3,
        record: FullSyncIssuerRecordV3,
    ) -> Result<FullSyncIssuerCommittedEntryV3, FormalError> {
        let receipt = match witness.commit_v3(&observation, &record) {
            Ok(receipt) => receipt,
            Err(error) => {
                self.poisoned = true;
                return Err(error);
            }
        };
        let decision = match prepared.commit(receipt) {
            Ok(decision) => decision,
            Err(error) => {
                self.poisoned = true;
                return Err(error);
            }
        };
        if let Err(error) =
            self.persist_history(decision.state().v2_prefix(), decision.state().entries())
        {
            self.poisoned = true;
            return Err(error);
        }
        if let Err(error) = clear_pending_v3(&self.directory) {
            self.poisoned = true;
            return Err(error);
        }
        Ok(decision.entry().clone())
    }

    /// Handle evidence after the trusted service independently authenticates
    /// the provider and authorizes disclosure of complete issuer history.
    /// A read without the separate signed lease request cannot sign a lease.
    pub fn read_evidence_for_provider(
        &mut self,
        access: &FullSyncIssuerHistoryAccessV3<'_>,
        request: FullSyncReadEvidenceQueryV3,
        witness: &mut dyn FullSyncIssuerWitnessV3,
    ) -> Result<FullSyncIssuerReadEvidenceV3, FormalError> {
        let nonce = request.verify_provider(access, &self.policy)?;
        if let Some(lease) = request.provider_lease_request {
            self.issue_lease_at(lease, Some(&request.minimum_anchor), witness)?;
        }
        self.read_evidence(request.minimum_anchor, nonce, witness)
    }

    /// Produce nonce-bound raw evidence for an already authorized service
    /// caller. This neither issues a provider lease nor grants access to issuer
    /// history; the service must authenticate its caller independently.
    pub fn read_evidence(
        &mut self,
        minimum_anchor: FullSyncIssuerAnchorV3,
        observation_nonce: [u8; 32],
        witness: &mut dyn FullSyncIssuerWitnessV3,
    ) -> Result<FullSyncIssuerReadEvidenceV3, FormalError> {
        let (state, observation) =
            self.synchronize_v3_at(witness, minimum_anchor, observation_nonce)?;
        Ok(FullSyncIssuerReadEvidenceV3 {
            query: observation.body.query.clone(),
            observation,
            history: FullSyncIssuerHistoryV3 {
                v2_entries: state.v2_prefix().to_vec(),
                v3_entries: state.entries().to_vec(),
            },
        })
    }
}

#[path = "full_sync_issuer_v3_migration.rs"]
mod migration;
#[path = "full_sync_issuer_v3_reconcile.rs"]
mod reconcile;
#[path = "full_sync_issuer_v3_retained_revocation.rs"]
mod retained_revocation;
#[path = "full_sync_issuer_v3_storage.rs"]
mod storage;
use migration::MigrationCoordinator;
use storage::*;

#[cfg(test)]
#[path = "full_sync_issuer_v3_tests.rs"]
mod tests;
