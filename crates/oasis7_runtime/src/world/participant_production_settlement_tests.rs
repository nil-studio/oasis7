use super::*;
use crate::service_admission::participant_handover::transaction::settlement::verify_settlement;

#[path = "participant_production_restart_tests.rs"]
mod restart_tests;

fn root(world: &World) -> String {
    crate::blake3_hex(&oasis7_world_state::codec::snapshot_cbor(&world.snapshot()).unwrap())
}

fn quote(world: &World, command: &ProductionIntentV1, seed: u8) -> Result<[u8; 32], String> {
    let mut request = command.clone();
    request.quote_digest = [0; 32];
    let proof =
        sign_read_request(DEVICE_PRODUCTION_QUOTE, request, &hex::encode([seed; 32])).unwrap();
    world
        .quote_participant_production(&proof)
        .map(|(_, digest)| digest)
}

fn finish(world: &mut World, job_id: crate::ActionId) {
    let at = world.state.pending_recipe_jobs[&job_id].ready_at;
    assert!((1..=32).contains(&(at - world.state.time)));
    for _ in world.state.time..at {
        world.step().unwrap();
    }
    assert!(!world.state.pending_recipe_jobs.contains_key(&job_id));
    assert!(world.state.settled_recipe_job_ids.contains(&job_id));
}

#[test]
fn ordinary_completion_after_device_change_credits_the_original_job_once() {
    let (mut world, proof) = fixture::ready();
    let parent = world.clone();
    let intent = &proof.request.control;
    let handover = approved(&takeover(intent, C, "switch", 1), C);
    let (debit, publication) = ControlPublisher::for_test(&mut world)
        .commit_production(&proof)
        .unwrap();
    let publication = publication.unwrap();
    let id = publication.position.action_id;
    let job = world.state.pending_recipe_jobs[&id].clone();
    let ledger = MaterialLedgerId::site("output");
    assert_eq!(job.output_ledger, ledger);
    assert!(!world.state.recipe_completion_receipts.contains_key(&id));
    let (successor, change) = ControlPublisher::for_test(&mut world)
        .commit(&intent.account_key, &handover)
        .unwrap();
    assert_eq!(successor.cumulative_batches, 1);
    assert_eq!(successor.generation, 2);
    assert_production_settlement_err(
        &verify_settlement(
            &parent,
            &proof,
            Some(&handover),
            world.journal(),
            &root(&world),
        ),
        "verify_settlement( &parent, &proof, Some(&handover), world.journal(),...",
    );
    finish(&mut world, id);
    let receipt = &world.state.recipe_completion_receipts[&id];
    assert_eq!(receipt.requester_agent_id, proof.request.agent_id);
    assert_eq!(receipt.accepted_batches, 1);
    assert_eq!(receipt.produce, job.produce);
    let ingots = receipt
        .produce
        .iter()
        .find(|s| s.kind == "iron_ingot")
        .unwrap()
        .amount;
    assert!(ingots > 0);
    assert_eq!(world.state.material_ledgers[&ledger]["iron_ingot"], ingots);
    let verified = verify_settlement(
        &parent,
        &proof,
        Some(&handover),
        world.journal(),
        &root(&world),
    )
    .unwrap();
    assert_eq!(verified.start, publication.position);
    assert_eq!(verified.debit, debit);
    assert_eq!(verified.handover, Some(successor));
    assert!(verified.completion_id > publication.position.recipe_id);
    let mut replayed = parent.clone();
    replay(&mut replayed, &publication).unwrap();
    let change = change.unwrap();
    ControlPublisher::for_test(&mut replayed)
        .replay(&change.event, &change.position)
        .unwrap();
    finish(&mut replayed, id);
    assert_eq!(world.snapshot(), replayed.snapshot());
    assert_eq!(world.journal(), replayed.journal());

    let snapshot = world.snapshot();
    let journal = world.journal().clone();
    let (old, duplicate) = ControlPublisher::for_test(&mut world)
        .commit_production(&proof)
        .unwrap();
    assert_eq!(old, debit);
    assert!(duplicate.is_none());
    let mut next = proof.request.clone();
    next.control.operation_id = "start-2".into();
    next.control.valid_from_tick = world.state.time;
    next.control.valid_until_tick = world.state.time + 5;
    assert_eq!(
        quote(&world, &next, B).unwrap_err(),
        "participant control generation or tick mismatch"
    );
    next.control.expected_generation = 2;
    assert_eq!(
        quote(&world, &next, B).unwrap_err(),
        "participant control device, task or quantity mismatch"
    );
    assert_production_settlement_err(
        &ControlPublisher::for_test(&mut world).commit_production(&sign(&next, B)),
        "ControlPublisher::for_test(&mut world) .commit_production(&sign(&next...",
    );
    let ControlChangeV1::Consume {
        device: target,
        batches,
        ..
    } = &mut next.control.change
    else {
        unreachable!()
    };
    *target = device(C);
    *batches = 3;
    assert_eq!(
        quote(&world, &next, C).unwrap_err(),
        "participant control quota exceeded"
    );
    assert_production_settlement_err(
        &ControlPublisher::for_test(&mut world).commit_production(&sign(&next, C)),
        "ControlPublisher::for_test(&mut world) .commit_production(&sign(&next...",
    );
    assert_eq!(world.snapshot(), snapshot);
    assert_eq!(world.journal(), &journal);

    // Fresh quote for the remaining allowance succeeds on the same Agent.
    let ControlChangeV1::Consume { batches, .. } = &mut next.control.change else {
        unreachable!()
    };
    *batches = 2;
    next.quote_digest = quote(&world, &next, C).unwrap();
    let second = sign(&next, C);
    let next_parent = world.clone();
    let (spent, change) = ControlPublisher::for_test(&mut world)
        .commit_production(&second)
        .unwrap();
    assert_eq!(spent.cumulative_batches, 3);
    assert_eq!(spent.generation, 2);
    let next_id = change.unwrap().position.action_id;
    assert_ne!(next_id, id);
    finish(&mut world, next_id);
    assert!(world.state.material_ledgers[&ledger]["iron_ingot"] > ingots);
    let verified =
        verify_settlement(&next_parent, &second, None, world.journal(), &root(&world)).unwrap();
    assert_eq!(verified.debit, spent);
    assert!(verified.handover.is_none());
    next.control.operation_id = "start-3".into();
    next.control.valid_from_tick = world.state.time;
    next.control.valid_until_tick = world.state.time + 5;
    assert_eq!(
        quote(&world, &next, C).unwrap_err(),
        "participant control quota exceeded"
    );
}

