use super::*;
use oasis7_distfs::controlled_authority::formal::{
    FormalRecordKindV1,
    business_index::{BusinessIndexNodeV1, BusinessIndexNodeWriteV1},
    verify_frozen_material, verify_record_material,
};
use oasis7_world_service::formal_read::FormalReadHistoryPageV1;
use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
};

const MAX_VERIFIED_BUSINESS_SEED_BYTES: usize = 64 * 1024 * 1024;

/// Sequential bounded reader for private proof pages already configured as
/// recovery-lineage input. Pages remain untrusted: replay verifies every
/// returned commit proof from the fixed external origin before using it.
pub(in super::super) struct OriginHistoryProofPages {
    directory: PathBuf,
    next_page: u64,
    buffered: VecDeque<FormalQualifiedCommitProofV1>,
    exhausted: bool,
}

impl OriginHistoryProofPages {
    pub(in super::super) fn open(directory: &Path) -> Result<Self, String> {
        crate::controlled_live_config::require_private_owned(directory, true)?;
        Ok(Self {
            directory: directory.to_owned(),
            next_page: 0,
            buffered: VecDeque::new(),
            exhausted: false,
        })
    }

    pub(in super::super) fn proof_at(
        &mut self,
        position: u64,
    ) -> Result<Option<FormalQualifiedCommitProofV1>, super::ReplayFailure> {
        loop {
            while let Some(proof) = self.buffered.front() {
                let proof_position = proof.decision.record.position;
                if proof_position < position {
                    self.buffered.pop_front();
                    continue;
                }
                if proof_position == position {
                    return Ok(self.buffered.pop_front());
                }
                return Err(super::ReplayFailure::Invalid(FormalReadError::Internal(
                    format!(
                        "HistoryUnavailable: origin proof page skips requested position {position}"
                    ),
                )));
            }
            if self.exhausted {
                return Ok(None);
            }

            let page_path = self.directory.join(format!("{:020}.cbor", self.next_page));
            match std::fs::symlink_metadata(&page_path) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    self.exhausted = true;
                    return Ok(None);
                }
                Err(error) => {
                    return Err(super::ReplayFailure::Invalid(FormalReadError::Internal(
                        format!("HistoryUnavailable: origin proof page metadata: {error}"),
                    )));
                }
                Ok(_) => crate::controlled_live_config::require_private_owned(&page_path, false)
                    .map_err(|error| {
                        super::ReplayFailure::Invalid(FormalReadError::Internal(error))
                    })?,
            }
            let bytes = crate::controlled_history_cli::read_bounded(
                &page_path,
                u64::try_from(MAX_FORMAL_PROOF_BYTES).map_err(|_| {
                    super::ReplayFailure::Invalid(FormalReadError::Integrity(
                        "HistoryUnavailable: origin proof page byte bound overflow".into(),
                    ))
                })?,
            )
            .map_err(|error| super::ReplayFailure::Invalid(FormalReadError::Internal(error)))?;
            let page = FormalReadHistoryPageV1::decode_bytes(&bytes).map_err(|error| {
                super::ReplayFailure::Invalid(FormalReadError::Internal(format!(
                    "HistoryUnavailable: malformed origin proof page: {error}"
                )))
            })?;
            self.next_page = self.next_page.checked_add(1).ok_or_else(|| {
                super::ReplayFailure::Invalid(FormalReadError::Integrity(
                    "HistoryUnavailable: origin proof page index overflow".into(),
                ))
            })?;
            for step in page.history.steps {
                if let FormalReadStepV1::Commit(proof) = step {
                    self.buffered.push_back(*proof);
                }
            }
        }
    }
}

#[derive(Default)]
pub(super) struct StartupBusinessNodeStage {
    entries: HashMap<String, Vec<u8>>,
    order: VecDeque<String>,
    bytes: usize,
}

