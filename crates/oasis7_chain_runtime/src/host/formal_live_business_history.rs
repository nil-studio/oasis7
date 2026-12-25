//! Permanent result lookup with current-root delegation of the original cut.
use super::*;
use oasis7_client_api::world_service::*;
use oasis7_distfs::controlled_authority::formal::{
    VerifiedHistoricalCutInclusionV2, business_material::FormalBusinessResultEnvelopeV1,
};
use oasis7_world_service::formal_result::{
    FormalBusinessResultPublication, FormalBusinessResultTreeV1,
    FormalHistoricalBusinessPublicationV1,
};
use std::path::Path;

#[path = "formal_live_business_read_source.rs"]
mod read_source;
use read_source::with_typed_business_source;

#[derive(PartialEq, Eq)]
struct PrewarmAnchorBinding {
    checkpoint: FormalReadCheckpointV1,
    // Checkpoints deliberately do not serialize every opaque authority field,
    // including the healthy durable-set activation digest.
    authority_context: String,
}

impl PrewarmAnchorBinding {
    fn new(anchor: &VerifiedFormalReadAnchorV1) -> Result<Self, String> {
        Ok(Self {
            checkpoint: anchor.checkpoint(),
            authority_context: anchor
                .authority()
                .context_digest()
                .map_err(|error| error.to_string())?,
        })
    }
}

/// A single-use byte-cache receipt, never a persisted checkpoint or a read
/// capability. Only a complete C0 replay followed by successful staged-cache
/// installation constructs this value. The scope retains the exact immutable
/// resolver configuration, and the Arc retains the cache that received bytes.
pub(crate) struct VerifiedBusinessPrewarmReceipt {
    scope: Arc<()>,
    reader: Arc<dyn BusinessIndexNodeReader + Send + Sync>,
    external_origin: PrewarmAnchorBinding,
    trusted: PrewarmAnchorBinding,
    active_context: String,
    target: PrewarmAnchorBinding,
}

impl VerifiedBusinessPrewarmReceipt {
    fn from_completed(
        resolver: &NativeHistoryResolver,
        target: &VerifiedFormalReadAnchorV1,
        reader: &dyn BusinessIndexNodeReader,
    ) -> Result<Option<Self>, String> {
        if !std::ptr::addr_eq(resolver.business_reader.as_ref(), reader) {
            return Ok(None);
        }
        Ok(Some(Self {
            scope: Arc::clone(&resolver.prewarm_scope),
            reader: Arc::clone(&resolver.business_reader),
            external_origin: PrewarmAnchorBinding::new(&resolver.external_origin)?,
            trusted: PrewarmAnchorBinding::new(&resolver.trusted)?,
            active_context: resolver
                .active
                .context_digest()
                .map_err(|error| error.to_string())?,
            target: PrewarmAnchorBinding::new(target)?,
        }))
    }

    fn matches(
        &self,
        resolver: &NativeHistoryResolver,
        target: &VerifiedFormalReadAnchorV1,
        reader: &dyn BusinessIndexNodeReader,
    ) -> Result<bool, String> {
        Ok(Arc::ptr_eq(&self.scope, &resolver.prewarm_scope)
            && std::ptr::addr_eq(self.reader.as_ref(), reader)
            && std::ptr::addr_eq(resolver.business_reader.as_ref(), reader)
            && self.external_origin == PrewarmAnchorBinding::new(&resolver.external_origin)?
            && self.trusted == PrewarmAnchorBinding::new(&resolver.trusted)?
            && self.active_context
                == resolver
                    .active
                    .context_digest()
                    .map_err(|error| error.to_string())?
            && self.target == PrewarmAnchorBinding::new(target)?)
    }
}

#[cfg(test)]
use self::tests::LookupTiming;
#[cfg(test)]
use oasis7_distfs::controlled_authority::formal::business_index::{
    BusinessIndexNodeV1, BusinessIndexNodeWriteV1,
};

