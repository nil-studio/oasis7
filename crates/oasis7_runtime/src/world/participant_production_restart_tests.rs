use super::*;
use crate::service_admission::participant_handover::transaction::{
    journal::DetachedControlJournal, settlement::ProductionCheckpoint,
};
use oasis7_world_state::codec::{journal_cbor, journal_from_cbor, snapshot_cbor};

#[test]
fn recover_pending_debit_with_or_without_a_successor_before_completion() {
    for switch in [false, true] {
        let (origin, intent, fence) = fixture::prepared();
        let (mut world, proof) = fixture::authorize(origin.clone(), intent, fence);
        let controls = journal_cbor(world.journal()).unwrap();
        let control_root = root(&world);
        let handover = switch.then(|| approved(&takeover(&proof.request.control, C, "C", 1), C));
        let (original, start) = ControlPublisher::for_test(&mut world)
            .commit_production(&proof)
            .unwrap();
        let start = start.unwrap();
        let successor = handover.as_ref().map(|next| {
            ControlPublisher::for_test(&mut world)
                .commit(&proof.request.control.account_key, next)
                .unwrap()
                .0
        });
        let id = start.position.action_id;
        let due = world.state.pending_recipe_jobs[&id].ready_at;
        // Persist the last pending tick, including the one-tick recipe case.
        while world.state.time + 1 < due {
            world.step().unwrap();
        }
        let tick = world.state.time;
        let snapshot = snapshot_cbor(&world.snapshot()).unwrap();
        let checkpoint = journal_cbor(world.journal()).unwrap();
        assert_participant_commit_err(
            &World::from_snapshot(world.snapshot(), world.journal().clone()),
            "ordinary live restoration of pending production",
        );
        finish(&mut world, id);
        let ledger = &world.state.material_ledgers[&MaterialLedgerId::site("output")];
        assert_eq!(ledger["iron_ingot"], 3);
        assert_eq!(ledger["slag"], 1);
        let terminal_journal = journal_cbor(world.journal()).unwrap();
        let terminal_root = root(&world);
        drop(world);

        let control_log = journal_from_cbor(&controls).unwrap();
        let recovered = DetachedControlJournal::recover(&origin, &control_log, &control_root)
            .unwrap()
            .recover_production(
                &proof,
                handover.as_ref(),
                ProductionCheckpoint {
                    tick,
                    journal: &journal_from_cbor(&checkpoint).unwrap(),
                    snapshot_cbor: &snapshot,
                },
            )
            .unwrap();
        assert_eq!(recovered.original_debit(), original);
        let receipt = recovered
            .verify_terminal(
                &journal_from_cbor(&terminal_journal).unwrap(),
                &terminal_root,
            )
            .unwrap();
        assert_eq!(receipt.start, start.position);
        assert_eq!(receipt.debit.cumulative_batches, 1);
        assert_eq!(receipt.handover, successor);
        if let Some(next) = receipt.handover {
            assert_eq!(next.cumulative_batches, 1);
            assert_eq!(next.generation, 2);
        }
        assert!(receipt.completion_id > receipt.start.recipe_id);
        assert!(origin.state.pending_recipe_jobs.is_empty());
        assert!(origin.state.recipe_completion_receipts.is_empty());
    }
}

#[test]
fn restart_rejects_mixed_cuts_replaced_originals_and_a_false_terminal() {
    let (origin, intent, fence) = fixture::prepared();
    let (mut world, proof) = fixture::authorize(origin.clone(), intent, fence);
    let control_log = world.journal().clone();
    let control_root = root(&world);
    let reopen = || DetachedControlJournal::recover(&origin, &control_log, &control_root).unwrap();
    let start = ControlPublisher::for_test(&mut world)
        .commit_production(&proof)
        .unwrap()
        .1
        .unwrap();
    let tick = world.state.time;
    let id = start.position.action_id;
    let due = world.state.pending_recipe_jobs[&id].ready_at;
    let snapshot = snapshot_cbor(&world.snapshot()).unwrap();
    let journal = world.journal().clone();
    let checkpoint = || ProductionCheckpoint {
        tick,
        journal: &journal,
        snapshot_cbor: &snapshot,
    };
    let reject = |cut, expected| {
        assert_eq!(
            reopen()
                .recover_production(&proof, None, cut)
                .err()
                .as_deref(),
            Some(expected)
        );
    };
    for when in [due, u64::MAX] {
        reject(
            ProductionCheckpoint {
                tick: when,
                ..checkpoint()
            },
            "checkpoint outside pending production interval",
        );
    }
    let mut edited = journal.clone();
    edited.events.pop();
    reject(
        ProductionCheckpoint {
            journal: &edited,
            ..checkpoint()
        },
        "expected a complete, isolated production cut",
    );
    let mut edited = journal.clone();
    edited.events.last_mut().unwrap().id += 1;
    reject(
        ProductionCheckpoint {
            journal: &edited,
            ..checkpoint()
        },
        "production journal start mismatch",
    );
    let mut tampered = world.snapshot();
    *tampered
        .state
        .material_ledgers
        .get_mut(&MaterialLedgerId::site("input"))
        .unwrap()
        .get_mut("iron_ore")
        .unwrap() += 1;
    let changed = snapshot_cbor(&tampered).unwrap();
    reject(
        ProductionCheckpoint {
            snapshot_cbor: &changed,
            ..checkpoint()
        },
        "production checkpoint or original debit mismatch",
    );
    let mut replacement = proof.request.clone();
    replacement.control.operation_id.push('x');
    assert_eq!(
        reopen()
            .recover_production(&sign(&replacement, B), None, checkpoint())
            .err()
            .as_deref(),
        Some("production journal start mismatch")
    );
    finish(&mut world, id);
    let recover = || {
        reopen()
            .recover_production(&proof, None, checkpoint())
            .unwrap()
    };
    assert_eq!(
        recover()
            .verify_terminal(&journal, &root(&world))
            .err()
            .as_deref(),
        Some("production journal differs from execution")
    );
    assert_eq!(
        recover()
            .verify_terminal(world.journal(), &control_root)
            .err()
            .as_deref(),
        Some("production terminal state or original debit mismatch")
    );
}

