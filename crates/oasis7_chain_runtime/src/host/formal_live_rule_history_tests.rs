//! Real profile 2 signatures, candidate closures and replay from an external
//! origin. A re-signed inconsistent role tests semantics beyond hash matching.
use super::*;
use oasis7_distfs::controlled_authority::replicated_protocol::ArtifactObject;
use oasis7_runtime::{ManifestHistoryLimits, VerifiedFormalRetainedHistoryParentV1};
use rule_history::{Interval, Limits};
use std::cell::Cell;
use std::collections::BTreeMap;

const LIMITS: Limits = Limits {
    positions: 4,
    snapshot_bytes: 128 << 20,
    role_bytes: 32 << 20,
    artifact_bytes: 32 << 20,
    registry_records: 4096,
    publications: 8,
    per_step: ManifestHistoryLimits {
        snapshot_bytes: 32 << 20,
        event_count: 4096,
        event_bytes: 4 << 20,
        hash_bytes: 4 << 20,
    },
};

struct Point {
    world: World,
    anchor: VerifiedFormalReadAnchorV1,
    candidate: FormalCandidateMaterialV1,
    proof: FormalQualifiedCommitProofV1,
}

fn initial() -> (Archive, Point) {
    let (world, anchor, candidate, proof) = governance::history_origin(1);
    let archive = Archive::new(&anchor);
    archive.save(&candidate, &proof);
    (
        archive,
        Point {
            world,
            anchor,
            candidate,
            proof,
        },
    )
}

fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(20)
}

fn requested(p: &Point) -> FormalReadAnchorRefV1 {
    FormalReadAnchorRefV1 {
        position: p.anchor.head().record().position,
        record_id: p.anchor.head().head().record_id,
        active_authority_id: p.anchor.authority().authority_id().unwrap(),
    }
}

fn read(archive: &Archive, target: &Point) -> Result<Interval, FormalReadError> {
    archive
        .resolver
        .rule_interval(&requested(target), LIMITS, deadline(), || false)
}

fn published_path(archive: &Archive, point: &Point) -> std::path::PathBuf {
    archive
        .root
        .join("published")
        .join(format!("{:020}.cbor", requested(point).position))
}

fn assert_unavailable<T>(result: Result<T, FormalReadError>) {
    assert!(matches!(
        result,
        Err(FormalReadError::HistoryUnavailable(_))
    ));
}

fn assert_integrity<T>(result: Result<T, FormalReadError>) {
    assert!(matches!(result, Err(FormalReadError::Integrity(_))));
}

fn assert_internal<T>(result: Result<T, FormalReadError>) {
    assert!(matches!(result, Err(FormalReadError::Internal(_))));
}

fn object(material: &mut ClosedRecord, bytes: Vec<u8>, mut references: Vec<String>) -> String {
    let content_hash = oasis7_runtime::blake3_hex(&bytes);
    if !material
        .objects
        .iter()
        .any(|o| o.content_hash == content_hash)
    {
        references.sort_unstable();
        references.dedup();
        material.objects.push(ArtifactObject {
            content_hash: content_hash.clone(),
            bytes,
            references,
        });
        material
            .objects
            .sort_by(|a, b| a.content_hash.cmp(&b.content_hash));
    }
    content_hash
}

#[derive(Clone, Copy)]
enum Change {
    None,
    WrongRelease,
    WrongRegistry,
    FrozenOnly,
    Governance,
    WrongActionRoot,
    WrongOriginalReferences,
    WrongOriginalVersion,
    EmptyOriginal,
    ChangedApprovalPolicy,
}

// The existing governance fixture retains the one-sided Frozen roles even
// in its output closure. Construct the published two-sided representation
// before signing it anew with the original writer and both endpoints.
fn successor(archive: &Archive, parent: &Point, mode: Change) -> Point {
    successor_with_inputs(archive, parent, mode, vec![])
}

