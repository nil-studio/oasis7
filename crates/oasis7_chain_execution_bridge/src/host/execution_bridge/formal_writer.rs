//! Native writer transaction boundary; only dual qualified results advance World.
use super::{
    controlled_capture as capture, durable_transaction, formal_executor, formal_package,
    snapshot_to_cbor, to_cbor,
};
use ed25519_dalek::{Signer, SigningKey};
use oasis7_distfs::controlled_authority::{
    formal::{
        coordinator::{FormalCoordinator, FormalDurabilityEndpoint},
        endpoint::{
            FormalCandidateMaterialV1, FormalRequestStateV1, VerifiedNativeCheckpointRestoreV1,
        },
        *,
    },
    replicated_protocol::{ArtifactRole, ClosedRecord},
};
use oasis7_node::NodeLocalExecutionContinuation;
use oasis7_runtime::{Journal, ReleaseSecurityPolicy, Snapshot, World, blake3_hex};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[cfg(test)]
#[path = "formal_writer_tests.rs"]
mod tests;

#[path = "formal_writer_control.rs"]
pub mod control;
pub(super) use control::check_live_output;
#[path = "formal_writer_attempts.rs"]
mod attempts;
#[path = "formal_writer_commit.rs"]
mod commit;
#[path = "formal_writer_initial_history.rs"]
mod initial_history;
#[path = "formal_writer_recovery.rs"]
mod recovery_runtime;
#[path = "formal_writer_saved_candidate.rs"]
mod saved_candidate;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Pending {
    schema_version: u32,
    original: SignedFormalFrozenV1,
    material: ClosedRecord,
    candidate: Option<FormalCandidateMaterialV1>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    frozen_certificate: Option<FormalFrozenCertificateV1>,
}
#[cfg(all(any(test, feature = "test_tier_required"), unix))]
pub fn pending_test_block_hash(path: &Path) -> Result<String, String> {
    let pending: Pending = read(path)?;
    verify_frozen_material(&pending.original.body, &pending.material).map_err(|e| e.to_string())?;
    let manifest: super::formal_package::FormalExecutionManifestV1 =
        super::controlled_capture::decode_role(&pending.material, ArtifactRole::ExecutionManifest)?;
    if manifest
        .continuation
        .context
        .node_block_hash
        .trim()
        .is_empty()
    {
        return Err("test original frozen Node block hash missing".into());
    }
    Ok(manifest.continuation.context.node_block_hash)
}
#[cfg(all(any(test, feature = "test_tier_required"), unix))]
pub fn pending_test_position(path: &Path) -> Result<u64, String> {
    let pending: Pending = read(path)?;
    verify_frozen_material(&pending.original.body, &pending.material).map_err(|e| e.to_string())?;
    Ok(pending.original.body.next_position)
}

