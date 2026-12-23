//! Exact publication closure recovery after typed history replay.
use super::replay::ReplayedHistoryCut;
use super::replay::{decode_journal_role, decode_snapshot_role};
use super::*;

impl NativeHistoryResolver {
    pub(super) fn restore_exact_history_cut(
        &self,
        replayed: &ReplayedHistoryCut,
        deadline: Instant,
    ) -> Result<VerifiedNativeHistoricalRestoreV1, FormalReadError> {
        let record = replayed.anchor.head().record();
        let historical_authority = self.authority_for_record(record).ok_or_else(|| {
            FormalReadError::HistoryUnavailable(
                "HistoryUnavailable: exact origin authority is not in verified lineage".into(),
            )
        })?;
        if historical_authority
            .authority_id()
            .map_err(FormalReadError::from)?
            != record.original_authority_id
            || historical_authority.definition().epoch != record.original_epoch
        {
            return Err(FormalReadError::Integrity(
                "HistoryUnavailable: exact origin record authority binding differs".into(),
            ));
        }
        if replayed.target_proof.as_ref().is_some_and(|proof| {
            proof.decision.record != *record
                || proof
                    .decision
                    .record
                    .record_id()
                    .map(|id| id != replayed.anchor.head().head().record_id)
                    .unwrap_or(true)
        }) {
            return Err(FormalReadError::Integrity(
                "HistoryUnavailable: replayed origin proof differs from exact cut".into(),
            ));
        }
        let permission = replayed
            .target_recovery
            .map(|index| &self.permissions[index]);
        let recovery = permission.map(|p| p.recovery().clone());
        if replayed
            .target_proof
            .as_ref()
            .is_some_and(|proof| proof.decision.branch != FormalCompletionBranchV1::Normal)
            && recovery.is_none()
        {
            return Err(FormalReadError::Integrity(
                "HistoryUnavailable: exact origin completion lacks recovery context".into(),
            ));
        }
        let original = permission.map_or(historical_authority, |p| p.original_authority());
        let target = FormalHeadRefV1 {
            position: record.position,
            record_id: replayed.anchor.head().head().record_id.clone(),
        };
        let restored = self.restore_native_position(
            target.position,
            Some(&target.record_id),
            historical_authority,
            original,
            recovery,
            deadline,
        )?;
        if restored.commit().record() != record
            || restored.commit().finalizing_authority_id()
                != replayed.anchor.head().finalizing_authority_id()
            || replayed
                .target_proof
                .as_ref()
                .is_some_and(|proof| restored.proof() != proof)
        {
            return Err(FormalReadError::Integrity(
                "HistoryUnavailable: native full closure differs from replayed exact cut".into(),
            ));
        }
        Ok(restored)
    }

    pub(super) fn publication_from_replayed_cut(
        &self,
        replayed: ReplayedHistoryCut,
        deadline: Instant,
    ) -> Result<FormalReadPublication, FormalReadError> {
        let material = self.governance_material_at(
            &replayed.anchor,
            replayed.target_proof.as_ref(),
            deadline,
        )?;
        let world = self.world_for(&replayed.anchor, &material)?;
        if Instant::now() >= deadline {
            return Err(FormalReadError::HistoryUnavailable(
                "HistoryUnavailable: exact publication restore deadline exceeded".into(),
            ));
        }
        FormalReadPublication::new(replayed.anchor, world)
    }

