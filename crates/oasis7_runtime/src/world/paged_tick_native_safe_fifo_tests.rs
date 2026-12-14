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
