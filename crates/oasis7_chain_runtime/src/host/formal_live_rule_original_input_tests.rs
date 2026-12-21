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
fn budget() -> MemoryBudget {
    MemoryBudget::new(16 << 20, 0).unwrap()
}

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

fn lookup(archive: &Archive, point: &Point, query: Query<'_>) -> Result<Match, FormalReadError> {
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
    let memory = budget();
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
    let memory = budget();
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
    let memory = budget();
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
    let memory = budget();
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
    let memory = budget();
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
    let memory = budget();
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
        assert_unavailable(archive.resolver.rule_joint_history(
            &requested(point),
            LIMITS,
            q,
            deadline(),
            || false,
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
    let memory = budget();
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
    let memory = budget();
    let q = query(&cert, &memory);
    let target = requested(&second);
    let mut wrong = target.clone();
    wrong.active_authority_id = "b".repeat(64);
    assert_integrity(
        archive
            .resolver
            .rule_joint_history(&wrong, LIMITS, q, deadline(), || false),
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
        assert_unavailable(archive.resolver.rule_joint_history(
            &target,
            limits,
            query,
            deadline(),
            || false,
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
    assert_unavailable(result);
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
    let memory = budget();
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
    let memory = budget();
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
    assert_unavailable(lookup(&archive, &next, q));
    assert_unavailable(lookup(&archive, &first, q));
    assert_eq!(lookup(&archive, &point, q).unwrap().node_action_id, 41);
}

#[test]
fn original_input_distinguishes_missing_and_inconsistent_evidence() {
    let (archive, first) = initial();
    let cert = certificate();
    let memory = budget();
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
    let memory = budget();
    let q = query(&cert, &memory);
    let legacy = Action::ModuleReleaseApplyWithFinality {
        operator_agent_id: "operator".into(),
        request_id: 22,
        finality_certificate: cert.clone(),
    };
    let raw =
        NodeConsensusAction::from_payload(13, "submitter", serde_cbor::to_vec(&legacy).unwrap())
            .unwrap();
    let point = successor_with_inputs(&archive, &first, Change::None, vec![raw]);
    assert!(matches!(lookup(&archive, &point, q),
        Err(FormalReadError::Integrity(message)) if message.contains("non-exact")));
    let mut changed = cert;
    changed.consensus_height += 1;
    let point = successor_with_inputs(&archive, &first, Change::None, vec![action(13, &changed)]);
    assert!(matches!(lookup(&archive, &point, q),
        Err(FormalReadError::Integrity(message)) if message.contains("commitment mismatch")));
    assert_eq!(memory.used(), 0);
}

#[test]
fn original_input_rejects_resigned_inconsistent_action_roots_and_role_references() {
    let cert = certificate();
    let memory = budget();
    for change in [
        Change::WrongActionRoot,
        Change::WrongOriginalReferences,
        Change::WrongOriginalVersion,
    ] {
        let (archive, first) = initial();
        let point = successor_with_inputs(&archive, &first, change, vec![action(10, &cert)]);
        assert_eq!(read(&archive, &point).unwrap().steps.len(), 2);
        assert_integrity(lookup(&archive, &point, query(&cert, &memory)));
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn original_input_rejects_substituted_target_and_invalid_archive_signature() {
    let (archive, first) = initial();
    let cert = certificate();
    let memory = budget();
    let q = query(&cert, &memory);
    let mut point = successor_with_inputs(&archive, &first, Change::None, vec![action(19, &cert)]);
    let mut target = requested(&point);
    target.record_id = fixtures::h(72);
    assert_integrity(
        archive
            .resolver
            .rule_original_input(&target, LIMITS, q, deadline(), || false),
    );
    target = requested(&point);
    target.active_authority_id = fixtures::h(73);
    assert_integrity(
        archive
            .resolver
            .rule_original_input(&target, LIMITS, q, deadline(), || false),
    );
    point.proof.decision.primary.signature_hex = "00".repeat(64);
    archive.save(&point.candidate, &point.proof);
    assert_integrity(lookup(&archive, &point, q));
    assert_eq!(memory.used(), 0);
}

#[test]
fn original_input_checks_all_limits_and_drops_partial_matches_on_cancel() {
    let (archive, first) = initial();
    let cert = certificate();
    let memory = budget();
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
    let mut one_byte_cert = q;
    one_byte_cert.certificate_bytes = 1;
    let mut one_byte_payload = q;
    one_byte_payload.per_payload = 1;
    let mut one_byte_total = q;
    one_byte_total.total_payload = 1;
    for limited in [
        Query { actions: 1, ..q },
        one_byte_payload,
        one_byte_total,
        one_byte_cert,
        Query {
            memory: &empty,
            ..q
        },
        Query { scan_bytes: 1, ..q },
    ] {
        assert_unavailable(lookup(&archive, &point, limited));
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
        assert_unavailable(archive.resolver.rule_original_input(
            &target,
            LIMITS,
            q,
            deadline(),
            || {
                checks.set(checks.get() + 1);
                checks.get() >= stop
            },
        ));
        assert_eq!(memory.used(), 0);
    }
}