fn tree(material: &ClosedRecord) -> Result<FormalBusinessResultTreeV1, String> {
    let envelope: FormalBusinessResultEnvelopeV1 =
        decode_role(material, ArtifactRole::Result).map_err(|e| e.to_string())?;
    FormalBusinessResultTreeV1::decode_cbor(&envelope.tree_descriptor_cbor)
}

/// Replay local publications from the configured external pin and seed only
/// the bounded content-addressed suffix whose proofs advanced opaque anchors.
/// Missing local history merely skips this cache optimization; malformed local
/// material aborts construction before any staged bytes are installed.
pub(super) fn prewarm_qualified_history(
    resolver: &NativeHistoryResolver,
    target: &VerifiedFormalReadAnchorV1,
    reader: &dyn BusinessIndexNodeReader,
) -> Result<(), String> {
    let target_ref = FormalReadAnchorRefV1 {
        position: target.head().record().position,
        record_id: target.head().head().record_id.clone(),
        active_authority_id: target
            .authority()
            .authority_id()
            .map_err(|error| error.to_string())?,
    };
    prewarm_history_from_origin(resolver, &target_ref, Some(target), false, reader).map(|_| ())
}

pub(super) fn prewarm_qualified_history_after_hint(
    resolver: &NativeHistoryResolver,
    target: &VerifiedFormalReadAnchorV1,
    reader: &dyn BusinessIndexNodeReader,
    receipt: Option<VerifiedBusinessPrewarmReceipt>,
) -> Result<bool, String> {
    if let Some(receipt) = receipt
        && receipt.matches(resolver, target, reader)?
    {
        return Ok(true);
    }
    prewarm_qualified_history(resolver, target, reader)?;
    Ok(false)
}

/// Use matching fresh protected replica heads only to locate a possible cache
/// suffix. The only authority is still a replay from the configured external
/// C0 anchor. A missing/mismatching target skips this optional optimization;
/// invalid proof or local closure bytes remain fatal.
pub(super) fn prewarm_qualified_history_hint(
    resolver: &NativeHistoryResolver,
    hint: &FormalReadAnchorRefV1,
    reader: &dyn BusinessIndexNodeReader,
) -> Result<Option<VerifiedBusinessPrewarmReceipt>, String> {
    if resolver.active.definition().profile_version != 2
        || hint.position < resolver.external_origin.head().record().position
    {
        return Ok(None);
    }
    match prewarm_history_from_origin(resolver, hint, None, true, reader)? {
        Some(target) => VerifiedBusinessPrewarmReceipt::from_completed(resolver, &target, reader),
        None => Ok(None),
    }
}

fn prewarm_history_from_origin(
    resolver: &NativeHistoryResolver,
    target_ref: &FormalReadAnchorRefV1,
    exact_target: Option<&VerifiedFormalReadAnchorV1>,
    is_head_hint: bool,
    reader: &dyn BusinessIndexNodeReader,
) -> Result<Option<VerifiedFormalReadAnchorV1>, String> {
    if resolver
        .external_origin
        .authority()
        .definition()
        .profile_version
        != 2
    {
        return Ok(None);
    }
    let deadline = std::time::Instant::now()
        .checked_add(resolver.timeout)
        .ok_or("HistoryUnavailable: prewarm deadline overflow")?;
    let mut staged = StartupBusinessNodeStage::default();
    let mut proof_pages =
        open_optional_origin_proof_pages(resolver.origin_history_directory.as_deref())?;
    let replayed = resolver.replay_exact_origin_for_prewarm(
        target_ref,
        if is_head_hint {
            super::ReplayTargetPolicy::ProtectedHeadHint
        } else {
            super::ReplayTargetPolicy::Exact
        },
        deadline,
        |_, position, _, _| {
            if let Some((candidate, proof)) =
                super::super::execution_bridge::formal_writer::read_published_candidate_at(
                    &resolver.writer_directory,
                    position,
                )
                .map_err(|error| super::ReplayFailure::Invalid(FormalReadError::Internal(error)))?
            {
                return Ok(super::ReplayStepProof {
                    proof,
                    candidate: Some(candidate),
                });
            }
            let Some(proof) = proof_pages
                .as_mut()
                .map(|pages| pages.proof_at(position))
                .transpose()?
                .flatten()
            else {
                return Err(super::ReplayFailure::LocalPublicationMissing);
            };
            Ok(super::ReplayStepProof {
                proof,
                candidate: None,
            })
        },
        |predecessor, anchor, proof, candidate| {
            if let Some(candidate) = candidate {
                stage_verified_publication(&mut staged, predecessor, anchor, proof, candidate)
                    .map_err(|error| {
                        super::ReplayFailure::Invalid(FormalReadError::Integrity(error))
                    })?;
            }
            Ok(())
        },
    );
    finish_prewarm_result(
        replayed,
        staged,
        exact_target.map(VerifiedFormalReadAnchorV1::checkpoint),
        is_head_hint,
        |anchor| replayed_context_matches_hint(resolver, anchor, target_ref),
        deadline,
        reader,
    )
}

