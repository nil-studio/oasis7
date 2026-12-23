#[path = "participant_production_tests.rs"]
mod production_tests;

use super::*;
use crate::service_admission::{
    participant_handover::transaction::ControlPublisher,
    participant_write::{STALE_CONTROL, check_unversioned_agent, unversioned_with_work},
};

fn public(seed: u8) -> [u8; 32] {
    let text = sign_read_request("fixture", (), &hex::encode([seed; 32]))
        .unwrap()
        .subject_public_key;
    hex::decode(text).unwrap().try_into().unwrap()
}

fn install(world: &mut World, intent: &ControlIntentV1, proof: &ControlProofV1) {
    let result = ControlPublisher::for_test(world)
        .commit(&intent.account_key, proof)
        .unwrap();
    assert!(result.1.is_some());
}

fn handed_over() -> (World, ControlIntentV1, String) {
    let (mut world, intent) = registered();
    let agent = world.capability_revocation_state().participants.bindings[&intent.account_key]
        .agent_id
        .clone();
    install(&mut world, &intent, &signed(OWNER_GRANT, &intent, OWNER));
    assert_eq!(check_unversioned_agent(&world, &agent), Ok(()));
    install(
        &mut world,
        &intent,
        &approved(&takeover(&intent, B, "B", 0), B),
    );
    (world, intent, agent)
}

#[test]
fn account_lookup_uses_the_bound_agent_and_rechecks_current_authority() {
    let (mut world, intent) = registered();
    let key = &intent.account_key;
    let receipt = world.capability_revocation_state().participants.bindings[key].clone();
    let agent = &receipt.agent_id;
    let owner = world.current_registered_participant_owner(key).unwrap();
    let canonical = world.current_agent_owner(agent).unwrap();
    assert_eq!(owner.player_id, canonical.player_id);
    assert_eq!(owner.public_key, canonical.public_key);
    assert_eq!(owner.generation, canonical.generation);
    assert_eq!(owner.primary_agent_id, *agent);
    assert!(world.current_registered_participant_owner(agent).is_none());

    // An imported binding cannot rely on the normal Agent ID convention.
    // Change only the registry selector for this lookup-level test.
    let registry = &mut world.capability_revocation_state.participants;
    let mut imported = registry.bindings.remove(key).unwrap();
    imported.imported = true;
    registry.bindings.insert("migrated".into(), imported);
    assert!(world.current_registered_participant_owner(key).is_none());
    let migrated = world
        .current_registered_participant_owner("migrated")
        .unwrap();
    assert_eq!(migrated.primary_agent_id, *agent);
    assert_eq!(migrated.public_key, owner.public_key);

    world
        .capability_revocation_state
        .agent_identities
        .get_mut(agent)
        .unwrap()
        .generation += 1;
    assert!(
        world
            .current_registered_participant_owner("migrated")
            .is_none()
    );
}

#[test]
fn revocation_does_not_restore_old_writes_or_turn_a_retry_into_a_lease() {
    let (mut world, intent, agent) = handed_over();
    assert_eq!(check_unversioned_agent(&world, &agent), Err(STALE_CONTROL));
    assert_eq!(check_unversioned_agent(&world, "other"), Ok(()));
    let original = approved(&takeover(&intent, B, "B", 0), B);
    install(&mut world, &intent, &revoke(&intent, 1));
    let before = world.snapshot();
    let (outcome, publication) = ControlPublisher::for_test(&mut world)
        .commit(&intent.account_key, &original)
        .unwrap();
    assert_eq!(outcome.generation, 1);
    assert!(publication.is_none());
    assert_eq!(world.snapshot(), before);
    assert_eq!(check_unversioned_agent(&world, &agent), Err(STALE_CONTROL));
    let trial = ControlSimulation::new(&world, &intent.account_key).unwrap();
    assert_participant_write_err(
        &trial.projected_production_spend(&agent, 2, &public(B), "authorize", "smelt", 1),
        "trial .projected_production_spend(&agent, 2, &public(B), \"authorize\",...",
    );
}

