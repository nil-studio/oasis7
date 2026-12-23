//! Original-front DATA/publication tests, not full ordinary dispatch admission.
use super::*;
use crate::agent_cell::AgentCell;
use crate::agent_state::AgentState;
use crate::world::paged_actions::{
    PagedActionWorld,
    tests::{Pages, bootstrap, limits, owner_world, pages, parent, quota, work},
};
use crate::{Action, WorldEventBody};
use oasis7_agent_api::world_action::GeoPos;
use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_world_state::control_page_cbor::ControlPageContext;
fn owner(world: World, p: &Pages) -> PagedActionWorld<Pages> {
    let owner = bootstrap(world, p);
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&p.memory, &mut io, work(), 1_000_000, || false).unwrap();
    owner
        .bootstrap_effects(&mut p.clone(), &mut ctx)
        .map_err(|(_, error)| error)
        .unwrap()
}
fn actions() -> Vec<Action> {
    let mut result: Vec<Action> = serde_json::from_str(include_str!("../../../oasis7_agent_api/src/world_action/test_data/action_serde_legacy_v1/action-all-variants-v1.json")).unwrap();
    let rotations: serde_json::Value = serde_json::from_str(include_str!(
        "../../../oasis7_agent_api/src/world_action/test_data/action_serde_v2_rotation.json"
    ))
    .unwrap();
    for sample in rotations["samples"].as_array().unwrap() {
        result.push(serde_json::from_str(sample["wire_json"].as_str().unwrap()).unwrap());
    }
    assert_eq!(result.len(), 92);
    let mut service = result
        .iter()
        .find(|action| matches!(action, Action::OpenEconomicContract { .. }))
        .unwrap()
        .clone();
    if let Action::OpenEconomicContract {
        fulfillment_kind, ..
    } = &mut service
    {
        *fulfillment_kind =
            oasis7_agent_api::world_action::EconomicContractFulfillmentKind::Service;
    }
    result.push(service);
    let mut settled = result
        .iter()
        .find(|action| matches!(action, Action::SettleEconomicContract { .. }))
        .unwrap()
        .clone();
    if let Action::SettleEconomicContract { success, .. } = &mut settled {
        *success = true;
    }
    result.push(settled);
    result
}
#[test]
fn accepted_original_front_all_variants_match_hot_and_publish_real_mailbox_material_prefix() {
    let memory = MemoryBudget::new(512 << 20, 0).unwrap();
    let p = pages(&memory);
    let mut world = World::new();
    world.state.agents.insert(
        "".into(),
        AgentCell::new(AgentState::new("", GeoPos::new(0, 0, 0)), 0),
    );
    world.state.materials.insert("compat".into(), 3);
    world.state.material_ledgers.clear();
    for action in actions() {
        world.submit_action(action);
    }
    let owner = owner(world, &p);
    let mut hot = owner_world(&owner).clone();
    hot.state.time =
        crate::world::step_staged_clock::TickClockDelta::ordinary_after(hot.state.time).time();
    let mut tx = ExecutionTransaction::begin(
        parent(owner.roots().clone()),
        [8; 32],
        &p,
        &memory,
        limits(),
    )
    .unwrap();
    let mut io = quota();
    let cancel: Box<dyn FnMut() -> bool> = Box::new(|| false);
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, cancel).unwrap();
    let mut sink = p.clone();
    let control = crate::world::capability_authorization_command_stage::IndexedCommandControl::new(
        &mut tx,
        &p,
        &mut sink,
        &mut ctx,
        8192,
        8 << 20,
    )
    .unwrap();
    let mut frame = TickFrame::begin(&owner, &control).unwrap_or_else(|_| panic!("ordinary frame"));
    let mut emitted = 0;
    while let Some(front) = frame.next_front(8 << 20).unwrap() {
        let before = hot.journal.events.len();
        hot.append_action_accepted_event(&front.original).unwrap();
        let prepared = frame.prepare_front_accepted(&front, 8 << 20).unwrap();
        match prepared {
            None => assert_eq!(hot.journal.events.len(), before),
            Some(event) => {
                let modified = control
                    .with_io(|_, _, _, ctx| {
                        ctx.clone_override_action_envelope(
                            &Action::QueryObservation {
                                agent_id: "modified".into(),
                            },
                            front.original.id,
                            8 << 20,
                        )
                    })
                    .unwrap();
                let WorldEventBody::Domain(DomainEvent::ActionAccepted { action_kind, .. }) =
                    &event.event.value().body
                else {
                    panic!("Accepted body");
                };
                assert_ne!(action_kind, action_kind_label(&modified.envelope().action));
                let expected = hot.journal.events.last().unwrap();
                assert_eq!(&event.event.value().body, &expected.body);
                assert_eq!(
                    event.event.value().caused_by,
                    Some(CausedBy::Action(front.original.id))
                );
                frame
                    .publish_action_outcome(&front, event, 8 << 20)
                    .unwrap();
                emitted += 1;
                control.with_io(|_, _, _, ctx| {
                    assert_eq!(
                        frame.materials.compatibility(ctx).unwrap(),
                        &hot.state.materials
                    );
                    let read = frame.agents.read("", ctx).unwrap().unwrap();
                    let expected = &hot.state.agents[""].mailbox;
                    assert_eq!(read.mailbox().len(ctx).unwrap(), expected.len());
                    for (i, original) in expected.iter().enumerate() {
                        assert_eq!(read.mailbox().get(i, ctx).unwrap(), Some(original));
                    }
                });
            }
        }
    }
    assert!(emitted > 0);
    assert_eq!(
        frame
            .commands
            .stage
            .as_ref()
            .unwrap()
            .indexed_lifecycle_fields_for_test()
            .2,
        hot.journal.events.as_slice()
    );
    assert!(!control.with_io(|_, _, _, ctx| ctx.is_poisoned()));
}