fn open_optional_origin_proof_pages(
    directory: Option<&Path>,
) -> Result<Option<OriginHistoryProofPages>, String> {
    let Some(directory) = directory else {
        return Ok(None);
    };
    match std::fs::symlink_metadata(directory) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!(
            "HistoryUnavailable: origin proof directory metadata: {error}"
        )),
        Ok(_) => OriginHistoryProofPages::open(directory).map(Some),
    }
}

fn finish_prewarm_result(
    replayed: Result<super::ReplayedHistoryCut, super::ReplayFailure>,
    staged: StartupBusinessNodeStage,
    exact_checkpoint: Option<oasis7_distfs::controlled_authority::formal::FormalReadCheckpointV1>,
    is_head_hint: bool,
    context_matches_hint: impl FnOnce(&VerifiedFormalReadAnchorV1) -> Result<bool, String>,
    deadline: std::time::Instant,
    reader: &dyn BusinessIndexNodeReader,
) -> Result<Option<VerifiedFormalReadAnchorV1>, String> {
    let replayed = match replayed {
        Ok(replayed) => replayed,
        Err(
            super::ReplayFailure::LocalPublicationMissing | super::ReplayFailure::DeadlineExceeded,
        ) => return Ok(None),
        Err(super::ReplayFailure::TargetMismatch) if is_head_hint => return Ok(None),
        Err(super::ReplayFailure::UnqualifiedPendingRecoveryTarget(expected)) => {
            if is_head_hint || exact_checkpoint.as_ref() == Some(expected.as_ref()) {
                return Ok(None);
            }
            return Err(
                "HistoryUnavailable: pending recovery context differs from exact writer anchor"
                    .into(),
            );
        }
        Err(super::ReplayFailure::Invalid(error)) => return Err(error.to_string()),
        Err(super::ReplayFailure::TargetMismatch) => {
            return Err("HistoryUnavailable: exact writer anchor differs from replay".into());
        }
    };
    if let Some(target_checkpoint) = exact_checkpoint {
        if replayed.anchor.checkpoint() != target_checkpoint {
            return Err(
                "HistoryUnavailable: prewarm replay differs from exact writer anchor".into(),
            );
        }
    } else if !context_matches_hint(&replayed.anchor)? {
        return Ok(None);
    }
    if std::time::Instant::now() >= deadline {
        return Ok(None);
    }

    // The staging map is bounded throughout replay. Install only after every
    // local proof and material item validated and the final checkpoint matched.
    for write in staged.into_writes() {
        reader
            .cache_content_node(&write.digest, &write.bytes)
            .map_err(|error| {
                format!("HistoryUnavailable: cache verified business node: {error}")
            })?;
    }
    if std::time::Instant::now() >= deadline {
        return Ok(None);
    }
    Ok(Some(replayed.anchor))
}