#[test]
fn projection_checks_device_agent_generation_task_time_and_quota_without_debit() {
    let (mut world, intent, agent) = handed_over();
    let before = world.snapshot();
    let trial = ControlSimulation::new(&world, &intent.account_key).unwrap();
    for (actor, version, key, grant, task, batches, expected) in [
        (agent.as_str(), 1, B, "authorize", "smelt", 3, Some(3)),
        (agent.as_str(), 1, B, "authorize", "smelt", 1, Some(1)),
        (agent.as_str(), 1, B, "authorize", "smelt", 4, None),
        ("other", 1, B, "authorize", "smelt", 1, None),
        (agent.as_str(), 0, B, "authorize", "smelt", 1, None),
        (agent.as_str(), 1, C, "authorize", "smelt", 1, None),
        (agent.as_str(), 1, OWNER, "authorize", "smelt", 1, None),
        (agent.as_str(), 1, B, "authorize", "other", 1, None),
        (agent.as_str(), 1, B, "other", "smelt", 1, None),
    ] {
        assert_eq!(
            trial
                .projected_production_spend(actor, version, &public(key), grant, task, batches)
                .ok(),
            expected,
        );
    }
    assert_eq!(before, world.snapshot());
    install(
        &mut world,
        &intent,
        &approved(&takeover(&intent, C, "C", 1), C),
    );
    let trial = ControlSimulation::new(&world, &intent.account_key).unwrap();
    assert_participant_write_err(
        &trial.projected_production_spend(&agent, 2, &public(B), "authorize", "smelt", 1),
        "trial .projected_production_spend(&agent, 2, &public(B), \"authorize\",...",
    );
    assert_eq!(
        trial.projected_production_spend(&agent, 2, &public(C), "authorize", "smelt", 1),
        Ok(1)
    );
    world.state.time = 41;
    let trial = ControlSimulation::new(&world, &intent.account_key).unwrap();
    assert_participant_write_err(
        &trial.projected_production_spend(&agent, 2, &public(C), "authorize", "smelt", 1),
        "trial .projected_production_spend(&agent, 2, &public(C), \"authorize\",...",
    );
    assert_eq!(check_unversioned_agent(&world, &agent), Err(STALE_CONTROL));
}

#[test]
fn paid_fence_propagates_budget_errors_and_matches_imported_agents_by_binding() {
    let (mut world, intent, _) = handed_over();
    let key = &intent.account_key;
    let imported = "existing-agent";
    let state = &mut world.capability_revocation_state;
    // Exercise just the identifier matching kernel. The full recovery path
    // independently verifies imported receipt history and issuer proof.
    let binding = state.participants.bindings.get_mut(key).unwrap();
    binding.imported = true;
    binding.agent_id = imported.into();
    let mut visits = 0;
    let mut bytes = 0;
    let result = unversioned_with_work(state, imported, |v, b| {
        visits += v;
        bytes += b;
        Ok::<_, ()>(())
    });
    assert_eq!(result, Ok(false));
    assert!(visits > 1 && bytes >= imported.len() as u64);
    assert_eq!(
        unversioned_with_work(state, "other", |_, _| Err("work")),
        Err("work")
    );
    assert_eq!(
        check_unversioned_agent(&world, imported),
        Err(STALE_CONTROL)
    );
    world
        .capability_revocation_state
        .participants
        .bindings
        .remove(key);
    assert_eq!(
        check_unversioned_agent(&world, "orphan"),
        Err(STALE_CONTROL)
    );
}

