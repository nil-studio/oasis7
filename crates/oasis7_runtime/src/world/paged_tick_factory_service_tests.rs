use super::super::build_factory::tests::{POOL_SIZE, with_frame};
use super::super::rule_frame::TickRulePrefix;
use super::*;
use crate::world::paged_actions::tests::no_stop;
use crate::{
    Action, FactoryProductionState, RejectReason, WorldError, WorldEventBody,
    agent_cell::AgentCell,
    world::{
        World,
        capability_authorization_command_stage::RawCommandWorker,
        paged_actions::tests::{quota, work},
    },
};
use oasis7_agent_api::world_action::GeoPos;
use oasis7_wasm_abi::{FactoryModuleSpec, MaterialStack};
use oasis7_wasm_executor::bounded_worker::{WorkerExecutableV1, WorkerLimitsV1};
use oasis7_world_state::{agent_state::AgentState, state::FactoryProductionSnapshot};
use std::{cell::Cell, path::Path, sync::atomic::AtomicBool};

const ID: &str = "service-factory";
const BUILDER: &str = "service-builder";
const MAX: usize = 1 << 20;

fn world() -> World {
    let mut world = World::new();
    world.state.agents.insert(
        BUILDER.into(),
        AgentCell::new(AgentState::new(BUILDER, GeoPos::new(0, 0, 0)), 0),
    );
    let input = MaterialLedgerId::site("input");
    world
        .state
        .material_ledgers
        .insert(input.clone(), BTreeMap::from([("hardware_part".into(), 2)]));
    world.state.material_ledgers.insert(
        MaterialLedgerId::World,
        BTreeMap::from([("hardware_part".into(), 5)]),
    );
    world.state.industry_progress.stage = IndustryStage::ScaleOut;
    world.state.factories.insert(
        ID.into(),
        FactoryState {
            factory_id: ID.into(),
            site_id: "site".into(),
            builder_agent_id: BUILDER.into(),
            spec: FactoryModuleSpec {
                factory_id: ID.into(),
                display_name: "service".into(),
                tier: 1,
                tags: Vec::new(),
                build_cost: vec![MaterialStack::new("ore", 2), MaterialStack::new("ore", 3)],
                build_time_ticks: 1,
                base_power_draw: 1,
                recipe_slots: 1,
                throughput_bps: 10_000,
                maintenance_per_tick: 1,
            },
            input_ledger: input,
            output_ledger: MaterialLedgerId::site("output"),
            durability_ppm: 980_000,
            production: FactoryProductionState {
                completed_jobs: 4,
                last_completed_recipe_id: Some("recipe".into()),
                same_recipe_repeat_count: 3,
                last_completed_canonical_snapshot: Some(FactoryProductionSnapshot {
                    recipe_id: "recipe".into(),
                    ..Default::default()
                }),
                ..Default::default()
            },
            site_authority_revision: None,
            site_location_id: None,
            location_anchor_revision: None,
            construction_power_profile_key: None,
            construction_power_profile_revision: None,
            built_at: 0,
        },
    );
    world
}

fn maintain() -> Action {
    Action::MaintainFactory {
        operator_agent_id: BUILDER.into(),
        factory_id: ID.into(),
        parts: 4,
    }
}
fn pause() -> Action {
    Action::PauseFactoryProduction {
        requester_agent_id: BUILDER.into(),
        factory_id: ID.into(),
        reason: "  shared reason  ".into(),
    }
}
fn recycle() -> Action {
    Action::RecycleFactory {
        operator_agent_id: BUILDER.into(),
        factory_id: ID.into(),
    }
}

pub(in super::super) fn service_fifo_case() -> (World, &'static str, &'static str, [Action; 4]) {
    (
        world(),
        BUILDER,
        ID,
        [maintain(), pause(), recycle(), maintain()],
    )
}