    pub(super) fn restore_native_position(
        &self,
        position: u64,
        expected_record_id: Option<&str>,
        historical_authority: &VerifiedAuthorityV1,
        original: &VerifiedAuthorityV1,
        recovery: Option<oasis7_distfs::controlled_authority::formal::VerifiedRecovery>,
        deadline: Instant,
    ) -> Result<VerifiedNativeHistoricalRestoreV1, FormalReadError> {
        if Instant::now() >= deadline {
            return Err(FormalReadError::HistoryUnavailable(
                "HistoryUnavailable: native restore deadline exceeded".into(),
            ));
        }
        let minimum = self.external_origin.head().head().clone();
        let restore = |address, role| {
            let mut endpoint = RemoteFormalEndpoint::new(
                address,
                self.timeout,
                self.active.clone(),
                role,
                self.authentication.clone(),
                minimum.clone(),
            )
            .map_err(FormalReadError::from)?;
            endpoint.set_operation_deadline(deadline);
            let restored = if let Some(record_id) = expected_record_id {
                endpoint.restore_native_at_cached(
                    &FormalHeadRefV1 {
                        position,
                        record_id: record_id.to_owned(),
                    },
                    historical_authority,
                    original,
                    recovery.as_ref(),
                    &*self.business_reader,
                )
            } else {
                endpoint.locate_native_position_cached(
                    position,
                    historical_authority,
                    original,
                    recovery.as_ref(),
                    &*self.business_reader,
                )
            }
            .map_err(FormalReadError::from)?;
            if Instant::now() >= deadline {
                return Err(FormalReadError::HistoryUnavailable(
                    "HistoryUnavailable: native restore deadline exceeded".into(),
                ));
            }
            Ok::<_, FormalReadError>(restored)
        };
        let primary = restore(self.addresses[0], EndpointRole::Primary)?;
        let replica = restore(self.addresses[1], EndpointRole::Replica)?;
        if primary.commit().record() != replica.commit().record()
            || primary.candidate() != replica.candidate()
            || primary.proof() != replica.proof()
            || primary.commit().record().position != position
            || primary.minimum() != &minimum
            || replica.minimum() != &minimum
        {
            return Err(FormalReadError::Integrity(
                "OutcomeUnknown: native historical replicas disagree at exact cut".into(),
            ));
        }
        Ok(primary)
    }

    pub(super) fn authority_for_record(
        &self,
        record: &oasis7_distfs::controlled_authority::formal::CanonicalRecordV1,
    ) -> Option<&VerifiedAuthorityV1> {
        if self
            .external_origin
            .authority()
            .authority_id()
            .ok()
            .as_deref()
            == Some(record.original_authority_id.as_str())
        {
            return Some(self.external_origin.authority());
        }
        for permission in &self.permissions {
            let recovery = permission.recovery();
            for authority in [
                permission.original_authority(),
                recovery.predecessor(),
                recovery.successor(),
            ] {
                if authority.authority_id().ok().as_deref()
                    == Some(record.original_authority_id.as_str())
                {
                    return Some(authority);
                }
            }
        }
        (self.active.authority_id().ok().as_deref() == Some(record.original_authority_id.as_str()))
            .then_some(&self.active)
    }

