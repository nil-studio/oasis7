use super::*;
use crate::service_admission::participant_handover::transaction::{
    ControlPublication, ControlPublisher, prepare,
};
use crate::{CapabilityAuthorizationEvent, WorldEvent, WorldEventBody};
use oasis7_world_state::service_admission::participant_control::transaction::transaction_digest;

#[path = "participant_control_journal_tests.rs"]
mod journal_tests;

fn preview(world: &World, key: &str, proof: &ControlProofV1) -> ControlPublication {
    world
        .preview_participant_control(key, proof)
        .unwrap()
        .1
        .unwrap()
}

#[test]
fn journal_publishes_one_change_at_a_time_and_replays_at_the_exact_head() {
    let (mut world, intent) = registered();
    let mut restored = world.clone();
    let key = &intent.account_key;
    let grant = signed(OWNER_GRANT, &intent, OWNER);
    let b = approved(&takeover(&intent, B, "hand-B", 0), B);
    let c = approved(&takeover(&intent, C, "hand-C", 0), C);
    let mut publications = Vec::new();
    for (generation, proof) in [&grant, &b, &revoke(&intent, 1)].into_iter().enumerate() {
        let before = world.snapshot();
        let journal = world.journal().clone();
        let proposal = preview(&world, key, proof);
        assert_eq!(world.snapshot(), before);
        assert_eq!(world.journal(), &journal);
        let (outcome, change) = ControlPublisher::for_test(&mut world)
            .commit(key, proof)
            .unwrap();
        let change = change.unwrap();
        assert_eq!(outcome, expected(generation as u64));
        assert_eq!(change.position, proposal.position);
        assert_eq!(change.event, proposal.event);
        assert_ne!(change.position.next_root, change.position.previous_root);
        assert_eq!(
            world.capability_authorization_root(),
            change.position.next_root
        );
        assert_eq!(world.journal().events.last(), Some(&change.event));
        world.verify_capability_authorization_root().unwrap();

        let encoded = serde_cbor::to_vec(&change.event).unwrap();
        let event: WorldEvent = serde_cbor::from_slice(&encoded).unwrap();
        restored
            .verify_participant_control_event(&event, &change.position)
            .unwrap();
        ControlPublisher::for_test(&mut restored)
            .replay(&event, &change.position)
            .unwrap();
        assert_eq!(restored.snapshot(), world.snapshot());
        assert_eq!(restored.journal(), world.journal());
        assert_participant_publication_err(
            restored.verify_participant_control_event(&event, &change.position),
            "restored .verify_participant_control_event(&event, &change.position)",
        );
        publications.push(change);
        if generation == 1 {
            // The loser still holds two valid signatures for the previous generation.
            assert_participant_publication_err(
                ControlPublisher::for_test(&mut world).commit(key, &c),
                "ControlPublisher::for_test(&mut world) .commit(key, &c)",
            );
            assert_eq!(world.snapshot(), restored.snapshot());
        }
    }
    let (outcome, retry) = ControlPublisher::for_test(&mut world)
        .commit(key, &b)
        .unwrap();
    assert_eq!(outcome, expected(1));
    assert!(retry.is_none());
    assert_eq!(restored.snapshot(), world.snapshot());
    assert_eq!(restored.journal(), world.journal());
    assert_eq!(
        world.capability_revocation_state().participant_controls[key].generation(),
        2
    );
    assert!(
        matches!(World::from_snapshot(world.snapshot(), world.journal().clone()), Err(crate::WorldError::CapabilityAuthorizationDenied { reason }) if reason == "participant control enforcement not enabled")
    );
    let grant = &publications[0];
    assert_participant_publication_err(
        ControlPublisher::for_test(&mut world).replay(&grant.event, &grant.position),
        "ControlPublisher::for_test(&mut world) .replay(&grant.event, &grant.posi",
    );
    assert_eq!(restored.snapshot(), world.snapshot());
}