#[test]
fn latest_lifecycle_matches_hot_through_requested_fallback_pause_and_retirement() {
    let mut source = world();
    let rebuild = Action::BuildFactory {
        builder_agent_id: BUILDER.into(),
        site_id: "no site needed".into(),
        spec: source.state.factories[ID].spec.clone(),
    };
    for action in [maintain(), maintain(), pause(), pause(), recycle(), rebuild] {
        source.submit_action(action);
    }
    let mut hot = source.clone();
    with_frame(
        source,
        no_stop,
        |frame, _| {
            let now = frame.clock.time();
            hot.state.time = now;
            for index in 0..6 {
                let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let expected = hot.action_to_event(&front.original).unwrap();
                let body = if index == 5 {
                    frame
                        .contribute_build_factory(&front, None, MAX, |_, _| Ok(true))
                        .unwrap()
                        .unwrap()
                } else {
                    frame
                        .contribute_factory_service(&front, MAX, |_, _| Ok(true))
                        .unwrap()
                        .unwrap()
                };
                assert_eq!(expected, WorldEventBody::Domain(body.value().clone()));
                hot.state.apply_domain_event(body.value(), now).unwrap();
                if index == 0 {
                    assert!(matches!(
                        body.value(),
                        DomainEvent::FactoryMaintained {
                            consume_ledger: MaterialLedgerId::World,
                            consumed_parts: 1,
                            ..
                        }
                    ));
                }
                if index == 2 {
                    assert!(
                        matches!(body.value(), DomainEvent::FactoryProductionPaused { reason, .. } if reason == "  shared reason  ")
                    );
                    assert_eq!(
                        frame.factories.service.progress,
                        Some((hot.state.industry_progress.stage, now))
                    );
                    assert_eq!(hot.state.factories[ID].production.completed_jobs, 4);
                }
                if index == 5 {
                    assert!(
                        matches!(body.value(), DomainEvent::ActionRejected { reason: RejectReason::RuleDenied { notes }, .. } if notes == &["factory identity is retired: service-factory"])
                    );
                }
            }
            frame
                .contribute(|ctx| {
                    assert!(frame.factories.read(ID, ctx)?.is_none());
                    let receipt = frame
                        .factories
                        .service
                        .get(ID, ctx)?
                        .unwrap()
                        .receipt
                        .as_ref()
                        .unwrap();
                    assert_eq!(**receipt, hot.state.factory_recycle_receipts[ID]);
                    assert_eq!(
                        receipt.recovered,
                        vec![MaterialStack::new("ore", 1), MaterialStack::new("ore", 2)]
                    );
                    let output = MaterialLedgerId::site("output");
                    assert_eq!(
                        frame.materials.raw_balance(&output, "ore", ctx)?,
                        hot.ledger_material_balance(&output, "ore")
                    );
                    assert_eq!(
                        frame.materials.raw_balance(
                            &MaterialLedgerId::World,
                            "hardware_part",
                            ctx
                        )?,
                        4
                    );
                    assert_eq!(frame.agents.read(BUILDER, ctx)?.unwrap().last_active(), now);
                    Ok(())
                })
                .unwrap();
            assert_eq!(
                frame.factories.base.state.factories[ID].durability_ppm,
                980_000
            );
        },
    );
}

#[test]
fn discarded_and_cancelled_retirement_drops_the_paid_receipt_and_all_writes() {
    let mut source = world();
    source.submit_action(recycle());
    let cancelled = Cell::new(false);
    with_frame(
        source,
        || cancelled.get(),
        |frame, memory| {
            let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
            let before = memory.used();
            assert!(
                frame
                    .contribute_factory_service(&front, MAX, |_, _| Ok(false))
                    .unwrap()
                    .is_none()
            );
            assert_eq!(memory.used(), before);
            assert!(
                frame
                    .contribute_factory_service(&front, MAX, |body, _| {
                        assert!(matches!(body.value(), DomainEvent::FactoryRecycled { .. }));
                        cancelled.set(true);
                        Ok(true)
                    })
                    .is_err()
            );
            assert_eq!(memory.used(), before);
            let mut io = quota();
            let mut inspect =
                ControlPageContext::new(memory, &mut io, work(), 100_000, no_stop).unwrap();
            assert!(frame.factories.read(ID, &mut inspect).unwrap().is_some());
            assert_eq!(
                frame
                    .materials
                    .raw_balance(&MaterialLedgerId::site("output"), "ore", &mut inspect)
                    .unwrap(),
                0
            );
            assert!(frame.factories.service.progress.is_none());
        },
    );
}