fn replayed_context_matches_hint(
    resolver: &NativeHistoryResolver,
    replayed: &VerifiedFormalReadAnchorV1,
    hint: &FormalReadAnchorRefV1,
) -> Result<bool, String> {
    let actual_authority_id = replayed
        .authority()
        .authority_id()
        .map_err(|error| error.to_string())?;
    Ok(replayed.head().record().position == hint.position
        && replayed.head().head().record_id == hint.record_id
        && actual_authority_id == hint.active_authority_id
        && replayed.head().record().world == resolver.external_origin.head().record().world
        && replayed.authority().definition() == resolver.active.definition()
        && replayed.authority().policy() == resolver.active.policy()
        && replayed.authority().activation_ref() == resolver.active.activation_ref()
        && replayed.initial_certificate() == resolver.external_origin.initial_certificate())
}

#[cfg(test)]
#[path = "formal_live_business_history_tests.rs"]
mod tests;

#[path = "formal_live_business_history_staging.rs"]
mod staging;
pub(super) use staging::OriginHistoryProofPages;
use staging::{
    StartupBusinessNodeStage, material_for_target, seed_published_business_nodes_for_cut,
    stage_verified_publication,
};
/// Failure-only diagnostic path for crash acceptance. It independently
/// restores the supplied commit through native primary/replica verification;
/// production lookup uses `result` with the exact publication already selected
/// by the signed-view path.
#[cfg(test)]
pub(super) fn result_from_commit(
    resolver: &NativeHistoryResolver,
    cut: &CommitRef,
    correlation: &RequestCorrelation,
    scope: &str,
    reader: &str,
) -> Result<Option<(FormalBusinessResultProofV1, Option<String>)>, FormalReadError> {
    let restored = resolver.restore(cut.position, Some(&cut.execution_block_hash))?;
    let anchor = resolver.anchor_for(&restored)?;
    let world = resolver.world_for(&anchor, restored.material())?;
    result(
        resolver,
        FormalReadPublication::new(anchor, world)?,
        correlation,
        scope,
        reader,
    )
}

fn historical_recovery_permission_index<'a>(
    proof: &FormalQualifiedCommitProofV1,
    permission_digests: impl Iterator<Item = &'a str>,
) -> Result<Option<usize>, FormalReadError> {
    let primary = proof
        .decision
        .primary
        .body
        .recovery_certificate_digest
        .as_deref();
    let replica = proof
        .decision
        .replica
        .body
        .recovery_certificate_digest
        .as_deref();
    if proof.decision.branch == FormalCompletionBranchV1::Normal {
        if primary.is_some() || replica.is_some() {
            return Err(FormalReadError::Integrity(
                "HistoryUnavailable: Normal historical proof has recovery receipts".into(),
            ));
        }
        return Ok(None);
    }
    let digest = primary
        .filter(|digest| Some(*digest) == replica)
        .ok_or_else(|| {
            FormalReadError::Integrity(
                "HistoryUnavailable: historical recovery receipt digests differ or are absent"
                    .into(),
            )
        })?;
    let mut matches = permission_digests
        .enumerate()
        .filter(|(_, candidate)| *candidate == digest);
    let index = matches.next().map(|(index, _)| index).ok_or_else(|| {
        FormalReadError::Integrity(
            "HistoryUnavailable: historical recovery permission is missing".into(),
        )
    })?;
    if matches.next().is_some() {
        return Err(FormalReadError::Integrity(
            "HistoryUnavailable: historical recovery permission is ambiguous".into(),
        ));
    }
    Ok(Some(index))
}

