//! Exercise the signed archive, including empty steps and identical manifests.
use super::original::{action, publish, published, query};
use super::*;
use crate::execution_bridge::formal_package::original_input::Query;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_runtime::GovernanceFinalityCertificate;
use rule_history::{
    PublicationRef,
    series::{ReceiptRef, SubmissionRef},
};

fn receipt<'a>(
    anchor: &'a FormalReadAnchorRefV1,
    cert: &GovernanceFinalityCertificate,
    memory: &MemoryBudget,
) -> ReceiptRef<'a> {
    ReceiptRef {
        publication: PublicationRef {
            position: anchor.position,
            record_id: &anchor.record_id,
        },
        certificate: query(cert, memory).expected.unwrap(),
    }
}

fn pair(
    archive: &Archive,
    first: &Point,
    duplicate: bool,
) -> (Point, [GovernanceFinalityCertificate; 2]) {
    let mut world = first.world.clone();
    governance::begin(&mut world);
    governance::execute(&mut world).unwrap();
    let (a, _) = publish(&mut world);
    let (b, _) = publish(&mut world);
    assert_ne!(a.proposal_id, b.proposal_id);
    assert_eq!(a.manifest_hash, b.manifest_hash);
    // Node order is not the authority for the order of Applied events.
    let mut actions = vec![action(41, &b), action(42, &a)];
    if duplicate {
        actions.push(action(43, &a));
    }
    (
        sign_successor(archive, first, Change::None, actions, world),
        [a, b],
    )
}

