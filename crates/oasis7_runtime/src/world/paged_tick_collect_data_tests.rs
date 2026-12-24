use super::super::build_factory::tests::with_frame;
use super::super::rule_frame::TickRulePrefix;
use super::*;
use crate::world::capability_authorization_command_stage::RawCommandWorker;
use crate::{AgentCell, World, agent_state::AgentState};
use oasis7_agent_api::world_action::GeoPos;
use oasis7_wasm_executor::bounded_worker::{WorkerExecutableV1, WorkerLimitsV1};
use std::{path::Path, sync::atomic::AtomicBool};

const MAX: usize = 1 << 20;
const PRIVATE: &str = "9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60";
const PUBLIC: &str = "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a";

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
    compare_paid_collection(source, 7, |hot| {
        let stock = &hot.state.agents["collector"].state.resources;
        assert!(!stock.amounts.contains_key(&ResourceKind::Electricity));
        assert_eq!(stock.get(ResourceKind::Data), 7);
    });
}

fn compare_paid_collection(source: World, count: usize, verify: impl FnOnce(&World)) {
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
            for index in 0..count {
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
            verify(&hot);
        },
    );
}

pub(in super::super) fn signed_collection_case() -> World {
    use oasis7_proto::collect_data_auth::sign_authorization;
    let mut source = World::new();
    for (id, electricity) in [("collector", 7), ("other", 100)] {
        let mut cell = AgentCell::new(AgentState::new(id, GeoPos::new(0, 0, 0)), 0);
        cell.state
            .resources
            .set(ResourceKind::Electricity, electricity)
            .unwrap();
        source.state.agents.insert(id.into(), cell);
    }
    source.state.starter_oc_claims.insert(
        "retained-binding".into(),
        oasis7_world_state::StarterOcClaimState {
            agent_id: "collector".into(),
            player_id: "player".into(),
            public_key: Some(PUBLIC.into()),
            ..Default::default()
        },
    );
    source.state.authenticated_collect_data_last_nonces.insert(
        "player".into(),
        [("legacy-key".into(), 3), (PUBLIC.into(), 5)]
            .into_iter()
            .collect(),
    );
    for (actor, cost, nonce, corrupt) in [
        ("collector", 2, 7, false),
        ("collector", 2, 7, false),
        ("other", 2, 8, true),
        ("other", 2, 8, false),
        ("collector", 10, 8, false),
        ("collector", 2, 8, false),
    ] {
        let signature = if corrupt {
            "bad-signature".into()
        } else {
            sign_authorization(
                COLLECT_DATA_SUBMIT_OPERATION,
                cost,
                3,
                "player",
                PUBLIC,
                nonce,
                PRIVATE,
            )
            .unwrap()
        };
        source.submit_action(Action::CollectDataAuthenticated {
            collector_agent_id: actor.into(),
            electricity_cost: cost,
            data_amount: 3,
            player_id: "player".into(),
            public_key: PUBLIC.into(),
            nonce,
            signature,
        });
    }
    source
}

#[test]
fn signed_collection_keeps_original_refusal_order_and_advances_only_accepted_nonces() {
    let source = signed_collection_case();
    compare_paid_collection(source, 6, |hot| {
        use crate::{RejectReason, WorldEventBody};
        let results = hot
            .journal
            .events
            .iter()
            .filter_map(|event| match &event.body {
                WorldEventBody::Domain(event) => Some(event),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert!(matches!(results.as_slice(), [
            DomainEvent::DataCollectedAuthenticated { nonce: 7, .. },
            DomainEvent::ActionRejected { reason: RejectReason::RuleDenied { notes: replay }, .. },
            DomainEvent::ActionRejected { reason: RejectReason::RuleDenied { notes: sig }, .. },
            DomainEvent::ActionRejected { reason: RejectReason::RuleDenied { notes: binding }, .. },
            DomainEvent::ActionRejected { reason: RejectReason::InsufficientResource { .. }, .. },
            DomainEvent::DataCollectedAuthenticated { nonce: 8, .. },
        ] if replay[0].contains("nonce replay") && sig[0].contains("signature invalid")
            && binding[0].contains("requires exactly one starter OC")));
        let stock = &hot.state.agents["collector"].state.resources;
        assert_eq!(stock.get(ResourceKind::Electricity), 3);
        assert_eq!(stock.get(ResourceKind::Data), 6);
        let nonces = &hot.state.authenticated_collect_data_last_nonces["player"];
        assert_eq!(nonces[PUBLIC], 8);
        assert_eq!(nonces["legacy-key"], 3);
    });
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
            assert_collect_data_err(
                &frame.prefix_state_root(MAX),
                "frame.prefix_state_root(MAX)",
            );
        },
    );
    assert_eq!(
        owner.state().world.current_state_root_hash().unwrap(),
        root_before
    );
    assert!(owner.state().world.journal.events.is_empty());
}