#[test]
fn reserve_the_entire_production_window_before_a_signed_start() {
    use crate::service_admission::participant_handover::transaction::settlement::check_next;
    use oasis7_world_state::service_admission::participant_control::transaction::MAX_OPERATIONS;
    let (mut world, proof) = fixture::ready();
    let (_, published) = ControlPublisher::for_test(&mut world)
        .commit_production(&proof)
        .unwrap();
    let id = published.unwrap().position.action_id;
    let due = world.state.pending_recipe_jobs[&id].ready_at;
    let ticks = due - world.state.time;
    let last = MAX_OPERATIONS as u64 - ticks;
    let snapshot = snapshot_cbor(&world.snapshot()).unwrap();
    let log = journal_cbor(world.journal()).unwrap();
    for position in [last + 1, u64::MAX] {
        assert_participant_commit_err(
            &check_next(&mut world, id, position, true, true),
            "insufficient positions to reach settlement",
        );
    }
    check_next(&mut world, id, last, true, true).unwrap();
    check_next(&mut world, id, last + 1, false, false).unwrap();
    assert_eq!(snapshot_cbor(&world.snapshot()).unwrap(), snapshot);
    assert_eq!(journal_cbor(world.journal()).unwrap(), log);
    for n in 1..=ticks {
        let before = world.state.time;
        check_next(&mut world, id, last + n, false, true).unwrap();
        assert_eq!(world.state.time, before + 1);
    }
    assert_eq!(world.state.time, due);
    assert_eq!(
        world.state.material_ledgers[&MaterialLedgerId::site("output")]["iron_ingot"],
        3
    );
    assert_participant_commit_err(
        &check_next(&mut world, id, last + ticks, false, true),
        "already settled",
    );
}

#[test]
fn original_grant_receipt_survives_production_and_empty_settlement_frames() {
    use crate::service_admission::participant_handover::transaction::frozen::{
        control_receipt, encode, encode_production,
    };
    let (origin, intent, fence) = fixture::prepared();
    let grant = signed(OWNER_GRANT, &intent, OWNER);
    let handover = approved(&takeover(&intent, B, "B", 0), B);
    let (authorized, proof) = fixture::authorize(origin.clone(), intent, fence);
    // Only the Node frame codec needs a head here. The Host test checks
    // real successor linkage, both decision signatures and disk recovery.
    let (_, _, anchor, _) = crate::formal_read_fixtures::actual_world_initial_fixture();
    let head = anchor.head();
    let (grant_id, grant_bytes) = encode(head, &grant).unwrap();
    let (accept_id, accept_bytes) = encode(head, &handover).unwrap();
    let (start_id, start_bytes) = encode_production(head, &proof).unwrap();
    let controls = [
        (grant_id, "relay", grant_bytes.as_slice()),
        (accept_id, "relay", accept_bytes.as_slice()),
    ];
    let production = [(start_id, "relay", start_bytes.as_slice())];
    let mut started = authorized.clone();
    let id = ControlPublisher::for_test(&mut started)
        .commit_production(&proof)
        .unwrap()
        .1
        .unwrap()
        .position
        .action_id;
    let mut settled = started.clone();
    finish(&mut settled, id);
    let mut results = Vec::new();
    for (before, frames, after) in [
        (&origin, controls.as_slice(), &authorized),
        (&authorized, production.as_slice(), &started),
        (&started, &[][..], &settled),
    ] {
        if let Some(receipt) =
            control_receipt(before, head, frames, after, &root(after), &grant).unwrap()
        {
            results.push(receipt);
        }
    }
    let original =
        DetachedControlJournal::recover(&origin, authorized.journal(), &root(&authorized)).unwrap();
    let (i, outcome) = original.original_in_segment(&grant).unwrap();
    assert_eq!(results, vec![(original.positions()[i].clone(), outcome)]);
    assert_eq!(outcome.generation, 0);
    assert_eq!(outcome.cumulative_batches, 0);
    assert_participant_commit_err(
        &control_receipt(&origin, head, &controls, &settled, &root(&settled), &grant),
        "production events represented as controls",
    );
}