#[test]
fn raw_replay_distinguishes_preflight_from_normalized_world_overflow() {
    let event = DomainEvent::FactoryRecycled {
        operator_agent_id: BUILDER.into(),
        factory_id: ID.into(),
        recycle_ledger: MaterialLedgerId::World,
        recovered: vec![MaterialStack::new("ore", 1)],
        durability_ppm: 980_000,
    };
    for raw in [false, true] {
        let mut world = world();
        world
            .state
            .material_ledgers
            .remove(&MaterialLedgerId::World);
        if raw {
            world.state.material_ledgers.insert(
                MaterialLedgerId::World,
                BTreeMap::from([("ore".into(), i64::MAX)]),
            );
        } else {
            world.state.materials.insert("ore".into(), i64::MAX);
        }
        let before = serde_json::to_vec(world.state()).unwrap();
        let error = world.state.apply_domain_event(&event, 1).unwrap_err();
        assert!(
            matches!(error, WorldError::ResourceBalanceInvalid { reason } if reason.starts_with(if raw {
                "factory recycle material preflight failed: "
            } else {
                "factory recycle material add failed: "
            }))
        );
        assert_eq!(serde_json::to_vec(world.state()).unwrap(), before);
    }
}

#[test]
fn retired_replay_only_prepares_world_normalization() {
    let mut source = world();
    source.submit_action(recycle());
    with_frame(
        source,
        no_stop,
        |frame, _| {
            let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
            let event = frame
                .contribute_factory_service(&front, MAX, |_, _| Ok(true))
                .unwrap()
                .unwrap();
            frame
                .contribute(|ctx| {
                    let policy = frame.latest_gameplay_policy(ctx)?;
                    let clone = prepare_writes(
                        event.value(),
                        frame.clock.time() + 1,
                        MAX,
                        ServiceView {
                            actors: &frame.agents,
                            factories: &frame.factories,
                            organization: &frame.organization,
                            materials: &frame.materials,
                            governed: policy.electricity_tax_bps > 0 || policy.data_tax_bps > 0,
                            ctx,
                        },
                    )?
                    .unwrap();
                    assert!(
                        clone.fields.is_none() && clone.actor.is_none() && clone.progress.is_none()
                    );
                    Ok(())
                })
                .unwrap();
        },
    );
}

#[test]
fn outer_recycle_reservation_does_not_change_historical_direct_replay() {
    use crate::world_rules::tests::industrial_fixture::{industrial_fixture, reserve};
    use oasis7_world_state::state::industry_transition::PreparedIndustryEvent;
    let mut source = World::new();
    source.state = industrial_fixture();
    source.state.time = 0;
    reserve(&mut source.state);
    let mut raw = source.state.clone();
    let factory = &raw.factories["assembly"];
    let event = DomainEvent::FactoryRecycled {
        operator_agent_id: factory.builder_agent_id.clone(),
        factory_id: "assembly".into(),
        recycle_ledger: factory.output_ledger.clone(),
        recovered: Vec::new(),
        durability_ppm: factory.durability_ppm,
    };
    assert!(
        matches!(PreparedIndustryEvent::prepare(&raw, &event, raw.time),
        Err(WorldError::ResourceBalanceInvalid { reason }) if reason == "factory_capacity_reserved_by_agent_order")
    );
    raw.apply_domain_event(&event, raw.time).unwrap();
    assert!(raw.retired_factory_ids.contains("assembly"));
    assert!(!raw.factories.contains_key("assembly"));

    source.submit_action(Action::RecycleFactory {
        operator_agent_id: "missing".into(),
        factory_id: "assembly".into(),
    });
    with_frame(
        source,
        no_stop,
        |frame, _| {
            let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
            let event = frame
                .contribute_factory_service(&front, MAX, |_, _| Ok(true))
                .unwrap()
                .unwrap();
            assert!(
                matches!(event.value(), DomainEvent::ActionRejected { reason: RejectReason::RuleDenied { notes }, .. } if notes == &["factory_capacity_reserved_by_agent_order"])
            );
        },
    );
}