impl StartupBusinessNodeStage {
    pub(super) fn insert(&mut self, write: BusinessIndexNodeWriteV1) -> Result<(), String> {
        if write.digest.len() != 64
            || !write
                .digest
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            || hex::encode(blake3::hash(&write.bytes).as_bytes()) != write.digest
        {
            return Err("HistoryUnavailable: local business CAS write hash mismatch".into());
        }
        BusinessIndexNodeV1::decode(&write.bytes)
            .map_err(|error| format!("HistoryUnavailable: local business CAS node: {error}"))?;
        if let Some(existing) = self.entries.get(&write.digest) {
            if existing != &write.bytes {
                return Err("HistoryUnavailable: local business CAS digest collision".into());
            }
            return Ok(());
        }

        let max_bytes = crate::formal_live_runtime::BUSINESS_NODE_CACHE_BYTES;
        let max_entries = crate::formal_live_runtime::BUSINESS_NODE_CACHE_ENTRIES;
        if write.bytes.len() > max_bytes || max_entries == 0 {
            return Ok(());
        }
        while self.bytes.saturating_add(write.bytes.len()) > max_bytes
            || self.entries.len() >= max_entries
        {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some(evicted) = self.entries.remove(&oldest) {
                self.bytes = self.bytes.saturating_sub(evicted.len());
            }
        }
        self.bytes = self.bytes.saturating_add(write.bytes.len());
        self.order.push_back(write.digest.clone());
        self.entries.insert(write.digest, write.bytes);
        Ok(())
    }

    pub(super) fn into_writes(self) -> impl Iterator<Item = BusinessIndexNodeWriteV1> {
        let mut entries = self.entries;
        self.order.into_iter().filter_map(move |digest| {
            entries
                .remove(&digest)
                .map(|bytes| BusinessIndexNodeWriteV1 { digest, bytes })
        })
    }
}