    pub(super) fn restore(
        &self,
        position: u64,
        expected: Option<&str>,
    ) -> Result<VerifiedNativeHistoricalRestoreV1, FormalReadError> {
        self.restore_before(position, expected, Instant::now() + self.timeout)
    }
    pub(super) fn restore_before(
        &self,
        position: u64,
        expected: Option<&str>,
        deadline: Instant,
    ) -> Result<VerifiedNativeHistoricalRestoreV1, FormalReadError> {
        if position < self.trusted.head().record().position {
            return Err(FormalReadError::HistoryUnavailable(
                "HistoryUnavailable: requested cut precedes externally configured minimum".into(),
            ));
        }
        let authority = &self.active;
        let original = self
            .permission
            .as_ref()
            .map_or(authority, |p| p.original_authority());
        let at_cut = self
            .permission
            .as_ref()
            .is_some_and(|p| p.cut().record().position == position);
        let historical = if at_cut { original } else { authority };
        let recovery = self.permission.as_ref().map(|p| p.recovery());
        // Each independent restore begins at the same external minimum. The
        // RPC client advances its transport floor after every response, so a
        // reused client would silently change the publication trust boundary.
        let restore = |address, role| {
            let mut endpoint = RemoteFormalEndpoint::new(
                address,
                self.timeout,
                authority.clone(),
                role,
                self.authentication.clone(),
                self.trusted.head().head(),
            )
            .map_err(FormalReadError::from)?;
            endpoint.set_operation_deadline(deadline);
            if let Some(record_id) = expected {
                endpoint.restore_native_at_cached(
                    &FormalHeadRefV1 {
                        position,
                        record_id: record_id.into(),
                    },
                    historical,
                    original,
                    recovery,
                    &*self.business_reader,
                )
            } else {
                endpoint.locate_native_position_cached(
                    position,
                    historical,
                    original,
                    recovery,
                    &*self.business_reader,
                )
            }
            .map_err(FormalReadError::from)
        };
        let primary = restore(self.addresses[0], EndpointRole::Primary)?;
        let replica = restore(self.addresses[1], EndpointRole::Replica)?;
        if primary.commit().record() != replica.commit().record()
            || primary.candidate() != replica.candidate()
            || primary.proof() != replica.proof()
        {
            return Err(FormalReadError::Integrity(
                "OutcomeUnknown: native historical replicas disagree".into(),
            ));
        }
        Ok(primary)
    }
    pub(super) fn publication(
        &self,
        restored: &VerifiedNativeHistoricalRestoreV1,
    ) -> Result<FormalReadPublication, FormalReadError> {
        let anchor = self.anchor_for(restored)?;
        let world = self.world_for(&anchor, restored.material())?;
        FormalReadPublication::new(anchor, world)
    }
    pub(super) fn anchor_for(
        &self,
        restored: &VerifiedNativeHistoricalRestoreV1,
    ) -> Result<VerifiedFormalReadAnchorV1, FormalReadError> {
        if let Some(permission) = &self.permission
            && restored.commit().head() == permission.cut().head()
        {
            if restored.commit().record() != permission.cut().record()
                || restored.minimum() != &self.trusted.head().head()
            {
                return Err(FormalReadError::Integrity(
                    "historical imported cut differs from checked recovery".into(),
                ));
            }
            return Ok(self.trusted.clone());
        }
        restored
            .service_read_anchor(&self.trusted)
            .map_err(FormalReadError::from)
    }
    pub(super) fn world_for(
        &self,
        anchor: &VerifiedFormalReadAnchorV1,
        material: &ClosedRecord,
    ) -> Result<World, FormalReadError> {
        let snapshot: Snapshot = decode_snapshot_role(material, ArtifactRole::Snapshot)?;
        let journal: Journal = decode_journal_role(material, ArtifactRole::Journal)?;
        let world = if snapshot.state.retained_history_root.is_some() {
            let bytes = oasis7_world_state::codec::snapshot_cbor(&snapshot)
                .map_err(|e| FormalReadError::Integrity(e.to_string()))?;
            let parent =
                oasis7_runtime::VerifiedFormalRetainedHistoryParentV1::verify(anchor, &bytes)
                    .map_err(FormalReadError::Integrity)?;
            oasis7_runtime_world_host::world::from_verified_formal_snapshot(
                snapshot,
                journal,
                parent,
                self.business_reader.clone(),
            )
        } else {
            if anchor.authority().definition().profile_version == 2 {
                return Err(FormalReadError::Integrity(
                    "profile2 historical restore requires retained-history descriptor".into(),
                ));
            }
            oasis7_runtime_world_host::world::from_snapshot(snapshot, journal)
        }
        .map_err(|e| FormalReadError::Integrity(format!("{e:?}")))?
        .with_release_security_policy(self.release.clone());
        Ok(world)
    }

