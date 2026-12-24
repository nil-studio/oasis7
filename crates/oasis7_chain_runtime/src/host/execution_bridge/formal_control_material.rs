//! Build isolated participant inputs, separate from the unsigned preview
//! check. A checked preview never substitutes for live admission or Frozen.
use super::super::{formal_node_hook::ControlOriginal, formal_writer::control::ControlPreview};
use super::*;

/// Build from the actual parent of an isolated participant writer.
pub(in super::super) fn participant_material(
    authority: &VerifiedAuthorityV1,
    parent: &VerifiedFormalCommitV1,
    input: &ControlOriginal<'_>,
    world: &World,
    release: &ReleaseSecurityPolicy,
) -> Result<(FormalFrozenBodyV1, ClosedRecord), String> {
    freeze_material_inner(
        authority,
        parent,
        FrozenInput::Participant(input),
        world,
        release,
        None,
        None,
        None,
        None,
        None,
    )
}

pub(in super::super) fn check(
    authority: &VerifiedAuthorityV1,
    parent: &VerifiedFormalCommitV1,
    original: &ControlOriginal<'_>,
    world: &World,
    release: &ReleaseSecurityPolicy,
    preview: &ControlPreview,
) -> Result<FormalFrozenBodyV1, String> {
    let continuation = original.continuation();
    if preview.parent != parent.head()
        || preview.action_root != continuation.context.action_root
        || preview.payload_digest != blake3_hex(&to_cbor(&continuation.context.committed_actions)?)
    {
        return Err("participant control preview differs from proposed Node input".into());
    }

    let build = |before: &World| build_original(authority, parent, original, before, release);
    let (body, material) = build(world)?;
    let restored = check_closure(&body, &material, parent, continuation, release, preview)?;
    // Rebuild with the same checked Node input and the decoded prestate,
    // not a new preview, self-declared manifest, or caller-provided roots.
    let (expected, rebuilt) = build(&restored)?;
    if expected != body || rebuilt != material {
        return Err("participant control Frozen material did not round trip".into());
    }
    Ok(body)
}

fn check_closure(
    body: &FormalFrozenBodyV1,
    material: &ClosedRecord,
    parent: &VerifiedFormalCommitV1,
    original: &NodeLocalExecutionContinuation,
    release: &ReleaseSecurityPolicy,
    preview: &ControlPreview,
) -> Result<World, String> {
    verify_frozen_material(body, material).map_err(|error| error.to_string())?;
    let record = parent.record();
    if body.schema_version != 1
        || body.handoff.is_some()
        || body.world != record.world
        || body.parent != parent.head()
        || record.position.checked_add(1) != Some(body.next_position)
        || body.pre_state_root != record.after_state_root
        || body.governing_manifest_digest != record.governing_manifest_digest
        || body.execution_policy_digest != record.execution_policy_digest
        || body.payload_digest != preview.payload_digest
        || material.roots.get(&ArtifactRole::Input) != Some(&preview.payload_digest)
        || material.roots.get(&ArtifactRole::Journal)
            != record.artifact_roots.get(&ArtifactRole::Journal)
        || body.request_digest
            != blake3_hex(&to_cbor((
                "oasis7.formal.node_request.v1",
                &record.world,
                original,
            ))?)
    {
        return Err("participant control Frozen body differs from checked input".into());
    }
    let payload = capture::object(material, &preview.payload_digest)?;
    if payload != to_cbor(&original.context.committed_actions)? {
        return Err("participant control Frozen action bytes differ".into());
    }
    let manifest: FormalExecutionManifestV1 =
        capture::decode_role(material, ArtifactRole::ExecutionManifest)?;
    if manifest.schema_version != 1
        || manifest.domain != "oasis7.formal.execution_input.v1"
        || manifest.world != record.world
        || manifest.parent != body.parent
        || manifest.authority_id != body.authority_id
        || manifest.activation_ref != body.activation_ref
        || &manifest.continuation != original
        || &manifest.release_security_policy != release
        || manifest.native_environment_ref.is_some()
        || manifest.business_tree.is_some()
        || manifest.parent_qualified.is_some()
        || manifest.durable_set_transition.is_some()
    {
        return Err("participant control Frozen execution manifest mismatch".into());
    }
    let snapshot = capture::decode_snapshot_role(material, ArtifactRole::Snapshot)?;
    let journal = capture::decode_journal_role(material, ArtifactRole::Journal)?;
    oasis7_runtime_world_host::world::from_snapshot(snapshot, journal)
        .map(|world| world.with_release_security_policy(release.clone()))
        .map_err(|error| format!("participant control Frozen predecessor restore: {error:?}"))
}

fn build_original(
    authority: &VerifiedAuthorityV1,
    parent: &VerifiedFormalCommitV1,
    original: &ControlOriginal<'_>,
    before: &World,
    release: &ReleaseSecurityPolicy,
) -> Result<(FormalFrozenBodyV1, ClosedRecord), String> {
    freeze_material_inner(
        authority,
        parent,
        FrozenInput::Control(original, None),
        before,
        release,
        None,
        None,
        None,
        None,
        None,
    )
}

pub(in super::super) fn check_reopen(
    origin: &VerifiedFormalReadAnchorV1,
    original: &ControlOriginal<'_>,
    genesis: &World,
    release: &ReleaseSecurityPolicy,
    preview: &ControlPreview,
    prior: Option<&DetachedControlJournal>,
) -> Result<FormalFrozenBodyV1, String> {
    let Some(prior) = prior else {
        return check(
            origin.authority(),
            origin.head(),
            original,
            genesis,
            release,
            preview,
        );
    };
    let (body, _) = replay_material(origin, original, genesis, release, prior)?;
    if body.parent != preview.parent
        || body.payload_digest != preview.payload_digest
        || original.continuation().context.action_root != preview.action_root
    {
        return Err("control successor differs from historical input".into());
    }
    Ok(body)
}

/// Derive a historical control-only closure, never a live reservation.
/// Only the same-tick control registry and Journal may advance between
/// these cuts. Manifest and module context remain those of the genesis.
pub(in super::super) fn replay_material(
    origin: &VerifiedFormalReadAnchorV1,
    original: &ControlOriginal<'_>,
    genesis: &World,
    release: &ReleaseSecurityPolicy,
    prior: &DetachedControlJournal,
) -> Result<(FormalFrozenBodyV1, ClosedRecord), String> {
    freeze_material_inner(
        origin.authority(),
        origin.head(),
        FrozenInput::Control(original, Some(prior)),
        genesis,
        release,
        None,
        None,
        None,
        None,
        None,
    )
}

#[cfg(test)]
#[cfg_attr(not(feature = "test_tier_full"), allow(dead_code))]
pub(in super::super) fn fixture_material(
    origin: &VerifiedFormalReadAnchorV1,
    original: &ControlOriginal<'_>,
    before: &World,
    release: &ReleaseSecurityPolicy,
) -> Result<(FormalFrozenBodyV1, ClosedRecord), String> {
    build_original(origin.authority(), origin.head(), original, before, release)
}