#[test]
fn publication_series_requires_all_receipts_in_applied_order() {
    let (archive, first) = initial();
    let (second, certs) = pair(&archive, &first, false);
    let source = requested(&second);
    let third = successor(&archive, &second, Change::None);
    let target = requested(&third);
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let q = Query {
        // Both independent commitments require scanning all actions, even
        // after a match, to rule out duplicate submissions.
        scan_bytes: 2 * scan_bytes(&second, &certs),
        expected: None,
        ..query(&certs[0], &memory)
    };
    let [a, b] = certs.each_ref().map(|c| receipt(&source, c, &memory));
    let run = |pins: &[ReceiptRef<'_>]| {
        archive
            .resolver
            .rule_publication_series(&target, LIMITS, pins, q, deadline(), || false)
    };
    let result = run(&[a, b]).unwrap();
    assert_eq!(result.interval.target, third.anchor.checkpoint());
    assert_eq!(result.inputs.len(), 2);
    assert_eq!(
        (result.inputs[0].action_index, result.inputs[1].action_index),
        (1, 0)
    );
    assert_eq!(
        memory.used(),
        result.inputs.reserved_bytes()
            + result
                .inputs
                .iter()
                .map(|m| m.certificate.capacity())
                .sum::<usize>()
    );
    drop(result);
    let short = Query {
        scan_bytes: q.scan_bytes - 1,
        ..q
    };
    let err = archive
        .resolver
        .rule_publication_series(&target, LIMITS, &[a, b], short, deadline(), || false)
        .unwrap_err();
    assert!(err.to_string().contains("scan limit"), "{err}");
    assert_eq!(memory.used(), 0);
    let wrong_record = ReceiptRef {
        publication: PublicationRef {
            record_id: &target.record_id,
            ..a.publication
        },
        ..a
    };
    for pins in [
        &[][..],
        &[a][..],
        &[a, b, a][..],
        &[a, a][..],
        &[b, a][..],
        &[wrong_record, b][..],
    ] {
        assert!(run(pins).is_err());
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn publication_series_requires_unique_original_and_matching_finality() {
    let (archive, first) = initial();
    let (second, certs) = pair(&archive, &first, true);
    let source = requested(&second);
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let q = Query {
        expected: None,
        ..query(&certs[0], &memory)
    };
    let pins = certs.each_ref().map(|c| receipt(&source, c, &memory));
    let err = archive
        .resolver
        .rule_publication_series(&source, LIMITS, &pins, q, deadline(), || false)
        .unwrap_err();
    assert!(
        err.to_string().contains("ambiguous certificate commitment"),
        "{err}"
    );
    assert_eq!(memory.used(), 0);
    let (archive, first) = initial();
    let (second, cert) = published(&archive, &first, |c, _| c.consensus_height ^= 1);
    let source = requested(&second);
    let err = archive
        .resolver
        .rule_publication_series(
            &source,
            LIMITS,
            &[receipt(&source, &cert, &memory)],
            q,
            deadline(),
            || false,
        )
        .unwrap_err();
    assert!(
        err.to_string()
            .contains("certificate differs from applied finality"),
        "{err}"
    );
    assert_eq!(memory.used(), 0);
}

fn scan_bytes(point: &Point, certs: &[GovernanceFinalityCertificate]) -> u64 {
    let frozen = point.candidate.frozen_material.as_ref().unwrap();
    let roles = [
        ArtifactRole::Input,
        ArtifactRole::ExecutionManifest,
        ArtifactRole::NativeExecutionEnvironment,
    ];
    let payload = certs
        .iter()
        .map(|cert| action(41, cert).payload_cbor.len())
        .sum::<usize>();
    (payload
        + roles
            .iter()
            .filter_map(|role| frozen.roots.get(role))
            .map(|id| {
                frozen
                    .objects
                    .iter()
                    .find(|o| &o.content_hash == id)
                    .unwrap()
                    .bytes
                    .len()
            })
            .sum::<usize>()) as u64
}

#[test]
fn publication_series_charges_one_scan_across_separated_steps() {
    let (archive, first) = initial();
    let (second, a) = published(&archive, &first, |_, _| {});
    let third = successor(&archive, &second, Change::None);
    let (fourth, b) = published(&archive, &third, |_, _| {});
    let start = requested(&second);
    let target = requested(&fourth);
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let pins = [receipt(&start, &a, &memory), receipt(&target, &b, &memory)];
    let exact = scan_bytes(&second, std::slice::from_ref(&a)) + scan_bytes(&fourth, &[b]);
    let run = |scan_bytes, pins: &[ReceiptRef<'_>]| {
        let q = Query {
            expected: None,
            scan_bytes,
            ..query(&a, &memory)
        };
        archive
            .resolver
            .rule_publication_series(&target, LIMITS, pins, q, deadline(), || false)
    };
    let result = run(exact, &pins).unwrap();
    assert_eq!(result.inputs[0].position, start.position);
    assert_eq!(result.inputs[1].position, target.position);
    drop(result);
    let err = run(exact - 1, &pins).unwrap_err();
    assert!(err.to_string().contains("scan limit"), "{err}");
    assert!(run(exact, &pins[1..]).is_err());
    assert_eq!(memory.used(), 0);
}

#[test]
fn publication_series_checks_empty_steps_suffix_and_final_cancellation() {
    let (archive, first) = initial();
    let second = successor(&archive, &first, Change::None);
    let (third, c) = published(&archive, &second, |_, _| {});
    let fourth = successor(&archive, &third, Change::ChangedApprovalPolicy);
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let q = Query {
        expected: None,
        ..query(&c, &memory)
    };
    let source = requested(&third);
    let pins = [receipt(&source, &c, &memory)];
    let checks = Cell::new(0usize);
    let run = |point: &Point, pins: &[ReceiptRef<'_>], stop| {
        checks.set(0);
        archive.resolver.rule_publication_series(
            &requested(point),
            LIMITS,
            pins,
            q,
            deadline(),
            || {
                checks.set(checks.get() + 1);
                checks.get() == stop
            },
        )
    };
    assert!(run(&second, &[], usize::MAX).unwrap().inputs.is_empty());
    let err = run(&fourth, &pins, usize::MAX).unwrap_err();
    assert!(
        err.to_string()
            .contains("unsupported approval history boundary"),
        "{err}"
    );
    assert_eq!(memory.used(), 0);
    drop(run(&third, &pins, usize::MAX).unwrap());
    let last = checks.get();
    let err = run(&third, &pins, last).unwrap_err();
    assert!(err.to_string().contains("cancelled"), "{err}");
    assert_eq!(memory.used(), 0);
}

fn submission<'a>(
    receipt: ReceiptRef<'a>,
    action_index: usize,
    original: &'a oasis7_node::NodeConsensusAction,
) -> SubmissionRef<'a> {
    SubmissionRef {
        source: receipt.publication,
        submission: crate::execution_bridge::formal_package::original_input::Submission {
            action_index,
            node_action_id: original.action_id,
            submitter: &original.submitter_player_id,
            payload_cbor: &original.payload_cbor,
            certificate: receipt.certificate,
        },
    }
}