#[test]
fn actual_paid_fee_reason_rejection_is_no_state_and_does_not_route_actor_mailbox() {
    use oasis7_agent_api::world_action::{MaterialLedgerId, ResourceKind};
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let p = pages(&memory);
    let mut world = World::new();
    world.state.resources.insert(ResourceKind::Data, 0);
    world.state.materials.insert("compat".into(), 3);
    world.state.material_ledgers.insert(
        MaterialLedgerId::world(),
        [("world".into(), 9)].into_iter().collect(),
    );
    world.submit_action(Action::MoveAgent {
        agent_id: "actor".into(),
        to: GeoPos::new(1, 2, 3),
    });
    let owner = owner(world, &p);
    let mut hot = owner_world(&owner).clone();
    hot.state.time =
        crate::world::step_staged_clock::TickClockDelta::ordinary_after(hot.state.time).time();
    let mut tx = ExecutionTransaction::begin(
        parent(owner.roots().clone()),
        [8; 32],
        &p,
        &memory,
        limits(),
    )
    .unwrap();
    let mut io = quota();
    let cancel: Box<dyn FnMut() -> bool> = Box::new(|| false);
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, cancel).unwrap();
    let mut sink = p.clone();
    let control = crate::world::capability_authorization_command_stage::IndexedCommandControl::new(
        &mut tx,
        &p,
        &mut sink,
        &mut ctx,
        8192,
        8 << 20,
    )
    .unwrap();
    let mut frame = TickFrame::begin(&owner, &control).unwrap_or_else(|_| panic!("frame"));
    let front = frame.next_front(8 << 20).unwrap().unwrap();
    let decision = crate::RuleDecision {
        action_id: front.original.id,
        verdict: RuleVerdict::Allow,
        override_action: None,
        cost: crate::ResourceDelta {
            entries: [(ResourceKind::Data, -1)].into_iter().collect(),
        },
        notes: Vec::new(),
    };
    let outcome = frame
        .contribute(|ctx| PaidRuleOutcome::from_decision_for_test(&decision, 8 << 20, ctx))
        .unwrap();
    let WorldEventBody::Domain(movement) = hot.action_to_event(&front.original).unwrap() else {
        panic!("native movement outcome");
    };
    let failure = frame
        .apply_final_rule_fee(
            &front,
            None,
            &outcome,
            Some((front.original.id, &movement)),
            &owner_world(&owner).state.resources,
        )
        .unwrap()
        .expect("actual zero treasury should reject cost");
    hot.append_event(
        WorldEventBody::Domain(DomainEvent::ActionRejected {
            action_id: front.original.id,
            reason: failure.reason().clone(),
        }),
        Some(CausedBy::Action(front.original.id)),
    )
    .unwrap();
    let event = frame
        .prepare_fee_rejected(&front, &failure, 8 << 20)
        .unwrap();
    frame
        .publish_action_outcome(&front, event, 8 << 20)
        .unwrap();
    assert_eq!(
        frame
            .commands
            .stage
            .as_ref()
            .unwrap()
            .indexed_lifecycle_fields_for_test()
            .2,
        hot.journal.events.as_slice()
    );
    control.with_io(|_, _, _, ctx| {
        assert!(
            frame.materials.projection(ctx).unwrap().is_none(),
            "Rejected normalized materials"
        );
        assert_eq!(
            frame.materials.compatibility(ctx).unwrap(),
            &hot.state.materials
        );
        assert_eq!(
            frame
                .materials
                .ledger(&MaterialLedgerId::world(), ctx)
                .unwrap(),
            hot.state.material_ledgers.get(&MaterialLedgerId::world())
        );
    });
}