    pub(super) fn validate_material_for_replayed_cut(
        &self,
        replayed: &ReplayedHistoryCut,
        candidate: &FormalCandidateMaterialV1,
        cached_proof: &FormalQualifiedCommitProofV1,
    ) -> Result<Option<Vec<u8>>, FormalReadError> {
        let anchor = &replayed.anchor;
        let record = anchor.head().record();
        let proof = if let Some(proof) = &replayed.target_proof {
            if cached_proof != proof {
                return Err(FormalReadError::Integrity(
                    "HistoryUnavailable: local proof differs from externally replayed exact cut"
                        .into(),
                ));
            }
            proof
        } else {
            let verified = verify_formal_qualified(cached_proof, anchor.authority(), None, None)
                .map_err(FormalReadError::from)?;
            if verified.head() != anchor.head().head() {
                return Err(FormalReadError::Integrity(
                    "HistoryUnavailable: local initial proof differs from exact anchor".into(),
                ));
            }
            cached_proof
        };
        let record_id = anchor.head().head().record_id.clone();
        let receipts_match = [
            (&proof.decision.primary.body, EndpointRole::Primary),
            (&proof.decision.replica.body, EndpointRole::Replica),
        ]
        .into_iter()
        .all(|(receipt, role)| {
            receipt.role == role
                && receipt.position == record.position
                && receipt.record_id.as_str() == record_id.as_str()
                && receipt.finalizing_authority_id == anchor.head().finalizing_authority_id()
                && receipt.branch == proof.decision.branch
                && receipt.recovery_certificate_digest
                    == proof.decision.primary.body.recovery_certificate_digest
        });
        if candidate.candidate.record != *record
            || proof.decision.record != *record
            || candidate.branch != proof.decision.branch
            || candidate.candidate.writer_signature_hex != proof.decision.writer_signature_hex
            || candidate.frozen != proof.decision.frozen
            || !receipts_match
        {
            return Err(FormalReadError::Integrity(
                "HistoryUnavailable: local publication material differs from exact qualified cut"
                    .into(),
            ));
        }
        let snapshot =
            oasis7_distfs::controlled_authority::formal::verify_record_material_retaining_snapshot(
                record,
                &candidate.material,
            )
            .map_err(|error| {
                FormalReadError::Integrity(format!(
                    "HistoryUnavailable: local publication closure: {error}"
                ))
            })?;
        match (&candidate.frozen, &candidate.frozen_material) {
            (Some(certificate), Some(material)) => {
                verify_frozen_material(&certificate.reservation.body, material).map_err(
                    |error| {
                        FormalReadError::Integrity(format!(
                            "HistoryUnavailable: local Frozen closure: {error}"
                        ))
                    },
                )?
            }
            (None, None) if record.kind == FormalRecordKindV1::InitialActivation => {}
            _ => {
                return Err(FormalReadError::Integrity(
                    "HistoryUnavailable: local publication Frozen closure is incomplete".into(),
                ));
            }
        }
        Ok(snapshot)
    }