pub(super) fn result(
    resolver: &NativeHistoryResolver,
    target: FormalReadPublication,
    correlation: &RequestCorrelation,
    scope: &str,
    reader: &str,
) -> Result<Option<(FormalBusinessResultProofV1, Option<String>)>, FormalReadError> {
    #[cfg(test)]
    let timing = LookupTiming::new();
    let (anchor, world) = target.into_verified_cut();
    #[cfg(test)]
    let stage = timing.enter("current_material");
    let current_material = material_for_target(resolver, &anchor)?;
    #[cfg(test)]
    timing.finish("current_material", stage);

    #[cfg(test)]
    let stage = timing.enter("current_result_proof");
    let publication = FormalBusinessResultPublication::new(
        anchor.clone(),
        world,
        tree(&current_material).map_err(FormalReadError::Integrity)?,
    )
    .map_err(FormalReadError::Integrity)?;
    let Some(current_proof) = with_typed_business_source(resolver, |source| {
        publication.proof_for_if_present(correlation, scope, reader, source)
    })?
    else {
        #[cfg(test)]
        timing.finish("current_result_proof", stage);
        return Ok(None);
    };
    #[cfg(test)]
    timing.finish("current_result_proof", stage);
    let position = current_proof.outcome.first_formal_position;
    if position == anchor.head().record().position {
        return Ok(Some((current_proof, None)));
    }

    #[cfg(test)]
    let stage = timing.enter("current_root_inclusion");
    let inclusion = with_typed_business_source(resolver, |source| {
        publication
            .tree()
            .historical_cut_inclusion(&anchor.head().record().world, position, source)
    })?;
    let included = VerifiedHistoricalCutInclusionV2::verify(
        &anchor,
        publication.tree().index_root(),
        &inclusion,
        position,
    )
    .map_err(FormalReadError::from)?;
    #[cfg(test)]
    timing.finish("current_root_inclusion", stage);

    #[cfg(test)]
    let stage = timing.enter("historical_cut_qualification");
    let historical = if included
        .cut()
        .parent_qualified
        .decision
        .primary
        .body
        .recovery_certificate_digest
        .is_some()
    {
        included
            .qualify_with_verified_recovery_lineage(&anchor, &resolver.permissions)
            .map_err(FormalReadError::from)?
    } else {
        let historical_authority = resolver
            .authority_for_record(&included.cut().parent_record)
            .ok_or_else(|| {
                FormalReadError::Integrity(
                    "HistoryUnavailable: historical Normal authority is outside verified lineage"
                        .into(),
                )
            })?;
        included
            .qualify_normal_with_verified_authority(&anchor, historical_authority)
            .map_err(FormalReadError::from)?
    };
    #[cfg(test)]
    timing.finish("historical_cut_qualification", stage);

    #[cfg(test)]
    let stage = timing.enter("historical_anchor_and_local_seed");
    let old_anchor = if historical
        .proof()
        .decision
        .primary
        .body
        .recovery_certificate_digest
        .is_some()
    {
        VerifiedFormalReadAnchorV1::from_committed_historical_recovery_cut(&anchor, &historical)
    } else {
        VerifiedFormalReadAnchorV1::from_committed_historical_cut_with_verified_authority(
            &anchor,
            &historical,
        )
    }
    .map_err(FormalReadError::from)?;
    seed_published_business_nodes_for_cut(resolver, &historical, &old_anchor)?;
    #[cfg(test)]
    timing.finish("historical_anchor_and_local_seed", stage);

    let recovery_index = historical_recovery_permission_index(
        historical.proof(),
        resolver
            .permissions
            .iter()
            .map(|permission| permission.recovery().certificate_digest()),
    )?;
    let recovery = recovery_index.map(|index| &resolver.permissions[index]);
    let original = recovery.map_or(historical.authority(), |permission| {
        permission.original_authority()
    });
    let restore = |address, role| -> Result<_, FormalReadError> {
        // Retain the current publication as the transport floor. NativeAt only
        // selects the already qualified old cut; it cannot mint a new anchor.
        let restored = RemoteFormalEndpoint::new(
            address,
            resolver.timeout,
            anchor.authority().clone(),
            role,
            resolver.authentication.clone(),
            anchor.head().head(),
        )
        .map_err(FormalReadError::from)?
        .restore_native_at_cached(
            &historical.commit().head(),
            historical.authority(),
            original,
            recovery.map(|permission| permission.recovery()),
            resolver,
        )
        .map_err(FormalReadError::from)?;
        if restored.minimum() != &anchor.head().head()
            || restored.commit().record() != historical.commit().record()
            || restored.commit().head() != historical.commit().head()
            || restored.commit().finalizing_authority_id()
                != historical.commit().finalizing_authority_id()
            || restored.commit().record() != old_anchor.head().record()
            || restored.commit().head() != old_anchor.head().head()
            || restored.commit().finalizing_authority_id()
                != old_anchor.head().finalizing_authority_id()
            || restored.proof() != historical.proof()
            || restored
                .authority()
                .context_digest()
                .map_err(FormalReadError::from)?
                != old_anchor
                    .authority()
                    .context_digest()
                    .map_err(FormalReadError::from)?
        {
            return Err(FormalReadError::Integrity("HistoryUnavailable: native original material differs from the qualified historical cut".into()));
        }
        Ok(restored)
    };
    #[cfg(test)]
    let stage = timing.enter("primary_protected_restore");
    let primary = restore(resolver.addresses[0], EndpointRole::Primary)?;
    #[cfg(test)]
    timing.finish("primary_protected_restore", stage);

    #[cfg(test)]
    let stage = timing.enter("replica_protected_restore");
    let replica = restore(resolver.addresses[1], EndpointRole::Replica)?;
    #[cfg(test)]
    timing.finish("replica_protected_restore", stage);
    if primary.candidate() != replica.candidate() || primary.proof() != replica.proof() {
        return Err(FormalReadError::Integrity(
            "OutcomeUnknown: original result replicas disagree".into(),
        ));
    }

    #[cfg(test)]
    let stage = timing.enter("original_result_and_proofs");
    let old_world = resolver.world_for(&old_anchor, primary.material())?;
    let original = FormalBusinessResultPublication::new(
        old_anchor.clone(),
        old_world.clone(),
        tree(primary.material()).map_err(FormalReadError::Integrity)?,
    )
    .map_err(FormalReadError::Integrity)?;
    let (current_proof, original_proof) = with_typed_business_source(resolver, |source| {
        publication.proofs_for_committed_history(
            &original,
            &historical,
            correlation,
            scope,
            reader,
            source,
        )
    })?;
    #[cfg(test)]
    timing.finish("original_result_and_proofs", stage);

    #[cfg(test)]
    let stage = timing.enter("historical_view_and_encode");
    let request = ReadWorldViewRequest {
        observation_nonce: Some("07".repeat(32)),
        contract_version: WORLD_SERVICE_CONTRACT_VERSION,
        world: correlation.key.world.clone(),
        scope_id: "public".into(),
        min_commit: None,
        fixed_commit: None,
        deadline_unix_ms: None,
        formal_anchor: Some(FormalReadAnchorRefV1 {
            position,
            record_id: old_anchor.head().head().record_id,
            active_authority_id: old_anchor
                .authority()
                .authority_id()
                .map_err(FormalReadError::from)?,
        }),
    };
    let view =
        FormalReadPublication::new(old_anchor, old_world)?.view_at_own_anchor(&request, reader)?;
    let encoded = FormalHistoricalBusinessPublicationV1 {
        schema_version: 2,
        current_index_root: publication.tree().index_root().clone(),
        cut_inclusion: inclusion,
        current_result: current_proof,
        original_request: request,
        original_view: view,
    }
    .encode_hex()
    .map_err(FormalReadError::Integrity)?;
    #[cfg(test)]
    timing.finish("historical_view_and_encode", stage);
    Ok(Some((original_proof, Some(encoded))))
}
