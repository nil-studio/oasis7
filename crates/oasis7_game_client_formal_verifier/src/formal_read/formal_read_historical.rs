//! Checkpoint V1/V2 serialization and historical cut delegation / recovery verification.
use super::*;

impl<P: FormalReadProjection> FormalReadVerifier<P> {
    pub fn checkpoint(&self) -> Result<FormalReadCheckpointV1, String> {
        if self.pending.is_some() || self.requires_v2_checkpoint {
            return Err("formal read state requires a replayed V2 checkpoint".into());
        }
        Ok(self.current.checkpoint())
    }

    pub fn checkpoint_v2(&self, origin_digest: &str) -> Result<FormalReadCheckpointV2, String> {
        self.checkpoint_v2_with_origin_qualification(
            origin_digest,
            self.origin_qualification.clone(),
        )
    }

    pub fn checkpoint_v2_with_origin_qualification(
        &self,
        origin_digest: &str,
        origin_qualification: Option<FormalReadOriginQualificationV2>,
    ) -> Result<FormalReadCheckpointV2, String> {
        if self
            .origin_checkpoint
            .digest()
            .map_err(|error| error.to_string())?
            != origin_digest
        {
            return Err("formal V2 checkpoint origin is not the configured V1 pin".into());
        }
        let steps = self.replay_history.as_ref().ok_or_else(|| {
            "HistoryUnavailable: V2 replay history exceeded retention bound".to_owned()
        })?;
        let checkpoint = FormalReadCheckpointV2 {
            schema_version: 2,
            origin: self.origin_checkpoint.clone(),
            origin_digest: origin_digest.to_owned(),
            origin_qualification,
            history: FormalReadHistoryV1 {
                schema_version: 1,
                steps: steps.clone(),
            },
            current: self.current.checkpoint(),
        };
        checkpoint.encode_hex()?;
        Ok(checkpoint)
    }

    pub fn from_fixed_checkpoint_v2(
        trust: &InitialActivationTrustV1,
        checkpoint: &FormalReadCheckpointV2,
        pinned_digest: &str,
        origin_digest: &str,
    ) -> Result<Self, String> {
        if checkpoint.digest()? != pinned_digest || checkpoint.origin_digest != origin_digest {
            return Err("externally pinned formal V2 checkpoint mismatch".into());
        }
        let mut verifier = if let Some(qualification) = &checkpoint.origin_qualification {
            // The outer V2 digest is an external pin over this complete base
            // and replay packet. The embedded V1 base is never trusted alone.
            let base = VerifiedFormalReadAnchorV1::from_fixed_pin(
                &qualification.base,
                &qualification.base_digest,
                trust,
            )
            .map_err(|error| error.to_string())?;
            let mut origin_history = Self::new(trust, base.clone())?;
            origin_history.replay_history_steps(&qualification.history.steps)?;
            if origin_history.current.checkpoint() != checkpoint.origin {
                return Err(
                    "formal V2 origin qualification replay differs from pinned origin".into(),
                );
            }
            let origin_record_id = origin_history.current.head().head().record_id.clone();
            let key = QualifiedCommitKey {
                position: qualification.origin_record.position,
                record_id: origin_record_id,
                proof_digest: qualification.qualified_proof_digest.clone(),
            };
            if !origin_history.qualified_commits.contains_key(&key) {
                if qualification.qualified_proof.decision.branch != FormalCompletionBranchV1::Normal
                {
                    return Err(
                        "HistoryUnavailable: non-Normal origin proof was not replayed".into(),
                    );
                }
                let authority = origin_history
                    .verified_authorities
                    .get(&qualification.origin_record.original_authority_id)
                    .ok_or_else(|| {
                        "HistoryUnavailable: origin Normal authority is not verified".to_owned()
                    })?;
                // A same-cut recovery can change the active authority while
                // leaving the externally pinned initial record untouched. In
                // that case the origin proof is qualified directly by the
                // exact fixed V1 base, including profile-v1 genesis records;
                // it is not being promoted from an untrusted current-head
                // projection. For any later origin, keep the stricter
                // profile-v2 historical qualification path below.
                let (anchor, commit) = if base.head().record().position == 1
                    && base.authority().definition().epoch == 1
                    && qualification.origin_record == *base.head().record()
                    && qualification.finalizing_authority_id
                        == base.head().finalizing_authority_id()
                    && origin_history.current.head().record() == base.head().record()
                {
                    let commit = verify_formal_qualified(
                        &qualification.qualified_proof,
                        base.authority(),
                        None,
                        None,
                    )
                    .map_err(|error| error.to_string())?;
                    if commit.record() != base.head().record()
                        || commit.finalizing_authority_id() != base.head().finalizing_authority_id()
                    {
                        return Err("formal V2 initial origin proof differs from fixed base".into());
                    }
                    (base.clone(), commit)
                } else {
                    let anchor = VerifiedFormalReadAnchorV1::from_verified_historical_normal_head(
                        &origin_history.current,
                        authority,
                        &qualification.qualified_proof,
                    )
                    .map_err(|error| error.to_string())?;
                    let commit = anchor.head().clone();
                    (anchor, commit)
                };
                origin_history.qualified_commits.insert(
                    key.clone(),
                    VerifiedHistoricalQualificationV1 {
                        proof: qualification.qualified_proof.clone(),
                        commit,
                        anchor,
                        recovery: None,
                        retained_context: None,
                        origin: origin_history.origin.clone(),
                    },
                );
            }
            let qualified = origin_history
                .qualified_commits
                .get(&key)
                .expect("origin qualification was replayed or seeded");
            if qualification.origin_record != *origin_history.current.head().record()
                || qualification.finalizing_authority_id
                    != origin_history.current.head().finalizing_authority_id()
                || qualified.commit.record() != &qualification.origin_record
                || qualified.commit.finalizing_authority_id()
                    != qualification.finalizing_authority_id
                || qualified.proof != qualification.qualified_proof
            {
                return Err("formal V2 origin qualification body/finalizer mismatch".into());
            }
            let mut verifier = Self::new(trust, origin_history.current.clone())?;
            verifier.pending = origin_history.pending.clone();
            verifier.pending_retained_context = origin_history.pending_retained_context.clone();
            verifier.last_recovery = origin_history.last_recovery.clone();
            verifier.history = origin_history.history.clone();
            verifier.proved_commits = origin_history.proved_commits.clone();
            verifier.qualified_commits = origin_history.qualified_commits.clone();
            let verifier_origin = verifier.origin.clone();
            for qualified in verifier.qualified_commits.values_mut() {
                qualified.origin = verifier_origin.clone();
            }
            verifier.verified_authorities = origin_history.verified_authorities.clone();
            verifier.verified_recovery_contexts = origin_history.verified_recovery_contexts.clone();
            verifier.requires_v2_checkpoint = origin_history.requires_v2_checkpoint;
            verifier.origin_checkpoint = checkpoint.origin.clone();
            verifier.origin_qualification = Some(qualification.clone());
            verifier
        } else {
            let origin = VerifiedFormalReadAnchorV1::from_fixed_pin(
                &checkpoint.origin,
                origin_digest,
                trust,
            )
            .map_err(|error| error.to_string())?;
            Self::new(trust, origin)?
        };
        verifier.replay_history_steps(&checkpoint.history.steps)?;
        if verifier.current.checkpoint() != checkpoint.current {
            return Err("formal V2 replay differs from pinned current head".into());
        }
        Ok(verifier)
    }