#[test]
fn recycle_capacity_is_paid_before_the_acceptance_gate() {
    use oasis7_proto::memory_budget::requested_btree_bytes;
    let run = |available: Option<usize>| {
        let mut source = world();
        source.submit_action(recycle());
        with_frame(
            source,
            no_stop,
            |frame, memory| {
                let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let filler = available.map(|available| {
                    let remaining = POOL_SIZE - memory.used();
                    memory
                        .reserve(remaining - available, MemoryClass::Ordinary)
                        .unwrap()
                });
                let before = memory.used();
                let mut at_gate = 0;
                let result = frame.contribute_factory_service(&front, MAX, |event, ctx| {
                    assert!(matches!(event.value(), DomainEvent::FactoryRecycled { .. }));
                    at_gate = ctx.memory_budget().used() - before;
                    Ok(false)
                });
                assert_eq!(memory.used(), before);
                assert!(frame.factories.service.rows.is_empty());
                drop(filler);
                (result.is_ok(), at_gate)
            },
        )
    };
    let (ok, at_gate) = run(None);
    assert!(ok && at_gate > 0);
    let scratch = requested_btree_bytes::<&str, i64>(2).unwrap();
    assert_eq!(run(Some(at_gate + scratch)), (true, at_gate));
    assert_eq!(run(Some(at_gate + scratch - 1)), (false, 0));
}

#[test]
fn pending_recipe_rejects_pause_before_the_non_idle_guard() {
    use oasis7_agent_api::world_action::ResourceKind;
    let mut source = world();
    source
        .state
        .agents
        .get_mut(BUILDER)
        .unwrap()
        .state
        .resources
        .set(ResourceKind::Electricity, 1)
        .unwrap();
    let factory = &source.state.factories[ID];
    let started = DomainEvent::RecipeStarted {
        emergency_power_obligation: None,
        committed_recipe_origin: None,
        job_id: 100,
        requester_agent_id: BUILDER.into(),
        factory_id: ID.into(),
        recipe_id: "recipe".into(),
        accepted_batches: 1,
        consume: vec![MaterialStack::new("hardware_part", 1)],
        produce: vec![MaterialStack::new("ore", 1)],
        byproducts: Vec::new(),
        power_required: 1,
        power_owner_agent_id: Some(BUILDER.into()),
        duration_ticks: 2,
        consume_ledger: factory.input_ledger.clone(),
        output_ledger: factory.output_ledger.clone(),
        bottleneck_tags: Vec::new(),
        market_quotes: Vec::new(),
        logistics_route_ids: Vec::new(),
        logistics_path_ids: Vec::new(),
        ready_at: 2,
    };
    source.state.apply_domain_event(&started, 0).unwrap();
    let factory = source.state.factories.get_mut(ID).unwrap();
    factory.production.active_jobs = 0;
    factory.production.status = crate::FactoryProductionStatus::Paused;
    assert_eq!(source.state.pending_recipe_jobs[&100].factory_id, ID);
    source.submit_action(Action::PauseFactoryProduction {
        requester_agent_id: BUILDER.into(),
        factory_id: ID.into(),
        reason: "preserve pending".into(),
    });
    with_frame(
        source,
        no_stop,
        |frame, _| {
            let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
            let event = frame
                .contribute_factory_service(&front, MAX, |_, _| Ok(true))
                .unwrap()
                .unwrap();
            assert!(matches!(event.value(), DomainEvent::ActionRejected {
            reason: RejectReason::FactoryBusy { factory_id, active_jobs: 1, .. }, ..
        } if factory_id == ID));
            assert!(frame.factories.service.rows.is_empty());
        },
    );
}