#[test]
fn legacy_write_fence_is_per_agent_even_with_a_shared_owner_key() {
    let (mut world, intent) = registered();
    let (owner, admission) = request("second", "register-second");
    let second = world
        .apply_participant_registration(&owner, &admission, "main", 0)
        .unwrap();
    let first =
        world.capability_revocation_state().participants.bindings[&intent.account_key].clone();
    assert_eq!(first.owner_public_key, second.owner_public_key);
    assert_ne!(first.agent_id, second.agent_id);
    install(&mut world, &intent, &signed(OWNER_GRANT, &intent, OWNER));
    install(
        &mut world,
        &intent,
        &approved(&takeover(&intent, B, "B", 0), B),
    );
    assert_eq!(
        check_unversioned_agent(&world, &first.agent_id),
        Err(STALE_CONTROL)
    );
    assert_eq!(check_unversioned_agent(&world, &second.agent_id), Ok(()));
}

#[test]
fn a_fresh_signer_grant_fails_but_its_old_receipt_and_revocation_remain_available() {
    use crate::service_admission::AgentSignerDelegationChangeV1;

    let (mut world, intent) = registered();
    let row = &world.capability_revocation_state().participants.bindings[&intent.account_key];
    let change = AgentSignerDelegationChangeV1 {
        world_id: row.world_id.clone(),
        branch_id: "main".to_string(),
        agent_id: row.agent_id.clone(),
        owner_binding: row.owner_binding.clone(),
        agent_identity_generation: row.owner_generation.0,
        generation: 1,
        delegate_public_key: hex::encode(public(C)),
        revoked: false,
        nonce: 1,
    };
    let sign =
        |request| sign_read_request("delegation", request, &hex::encode([OWNER; 32])).unwrap();
    let original = sign(change.clone());
    world.apply_agent_signer_delegation(&original).unwrap();
    install(&mut world, &intent, &signed(OWNER_GRANT, &intent, OWNER));
    install(
        &mut world,
        &intent,
        &approved(&takeover(&intent, B, "B", 0), B),
    );
    let before = world.snapshot();
    world.apply_agent_signer_delegation(&original).unwrap();
    let fresh = AgentSignerDelegationChangeV1 {
        generation: 2,
        nonce: 2,
        ..change
    };
    assert_eq!(
        world
            .apply_agent_signer_delegation(&sign(fresh.clone()))
            .unwrap_err(),
        STALE_CONTROL
    );
    assert_eq!(before, world.snapshot());
    world
        .apply_agent_signer_delegation(&sign(AgentSignerDelegationChangeV1 {
            revoked: true,
            ..fresh
        }))
        .unwrap();
}

#[test]
fn queued_unversioned_action_is_rechecked_at_the_actual_fifo_front() {
    use crate::{Action, ActionEnvelope, DomainEvent, RejectReason, WorldEventBody};
    let (mut world, intent) = registered();
    let agent = world.capability_revocation_state().participants.bindings[&intent.account_key]
        .agent_id
        .clone();
    let envelope = ActionEnvelope {
        id: 21,
        action: Action::MoveAgent {
            agent_id: agent.clone(),
            to: oasis7_agent_api::world_action::GeoPos::new(1, 0, 0),
        },
        governance_authorization: None,
        committed_recipe_origin: None,
    };
    assert!(
        crate::service_admission::participant_write::check_unversioned_action(
            &world,
            &envelope.action
        )
        .is_ok()
    );
    install(&mut world, &intent, &signed(OWNER_GRANT, &intent, OWNER));
    install(
        &mut world,
        &intent,
        &approved(&takeover(&intent, B, "B", 0), B),
    );
    let before = world.snapshot();
    assert!(matches!(
        world.action_to_event(&envelope).unwrap(),
        WorldEventBody::Domain(DomainEvent::ActionRejected {
            action_id: 21,
            reason: RejectReason::RuleDenied { notes },
        }) if notes == [STALE_CONTROL]
    ));
    assert_participant_write_err(
        &world.record_agent_chat_intent(&intent.account_key, &agent, 1, "new"),
        "world .record_agent_chat_intent(&intent.account_key, &agent, 1, \"new\")",
    );
    assert_eq!(before, world.snapshot());
}

fn assert_participant_write_err<T, E: std::fmt::Debug>(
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