    /// Fixed historical reads use only a locally retained verified head. They
    /// never rewind the current cache or silently adopt a response checkpoint.
    pub fn fixed_anchor_ref(&self, commit: &CommitRef) -> Result<FormalReadAnchorRefV1, String> {
        let anchor = self
            .history
            .get(&commit.position)
            .filter(|anchor| anchor.head().head().record_id == commit.execution_block_hash)
            .ok_or_else(|| {
                "HistoryUnavailable: fixed formal head is outside verified cache".to_owned()
            })?;
        Ok(FormalReadAnchorRefV1 {
            position: commit.position,
            record_id: commit.execution_block_hash.clone(),
            active_authority_id: anchor
                .authority()
                .authority_id()
                .map_err(|error| error.to_string())?,
        })
    }

    /// Independently verify the *original* complete Qualified recovery cut
    /// against the exact signed proof already accepted in historical replay.
    /// The independent digest must come from the caller's trusted archive or
    /// checkpoint, not from the proof or the current untrusted response.
    ///
    /// This returns read-only historical proof evidence: it neither restores
    /// an active owner nor grants an endpoint, writer, or current authority.
    pub fn verify_original_recovery_historical_cut(
        &self,
        proof: &FormalQualifiedCommitProofV1,
        independent_proof_digest: &str,
    ) -> Result<VerifiedRecoveryPlanLegacyCutV1, String> {
        let digest = formal_qualified_proof_digest(proof).map_err(|error| error.to_string())?;
        if digest != independent_proof_digest {
            return Err("historical recovery Qualified proof differs from independent pin".into());
        }
        let record = &proof.decision.record;
        let record_id = record.record_id().map_err(|error| error.to_string())?;
        let key = QualifiedCommitKey {
            position: record.position,
            record_id,
            proof_digest: digest,
        };
        let accepted = self.qualified_commits.get(&key).ok_or_else(|| {
            "HistoryUnavailable: historical recovery Qualified proof not replayed".to_owned()
        })?;
        if accepted.proof != *proof
            || accepted.origin != self.origin
            || accepted.commit.record() != record
            || accepted.anchor.head().record() != record
            || accepted.anchor.head().record().world != self.current.head().record().world
            || accepted.commit.record().position > self.current.head().record().position
        {
            return Err("historical recovery cut differs from verified reader lineage".into());
        }
        let recovery = accepted
            .recovery
            .as_ref()
            .ok_or("historical Qualified proof lacks an original verified recovery")?;
        let original_parent = self
            .verified_recovery_contexts
            .iter()
            .find(|(remembered, _)| {
                remembered.certificate_digest() == recovery.certificate_digest()
                    && remembered.body() == recovery.body()
            })
            .map(|(_, predecessor)| predecessor)
            .ok_or("HistoryUnavailable: historical recovery predecessor not replayed")?;
        let checked = VerifiedRecoveryPlanLegacyCutV1::verify(proof, recovery, original_parent)
            .map_err(|error| error.to_string())?;
        if checked.proof_digest() != independent_proof_digest
            || checked.cut().head() != accepted.commit.head()
            || checked.cut().record() != accepted.commit.record()
        {
            return Err("historical recovery cut does not match signed replay".into());
        }
        Ok(checked)
    }