#[test]
fn wrong_operator_and_foreign_original_never_write_service_rows() {
    use oasis7_proto::memory_budget::MemoryBudget;
    let mut source = world();
    source.state.agents.insert(
        "other".into(),
        AgentCell::new(AgentState::new("other", GeoPos::new(0, 0, 0)), 0),
    );
    source.submit_action(Action::MaintainFactory {
        operator_agent_id: "other".into(),
        factory_id: ID.into(),
        parts: 1,
    });
    with_frame(
        source,
        no_stop,
        |frame, memory| {
            let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
            let result = frame
                .contribute_factory_service(&front, MAX, |_, _| Ok(true))
                .unwrap()
                .unwrap();
            assert!(
                matches!(result.value(), DomainEvent::ActionRejected { reason: RejectReason::RuleDenied { notes }, .. }
            if notes == &["maintain factory denied: operator other is not builder service-builder"])
            );
            drop(result);
            let foreign = MemoryBudget::new(4096, 0).unwrap();
            let original = foreign
                .reserve(4096, MemoryClass::Ordinary)
                .unwrap()
                .retain((*front.original).clone());
            let foreign_front = FrontData { original };
            let before = memory.used();
            assert!(matches!(
                frame.contribute_factory_service(&foreign_front, MAX, |_, _| unreachable!()),
                Err(PagedActionError::Invalid(
                    "tick Factory service original pool"
                ))
            ));
            assert_eq!(memory.used(), before);
            assert!(frame.factories.service.rows.is_empty());
            drop(foreign_front);
            assert_eq!(foreign.used(), 0);
        },
    );
}

#[test]
fn maintenance_and_native_depreciation_share_one_current_durability() {
    let mut source = world();
    source.submit_action(maintain());
    source.submit_action(maintain());
    let mut hot = source.clone();
    with_frame(
        source,
        no_stop,
        |frame, _| {
            let now = frame.clock.time();
            hot.state.time = now;
            for _ in 0..2 {
                let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let expected = hot.action_to_event(&front.original).unwrap();
                let maintained = frame
                    .contribute_factory_service(&front, MAX, |_, _| Ok(true))
                    .unwrap()
                    .unwrap();
                assert!(matches!(
                    maintained.value(),
                    DomainEvent::FactoryMaintained { .. }
                ));
                assert_eq!(expected, WorldEventBody::Domain(maintained.value().clone()));
                hot.state
                    .apply_domain_event(maintained.value(), now)
                    .unwrap();
                assert_eq!(hot.state.factories[ID].durability_ppm, 1_000_000);

                let mut expected = hot
                    .prepare_factory_depreciation_event_bodies_for_test()
                    .into_iter();
                let batch = frame.prepare_factory_depreciation_batch(MAX).unwrap();
                assert_eq!(batch.len(), 1);
                batch
                    .consume_all(|body| {
                        assert_eq!(
                            expected.next(),
                            Some(WorldEventBody::Domain(body.value().clone()))
                        );
                        assert!(frame.contribute_factory_depreciation_fields(body.value(), MAX)?);
                        hot.state.apply_domain_event(body.value(), now).unwrap();
                        Ok(())
                    })
                    .unwrap();
                assert!(expected.next().is_none());
                let latest = hot.state.factories[ID].durability_ppm;
                assert!(latest < 1_000_000);
                frame
                    .contribute(|ctx| {
                        assert_eq!(
                            frame.factories.read(ID, ctx)?.unwrap().durability_ppm(),
                            latest
                        );
                        Ok(())
                    })
                    .unwrap();
            }
            assert_eq!(
                frame.factories.base.state.factories[ID].durability_ppm,
                980_000
            );
        },
    );
}

