//! The real paid charge producers and both native debits share one current Actor.
use super::*;
use crate::world::capability_authorization_command_stage::module_charge::{
    OrdinaryRuntimeCharge, RuntimeChargeSources,
};
use crate::{CausedBy, FactoryProductionStatus};
use oasis7_agent_api::RecipeExecutionPlan;
use oasis7_wasm_abi::{ModuleKind, ModuleManifest, ModuleOutput};
use oasis7_world_state::state::{FactoryProductionState, FactoryState};

#[test]
fn paid_module_build_recipe_module_use_one_actor_stock_and_hot_prefix() {
    actual_industry_sequence(true);
}

#[test]
fn paid_build_first_creates_the_stage_stock_the_following_module_reads() {
    actual_industry_sequence(false);
}

const RECIPE: &str = "already-active-recipe-factory";

fn actual_industry_sequence(module_first: bool) {
    const INITIAL: i64 = 60;
    let mut source = world(&["build-normal", "build-too-costly"]);
    source
        .state
        .factory_construction_power_profiles
        .get_mut("build-too-costly")
        .unwrap()
        .electricity_amount = INITIAL;
    source
        .state
        .material_ledgers
        .get_mut(&actor_ledger())
        .unwrap()
        .insert("ore".into(), 50);
    let actor = source.state.agents.get_mut(BUILDER).unwrap();
    actor
        .state
        .resources
        .set(ResourceKind::Electricity, INITIAL)
        .unwrap();
    actor.state.resources.set(ResourceKind::Data, 19).unwrap();
    let input = MaterialLedgerId::site("recipe-input");
    source
        .state
        .material_ledgers
        .insert(input.clone(), BTreeMap::from([("ore".into(), 50)]));
    source.state.factories.insert(
        RECIPE.into(),
        FactoryState {
            factory_id: RECIPE.into(),
            site_id: "recipe-input".into(),
            builder_agent_id: BUILDER.into(),
            spec: FactoryModuleSpec {
                factory_id: RECIPE.into(),
                display_name: "Already active recipe".into(),
                tier: 1,
                tags: Vec::new(),
                build_cost: Vec::new(),
                build_time_ticks: 1,
                base_power_draw: 1,
                recipe_slots: 2,
                throughput_bps: 10_000,
                maintenance_per_tick: 0,
            },
            input_ledger: input,
            output_ledger: MaterialLedgerId::site("recipe-output"),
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
    let schedule = |cost| Action::ScheduleRecipe {
        requester_agent_id: BUILDER.into(),
        factory_id: RECIPE.into(),
        recipe_id: "refine".into(),
        plan: RecipeExecutionPlan::accepted(
            1,
            vec![MaterialStack::new("ore", 2)],
            vec![MaterialStack::new("refined", 1)],
            Vec::new(),
            cost,
            1,
        ),
        logistics_route_ids: Vec::new(),
        logistics_path_ids: Vec::new(),
    };
    let deferred_build = source.pending_actions.pop_back().unwrap();
    source.submit_action(Action::CollectData {
        collector_agent_id: BUILDER.into(),
        electricity_cost: 2,
        data_amount: 4,
    });
    source.submit_action(schedule(5));
    source.submit_action(deferred_build.action);
    source.submit_action(schedule(INITIAL));

    let manifest = ModuleManifest {
        module_id: "industry-stock-module".into(),
        name: "same Actor fees".into(),
        version: "1".into(),
        kind: ModuleKind::Reducer,
        role: Default::default(),
        wasm_hash: "industry-stock-artifact".into(),
        interface_version: "wasm-1".into(),
        exports: vec![],
        subscriptions: vec![],
        required_caps: vec![],
        abi_contract: Default::default(),
        artifact_identity: None,
        limits: Default::default(),
    };
    source
        .state
        .module_artifact_owners
        .insert(manifest.wasm_hash.clone(), BUILDER.into());
    let treasury = source.state.resources.clone();
    let output = ModuleOutput {
        new_state: None,
        effects: vec![],
        emits: vec![],
        tick_lifecycle: None,
        output_bytes: 0,
    };
    let mut hot = source.clone();
    let mut cancelled = || false;
    let cancelled: &mut dyn FnMut() -> bool = &mut cancelled;
    with_frame(
        source,
        // Both orderings run through the final fee without cancellation.
        cancelled,
        |frame, _| {
            hot.state.time = frame.clock.time();
            frame.ensure_tick_journal_stage().unwrap();
            let charge = |frame: &mut TickFrame<'_, '_, '_, '_, Pages, Pages, _>,
                          hot: &mut World,
                          trace: &str| {
                hot.try_charge_module_runtime("industry-instance", trace, &manifest, 1, &output)
                    .unwrap();
                assert!(matches!(
                    hot.journal.events.last().unwrap().body,
                    WorldEventBody::ModuleRuntimeCharged(_)
                ));
                let control = frame.control;
                let agents = &frame.agents;
                frame
                    .commands
                    .stage
                    .as_mut()
                    .unwrap()
                    .try_charge_indexed_ordinary_module(
                        control,
                        OrdinaryRuntimeCharge {
                            module_id: "industry-instance",
                            trace_id: trace,
                            manifest: &manifest,
                            input_bytes: 1,
                            output: &output,
                        },
                        RuntimeChargeSources {
                            modules: frame.modules.view(),
                            treasury: &treasury,
                        },
                        |id| {
                            control.with_io(|tx, _, _, ctx| {
                                tx.contribute(|_| agents.resources(id, ctx))
                            })
                        },
                        MAXIMUM,
                    )
                    .unwrap_or_else(|_| panic!("real module charge at {trace}"));
            };
            let check = |frame: &mut TickFrame<'_, '_, '_, '_, Pages, Pages, _>,
                         hot: &World,
                         expected_data: i64| {
                let stage = frame.commands.stage.as_ref().unwrap();
                let row = &stage
                    .indexed_state_root_fields(frame.control)
                    .unwrap()
                    .agent_resources[BUILDER];
                let expected = &hot.state.agents[BUILDER].state.resources;
                assert_eq!(&row.resources, expected);
                assert_eq!(row.resources.get(ResourceKind::Data), expected_data);
                assert_eq!(
                    stage.indexed_lifecycle_fields_for_test().2,
                    hot.journal.events.as_slice()
                );
                assert_eq!(
                    &*frame.prefix_state_root(MAXIMUM).unwrap(),
                    &hot.current_state_root_hash().unwrap()
                );
                expected.get(ResourceKind::Electricity)
            };
            let mut expected_data = 19;
            let mut expected_electricity = INITIAL;
            if module_first {
                charge(frame, &mut hot, "before-build");
                expected_data = 18;
                expected_electricity = check(frame, &hot, expected_data);
                assert!(expected_electricity < INITIAL);
            } else {
                let stage = frame.commands.stage.as_ref().unwrap();
                assert!(
                    !stage
                        .indexed_lifecycle_fields_for_test()
                        .0
                        .contains_key(BUILDER)
                );
            }

            let no_reducer = |_: &str, _: &mut ControlPageContext<'_, _>| Ok(None);
            let prefix = || TickRulePrefix {
                treasury: &treasury,
                read_reducer_state: &no_reducer,
            };
            let cancelled = AtomicBool::new(false);
            let mut worker = RawCommandWorker {
                executable: WorkerExecutableV1::FixturePath(Path::new("no-industry-rule-worker")),
                limits: WorkerLimitsV1 {
                    address_space_bytes: MAXIMUM as u64,
                    max_request_bytes: MAXIMUM as u64,
                    max_output_bytes: MAXIMUM as u64,
                    wall_time_ms: 1000,
                },
                cancelled: &cancelled,
                maximum_owned: MAXIMUM,
            };
            for ordinal in 0..5 {
                let front = frame
                    .next_governance_front(MAXIMUM, MAXIMUM)
                    .unwrap()
                    .unwrap();
                let mut pending = Some(
                    frame
                        .run_and_settle_front_rule(&front, prefix(), &mut worker, &[], MAXIMUM)
                        .unwrap_or_else(|_| panic!("ordinary paid Rule before action {ordinal}")),
                );
                if !module_first && ordinal == 0 {
                    let stage = frame.commands.stage.as_ref().unwrap();
                    assert!(
                        !stage
                            .indexed_lifecycle_fields_for_test()
                            .0
                            .contains_key(BUILDER)
                    );
                }
                let body = hot.action_to_event(&front.original).unwrap();
                match (ordinal, &body) {
                    (0, WorldEventBody::Domain(DomainEvent::FactoryBuildStarted { .. }))
                    | (1, WorldEventBody::Domain(DomainEvent::DataCollected { .. }))
                    | (2, WorldEventBody::Domain(DomainEvent::RecipeStarted { .. })) => {}
                    (
                        3 | 4,
                        WorldEventBody::Domain(DomainEvent::ActionRejected {
                            reason:
                                RejectReason::InsufficientResource {
                                    available,
                                    requested: INITIAL,
                                    kind: ResourceKind::Electricity,
                                    ..
                                },
                            ..
                        }),
                    ) => assert_eq!(*available, expected_electricity),
                    _ => panic!("unexpected original native result {ordinal}: {body:?}"),
                }
                hot.preflight_domain_event(&body).unwrap();
                hot.append_action_accepted_event(&front.original).unwrap();
                let before = hot.factory_production_followup_context(&front.original);
                let expected_index = hot.journal.events.len();
                let expected_id = hot
                    .append_event(body.clone(), Some(CausedBy::Action(front.original.id)))
                    .unwrap();
                hot.append_factory_production_followup_event(
                    &front.original,
                    &body,
                    before.as_ref(),
                )
                .unwrap();
                let mut result = frame
                    .dispatch_settled_action(&front, &mut pending, MAXIMUM)
                    .unwrap()
                    .unwrap();
                assert!(pending.is_none());
                assert_eq!(
                    (result.result().id, result.result().index),
                    (expected_id, expected_index)
                );
                assert_eq!(
                    frame
                        .run_settled_pre_post_events(
                            &front,
                            &mut result,
                            prefix(),
                            &mut worker,
                            MAXIMUM
                        )
                        .unwrap_or_else(|_| panic!("paid industry pre-post event routing")),
                    0
                );
                assert_eq!(
                    frame
                        .run_settled_post_action(&front, result, prefix(), &mut worker, MAXIMUM)
                        .unwrap_or_else(|_| panic!("paid industry post-action phase")),
                    0
                );
                expected_electricity -= match ordinal {
                    0 => 3,
                    1 => 2,
                    2 => 5,
                    _ => 0,
                };
                if ordinal == 1 {
                    expected_data += 4;
                }
                assert_eq!(check(frame, &hot, expected_data), expected_electricity);
                if !module_first && ordinal == 0 {
                    // The exact Build row exists before any fee writer touches it.
                    assert_eq!(expected_electricity, INITIAL - 3);
                    charge(frame, &mut hot, "after-build");
                    expected_data = 18;
                    let after_fee = check(frame, &hot, expected_data);
                    assert!(after_fee < expected_electricity);
                    expected_electricity = after_fee;
                }
            }
            assert_eq!(expected_data, 22);
            let before_last_fee = check(frame, &hot, expected_data);
            charge(frame, &mut hot, "after-recipe");
            assert!(check(frame, &hot, expected_data - 1) < before_last_fee);
            assert_eq!(hot.state.pending_factory_builds.len(), 1);
            assert_eq!(hot.state.pending_recipe_jobs.len(), 1);
        },
    );
}

#[test]
fn paid_industry_cancel_after_debit_preparation_keeps_the_previous_prefix() {
    let mut source = world(&["earlier", "cancelled"]);
    let balance = &mut source
        .state
        .agents
        .get_mut(BUILDER)
        .unwrap()
        .state
        .resources;
    balance.set(ResourceKind::Electricity, 18).unwrap();
    balance.set(ResourceKind::Data, 11).unwrap();
    source
        .state
        .material_ledgers
        .get_mut(&actor_ledger())
        .unwrap()
        .insert("ore".into(), 30);
    let treasury = source.state.resources.clone();
    let retained_state_root = source.current_state_root_hash().unwrap();
    let retained_journal = source.journal.events.clone();
    let original = source.pending_actions.back().unwrap().clone();
    let run = |stop: Option<usize>| {
        let polls = Cell::new(0usize);
        let armed = Cell::new(false);
        let mut cancelled = || {
            if !armed.get() {
                return false;
            }
            polls.set(polls.get() + 1);
            stop == Some(polls.get())
        };
        let cancelled: &mut dyn FnMut() -> bool = &mut cancelled;
        let (owner, (observed_polls, roots)) = with_frame_owner(
            // Replay each cancellation point from the identical retained prefix.
            source.clone(),
            cancelled,
            |frame, memory| {
                let raw_cancelled = AtomicBool::new(false);
                let mut worker = RawCommandWorker {
                    executable: WorkerExecutableV1::FixturePath(Path::new(
                        "no-industry-cancel-rule-worker",
                    )),
                    limits: WorkerLimitsV1 {
                        address_space_bytes: MAXIMUM as u64,
                        max_request_bytes: MAXIMUM as u64,
                        max_output_bytes: MAXIMUM as u64,
                        wall_time_ms: 1000,
                    },
                    cancelled: &raw_cancelled,
                    maximum_owned: MAXIMUM,
                };
                let no_reducer = |_: &str, _: &mut ControlPageContext<'_, _>| Ok(None);
                let prefix = || TickRulePrefix {
                    treasury: &treasury,
                    read_reducer_state: &no_reducer,
                };
                let earlier = frame
                    .next_governance_front(MAXIMUM, MAXIMUM)
                    .unwrap()
                    .unwrap();
                let settled = frame
                    .run_and_settle_front_rule(&earlier, prefix(), &mut worker, &[], MAXIMUM)
                    .unwrap_or_else(|_| panic!("earlier paid Rule"));
                frame
                    .dispatch_settled_action(&earlier, &mut Some(settled), MAXIMUM)
                    .unwrap()
                    .unwrap();

                let front = frame
                    .next_governance_front(MAXIMUM, MAXIMUM)
                    .unwrap()
                    .unwrap();
                assert_eq!(*front.original, original);
                let settled = frame
                    .run_and_settle_front_rule(&front, prefix(), &mut worker, &[], MAXIMUM)
                    .unwrap_or_else(|_| panic!("paid Rule before the late fault"));
                assert!(!World::should_emit_action_accepted(&front.original.action));

                let retained_roots = (***frame.stage_s1_parent_roots).clone();
                let root_before = frame.prefix_state_root(MAXIMUM).unwrap();
                let stage = frame.commands.stage.as_ref().unwrap();
                let (stock_before, treasury_before, journal_before) =
                    stage.indexed_lifecycle_fields_for_test();
                let last_active_before = stock_before[BUILDER].last_active;
                let stock_before = stock_before[BUILDER].resources.clone();
                let treasury_before = treasury_before.clone();
                let journal_before = journal_before.to_vec();
                let job_before = (*frame.pending_builds.jobs[&earlier.original.id]).clone();
                let mut quota_before = quota();
                let mut meter =
                    ControlPageContext::new(memory, &mut quota_before, work(), 100_000, || false)
                        .unwrap();
                let ore = frame
                    .materials
                    .raw_balance(&actor_ledger(), "ore", &mut meter)
                    .unwrap();
                assert_eq!(stock_before.get(ResourceKind::Electricity), 15);
                assert_eq!(ore, 25);

                // Calibrate on the same successful dispatch. The final real
                // poll is in typed journal admission/mailbox preparation, after
                // the debit loan, and before any stock/pending/material install.
                polls.set(0);
                armed.set(true);
                let result = frame.dispatch_settled_action(&front, &mut Some(settled), MAXIMUM);
                armed.set(false);
                if stop.is_some() {
                    assert_paged_tick_industry_stock_err(&result, "result");
                    let stage = frame.commands.stage.as_ref().unwrap();
                    let (stock, treasury, journal) = stage.indexed_lifecycle_fields_for_test();
                    assert_eq!(stock[BUILDER].resources, stock_before);
                    assert_eq!(stock[BUILDER].last_active, last_active_before);
                    assert_eq!(treasury, &treasury_before);
                    assert_eq!(journal, journal_before.as_slice());
                    assert_eq!(frame.pending_builds.jobs.len(), 1);
                    assert_eq!(
                        &*frame.pending_builds.jobs[&earlier.original.id],
                        &job_before
                    );
                    assert!(!frame.pending_builds.jobs.contains_key(&front.original.id));
                    assert_eq!(
                        frame
                            .materials
                            .raw_balance(&actor_ledger(), "ore", &mut meter)
                            .unwrap(),
                        ore
                    );
                    assert!(frame.control.with_io(|_, _, _, ctx| ctx.is_poisoned()));
                    assert_paged_tick_industry_stock_err(
                        &frame.prefix_state_root(MAXIMUM),
                        "aborted prefix must not yield a new root",
                    );
                } else {
                    assert!(result.unwrap().is_some());
                    assert_eq!(frame.pending_builds.jobs.len(), 2);
                    assert_ne!(&*frame.prefix_state_root(MAXIMUM).unwrap(), &*root_before);
                }
                (polls.get(), retained_roots)
            },
        );
        assert_eq!(owner.roots(), &roots);
        assert_eq!(
            owner.state().world.current_state_root_hash().unwrap(),
            retained_state_root
        );
        assert_eq!(owner.state().world.journal.events, retained_journal);
        observed_polls
    };
    let last = run(None);
    assert!(last > 1);
    assert_eq!(run(Some(last)), last);
}

#[test]
fn completion_then_recipe_hashes_both_stage_transition_and_market_quote() {
    let (mut source, job) = retained_due_build();
    // Force the completion to refresh a stale retained stage.
    source.state.industry_progress.stage = crate::IndustryStage::ScaleOut;
    source.state.material_ledgers.insert(
        MaterialLedgerId::site(SITE),
        BTreeMap::from([("ore".into(), 4)]),
    );
    source.submit_action(Action::ScheduleRecipe {
        requester_agent_id: BUILDER.into(),
        factory_id: "install-completion".into(),
        recipe_id: "refine".into(),
        plan: RecipeExecutionPlan::accepted(
            1,
            vec![MaterialStack::new("ore", 2)],
            vec![MaterialStack::new("refined", 1)],
            Vec::new(),
            2,
            1,
        ),
        logistics_route_ids: Vec::new(),
        logistics_path_ids: Vec::new(),
    });
    let mut hot = source.clone();
    with_frame(
        source,
        || false,
        |frame, _| {
            hot.state.time = frame.clock.time();
            let built = hot
                .process_due_industrial_completions()
                .unwrap()
                .pop()
                .unwrap();
            assert_eq!(
                frame.contribute_factory_built(job, MAXIMUM).unwrap(),
                Some(built.id)
            );
            assert_eq!(
                hot.state.industry_progress.stage,
                crate::IndustryStage::Bootstrap
            );
            assert_eq!(hot.state.industry_progress.stage_updated_at, hot.state.time);
            assert_eq!(
                &*frame.prefix_state_root(MAXIMUM).unwrap(),
                &hot.current_state_root_hash().unwrap()
            );

            let front = frame
                .next_governance_front(MAXIMUM, MAXIMUM)
                .unwrap()
                .unwrap();
            let expected = hot.action_to_event(&front.original).unwrap();
            let started = frame
                .contribute_schedule_recipe(&front, MAXIMUM, |_, _| Ok(true))
                .unwrap()
                .unwrap();
            assert!(matches!(started.value(), DomainEvent::RecipeStarted { .. }));
            assert_eq!(WorldEventBody::Domain(started.value().clone()), expected);
            hot.state
                .apply_domain_event(started.value(), hot.state.time)
                .unwrap();
            assert!(
                hot.state
                    .industry_progress
                    .latest_market_quotes
                    .contains_key("ore")
            );
            assert_eq!(
                &*frame.prefix_state_root(MAXIMUM).unwrap(),
                &hot.current_state_root_hash().unwrap()
            );
        },
    );
}

fn assert_paged_tick_industry_stock_err<T, E: std::fmt::Debug>(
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
