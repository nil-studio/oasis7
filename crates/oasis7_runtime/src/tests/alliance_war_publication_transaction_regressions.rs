use super::pos;
use crate::*;
use oasis7_agent_api::world_action::ResourceKind;

fn register(world: &mut World, id: &str) {
    world.submit_action(Action::RegisterAgent {
        agent_id: id.into(),
        pos: pos(0, 0),
    });
    world.step().unwrap();
}

fn capture(world: &World, action: Action, matches: fn(&DomainEvent) -> bool) -> DomainEvent {
    let mut next = world.clone();
    let len = next.journal().events.len();
    next.submit_action(action);
    next.step().unwrap();
    next.journal().events[len..]
        .iter()
        .find_map(|entry| match &entry.body {
            WorldEventBody::Domain(event) if matches(event) => Some(event.clone()),
            _ => None,
        })
        .expect("lifecycle event")
}

fn fixtures() -> Vec<(&'static str, World, DomainEvent)> {
    let mut world = World::new();
    for id in ["a", "b", "c", "d"] {
        register(&mut world, id);
    }
    let formed = capture(
        &world,
        Action::FormAlliance {
            proposer_agent_id: "a".into(),
            alliance_id: "red".into(),
            members: vec!["b".into()],
            charter: "r".into(),
        },
        |e| matches!(e, DomainEvent::AllianceFormed { .. }),
    );
    let formed_base = world.clone();
    world
        .append_event_for_test(WorldEventBody::Domain(formed.clone()), None)
        .unwrap();
    let joined = capture(
        &world,
        Action::JoinAlliance {
            operator_agent_id: "a".into(),
            alliance_id: "red".into(),
            member_agent_id: "c".into(),
        },
        |e| matches!(e, DomainEvent::AllianceJoined { .. }),
    );
    let joined_base = world.clone();
    world
        .append_event_for_test(WorldEventBody::Domain(joined.clone()), None)
        .unwrap();
    let left = capture(
        &world,
        Action::LeaveAlliance {
            operator_agent_id: "a".into(),
            alliance_id: "red".into(),
            member_agent_id: "c".into(),
        },
        |e| matches!(e, DomainEvent::AllianceLeft { .. }),
    );
    let left_base = world.clone();
    world
        .append_event_for_test(WorldEventBody::Domain(left.clone()), None)
        .unwrap();
    let dissolved = capture(
        &world,
        Action::DissolveAlliance {
            operator_agent_id: "a".into(),
            alliance_id: "red".into(),
            reason: "done".into(),
        },
        |e| matches!(e, DomainEvent::AllianceDissolved { .. }),
    );
    let dissolved_base = world.clone();

    let blue = capture(
        &world,
        Action::FormAlliance {
            proposer_agent_id: "c".into(),
            alliance_id: "blue".into(),
            members: vec!["d".into()],
            charter: "b".into(),
        },
        |e| matches!(e, DomainEvent::AllianceFormed { .. }),
    );
    world
        .append_event_for_test(WorldEventBody::Domain(blue), None)
        .unwrap();
    world
        .set_agent_resource_balance("a", ResourceKind::Electricity, 10_000)
        .unwrap();
    world
        .set_agent_resource_balance("a", ResourceKind::Data, 10_000)
        .unwrap();
    let declared = capture(
        &world,
        Action::DeclareWar {
            initiator_agent_id: "a".into(),
            war_id: "war".into(),
            aggressor_alliance_id: "red".into(),
            defender_alliance_id: "blue".into(),
            objective: "hold".into(),
            intensity: 2,
        },
        |e| matches!(e, DomainEvent::WarDeclared { .. }),
    );
    let declared_base = world.clone();
    world
        .append_event_for_test(WorldEventBody::Domain(declared.clone()), None)
        .unwrap();
    let due = world.state().wars["war"].declared_at + world.state().wars["war"].max_duration_ticks;
    let concluded = world.prepared_next_due_war_event_for_test(due).unwrap();
    vec![
        ("formed", formed_base, formed),
        ("joined", joined_base, joined),
        ("left", left_base, left),
        ("dissolved", dissolved_base, dissolved),
        ("declared", declared_base, declared),
        ("concluded", world, concluded),
    ]
}

