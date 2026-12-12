use super::super::build_factory::tests::with_frame;
use super::super::rule_frame::TickRulePrefix;
use super::*;
use crate::world::capability_authorization_command_stage::RawCommandWorker;
use crate::{AgentCell, World, agent_state::AgentState};
use oasis7_agent_api::world_action::GeoPos;
use oasis7_wasm_executor::bounded_worker::{WorkerExecutableV1, WorkerLimitsV1};
use std::{path::Path, sync::atomic::AtomicBool};

const MAX: usize = 1 << 20;
fn collect(actor: &str, electricity_cost: i64, data_amount: i64) -> Action {
    Action::CollectData {
        collector_agent_id: actor.into(),
        electricity_cost,
        data_amount,
    }
}

#[test]
fn collection_debits_and_credits_latest_stock_and_preserves_native_rejections() {
    let mut source = World::new();
    let mut actor = AgentCell::new(AgentState::new("collector", GeoPos::new(0, 0, 0)), 0);
    actor
        .state
        .resources
        .set(ResourceKind::Electricity, 7)
        .unwrap();
    source.state.agents.insert("collector".into(), actor);
    for (id, cost, data) in [
        ("collector", 3, 5),
        ("missing", -2, -3),
        ("collector", -2, -3),
        ("collector", 0, -3),
        ("collector", 2, -3),
        ("collector", 5, 1),
        ("collector", 4, 2),
    ] {
        source.submit_action(collect(id, cost, data));
    }
    let treasury = source.state.resources.clone();
    let mut hot = source.clone();
    with_frame(
        source,
        || false,
        |frame, _| {
            hot.state.time = frame.clock.time();
            let no_reducer = |_: &str,
                              _: &mut oasis7_world_state::control_page_cbor::ControlPageContext<
                '_,
                _,
            >| Ok(None);
            let prefix = || TickRulePrefix {
                treasury: &treasury,
                read_reducer_state: &no_reducer,
            };
            let cancelled = AtomicBool::new(false);
            let mut worker = RawCommandWorker {
                executable: WorkerExecutableV1::FixturePath(Path::new(
                    "no-data-collection-rule-module",
                )),
                limits: WorkerLimitsV1 {
                    address_space_bytes: MAX as u64,
                    max_request_bytes: MAX as u64,
                    max_output_bytes: MAX as u64,
                    wall_time_ms: 1000,
                },
                cancelled: &cancelled,
                maximum_owned: MAX,
            };
            for index in 0..7 {
                let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let settled = frame
                    .run_and_settle_front_rule(&front, prefix(), &mut worker, &[], MAX)
                    .unwrap_or_else(|_| panic!("native Data collection Rule"));
                let selected = frame.admitted_rule_action(&front, &settled).unwrap();
                let expected = hot.action_to_event(selected).unwrap();
                hot.preflight_domain_event(&expected).unwrap();
                hot.append_action_accepted_event(&front.original).unwrap();
                let id = hot
                    .append_event(expected, Some(CausedBy::Action(front.original.id)))
                    .unwrap();
                let mut pending = Some(settled);
                let mut actual = frame
                    .dispatch_settled_action(&front, &mut pending, MAX)
                    .unwrap()
                    .unwrap();
                assert!(pending.is_none());
                assert_eq!(id, actual.result().id);
                assert_eq!(hot.journal.events.len() - 1, actual.result().index);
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
                        let cell = frame.agents.read("collector", ctx)?.unwrap();
                        let mailbox = &hot.state.agents["collector"].mailbox;
                        assert_eq!(cell.mailbox().len(ctx)?, mailbox.len());
                        for (index, event) in mailbox.iter().enumerate() {
                            assert_eq!(cell.mailbox().get(index, ctx)?, Some(event));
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
                        .unwrap_or_else(|_| panic!("native Data collection PostEvent")),
                    0
                );
                assert_eq!(
                    frame
                        .run_settled_post_action(&front, actual, prefix(), &mut worker, MAX)
                        .unwrap_or_else(|_| panic!("native Data collection PostAction")),
                    0
                );
                let root = frame.prefix_state_root(8 << 20).unwrap();
                assert_eq!(
                    &*root,
                    &hot.current_state_root_hash().unwrap(),
                    "front {index}"
                );
            }
            let stock = &hot.state.agents["collector"].state.resources;
            assert!(!stock.amounts.contains_key(&ResourceKind::Electricity));
            assert_eq!(stock.get(ResourceKind::Data), 7);
        },
    );
}