#[test]
fn same_pool_fee_refusal_and_prepared_outcome_cannot_be_reused_for_another_front() {
    use super::super::build_factory::tests::with_frame;
    use oasis7_agent_api::world_action::ResourceKind;

    const CAP: usize = 1 << 20;
    for reuse_fee in [true, false] {
        let mut world = World::new();
        world.state.resources.insert(ResourceKind::Data, 0);
        for actor in ["original", "other"] {
            world.submit_action(Action::QueryObservation {
                agent_id: actor.into(),
            });
        }
        with_frame(
            world,
            || false,
            |frame, _| {
                let front = frame.next_front(CAP).unwrap().unwrap();
                let other = frame.next_front(CAP).unwrap().unwrap();
                let decision = crate::RuleDecision {
                    action_id: front.original.id,
                    verdict: if reuse_fee {
                        RuleVerdict::Allow
                    } else {
                        RuleVerdict::Deny
                    },
                    override_action: None,
                    cost: crate::ResourceDelta {
                        entries: [(ResourceKind::Data, -1)].into_iter().collect(),
                    },
                    notes: vec!["original rule reason".into()],
                };
                let outcome = frame
                    .contribute(|ctx| PaidRuleOutcome::from_decision_for_test(&decision, CAP, ctx))
                    .unwrap();
                if reuse_fee {
                    let treasury = frame.base.state.resources.clone();
                    let failure = frame
                        .apply_final_rule_fee(&front, None, &outcome, None, &treasury)
                        .unwrap()
                        .unwrap();
                    assert!(matches!(
                        frame.prepare_fee_rejected(&other, &failure, CAP),
                        Err(PagedActionError::Invalid(
                            "outcome fee rejection front or pool"
                        ))
                    ));
                } else {
                    let accepted = frame.prepare_rule_denied(&front, &outcome, CAP).unwrap();
                    assert!(matches!(
                        frame.publish_action_outcome(&other, accepted, CAP),
                        Err(PagedActionError::Invalid("outcome original front"))
                    ));
                }
                assert_eq!(
                    frame.commands.stage.as_ref().unwrap().private_event_count(),
                    0
                );
            },
        );
    }
}

#[test]
fn real_paid_rule_denial_notes_publish_original_rejection_without_material_changes() {
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let p = pages(&memory);
    let mut world = World::new();
    world.submit_action(Action::MoveAgent {
        agent_id: "actor".into(),
        to: GeoPos::new(1, 2, 3),
    });
    let owner = owner(world, &p);
    let mut hot = owner_world(&owner).clone();
    hot.state.time =
        crate::world::step_staged_clock::TickClockDelta::ordinary_after(hot.state.time).time();
    let mut tx = ExecutionTransaction::begin(
        parent(owner.roots().clone()),
        [8; 32],
        &p,
        &memory,
        limits(),
    )
    .unwrap();
    let mut io = quota();
    let cancel: Box<dyn FnMut() -> bool> = Box::new(|| false);
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, cancel).unwrap();
    let mut sink = p.clone();
    let control = crate::world::capability_authorization_command_stage::IndexedCommandControl::new(
        &mut tx,
        &p,
        &mut sink,
        &mut ctx,
        8192,
        8 << 20,
    )
    .unwrap();
    let mut frame = TickFrame::begin(&owner, &control).unwrap_or_else(|_| panic!("frame"));
    let front = frame.next_front(8 << 20).unwrap().unwrap();
    let decision = crate::RuleDecision {
        action_id: front.original.id,
        verdict: crate::RuleVerdict::Deny,
        override_action: None,
        cost: crate::ResourceDelta::default(),
        notes: vec!["first".into(), "second".repeat(512)],
    };
    let outcome = control
        .with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    PaidRuleOutcome::from_decision_for_test(&decision, 8 << 20, ctx)
                })
            })
        })
        .unwrap();
    let expected = DomainEvent::ActionRejected {
        action_id: front.original.id,
        reason: crate::RejectReason::RuleDenied {
            notes: outcome.decision().notes.clone(),
        },
    };
    hot.append_event(
        WorldEventBody::Domain(expected),
        Some(CausedBy::Action(front.original.id)),
    )
    .unwrap();
    let event = frame
        .prepare_rule_denied(&front, &outcome, 8 << 20)
        .unwrap();
    drop(outcome);
    frame
        .publish_action_outcome(&front, event, 8 << 20)
        .unwrap();
    assert_eq!(
        frame
            .commands
            .stage
            .as_ref()
            .unwrap()
            .indexed_lifecycle_fields_for_test()
            .2,
        hot.journal.events.as_slice()
    );
    control.with_io(|_, _, _, ctx| assert!(frame.materials.projection(ctx).unwrap().is_none()));
}