    /// Verify an old view through a current-root inclusion fact in an isolated
    /// verifier. The ordinary current cache is never replaced or rewound.
    pub fn verify_committed_historical_view(
        &self,
        historical: &VerifiedHistoricalCutInclusionV2,
        response: &ReadWorldViewResponse<P>,
        request: &ReadWorldViewRequest,
        reader_public_key: &str,
    ) -> Result<VerifiedFormalProjectionV1<P>, String> {
        if self.pending.is_some()
            || request.scope_id != "public"
            || request.fixed_commit.is_some()
            || request.min_commit.is_some()
        {
            return Err("historical delegation requires completed current/public read".into());
        }
        if historical.delegating_head() != &self.current.head().head() {
            return Err("historical cut inclusion is not under the exact current head".into());
        }
        let cut = historical.cut();
        let record = &cut.parent_record;
        let record_id = record.record_id().map_err(|error| error.to_string())?;
        let proof_digest = formal_qualified_proof_digest(&cut.parent_qualified)
            .map_err(|error| error.to_string())?;
        let key = QualifiedCommitKey {
            position: record.position,
            record_id: record_id.clone(),
            proof_digest,
        };
        let anchor = if let Some(qualification) = self.qualified_commits.get(&key) {
            if qualification.proof != cut.parent_qualified
                || qualification.commit.record() != record
                || qualification.commit.head().record_id != record_id
                || qualification.anchor.head().record() != qualification.commit.record()
                || qualification.anchor.head().finalizing_authority_id()
                    != qualification.commit.finalizing_authority_id()
                || qualification.origin != self.origin
                || qualification.anchor.head().record().world != self.current.head().record().world
                || qualification.anchor.head().record().position
                    >= self.current.head().record().position
                || (qualification.proof.decision.branch != FormalCompletionBranchV1::Normal
                    && qualification.recovery.is_none())
                || qualification.recovery.as_ref().is_some_and(|recovery| {
                    recovery.body().schema_version == 2 && qualification.retained_context.is_none()
                })
            {
                return Err(
                    "historical qualification differs from retained verified lineage".into(),
                );
            }
            qualification.anchor.clone()
        } else if cut.parent_qualified.decision.branch == FormalCompletionBranchV1::Normal {
            let authority = self
                .verified_authorities
                .get(&record.original_authority_id)
                .ok_or_else(|| {
                    "HistoryUnavailable: historical Normal authority is outside verified lineage"
                        .to_owned()
                })?;
            let committed = historical
                .qualify_normal_with_verified_authority(&self.current, authority)
                .map_err(|error| error.to_string())?;
            VerifiedFormalReadAnchorV1::from_committed_historical_cut_with_verified_authority(
                &self.current,
                &committed,
            )
            .map_err(|error| error.to_string())?
        } else {
            let contexts: Vec<_> = self
                .verified_recovery_contexts
                .iter()
                .map(|(recovery, predecessor)| (recovery, predecessor))
                .collect();
            let committed = historical
                .qualify_with_verified_recovery_contexts(&self.current, &contexts)
                .map_err(|error| error.to_string())?;
            VerifiedFormalReadAnchorV1::from_committed_historical_recovery_cut(
                &self.current,
                &committed,
            )
            .map_err(|error| error.to_string())?
        };
        let expected_old_anchor = FormalReadAnchorRefV1 {
            position: record.position,
            record_id,
            active_authority_id: anchor
                .authority()
                .authority_id()
                .map_err(|error| error.to_string())?,
        };
        if request.formal_anchor.as_ref() != Some(&expected_old_anchor)
            || request.world.world_id != record.world.world_id
            || request.world.genesis_digest != record.world.genesis_digest
        {
            return Err("historical request differs from locally qualified public anchor".into());
        }
        let sidecar = response
            .formal_proof
            .as_ref()
            .ok_or("historical projection proof missing")?;
        if response.version.commit.position != anchor.head().record().position
            || response.version.commit.execution_block_hash != anchor.head().head().record_id
            || !FormalReadHistoryV1::decode_hex(&sidecar.history_cbor_hex)?
                .steps
                .is_empty()
        {
            return Err("historical projection differs from exact delegated cut".into());
        }
        let mut isolated = self.clone();
        isolated.current = anchor.clone();
        isolated.history.clear();
        isolated
            .history
            .insert(anchor.head().record().position, anchor);
        isolated.proved_commits.clear();
        isolated.qualified_commits.clear();
        isolated.verify_view(response, request, reader_public_key)
    }
}