fn successor_with_inputs(
    archive: &Archive,
    parent: &Point,
    mode: Change,
    actions: Vec<oasis7_node::NodeConsensusAction>,
) -> Point {
    let mut world = parent.world.clone();
    let action = governance::action("rules");
    let command =
        matches!(mode, Change::Governance).then(|| governance::signed(&world, &action, 1));
    governance::begin(&mut world);
    if let Some(signature) = command {
        world.submit_governance_action(action, signature);
    }
    governance::execute(&mut world).unwrap();
    if matches!(mode, Change::ChangedApprovalPolicy) {
        // Valid and re-signed, but the strict trace requires one policy.
        let mut policy = world.governance_execution_policy().clone();
        policy.timelock_ticks += 1;
        world.set_governance_execution_policy(policy).unwrap();
    }
    sign_successor(archive, parent, mode, actions, world)
}

fn sign_successor(
    archive: &Archive,
    parent: &Point,
    mode: Change,
    actions: Vec<oasis7_node::NodeConsensusAction>,
    world: World,
) -> Point {
    let has_inputs = !actions.is_empty();
    let (world, _, mut candidate, _) = governance::history_successor_with_actions(
        &parent.world,
        &parent.anchor,
        world,
        &parent.candidate,
        &parent.proof,
        actions,
    );
    let before = parent.world.snapshot();
    let after = world.snapshot();
    let material = &mut candidate.material;
    if !matches!(mode, Change::FrozenOnly) {
        let release = if matches!(mode, Change::WrongRelease) {
            ReleaseSecurityPolicy::production_hardened()
        } else {
            ReleaseSecurityPolicy::default()
        };
        let rules = object(
            material,
            serde_cbor::to_vec(&(
                &before.manifest,
                &after.manifest,
                &before.policies,
                &after.policies,
                &release,
            ))
            .unwrap(),
            vec![],
        );
        let mut registry = after.module_registry.clone();
        if matches!(mode, Change::WrongRegistry) {
            registry.active.insert("unexpected".into(), "v1".into());
        }
        let mut refs = BTreeMap::new();
        for (hash, bytes) in before
            .module_artifact_bytes
            .iter()
            .chain(&after.module_artifact_bytes)
        {
            refs.insert(hash.clone(), object(material, bytes.clone(), vec![]));
        }
        let wasm = object(
            material,
            serde_cbor::to_vec(&(&before.module_registry, &registry, &refs)).unwrap(),
            refs.values().cloned().collect(),
        );
        material.roots.insert(ArtifactRole::Rules, rules);
        material.roots.insert(ArtifactRole::Wasm, wasm);
    }
    candidate.candidate.record.artifact_roots = material.roots.clone();
    if (has_inputs || matches!(mode, Change::EmptyOriginal))
        && !matches!(mode, Change::WrongOriginalVersion)
    {
        candidate.candidate.record.schema_version = 3;
    }
    if matches!(mode, Change::WrongActionRoot) {
        candidate.candidate.record.action_root = fixtures::h(73);
    }
    if matches!(mode, Change::WrongOriginalReferences) {
        let input = &material.roots[&ArtifactRole::Input];
        let entry = material
            .objects
            .iter_mut()
            .find(|o| &o.content_hash == input)
            .unwrap();
        entry
            .references
            .push(material.roots[&ArtifactRole::Rules].clone());
    }
    let record = &candidate.candidate.record;
    verify_record_material(record, material).unwrap();
    let proof = fixtures::qualified_proof(
        record.clone(),
        candidate.frozen.clone(),
        parent.anchor.authority(),
        Some(parent.anchor.head()),
        None,
        4,
        5,
        6,
    );
    candidate.candidate.writer_signature_hex = proof.decision.writer_signature_hex.clone();
    let committed = verify_formal_qualified(
        &proof,
        parent.anchor.authority(),
        Some(parent.anchor.head()),
        None,
    )
    .unwrap();
    let anchor = parent
        .anchor
        .after_verified_commit(parent.anchor.authority().clone(), committed)
        .unwrap();
    let snapshot = world.snapshot();
    let token = VerifiedFormalRetainedHistoryParentV1::verify(
        &anchor,
        &serde_cbor::to_vec(&snapshot).unwrap(),
    )
    .unwrap();
    let world = World::from_verified_formal_snapshot(
        snapshot,
        world.journal().clone(),
        token,
        Arc::new(EmptyNodes),
    )
    .unwrap();
    archive.save(&candidate, &proof);
    Point {
        world,
        anchor,
        candidate,
        proof,
    }
}

