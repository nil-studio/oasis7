//! Exact candidate restoration with operation-local original Snapshot bytes.
use super::*;

pub(super) fn restore(
    candidate: &FormalCandidateMaterialV1,
    release: &ReleaseSecurityPolicy,
) -> Result<World, String> {
    let expanded_snapshot =
        oasis7_distfs::controlled_authority::formal::verify_record_material_retaining_snapshot(
            &candidate.candidate.record,
            &candidate.material,
        )
        .map_err(|e| e.to_string())?;
    let snapshot: Snapshot = match expanded_snapshot {
        Some(bytes) => oasis7_world_state::codec::snapshot_from_cbor(&bytes)
            .map_err(|error| error.to_string())?,
        None => capture::decode_snapshot_role(&candidate.material, ArtifactRole::Snapshot)?,
    };
    let journal: Journal =
        capture::decode_journal_role(&candidate.material, ArtifactRole::Journal)?;
    control::check_live_restore(&snapshot, &journal)?;
    let world = oasis7_runtime_world_host::world::from_snapshot(snapshot, journal)
        .map_err(|e| format!("{e:?}"))?
        .with_release_security_policy(release.clone());
    if blake3_hex(&snapshot_to_cbor(&world.snapshot())?)
        != candidate.candidate.record.after_state_root
    {
        return Err("formal writer restored candidate root mismatch".into());
    }
    super::super::formal_business_package::tree(
        &candidate.material,
        &candidate.candidate.record,
        &world,
        false,
    )?;
    Ok(world)
}
pub(super) fn restore_qualified(
    candidate: &FormalCandidateMaterialV1,
    release: &ReleaseSecurityPolicy,
    anchor: &VerifiedFormalReadAnchorV1,
    reader: std::sync::Arc<dyn business_index::BusinessIndexNodeReader + Send + Sync>,
) -> Result<World, String> {
    let expanded_snapshot =
        oasis7_distfs::controlled_authority::formal::verify_record_material_retaining_snapshot(
            &candidate.candidate.record,
            &candidate.material,
        )
        .map_err(|e| e.to_string())?;
    if &candidate.candidate.record != anchor.head().record() {
        return Err("formal restore candidate differs from qualified anchor".into());
    }
    let snapshot: Snapshot = match expanded_snapshot {
        Some(bytes) => oasis7_world_state::codec::snapshot_from_cbor(&bytes)
            .map_err(|error| error.to_string())?,
        None => capture::decode_snapshot_role(&candidate.material, ArtifactRole::Snapshot)?,
    };
    let journal: Journal =
        capture::decode_journal_role(&candidate.material, ArtifactRole::Journal)?;
    if anchor.authority().definition().profile_version != 2 {
        control::check_live_restore(&snapshot, &journal)?;
    }
    if snapshot.state.retained_history_root.is_none() {
        if anchor.authority().definition().profile_version == 2 {
            return Err("profile2 native restore requires retained-history descriptor".into());
        }
        return restore(candidate, release);
    }
    let bytes = snapshot_to_cbor(&snapshot)?;
    let parent = oasis7_runtime::VerifiedFormalRetainedHistoryParentV1::verify(anchor, &bytes)?;
    let world = oasis7_runtime_world_host::world::from_verified_formal_snapshot(
        snapshot, journal, parent, reader,
    )
    .map_err(|e| format!("{e:?}"))?
    .with_release_security_policy(release.clone());
    super::super::formal_business_package::tree(
        &candidate.material,
        &candidate.candidate.record,
        &world,
        false,
    )?;
    Ok(world)
}

pub(super) fn lock_writer(root: &Path, create: bool) -> Result<std::fs::File, String> {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(create)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(root.join("writer.lock"))
        .map_err(|e| e.to_string())?;
    if !lock.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err("formal writer lock is not a regular file".into());
    }
    crate::controlled_live_config::require_private_owned(&root.join("writer.lock"), false)?;
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err("formal writer directory is occupied".into());
    }
    Ok(lock)
}

pub(super) fn initial_bootstrap(
    material: &ClosedRecord,
    world: &World,
    anchor: &VerifiedFormalReadAnchorV1,
) -> Result<oasis7_node::NodeExecutionBootstrap, String> {
    let result: super::super::formal_initial::InitialResultV1 =
        super::super::formal_business_package::execution_result(
            material,
            anchor.authority().definition().profile_version == 2,
        )
        .map_err(|_| "formal initial Node bootstrap was not externally committed".to_owned())?;
    let bootstrap = result.node_bootstrap;
    if result.schema_version != 1
        || result.domain != "oasis7.formal.initial_node_result.v1"
        || result.world != anchor.head().record().world
        || result.state_root != anchor.head().record().after_state_root
        || result.logical_tick != world.state().time
        || bootstrap.height != result.logical_tick
        || bootstrap.execution_state_root != result.state_root
        || bootstrap.consensus_block_hash.trim().is_empty()
        || bootstrap.execution_block_hash.trim().is_empty()
    {
        return Err(
            "formal initial Node bootstrap differs from authenticated World boundary".into(),
        );
    }
    Ok(oasis7_node::NodeExecutionBootstrap {
        height: bootstrap.height,
        consensus_block_hash: bootstrap.consensus_block_hash,
        execution_block_hash: bootstrap.execution_block_hash,
        execution_state_root: bootstrap.execution_state_root,
    })
}