#[test]
fn selected_factory_results_keep_original_accepted_and_native_lifecycle_journal() {
    let mut source = world();
    let actions: Vec<Action> = serde_json::from_str(include_str!(
        "../../../oasis7_agent_api/src/world_action/test_data/action_serde_legacy_v1/action-all-variants-v1.json"
    ))
    .unwrap();
    let original = actions
        .into_iter()
        .find(|action| matches!(action, Action::ClaimAgent { .. }))
        .unwrap();
    for action in [original, pause(), recycle(), maintain()] {
        source.submit_action(action);
    }
    let treasury = source.state.resources.clone();
    let mut hot = source.clone();
    with_frame(
        source,
        no_stop,
        |frame, _| {
            hot.state.time = frame.clock.time();
            let no_reducer = |_: &str, _: &mut ControlPageContext<'_, _>| Ok(None);
            let cancelled = AtomicBool::new(false);
            let mut worker = RawCommandWorker {
                executable: WorkerExecutableV1::FixturePath(Path::new("no-Factory-rule-module")),
                limits: WorkerLimitsV1 {
                    address_space_bytes: MAX as u64,
                    max_request_bytes: MAX as u64,
                    max_output_bytes: MAX as u64,
                    wall_time_ms: 1000,
                },
                cancelled: &cancelled,
                maximum_owned: MAX,
            };
            for index in 0..4 {
                let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let settled = if index == 0 {
                    frame
                        .settle_rule_override_for_test(&front, maintain(), &treasury, MAX)
                        .unwrap()
                } else {
                    frame
                        .run_and_settle_front_rule(
                            &front,
                            TickRulePrefix {
                                treasury: &treasury,
                                read_reducer_state: &no_reducer,
                            },
                            &mut worker,
                            &[],
                            MAX,
                        )
                        .unwrap_or_else(|_| panic!("native Factory Rule admission"))
                };
                let final_action = frame.admitted_rule_action(&front, &settled).unwrap();
                if index == 0 {
                    hot.record_action_override(
                        crate::ActionOverrideRecord {
                            action_id: front.original.id,
                            original_action: front.original.action.clone(),
                            override_action: maintain(),
                        },
                        Some(CausedBy::Action(front.original.id)),
                    )
                    .unwrap();
                }
                let expected = hot.action_to_event(final_action).unwrap();
                hot.preflight_domain_event(&expected).unwrap();
                hot.append_action_accepted_event(&front.original).unwrap();
                let expected = hot
                    .append_event(expected, Some(CausedBy::Action(front.original.id)))
                    .unwrap();
                let mut pending = Some(settled);
                let settled = frame
                    .dispatch_settled_action(&front, &mut pending, MAX)
                    .unwrap()
                    .expect("selected Factory service publishes through the native frame");
                assert!(pending.is_none());
                assert_eq!(settled.has_replacement(), index == 0);
                let published = settled.result();
                let stage = frame.commands.stage.as_ref().unwrap();
                let events = stage.indexed_lifecycle_fields_for_test().2;
                assert_eq!(events[published.index].id, expected);
                assert_eq!(published.id, expected);
                assert_eq!(events, hot.journal.events.as_slice());
            }
            frame
                .contribute(|ctx| {
                    assert!(frame.factories.read(ID, ctx)?.is_none());
                    assert_eq!(
                        frame
                            .factories
                            .service
                            .get(ID, ctx)?
                            .unwrap()
                            .receipt
                            .as_deref(),
                        hot.state.factory_recycle_receipts.get(ID)
                    );
                    let actor = frame.agents.read(BUILDER, ctx)?.unwrap();
                    let expected = &hot.state.agents[BUILDER];
                    assert_eq!(actor.last_active(), expected.last_active);
                    assert_eq!(actor.mailbox().len(ctx)?, expected.mailbox.len());
                    for (index, body) in expected.mailbox.iter().enumerate() {
                        assert_eq!(actor.mailbox().get(index, ctx)?, Some(body));
                    }
                    Ok(())
                })
                .unwrap();
        },
    );
}

#[test]
fn same_pool_same_action_id_cannot_rebind_a_settled_factory_selection() {
    use oasis7_formal_protocol::incremental_execution::ExecutionError;

    let mut source = world();
    source.submit_action(pause());
    let treasury = source.state.resources.clone();
    with_frame(
        source,
        no_stop,
        |frame, memory| {
            let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
            let twin = FrontData {
                original: memory
                    .reserve(1024, MemoryClass::Ordinary)
                    .unwrap()
                    .retain((*front.original).clone()),
            };
            let settled = frame
                .settle_rule_override_for_test(&front, maintain(), &treasury, MAX)
                .unwrap();
            let before = frame.commands.stage.as_ref().unwrap().private_event_count();
            assert!(matches!(
                frame.publish_factory_service(&twin, settled, MAX),
                Err(PagedActionError::Invalid("settled Rule action source"))
            ));
            assert_eq!(
                frame.commands.stage.as_ref().unwrap().private_event_count(),
                before
            );
            frame.control.with_io(|tx, _, _, ctx| {
                assert!(ctx.is_poisoned());
                assert!(matches!(
                    tx.contribute(|_| Ok::<(), PagedActionError>(())),
                    Err(PagedActionError::Execution(ExecutionError::Aborted))
                ));
            });
        },
    );
}