#[test]
fn submission_inventory_keeps_node_order_separate_from_applied_order() {
    let (archive, first) = initial();
    let (second, certs) = pair(&archive, &first, false);
    let target = requested(&second);
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let receipts = certs.each_ref().map(|c| receipt(&target, c, &memory));
    let originals = [action(41, &certs[1]), action(42, &certs[0])];
    let a = submission(receipts[0], 1, &originals[1]);
    let b = submission(receipts[1], 0, &originals[0]);
    let q = Query {
        expected: None,
        // The first lookup visits both submissions. Neither charge a
        // third pass nor visit the inventory again on the second lookup.
        scan_bytes: 2 * scan_bytes(&second, &certs),
        ..query(&certs[0], &memory)
    };
    let run = |list: &[SubmissionRef<'_>]| {
        archive.resolver.rule_series(
            &target,
            LIMITS,
            (&receipts, Some(list)),
            q,
            deadline(),
            || false,
        )
    };
    let result = run(&[b, a]).unwrap();
    assert_eq!(result.inputs.len(), 2);
    assert_eq!(result.inputs[0].node_action_id, 42);
    assert_eq!(result.inputs[1].node_action_id, 41);
    drop(result);
    let mut wrong_id = a;
    wrong_id.submission.node_action_id += 1;
    let mut wrong_digest = a;
    wrong_digest.submission.certificate.sha256[0] ^= 1;
    let mut wrong_length = a;
    wrong_length.submission.certificate.byte_length += 1;
    let mut wrong_index = a;
    wrong_index.submission.action_index = 0;
    let mut wrong_record = a;
    wrong_record.source.record_id = "other";
    let mut wrong_position = a;
    wrong_position.source.position += 1;
    for list in [
        &[][..],
        &[b],
        &[a, b],
        &[b, a, a],
        &[b, b],
        &[b, wrong_id],
        &[b, wrong_digest],
        &[b, wrong_length],
        &[b, wrong_index],
        &[b, wrong_record],
        &[b, wrong_position],
    ] {
        let err = run(list).unwrap_err();
        assert!(err.to_string().contains("submission"), "{err}");
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn submission_inventory_charges_empty_steps_and_checks_their_originals() {
    let (archive, first) = initial();
    let second = successor(&archive, &first, Change::EmptyOriginal);
    let (third, cert) = published(&archive, &second, |_, _| {});
    let target = requested(&third);
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let pin = receipt(&target, &cert, &memory);
    let exact = scan_bytes(&second, &[]) + scan_bytes(&third, std::slice::from_ref(&cert));
    let run = |bytes| {
        archive.resolver.rule_series(
            &target,
            LIMITS,
            (&[pin], Some(&[submission(pin, 0, &action(41, &cert))])),
            Query {
                expected: None,
                scan_bytes: bytes,
                ..query(&cert, &memory)
            },
            deadline(),
            || false,
        )
    };
    drop(run(exact).unwrap());
    let err = run(exact - 1).unwrap_err();
    assert!(err.to_string().contains("scan limit"), "{err}");
    assert_eq!(memory.used(), 0);

    let fourth = successor(&archive, &third, Change::WrongActionRoot);
    let end = requested(&fourth);
    let q = Query {
        expected: None,
        ..query(&cert, &memory)
    };
    // The old receipt-only projection only reads action roots at publications.
    drop(
        archive
            .resolver
            .rule_publication_series(&end, LIMITS, &[pin], q, deadline(), || false)
            .unwrap(),
    );
    let err = archive
        .resolver
        .rule_series(
            &end,
            LIMITS,
            (&[pin], Some(&[submission(pin, 0, &action(41, &cert))])),
            q,
            deadline(),
            || false,
        )
        .unwrap_err();
    assert!(err.to_string().contains("action root"), "{err}");
    assert_eq!(memory.used(), 0);
}

#[test]
fn submission_inventory_counts_repeated_unapplied_inputs_and_releases_on_stop() {
    let (archive, first) = initial();
    let (second, cert) = published(&archive, &first, |_, _| {});
    let third = successor_with_inputs(
        &archive,
        &second,
        Change::None,
        vec![action(50, &cert), action(54, &cert)],
    );
    let source = requested(&second);
    let target = requested(&third);
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let pin = receipt(&source, &cert, &memory);
    let repeated = receipt(&target, &cert, &memory);
    let originals = [action(41, &cert), action(50, &cert), action(54, &cert)];
    let all = [
        submission(pin, 0, &originals[0]),
        submission(repeated, 0, &originals[1]),
        submission(repeated, 1, &originals[2]),
    ];
    let calls = Cell::new(0usize);
    let run = |list: &[SubmissionRef<'_>], stop| {
        calls.set(0);
        archive.resolver.rule_series(
            &target,
            LIMITS,
            (&[pin], Some(list)),
            Query {
                expected: None,
                ..query(&cert, &memory)
            },
            deadline(),
            || {
                calls.set(calls.get() + 1);
                calls.get() == stop
            },
        )
    };
    let result = run(&all, usize::MAX).unwrap();
    assert_eq!(result.inputs.len(), 1);
    assert_eq!(result.inputs[0].position, source.position);
    let last = calls.get();
    drop(result);
    let mut replaced = all;
    replaced[2].submission.submitter = "Submitter";
    let err = run(&replaced, usize::MAX).unwrap_err();
    assert!(err.to_string().contains("wrong submission"), "{err}");
    assert_eq!(memory.used(), 0);
    let err = run(&all[..2], usize::MAX).unwrap_err();
    assert!(err.to_string().contains("missing submission"), "{err}");
    assert_eq!(memory.used(), 0);
    let err = run(&all, last).unwrap_err();
    assert!(err.to_string().contains("cancelled"), "{err}");
    assert_eq!(memory.used(), 0);
}

#[test]
fn submission_inventory_distinguishes_requests_with_the_same_certificate() {
    use oasis7_world_service::consensus_action_payload::{
        ConsensusActionPayloadEnvelope, encode_consensus_action_payload,
    };
    let (archive, first) = initial();
    let (second, cert) = published(&archive, &first, |_, _| {});
    let target = requested(&second);
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let receipt = receipt(&target, &cert, &memory);
    let original = action(41, &cert);
    let expected = submission(receipt, 0, &original);
    let run = |pin: SubmissionRef<'_>| {
        archive.resolver.rule_series(
            &target,
            LIMITS,
            (&[receipt], Some(&[pin])),
            Query {
                expected: None,
                ..query(&cert, &memory)
            },
            deadline(),
            || false,
        )
    };
    drop(run(expected).unwrap());
    assert_eq!(memory.used(), 0);

    let other = ConsensusActionPayloadEnvelope::from_runtime_action(
        oasis7_runtime::Action::ModuleReleaseApplyWithFinality {
            operator_agent_id: "operator".into(),
            request_id: 23,
            finality_certificate: cert.clone(),
        },
    );
    let bytes = encode_consensus_action_payload(&other).unwrap();
    assert_eq!(bytes.len(), original.payload_cbor.len());
    let mut substituted = expected;
    substituted.submission.payload_cbor = &bytes;
    let mut truncated = expected;
    truncated.submission.payload_cbor = &original.payload_cbor[..bytes.len() - 1];
    let mut submitter = expected;
    submitter.submission.submitter = "submitter ";
    for pin in [substituted, truncated, submitter] {
        let err = run(pin).unwrap_err();
        assert!(err.to_string().contains("wrong submission"), "{err}");
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn submission_inventory_checks_the_tail_and_cancellation_before_return() {
    use crate::execution_bridge::formal_package::original_input::{Commitment, Submission};
    let bytes = [1; 8193];
    let input = Submission {
        action_index: 0,
        node_action_id: 41,
        certificate: Commitment {
            byte_length: 5,
            sha256: [3; 32],
        },
        submitter: "submitter",
        payload_cbor: &bytes,
    };
    let mut changed = bytes;
    changed[8192] ^= 1;
    assert!(
        !input
            .matches(
                Submission {
                    payload_cbor: &changed,
                    ..input
                },
                || Ok(())
            )
            .unwrap()
    );
    let calls = Cell::new(0);
    let run = |stop| {
        calls.set(0);
        input.matches(input, || {
            calls.set(calls.get() + 1);
            if calls.get() == stop {
                return Err(
                    oasis7_world_service::formal_read_error::FormalReadError::HistoryUnavailable(
                        "cancelled".into(),
                    ),
                );
            }
            Ok(())
        })
    };
    assert!(run(usize::MAX).unwrap());
    let last = calls.get();
    assert!(last >= 5);
    for stop in [1, last - 1, last] {
        assert!(run(stop).unwrap_err().to_string().contains("cancelled"));
    }
}

#[path = "formal_live_active_rule_plan_tests.rs"]
mod active_plan_tests;