#[test]
fn changed_terminal_balance_journal_or_handover_cannot_claim_a_credit() {
    let (mut world, proof) = fixture::ready();
    let parent = world.clone();
    let start = ControlPublisher::for_test(&mut world)
        .commit_production(&proof)
        .unwrap()
        .1
        .unwrap();
    finish(&mut world, start.position.action_id);
    let hash = root(&world);
    let result = verify_settlement(&parent, &proof, None, world.journal(), &hash).unwrap();
    let mut edited = world.journal().clone();
    let completion = edited
        .events
        .iter_mut()
        .find(|e| e.id == result.completion_id)
        .unwrap();
    let WorldEventBody::Domain(DomainEvent::RecipeCompleted { produce, .. }) = &mut completion.body
    else {
        unreachable!()
    };
    produce[0].amount += 1;
    assert_production_settlement_err(
        &verify_settlement(&parent, &proof, None, &edited, &hash),
        "verify_settlement(&parent, &proof, None, &edited, &hash)",
    );
    let handover = approved(&takeover(&proof.request.control, C, "switch", 1), C);
    assert_production_settlement_err(
        &verify_settlement(&parent, &proof, Some(&handover), world.journal(), &hash),
        "verify_settlement(&parent, &proof, Some(&handover), world.journal(), ...",
    );
    *world
        .state
        .material_ledgers
        .get_mut(&MaterialLedgerId::site("output"))
        .unwrap()
        .get_mut("iron_ingot")
        .unwrap() += 1;
    assert_production_settlement_err(
        &verify_settlement(&parent, &proof, None, world.journal(), &root(&world)),
        "verify_settlement(&parent, &proof, None, world.journal(), &root(&world))",
    );
    assert_production_settlement_err(
        &verify_settlement(&world, &proof, None, world.journal(), &hash),
        "verify_settlement(&world, &proof, None, world.journal(), &hash)",
    );
}

fn assert_production_settlement_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}
