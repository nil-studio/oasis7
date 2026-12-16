//! Exercise the signed archive, including empty steps and identical manifests.
use super::original::{action, publish, published, query};
use super::*;
use crate::execution_bridge::formal_package::original_input::Query;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_runtime::GovernanceFinalityCertificate;
use rule_history::{PublicationRef, series::ReceiptRef};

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