#[test]
fn failed_install_does_not_reserve_operation_generation_or_journal_position() {
    let (mut world, intent) = registered();
    let key = &intent.account_key;
    let grant = signed(OWNER_GRANT, &intent, OWNER);
    let before = world.snapshot();
    let journal = world.journal().clone();
    let proposal = preview(&world, key, &grant);
    world.fail_next_append_after_publication_prepare_for_test();
    assert_participant_publication_err(
        ControlPublisher::for_test(&mut world).commit(key, &grant),
        "ControlPublisher::for_test(&mut world) .commit(key, &grant)",
    );
    assert_eq!(world.snapshot(), before);
    assert_eq!(world.journal(), &journal);
    let (_, change) = ControlPublisher::for_test(&mut world)
        .commit(key, &grant)
        .unwrap();
    assert_eq!(change.unwrap().position, proposal.position);
}

#[test]
fn same_generation_grants_cannot_be_substituted_or_published_as_one_operation() {
    let (mut world, intent) = registered();
    let key = &intent.account_key;
    let grant = signed(OWNER_GRANT, &intent, OWNER);
    let second = signed(
        OWNER_GRANT,
        &ControlIntentV1 {
            operation_id: "second".into(),
            ..intent.clone()
        },
        OWNER,
    );
    let first = preview(&world, key, &grant);
    let alternate = preview(&world, key, &second);
    let before = world.snapshot();
    let journal = world.journal().clone();
    assert_participant_publication_err(
        world.verify_participant_control_event(&alternate.event, &first.position),
        "world .verify_participant_control_event(&alternate.event, &first.positio",
    );
    let mut bad = first.position.clone();
    bad.era += 1;
    assert_participant_publication_err(
        world.verify_participant_control_event(&first.event, &bad),
        "world .verify_participant_control_event(&first.event, &bad)",
    );
    let mut bad = first.position.clone();
    bad.previous_root.clear();
    assert_participant_publication_err(
        world.verify_participant_control_event(&first.event, &bad),
        "world .verify_participant_control_event(&first.event, &bad)",
    );
    let mut bad = first.position.clone();
    bad.next_root.clear();
    assert_participant_publication_err(
        world.verify_participant_control_event(&first.event, &bad),
        "world .verify_participant_control_event(&first.event, &bad)",
    );
    let mut bad = first.position.clone();
    let mut event = first.event.clone();
    event.id += 1;
    bad.event_id = event.id;
    assert_participant_publication_err(
        world.verify_participant_control_event(&event, &bad),
        "world .verify_participant_control_event(&event, &bad)",
    );
    let mut bad = first.position.clone();
    event = first.event.clone();
    event.time += 1;
    bad.tick = event.time;
    assert_participant_publication_err(
        world.verify_participant_control_event(&event, &bad),
        "world .verify_participant_control_event(&event, &bad)",
    );

    let candidate = prepare(&world, key, &[grant.clone(), second.clone()]).unwrap();
    let mut multi = first.event.clone();
    let WorldEventBody::CapabilityAuthorization(
        CapabilityAuthorizationEvent::ParticipantControlCommittedV1 {
            transaction_bytes, ..
        },
    ) = &mut multi.body
    else {
        unreachable!()
    };
    *transaction_bytes = candidate.event_bytes().unwrap().to_vec();
    let mut position = first.position.clone();
    position.transaction_digest = transaction_digest(transaction_bytes);
    let mut writer = ControlPublisher::for_test(&mut world);
    assert_participant_publication_err(
        writer.replay(&multi, &position),
        "writer.replay(&multi, &position)",
    );
    assert_eq!(world.snapshot(), before);
    assert_eq!(world.journal(), &journal);

    ControlPublisher::for_test(&mut world)
        .commit(key, &grant)
        .unwrap();
    assert_participant_publication_err(
        world.verify_participant_control_event(&alternate.event, &alternate.position),
        "world .verify_participant_control_event(&alternate.event, &alternate.pos",
    );
    let (outcome, change) = ControlPublisher::for_test(&mut world)
        .commit(key, &second)
        .unwrap();
    assert_eq!(outcome, expected(0));
    assert_eq!(
        change.unwrap().position.previous_root,
        first.position.next_root
    );
}

