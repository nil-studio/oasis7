//! Independently held endpoint keys, full material durability and canonical heads.
use super::{crypto::*, *};
use crate::controlled_authority::fencing::EndpointInstanceBindingDirectoryExt;
use crate::controlled_authority::replicated_protocol::EndpointRole;
#[cfg(test)]
use ed25519_dalek::Signer;
use ed25519_dalek::SigningKey;
use std::path::Path;
use std::sync::Arc;
#[path = "endpoint_types.rs"]
mod types;
pub use types::*;
#[path = "endpoint_chunk.rs"]
pub(super) mod chunk;
#[path = "endpoint_published_closure.rs"]
mod published_closure;
#[path = "endpoint_storage_maintenance.rs"]
mod storage_maintenance;
pub use storage_maintenance::{FormalStorageLogicalInventoryPage, FormalStorageLogicalObject};
#[path = "endpoint_store.rs"]
mod store;
pub use chunk::{FORMAL_ARCHIVE_CHUNK_LIMIT, FORMAL_ARCHIVE_OBJECT_LIMIT, FormalArchiveChunkV1};
#[path = "endpoint_native_restore.rs"]
mod native_restore;
pub use native_restore::VerifiedNativeCheckpointRestoreV1;
pub(crate) use native_restore::restore_native_with_durable_set;
#[path = "endpoint_native_history.rs"]
mod native_history;
pub use native_history::VerifiedNativeHistoricalRestoreV1;
pub(crate) use native_history::restore_native_position;
use store::{CheckpointParent, HistoryNode, HotBody, Store};
#[path = "endpoint_archive_file.rs"]
mod archive_file;
#[path = "endpoint_archive_transfer.rs"]
mod archive_transfer;
pub use archive_file::FileFormalArchiveSourceV1;
#[path = "endpoint_business.rs"]
mod business;
#[path = "endpoint_incremental.rs"]
mod incremental;
pub use incremental::{IwsEndpointVerificationBudgetsV1, IwsPageStoreCapabilityV1};
#[path = "endpoint_durable_set_install.rs"]
mod durable_set_install;
#[path = "endpoint_durable_set_seal.rs"]
mod durable_set_seal;
#[path = "endpoint_import_tail.rs"]
mod import_tail;
#[path = "endpoint_fencing.rs"]
mod native_fencing;
pub use durable_set_install::DurableSetCandidateV1;
#[path = "endpoint_durable_set_provider.rs"]
mod durable_set_provider;
pub use durable_set_provider::{
    VerifiedDurableSetNativeInstallPlanV1, verify_durable_set_native_install_plan,
};
#[path = "endpoint_recovery.rs"]
mod native_recovery;
#[path = "endpoint_recovery_original.rs"]
mod recovery_original;
pub use recovery_original::{
    NATIVE_RECOVERY_ORIGINAL_FILE_LIMIT_V1, VerifiedNativeRecoveryPendingV1,
    read_native_recovery_pending_from_managed_archive, verify_native_recovery_original_legacy_cut,
};
#[path = "endpoint_rpc.rs"]
mod native_rpc;
#[path = "endpoint_protected.rs"]
mod protected_signer;
pub use archive_transfer::{
    FormalArchiveSourceV1, SignedFormalArchiveTransferV1, VerifiedFormalArchiveTransferV1,
    verify_formal_archive_transfer,
};
pub(crate) use native_rpc::{
    RpcReadBudget, RpcResponseOwner, verify_formal_rpc_checkpoint,
    verify_formal_rpc_checkpoint_with_context,
};
#[cfg(test)]
#[path = "endpoint_tests.rs"]
mod tests;

#[path = "endpoint_lifecycle.rs"]
mod lifecycle;
// Checked byte provenance lives with the independent proof constructors.
pub(crate) use oasis7_formal_protocol::controlled_authority::formal::proof::NativeCheckpointVerdictV1;