    pub(super) fn anchor_ref_for_position(
        &self,
        position: u64,
        expected_record_id: Option<&str>,
        deadline: Instant,
    ) -> Result<FormalReadAnchorRefV1, FormalReadError> {
        if position == self.external_origin.head().record().position {
            let anchor = &self.external_origin;
            let record_id = anchor.head().head().record_id.clone();
            if expected_record_id.is_some_and(|expected| expected != record_id.as_str()) {
                return Err(FormalReadError::Integrity(
                    "HistoryUnavailable: requested commit differs from external origin".into(),
                ));
            }
            return Ok(FormalReadAnchorRefV1 {
                position,
                record_id,
                active_authority_id: anchor
                    .authority()
                    .authority_id()
                    .map_err(FormalReadError::from)?,
            });
        }
        if Instant::now() >= deadline {
            return Err(FormalReadError::HistoryUnavailable(
                "HistoryUnavailable: anchor resolution deadline exceeded".into(),
            ));
        }
        let local = super::super::execution_bridge::formal_writer::read_published_proof_at(
            &self.writer_directory,
            position,
        )
        .map_err(FormalReadError::Internal)?;
        let Some(proof) = local else {
            if !self
                .activation_markers
                .positions()
                .map_err(FormalReadError::Internal)?
                .is_empty()
            {
                return Err(FormalReadError::HistoryUnavailable(format!(
                    "HistoryUnavailable: exact publication proof is missing at position {position}"
                )));
            }
            // Preserve ordinary native lookup when a local cache entry is absent.
            // This selector still requires the complete C0 governance replay below.
            let restored = self.restore_before(position, expected_record_id, deadline)?;
            let anchor = self.anchor_for(&restored)?;
            if Instant::now() >= deadline {
                return Err(FormalReadError::HistoryUnavailable(
                    "HistoryUnavailable: anchor resolution deadline exceeded".into(),
                ));
            }
            return Ok(FormalReadAnchorRefV1 {
                position: anchor.head().record().position,
                record_id: anchor.head().head().record_id,
                active_authority_id: anchor
                    .authority()
                    .authority_id()
                    .map_err(FormalReadError::from)?,
            });
        };
        let record = &proof.decision.record;
        let record_id = record.record_id().map_err(FormalReadError::from)?;
        if record.position != position
            || expected_record_id.is_some_and(|expected| expected != record_id.as_str())
        {
            return Err(FormalReadError::Integrity(
                "HistoryUnavailable: requested commit differs from exact proof".into(),
            ));
        }

        // Replay independently verifies whichever signed transition selects
        // the active authority at this position.
        // Recovery completion retains the original record's authority while
        // the signed completion proof names its successor finalizer. This is
        // only a selector: exact C0 replay below must authenticate that proof.
        let mut active_authority_id = proof.decision.primary.body.finalizing_authority_id.clone();
        let recovery_successors = self
            .permissions
            .iter()
            .filter(|permission| {
                permission.cut().record().position == position
                    && permission.cut().head().record_id.as_str() == record_id.as_str()
            })
            .map(|permission| {
                permission
                    .recovery()
                    .successor()
                    .authority_id()
                    .map_err(FormalReadError::from)
            })
            .collect::<Result<Vec<_>, _>>()?;
        if recovery_successors.len() > 1 {
            return Err(FormalReadError::Integrity(
                "HistoryUnavailable: ambiguous recovery authority at exact cut".into(),
            ));
        }
        if let Some(recovery_successor) = recovery_successors.first() {
            active_authority_id = recovery_successor.clone();
        }
        if let Some(marker) = self
            .activation_markers
            .read(position)
            .map_err(FormalReadError::Internal)?
        {
            if !recovery_successors.is_empty() {
                return Err(FormalReadError::Integrity(
                    "HistoryUnavailable: healthy activation overlaps recovery at exact cut".into(),
                ));
            }
            active_authority_id = marker
                .step
                .transition
                .body
                .successor
                .authority_id()
                .map_err(FormalReadError::from)?;
        }
        Ok(FormalReadAnchorRefV1 {
            position,
            record_id,
            active_authority_id,
        })
    }

    pub(super) fn publication_from_exact_replay(
        &self,
        requested: &FormalReadAnchorRefV1,
    ) -> Result<FormalReadPublication, FormalReadError> {
        let deadline = Instant::now().checked_add(self.timeout).ok_or_else(|| {
            FormalReadError::Internal(
                "HistoryUnavailable: exact publication replay deadline overflow".into(),
            )
        })?;
        self.publication_from_exact_replay_before(requested, deadline)
    }

    pub(super) fn publication_from_exact_replay_before(
        &self,
        requested: &FormalReadAnchorRefV1,
        deadline: Instant,
    ) -> Result<FormalReadPublication, FormalReadError> {
        let replayed = self.replay_exact_origin(requested, deadline)?;
        if Instant::now() >= deadline {
            return Err(FormalReadError::HistoryUnavailable(
                "HistoryUnavailable: exact publication replay deadline exceeded".into(),
            ));
        }
        self.publication_from_replayed_cut(replayed, deadline)
    }
}