#[test]
fn signed_collection_late_cancellation_preserves_stock_nonce_and_journal() {
    use crate::world::paged_actions::tests::{quota, work};
    use oasis7_proto::collect_data_auth::sign_authorization;
    use std::cell::Cell;

    let mut source = World::new();
    let mut actor = AgentCell::new(AgentState::new("collector", GeoPos::new(0, 0, 0)), 0);
    actor
        .state
        .resources
        .set(ResourceKind::Electricity, 7)
        .unwrap();
    source.state.agents.insert("collector".into(), actor);
    source.state.starter_oc_claims.insert(
        "retained-binding".into(),
        oasis7_world_state::StarterOcClaimState {
            agent_id: "collector".into(),
            player_id: "player".into(),
            public_key: Some(PUBLIC.into()),
            ..Default::default()
        },
    );
    for (electricity_cost, data_amount, nonce) in [(3, 5, 1), (4, 2, 2)] {
        let signature = sign_authorization(
            COLLECT_DATA_SUBMIT_OPERATION,
            electricity_cost,
            data_amount,
            "player",
            PUBLIC,
            nonce,
            PRIVATE,
        )
        .unwrap();
        source.submit_action(Action::CollectDataAuthenticated {
            collector_agent_id: "collector".into(),
            electricity_cost,
            data_amount,
            player_id: "player".into(),
            public_key: PUBLIC.into(),
            nonce,
            signature,
        });
    }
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
            |frame, memory| {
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
                let mut value_quota = quota();
                let mut meter =
                    ControlPageContext::new(memory, &mut value_quota, work(), 100_000, || false)
                        .unwrap();
                let nonce = frame
                    .collect_data_nonces
                    .last("player", PUBLIC, &mut meter)
                    .unwrap();
                if stop.is_some() {
                    assert_collect_data_err(&result, "result");
                    assert_eq!(row.resources.get(ResourceKind::Electricity), 4);
                    assert_eq!(row.resources.get(ResourceKind::Data), 5);
                    assert_eq!(journal.len(), 1);
                    assert_eq!(nonce, 1);
                    assert!(frame.control.with_io(|_, _, _, ctx| ctx.is_poisoned()));
                    assert_collect_data_err(
                        &frame.prefix_state_root(MAX),
                        "frame.prefix_state_root(MAX)",
                    );
                } else {
                    assert!(result.unwrap().is_some());
                    assert_eq!(row.resources.get(ResourceKind::Electricity), 0);
                    assert_eq!(row.resources.get(ResourceKind::Data), 7);
                    assert_eq!(journal.len(), 2);
                    assert_eq!(nonce, 2);
                }
            },
        );
        assert_eq!(
            owner.state().world.current_state_root_hash().unwrap(),
            retained
        );
        assert!(owner.state().world.journal.events.is_empty());
        assert!(
            owner
                .state()
                .world
                .state
                .authenticated_collect_data_last_nonces
                .is_empty()
        );
        polls.get()
    };
    let last = run(None);
    assert!(last > 1);
    assert_eq!(run(Some(last)), last);
}

fn assert_collect_data_err<T, E: std::fmt::Debug>(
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