pub(super) fn fencing_error(error: fencing::FencingError) -> FormalError {
    match error {
        fencing::FencingError::FencingUnproven => FormalError::FencingUnproven,
        other => FormalError::Rollback(other.to_string()),
    }
}
#[derive(Debug, Clone)]
pub struct FormalEndpointAuthorizationV1 {
    pub authority: VerifiedAuthorityV1,
    pub original: VerifiedAuthorityV1,
    pub recovery: Option<VerifiedRecovery>,
    pub parent: Option<VerifiedFormalCommitV1>,
}
pub struct FileFormalEndpoint {
    store: Store,
    authority: VerifiedAuthorityV1,
    original: VerifiedAuthorityV1,
    recovery: Option<VerifiedRecovery>,
    role: EndpointRole,
    key: Option<SigningKey>,
    public_key: String,
    provider: Arc<dyn fencing::MonotonicEndpointProvider>,
    parent: Option<VerifiedFormalCommitV1>,
    poisoned: bool,
    physical_maintenance: storage_maintenance::MaintenanceState,
    native_environment_jobs:
        std::collections::BTreeMap<String, super::native_environment::EndpointVerificationJob>,
    published_closure_jobs:
        std::collections::BTreeMap<String, store::published_closure::ClosureJob>,
    iws_page_store: Option<incremental::IwsPageStoreCapabilityV1>,
    #[cfg(test)]
    controlled: bool,
}
impl FileFormalEndpoint {
    pub fn freeze(
        &mut self,
        input: SignedFormalFrozenV1,
        material: crate::controlled_authority::replicated_protocol::ClosedRecord,
    ) -> Result<FormalFrozenReceiptV1, FormalError> {
        let mut guard = self.guard()?;
        verify_frozen_material(&input.body, &material)?;
        drop(self.take_native_environment(&material)?);
        let request = input.body.request_digest.clone();
        if let Some(entry) = self.load(&request)? {
            match entry {
                FormalRequestStateV1::Frozen {
                    input: old,
                    material: old_material,
                    receipt: Some(receipt),
                    ..
                } if old == input && old_material == material => return Ok(receipt),
                FormalRequestStateV1::Frozen {
                    input: old,
                    material: old_material,
                    receipt: None,
                    ..
                } if old == input && old_material == material => {}
                other => {
                    if let Some(candidate) = other.candidate()
                        && candidate
                            .frozen
                            .as_ref()
                            .is_some_and(|cert| cert.reservation == input)
                        && candidate.frozen_material.as_ref() == Some(&material)
                    {
                        let certificate = candidate.frozen.as_ref().expect("checked certificate");
                        return Ok(match self.role {
                            EndpointRole::Primary => certificate.primary.clone(),
                            EndpointRole::Replica => certificate.replica.clone(),
                        });
                    }
                    return Err(FormalError::Conflict(
                        "formal request identity already bound".into(),
                    ));
                }
            }
        }
        self.fresh_slot(
            &request,
            input.body.next_position,
            &input.body.parent.record_id,
        )?;
        verify_formal_reservation(
            &input,
            &self.authority,
            self.parent
                .as_ref()
                .ok_or_else(|| invalid("formal freeze requires committed activation"))?,
        )?;
        if self.parent.as_ref().and_then(|parent| parent.record().artifact_roots.get(
            &crate::controlled_authority::replicated_protocol::ArtifactRole::NativeExecutionEnvironment))
            != material.roots.get(&crate::controlled_authority::replicated_protocol::ArtifactRole::NativeExecutionEnvironment) {
            return Err(invalid("native frozen environment differs from committed parent"));
        }
        self.write(
            FormalRequestStateV1::Frozen {
                input: input.clone(),
                material: material.clone(),
                receipt: None,
                certificate: None,
            },
            false,
            guard.as_mut(),
        )?;
        let body = FormalFrozenReceiptBodyV1 {
            authority_id: self.authority.authority_id()?,
            role: self.role,
            instance_digest: self.instance().digest().map_err(fencing_error)?,
            reservation_id: input.body.reservation_id()?,
        };
        let receipt = FormalFrozenReceiptV1 {
            signature_hex: self.sign_at_checkpoint(
                guard.as_mut(),
                fencing::ProtectedEndpointSignaturePurposeV1::FrozenReceipt,
                frozen_receipt_signing_bytes(&body)?,
            )?,
            body,
        };
        self.write(
            FormalRequestStateV1::Frozen {
                input,
                material,
                receipt: Some(receipt.clone()),
                certificate: None,
            },
            false,
            guard.as_mut(),
        )?;
        Ok(receipt)
    }
    pub fn complete_frozen(
        &mut self,
        certificate: FormalFrozenCertificateV1,
    ) -> Result<(), FormalError> {
        let mut guard = self.guard()?;
        certificate.verify(self.authority.definition(), self.authority.activation_ref())?;
        let request = &certificate.reservation.body.request_digest;
        let entry = self
            .load(request)?
            .ok_or_else(|| invalid("formal frozen local reservation missing"))?;
        let FormalRequestStateV1::Frozen {
            input,
            material,
            receipt: Some(receipt),
            certificate: old,
        } = entry
        else {
            if entry
                .candidate()
                .is_some_and(|candidate| candidate.frozen.as_ref() == Some(&certificate))
            {
                return Ok(());
            }
            return Err(invalid("formal frozen completion state"));
        };
        let local = match self.role {
            EndpointRole::Primary => &certificate.primary,
            EndpointRole::Replica => &certificate.replica,
        };
        if input != certificate.reservation
            || &receipt != local
            || old.as_ref().is_some_and(|old| old != &certificate)
        {
            return Err(FormalError::Conflict(
                "formal frozen original certificate".into(),
            ));
        }
        if old.is_some() {
            return Ok(());
        }
        self.write(
            FormalRequestStateV1::Frozen {
                input,
                material,
                receipt: Some(receipt),
                certificate: Some(certificate),
            },
            false,
            guard.as_mut(),
        )
    }
    fn candidate_context<'a>(
        &self,
        candidate: &'a FormalCandidateMaterialV1,
        retain_snapshot_bytes: bool,
    ) -> Result<
        (
            VerifiedCandidateContextV1,
            super::business_material::VerifiedCandidateMaterialClosureV1<'a>,
        ),
        FormalError,
    > {
        // This flag controls allocation lifetime only: both entry points do
        // the same complete material verification. Only Prepare reuses bytes.
        let closure = if retain_snapshot_bytes {
            super::business_material::VerifiedCandidateMaterialClosureV1::verify_retaining_snapshots(candidate)?
        } else {
            super::business_material::VerifiedCandidateMaterialClosureV1::verify(candidate)?
        };
        let recovery = (candidate.branch != FormalCompletionBranchV1::Normal)
            .then_some(self.recovery.as_ref())
            .flatten();
        let original = if candidate.branch == FormalCompletionBranchV1::Normal {
            &self.authority
        } else {
            &self.original
        };
        let context = verify_formal_candidate(
            &candidate.candidate,
            candidate.frozen.as_ref(),
            original,
            self.parent.as_ref(),
            recovery,
            candidate.branch,
        )?;
        Ok((context, closure))
    }

    fn receipt_candidate_context<'a>(
        &self,
        candidate: &'a FormalCandidateMaterialV1,
        retain_snapshot_bytes: bool,
        cancelled: &mut impl FnMut() -> bool,
        iws_work: Option<&mut oasis7_formal_protocol::controlled_authority::formal::bounded_context::FormalBoundedContextV1<'_>>,
    ) -> Result<
        (
            VerifiedCandidateContextV1,
            Option<super::business_material::VerifiedCandidateMaterialClosureV1<'a>>,
        ),
        FormalError,
    > {
        if self.authority.definition().profile_version
            == oasis7_formal_protocol::controlled_authority::formal::incremental::IWS_AUTHORITY_PROFILE_VERSION
        {
            let _context = self.verify_iws_candidate(candidate, cancelled, iws_work)?;
            // The current owner registry deliberately reports uncovered
            // WorldState/Runtime/Cognition families. Never allow this path to
            // reach an existing profile-2 persistence or receipt writer.
            return Err(invalid("IWS typed owner coverage incomplete"));
        }
        let (context, closure) = self.candidate_context(candidate, retain_snapshot_bytes)?;
        Ok((context, Some(closure)))
    }
    pub fn prepare(
        &mut self,
        candidate: FormalCandidateMaterialV1,
    ) -> Result<FormalPrepareReceiptV1, FormalError> {
        self.prepare_with_cancel(candidate, || false)
    }

    /// Prepare with an explicit local cancellation source. Existing callers
    /// keep the synchronous compatibility wrapper above; local coordinators
    /// that own a cancellation token must use this method for bounded IWS
    /// page verification.
    pub fn prepare_with_cancel(
        &mut self,
        candidate: FormalCandidateMaterialV1,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<FormalPrepareReceiptV1, FormalError> {
        self.prepare_with_iws_work_impl(candidate, &mut cancelled, None)
    }

    /// Explicit original-Core IWS Prepare: bounded package validation borrows
    /// the supplied continuing Work, Ordinary pool and cancellation without
    /// minting a new allowance. The normal owner-coverage guard still refuses
    /// incomplete candidates before any receipt can be persisted.
    pub fn prepare_iws_with_bounded_context(
        &mut self,
        candidate: FormalCandidateMaterialV1,
        context: &mut oasis7_formal_protocol::controlled_authority::formal::bounded_context::FormalBoundedContextV1<'_>,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<FormalPrepareReceiptV1, FormalError> {
        if self.authority.definition().profile_version
            != oasis7_formal_protocol::controlled_authority::formal::incremental::IWS_AUTHORITY_PROFILE_VERSION
        {
            return Err(invalid("IWS authority profile required"));
        }
        self.prepare_with_iws_work_impl(candidate, &mut cancelled, Some(context))
    }

    fn prepare_with_iws_work_impl(
        &mut self,
        candidate: FormalCandidateMaterialV1,
        mut cancelled: impl FnMut() -> bool,
        iws_work: Option<&mut oasis7_formal_protocol::controlled_authority::formal::bounded_context::FormalBoundedContextV1<'_>>,
    ) -> Result<FormalPrepareReceiptV1, FormalError> {
        if cancelled() {
            return Err(invalid("formal prepare cancelled before verification"));
        }
        let mut guard = self.guard()?;
        let request = candidate.candidate.record.request_digest.clone();
        let (context, material_closure) =
            self.receipt_candidate_context(&candidate, true, &mut cancelled, iws_work)?;
        if cancelled() {
            return Err(invalid("formal prepare cancelled before persistence"));
        }
        drop(self.take_native_environment(&candidate.material)?);
        if context.finalizing_authority().authority_id()? != self.authority.authority_id()? {
            return Err(invalid("formal candidate finalizer endpoint"));
        }
        self.persist_business_candidate(
            &candidate,
            material_closure
                .as_ref()
                .ok_or_else(|| invalid("formal material closure missing"))?,
        )?;
        let expected_receipt = context.receipt_body(self.role)?;
        if let Some(entry) = self.load(&request)? {
            match &entry {
                FormalRequestStateV1::Prepared {
                    candidate: old,
                    receipt: Some(receipt),
                } if old == &candidate && receipt.body.final_receipt == expected_receipt => {
                    return Ok(receipt.clone());
                }
                FormalRequestStateV1::Decided {
                    candidate: old,
                    prepare,
                    ..
                } if old == &candidate && prepare.body.final_receipt == expected_receipt => {
                    return Ok(prepare.clone());
                }
                FormalRequestStateV1::Ready {
                    candidate: old,
                    prepare,
                    ..
                } if old == &candidate && prepare.body.final_receipt == expected_receipt => {
                    return Ok(prepare.clone());
                }
                FormalRequestStateV1::Qualified { candidate: old, .. } if old == &candidate => {
                    return Err(FormalError::Conflict(
                        "formal original request already qualified; query result".into(),
                    ));
                }
                FormalRequestStateV1::Frozen {
                    certificate,
                    material,
                    ..
                } if certificate == &candidate.frozen
                    && Some(material) == candidate.frozen_material.as_ref()
                    && certificate.is_some() => {}
                FormalRequestStateV1::Frozen {
                    input, material, ..
                } if candidate.branch != FormalCompletionBranchV1::Normal
                    && candidate
                        .frozen
                        .as_ref()
                        .is_some_and(|cert| &cert.reservation == input)
                    && candidate.frozen_material.as_ref() == Some(material) => {}
                FormalRequestStateV1::Prepared {
                    candidate: old,
                    receipt: None,
                } if old == &candidate => {}
                FormalRequestStateV1::Prepared { candidate: old, .. }
                | FormalRequestStateV1::Decided { candidate: old, .. }
                | FormalRequestStateV1::Ready { candidate: old, .. }
                    if candidate.branch == FormalCompletionBranchV1::CompletePrepared
                        && candidate.matches_retained_request(old) => {}
                _ => {
                    return Err(FormalError::Conflict(
                        "formal retained original candidate".into(),
                    ));
                }
            }
        } else if candidate.branch == FormalCompletionBranchV1::Normal && candidate.frozen.is_some()
        {
            return Err(invalid(
                "formal execution requires locally completed frozen certificate",
            ));
        }
        self.fresh_slot(
            &request,
            candidate.candidate.record.position,
            &candidate.candidate.record.parent_record_id,
        )?;
        if cancelled() {
            return Err(invalid("formal prepare cancelled before persistence"));
        }
        self.write(
            FormalRequestStateV1::Prepared {
                candidate: candidate.clone(),
                receipt: None,
            },
            false,
            guard.as_mut(),
        )?;
        let body = FormalPrepareReceiptBodyV1 {
            final_receipt: context.receipt_body(self.role)?,
            candidate_material_digest: formal_candidate_material_digest(&candidate)?,
        };
        let receipt = FormalPrepareReceiptV1 {
            signature_hex: self.sign_at_checkpoint(
                guard.as_mut(),
                fencing::ProtectedEndpointSignaturePurposeV1::PrepareReceipt,
                formal_prepare_receipt_signing_bytes(&body)?,
            )?,
            body,
        };
        self.write(
            FormalRequestStateV1::Prepared {
                candidate,
                receipt: Some(receipt.clone()),
            },
            false,
            guard.as_mut(),
        )?;
        Ok(receipt)
    }
    pub fn decide(
        &mut self,
        request: &str,
        primary: FormalPrepareReceiptV1,
        replica: FormalPrepareReceiptV1,
    ) -> Result<FormalFinalReceiptV1, FormalError> {
        self.decide_with_cancel(request, primary, replica, || false)
    }

    /// Decide with an explicit local cancellation source. A cancellation
    /// before the decision write leaves the durable prepare available for
    /// query and retry under the same request identity.
    pub fn decide_with_cancel(
        &mut self,
        request: &str,
        primary: FormalPrepareReceiptV1,
        replica: FormalPrepareReceiptV1,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<FormalFinalReceiptV1, FormalError> {
        if cancelled() {
            return Err(invalid("formal decision cancelled before verification"));
        }
        let mut guard = self.guard()?;
        let entry = self
            .load(request)?
            .ok_or_else(|| invalid("formal decision requires retained prepare"))?;
        if let FormalRequestStateV1::Decided { receipt, .. } = &entry {
            return Ok(receipt.clone());
        }
        if let FormalRequestStateV1::Ready { decision, .. } = &entry {
            return Ok(match self.role {
                EndpointRole::Primary => decision.primary.clone(),
                EndpointRole::Replica => decision.replica.clone(),
            });
        }
        if let FormalRequestStateV1::Qualified { proof, .. } = &entry {
            return Ok(match self.role {
                EndpointRole::Primary => proof.decision.primary.clone(),
                EndpointRole::Replica => proof.decision.replica.clone(),
            });
        }
        let FormalRequestStateV1::Prepared {
            candidate,
            receipt: Some(prepare),
        } = entry
        else {
            return Err(invalid("formal decision durable prepare receipt missing"));
        };
        let (context, _material_closure) =
            self.receipt_candidate_context(&candidate, false, &mut cancelled, None)?;
        if cancelled() {
            return Err(invalid("formal decision cancelled before persistence"));
        }
        verify_formal_prepare_receipt(&primary, &candidate, &context, EndpointRole::Primary)?;
        verify_formal_prepare_receipt(&replica, &candidate, &context, EndpointRole::Replica)?;
        let local = match self.role {
            EndpointRole::Primary => &primary,
            EndpointRole::Replica => &replica,
        };
        if local != &prepare {
            return Err(invalid("formal decision original local prepare"));
        }
        self.fresh_slot(
            request,
            candidate.candidate.record.position,
            &candidate.candidate.record.parent_record_id,
        )?;
        if cancelled() {
            return Err(invalid("formal decision cancelled before persistence"));
        }
        let body = context.receipt_body(self.role)?;
        let receipt = FormalFinalReceiptV1 {
            signature_hex: self.sign_at_checkpoint(
                guard.as_mut(),
                fencing::ProtectedEndpointSignaturePurposeV1::FinalReceipt,
                formal_final_receipt_signing_bytes(&body)?,
            )?,
            body,
        };
        self.write(
            FormalRequestStateV1::Decided {
                candidate,
                prepare,
                receipt: receipt.clone(),
            },
            false,
            guard.as_mut(),
        )?;
        Ok(receipt)
    }
    pub fn install_proof(
        &mut self,
        decision: FormalDecisionProofV1,
    ) -> Result<FormalProofCompleteReceiptV1, FormalError> {
        let mut guard = self.guard()?;
        let request = &decision.record.request_digest;
        let entry = self
            .load(request)?
            .ok_or_else(|| invalid("formal proof installation local decision missing"))?;
        match &entry {
            FormalRequestStateV1::Ready {
                decision: old,
                complete: Some(receipt),
                ..
            } if old == &decision => return Ok(receipt.clone()),
            FormalRequestStateV1::Qualified { proof, .. } if proof.decision == decision => {
                return Ok(match self.role {
                    EndpointRole::Primary => proof.primary_complete.clone(),
                    EndpointRole::Replica => proof.replica_complete.clone(),
                });
            }
            _ => {}
        }
        let (candidate, prepare, local) = match entry {
            FormalRequestStateV1::Decided {
                candidate,
                prepare,
                receipt,
            } => (candidate, prepare, receipt),
            FormalRequestStateV1::Ready {
                candidate,
                prepare,
                decision: old,
                complete: None,
            } if old == decision => {
                let receipt = match self.role {
                    EndpointRole::Primary => old.primary,
                    EndpointRole::Replica => old.replica,
                };
                (candidate, prepare, receipt)
            }
            _ => {
                return Err(invalid(
                    "formal proof installation requires original durable decision",
                ));
            }
        };
        if decision.record != candidate.candidate.record
            || decision.branch != candidate.branch
            || decision.writer_signature_hex != candidate.candidate.writer_signature_hex
            || decision.frozen != candidate.frozen
            || &local
                != match self.role {
                    EndpointRole::Primary => &decision.primary,
                    EndpointRole::Replica => &decision.replica,
                }
        {
            return Err(invalid(
                "formal proof installation exact retained original decision",
            ));
        }
        let original = if decision.branch == FormalCompletionBranchV1::Normal {
            &self.authority
        } else {
            &self.original
        };
        let recovery = (decision.branch != FormalCompletionBranchV1::Normal)
            .then_some(self.recovery.as_ref())
            .flatten();
        let verified = verify_formal_decision(&decision, original, self.parent.as_ref(), recovery)?;
        // Full proof and material are synced BEFORE the complete receipt is signed.
        self.write(
            FormalRequestStateV1::Ready {
                candidate: candidate.clone(),
                prepare: prepare.clone(),
                decision: decision.clone(),
                complete: None,
            },
            false,
            guard.as_mut(),
        )?;
        let body = verified.complete_receipt_body(self.role)?;
        let complete = FormalProofCompleteReceiptV1 {
            signature_hex: self.sign_at_checkpoint(
                guard.as_mut(),
                fencing::ProtectedEndpointSignaturePurposeV1::ProofComplete,
                formal_proof_complete_signing_bytes(&body)?,
            )?,
            body,
        };
        self.write(
            FormalRequestStateV1::Ready {
                candidate,
                prepare,
                decision,
                complete: Some(complete.clone()),
            },
            false,
            guard.as_mut(),
        )?;
        Ok(complete)
    }
    pub fn publish_qualified(
        &mut self,
        proof: FormalQualifiedCommitProofV1,
    ) -> Result<FormalHeadRefV1, FormalError> {
        let mut guard = self.guard()?;
        let request = &proof.decision.record.request_digest;
        let entry = self
            .load(request)?
            .ok_or_else(|| invalid("formal qualification local complete proof missing"))?;
        if let FormalRequestStateV1::Qualified { proof: old, .. } = &entry {
            if old == &proof {
                return Ok(FormalHeadRefV1 {
                    position: proof.decision.record.position,
                    record_id: proof.decision.record.record_id()?,
                });
            }
            return Err(FormalError::Conflict(
                "formal original qualified proof".into(),
            ));
        }
        let FormalRequestStateV1::Ready {
            candidate,
            decision,
            complete: Some(complete),
            ..
        } = entry
        else {
            return Err(invalid(
                "formal qualification requires durable ProofComplete",
            ));
        };
        if proof.decision != decision
            || &complete
                != match self.role {
                    EndpointRole::Primary => &proof.primary_complete,
                    EndpointRole::Replica => &proof.replica_complete,
                }
        {
            return Err(invalid(
                "formal qualification exact locally installed proof",
            ));
        }
        let original = if proof.decision.branch == FormalCompletionBranchV1::Normal {
            &self.authority
        } else {
            &self.original
        };
        let recovery = (proof.decision.branch != FormalCompletionBranchV1::Normal)
            .then_some(self.recovery.as_ref())
            .flatten();
        let verified = verify_formal_qualified(&proof, original, self.parent.as_ref(), recovery)?;
        self.write(
            FormalRequestStateV1::Qualified { candidate, proof },
            true,
            guard.as_mut(),
        )?;
        self.parent = Some(verified.clone());
        Ok(verified.head())
    }
}

#[path = "endpoint_business_parent.rs"]
mod business_parent;
pub use business_parent::VerifiedFormalBusinessParentV1;

#[path = "endpoint_committed_material.rs"]
mod committed_material;
pub use committed_material::VerifiedCommittedHistoricalMaterialV1;
pub(crate) use committed_material::verify_committed_historical_material;

#[path = "endpoint_native_environment.rs"]
mod native_environment;

#[path = "endpoint_archive_bounded_read.rs"]
mod archive_bounded_read;
pub use archive_bounded_read::{FormalArchiveReadOwnerV1, FormalArchiveReadWorkV1};

#[path = "endpoint_bounded_query.rs"]
mod bounded_query;
pub use bounded_query::PaidFormalRequestQueryV1;
