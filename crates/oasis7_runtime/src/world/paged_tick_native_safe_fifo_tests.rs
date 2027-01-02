//! Exercise the actual signed lineage, not a fabricated authorization record.
use super::*;
use crate::CapabilityAuthorizationEvent;
use crate::world::safe_alternative::guard::tests::bound_fixture;

#[test]
fn signed_outcome_matches_hot_and_does_not_block_the_next_original() {
    for refused in [false, true] {
        let (mut source, original) = bound_fixture();
        if refused {
            source.state.gameplay_policy.forbidden_location_ids = vec!["20:0:0".into()];
        }
        let next = source.submit_action(Action::MoveAgent {
            agent_id: "agent".into(),
            to: GeoPos::new(41, 0, 0),
        });
        let mut hot = source.clone();
        let start = hot.journal.events.len();
        hot.step_with_modules(&mut NoModule).unwrap();
        let events = &hot.journal.events[start..];
        let end = events
            .iter()
            .rposition(|e| e.caused_by == Some(CausedBy::Action(next)))
            .unwrap()
            + 1;
        let events = &events[..end];
        let terminals = events
            .iter()
            .filter_map(|e| match &e.body {
                WorldEventBody::CapabilityAuthorization(
                    CapabilityAuthorizationEvent::SafeAlternativeOutcomeRecorded {
                        key,
                        action_id,
                        event_id,
                    },
                ) => Some((key, *action_id, *event_id)),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(terminals.len(), 1);
        let (key, action_id, event_id) = terminals[0];
        assert_eq!(action_id, original.id);
        let expected = &hot.capability_revocation_state.safe_alternatives[key];
        assert_eq!(expected["outcome"]["event_id"], event_id);
        assert_eq!(
            expected["state"],
            if refused { "rejected" } else { "applied" }
        );
        let mut prefix = source.clone();
        prefix.state.time = events[0].time;
        for event in events {
            prefix
                .append_event(event.body.clone(), event.caused_by.clone())
                .unwrap();
        }
        let root = prefix.current_state_root_hash().unwrap();
        with_phase(source, no_stop, |phase, worker| {
            let mut drained = phase
                .drain_native_fifo(worker, MAX)
                .unwrap_or_else(|_| panic!("signed FIFO failed, refusal={refused}"));
            let frame = &mut drained.frame;
            let stage = frame.commands.stage.as_ref().unwrap();
            assert_eq!(stage.private_event_count(), events.len());
            for (index, e) in events.iter().enumerate() {
                assert_eq!(
                    stage
                        .clone_private_tick_event(frame.control, index, MAX)
                        .unwrap()
                        .value(),
                    e
                );
            }
            assert_eq!(
                &frame.commands.updates.safe_alternatives[key].value,
                expected
            );
            assert_eq!(
                frame.commands.root.as_ref().unwrap().value,
                hot.capability_authorization_root()
            );
            assert_eq!(&*frame.prefix_state_root(MAX).unwrap(), &root);
        });
    }
}

#[test]
fn second_consumption_of_the_same_bound_original_aborts_the_private_prefix() {
    let (mut source, original) = bound_fixture();
    source.pending_actions.push_back(original);
    with_phase(source, no_stop, |phase, worker| {
        let control = phase.frame.control;
        assert!(phase.drain_native_fifo(worker, MAX).is_err());
        assert_aborted(control);
    });
}

#[test]
fn prior_starter_claim_invalidates_a_signed_participant_move() {
    use crate::world::participant_tests::{fixture, policy, request};
    use crate::world::safe_alternative::tests::{execute, proposal, signed};
    use oasis7_client_api::{
        safe_alternative::{SafeAlternativeCommandV1, SafeAlternativeOperationV1 as Op},
        world_service::sign_read_request,
    };
    let mut world = fixture();
    world
        .install_private_participant_fixture_policy(policy())
        .unwrap();
    let (r, a) = request("account", "op");
    let receipt = world
        .apply_participant_registration(&r, &a, "main", 0)
        .unwrap();
    let private = hex::encode([72; 32]);
    let bind = |mut command: SafeAlternativeCommandV1| {
        command.genesis_digest = "genesis".into();
        command.agent_id = receipt.agent_id.clone();
        command.owner_binding = receipt.owner_binding.clone();
        sign_read_request(command.signing_domain(), command.clone(), &private).unwrap()
    };
    world.submit_action(Action::ClaimStarterOc {
        agent_id: receipt.agent_id.clone(),
        player_id: "other".into(),
        public_key: Some("3333333333333333333333333333333333333333333333333333333333333333".into()),
        sybil_attestation: None,
    });
    let record = world
        .apply_authenticated_safe_alternative(&bind(proposal(&private, "guard-order").request))
        .unwrap();
    let candidate = &record["candidates"][0];
    let confirm = signed(
        &private,
        Op::Confirm {
            request_id: record["request_id"].as_str().unwrap().into(),
            generation: 1,
            candidate_id: candidate["candidate_id"].as_str().unwrap().into(),
            candidate_digest: candidate["candidate_digest"].as_str().unwrap().into(),
            confirmation_id: "guard-confirm".into(),
            valid_until_tick: 15,
        },
    );
    let record = world
        .apply_authenticated_safe_alternative(&bind(confirm.request))
        .unwrap();
    world
        .apply_authenticated_safe_alternative(&bind(execute(&private, &record).request))
        .unwrap();

    let id = world.pending_actions.back().unwrap().id;
    world
        .safe_alternative_action_guard(world.pending_actions.back().unwrap())
        .unwrap();
    let mut hot = world.clone();
    let start = hot.journal.events.len();
    hot.step_with_modules(&mut NoModule).unwrap();
    assert!(hot.state.starter_oc_claims.contains_key(&receipt.agent_id));
    assert!(hot.current_agent_owner(&receipt.agent_id).is_none());
    let events = &hot.journal.events[start..];
    let end=events.iter().position(|e| matches!(&e.body,WorldEventBody::CapabilityAuthorization(CapabilityAuthorizationEvent::SafeAlternativeOutcomeRecorded{action_id,..}) if *action_id==id)).unwrap();
    assert!(format!("{:?}", &events[..=end]).contains("authority_changed"));
    with_phase(world, no_stop, |phase, worker| {
        let mut drained = phase
            .drain_native_fifo(worker, MAX)
            .unwrap_or_else(|_| panic!("participant FIFO"));
        let frame = &mut drained.frame;
        let stage = frame.commands.stage.as_ref().unwrap();
        assert_eq!(stage.private_event_count(), end + 1);
        for (i, event) in events[..=end].iter().enumerate() {
            assert_eq!(
                stage
                    .clone_private_tick_event(frame.control, i, MAX)
                    .unwrap()
                    .value(),
                event
            );
        }
    });
}
