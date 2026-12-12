use super::super::build_factory::tests::with_frame;
use super::super::rule_frame::TickRulePrefix;
use super::*;
use crate::world::capability_authorization_command_stage::RawCommandWorker;
use crate::{AgentCell, World, WorldEventBody, agent_state::AgentState};
use oasis7_agent_api::world_action::GeoPos;
use oasis7_wasm_executor::bounded_worker::{WorkerExecutableV1, WorkerLimitsV1};
use std::{path::Path, sync::atomic::AtomicBool};

const MAX: usize = 1 << 20;

fn emit(from: &str, to: &str, kind: ResourceKind, amount: i64) -> Action {
    Action::EmitResourceTransfer {
        from_agent_id: from.into(),
        to_agent_id: to.into(),
        kind,
        amount,
    }
}

#[test]
fn native_transfer_uses_latest_paid_stock_and_the_original_fifo_receipts() {
    let mut source = World::new();
    for (id, electricity, data) in [("seller", 100, 7), ("buyer", 5, 0), ("auditor", 0, 2)] {
        let mut actor = AgentCell::new(AgentState::new(id, GeoPos::new(0, 0, 0)), 0);
        actor
            .state
            .resources
            .set(ResourceKind::Electricity, electricity)
            .unwrap();
        actor.state.resources.set(ResourceKind::Data, data).unwrap();
        source.state.agents.insert(id.into(), actor);
    }
    source
        .state
        .data_access_permissions
        .insert("seller".into(), ["auditor".into()].into());

    source.submit_action(Action::MoveAgent {
        agent_id: "seller".into(),
        to: GeoPos::new(0, 1, 0),
    });
    source.submit_action(emit("seller", "buyer", ResourceKind::Electricity, 20));
    source.submit_action(emit("buyer", "buyer", ResourceKind::Electricity, 5));
    source.submit_action(emit("seller", "buyer", ResourceKind::Data, 1));
    source.submit_action(Action::TransferResource {
        from_agent_id: "seller".into(),
        to_agent_id: "buyer".into(),
        kind: ResourceKind::Electricity,
        amount: 1,
    });
    source.submit_action(emit("seller", "auditor", ResourceKind::Data, 3));
    source.submit_action(Action::MoveAgent {
        agent_id: "buyer".into(),
        to: GeoPos::new(0, 1, 0),
    });
    source.submit_action(emit("seller", "buyer", ResourceKind::Electricity, 1));
    let treasury = source.state.resources.clone();
    let mut hot = source.clone();
    with_frame(
        source,
        || false,
        |frame, _| {
            hot.state.time = frame.clock.time();
            let no_reducer = |_: &str, _: &mut ControlPageContext<'_, _>| Ok(None);
            let prefix = || TickRulePrefix {
                treasury: &treasury,
                read_reducer_state: &no_reducer,
            };
            let cancelled = AtomicBool::new(false);
            let mut worker = RawCommandWorker {
                executable: WorkerExecutableV1::FixturePath(Path::new("no-resource-rule-module")),
                limits: WorkerLimitsV1 {
                    address_space_bytes: MAX as u64,
                    max_request_bytes: MAX as u64,
                    max_output_bytes: MAX as u64,
                    wall_time_ms: 1000,
                },
                cancelled: &cancelled,
                maximum_owned: MAX,
            };
            for index in 0..8 {
                let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let settled = if index == 0 {
                    let replacement = emit("seller", "buyer", ResourceKind::Electricity, 90);
                    let settled = frame
                        .settle_rule_override_for_test(&front, replacement.clone(), &treasury, MAX)
                        .unwrap();
                    hot.record_action_override(
                        crate::ActionOverrideRecord {
                            action_id: front.original.id,
                            original_action: front.original.action.clone(),
                            override_action: replacement,
                        },
                        Some(CausedBy::Action(front.original.id)),
                    )
                    .unwrap();
                    settled
                } else {
                    frame
                        .run_and_settle_front_rule(&front, prefix(), &mut worker, &[], MAX)
                        .unwrap_or_else(|_| panic!("native resource transfer Rule"))
                };
                let envelope = frame.admitted_rule_action(&front, &settled).unwrap();
                let expected = hot.action_to_event(envelope).unwrap();
                if index == 7 {
                    assert!(matches!(
                        &expected,
                        WorldEventBody::Domain(DomainEvent::ActionRejected {
                            reason: crate::RejectReason::AgentsNotCoLocated { .. },
                            ..
                        })
                    ));
                }
                hot.preflight_domain_event(&expected).unwrap();
                hot.append_action_accepted_event(&front.original).unwrap();
                let journal_index = hot.journal.events.len();
                let id = hot
                    .append_event(expected, Some(CausedBy::Action(front.original.id)))
                    .unwrap();
                let mut pending = Some(settled);
                let mut actual = frame
                    .dispatch_settled_action(&front, &mut pending, MAX)
                    .unwrap()
                    .unwrap();
                assert!(pending.is_none());
                assert_eq!(actual.result().id, id);
                assert_eq!(actual.result().index, journal_index);
                let stage = frame.commands.stage.as_ref().unwrap();
                assert_eq!(stage.private_event_count(), hot.journal.events.len());
                for (index, event) in hot.journal.events.iter().enumerate() {
                    assert_eq!(
                        stage
                            .clone_private_tick_event(frame.control, index, MAX)
                            .unwrap()
                            .value(),
                        event
                    );
                }
                frame
                    .contribute(|ctx| {
                        for actor in ["seller", "buyer", "auditor"] {
                            let actual = frame.agents.read(actor, ctx)?.unwrap();
                            let expected = &hot.state.agents[actor].mailbox;
                            assert_eq!(actual.mailbox().len(ctx)?, expected.len());
                            for (index, event) in expected.iter().enumerate() {
                                assert_eq!(actual.mailbox().get(index, ctx)?, Some(event));
                            }
                        }
                        Ok(())
                    })
                    .unwrap();
                assert_eq!(
                    frame
                        .run_settled_pre_post_events(
                            &front,
                            &mut actual,
                            prefix(),
                            &mut worker,
                            MAX
                        )
                        .unwrap_or_else(|_| panic!("native resource transfer PostEvent")),
                    0
                );
                assert_eq!(
                    frame
                        .run_settled_post_action(&front, actual, prefix(), &mut worker, MAX)
                        .unwrap_or_else(|_| panic!("native resource transfer PostAction")),
                    0
                );
                let root = frame.prefix_state_root(8 << 20).unwrap();
                assert_eq!(
                    &*root,
                    &hot.current_state_root_hash().unwrap(),
                    "front {index}"
                );
            }
            assert_eq!(
                hot.state.agents["seller"]
                    .state
                    .resources
                    .get(ResourceKind::Electricity),
                10
            );
            assert_eq!(
                hot.state.agents["buyer"]
                    .state
                    .resources
                    .get(ResourceKind::Electricity),
                95
            );
            for (id, data) in [("seller", 4), ("buyer", 0), ("auditor", 5)] {
                assert_eq!(
                    hot.state.agents[id].state.resources.get(ResourceKind::Data),
                    data
                );
            }
        },
    );
}

