use super::*;
use crate::service_admission::participant_handover::production::ProductionPublication;
use crate::{CapabilityAuthorizationEvent, DomainEvent, MaterialLedgerId, WorldEventBody};

#[path = "participant_production_scenario.rs"]
mod fixture;

#[path = "participant_production_settlement_tests.rs"]
mod settlement_tests;

fn verify(world: &World, publication: &ProductionPublication) -> Result<(), crate::WorldError> {
    world.verify_participant_production_events(
        &publication.authorization,
        &publication.recipe,
        &publication.position,
    )
}

fn replay(world: &mut World, publication: &ProductionPublication) -> Result<(), crate::WorldError> {
    ControlPublisher::for_test(world).replay_production(
        &publication.authorization,
        &publication.recipe,
        &publication.position,
    )
}

#[test]
fn first_start_debits_once_and_replays_both_effects_on_the_exact_parent() {
    let (mut world, proof) = fixture::ready();
    let mut parent = world.clone();
    let input = MaterialLedgerId::site("input");
    let before = world.journal().len();
    let preview = world.preview_participant_production(&proof).unwrap();
    let (outcome, publication) = ControlPublisher::for_test(&mut world)
        .commit_production(&proof)
        .unwrap();
    let publication = publication.unwrap();
    let position = &publication.position;
    assert_eq!(outcome.cumulative_batches, 1);
    assert_eq!(outcome.generation, 1);
    assert_eq!(preview.decision(), Preview::Proposed(outcome));
    assert_eq!(world.journal().len(), before + 2);
    assert_eq!(
        &world.journal().events[before],
        publication.authorization.as_ref()
    );
    assert_eq!(
        &world.journal().events[before + 1],
        publication.recipe.as_ref()
    );
    assert_eq!(position.authorization_id + 1, position.recipe_id);
    let WorldEventBody::Domain(DomainEvent::RecipeStarted {
        accepted_batches,
        job_id,
        factory_id,
        recipe_id,
        ..
    }) = &publication.recipe.body
    else {
        panic!("missing recipe start")
    };
    assert_eq!(*accepted_batches, 1);
    assert_eq!(*job_id, position.action_id);
    assert_eq!(factory_id, "foundry");
    assert_eq!(recipe_id, "recipe.smelter.iron_ingot");
    assert!(world.state.pending_recipe_jobs.contains_key(job_id));
    assert_eq!(world.state.material_ledgers[&input]["iron_ore"], 96);
    assert_eq!(world.state.material_ledgers[&input]["carbon_fuel"], 99);
    assert_eq!(
        world.current_state_root_hash().unwrap(),
        position.next_state
    );
    assert_eq!(
        world.capability_authorization_root(),
        &position.next_authority
    );
    assert_ne!(position.previous_state, position.next_state);
    assert_ne!(position.previous_authority, position.next_authority);
    world.verify_capability_authorization_root().unwrap();
    let key = &proof.request.control.account_key;
    let (start, digest) = preview.proposed_change().unwrap();
    assert_eq!(start, &publication.recipe.body);
    assert_eq!(
        digest,
        history_digest(
            world
                .capability_revocation_state()
                .participant_controls
                .get(key)
        )
        .unwrap()
    );
    let after = world.snapshot();
    let journal = world.journal().clone();
    let (same, empty) = ControlPublisher::for_test(&mut world)
        .commit_production(&proof)
        .unwrap();
    assert_eq!(outcome, same);
    assert!(empty.is_none());
    assert_participant_commit_err(
        &replay(&mut world, &publication),
        "replay(&mut world, &publication)",
    );
    assert_eq!(after, world.snapshot());
    assert_eq!(&journal, world.journal());
    verify(&parent, &publication).unwrap();
    replay(&mut parent, &publication).unwrap();
    assert_eq!(after, parent.snapshot());
    assert_eq!(&journal, parent.journal());
    let duplicated = ControlPublisher::for_test(&mut parent)
        .commit_production(&proof)
        .unwrap();
    assert_eq!(duplicated.0, outcome);
    assert!(duplicated.1.is_none());
    assert_eq!(after, parent.snapshot());
}