pub(super) fn stage_verified_publication(
    staged: &mut StartupBusinessNodeStage,
    predecessor: &VerifiedFormalReadAnchorV1,
    anchor: &VerifiedFormalReadAnchorV1,
    proof: &FormalQualifiedCommitProofV1,
    candidate: &FormalCandidateMaterialV1,
) -> Result<(), String> {
    let record = anchor.head().record();
    let predecessor_record = predecessor.head().record();
    if predecessor.head().record().world != record.world
        || record.position != predecessor_record.position.saturating_add(1)
        || record.parent_record_id != predecessor.head().head().record_id
        || anchor.head().record() != record
        || anchor.head().head().record_id
            != record.record_id().map_err(|error| {
                format!("HistoryUnavailable: local canonical record ID: {error}")
            })?
        || proof.decision.record != *record
        || candidate.candidate.record != *record
        || candidate.branch != proof.decision.branch
        || candidate.candidate.writer_signature_hex != proof.decision.writer_signature_hex
        || candidate.frozen != proof.decision.frozen
    {
        return Err(
            "HistoryUnavailable: local publication differs from replayed qualified step".into(),
        );
    }

    let receipts_match = [
        (&proof.decision.primary.body, EndpointRole::Primary),
        (&proof.decision.replica.body, EndpointRole::Replica),
    ]
    .into_iter()
    .all(|(receipt, role)| {
        receipt.role == role
            && receipt.position == record.position
            && receipt.record_id == anchor.head().head().record_id
            && receipt.finalizing_authority_id == anchor.head().finalizing_authority_id()
            && receipt.branch == proof.decision.branch
            && receipt.recovery_certificate_digest
                == proof.decision.primary.body.recovery_certificate_digest
    });
    if !receipts_match {
        return Err(
            "HistoryUnavailable: local publication receipts differ from qualified step".into(),
        );
    }
    verify_record_material(record, &candidate.material)
        .map_err(|error| format!("HistoryUnavailable: local published material: {error}"))?;
    match (&candidate.frozen, &candidate.frozen_material) {
        (Some(certificate), Some(material)) => {
            verify_frozen_material(&certificate.reservation.body, material).map_err(|error| {
                format!("HistoryUnavailable: local published Frozen closure: {error}")
            })?;
        }
        (None, None) if record.kind == FormalRecordKindV1::InitialActivation => {}
        _ => {
            return Err("HistoryUnavailable: local published Frozen closure is incomplete".into());
        }
    }

    let result_root = candidate
        .material
        .roots
        .get(&ArtifactRole::Result)
        .ok_or("HistoryUnavailable: local published Result root missing")?;
    let result_object = candidate
        .material
        .objects
        .iter()
        .find(|object| &object.content_hash == result_root)
        .ok_or("HistoryUnavailable: local published Result object missing")?;
    if hex::encode(blake3::hash(&result_object.bytes).as_bytes()) != *result_root {
        return Err("HistoryUnavailable: local published Result artifact hash mismatch".into());
    }
    let envelope = FormalBusinessResultEnvelopeV1::decode(&result_object.bytes)
        .map_err(|error| format!("HistoryUnavailable: local business envelope: {error}"))?;
    let business_tree = FormalBusinessResultTreeV1::decode_cbor(&envelope.tree_descriptor_cbor)?;
    let metadata = business_tree.metadata();
    let delta = &envelope.delta;
    if delta.base_root != predecessor_record.result_root
        || delta
            .base
            .canonical_result_root()
            .map_err(|error| format!("HistoryUnavailable: local business base root: {error}"))?
            != delta.base_root
        || delta.new_root != record.result_root
        || delta
            .new
            .canonical_result_root()
            .map_err(|error| format!("HistoryUnavailable: local business new root: {error}"))?
            != record.result_root
        || business_tree.index_root() != &delta.new
        || business_tree.root()? != record.result_root
        || metadata.formal_position != record.position
        || metadata.world_id != record.world.world_id
        || metadata.chain_id != record.world.chain_id
        || metadata.genesis_digest != record.world.genesis_digest
        || metadata.after_state_root != record.after_state_root
        || metadata.governing_manifest_digest != record.governing_manifest_digest
    {
        return Err("HistoryUnavailable: local business tree differs from qualified record".into());
    }

    let mut writes = delta.node_writes.clone();
    if let Some(retained) = envelope.retained_history_delta {
        if retained
            .base
            .canonical_result_root()
            .map_err(|error| format!("HistoryUnavailable: retained business base root: {error}"))?
            != retained.base_root
            || retained.new.canonical_result_root().map_err(|error| {
                format!("HistoryUnavailable: retained business new root: {error}")
            })? != retained.new_root
        {
            return Err(
                "HistoryUnavailable: retained business delta roots are inconsistent".into(),
            );
        }
        writes.extend(retained.node_writes);
    }
    for write in writes {
        staged.insert(write)?;
    }
    Ok(())
}

