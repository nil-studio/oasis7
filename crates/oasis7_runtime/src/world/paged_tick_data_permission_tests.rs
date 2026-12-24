use super::super::build_factory::tests::with_frame;
use super::super::rule_frame::TickRulePrefix;
use super::*;
use crate::world::capability_authorization_command_stage::RawCommandWorker;
use crate::{AgentCell, DomainEvent, World, WorldEventBody, agent_state::AgentState};
use oasis7_agent_api::world_action::{GeoPos, ResourceKind};
use oasis7_wasm_executor::bounded_worker::{WorkerExecutableV1, WorkerLimitsV1};
use std::{path::Path, sync::atomic::AtomicBool};

const MAX: usize = 1 << 20;

fn transfer() -> Action {
    Action::EmitResourceTransfer {
        from_agent_id: "owner".into(),
        to_agent_id: "reader".into(),
        kind: ResourceKind::Data,
        amount: 2,
    }
}

#[test]
fn a_native_grant_and_revoke_control_later_transfers_and_the_prefix_hash() {
    let mut source = World::new();
    for (name, data) in [("owner", 7), ("reader", 0)] {
        let mut actor = AgentCell::new(AgentState::new(name, GeoPos::new(0, 0, 0)), 0);
        actor.state.resources.set(ResourceKind::Data, data).unwrap();
        source.state.agents.insert(name.into(), actor);
    }
    source
        .state
        .data_access_permissions
        .insert("retained".into(), BTreeSet::from(["other".into()]));
    source.submit_action(Action::GrantDataAccess {
        owner_agent_id: "owner".into(),
        grantee_agent_id: "reader".into(),
    });
    source.submit_action(transfer());
    source.submit_action(Action::RevokeDataAccess {
        owner_agent_id: "owner".into(),
        grantee_agent_id: "reader".into(),
    });
    source.submit_action(transfer());
    source.submit_action(Action::GrantDataAccess {
        owner_agent_id: "owner".into(),
        grantee_agent_id: "owner".into(),
    });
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
                executable: WorkerExecutableV1::FixturePath(Path::new(
                    "no-data-permission-rule-module",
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
            for index in 0..5 {
                let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let settled = frame
                    .run_and_settle_front_rule(&front, prefix(), &mut worker, &[], MAX)
                    .unwrap_or_else(|_| panic!("native Data permission Rule"));
                let selected = frame.admitted_rule_action(&front, &settled).unwrap();
                let expected = hot.action_to_event(selected).unwrap();
                assert!(matches!(
                    (index, &expected),
                    (
                        0,
                        WorldEventBody::Domain(DomainEvent::DataAccessGranted { .. })
                    ) | (
                        1,
                        WorldEventBody::Domain(DomainEvent::ResourceTransferred { .. })
                    ) | (
                        2,
                        WorldEventBody::Domain(DomainEvent::DataAccessRevoked { .. })
                    ) | (
                        3 | 4,
                        WorldEventBody::Domain(DomainEvent::ActionRejected { .. })
                    )
                ));
                hot.preflight_domain_event(&expected).unwrap();
                hot.append_action_accepted_event(&front.original).unwrap();
                let expected_index = hot.journal.events.len();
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
                assert_eq!(actual.result().index, expected_index);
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
                        for actor in ["owner", "reader"] {
                            let candidate = frame.agents.read(actor, ctx)?.unwrap();
                            let mailbox = &hot.state.agents[actor].mailbox;
                            assert_eq!(candidate.mailbox().len(ctx)?, mailbox.len());
                            for (index, body) in mailbox.iter().enumerate() {
                                assert_eq!(candidate.mailbox().get(index, ctx)?, Some(body));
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
                        .unwrap_or_else(|_| panic!("native Data permission PostEvent")),
                    0
                );
                assert_eq!(
                    frame
                        .run_settled_post_action(&front, actual, prefix(), &mut worker, MAX)
                        .unwrap_or_else(|_| panic!("native Data permission PostAction")),
                    0
                );
                let root = frame.prefix_state_root(8 << 20).unwrap();
                assert_eq!(
                    &*root,
                    &hot.current_state_root_hash().unwrap(),
                    "front {index}"
                );
            }
            assert!(!hot.state.data_access_permissions.contains_key("owner"));
            assert_eq!(
                hot.state.agents["owner"]
                    .state
                    .resources
                    .get(ResourceKind::Data),
                5
            );
            assert_eq!(
                hot.state.agents["reader"]
                    .state
                    .resources
                    .get(ResourceKind::Data),
                2
            );
        },
    );
}

#[test]
fn last_cancellation_keeps_the_prior_private_grant_and_refuses_publication() {
    use crate::world::paged_actions::tests::{quota, work};
    use std::cell::Cell;

    let mut source = World::new();
    for id in ["owner", "reader"] {
        let actor = AgentCell::new(AgentState::new(id, GeoPos::new(0, 0, 0)), 0);
        source.state.agents.insert(id.into(), actor);
    }
    source.submit_action(Action::GrantDataAccess {
        owner_agent_id: "owner".into(),
        grantee_agent_id: "reader".into(),
    });
    source.submit_action(Action::RevokeDataAccess {
        owner_agent_id: "owner".into(),
        grantee_agent_id: "reader".into(),
    });
    let treasury = source.state.resources.clone();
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
                let cancelled = AtomicBool::new(false);
                let mut worker = RawCommandWorker {
                    executable: WorkerExecutableV1::FixturePath(Path::new(
                        "no-data-permission-rule-module",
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
                let grant = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let settled = frame
                    .run_and_settle_front_rule(&grant, prefix(), &mut worker, &[], MAX)
                    .unwrap_or_else(|_| panic!("paid grant Rule"));
                assert!(
                    frame
                        .dispatch_settled_action(&grant, &mut Some(settled), MAX)
                        .unwrap()
                        .is_some()
                );

                let revoke = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let settled = frame
                    .run_and_settle_front_rule(&revoke, prefix(), &mut worker, &[], MAX)
                    .unwrap_or_else(|_| panic!("paid revoke Rule"));
                armed.set(true);
                let result = frame.dispatch_settled_action(&revoke, &mut Some(settled), MAX);
                armed.set(false);
                let private_events = frame.commands.stage.as_ref().unwrap().private_event_count();
                let mut io = quota();
                let mut meter =
                    ControlPageContext::new(memory, &mut io, work(), 1000, || false).unwrap();
                assert_eq!(
                    frame
                        .data_permissions
                        .granted("owner", "reader", &mut meter)
                        .unwrap(),
                    stop.is_some()
                );
                if stop.is_some() {
                    assert_paged_tick_data_permission_err(&result, "result");
                    assert_eq!(private_events, 1);
                    assert_paged_tick_data_permission_err(
                        &frame.prefix_state_root(MAX),
                        "frame.prefix_state_root(MAX)",
                    );
                } else {
                    assert!(result.unwrap().is_some());
                    assert_eq!(private_events, 2);
                }
            },
        );
        assert!(owner.state().world.journal.events.is_empty());
        assert!(owner.state().world.state.data_access_permissions.is_empty());
        polls.get()
    };
    let last = run(None);
    assert!(last > 1);
    assert_eq!(run(Some(last)), last);
}

fn assert_paged_tick_data_permission_err<T, E: std::fmt::Debug>(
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