#[test]
fn no_one_sided_install_on_failure_capacity_or_quote_change() {
    let (mut world, proof) = fixture::ready();
    let mut retry = world.clone();
    let expected = ControlPublisher::for_test(&mut retry)
        .commit_production(&proof)
        .unwrap()
        .1
        .unwrap();
    let before = world.snapshot();
    let journal = world.journal().clone();
    world.fail_next_append_after_publication_prepare_for_test();
    let failed = ControlPublisher::for_test(&mut world).commit_production(&proof);
    assert!(matches!(
        failed,
        Err(crate::WorldError::ResourceBalanceInvalid { .. })
    ));
    assert_eq!(world.snapshot(), before);
    assert_eq!(world.journal(), &journal);
    let limit = world.runtime_memory_limits.max_journal_events;
    world.runtime_memory_limits.max_journal_events = journal.len() + 1;
    let limited = world.snapshot();
    assert_participant_commit_err(
        &ControlPublisher::for_test(&mut world).commit_production(&proof),
        "ControlPublisher::for_test(&mut world) .commit_production(&proof)",
    );
    assert_eq!(world.snapshot(), limited);
    assert_eq!(world.journal(), &journal);
    world.runtime_memory_limits.max_journal_events = limit;
    let mut changed = proof.request.clone();
    changed.quote_digest[0] ^= 1;
    assert_participant_commit_err(
        &ControlPublisher::for_test(&mut world).commit_production(&sign(&changed, B)),
        "ControlPublisher::for_test(&mut world) .commit_production(&sign(&chan...",
    );
    assert_eq!(world.snapshot(), before);
    assert_eq!(world.journal(), &journal);
    let installed = ControlPublisher::for_test(&mut world)
        .commit_production(&proof)
        .unwrap()
        .1
        .unwrap();
    assert_eq!(installed.position, expected.position);
    assert_eq!(world.snapshot(), retry.snapshot());
}

#[test]
fn replay_rejects_altered_evidence_order_and_single_event_control_decoding() {
    let (mut world, proof) = fixture::ready();
    let mut parent = world.clone();
    let before = parent.snapshot();
    let journal = parent.journal().clone();
    let publication = ControlPublisher::for_test(&mut world)
        .commit_production(&proof)
        .unwrap()
        .1
        .unwrap();
    let mut swapped = publication.clone();
    std::mem::swap(&mut swapped.authorization, &mut swapped.recipe);
    assert_participant_commit_err(
        &replay(&mut parent, &swapped),
        "replay(&mut parent, &swapped)",
    );
    let mut wrong = publication.clone();
    wrong.recipe.caused_by = None;
    assert_participant_commit_err(&replay(&mut parent, &wrong), "replay(&mut parent, &wrong)");
    let mut wrong = publication.clone();
    let WorldEventBody::Domain(DomainEvent::RecipeStarted {
        accepted_batches, ..
    }) = &mut wrong.recipe.body
    else {
        unreachable!()
    };
    *accepted_batches += 1;
    assert_participant_commit_err(&replay(&mut parent, &wrong), "replay(&mut parent, &wrong)");
    let mut wrong = publication.clone();
    wrong.position.next_state.clear();
    assert_participant_commit_err(&replay(&mut parent, &wrong), "replay(&mut parent, &wrong)");
    let mut wrong = publication.clone();
    wrong.position.parent_journal.clear();
    assert_participant_commit_err(&replay(&mut parent, &wrong), "replay(&mut parent, &wrong)");
    let mut wrong = publication.clone();
    let WorldEventBody::CapabilityAuthorization(
        CapabilityAuthorizationEvent::ParticipantControlCommittedV1 {
            transaction_bytes, ..
        },
    ) = &mut wrong.authorization.body
    else {
        unreachable!()
    };
    transaction_bytes[0] ^= 1;
    assert_participant_commit_err(&replay(&mut parent, &wrong), "replay(&mut parent, &wrong)");
    let WorldEventBody::CapabilityAuthorization(
        CapabilityAuthorizationEvent::ParticipantControlCommittedV1 {
            transaction_bytes, ..
        },
    ) = &publication.authorization.body
    else {
        unreachable!()
    };
    assert_participant_commit_err(&serde_cbor::from_slice::<oasis7_world_state::service_admission::participant_control::transaction::ControlTransactionV1>(transaction_bytes), "serde_cbor::from_slice::<oasis7_world_state::service_admission::parti...");
    assert_participant_commit_err(
        &parent.append_event(publication.authorization.body.clone(), None),
        "parent .append_event(publication.authorization.body.clone(), None)",
    );
    assert_eq!(parent.snapshot(), before);
    assert_eq!(parent.journal(), &journal);
}

fn assert_participant_commit_err<T, E: std::fmt::Debug>(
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