/// Seed only immutable bytes from a private publication whose complete proof is
/// already selected by the current-root historical inclusion. This skips CAS
/// object RPCs only; both protected endpoint Queries below still qualify the
/// old candidate and material independently.
pub(super) fn seed_published_business_nodes_for_cut(
    resolver: &NativeHistoryResolver,
    cut: &oasis7_distfs::controlled_authority::formal::VerifiedCommittedHistoricalCutV1,
    anchor: &VerifiedFormalReadAnchorV1,
) -> Result<bool, FormalReadError> {
    let record = cut.commit().record();
    let verified_head = cut.commit().head();
    if anchor.head().record() != record
        || anchor.head().head() != verified_head
        || anchor.head().finalizing_authority_id() != cut.commit().finalizing_authority_id()
        || cut.proof().decision.record != *record
    {
        return Err(FormalReadError::Integrity(
            "HistoryUnavailable: historical cache cut differs from verified anchor".into(),
        ));
    }

    let Some((candidate, proof)) =
        super::super::super::execution_bridge::formal_writer::read_published_candidate_at(
            &resolver.writer_directory,
            record.position,
        )
        .map_err(FormalReadError::Internal)?
    else {
        return Ok(false);
    };
    let record_id = verified_head.record_id.as_str();
    let receipts_match = [
        (&proof.decision.primary.body, EndpointRole::Primary),
        (&proof.decision.replica.body, EndpointRole::Replica),
    ]
    .into_iter()
    .all(|(receipt, role)| {
        receipt.role == role
            && receipt.position == record.position
            && receipt.record_id == record_id
            && receipt.finalizing_authority_id == cut.commit().finalizing_authority_id()
            && receipt.branch == cut.proof().decision.branch
            && receipt.recovery_certificate_digest
                == cut
                    .proof()
                    .decision
                    .primary
                    .body
                    .recovery_certificate_digest
    });
    if proof != *cut.proof()
        || candidate.candidate.record != *record
        || proof.decision.record != *record
        || candidate.branch != proof.decision.branch
        || candidate.candidate.writer_signature_hex != proof.decision.writer_signature_hex
        || candidate.frozen != proof.decision.frozen
        || !receipts_match
    {
        return Err(FormalReadError::Integrity(
            "HistoryUnavailable: local published proof differs from exact historical cut".into(),
        ));
    }
    verify_record_material(record, &candidate.material).map_err(|error| {
        FormalReadError::Integrity(format!(
            "HistoryUnavailable: local historical material: {error}"
        ))
    })?;
    match (&candidate.frozen, &candidate.frozen_material) {
        (Some(certificate), Some(material)) => {
            verify_frozen_material(&certificate.reservation.body, material).map_err(|error| {
                FormalReadError::Integrity(format!(
                    "HistoryUnavailable: local Frozen closure: {error}"
                ))
            })?
        }
        (None, None) if record.kind == FormalRecordKindV1::InitialActivation => {}
        _ => {
            return Err(FormalReadError::Integrity(
                "HistoryUnavailable: local historical Frozen closure is incomplete".into(),
            ));
        }
    }

    let result_root = candidate
        .material
        .roots
        .get(&ArtifactRole::Result)
        .ok_or_else(|| {
            FormalReadError::Integrity(
                "HistoryUnavailable: local historical Result root is missing".into(),
            )
        })?;
    let result_object = candidate
        .material
        .objects
        .iter()
        .find(|object| &object.content_hash == result_root)
        .ok_or_else(|| {
            FormalReadError::Integrity(
                "HistoryUnavailable: local historical Result object is missing".into(),
            )
        })?;
    if hex::encode(blake3::hash(&result_object.bytes).as_bytes()) != *result_root {
        return Err(FormalReadError::Integrity(
            "HistoryUnavailable: local historical Result hash mismatch".into(),
        ));
    }
    let envelope =
        FormalBusinessResultEnvelopeV1::decode(&result_object.bytes).map_err(|error| {
            FormalReadError::Integrity(format!(
                "HistoryUnavailable: local business envelope: {error}"
            ))
        })?;
    let business_tree = FormalBusinessResultTreeV1::decode_cbor(&envelope.tree_descriptor_cbor)
        .map_err(FormalReadError::Integrity)?;
    if envelope.delta.new_root != record.result_root
        || envelope
            .delta
            .new
            .canonical_result_root()
            .map_err(|error| {
                FormalReadError::Integrity(format!(
                    "HistoryUnavailable: local business root descriptor: {error}"
                ))
            })?
            != record.result_root
        || business_tree.root().map_err(FormalReadError::Integrity)? != record.result_root
    {
        return Err(FormalReadError::Integrity(
            "HistoryUnavailable: local business material differs from signed root".into(),
        ));
    }

    let mut writes: Vec<BusinessIndexNodeWriteV1> = envelope.delta.node_writes;
    if let Some(retained) = envelope.retained_history_delta {
        writes.extend(retained.node_writes);
    }
    let mut unique = std::collections::BTreeMap::<String, Vec<u8>>::new();
    let mut total_bytes = 0usize;
    for write in writes {
        if write.digest.len() != 64
            || !write
                .digest
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            || hex::encode(blake3::hash(&write.bytes).as_bytes()) != write.digest
        {
            return Err(FormalReadError::Integrity(
                "HistoryUnavailable: local business CAS write hash mismatch".into(),
            ));
        }
        if let Some(existing) = unique.get(&write.digest) {
            if existing != &write.bytes {
                return Err(FormalReadError::Integrity(
                    "HistoryUnavailable: local business CAS digest collision".into(),
                ));
            }
            continue;
        }
        total_bytes = total_bytes.checked_add(write.bytes.len()).ok_or_else(|| {
            FormalReadError::Integrity(
                "HistoryUnavailable: local business CAS byte count overflow".into(),
            )
        })?;
        if total_bytes > MAX_VERIFIED_BUSINESS_SEED_BYTES {
            return Err(FormalReadError::Integrity(
                "HistoryUnavailable: local business CAS seed exceeds bound".into(),
            ));
        }
        unique.insert(write.digest, write.bytes);
    }
    for (digest, bytes) in unique {
        resolver
            .business_reader
            .cache_content_node_for_read(&digest, &bytes)
            .map_err(FormalReadError::from)?;
    }
    Ok(true)
}