#[test]
fn ordinary_capability_paths_reject_even_valid_control_evidence() {
    let (mut world, intent) = registered();
    let grant = signed(OWNER_GRANT, &intent, OWNER);
    let proposal = preview(&world, &intent.account_key, &grant);
    let before = world.snapshot();
    let journal = world.journal().clone();
    let WorldEventBody::CapabilityAuthorization(event) = &proposal.event.body else {
        unreachable!()
    };
    assert_participant_publication_err(
        world.append_event(proposal.event.body.clone(), None),
        "world .append_event(proposal.event.body.clone(), None)",
    );
    assert_participant_publication_err(
        world.apply_capability_authorization_mutation(event, 0),
        "world .apply_capability_authorization_mutation(event, 0)",
    );
    assert_participant_publication_err(
        world.prepare_raw_capability_authorization_event(event),
        "world .prepare_raw_capability_authorization_event(event)",
    );
    assert_participant_publication_err(
        world.append_capability_authorization_event_batch(vec![event.clone()]),
        "world .append_capability_authorization_event_batch(vec![event.clone()])",
    );
    let policy_event = CapabilityAuthorizationEvent::ParticipantPolicyInstalled {
        policy: policy(),
        proof: None,
    };
    assert_participant_publication_err(
        world.append_capability_authorization_event_batch(vec![policy_event, event.clone()]),
        "world .append_capability_authorization_event_batch(vec![policy_event, ev",
    );
    assert_eq!(world.snapshot(), before);
    assert_eq!(world.journal(), &journal);
}

#[test]
fn revocation_and_handover_are_ordered_by_install_not_by_preview() {
    let (mut world, intent) = registered();
    let key = &intent.account_key;
    let grant = signed(OWNER_GRANT, &intent, OWNER);
    ControlPublisher::for_test(&mut world)
        .commit(key, &grant)
        .unwrap();
    let handover = approved(&takeover(&intent, B, "hand-B", 0), B);
    let revoke_zero = revoke(&intent, 0);
    let accept = preview(&world, key, &handover);
    let withdraw = preview(&world, key, &revoke_zero);
    assert_eq!(accept.position.event_id, withdraw.position.event_id);
    assert_eq!(
        accept.position.previous_root,
        withdraw.position.previous_root
    );

    // Withdrawing an unused grant closes it without changing the controller.
    for (winner, loser, stale, generation) in [
        (&revoke_zero, &handover, &accept, 0),
        (&handover, &revoke_zero, &withdraw, 1),
    ] {
        let mut fork = world.clone();
        let (outcome, installed) = ControlPublisher::for_test(&mut fork)
            .commit(key, winner)
            .unwrap();
        assert_eq!(outcome, expected(generation));
        assert!(installed.is_some());
        let before = fork.snapshot();
        let journal = fork.journal().clone();
        let mut writer = ControlPublisher::for_test(&mut fork);
        assert_participant_publication_err(
            writer.replay(&stale.event, &stale.position),
            "writer.replay(&stale.event, &stale.position)",
        );
        assert_participant_publication_err(writer.commit(key, loser), "writer.commit(key, loser)");
        let (original, retry) = writer.commit(key, winner).unwrap();
        assert_eq!(original, outcome);
        assert!(retry.is_none());
        assert_eq!(fork.snapshot(), before);
        assert_eq!(fork.journal(), &journal);
        fork.verify_capability_authorization_root().unwrap();
    }
}

#[allow(dead_code)]
fn assert_participant_publication_err<T, E: std::fmt::Debug>(
    result: std::result::Result<T, E>,
    context: &str,
) {
    let Err(err) = result else {
        panic!("expected participant control publication rejection ({context}), got Ok");
    };
    assert!(
        !format!("{err:?}").is_empty(),
        "{context}: empty error debug"
    );
}