#[test]
fn receiver_overflow_leaves_both_paid_actors_and_the_journal_untouched() {
    let mut source = World::new();
    for (id, electricity) in [("sender", 5), ("receiver", i64::MAX)] {
        let mut actor = AgentCell::new(AgentState::new(id, GeoPos::new(0, 0, 0)), 0);
        actor
            .state
            .resources
            .set(ResourceKind::Electricity, electricity)
            .unwrap();
        source.state.agents.insert(id.into(), actor);
    }
    source.submit_action(emit("sender", "receiver", ResourceKind::Electricity, 1));
    let treasury = source.state.resources.clone();
    let mut hot = source.clone();
    let retained = source.current_state_root_hash().unwrap();
    let (owner, ()) = super::super::build_factory::tests::with_frame_owner(
        source,
        || false,
        |frame, _| {
            hot.state.time = frame.clock.time();
            let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
            let body = hot.action_to_event(&front.original).unwrap();
            let Err(WorldError::ResourceBalanceInvalid { reason: expected }) =
                hot.append_event(body, Some(CausedBy::Action(front.original.id)))
            else {
                panic!("Hot receiver must reject the same overflow");
            };
            let read_reducer_state = |_: &str, _: &mut ControlPageContext<'_, _>| Ok(None);
            let cancelled = AtomicBool::new(false);
            let mut worker = RawCommandWorker {
                executable: WorkerExecutableV1::FixturePath(Path::new("no-resource-rule-module")),
                limits: WorkerLimitsV1 {
                    address_space_bytes: MAX as u64,
                    max_request_bytes: MAX as u64,
                    max_output_bytes: MAX as u64,
                    wall_time_ms: 1000,
                },
                cancelled: &cancelled,
                maximum_owned: MAX,
            };
            let settled = frame
                .run_and_settle_front_rule(
                    &front,
                    TickRulePrefix {
                        treasury: &treasury,
                        read_reducer_state: &read_reducer_state,
                    },
                    &mut worker,
                    &[],
                    MAX,
                )
                .unwrap_or_else(|_| panic!("native resource transfer Rule"));
            let Err(PagedActionError::Effects(error)) =
                frame.dispatch_settled_action(&front, &mut Some(settled), MAX)
            else {
                panic!("paid receiver must reject the same overflow");
            };
            let Some(WorldError::ResourceBalanceInvalid { reason }) = error.world_error() else {
                panic!("paid transfer must preserve the Hot diagnostic");
            };
            assert_eq!(reason, &expected);
            let stage = frame.commands.stage.as_ref().unwrap();
            assert!(stage.indexed_lifecycle_fields_for_test().0.is_empty());
            assert_eq!(stage.private_event_count(), 0);
            assert!(frame.prefix_state_root(MAX).is_err());
        },
    );
    assert_eq!(
        owner.state().world.current_state_root_hash().unwrap(),
        retained
    );
    assert!(owner.state().world.journal.events.is_empty());
}