#[test]
fn collection_overflow_refuses_before_either_balance_or_journal_is_installed() {
    use crate::WorldError;
    use crate::WorldEventBody;

    let mut source = World::new();
    let mut actor = AgentCell::new(AgentState::new("collector", GeoPos::new(0, 0, 0)), 0);
    actor
        .state
        .resources
        .set(ResourceKind::Electricity, 7)
        .unwrap();
    actor
        .state
        .resources
        .set(ResourceKind::Data, i64::MAX)
        .unwrap();
    source.state.agents.insert("collector".into(), actor);
    source.submit_action(collect("collector", 3, 1));
    let mut hot = source.clone();
    let treasury = source.state.resources.clone();
    let root_before = source.current_state_root_hash().unwrap();
    let (owner, ()) = super::super::build_factory::tests::with_frame_owner(
        source,
        || false,
        |frame, _| {
            hot.state.time = frame.clock.time();
            let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
            let expected = hot.action_to_event(&front.original).unwrap();
            assert!(matches!(
                expected,
                WorldEventBody::Domain(DomainEvent::DataCollected { .. })
            ));
            let Err(WorldError::ResourceBalanceInvalid { reason: hot_reason }) =
                hot.append_event(expected, Some(CausedBy::Action(front.original.id)))
            else {
                panic!("Hot must reject the overflow");
            };
            let no_reducer = |_: &str, _: &mut ControlPageContext<'_, _>| Ok(None);
            let prefix = TickRulePrefix {
                treasury: &treasury,
                read_reducer_state: &no_reducer,
            };
            let cancelled = AtomicBool::new(false);
            let mut worker = RawCommandWorker {
                executable: WorkerExecutableV1::FixturePath(Path::new(
                    "no-data-collection-rule-module",
                )),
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
                .run_and_settle_front_rule(&front, prefix, &mut worker, &[], MAX)
                .unwrap_or_else(|_| panic!("native Data collection Rule"));
            let Err(PagedActionError::Effects(error)) =
                frame.dispatch_settled_action(&front, &mut Some(settled), MAX)
            else {
                panic!("paid native collection must refuse on the exact overflow");
            };
            let Some(WorldError::ResourceBalanceInvalid { reason }) = error.world_error() else {
                panic!("paid native collection must preserve the Hot balance diagnostic");
            };
            assert_eq!(reason, &hot_reason);
            let stage = frame.commands.stage.as_ref().unwrap();
            let (stocks, _, journal) = stage.indexed_lifecycle_fields_for_test();
            assert!(stocks.is_empty());
            assert!(journal.is_empty());
            assert!(frame.control.with_io(|_, _, _, ctx| ctx.is_poisoned()));
            assert!(frame.prefix_state_root(MAX).is_err());
        },
    );
    assert_eq!(
        owner.state().world.current_state_root_hash().unwrap(),
        root_before
    );
    assert!(owner.state().world.journal.events.is_empty());
}

#[test]
fn collection_late_cancellation_preserves_the_previous_paid_prefix() {
    use std::cell::Cell;

    let mut source = World::new();
    let mut actor = AgentCell::new(AgentState::new("collector", GeoPos::new(0, 0, 0)), 0);
    actor
        .state
        .resources
        .set(ResourceKind::Electricity, 7)
        .unwrap();
    source.state.agents.insert("collector".into(), actor);
    source.submit_action(collect("collector", 3, 5));
    source.submit_action(collect("collector", 4, 2));
    let treasury = source.state.resources.clone();
    let retained = source.current_state_root_hash().unwrap();

    let run = |stop: Option<usize>| {
        let polls = Cell::new(0);
        let armed = Cell::new(false);
        let mut cancel = || {
            if !armed.get() {
                return false;
            }
            polls.set(polls.get() + 1);
            stop == Some(polls.get())
        };
        let cancelled = &mut cancel as &mut dyn FnMut() -> bool;
        let (owner, ()) = super::super::build_factory::tests::with_frame_owner(
            source.clone(),
            cancelled,
            |frame, _| {
                let no_reducer = |_: &str, _: &mut ControlPageContext<'_, _>| Ok(None);
                let prefix = || TickRulePrefix {
                    treasury: &treasury,
                    read_reducer_state: &no_reducer,
                };
                let flag = AtomicBool::new(false);
                let mut worker = RawCommandWorker {
                    executable: WorkerExecutableV1::FixturePath(Path::new(
                        "no-data-collection-rule-module",
                    )),
                    limits: WorkerLimitsV1 {
                        address_space_bytes: MAX as u64,
                        max_request_bytes: MAX as u64,
                        max_output_bytes: MAX as u64,
                        wall_time_ms: 1000,
                    },
                    cancelled: &flag,
                    maximum_owned: MAX,
                };
                let earlier = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let settled = frame
                    .run_and_settle_front_rule(&earlier, prefix(), &mut worker, &[], MAX)
                    .unwrap_or_else(|_| panic!("earlier paid collection Rule"));
                assert!(
                    frame
                        .dispatch_settled_action(&earlier, &mut Some(settled), MAX)
                        .unwrap()
                        .is_some()
                );
                let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let settled = frame
                    .run_and_settle_front_rule(&front, prefix(), &mut worker, &[], MAX)
                    .unwrap_or_else(|_| panic!("second paid collection Rule"));

                armed.set(true);
                let result = frame.dispatch_settled_action(&front, &mut Some(settled), MAX);
                armed.set(false);
                let stage = frame.commands.stage.as_ref().unwrap();
                let (stocks, _, journal) = stage.indexed_lifecycle_fields_for_test();
                let row = &stocks["collector"];
                if stop.is_some() {
                    assert!(result.is_err());
                    assert_eq!(row.resources.get(ResourceKind::Electricity), 4);
                    assert_eq!(row.resources.get(ResourceKind::Data), 5);
                    assert_eq!(journal.len(), 1);
                    assert!(frame.control.with_io(|_, _, _, ctx| ctx.is_poisoned()));
                    assert!(frame.prefix_state_root(MAX).is_err());
                } else {
                    assert!(result.unwrap().is_some());
                    assert_eq!(row.resources.get(ResourceKind::Electricity), 0);
                    assert_eq!(row.resources.get(ResourceKind::Data), 7);
                    assert_eq!(journal.len(), 2);
                }
            },
        );
        assert_eq!(
            owner.state().world.current_state_root_hash().unwrap(),
            retained
        );
        assert!(owner.state().world.journal.events.is_empty());
        polls.get()
    };
    let last = run(None);
    assert!(last > 1);
    assert_eq!(run(Some(last)), last);
}
