//! A publication can precede the requested cut. Replaying its suffix is mandatory.
use super::original::{action, published, query};
use super::*;
use oasis7_proto::memory_budget::MemoryBudget;
use rule_history::PublicationRef;

fn pin(anchor: &FormalReadAnchorRefV1) -> PublicationRef<'_> {
    PublicationRef {
        position: anchor.position,
        record_id: &anchor.record_id,
    }
}

#[test]
fn published_input_at_keeps_the_original_when_the_target_repeats_the_certificate() {
    let (archive, first) = initial();
    let (second, cert) = published(&archive, &first, |_, _| {});
    let third = successor_with_inputs(&archive, &second, Change::None, vec![action(42, &cert)]);
    let source = requested(&second);
    let target = requested(&third);
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let q = query(&cert, &memory);
    let matched = archive
        .resolver
        .rule_published_input_at(&target, pin(&source), LIMITS, q, deadline(), || false)
        .unwrap();
    let history = &matched.history;
    assert_eq!(history.interval.target, third.anchor.checkpoint());
    assert_eq!(history.interval.steps.len(), 3);
    assert_eq!(matched.step_index, 1);
    let step = &history.interval.steps[matched.step_index];
    assert_eq!(step.record_id, source.record_id);
    let facts = step.publications.as_ref().unwrap();
    assert_eq!(
        facts.changes[matched.change_index].proposal_hash,
        cert.manifest_hash
    );
    assert_eq!(history.input.node_action_id, 41);
    assert_eq!(history.input.position, source.position);
    assert_eq!(memory.used(), history.input.certificate.capacity());
    drop(matched);
    assert!(
        archive
            .resolver
            .rule_published_input(&target, LIMITS, q, deadline(), || false)
            .is_err()
    );
    assert_eq!(memory.used(), 0);
}

#[test]
fn published_input_at_requires_the_record_and_the_full_interval_budget() {
    let (archive, first) = initial();
    let (second, cert) = published(&archive, &first, |_, _| {});
    let third = successor(&archive, &second, Change::None);
    let source = requested(&second);
    let target = requested(&third);
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let q = query(&cert, &memory);
    let origin = requested(&first);
    for (publication, limits, expected) in [
        (
            PublicationRef {
                record_id: &target.record_id,
                ..pin(&source)
            },
            LIMITS,
            "different publication record",
        ),
        (pin(&origin), LIMITS, "outside execution interval"),
        (
            PublicationRef {
                position: target.position + 1,
                ..pin(&source)
            },
            LIMITS,
            "outside execution interval",
        ),
        (
            pin(&source),
            Limits {
                positions: 2,
                ..LIMITS
            },
            "position limit",
        ),
    ] {
        let err = archive
            .resolver
            .rule_published_input_at(&target, publication, limits, q, deadline(), || false)
            .unwrap_err();
        assert!(err.to_string().contains(expected), "{err}");
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn published_input_at_checks_finality_on_the_named_step() {
    let (archive, first) = initial();
    let (second, cert) = published(&archive, &first, |cert, _| cert.consensus_height ^= 1);
    let third = successor(&archive, &second, Change::None);
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let err = archive
        .resolver
        .rule_published_input_at(
            &requested(&third),
            pin(&requested(&second)),
            LIMITS,
            query(&cert, &memory),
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

#[test]
fn published_input_at_releases_the_certificate_on_suffix_failure_or_cancellation() {
    let (archive, first) = initial();
    let (second, cert) = published(&archive, &first, |_, _| {});
    let third = successor(&archive, &second, Change::None);
    let fourth = successor(&archive, &third, Change::ChangedApprovalPolicy);
    let source = requested(&second);
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let q = query(&cert, &memory);
    let checks = Cell::new(0usize);
    let run = |point: &Point, stop| {
        checks.set(0);
        archive.resolver.rule_published_input_at(
            &requested(point),
            pin(&source),
            LIMITS,
            q,
            deadline(),
            || {
                checks.set(checks.get() + 1);
                if checks.get() == stop {
                    assert!(memory.used() > 0);
                    return true;
                }
                false
            },
        )
    };
    let err = run(&fourth, usize::MAX).unwrap_err();
    assert!(
        err.to_string()
            .contains("unsupported approval history boundary"),
        "{err}"
    );
    assert_eq!(memory.used(), 0);
    // Stop at the last check before the known fourth-step policy error.
    let suffix = checks.get();
    let err = run(&fourth, suffix).unwrap_err();
    assert!(err.to_string().contains("cancelled"), "{err}");
    assert_eq!(memory.used(), 0);
    drop(run(&third, usize::MAX).unwrap());
    let last = checks.get();
    assert!(last > 1);
    let err = run(&third, last).unwrap_err();
    assert!(err.to_string().contains("cancelled"), "{err}");
    assert_eq!(checks.get(), last);
    assert_eq!(memory.used(), 0);
}
