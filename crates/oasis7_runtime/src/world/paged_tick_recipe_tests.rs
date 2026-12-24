use super::super::build_factory::tests::{POOL_SIZE, with_frame};
use super::super::rule_frame::TickRulePrefix;
use super::*;
use crate::world::capability_authorization_command_stage::RawCommandWorker;
use crate::{Action, FactoryProductionStatus, MaterialStack, RejectReason, World, WorldEventBody};
use oasis7_agent_api::world_action::{GeoPos, ResourceKind};
use oasis7_agent_api::{FactoryModuleSpec, RecipeExecutionPlan};
use oasis7_proto::memory_budget::MemoryClass;
use oasis7_wasm_executor::bounded_worker::{WorkerExecutableV1, WorkerLimitsV1};
use oasis7_world_state::{
    agent_cell::AgentCell,
    agent_state::AgentState,
    state::{
        FactoryProductionSnapshot, FactoryProductionState, FactoryState, TickStateOverlay,
        WorldStateProjection,
    },
};
use std::{cell::Cell, collections::BTreeMap, path::Path, sync::atomic::AtomicBool};

const BUILDER: &str = "recipe-builder";
const FACTORY: &str = "recipe-factory";
const MAX: usize = 1 << 20;

fn fixture() -> World {
    let mut world = World::new();
    let mut cell = AgentCell::new(AgentState::new(BUILDER, GeoPos::new(0, 0, 0)), 0);
    cell.state
        .resources
        .set(ResourceKind::Electricity, 5)
        .unwrap();
    world.state.agents.insert(BUILDER.into(), cell);
    let site = MaterialLedgerId::site("input");
    world.state.factories.insert(
        FACTORY.into(),
        FactoryState {
            factory_id: FACTORY.into(),
            site_id: "input".into(),
            builder_agent_id: BUILDER.into(),
            spec: FactoryModuleSpec {
                factory_id: FACTORY.into(),
                display_name: "Recipe factory".into(),
                tier: 1,
                tags: Vec::new(),
                build_cost: Vec::new(),
                build_time_ticks: 1,
                base_power_draw: 1,
                recipe_slots: 2,
                throughput_bps: 10_000,
                maintenance_per_tick: 0,
            },
            input_ledger: site.clone(),
            output_ledger: MaterialLedgerId::site("output"),
            durability_ppm: 1_000_000,
            production: FactoryProductionState {
                status: FactoryProductionStatus::Paused,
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
    world.state.material_ledgers.insert(
        MaterialLedgerId::site("source"),
        BTreeMap::from([("ore".into(), 4)]),
    );
    world.state.completed_logistics_paths.insert(
        "path".into(),
        LogisticsPathAuthorityV1 {
            path_id: "path".into(),
            route_ids: vec!["leg".into()],
            from_ledger: MaterialLedgerId::site("source"),
            to_ledger: site,
            kind: "Ore".into(),
            settled_amount: 3,
            remaining_recipe_amount: 3,
        },
    );
    world
}

fn schedule(path: bool, power: i64) -> Action {
    Action::ScheduleRecipe {
        requester_agent_id: BUILDER.into(),
        factory_id: FACTORY.into(),
        recipe_id: "refine".into(),
        plan: RecipeExecutionPlan::accepted(
            1,
            vec![MaterialStack::new("ore", 2)],
            vec![MaterialStack::new("refined", 1)],
            Vec::new(),
            power,
            1,
        ),
        logistics_route_ids: Vec::new(),
        logistics_path_ids: path.then(|| "path".to_owned()).into_iter().collect(),
    }
}

#[test]
fn native_recipe_reads_latest_transfer_path_power_and_factory_status() {
    let mut source = fixture();
    let production = &mut source.state.factories.get_mut(FACTORY).unwrap().production;
    production.last_completed_at = Some(7);
    production.last_blocked_at = Some(8);
    production.last_resumed_at = Some(9);
    production.current_blocker_kind = Some("power".into());
    production.current_blocker_detail = Some("retained evidence".into());
    production.current_blocker_action_id = Some(50);
    production.completed_jobs = 5;
    production.last_completed_recipe_id = Some("earlier-recipe".into());
    production.same_recipe_repeat_count = 3;
    production.last_completed_canonical_snapshot = Some(FactoryProductionSnapshot {
        recipe_id: "earlier-recipe".into(),
        ..Default::default()
    });
    source.submit_action(Action::TransferMaterial {
        requester_agent_id: BUILDER.into(),
        from_ledger: MaterialLedgerId::site("source"),
        to_ledger: MaterialLedgerId::site("input"),
        kind: "ore".into(),
        amount: 4,
        distance_km: 0,
        priority: None,
        route_id: None,
        route_ids: Vec::new(),
        auto_reroute: false,
    });
    source.submit_action(schedule(true, 3));
    source.submit_action(schedule(true, 1));
    source.submit_action(schedule(false, 4));
    source.submit_action(Action::PauseFactoryProduction {
        requester_agent_id: BUILDER.into(),
        factory_id: FACTORY.into(),
        reason: "test".into(),
    });
    let mut hot = source.clone();
    with_frame(
        source,
        || false,
        |frame, _| {
            hot.state.time = frame.clock.time();
            let transfer = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
            let bodies = frame
                .contribute_material_transfer(&transfer, MAX, |_, _| Ok(true))
                .unwrap()
                .unwrap();
            hot.state
                .apply_domain_event(bodies.event.value(), hot.state.time)
                .unwrap();

            let mut job = None;
            for phase in 0..4 {
                let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let expected = hot.action_to_event(&front.original).unwrap();
                let event = if phase < 3 {
                    frame
                        .contribute_schedule_recipe(&front, MAX, |_, _| Ok(true))
                        .unwrap()
                        .unwrap()
                } else {
                    frame
                        .contribute_factory_service(&front, MAX, |_, _| Ok(true))
                        .unwrap()
                        .unwrap()
                };
                assert_eq!(expected, WorldEventBody::Domain(event.value().clone()));
                match (phase, event.value()) {
                    (0, DomainEvent::RecipeStarted { job_id, .. }) => job = Some(*job_id),
                    (
                        1,
                        DomainEvent::ActionRejected {
                            reason: RejectReason::RuleDenied { notes },
                            ..
                        },
                    ) => {
                        assert!(notes[0].contains("available=1"));
                    }
                    (
                        2,
                        DomainEvent::ActionRejected {
                            reason: RejectReason::InsufficientResource { available: 2, .. },
                            ..
                        },
                    ) => {}
                    (
                        3,
                        DomainEvent::ActionRejected {
                            reason: RejectReason::FactoryBusy { active_jobs: 1, .. },
                            ..
                        },
                    ) => {}
                    _ => panic!("unexpected phase {phase} {:?}", event.value()),
                }
                hot.state
                    .apply_domain_event(event.value(), hot.state.time)
                    .unwrap();
            }
            frame
                .contribute(|ctx| {
                    let job_id = job.unwrap();
                    let recipe = &frame.factories.recipes;
                    assert_eq!(
                        recipe.pending(job_id, ctx)?.unwrap(),
                        &hot.state.pending_recipe_jobs[&job_id]
                    );
                    assert_eq!(
                        recipe.activity(BUILDER, ctx)?,
                        hot.state.agents[BUILDER].activity.as_ref()
                    );
                    assert_eq!(
                        recipe.remaining("path", 3, ctx)?,
                        hot.state.completed_logistics_paths["path"].remaining_recipe_amount
                    );
                    assert_eq!(frame.agents.build_actor_electricity(BUILDER, ctx)?, 2);
                    let factory = frame.factories.read(FACTORY, ctx)?.unwrap();
                    assert_eq!(
                        factory.production_status(),
                        FactoryProductionStatus::Running
                    );
                    assert_eq!(factory.recipe_production().unwrap().job_id, job_id);
                    assert_eq!(
                        factory.recipe_production().unwrap().started_at,
                        hot.state.time
                    );
                    assert_eq!(
                        frame.materials.raw_balance(
                            &MaterialLedgerId::site("input"),
                            "ore",
                            ctx
                        )?,
                        2
                    );
                    assert_eq!(
                        recipe.quote("ore", ctx)?,
                        hot.state.industry_progress.latest_market_quotes.get("ore")
                    );
                    let pending = recipe.project_pending(&frame.base.state, ctx)?.unwrap();
                    let factories = frame.factories.projection(ctx)?;
                    let projected = WorldStateProjection::borrowed(&frame.base.state)
                        .with_tick_overlay(TickStateOverlay {
                            time: frame.clock.time(),
                            agents: &[],
                            materials: None,
                            factories: Some(&factories.rows),
                        })
                        .with_tick_pending_recipe_jobs(pending.fields());
                    let projected = serde_json::to_string(&projected).unwrap();
                    let hot_wire = serde_json::to_string(&hot.state).unwrap();
                    let factory_wire = serde_json::to_string(&hot.state.factories).unwrap();
                    let pending_wire =
                        serde_json::to_string(&hot.state.pending_recipe_jobs).unwrap();
                    for entry in [
                        format!("\"factories\":{factory_wire}"),
                        format!("\"pending_recipe_jobs\":{pending_wire}"),
                    ] {
                        assert!(hot_wire.contains(&entry));
                        assert!(
                            projected.contains(&entry),
                            "missing canonical section {entry}"
                        );
                    }
                    let mut retained = frame.base.state.clone();
                    let mut expected = hot.state.pending_recipe_jobs.clone();
                    for id in [0, 10] {
                        let mut job = hot.state.pending_recipe_jobs[&job_id].clone();
                        job.job_id = id;
                        retained.pending_recipe_jobs.insert(id, job.clone());
                        expected.insert(id, job);
                    }
                    assert!(0 < job_id && job_id < 10);
                    let projected = WorldStateProjection::borrowed(&retained)
                        .with_tick_pending_recipe_jobs(pending.fields());
                    let pending_wire = serde_json::to_string(&expected).unwrap();
                    assert!(
                        serde_json::to_string(&projected)
                            .unwrap()
                            .contains(&format!("\"pending_recipe_jobs\":{pending_wire}"))
                    );
                    Ok(())
                })
                .unwrap();
        },
    );
}

#[test]
fn rejected_recipe_gate_and_final_cancellation_leave_all_rows_untouched() {
    let mut source = fixture();
    source.state.material_ledgers.insert(
        MaterialLedgerId::site("input"),
        BTreeMap::from([("ore".into(), 4)]),
    );
    source.submit_action(schedule(true, 3));
    let stop = Cell::new(false);
    with_frame(
        source,
        || stop.get(),
        |frame, memory| {
            let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
            let before = memory.used();
            assert!(
                frame
                    .contribute_schedule_recipe(&front, MAX, |_, _| Ok(false))
                    .unwrap()
                    .is_none()
            );
            assert_eq!(memory.used(), before);
            assert_paged_tick_recipe_err(
                &frame.contribute_schedule_recipe(&front, MAX, |_, _| {
                    stop.set(true);
                    Ok(true)
                }),
                "frame .contribute_schedule_recipe(&front, MAX, |_, _| { stop.set(true...",
            );
            assert_eq!(memory.used(), before);
            assert_eq!(frame.factories.recipes.pending_len(), 0);
        },
    );
}

#[test]
fn schedule_recipe_needs_the_full_paid_attempt_budget() {
    let attempt = |available: Option<usize>| {
        let mut source = fixture();
        source.state.material_ledgers.insert(
            MaterialLedgerId::site("input"),
            BTreeMap::from([("ore".into(), 4)]),
        );
        source.submit_action(schedule(true, 3));
        with_frame(
            source,
            || false,
            |frame, memory| {
                let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let capacity = POOL_SIZE - memory.used();
                let _filler = available.map(|bytes| {
                    memory
                        .reserve(capacity - bytes, MemoryClass::Ordinary)
                        .unwrap()
                });
                let before = memory.used();
                let mut retained = 0;
                let outcome = frame.contribute_schedule_recipe(&front, MAX, |event, ctx| {
                    assert!(matches!(event.value(), DomainEvent::RecipeStarted { .. }));
                    retained = ctx.memory_budget().used() - before;
                    Ok(false)
                });
                assert_eq!(memory.used(), before);
                assert_eq!(frame.factories.recipes.pending_len(), 0);
                match outcome {
                    Ok(None) => (Some(retained), capacity),
                    Err(_) => (None, capacity),
                    Ok(Some(_)) => panic!("recipe was installed after refusal"),
                }
            },
        )
    };
    let (retained, mut high) = attempt(None);
    let retained = retained.unwrap();
    assert!(retained > 1);
    let mut low = retained;
    while low < high {
        let middle = low + (high - low) / 2;
        if attempt(Some(middle)).0.is_some() {
            high = middle;
        } else {
            low = middle + 1;
        }
    }
    assert_eq!(attempt(Some(high)).0, Some(retained));
    assert_eq!(attempt(Some(high - 1)).0, None);
}

#[test]
fn recipe_admission_reads_the_stage_after_same_tick_factory_retirement() {
    use crate::IndustryStage;
    use oasis7_agent_api::RecipeProfileV1;
    use oasis7_world_state::state::FactoryProductionSnapshot;

    const RETIRED: &str = "retiring-stable-factory";
    let mut source = fixture();
    source.state.industry_progress.stage = IndustryStage::ScaleOut;
    source.state.material_ledgers.insert(
        MaterialLedgerId::site("input"),
        BTreeMap::from([("ore".into(), 4)]),
    );
    let mut stable = source.state.factories[FACTORY].clone();
    stable.factory_id = RETIRED.into();
    stable.spec.factory_id = RETIRED.into();
    stable.production.completed_jobs = 4;
    stable.production.same_recipe_repeat_count = 3;
    stable.production.last_completed_recipe_id = Some("refine".into());
    stable.production.last_completed_canonical_snapshot = Some(FactoryProductionSnapshot {
        recipe_id: "refine".into(),
        ..Default::default()
    });
    source.state.factories.insert(RETIRED.into(), stable);
    source.state.recipe_profiles.insert(
        "refine".into(),
        RecipeProfileV1 {
            recipe_id: "refine".into(),
            substitution_rules: vec![],
            bottleneck_tags: vec![],
            stage_gate: "scale_out".into(),
            preferred_factory_tags: vec![],
        },
    );
    source.submit_action(Action::RecycleFactory {
        operator_agent_id: BUILDER.into(),
        factory_id: RETIRED.into(),
    });
    source.submit_action(schedule(false, 1));
    let mut hot = source.clone();
    with_frame(
        source,
        || false,
        |frame, _| {
            hot.state.time = frame.clock.time();
            let retire = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
            let retirement = frame
                .contribute_factory_service(&retire, MAX, |_, _| Ok(true))
                .unwrap()
                .unwrap();
            assert!(matches!(
                retirement.value(),
                DomainEvent::FactoryRecycled { .. }
            ));
            let next = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
            assert!(matches!(
                hot.action_to_event(&next.original).unwrap(),
                WorldEventBody::Domain(DomainEvent::RecipeStarted { .. })
            ));
            hot.state
                .apply_domain_event(retirement.value(), hot.state.time)
                .unwrap();
            assert_eq!(hot.state.industry_progress.stage, IndustryStage::Bootstrap);
            let expected = hot.action_to_event(&next.original).unwrap();
            let actual = frame
                .contribute_schedule_recipe(&next, MAX, |_, _| Ok(true))
                .unwrap()
                .unwrap();
            assert_eq!(expected, WorldEventBody::Domain(actual.value().clone()));
            assert!(matches!(
                actual.value(),
                DomainEvent::ActionRejected {
                    reason: RejectReason::RuleDenied { notes },
                    ..
                } if notes[0].contains("recipe stage gate denied")
            ));
        },
    );
}

#[test]
fn selected_recipe_publishes_native_result_and_next_path_reads_latest() {
    assert_recipe_prefix(3, 1, false);
}

#[test]
fn repeated_recipe_replaces_activity_path_and_quote_in_the_same_tick() {
    assert_recipe_prefix(4, 2, false);
}

#[test]
fn policy_override_normalizes_materials_and_prices_the_next_recipe() {
    assert_recipe_prefix(3, 1, true);
}

fn assert_recipe_prefix(quantity: i64, accepted: usize, policy_first: bool) {
    let mut source = fixture();
    let replacement = if policy_first {
        super::super::gameplay_policy::tests::authorize(&mut source, BUILDER);
        source.state.materials.insert("legacy-copper".into(), 4);
        Action::UpdateGameplayPolicy {
            operator_agent_id: BUILDER.into(),
            electricity_tax_bps: 432,
            data_tax_bps: 321,
            power_trade_fee_bps: 0,
            max_open_contracts_per_agent: 2,
            blocked_agents: Vec::new(),
            forbidden_location_ids: Vec::new(),
        }
    } else {
        schedule(true, 2)
    };
    let path = source
        .state
        .completed_logistics_paths
        .get_mut("path")
        .unwrap();
    path.settled_amount = quantity;
    path.remaining_recipe_amount = quantity;
    source.state.material_ledgers.insert(
        MaterialLedgerId::site("input"),
        BTreeMap::from([("ore".into(), 4)]),
    );
    source.submit_action(Action::MoveAgent {
        agent_id: BUILDER.into(),
        to: GeoPos::new(2, 0, 0),
    });
    source.submit_action(schedule(true, 2));
    let treasury = source.state.resources.clone();
    let mut hot = source.clone();

    with_frame(
        source,
        || false,
        |frame, _| {
            hot.state.time = frame.clock.time();
            let no_reducer = |_: &str, _: &mut ControlPageContext<'_, _>| Ok(None);
            let cancelled = AtomicBool::new(false);
            let mut worker = RawCommandWorker {
                executable: WorkerExecutableV1::FixturePath(Path::new("no-recipe-rule-module")),
                limits: WorkerLimitsV1 {
                    address_space_bytes: MAX as u64,
                    max_request_bytes: MAX as u64,
                    max_output_bytes: MAX as u64,
                    wall_time_ms: 1000,
                },
                cancelled: &cancelled,
                maximum_owned: MAX,
            };
            for index in 0..2 {
                let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let settled = if index == 0 {
                    frame
                        .settle_rule_override_for_test(&front, replacement.clone(), &treasury, MAX)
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
                        .unwrap_or_else(|_| panic!("native recipe Rule admission"))
                };
                let envelope = frame.admitted_rule_action(&front, &settled).unwrap();
                if index == 0 {
                    hot.record_action_override(
                        crate::ActionOverrideRecord {
                            action_id: front.original.id,
                            original_action: front.original.action.clone(),
                            override_action: replacement.clone(),
                        },
                        Some(crate::CausedBy::Action(front.original.id)),
                    )
                    .unwrap();
                }
                let expected = hot.action_to_event(envelope).unwrap();
                hot.preflight_domain_event(&expected).unwrap();
                hot.append_action_accepted_event(&front.original).unwrap();
                let before = hot.factory_production_followup_context(&front.original);
                let id = hot
                    .append_event(
                        expected.clone(),
                        Some(crate::CausedBy::Action(front.original.id)),
                    )
                    .unwrap();
                hot.append_factory_production_followup_event(
                    &front.original,
                    &expected,
                    before.as_ref(),
                )
                .unwrap();
                let mut pending = Some(settled);
                let mut actual = frame
                    .dispatch_settled_action(&front, &mut pending, MAX)
                    .unwrap()
                    .unwrap();
                assert!(pending.is_none());
                assert!(actual.route_before_post_action());
                assert_eq!(actual.has_replacement(), index == 0);
                assert_eq!(
                    frame
                        .run_settled_pre_post_events(
                            &front,
                            &mut actual,
                            TickRulePrefix {
                                treasury: &treasury,
                                read_reducer_state: &no_reducer,
                            },
                            &mut worker,
                            MAX,
                        )
                        .unwrap_or_else(|_| panic!("native recipe event routing")),
                    0
                );
                let events = frame
                    .commands
                    .stage
                    .as_ref()
                    .unwrap()
                    .indexed_lifecycle_fields_for_test()
                    .2;
                assert_eq!(events[actual.result().index].id, id);
                assert_eq!(actual.result().id, id);
                assert_eq!(events, hot.journal.events.as_slice());
                assert_eq!(
                    frame
                        .run_settled_post_action(
                            &front,
                            actual,
                            TickRulePrefix {
                                treasury: &treasury,
                                read_reducer_state: &no_reducer
                            },
                            &mut worker,
                            MAX,
                        )
                        .unwrap_or_else(|_| panic!("native Recipe PostAction provenance")),
                    0
                );
                assert_eq!(
                    frame.factories.recipes.pending_len(),
                    hot.state.pending_recipe_jobs.len()
                );
                let stage = frame.commands.stage.as_ref().unwrap();
                let stock = StagedIndustryStock {
                    stage,
                    rows: stage
                        .indexed_state_root_fields(frame.control)
                        .unwrap()
                        .agent_resources,
                };
                frame
                    .contribute(|ctx| {
                        assert_eq!(
                            frame
                                .agents
                                .industry_electricity(Some(stock), BUILDER, ctx)?,
                            hot.state.agents[BUILDER]
                                .state
                                .resources
                                .get(ResourceKind::Electricity)
                        );
                        Ok(())
                    })
                    .unwrap();
                let root = frame.prefix_state_root(8 << 20).unwrap();
                assert_eq!(
                    &*root,
                    &hot.current_state_root_hash().unwrap(),
                    "recipe front {index}"
                );
            }
            if policy_first {
                assert_eq!(
                    hot.state.industry_progress.latest_market_quotes["ore"].governance_tax_bps,
                    753
                );
            }
            assert_eq!(hot.state.pending_recipe_jobs.len(), accepted);
            assert_eq!(
                hot.state.completed_logistics_paths["path"].remaining_recipe_amount,
                quantity - 2 * accepted as i64
            );
        },
    );
}

#[test]
fn recipe_projection_refunds_path_storage_when_quote_reservation_fails() {
    let base_source = fixture();
    let bytes = size_of::<(&str, &i64)>() + size_of::<(&str, &crate::MaterialMarketQuote)>();
    for available in [bytes, bytes - 1] {
        let mut source = base_source.clone();
        source.state.material_ledgers.insert(
            MaterialLedgerId::site("input"),
            BTreeMap::from([("ore".into(), 4)]),
        );
        source.submit_action(schedule(true, 2));
        with_frame(
            source,
            || false,
            |frame, memory| {
                let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let event = frame
                    .contribute_schedule_recipe(&front, MAX, |_, _| Ok(true))
                    .unwrap()
                    .unwrap();
                assert!(matches!(event.value(), DomainEvent::RecipeStarted { .. }));
                let _filler = memory
                    .reserve(POOL_SIZE - memory.used() - available, MemoryClass::Ordinary)
                    .unwrap();
                let before = memory.used();
                let projected = frame.contribute(|ctx| {
                    frame
                        .factories
                        .recipes
                        .project_fields(&frame.base.state, ctx)
                });
                if available == bytes {
                    let rows = projected.unwrap().unwrap();
                    assert_eq!(rows.fields().remaining, &[("path", &1)]);
                    assert_eq!(rows.fields().quotes[0].0, "ore");
                    assert_eq!(memory.used() - before, bytes);
                } else {
                    assert_paged_tick_recipe_err(&projected, "projected");
                }
                assert_eq!(memory.used(), before);
            },
        );
    }
}

#[test]
fn native_production_followup_matches_hot_before_installing_the_recipe() {
    use crate::world::paged_actions::tests::no_stop;
    let base_source = fixture();
    for (stock, power, active, status) in [
        (4, 3, 0, FactoryProductionStatus::Paused),
        (4, 3, 0, FactoryProductionStatus::Blocked),
        (4, 3, 0, FactoryProductionStatus::Idle),
        (4, 6, 0, FactoryProductionStatus::Idle),
        (0, 1, 0, FactoryProductionStatus::Idle),
        (0, 1, 1, FactoryProductionStatus::Running),
    ] {
        let mut source = base_source.clone();
        let prior = &mut source.state.factories.get_mut(FACTORY).unwrap().production;
        prior.status = status;
        prior.active_jobs = active;
        prior.last_blocked_at = Some(0);
        prior.current_blocker_kind = Some("power_shortage".into());
        prior.current_blocker_detail = Some("old blocker".into());
        if stock > 0 {
            source.state.material_ledgers.insert(
                MaterialLedgerId::site("input"),
                BTreeMap::from([("ore".into(), stock)]),
            );
        }
        let id = source.submit_action(schedule(true, power));
        let mut prefix = source.clone();
        let mut hot = source.clone();
        hot.step().unwrap();
        let mut events = hot
            .journal
            .events
            .iter()
            .filter(|e| e.caused_by == Some(CausedBy::Action(id)));
        let result = &events.next().unwrap().body;
        let expected = events.next().map(|e| &e.body);
        assert!(events.next().is_none());
        match (stock, power, active, status) {
            (_, _, 1, _) | (4, 3, _, FactoryProductionStatus::Idle) => assert!(expected.is_none()),
            (4, 3, _, _) => assert!(matches!(
                expected,
                Some(WorldEventBody::Domain(
                    DomainEvent::FactoryProductionResumed { .. }
                ))
            )),
            _ => assert!(matches!(
                expected,
                Some(WorldEventBody::Domain(
                    DomainEvent::FactoryProductionBlocked { .. }
                ))
            )),
        }
        with_frame(source.clone(), no_stop, |frame, memory| {
            let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
            let (event, _writes) = frame
                .prepare_recipe_start(&front.original, None, MAX, |_, _| Ok(true))
                .unwrap()
                .unwrap();
            assert_eq!(result, &WorldEventBody::Domain(event.value().clone()));
            let baseline = memory.used();
            let actual = frame
                .prepare_production_followup(&front, &event, MAX)
                .unwrap();
            assert_eq!(
                actual
                    .as_ref()
                    .map(|x| WorldEventBody::Domain(x.value().clone()))
                    .as_ref(),
                expected
            );
            drop(actual);
            assert_eq!(memory.used(), baseline);
            if expected.is_some() {
                assert_paged_tick_recipe_err(
                    &frame.prepare_production_followup(&front, &event, 1),
                    "frame .prepare_production_followup(&front, &event, 1)",
                );
                assert_eq!(memory.used(), baseline);
            }
        });
        with_frame(source, no_stop, |frame, _| {
            let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
            let (event, writes) = frame
                .prepare_recipe_start(&front.original, None, MAX, |_, _| Ok(true))
                .unwrap()
                .unwrap();
            let actual = frame
                .prepare_production_followup(&front, &event, MAX)
                .unwrap();
            if let Some(followup) = actual.as_ref() {
                let now = frame.clock.time();
                if let Some(writes) = writes {
                    prefix.state.apply_domain_event(event.value(), now).unwrap();
                    writes.apply(
                        &mut frame.factories,
                        &mut frame.agents,
                        &mut frame.materials,
                    );
                }
                prefix
                    .state
                    .apply_domain_event(followup.value(), now)
                    .unwrap();
                let fields = frame
                    .contribute(|ctx| {
                        frame
                            .factories
                            .prepare_production_fields(followup.value(), now, MAX, ctx)
                    })
                    .unwrap();
                fields.apply(&mut frame.factories.service);
                frame
                    .contribute(|ctx| {
                        let factory = frame.factories.read(FACTORY, ctx)?.unwrap();
                        let expected = &prefix.state.factories[FACTORY];
                        assert_eq!(factory.production_status(), expected.production.status);
                        assert_eq!(
                            factory.blocker_history(),
                            (
                                expected.production.last_blocked_at,
                                expected.production.current_blocker_kind.as_deref(),
                                expected.production.current_blocker_detail.as_deref(),
                            )
                        );
                        let projection = frame.factories.projection(ctx)?;
                        let row = projection
                            .rows
                            .iter()
                            .find(|row| row.id == FACTORY)
                            .unwrap();
                        assert_eq!(
                            serde_json::to_vec(row).unwrap(),
                            serde_json::to_vec(expected).unwrap()
                        );
                        Ok(())
                    })
                    .unwrap();
            }
        });
    }
}

#[test]
fn paid_resume_distinguishes_rejected_blocked_pause_from_accepted_idle_pause() {
    use crate::world::paged_actions::tests::no_stop;
    let base_source = fixture();
    for (block, pause) in [(true, false), (true, true), (false, true)] {
        let mut source = base_source.clone();
        source.state.material_ledgers.insert(
            MaterialLedgerId::site("input"),
            BTreeMap::from([("ore".into(), 4)]),
        );
        let production = &mut source.state.factories.get_mut(FACTORY).unwrap().production;
        production.status = FactoryProductionStatus::Idle;
        production.last_blocked_at = Some(0);
        if block {
            source.submit_action(schedule(true, 6));
        }
        if pause {
            source.submit_action(Action::PauseFactoryProduction {
                requester_agent_id: BUILDER.into(),
                factory_id: FACTORY.into(),
                reason: "manual".into(),
            });
        }
        source.submit_action(schedule(true, 3));
        let mut hot = source.clone();
        hot.step().unwrap();
        let expected = hot
            .journal
            .events
            .iter()
            .find_map(|event| match &event.body {
                WorldEventBody::Domain(body @ DomainEvent::FactoryProductionResumed { .. }) => {
                    Some(body)
                }
                _ => None,
            })
            .unwrap();
        with_frame(source, no_stop, |frame, _| {
            let now = frame.clock.time();
            if block {
                let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let (rejected, writes) = frame
                    .prepare_recipe_start(&front.original, None, MAX, |_, _| Ok(true))
                    .unwrap()
                    .unwrap();
                assert!(writes.is_none());
                let blocked = frame
                    .prepare_production_followup(&front, &rejected, MAX)
                    .unwrap()
                    .unwrap();
                let update = frame
                    .contribute(|ctx| {
                        frame
                            .factories
                            .prepare_production_fields(blocked.value(), now, MAX, ctx)
                    })
                    .unwrap();
                update.apply(&mut frame.factories.service);
            }
            if pause {
                let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let paused = frame
                    .contribute_factory_service(&front, MAX, |_, _| Ok(true))
                    .unwrap()
                    .unwrap();
                assert!(matches!(
                    (block, paused.value()),
                    (true, DomainEvent::ActionRejected { .. })
                        | (false, DomainEvent::FactoryProductionPaused { .. })
                ));
            }
            let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
            let (started, _) = frame
                .prepare_recipe_start(&front.original, None, MAX, |_, _| Ok(true))
                .unwrap()
                .unwrap();
            let resumed = frame
                .prepare_production_followup(&front, &started, MAX)
                .unwrap()
                .unwrap();
            assert_eq!(resumed.value(), expected);
            let DomainEvent::FactoryProductionResumed {
                previous_blocked_at,
                previous_blocker_kind,
                previous_blocker_detail,
                ..
            } = resumed.value()
            else {
                panic!()
            };
            assert_eq!(*previous_blocked_at, Some(if block { now } else { 0 }));
            assert_eq!(previous_blocker_kind.is_some(), block);
            assert_eq!(previous_blocker_detail.is_some(), block);
        });
    }
}

pub(in super::super) fn recipe_fifo_source() -> (World, &'static str, &'static str, [Action; 3]) {
    let mut world = fixture();
    world.state.material_ledgers.insert(
        MaterialLedgerId::site("input"),
        BTreeMap::from([("ore".into(), 4)]),
    );
    world
        .state
        .factories
        .get_mut(FACTORY)
        .unwrap()
        .production
        .status = FactoryProductionStatus::Idle;
    (
        world,
        FACTORY,
        BUILDER,
        [schedule(true, 6), schedule(true, 3), schedule(true, 6)],
    )
}

#[path = "paged_tick_recipe_due_tests.rs"]
mod due;
#[path = "paged_tick_recipe_durability_tests.rs"]
mod durability;

fn assert_paged_tick_recipe_err<T, E: std::fmt::Debug>(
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