#[test]
fn rule_interval_checks_every_signed_position_including_unchanged_manifests() {
    let (archive, first) = initial();
    let second = successor(&archive, &first, Change::Governance);
    let third = successor(&archive, &second, Change::None);
    let result = read(&archive, &third).unwrap();
    assert_eq!(result.origin, first.anchor.checkpoint());
    assert_eq!(result.target, third.anchor.checkpoint());
    assert_eq!(result.steps.len(), 3);
    for (step, point) in result.steps.iter().zip([&first, &second, &third]) {
        let record = point.anchor.head().record();
        assert_eq!(step.position, record.position);
        assert_eq!(step.record_id, point.anchor.head().head().record_id);
        assert_eq!(step.rules_root, record.artifact_roots[&ArtifactRole::Rules]);
        assert_eq!(step.wasm_root, record.artifact_roots[&ArtifactRole::Wasm]);
        assert_eq!(
            step.manifest_hash,
            point.world.current_manifest_hash().unwrap()
        );
    }
    assert!(result.steps[0].publications.is_none());
    for pair in result.steps.windows(2) {
        let changes = pair[1].publications.as_ref().unwrap();
        assert_eq!(changes.from_record, pair[0].record_id);
        assert_eq!(changes.to_record, pair[1].record_id);
        assert!(changes.changes.is_empty());
    }
    assert!(
        archive
            .resolver
            .governance_verified
            .lock()
            .unwrap()
            .is_none()
    );
}

#[test]
fn rule_interval_rejects_qualified_wrong_policy_registry_and_frozen_only_roles() {
    for (mode, expected) in [
        (Change::WrongRelease, "Rules publication mismatch"),
        (Change::WrongRegistry, "Wasm publication mismatch"),
        (Change::FrozenOnly, "Rules publication mismatch"),
    ] {
        let (archive, first) = initial();
        let second = successor(&archive, &first, mode);
        // Ordinary governance replay retains its prior semantics.
        archive
            .resolver
            .replay_exact_origin(&requested(&second), deadline())
            .unwrap();
        let error = read(&archive, &second).unwrap_err();
        assert!(error.to_string().contains(expected), "{error}");
    }
}

#[test]
fn rule_interval_does_not_substitute_a_cached_target_for_a_missing_page() {
    let (archive, first) = initial();
    let second = successor(&archive, &first, Change::None);
    let third = successor(&archive, &second, Change::None);
    archive
        .resolver
        .replay_exact_origin(&requested(&third), deadline())
        .unwrap();
    assert!(
        archive
            .resolver
            .governance_verified
            .lock()
            .unwrap()
            .is_some()
    );
    let middle = published_path(&archive, &second);
    fs::rename(&middle, archive.root.join("unavailable")).unwrap();
    assert_internal(read(&archive, &third));
    archive.save(&second.candidate, &second.proof);
    assert_eq!(read(&archive, &third).unwrap().steps.len(), 3);
    fs::write(&middle, b"truncated publication").unwrap();
    assert_internal(read(&archive, &third));
}

#[test]
fn rule_interval_proves_the_origin_and_rejects_wrong_record_or_authority() {
    let (archive, first) = initial();
    let result = read(&archive, &first).unwrap();
    assert_eq!(result.steps.len(), 1);
    assert_eq!(result.origin, result.target);
    let second = successor(&archive, &first, Change::None);
    let mut wrong = requested(&second);
    wrong.record_id = requested(&first).record_id;
    assert_integrity(
        archive
            .resolver
            .rule_interval(&wrong, LIMITS, deadline(), || false),
    );
    wrong = requested(&second);
    wrong.active_authority_id = "b".repeat(64);
    assert_integrity(
        archive
            .resolver
            .rule_interval(&wrong, LIMITS, deadline(), || false),
    );
    fs::write(published_path(&archive, &first), b"invalid origin").unwrap();
    assert_internal(read(&archive, &first));
    assert_internal(read(&archive, &second));
}