#[cfg(all(any(test, feature = "test_tier_required"), unix))]
pub fn retirement_test_target(root: &Path, sidecar: &Path) -> Result<(String, u64), String> {
    let (schema, position, block, digest): (u32, u64, String, String) = read(sidecar)?;
    let (candidate, proof) = read_published_candidate_at(root, position)?
        .ok_or("retired original publication missing")?;
    if schema != 1
        || position < 2
        || candidate.candidate.record.position != position
        || proof.decision.record != candidate.candidate.record
        || super::formal_attempt_lifecycle::candidate_digest(&candidate)? != digest
    {
        return Err("retired original candidate/publication binding differs".into());
    }
    let frozen = candidate
        .frozen_material
        .as_ref()
        .ok_or("retired original Frozen missing")?;
    let reservation = &candidate
        .frozen
        .as_ref()
        .ok_or("retired original reservation missing")?
        .reservation
        .body;
    verify_frozen_material(reservation, frozen).map_err(|error| error.to_string())?;
    let manifest: super::formal_package::FormalExecutionManifestV1 =
        super::controlled_capture::decode_role(frozen, ArtifactRole::ExecutionManifest)?;
    if manifest.continuation.context.node_block_hash != block
        || block.trim().is_empty()
        || reservation.next_position != position
    {
        return Err("retired original Frozen continuation binding differs".into());
    }
    Ok((block, position))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Published {
    schema_version: u32,
    candidate: FormalCandidateMaterialV1,
    proof: FormalQualifiedCommitProofV1,
}
struct NativePublication {
    publication: Published,
    pending: Option<Pending>,
    recovery: Option<VerifiedRecovery>,
}
fn restored_pending(state: Option<&FormalRequestStateV1>) -> Result<Option<Pending>, String> {
    let Some(state) = state else {
        return Ok(None);
    };
    if let FormalRequestStateV1::Frozen {
        input,
        material,
        certificate,
        ..
    } = state
    {
        return Ok(Some(Pending {
            schema_version: 1,
            original: input.clone(),
            material: material.clone(),
            candidate: None,
            frozen_certificate: certificate.clone(),
        }));
    }
    let candidate = state
        .candidate()
        .ok_or("native pending candidate missing")?;
    Ok(Some(Pending {
        schema_version: 1,
        original: candidate
            .frozen
            .as_ref()
            .ok_or("native pending lacks original Frozen certificate")?
            .reservation
            .clone(),
        material: candidate
            .frozen_material
            .clone()
            .ok_or("native pending lacks original frozen material")?,
        candidate: Some(candidate.clone()),
        frozen_certificate: candidate.frozen.clone(),
    }))
}
/// Storage is a cache of proof-bearing facts. Restart revalidates each step
/// against the independently provided anchor, rather than trusting a local head.
pub struct FormalWriter<P: FormalDurabilityEndpoint, R: FormalDurabilityEndpoint> {
    _lock: std::fs::File,
    participant_boundary: Option<control::session::Session>,
    root: PathBuf,
    writer: SigningKey,
    release: ReleaseSecurityPolicy,
    world: World,
    anchor: VerifiedFormalReadAnchorV1,
    coordinator: FormalCoordinator<P, R>,
    pending: Option<Pending>,
    poisoned: bool,
    qualified_digest: Option<String>,
    business_reader: Option<super::formal_business_package::SharedBusinessReader>,
    recovery: Option<VerifiedRecovery>,
    attempt_scan: Option<std::fs::ReadDir>,
    // None may mean not started/reset, rather than a fully exhausted scan.
    attempt_scan_complete: bool,
    attempt_scan_blocked: Option<String>,
    maintenance_session_started: bool,
    attempt_reclaim_current: Option<PathBuf>,
}
#[path = "formal_writer_published.rs"]
mod published;
#[allow(unused_imports)]
pub use published::{read_published_candidate_at, read_published_proof_at};

#[path = "formal_writer_restore.rs"]
mod restoration;
use restoration::{restore, restore_qualified};

fn read<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, String> {
    let bytes = crate::controlled_history_cli::read_bounded(path, 64 * 1024 * 1024)?;
    published::decode(&bytes)
}

/// Extract immutable profile-2 CAS writes from the already approved initial
/// closure. The caller has independently verified the initial proof and pin;
/// these bytes only seed a hash-checking cache and do not authorize a cut.
pub fn initial_business_nodes(
    candidate: &FormalCandidateMaterialV1,
) -> Result<
    Vec<oasis7_distfs::controlled_authority::formal::business_index::BusinessIndexNodeWriteV1>,
    String,
> {
    if candidate.candidate.record.kind != FormalRecordKindV1::InitialActivation {
        return Err("formal initial business cache requires InitialActivation".into());
    }
    verify_record_material(&candidate.candidate.record, &candidate.material)
        .map_err(|error| error.to_string())?;
    let envelope = super::formal_business_package::envelope(&candidate.material, true)?
        .ok_or("formal initial business envelope missing")?;
    let writes: Vec<_> = envelope
        .delta
        .node_writes
        .into_iter()
        .chain(
            envelope
                .retained_history_delta
                .into_iter()
                .flat_map(|delta| delta.node_writes),
        )
        .collect();
    for node in &writes {
        if blake3::hash(&node.bytes).to_hex().as_str() != node.digest {
            return Err("formal initial business cache node hash mismatch".into());
        }
    }
    Ok(writes)
}

impl<P: FormalDurabilityEndpoint, R: FormalDurabilityEndpoint> FormalWriter<P, R> {
    #[cfg(test)]
    pub fn open(
        root: PathBuf,
        writer: SigningKey,
        release: ReleaseSecurityPolicy,
        world: World,
        anchor: VerifiedFormalReadAnchorV1,
        primary: P,
        replica: R,
    ) -> Result<Self, String> {
        Self::open_inner(root, writer, release, world, anchor, primary, replica, None)
    }
    /// Both live endpoints must independently restore the same qualified head.
    /// The supplied anchor remains the external origin of this read lineage.
    #[expect(
        clippy::too_many_arguments,
        reason = "Native opening binds independent trust, replica restores, endpoint handles, and an authenticated reader."
    )]
    pub fn open_native(
        root: PathBuf,
        writer: SigningKey,
        release: ReleaseSecurityPolicy,
        trusted: VerifiedFormalReadAnchorV1,
        primary_restore: &VerifiedNativeCheckpointRestoreV1,
        replica_restore: &VerifiedNativeCheckpointRestoreV1,
        primary: P,
        replica: R,
        reader: std::sync::Arc<dyn business_index::BusinessIndexNodeReader + Send + Sync>,
    ) -> Result<Self, String> {
        Self::open_native_context(
            root,
            writer,
            release,
            trusted,
            None,
            primary_restore,
            replica_restore,
            primary,
            replica,
            reader,
        )
    }
    #[cfg(test)]
    #[expect(
        clippy::too_many_arguments,
        reason = "The initialization fixture supplies the complete signed activation and endpoint pair explicitly."
    )]
    pub fn open_initial(
        root: PathBuf,
        writer: SigningKey,
        release: ReleaseSecurityPolicy,
        anchor: VerifiedFormalReadAnchorV1,
        candidate: FormalCandidateMaterialV1,
        proof: FormalQualifiedCommitProofV1,
        primary: P,
        replica: R,
    ) -> Result<Self, String> {
        if anchor.head().record().kind != FormalRecordKindV1::InitialActivation
            || anchor.head().record().position != 1
            || &candidate.candidate.record != anchor.head().record()
            || proof.decision.record != candidate.candidate.record
        {
            return Err("formal initialization differs from externally verified activation".into());
        }
        let verified = verify_formal_qualified(&proof, anchor.authority(), None, None)
            .map_err(|e| e.to_string())?;
        if verified.head() != anchor.head().head() {
            return Err("formal initialization proof differs from fixed activation".into());
        }
        let world = restore(&candidate, &release)?;
        Self::open_inner(
            root,
            writer,
            release,
            world,
            anchor,
            primary,
            replica,
            Some(NativePublication {
                publication: Published {
                    schema_version: 1,
                    candidate,
                    proof,
                },
                pending: None,
                recovery: None,
            }),
        )
    }
    #[expect(
        clippy::too_many_arguments,
        reason = "Writer construction keeps key, policy, qualified anchor, endpoint pair, and optional publication distinct."
    )]
    fn open_inner(
        root: PathBuf,
        writer: SigningKey,
        release: ReleaseSecurityPolicy,
        world: World,
        anchor: VerifiedFormalReadAnchorV1,
        primary: P,
        replica: R,
        native: Option<NativePublication>,
    ) -> Result<Self, String> {
        Self::open_locked(
            root, writer, release, world, anchor, primary, replica, native, None,
        )
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Writer construction keeps key, policy, qualified anchor, endpoint pair, and optional publication distinct."
    )]
    fn open_locked(
        root: PathBuf,
        writer: SigningKey,
        release: ReleaseSecurityPolicy,
        mut world: World,
        mut anchor: VerifiedFormalReadAnchorV1,
        primary: P,
        replica: R,
        native: Option<NativePublication>,
        participant: Option<(std::fs::File, control::session::Session)>,
    ) -> Result<Self, String> {
        let recovery = native.as_ref().and_then(|native| native.recovery.clone());
        if hex::encode(writer.verifying_key().to_bytes())
            != anchor.authority().definition().writer_public_key
        {
            return Err("formal writer key differs from external authority".into());
        }
        if blake3_hex(&super::snapshot_to_cbor(&world.snapshot())?)
            != anchor.head().record().after_state_root
        {
            return Err("formal writer initial World differs from external anchor".into());
        }
        super::controlled_live::private_directory(&root)?;
        let (lock, participant_boundary) = match participant {
            Some((lock, boundary)) => (lock, Some(boundary)),
            None => (restoration::lock_writer(&root, true)?, None),
        };
        let published = root.join("published");
        super::controlled_live::private_directory(&published)?;
        let mut qualified_digest = None;
        if let Some(native) = &native {
            qualified_digest = Some(control::proof_digest(&native.publication.proof)?);
            durable_transaction::write_private_file_durable(
                &published.join(format!(
                    "{:020}.cbor",
                    native.publication.candidate.candidate.record.position
                )),
                &to_cbor(&native.publication)?,
            )?;
        }
        // History files contain independent complete steps, never recursive
        // embeddings of all prior records. No directory listing sets authority.
        loop {
            if native.is_some() {
                break;
            }
            let next = anchor
                .head()
                .record()
                .position
                .checked_add(1)
                .ok_or("formal writer position overflow")?;
            let path = published.join(format!("{next:020}.cbor"));
            match std::fs::symlink_metadata(&path) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
                Err(error) => return Err(error.to_string()),
                Ok(meta) if !meta.is_file() || meta.file_type().is_symlink() => {
                    return Err("formal writer history file refused".into());
                }
                Ok(_) => {}
            }
            let stored: Published = read(&path)?;
            if stored.schema_version != 1
                || stored.candidate.candidate.record != stored.proof.decision.record
            {
                return Err("formal writer stored proof/candidate mismatch".into());
            }
            let head = verify_formal_qualified(
                &stored.proof,
                anchor.authority(),
                Some(anchor.head()),
                None,
            )
            .map_err(|e| e.to_string())?;
            qualified_digest = Some(control::proof_digest(&stored.proof)?);
            world = restore(&stored.candidate, &release)?;
            anchor = anchor
                .after_verified_commit(anchor.authority().clone(), head)
                .map_err(|e| e.to_string())?;
        }
        if native.is_none() {
            for entry in std::fs::read_dir(&published).map_err(|e| e.to_string())? {
                let entry = entry.map_err(|e| e.to_string())?;
                let name = entry.file_name();
                let name = name.to_str().ok_or("formal writer history name encoding")?;
                if let Some(position) = name.strip_suffix(".cbor") {
                    if position.len() != 20 || !position.bytes().all(|b| b.is_ascii_digit()) {
                        return Err("formal writer history name malformed".into());
                    }
                    let position: u64 = position
                        .parse()
                        .map_err(|_| "formal writer history position overflow")?;
                    if position > anchor.head().record().position {
                        return Err(
                            "HistoryUnavailable: formal writer publication prefix has a gap".into(),
                        );
                    }
                }
            }
        }
        let path = root.join("pending.cbor");
        let mut pending = match std::fs::symlink_metadata(&path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.to_string()),
            Ok(meta) if !meta.is_file() || meta.file_type().is_symlink() => {
                return Err("formal writer pending file refused".into());
            }
            Ok(_) => Some(read::<Pending>(&path)?),
        };
        if let Some(remote) = native.as_ref().and_then(|native| native.pending.as_ref()) {
            if let Some(local) = &pending {
                if local.original != remote.original || local.material != remote.material {
                    return Err(
                        "native writer cache conflicts with authenticated pending original".into(),
                    );
                }
                if let (Some(local), Some(remote_candidate)) = (&local.candidate, &remote.candidate)
                    && (local.candidate != remote_candidate.candidate
                        || local.material != remote_candidate.material
                        || local.frozen != remote_candidate.frozen
                        || local.frozen_material != remote_candidate.frozen_material)
                {
                    return Err("native writer cache conflicts with authenticated candidate".into());
                }
            }
            // Native pending fixes the immutable original and its tail rank.
            // Reuse a checked current-writer candidate as local computation;
            // it still must obtain Prepare/Decision/Qualified at both endpoints.
            let cached = pending
                .as_ref()
                .map(|local| {
                    saved_candidate::checked_cached_candidate(
                        &anchor,
                        recovery.as_ref(),
                        local,
                        remote,
                    )
                })
                .transpose()?
                .flatten();
            let mut reconciled = remote.clone();
            if cached.is_some() {
                reconciled.candidate = cached;
            }
            pending = Some(reconciled);
            durable_transaction::write_private_file_durable(
                &path,
                &to_cbor(pending.as_ref().unwrap())?,
            )?;
        }
        if let (Some(local), Some(native)) = (pending.as_mut(), native.as_ref())
            && local.original.body.request_digest
                == native.publication.candidate.candidate.record.request_digest
        {
            if let Some(candidate) = &local.candidate
                && !recovery_runtime::same_candidate_payload(
                    candidate,
                    &native.publication.candidate,
                )
            {
                return Err(
                    "terminal native publication conflicts with cached signed candidate".into(),
                );
            }
            if native
                .publication
                .candidate
                .frozen
                .as_ref()
                .is_none_or(|cert| cert.reservation != local.original)
                || native.publication.candidate.frozen_material.as_ref() != Some(&local.material)
            {
                return Err(
                    "terminal native publication conflicts with cached Frozen input".into(),
                );
            }
            local.candidate = Some(native.publication.candidate.clone());
            local.frozen_certificate = native.publication.candidate.frozen.clone();
            durable_transaction::write_private_file_durable(&path, &to_cbor(local)?)?;
        }
        if let Some(pending) = &pending {
            if pending.schema_version != 1 {
                return Err("formal writer pending schema".into());
            }
            verify_frozen_material(&pending.original.body, &pending.material)
                .map_err(|e| e.to_string())?;
            // A publication may precede clearing the pending cache. That exact
            // original request is terminal; it cannot create another height.
            let record = anchor.head().record();
            if record.request_digest != pending.original.body.request_digest {
                verify_formal_reservation(
                    &pending.original,
                    recovery_runtime::pending_original_authority(
                        &anchor,
                        recovery.as_ref(),
                        pending,
                    )?,
                    anchor.head(),
                )
                .map_err(|e| e.to_string())?;
            } else if pending.candidate.as_ref().is_none_or(|c| {
                &c.candidate.record != record
                    || c.frozen
                        .as_ref()
                        .is_none_or(|f| f.reservation != pending.original)
                    || c.frozen_material.as_ref() != Some(&pending.material)
            }) {
                return Err(
                    "formal writer terminal pending differs from published original".into(),
                );
            }
        }
        let coordinator = FormalCoordinator::new(
            primary,
            replica,
            anchor.authority().clone(),
            recovery
                .as_ref()
                .map_or(anchor.authority(), |context| context.original_authority())
                .clone(),
            recovery.clone(),
            Some(anchor.head().clone()),
        )
        .map_err(|e| e.to_string())?;
        let mut instance = Self {
            _lock: lock,
            participant_boundary,
            root,
            writer,
            release,
            world,
            anchor,
            coordinator,
            pending,
            poisoned: false,
            qualified_digest,
            business_reader: None,
            recovery,
            attempt_scan: None,
            attempt_scan_complete: false,
            attempt_scan_blocked: None,
            maintenance_session_started: false,
            attempt_reclaim_current: None,
        };
        if let Some((candidate, proof)) =
            read_published_candidate_at(&instance.root, instance.anchor.head().record().position)?
        {
            instance.reclaim_published_attempts(&Published {
                schema_version: 1,
                candidate,
                proof,
            });
        }
        Ok(instance)
    }
    pub fn anchor(&self) -> &VerifiedFormalReadAnchorV1 {
        &self.anchor
    }
    pub fn world(&self) -> &World {
        &self.world
    }
    pub fn with_business_reader(
        mut self,
        reader: std::sync::Arc<dyn oasis7_distfs::controlled_authority::formal::business_index::BusinessIndexNodeReader + Send + Sync>,
    ) -> Result<Self, String> {
        if self.anchor.authority().definition().profile_version != 2 {
            return Err("formal business reader requires explicitly authorized profile 2".into());
        }
        if self.world.state().retained_history_root.is_some() {
            let bytes = super::snapshot_to_cbor(&self.world.snapshot())?;
            let parent = oasis7_runtime::VerifiedFormalRetainedHistoryParentV1::verify(
                &self.anchor,
                &bytes,
            )?;
            self.world
                .attach_verified_formal_history(parent, reader.clone())?;
        }
        self.business_reader = Some(super::formal_business_package::SharedBusinessReader(reader));
        Ok(self)
    }
    pub fn committed_business_nodes(
        &self,
    ) -> Result<
        Vec<oasis7_distfs::controlled_authority::formal::business_index::BusinessIndexNodeWriteV1>,
        String,
    > {
        let publication: Published = read(
            &self
                .root
                .join("published")
                .join(format!("{:020}.cbor", self.anchor.head().record().position)),
        )?;
        if publication.schema_version != 1
            || &publication.candidate.candidate.record != self.anchor.head().record()
            || publication.proof.decision.record != publication.candidate.candidate.record
        {
            return Err("formal business cache lacks exact qualified publication".into());
        }
        verify_record_material(
            &publication.candidate.candidate.record,
            &publication.candidate.material,
        )
        .map_err(|e| e.to_string())?;
        super::formal_business_package::tree(
            &publication.candidate.material,
            self.anchor.head().record(),
            &self.world,
            true,
        )?;
        let envelope =
            super::formal_business_package::envelope(&publication.candidate.material, true)?
                .ok_or("formal business envelope missing")?;
        let writes: Vec<_> = envelope
            .delta
            .node_writes
            .into_iter()
            .chain(
                envelope
                    .retained_history_delta
                    .into_iter()
                    .flat_map(|delta| delta.node_writes),
            )
            .collect();
        for node in &writes {
            if blake3::hash(&node.bytes).to_hex().as_str() != node.digest {
                return Err("formal business cache node hash mismatch".into());
            }
        }
        Ok(writes)
    }
    pub fn committed_execution_record(&self) -> Result<super::ExecutionBridgeRecord, String> {
        let publication: Published = read(
            &self
                .root
                .join("published")
                .join(format!("{:020}.cbor", self.anchor.head().record().position)),
        )?;
        if publication.schema_version != 1
            || &publication.candidate.candidate.record != self.anchor.head().record()
            || publication.proof.decision.record != publication.candidate.candidate.record
        {
            return Err("formal node bootstrap lacks exact qualified publication".into());
        }
        verify_record_material(
            &publication.candidate.candidate.record,
            &publication.candidate.material,
        )
        .map_err(|e| e.to_string())?;
        let record: super::ExecutionBridgeRecord =
            super::formal_business_package::execution_result(
                &publication.candidate.material,
                self.anchor.authority().definition().profile_version == 2,
            )
            .map_err(|_| {
                "formal initial activation requires explicit approved node bootstrap".to_owned()
            })?;
        if record.world_id != self.anchor.head().record().world.world_id
            || record.execution_state_root != self.anchor.head().record().after_state_root
        {
            return Err("formal node result/canonical root mismatch".into());
        }
        Ok(record)
    }
    pub fn committed_initial_bootstrap(
        &self,
    ) -> Result<oasis7_node::NodeExecutionBootstrap, String> {
        if self.anchor.head().record().kind != FormalRecordKindV1::InitialActivation {
            return Err("formal initial bootstrap requested from execution head".into());
        }
        let publication: Published = read(
            &self
                .root
                .join("published")
                .join(format!("{:020}.cbor", self.anchor.head().record().position)),
        )?;
        if publication.schema_version != 1
            || &publication.candidate.candidate.record != self.anchor.head().record()
            || publication.proof.decision.record != publication.candidate.candidate.record
        {
            return Err("formal initial bootstrap lacks exact qualified closure".into());
        }
        verify_record_material(
            &publication.candidate.candidate.record,
            &publication.candidate.material,
        )
        .map_err(|e| e.to_string())?;
        restoration::initial_bootstrap(&publication.candidate.material, &self.world, &self.anchor)
    }
}
