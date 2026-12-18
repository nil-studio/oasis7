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
    let middle = archive
        .root
        .join("published")
        .join(format!("{:020}.cbor", requested(&second).position));
    fs::rename(&middle, archive.root.join("unavailable")).unwrap();
    assert!(read(&archive, &third).is_err());
    archive.save(&second.candidate, &second.proof);
    assert_eq!(read(&archive, &third).unwrap().steps.len(), 3);
    fs::write(&middle, b"truncated publication").unwrap();
    assert!(read(&archive, &third).is_err());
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
    assert!(
        archive
            .resolver
            .rule_interval(&wrong, LIMITS, deadline(), || false)
            .is_err()
    );
    wrong = requested(&second);
    wrong.active_authority_id = "b".repeat(64);
    assert!(
        archive
            .resolver
            .rule_interval(&wrong, LIMITS, deadline(), || false)
            .is_err()
    );
    let path = archive
        .root
        .join("published")
        .join(format!("{:020}.cbor", requested(&first).position));
    fs::write(&path, b"invalid origin").unwrap();
    assert!(read(&archive, &first).is_err());
    assert!(read(&archive, &second).is_err());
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
        let result = archive
            .resolver
            .rule_interval(&target, limits, deadline(), || false);
        assert!(
            matches!(result, Err(FormalReadError::HistoryUnavailable(_))),
            "{result:?}"
        );
    }
    assert!(
        archive
            .resolver
            .rule_interval(&target, LIMITS, Instant::now(), || false)
            .is_err()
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
        let result = archive
            .resolver
            .rule_interval(&target, LIMITS, deadline(), || {
                checks.set(checks.get() + 1);
                checks.get() >= stop
            });
        assert!(matches!(
            result,
            Err(FormalReadError::HistoryUnavailable(_))
        ));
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
    assert!(
        archive
            .resolver
            .rule_interval(&requested, LIMITS, deadline(), || false)
            .is_err()
    );
}

#[test]
fn rule_interval_never_uses_a_local_initial_proof_as_its_own_verifier() {
    let (archive, first) = initial();
    let second = successor(&archive, &first, Change::None);
    let mut proof = first.proof.clone();
    proof.decision.primary.signature_hex = "00".repeat(64);
    archive.save(&first.candidate, &proof);
    assert!(read(&archive, &first).is_err());
    assert!(read(&archive, &second).is_err());
}