#[test]
fn rule_interval_retains_cumulative_limits_and_rechecks_cancellation() {
    let (archive, first) = initial();
    let second = successor(&archive, &first, Change::None);
    let target = requested(&second);
    let bytes = serde_cbor::to_vec(&first.world.snapshot()).unwrap().len();
    for limits in [
        Limits {
            positions: 1,
            ..LIMITS
        },
        Limits {
            snapshot_bytes: bytes,
            ..LIMITS
        },
        Limits {
            role_bytes: 0,
            ..LIMITS
        },
        Limits {
            per_step: ManifestHistoryLimits {
                hash_bytes: 0,
                ..LIMITS.per_step
            },
            ..LIMITS
        },
    ] {
        assert_unavailable(
            archive
                .resolver
                .rule_interval(&target, limits, deadline(), || false),
        );
    }
    assert_unavailable(
        archive
            .resolver
            .rule_interval(&target, LIMITS, Instant::now(), || false),
    );
    let checks = Cell::new(0);
    archive
        .resolver
        .rule_interval(&target, LIMITS, deadline(), || {
            checks.set(checks.get() + 1);
            false
        })
        .unwrap();
    let calls = checks.get();
    for stop in [1, calls / 2, calls] {
        checks.set(0);
        assert_unavailable(
            archive
                .resolver
                .rule_interval(&target, LIMITS, deadline(), || {
                    checks.set(checks.get() + 1);
                    checks.get() >= stop
                }),
        );
    }
}

#[test]
fn rule_interval_rejects_a_different_world_even_when_requested_position_matches() {
    let (archive, first) = initial();
    let mut second = successor(&archive, &first, Change::None);
    let requested = requested(&second);
    let wrong_world = &mut second.proof.decision.record.world;
    wrong_world.world_id.push_str(".other");
    second.candidate.candidate.record.world = wrong_world.clone();
    archive.save(&second.candidate, &second.proof);
    assert_integrity(
        archive
            .resolver
            .rule_interval(&requested, LIMITS, deadline(), || false),
    );
}

#[test]
fn rule_interval_never_uses_a_local_initial_proof_as_its_own_verifier() {
    let (archive, first) = initial();
    let second = successor(&archive, &first, Change::None);
    let mut proof = first.proof.clone();
    proof.decision.primary.signature_hex = "00".repeat(64);
    archive.save(&first.candidate, &proof);
    assert_integrity(read(&archive, &first));
    assert_integrity(read(&archive, &second));
}

#[test]
fn rule_interval_checks_snapshot_world_chain_and_genesis_even_after_requalification() {
    let (archive, first) = initial();
    let second = successor(&archive, &first, Change::None);
    let base_snapshot = second.world.snapshot();
    for mismatch in 0..3 {
        let mut snapshot = base_snapshot.clone();
        let scope = &mut snapshot.chain_resource_manifest;
        match mismatch {
            0 => scope.world_id.push_str(".other"),
            1 => scope.chain_id.push_str(".other"),
            _ => scope.genesis_ref = None,
        }
        let mut candidate = second.candidate.clone();
        let material = &mut candidate.material;
        let hash = object(material, serde_cbor::to_vec(&snapshot).unwrap(), vec![]);
        material.roots.insert(ArtifactRole::Snapshot, hash.clone());
        material.after_state_root = hash.clone();
        let record = &mut candidate.candidate.record;
        record.after_state_root = hash;
        record.artifact_roots = material.roots.clone();
        verify_record_material(record, material).unwrap();
        let proof = fixtures::qualified_proof(
            record.clone(),
            candidate.frozen.clone(),
            first.anchor.authority(),
            Some(first.anchor.head()),
            None,
            4,
            5,
            6,
        );
        let commit = verify_formal_qualified(
            &proof,
            first.anchor.authority(),
            Some(first.anchor.head()),
            None,
        )
        .unwrap();
        candidate.candidate.writer_signature_hex = proof.decision.writer_signature_hex.clone();
        archive.save(&candidate, &proof);
        let mut target = requested(&second);
        target.record_id = commit.head().record_id;
        let error = archive
            .resolver
            .rule_interval(&target, LIMITS, deadline(), || false)
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("snapshot world, chain or genesis mismatch"),
            "{error}"
        );
    }
}

#[path = "formal_live_rule_pin_tests.rs"]
mod pinned;

#[path = "formal_live_rule_series_tests.rs"]
mod series;

#[path = "formal_live_rule_original_input_tests.rs"]
mod original;