/// Reuse private local material only at the exact typed publication selected
/// by the signed-read verifier. Local bytes never establish authority: their
/// complete canonical record must equal the opaque anchor head and the closed
/// material commitments and result tree are checked again. A missing local
/// entry retains the dual protected native-restore path.
pub(super) fn material_for_target(
    resolver: &NativeHistoryResolver,
    anchor: &VerifiedFormalReadAnchorV1,
) -> Result<ClosedRecord, FormalReadError> {
    let position = anchor.head().record().position;
    if let Some((candidate, proof)) =
        super::super::super::execution_bridge::formal_writer::read_published_candidate_at(
            &resolver.writer_directory,
            position,
        )
        .map_err(FormalReadError::Internal)?
    {
        let record = anchor.head().record();
        let head = anchor.head().head();
        let record_id = head.record_id.as_str();
        let receipts_match = [
            (&proof.decision.primary.body, EndpointRole::Primary),
            (&proof.decision.replica.body, EndpointRole::Replica),
        ]
        .into_iter()
        .all(|(receipt, role)| {
            receipt.role == role
                && receipt.position == position
                && receipt.record_id.as_str() == record_id
                && receipt.finalizing_authority_id.as_str()
                    == anchor.head().finalizing_authority_id()
        });
        if candidate.candidate.record != *record
            || proof.decision.record != *record
            || candidate.branch != proof.decision.branch
            || candidate.candidate.writer_signature_hex != proof.decision.writer_signature_hex
            || candidate.frozen != proof.decision.frozen
            || !receipts_match
        {
            return Err(FormalReadError::Integrity(
                "HistoryUnavailable: local published material differs from exact verified cut"
                    .into(),
            ));
        }
        verify_record_material(record, &candidate.material).map_err(|error| {
            FormalReadError::Integrity(format!(
                "HistoryUnavailable: local published material: {error}"
            ))
        })?;
        return Ok(candidate.material);
    }

    let head = anchor.head().head();
    let record_id = head.record_id.as_str();
    let restored = resolver.restore(position, Some(record_id))?;
    if restored.commit().record() != anchor.head().record()
        || restored.commit().head() != anchor.head().head()
        || restored.commit().finalizing_authority_id() != anchor.head().finalizing_authority_id()
    {
        return Err(FormalReadError::Integrity(
            "HistoryUnavailable: native result material differs from exact verified cut".into(),
        ));
    }
    Ok(restored.material().clone())
}