#[test]
fn alliance_membership_keeps_native_first_refusal_and_original_roster() {
    fn rejected(world: &World, action: Action) -> RejectReason {
        let event = capture(world, action, |e| {
            matches!(e, DomainEvent::ActionRejected { .. })
        });
        let DomainEvent::ActionRejected { reason, .. } = event else {
            panic!("expected a refusal");
        };
        reason
    }
    fn denied(world: &World, action: Action, expected: &str) {
        assert!(matches!(
            rejected(world, action),
            RejectReason::RuleDenied { notes } if notes == [expected]
        ));
    }
    fn join(operator: &str, id: &str, member: &str) -> Action {
        Action::JoinAlliance {
            operator_agent_id: operator.into(),
            alliance_id: id.into(),
            member_agent_id: member.into(),
        }
    }
    fn leave(operator: &str, member: &str) -> Action {
        Action::LeaveAlliance {
            operator_agent_id: operator.into(),
            alliance_id: " red ".into(),
            member_agent_id: member.into(),
        }
    }
    fn dissolve(reason: &str) -> Action {
        Action::DissolveAlliance {
            operator_agent_id: "a".into(),
            alliance_id: " red ".into(),
            reason: reason.into(),
        }
    }

    let cases = fixtures();
    let red = &cases[1].1;
    let joined = &cases[2].1;
    let wartime = &cases[5].1;
    assert!(matches!(
        rejected(red, join("missing-operator", " ", "missing-member")),
        RejectReason::AgentNotFound { agent_id } if agent_id == "missing-operator"
    ));
    assert!(matches!(
        rejected(red, join("a", " ", "missing-member")),
        RejectReason::AgentNotFound { agent_id } if agent_id == "missing-member"
    ));
    denied(red, join("a", " ", "c"), "alliance_id cannot be empty");
    denied(
        red,
        join("a", " absent ", "c"),
        "alliance not found: absent",
    );
    denied(
        red,
        leave("d", "c"),
        "operator d is not a member of alliance red",
    );
    denied(red, leave("a", "c"), "member c is not in alliance red");
    denied(
        red,
        leave("a", "b"),
        "alliance must keep at least 2 members; use dissolve_alliance instead",
    );
    denied(
        wartime,
        join("a", " red ", "b"),
        "member b already in alliance red",
    );
    denied(
        wartime,
        join("a", " red ", "c"),
        "member c already belongs to alliance blue",
    );
    denied(
        wartime,
        leave("a", "b"),
        "alliance red has active war and cannot change members",
    );
    denied(
        wartime,
        dissolve("  "),
        "alliance red has active war and cannot dissolve",
    );
    denied(red, dissolve("  "), "dissolve reason cannot be empty");
    assert!(matches!(
        capture(joined, dissolve(" done "), |e| matches!(e, DomainEvent::AllianceDissolved { .. })),
        DomainEvent::AllianceDissolved { operator_agent_id, alliance_id, reason, former_members }
            if operator_agent_id == "a" && alliance_id == "red" && reason == "done"
                && former_members == ["a", "b", "c"]
    ));

    let mut fifo = red.clone();
    let first = fifo.journal().events.len();
    let join_id = fifo.submit_action(join("a", " red ", "c"));
    let leave_id = fifo.submit_action(leave("a", "b"));
    let dissolve_id = fifo.submit_action(Action::DissolveAlliance {
        operator_agent_id: "c".into(),
        alliance_id: " red ".into(),
        reason: " done ".into(),
    });
    fifo.step().unwrap();
    let lifecycle: Vec<_> = fifo.journal().events[first..]
        .iter()
        .filter_map(|entry| match &entry.body {
            WorldEventBody::Domain(
                event @ (DomainEvent::AllianceJoined { .. }
                | DomainEvent::AllianceLeft { .. }
                | DomainEvent::AllianceDissolved { .. }),
            ) => Some((entry.caused_by.clone(), event.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(
        lifecycle,
        [
            (
                Some(CausedBy::Action(join_id)),
                DomainEvent::AllianceJoined {
                    operator_agent_id: "a".into(),
                    alliance_id: "red".into(),
                    member_agent_id: "c".into(),
                }
            ),
            (
                Some(CausedBy::Action(leave_id)),
                DomainEvent::AllianceLeft {
                    operator_agent_id: "a".into(),
                    alliance_id: "red".into(),
                    member_agent_id: "b".into(),
                }
            ),
            (
                Some(CausedBy::Action(dissolve_id)),
                DomainEvent::AllianceDissolved {
                    operator_agent_id: "c".into(),
                    alliance_id: "red".into(),
                    reason: "done".into(),
                    former_members: vec!["a".into(), "c".into()],
                }
            ),
        ]
    );
    assert!(!fifo.state().alliances.contains_key("red"));
}

fn unchanged(world: &World, before: &World, root: &str) {
    assert_eq!(world.snapshot(), before.snapshot());
    assert_eq!(world.journal(), before.journal());
    assert_eq!(
        world.runtime_backpressure_stats(),
        before.runtime_backpressure_stats()
    );
    assert_eq!(
        world.tick_consensus_records(),
        before.tick_consensus_records()
    );
    assert_eq!(world.current_state_root_hash().unwrap(), root);
}

#[test]
fn all_six_raw_events_honor_postprepare_and_retry_replay() {
    let mut bypassed = Vec::new();
    for (index, (name, mut world, event)) in fixtures().into_iter().enumerate() {
        let baseline = world.snapshot();
        let before = world.clone();
        let root = world.current_state_root_hash().unwrap();
        world.fail_next_append_after_publication_prepare_for_test();
        match world.append_event_for_test(
            WorldEventBody::Domain(event.clone()),
            Some(CausedBy::Action(5_400 + index as u64)),
        ) {
            Ok(_) => bypassed.push(name),
            Err(error) => {
                assert!(format!("{error:?}").contains("publication preparation"));
                unchanged(&world, &before, &root);
                let cause = Some(CausedBy::Action(5_410 + index as u64));
                world
                    .append_event_for_test(WorldEventBody::Domain(event), cause.clone())
                    .unwrap();
                assert_eq!(world.journal().events.last().unwrap().caused_by, cause);
                let replay = World::from_snapshot(baseline, world.journal().clone()).unwrap();
                assert_eq!(
                    replay.snapshot(),
                    world.snapshot(),
                    "replay mismatch for {name}"
                );
                assert_eq!(
                    replay.current_state_root_hash().unwrap(),
                    world.current_state_root_hash().unwrap()
                );
            }
        }
    }
    assert!(
        bypassed.is_empty(),
        "events bypassed postprepare failpoint: {bypassed:?}"
    );
}

fn natural(mut world: World, event: DomainEvent, expected: &str) {
    let before = world.clone();
    let root = world.current_state_root_hash().unwrap();
    let error = world
        .append_event_for_test(WorldEventBody::Domain(event), None)
        .unwrap_err();
    assert!(format!("{error:?}").contains(expected), "{error:?}");
    unchanged(&world, &before, &root);
}

#[test]
fn dissolve_operator_failure_does_not_remove_alliance() {
    let (_, world, mut event) = fixtures().remove(3);
    if let DomainEvent::AllianceDissolved {
        operator_agent_id, ..
    } = &mut event
    {
        *operator_agent_id = "c".into();
    }
    natural(world, event, "not a member");
}

#[test]
fn war_second_resource_failure_does_not_debit_first() {
    let (_, world, event) = fixtures().remove(4);
    let mut state = world.state().clone();
    state
        .agents
        .get_mut("a")
        .unwrap()
        .state
        .resources
        .set(ResourceKind::Data, 0)
        .unwrap();
    natural(World::new_with_state(state), event, "data debit failed");
}

#[test]
fn success_routes_only_domain_actor_and_replays_roots() {
    for (_, base, event) in fixtures() {
        let actor = event.agent_id().map(str::to_string);
        let before = base
            .state()
            .agents
            .iter()
            .map(|(id, cell)| (id.clone(), cell.mailbox.len()))
            .collect::<std::collections::BTreeMap<_, _>>();
        let baseline = base.snapshot();
        let mut world = base;
        world
            .append_event_for_test(WorldEventBody::Domain(event), None)
            .unwrap();
        for (id, count) in before {
            assert_eq!(
                world.state().agents[&id].mailbox.len(),
                count + usize::from(actor.as_deref() == Some(id.as_str()))
            );
        }
        let replay = World::from_snapshot(baseline, world.journal().clone()).unwrap();
        assert_eq!(
            replay.snapshot(),
            world.snapshot(),
            "replay mismatch for {actor:?}"
        );
        assert_eq!(
            replay.current_state_root_hash().unwrap(),
            world.current_state_root_hash().unwrap()
        );
    }
}

fn declare_war(initiator: &str, war_id: &str) -> Action {
    Action::DeclareWar {
        initiator_agent_id: initiator.into(),
        war_id: war_id.into(),
        aggressor_alliance_id: " red ".into(),
        defender_alliance_id: " blue ".into(),
        objective: " hold ".into(),
        intensity: 2,
    }
}

#[test]
fn war_declaration_preserves_native_first_refusal_and_exact_stock() {
    fn refusal(world: &World, action: Action) -> RejectReason {
        let DomainEvent::ActionRejected { reason, .. } = capture(world, action, |event| {
            matches!(event, DomainEvent::ActionRejected { .. })
        }) else {
            panic!("expected a native war action refusal");
        };
        reason
    }

    let mut cases = fixtures();
    let (_, mut settled, conclusion) = cases.remove(5);
    let (_, mut base, _) = cases.remove(4);
    assert!(matches!(
        refusal(&base, declare_war("absent", " ")),
        RejectReason::AgentNotFound { agent_id } if agent_id == "absent"
    ));
    assert!(matches!(
        refusal(&base, declare_war("a", " ")),
        RejectReason::RuleDenied { notes } if notes == ["war_id cannot be empty"]
    ));

    settled
        .append_event_for_test(WorldEventBody::Domain(conclusion), None)
        .unwrap();
    assert!(!settled.state().wars["war"].active);
    assert!(matches!(
        refusal(&settled, declare_war("a", " war ")),
        RejectReason::RuleDenied { notes } if notes == ["war already exists: war"]
    ));

    base.set_agent_resource_balance("a", ResourceKind::Electricity, 19)
        .unwrap();
    base.set_agent_resource_balance("a", ResourceKind::Data, 13)
        .unwrap();
    assert!(matches!(
        refusal(&base, declare_war("a", " war ")),
        RejectReason::InsufficientResource {
            agent_id,
            kind: ResourceKind::Electricity,
            requested: 20,
            available: 19,
        } if agent_id == "a"
    ));
    base.set_agent_resource_balance("a", ResourceKind::Electricity, 20)
        .unwrap();
    assert!(matches!(
        refusal(&base, declare_war("a", " war ")),
        RejectReason::InsufficientResource {
            agent_id,
            kind: ResourceKind::Data,
            requested: 14,
            available: 13,
        } if agent_id == "a"
    ));
    base.set_agent_resource_balance("a", ResourceKind::Data, 14)
        .unwrap();
    let first = base.journal().events.len();
    let id = base.submit_action(declare_war("a", " war "));
    base.step().unwrap();
    assert!(base.journal().events[first..].iter().any(|entry| {
        entry.caused_by == Some(CausedBy::Action(id))
            && entry.body
                == WorldEventBody::Domain(DomainEvent::WarDeclared {
                    initiator_agent_id: "a".into(),
                    war_id: "war".into(),
                    aggressor_alliance_id: "red".into(),
                    defender_alliance_id: "blue".into(),
                    objective: "hold".into(),
                    intensity: 2,
                    mobilization_electricity_cost: 20,
                    mobilization_data_cost: 14,
                })
    }));
    let resources = &base.state().agents["a"].state.resources;
    assert_eq!(resources.get(ResourceKind::Electricity), 0);
    assert_eq!(resources.get(ResourceKind::Data), 0);
}

#[test]
fn war_declaration_blocks_later_same_tick_dissolution_and_declaration() {
    let (_, mut fifo, _) = fixtures().remove(4);
    fifo.set_agent_resource_balance("a", ResourceKind::Electricity, 20)
        .unwrap();
    fifo.set_agent_resource_balance("a", ResourceKind::Data, 14)
        .unwrap();
    assert!(fifo.state().wars.is_empty());

    let first = fifo.journal().events.len();
    let declared = fifo.submit_action(declare_war("a", " war "));
    let dissolved = fifo.submit_action(Action::DissolveAlliance {
        operator_agent_id: "a".into(),
        alliance_id: " red ".into(),
        reason: " done ".into(),
    });
    let other_war = fifo.submit_action(declare_war("a", " another "));
    fifo.step().unwrap();

    let events: Vec<_> = fifo.journal().events[first..]
        .iter()
        .filter_map(|entry| match &entry.body {
            WorldEventBody::Domain(
                event @ (DomainEvent::WarDeclared { .. } | DomainEvent::ActionRejected { .. }),
            ) => Some((entry.caused_by.clone(), event)),
            _ => None,
        })
        .collect();
    assert_eq!(events.len(), 3);
    assert!(matches!(
        &events[0],
        (Some(CausedBy::Action(id)), DomainEvent::WarDeclared { war_id, .. })
            if *id == declared && war_id == "war"
    ));
    for (event, expected_id, note) in [
        (
            &events[1],
            dissolved,
            "alliance red has active war and cannot dissolve",
        ),
        (
            &events[2],
            other_war,
            "aggressor or defender alliance already has an active war",
        ),
    ] {
        assert!(matches!(
            event,
            (Some(CausedBy::Action(cause)), DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied { notes },
            }) if *cause == expected_id && *action_id == expected_id
                && notes.len() == 1 && notes[0] == note
        ));
    }
    assert_eq!(fifo.state().wars.len(), 1);
    assert!(fifo.state().wars["war"].active);
    assert_eq!(fifo.state().alliances["red"].members, ["a", "b"]);
}