#[test]
fn rule_interval_checks_snapshot_world_chain_and_genesis_even_after_requalification() {
    let (archive, first) = initial();
    let second = successor(&archive, &first, Change::None);
    for mismatch in 0..3 {
        let mut snapshot = second.world.snapshot();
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

mod original {
    use super::*;
    use crate::execution_bridge::formal_package::original_input::{Commitment, Match, Query};
    use oasis7_node::NodeConsensusAction;
    use oasis7_proto::memory_budget::MemoryBudget;
    use oasis7_runtime::{GovernanceFinalityCertificate, ProposalDecision};
    use oasis7_world_service::consensus_action_payload::{
        ConsensusActionPayloadEnvelope, encode_consensus_action_payload,
    };
    use sha2::{Digest, Sha256};

    // Construct real local signatures independently of the queried archive.
    // The archive only attests inclusion of the input, never its application.
    fn certificate() -> GovernanceFinalityCertificate {
        let mut world = World::new();
        let id = world
            .propose_manifest_update(world.manifest().clone(), "author")
            .unwrap();
        world.shadow_proposal(id).unwrap();
        world
            .approve_proposal(id, "reviewer", ProposalDecision::Approve)
            .unwrap();
        world.build_local_finality_certificate(id).unwrap()
    }

    pub(super) fn action(id: u64, cert: &GovernanceFinalityCertificate) -> NodeConsensusAction {
        let payload = ConsensusActionPayloadEnvelope::from_runtime_action(
            Action::ModuleReleaseApplyWithFinality {
                operator_agent_id: "operator".into(),
                request_id: 22,
                finality_certificate: cert.clone(),
            },
        );
        NodeConsensusAction::from_payload(
            id,
            "submitter",
            encode_consensus_action_payload(&payload).unwrap(),
        )
        .unwrap()
    }

    pub(super) fn query<'a>(
        cert: &GovernanceFinalityCertificate,
        memory: &'a MemoryBudget,
    ) -> Query<'a> {
        let bytes = oasis7_wasm_abi::encode_canonical_cbor(cert).unwrap();
        Query {
            expected: Some(Commitment {
                byte_length: bytes.len(),
                sha256: Sha256::digest(bytes).into(),
            }),
            actions: 4,
            per_payload: 1 << 16,
            total_payload: 1 << 17,
            certificate_bytes: 1 << 15,
            scan_bytes: 32 << 20,
            memory,
        }
    }

    fn lookup(
        archive: &Archive,
        point: &Point,
        query: Query<'_>,
    ) -> Result<Match, FormalReadError> {
        archive
            .resolver
            .rule_original_input(&requested(point), LIMITS, query, deadline(), || false)
    }

    pub(super) fn publish(world: &mut World) -> (GovernanceFinalityCertificate, String) {
        let mut manifest = world.manifest().clone();
        // Keep the projected manifest bound to the existing Cognition
        // header so the next real Frozen can use this committed parent.
        manifest.content["module_changes"] = serde_json::json!({});
        assert_eq!(
            &manifest.without_module_changes().unwrap(),
            world.manifest()
        );
        let id = world.propose_manifest_update(manifest, "author").unwrap();
        world.shadow_proposal(id).unwrap();
        world
            .approve_proposal(id, "reviewer", ProposalDecision::Approve)
            .unwrap();
        let cert = world.build_local_finality_certificate(id).unwrap();
        let applied = world.apply_proposal_with_finality(id, &cert).unwrap();
        assert_ne!(applied, cert.manifest_hash);
        (cert, applied)
    }

    // The signed record contains both the input and a publication. The World
    // fixture applies the proposal independently of the Node action. Matching
    // the pair must never be interpreted as proving the action caused it.
    pub(super) fn published(
        archive: &Archive,
        parent: &Point,
        edit: impl FnOnce(&mut GovernanceFinalityCertificate, &str),
    ) -> (Point, GovernanceFinalityCertificate) {
        let mut world = parent.world.clone();
        governance::begin(&mut world);
        governance::execute(&mut world).unwrap();
        let (mut cert, applied) = publish(&mut world);
        edit(&mut cert, &applied);
        let point = sign_successor(
            archive,
            parent,
            Change::None,
            vec![action(41, &cert)],
            world,
        );
        (point, cert)
    }

    #[test]
    fn published_input_matches_the_approved_hash_only_at_the_target() {
        let (archive, first) = initial();
        let (second, cert) = published(&archive, &first, |_, _| {});
        let memory = MemoryBudget::new(256 << 20, 0).unwrap();
        let q = query(&cert, &memory);
        let target = requested(&second);
        let matched = archive
            .resolver
            .rule_published_input(&target, LIMITS, q, deadline(), || false)
            .unwrap();
        assert_eq!(matched.history.input.node_action_id, 41);
        let facts = matched
            .history
            .interval
            .steps
            .last()
            .unwrap()
            .publications
            .as_ref()
            .unwrap();
        let change = &facts.changes[matched.change_index];
        assert_eq!(facts.position, target.position);
        assert_eq!(change.proposal_id, cert.proposal_id);
        assert_eq!(change.proposal_hash, cert.manifest_hash);
        assert_ne!(change.applied_hash, cert.manifest_hash);
        assert_eq!(memory.used(), matched.history.input.certificate.capacity());
        drop(matched);
        let third = successor_with_inputs(&archive, &second, Change::None, vec![action(42, &cert)]);
        assert!(matches!(
            archive.resolver.rule_published_input(&requested(&third), LIMITS, q, deadline(), || false),
            Err(FormalReadError::HistoryUnavailable(reason))
                if reason.contains("no publication for certificate proposal")
        ));
        assert_eq!(memory.used(), 0);
    }

    #[test]
    fn published_input_refuses_another_id_or_the_projected_manifest() {
        let memory = MemoryBudget::new(256 << 20, 0).unwrap();
        for change_id in [false, true] {
            let (archive, first) = initial();
            let (second, cert) = published(&archive, &first, |cert, applied| {
                if change_id {
                    cert.proposal_id += 1;
                } else {
                    cert.manifest_hash = applied.to_owned();
                }
            });
            let q = query(&cert, &memory);
            let target = requested(&second);
            // The existing joint reader still reports independent observations.
            archive
                .resolver
                .rule_joint_history(&target, LIMITS, q, deadline(), || false)
                .unwrap();
            let reason = if change_id {
                "no publication for certificate proposal"
            } else {
                "certificate differs from approved proposal"
            };
            assert!(matches!(
                archive.resolver.rule_published_input(&target, LIMITS, q, deadline(), || false),
                Err(FormalReadError::HistoryUnavailable(message)) if message.contains(reason)
            ));
            assert_eq!(memory.used(), 0);
        }
    }

    #[test]
    fn published_input_honors_legacy_signer_threshold() {
        let (archive, first) = initial();
        let (second, cert) = published(&archive, &first, |cert, _| {
            cert.threshold = cert.effective_min_unique_signers();
            cert.min_unique_signers = 0;
        });
        let memory = MemoryBudget::new(256 << 20, 0).unwrap();
        drop(
            archive
                .resolver
                .rule_published_input(
                    &requested(&second),
                    LIMITS,
                    query(&cert, &memory),
                    deadline(),
                    || false,
                )
                .unwrap(),
        );
        assert_eq!(memory.used(), 0);
    }

    #[test]
    fn published_input_compares_applied_finality_to_original_certificate() {
        let memory = MemoryBudget::new(256 << 20, 0).unwrap();
        for field in ["height", "minimum", "signer"] {
            let (archive, first) = initial();
            let (second, cert) = published(&archive, &first, |cert, _| match field {
                "height" => cert.consensus_height ^= 1,
                "minimum" => {
                    let changed = cert.effective_min_unique_signers().checked_add(1).unwrap();
                    cert.min_unique_signers = changed;
                    cert.threshold = changed;
                }
                _ => {
                    let (_, signature) = cert.signatures.pop_first().unwrap();
                    cert.signatures
                        .insert("substituted-signer".into(), signature);
                }
            });
            let q = query(&cert, &memory);
            let target = requested(&second);
            drop(
                archive
                    .resolver
                    .rule_joint_history(&target, LIMITS, q, deadline(), || false)
                    .unwrap(),
            );
            assert!(
                matches!(
                    archive.resolver.rule_published_input(&target, LIMITS, q, deadline(), || false),
                    Err(FormalReadError::HistoryUnavailable(msg)) if msg.contains("certificate differs from applied finality")
                ),
                "{field}"
            );
            assert_eq!(memory.used(), 0);
        }
    }

    #[test]
    fn published_input_releases_original_on_final_cancellation() {
        let (archive, first) = initial();
        let (second, cert) = published(&archive, &first, |_, _| {});
        let target = requested(&second);
        let memory = MemoryBudget::new(256 << 20, 0).unwrap();
        let q = query(&cert, &memory);
        let checks = Cell::new(0usize);
        let run = |stop| {
            checks.set(0);
            archive
                .resolver
                .rule_published_input(&target, LIMITS, q, deadline(), || {
                    checks.set(checks.get() + 1);
                    checks.get() == stop
                })
        };
        drop(run(usize::MAX).unwrap());
        let last = checks.get();
        assert!(last > 1);
        assert!(matches!(
            run(last),
            Err(FormalReadError::HistoryUnavailable(message)) if message.contains("cancelled")
        ));
        assert_eq!(checks.get(), last);
        assert_eq!(memory.used(), 0);
    }

    #[test]
    fn joint_history_reads_the_exact_target_without_inferring_application() {
        let (archive, first) = initial();
        let cert = certificate();
        let second = successor_with_inputs(&archive, &first, Change::None, vec![action(7, &cert)]);
        let third = successor_with_inputs(&archive, &second, Change::None, vec![action(31, &cert)]);
        let memory = MemoryBudget::new(256 << 20, 0).unwrap();
        let q = query(&cert, &memory);
        let result = archive
            .resolver
            .rule_joint_history(&requested(&third), LIMITS, q, deadline(), || false)
            .unwrap();
        assert_eq!(result.interval.origin, first.anchor.checkpoint());
        assert_eq!(result.interval.target, third.anchor.checkpoint());
        assert_eq!(result.interval.steps.len(), 3);
        assert_eq!(result.input.node_action_id, 31);
        assert_eq!(result.input.position, result.interval.steps[2].position);
        assert_eq!(
            result.input.certificate.as_slice(),
            oasis7_wasm_abi::encode_canonical_cbor(&cert).unwrap()
        );
        for step in &result.interval.steps[1..] {
            assert!(step.publications.as_ref().unwrap().changes.is_empty());
        }
        assert_eq!(memory.used(), result.input.certificate.capacity());
        drop(result);
        let fourth = successor(&archive, &third, Change::None);
        for point in [&first, &fourth] {
            assert!(matches!(
                archive.resolver.rule_joint_history(
                    &requested(point),
                    LIMITS,
                    q,
                    deadline(),
                    || false,
                ),
                Err(FormalReadError::HistoryUnavailable(_))
            ));
        }
        assert_eq!(memory.used(), 0);
    }

    #[test]
    fn joint_history_rejects_an_earlier_policy_change_even_when_the_target_matches() {
        let (archive, first) = initial();
        let second = successor(&archive, &first, Change::ChangedApprovalPolicy);
        let cert = certificate();
        let third = successor_with_inputs(&archive, &second, Change::None, vec![action(42, &cert)]);
        let memory = MemoryBudget::new(256 << 20, 0).unwrap();
        let q = query(&cert, &memory);
        // Both independent observations remain available. Checking only the
        // final pair would miss the unsupported first transition.
        assert_eq!(read(&archive, &third).unwrap().steps.len(), 3);
        assert_eq!(lookup(&archive, &third, q).unwrap().node_action_id, 42);
        let error = archive
            .resolver
            .rule_joint_history(&requested(&third), LIMITS, q, deadline(), || false)
            .unwrap_err();
        assert!(
            matches!(error, FormalReadError::Integrity(ref message)
            if message.contains("unsupported approval history boundary")),
            "{error}"
        );
        assert_eq!(memory.used(), 0);
    }

    #[test]
    fn joint_history_releases_the_input_on_failed_final_admission() {
        let (archive, first) = initial();
        let cert = certificate();
        let second = successor_with_inputs(&archive, &first, Change::None, vec![action(8, &cert)]);
        let memory = MemoryBudget::new(256 << 20, 0).unwrap();
        let q = query(&cert, &memory);
        let target = requested(&second);
        let mut wrong = target.clone();
        wrong.active_authority_id = "b".repeat(64);
        assert!(
            archive
                .resolver
                .rule_joint_history(&wrong, LIMITS, q, deadline(), || false)
                .is_err()
        );
        assert_eq!(memory.used(), 0);
        for (limits, query) in [
            (
                Limits {
                    positions: 1,
                    ..LIMITS
                },
                q,
            ),
            (LIMITS, Query { scan_bytes: 0, ..q }),
        ] {
            assert!(matches!(
                archive
                    .resolver
                    .rule_joint_history(&target, limits, query, deadline(), || false,),
                Err(FormalReadError::HistoryUnavailable(_))
            ));
            assert_eq!(memory.used(), 0);
        }
        let total = Cell::new(0);
        archive
            .resolver
            .rule_joint_history(&target, LIMITS, q, deadline(), || {
                total.set(total.get() + 1);
                false
            })
            .unwrap();
        assert_eq!(memory.used(), 0);
        let checks = Cell::new(0);
        let held = Cell::new(false);
        let result = archive
            .resolver
            .rule_joint_history(&target, LIMITS, q, deadline(), || {
                checks.set(checks.get() + 1);
                if checks.get() == total.get() {
                    held.set(memory.used() > 0);
                    return true;
                }
                false
            });
        assert!(held.get());
        assert!(matches!(
            result,
            Err(FormalReadError::HistoryUnavailable(_))
        ));
        assert_eq!(memory.used(), 0);
    }

    #[test]
    fn original_input_accepts_one_signed_action_at_its_exact_byte_limits() {
        let (archive, first) = initial();
        let cert = certificate();
        let actions = vec![action(13, &cert)];
        let n = actions[0].payload_cbor.len();
        let input = serde_cbor::to_vec(&actions).unwrap();
        let width = std::mem::size_of::<oasis7_runtime::WorldEvent>().max(256);
        let limits = oasis7_runtime::ObserverReadLimits::default();
        assert!(n <= limits.max_single_allocation_bytes / width);
        World::validate_offline_cbor_budget(&input, limits).unwrap();
        let point = successor_with_inputs(&archive, &first, Change::None, actions);
        let memory = MemoryBudget::new(256 << 20, 0).unwrap();
        let q = Query {
            actions: 1,
            per_payload: n,
            total_payload: n,
            ..query(&cert, &memory)
        };
        let found = lookup(&archive, &point, q).unwrap_or_else(|error| {
            panic!(
                "input={} payload={n} WorldEvent={width}: {error:?}",
                input.len()
            )
        });
        assert_eq!((found.action_index, found.node_action_id), (0, 13));
        drop(found);
        for limited in [
            Query {
                per_payload: n - 1,
                ..q
            },
            Query {
                total_payload: n - 1,
                ..q
            },
        ] {
            assert!(matches!(lookup(&archive, &point, limited),
                Err(FormalReadError::HistoryUnavailable(message)) if message.contains("action count or payload limit")));
        }
        assert_eq!(memory.used(), 0);
    }

    #[test]
    fn original_input_returns_the_unique_matching_action_only_at_the_requested_cut() {
        let (archive, first) = initial();
        let cert = certificate();
        let mut other = cert.clone();
        other
            .signatures
            .values_mut()
            .next()
            .unwrap()
            .replace_range(23..25, "ab");
        other.proposal_id += 1;
        let point = successor_with_inputs(
            &archive,
            &first,
            Change::None,
            vec![action(7, &other), action(41, &cert)],
        );
        let memory = MemoryBudget::new(256 << 20, 0).unwrap();
        let q = query(&cert, &memory);
        let found = lookup(&archive, &point, q).unwrap();
        assert_eq!(
            (found.position, found.action_index, found.node_action_id),
            (2, 1, 41)
        );
        assert_eq!(
            found.certificate.as_slice(),
            oasis7_wasm_abi::encode_canonical_cbor(&cert).unwrap()
        );
        assert_eq!(memory.used(), found.certificate.capacity());
        drop(found);
        assert_eq!(memory.used(), 0);
        let next = successor(&archive, &point, Change::None);
        assert!(matches!(
            lookup(&archive, &next, q),
            Err(FormalReadError::HistoryUnavailable(_))
        ));
        assert!(matches!(
            lookup(&archive, &first, q),
            Err(FormalReadError::HistoryUnavailable(_))
        ));
        assert!(lookup(&archive, &point, q).is_ok());
    }

    #[test]
    fn original_input_distinguishes_missing_and_inconsistent_evidence() {
        let (archive, first) = initial();
        let cert = certificate();
        let memory = MemoryBudget::new(256 << 20, 0).unwrap();
        let q = query(&cert, &memory);
        let point = successor_with_inputs(&archive, &first, Change::None, vec![action(3, &cert)]);
        assert!(
            matches!(lookup(&archive, &point, Query { expected: None, ..q }),
            Err(FormalReadError::HistoryUnavailable(message)) if message.contains("commitment"))
        );
        for change_length in [true, false] {
            let mut wrong = q;
            let reference = wrong.expected.as_mut().unwrap();
            if change_length {
                reference.byte_length += 1;
            } else {
                reference.sha256[0] ^= 1;
            }
            assert!(matches!(lookup(&archive, &point, wrong),
                Err(FormalReadError::Integrity(message)) if message.contains("commitment mismatch")));
        }
        let duplicate = successor_with_inputs(
            &archive,
            &first,
            Change::None,
            vec![action(3, &cert), action(4, &cert)],
        );
        assert!(matches!(lookup(&archive, &duplicate, q),
            Err(FormalReadError::Integrity(message)) if message.contains("ambiguous")));
        let mut missing = cert.clone();
        missing.signatures.clear();
        let no_signatures =
            successor_with_inputs(&archive, &first, Change::None, vec![action(5, &missing)]);
        assert!(matches!(lookup(&archive, &no_signatures, q),
            Err(FormalReadError::Integrity(message)) if message.contains("signature material")));
        assert_eq!(memory.used(), 0);
    }

    #[test]
    fn original_input_does_not_upgrade_a_legacy_payload_or_accept_a_substitution() {
        let cert = certificate();
        let (archive, first) = initial();
        let memory = MemoryBudget::new(256 << 20, 0).unwrap();
        let q = query(&cert, &memory);
        let legacy = Action::ModuleReleaseApplyWithFinality {
            operator_agent_id: "operator".into(),
            request_id: 22,
            finality_certificate: cert.clone(),
        };
        let raw = NodeConsensusAction::from_payload(
            13,
            "submitter",
            serde_cbor::to_vec(&legacy).unwrap(),
        )
        .unwrap();
        let point = successor_with_inputs(&archive, &first, Change::None, vec![raw]);
        assert!(matches!(lookup(&archive, &point, q),
            Err(FormalReadError::Integrity(message)) if message.contains("non-exact")));
        let mut changed = cert;
        changed.consensus_height += 1;
        let point =
            successor_with_inputs(&archive, &first, Change::None, vec![action(13, &changed)]);
        assert!(matches!(lookup(&archive, &point, q),
            Err(FormalReadError::Integrity(message)) if message.contains("commitment mismatch")));
        assert_eq!(memory.used(), 0);
    }

    #[test]
    fn original_input_rejects_resigned_inconsistent_action_roots_and_role_references() {
        let cert = certificate();
        let memory = MemoryBudget::new(256 << 20, 0).unwrap();
        for change in [
            Change::WrongActionRoot,
            Change::WrongOriginalReferences,
            Change::WrongOriginalVersion,
        ] {
            let (archive, first) = initial();
            let point = successor_with_inputs(&archive, &first, change, vec![action(10, &cert)]);
            assert!(read(&archive, &point).is_ok());
            assert!(matches!(
                lookup(&archive, &point, query(&cert, &memory)),
                Err(FormalReadError::Integrity(_))
            ));
            assert_eq!(memory.used(), 0);
        }
    }

    #[test]
    fn original_input_rejects_substituted_target_and_invalid_archive_signature() {
        let (archive, first) = initial();
        let cert = certificate();
        let memory = MemoryBudget::new(256 << 20, 0).unwrap();
        let q = query(&cert, &memory);
        let mut point =
            successor_with_inputs(&archive, &first, Change::None, vec![action(19, &cert)]);
        let mut target = requested(&point);
        target.record_id = fixtures::h(72);
        assert!(
            archive
                .resolver
                .rule_original_input(&target, LIMITS, q, deadline(), || false)
                .is_err()
        );
        target = requested(&point);
        target.active_authority_id = fixtures::h(73);
        assert!(
            archive
                .resolver
                .rule_original_input(&target, LIMITS, q, deadline(), || false)
                .is_err()
        );
        point.proof.decision.primary.signature_hex = "00".repeat(64);
        archive.save(&point.candidate, &point.proof);
        assert!(lookup(&archive, &point, q).is_err());
        assert_eq!(memory.used(), 0);
    }

    #[test]
    fn original_input_checks_all_limits_and_drops_partial_matches_on_cancel() {
        let (archive, first) = initial();
        let cert = certificate();
        let memory = MemoryBudget::new(256 << 20, 0).unwrap();
        let q = query(&cert, &memory);
        let mut other = cert.clone();
        other.proposal_id += 1;
        let point = successor_with_inputs(
            &archive,
            &first,
            Change::None,
            vec![action(12, &cert), action(15, &other)],
        );
        let empty = MemoryBudget::new(0, 0).unwrap();
        for limited in [
            Query { actions: 1, ..q },
            Query {
                per_payload: 1,
                ..q
            },
            Query {
                total_payload: 1,
                ..q
            },
            Query {
                certificate_bytes: 1,
                ..q
            },
            Query {
                memory: &empty,
                ..q
            },
            Query { scan_bytes: 1, ..q },
        ] {
            assert!(matches!(
                lookup(&archive, &point, limited),
                Err(FormalReadError::HistoryUnavailable(_))
            ));
            assert_eq!(memory.used(), 0);
        }
        let target = requested(&point);
        let baseline = Cell::new(0);
        archive
            .resolver
            .rule_original_input(&target, LIMITS, q, deadline(), || {
                baseline.set(baseline.get() + 1);
                false
            })
            .unwrap();
        assert_eq!(memory.used(), 0);
        for stop in [1, baseline.get() / 2, baseline.get() - 1] {
            let checks = Cell::new(0);
            let result =
                archive
                    .resolver
                    .rule_original_input(&target, LIMITS, q, deadline(), || {
                        checks.set(checks.get() + 1);
                        checks.get() >= stop
                    });
            assert!(matches!(
                result,
                Err(FormalReadError::HistoryUnavailable(_))
            ));
            assert_eq!(memory.used(), 0);
        }
    }
}
