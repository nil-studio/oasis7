use super::*;

#[test]
fn factory_completion_uses_native_stable_history_after_prior_paid_pause() {
    use oasis7_world_state::state::{FactoryProductionSnapshot, StarterIndustrialMilestoneV1};

    let (mut source, job_id) = retained_due_build();
    let mut previous = source.clone();
    previous.state.time += 1;
    let mut stable = {
        previous.process_due_industrial_completions().unwrap();
        previous
            .state
            .factories
            .remove("install-completion")
            .unwrap()
    };
    let paused_id = "prior-stable-line";
    stable.factory_id = paused_id.into();
    stable.spec.factory_id = paused_id.into();
    stable.production.completed_jobs = 4;
    stable.production.last_completed_recipe_id = Some("recipe".into());
    stable.production.same_recipe_repeat_count = 3;
    stable.production.last_completed_canonical_snapshot = Some(FactoryProductionSnapshot {
        recipe_id: "recipe".into(),
        ..Default::default()
    });
    source.state.factories.insert(paused_id.into(), stable);
    source.state.industry_progress.stage = crate::IndustryStage::ScaleOut;
    source.state.industry_progress.stage_updated_at = 1;
    source.state.industry_progress.completed_recipe_jobs = 7;
    source.state.industry_progress.completed_material_transits = 4;
    source.state.industry_progress.starter_industrial_milestone =
        Some(StarterIndustrialMilestoneV1 {
            settlement_summary: None,
            committed_recipe_origin: None,
            profile_id: "retained-profile".into(),
            profile_revision: 1,
            factory_id: paused_id.into(),
            recipe_id: "recipe".into(),
            output_ledger: MaterialLedgerId::World,
            settlement_job_id: 0,
            settled_at: 1,
        });
    source.state.industry_progress.latest_market_quotes.insert(
        "ore".into(),
        crate::MaterialMarketQuote {
            kind: "ore".into(),
            requested_amount: 4,
            local_available_amount: 1,
            world_available_amount: 12,
            local_deficit_amount: 3,
            transit_loss_bps: 0,
            governance_tax_bps: 40,
            effective_cost_index_ppm: 1_000_000,
        },
    );
    source.submit_action(Action::PauseFactoryProduction {
        requester_agent_id: BUILDER.into(),
        factory_id: paused_id.into(),
        reason: "pause prior line".into(),
    });

    let mut hot = source.clone();
    let treasury = source.state.resources.clone();
    with_frame(
        source,
        || false,
        |frame, _| {
            let now = frame.clock.time();
            hot.state.time = now;
            let front = frame
                .next_governance_front(MAXIMUM, MAXIMUM)
                .unwrap()
                .unwrap();
            let no_reducer = |_: &str, _: &mut ControlPageContext<'_, _>| Ok(None);
            let cancelled = AtomicBool::new(false);
            let mut worker = RawCommandWorker {
                executable: WorkerExecutableV1::FixturePath(Path::new("no-factory-pause-module")),
                limits: WorkerLimitsV1 {
                    address_space_bytes: MAXIMUM as u64,
                    max_request_bytes: MAXIMUM as u64,
                    max_output_bytes: MAXIMUM as u64,
                    wall_time_ms: 1000,
                },
                cancelled: &cancelled,
                maximum_owned: MAXIMUM,
            };
            let settled = frame
                .run_and_settle_front_rule(
                    &front,
                    TickRulePrefix {
                        treasury: &treasury,
                        read_reducer_state: &no_reducer,
                    },
                    &mut worker,
                    &[],
                    MAXIMUM,
                )
                .unwrap_or_else(|_| panic!("native Factory pause rule selection"));
            let expected = hot
                .action_to_event(frame.admitted_rule_action(&front, &settled).unwrap())
                .unwrap();
            assert!(matches!(
                expected,
                WorldEventBody::Domain(DomainEvent::FactoryProductionPaused { .. })
            ));
            hot.append_action_accepted_event(&front.original).unwrap();
            let pause = hot
                .append_event(expected, Some(crate::CausedBy::Action(front.original.id)))
                .unwrap();
            let result = frame
                .dispatch_settled_action(&front, &mut Some(settled), MAXIMUM)
                .unwrap()
                .expect("selected native Factory pause");
            assert_eq!(result.result().id, pause);
            assert_eq!(
                frame.factories.industry_stage(),
                crate::IndustryStage::Bootstrap
            );
            let completion = record_hot_completion(&mut hot, job_id);
            assert_eq!(
                frame.contribute_factory_built(job_id, MAXIMUM).unwrap(),
                Some(completion)
            );
            assert_eq!(
                hot.state.industry_progress.stage,
                crate::IndustryStage::Bootstrap
            );
            assert_eq!(hot.state.industry_progress.stage_updated_at, now);
            assert_eq!(
                &*frame.prefix_state_root(MAXIMUM).unwrap(),
                &hot.current_state_root_hash().unwrap()
            );
        },
    );
}

fn record_hot_start(hot: &mut World, index: usize, job: ActionId) {
    let mut front = hot.pending_actions.remove(index).unwrap();
    front.id = job;
    let body = hot.action_to_event(&front).unwrap();
    hot.append_event(body, Some(crate::CausedBy::Action(job)))
        .unwrap();
}

fn record_hot_completion(hot: &mut World, job: ActionId) -> u64 {
    let pending = &hot.state.pending_factory_builds[&job];
    let body = DomainEvent::FactoryBuilt {
        job_id: pending.job_id,
        builder_agent_id: pending.builder_agent_id.clone(),
        site_id: pending.site_id.clone(),
        spec: pending.spec.clone(),
    };
    hot.append_event(WorldEventBody::Domain(body), None)
        .unwrap()
}

#[test]
fn paid_factory_completion_root_keeps_numeric_tombstones_and_ordered_factory_receipts() {
    let mut source = world(&["lima", "bravo", "alpha", "mike", "delta", "echo", "oscar"]);
    source
        .state
        .agents
        .get_mut(BUILDER)
        .unwrap()
        .state
        .resources
        .set(ResourceKind::Electricity, 100)
        .unwrap();
    source
        .state
        .material_ledgers
        .get_mut(&actor_ledger())
        .unwrap()
        .insert("ore".into(), 50);
    record_hot_start(&mut source, 4, 1);
    source.state.time = source.state.pending_factory_builds[&1].ready_at;
    record_hot_completion(&mut source, 1);
    assert!(
        source
            .state
            .factory_construction_receipts
            .contains_key("delta")
    );

    for (index, job) in [(3, 13), (2, 10), (1, 6), (0, 2)] {
        record_hot_start(&mut source, index, job);
    }
    let next_due = [2, 6, 10]
        .map(|job| source.state.pending_factory_builds[&job].ready_at)
        .into_iter()
        .max()
        .unwrap();
    // Native starts require strict advancement to readiness. Keep the
    // earlier completions due and the same-tick starts pending in this root.
    source.state.time = next_due - 1;
    source.pending_actions[0].id = 21;
    source.pending_actions[1].id = 30;
    source.next_action_id = 31;
    source.state.materials.insert("ore".into(), 99);
    source.state.material_ledgers.insert(
        MaterialLedgerId::World,
        BTreeMap::from([("ore".into(), 12)]),
    );
    let treasury = source.state.resources.clone();
    for order in [[2, 6, 10], [10, 6, 2]] {
        let mut hot = source.clone();
        with_frame(
            source.clone(),
            || false,
            |frame, _| {
                hot.state.time = frame.clock.time();
                let no_reducer = |_: &str, _: &mut ControlPageContext<'_, _>| Ok(None);
                let cancelled = AtomicBool::new(false);
                let mut worker = RawCommandWorker {
                    executable: WorkerExecutableV1::FixturePath(Path::new("no-build-rule-module")),
                    limits: WorkerLimitsV1 {
                        address_space_bytes: MAXIMUM as u64,
                        max_request_bytes: MAXIMUM as u64,
                        max_output_bytes: MAXIMUM as u64,
                        wall_time_ms: 1000,
                    },
                    cancelled: &cancelled,
                    maximum_owned: MAXIMUM,
                };
                for job in [21, 30] {
                    let front = frame
                        .next_governance_front(MAXIMUM, MAXIMUM)
                        .unwrap()
                        .unwrap();
                    assert_eq!(front.original.id, job);
                    let settled = frame
                        .run_and_settle_front_rule(
                            &front,
                            TickRulePrefix {
                                treasury: &treasury,
                                read_reducer_state: &no_reducer,
                            },
                            &mut worker,
                            &[],
                            MAXIMUM,
                        )
                        .unwrap_or_else(|_| panic!("native Factory rule selection"));
                    let expected = hot
                        .action_to_event(frame.admitted_rule_action(&front, &settled).unwrap())
                        .unwrap();
                    let expected_id = hot
                        .append_event(expected, Some(crate::CausedBy::Action(job)))
                        .unwrap();
                    let result = frame
                        .dispatch_settled_action(&front, &mut Some(settled), MAXIMUM)
                        .unwrap()
                        .expect("selected native Factory start");
                    assert_eq!(result.result().id, expected_id);
                }
                assert_eq!(
                    &*frame.prefix_state_root(MAXIMUM).unwrap(),
                    &hot.current_state_root_hash().unwrap(),
                );
                for job in order {
                    let expected = record_hot_completion(&mut hot, job);
                    assert_eq!(
                        frame.contribute_factory_built(job, MAXIMUM).unwrap(),
                        Some(expected)
                    );
                    assert_eq!(
                        &*frame.prefix_state_root(MAXIMUM).unwrap(),
                        &hot.current_state_root_hash().unwrap(),
                        "native detached root after completing job {job} in order {order:?}",
                    );
                }
                assert_eq!(
                    hot.state
                        .pending_factory_builds
                        .keys()
                        .copied()
                        .collect::<Vec<_>>(),
                    [13, 21, 30]
                );
                assert_eq!(
                    hot.state
                        .settled_factory_build_ids
                        .iter()
                        .copied()
                        .collect::<Vec<_>>(),
                    [1, 2, 6, 10]
                );
                assert_eq!(
                    hot.state
                        .factories
                        .keys()
                        .map(String::as_str)
                        .collect::<Vec<_>>(),
                    ["alpha", "bravo", "delta", "lima"]
                );
                assert_eq!(
                    hot.state
                        .factory_construction_receipts
                        .keys()
                        .map(String::as_str)
                        .collect::<Vec<_>>(),
                    ["alpha", "bravo", "delta", "lima"]
                );
            },
        );
    }
}

#[test]
fn paid_factory_completion_root_refuses_at_last_cancel_without_publishing() {
    let (source, job) = retained_due_build();
    let enabled = Cell::new(false);
    let polls = Cell::new(0usize);
    let stop = Cell::new(usize::MAX);
    for refuse in [false, true] {
        with_frame(
            source.clone(),
            || {
                if !enabled.get() {
                    return false;
                }
                polls.set(polls.get() + 1);
                polls.get() == stop.get()
            },
            |frame, _| {
                assert!(
                    frame
                        .contribute_factory_built(job, MAXIMUM)
                        .unwrap()
                        .is_some()
                );
                polls.set(0);
                enabled.set(true);
                let result = frame.prefix_state_root(MAXIMUM);
                enabled.set(false);
                if refuse {
                    assert_factory_build_root_err(&result, "result");
                    assert_eq!(polls.get(), stop.get());
                    assert_factory_build_root_err(
                        &frame.contribute(|_| Ok(())),
                        "frame.contribute(|_| Ok(()))",
                    );
                    assert!(frame.base.state.pending_factory_builds.contains_key(&job));
                    assert!(frame.base.state.factories.is_empty());
                    assert!(frame.base.state.factory_construction_receipts.is_empty());
                } else {
                    assert!(result.is_ok());
                    stop.set(polls.get());
                    assert!(stop.get() > 1);
                }
            },
        );
    }
}

fn due_factory_world() -> World {
    let mut source = world(&[
        "GRID-store",
        "Outpost",
        "industry-z",
        "LIFE-support",
        "industry-a",
        "late",
    ]);
    source.state.time = 5;
    source.state.resources.insert(ResourceKind::Electricity, 8);
    source
        .state
        .agents
        .get_mut(BUILDER)
        .unwrap()
        .state
        .resources
        .set(ResourceKind::Electricity, 100)
        .unwrap();
    source
        .state
        .material_ledgers
        .get_mut(&actor_ledger())
        .unwrap()
        .extend([("ore".into(), 100), ("hardware_part".into(), 10)]);
    for (id, duration) in [(9, 2), (5, 4), (11, 3), (2, 3), (3, 3), (7, 15)] {
        let Action::BuildFactory { spec, .. } = &mut source.pending_actions[0].action else {
            panic!("fixture action");
        };
        spec.build_time_ticks = duration;
        record_hot_start(&mut source, 0, id);
    }
    source.state.time = 10;
    source.next_action_id = 12;
    source
}

#[test]
fn paid_factory_due_census_uses_current_treasury_and_native_full_order() {
    use crate::domains::monetary::StagedRuleFeeSettlement;
    use crate::world::capability_authorization_command_stage::rule_phase::PaidRuleOutcome;
    use oasis7_domain_types::rule_settlement::RuleActionDisposition;

    let base_source = due_factory_world();
    for fee in [0, -3] {
        let mut source = base_source.clone();
        source.submit_action(Action::TransferMaterial {
            requester_agent_id: BUILDER.into(),
            from_ledger: actor_ledger(),
            to_ledger: MaterialLedgerId::World,
            kind: "hardware_part".into(),
            amount: 3,
            distance_km: 0,
            priority: None,
            route_id: None,
            route_ids: Vec::new(),
            auto_reroute: false,
        });
        let treasury = source.state.resources.clone();
        let mut hot = source.clone();
        with_frame(
            source,
            || false,
            |frame, _| {
                hot.state.time = frame.clock.time();
                let front = frame
                    .next_governance_front(MAXIMUM, MAXIMUM)
                    .unwrap()
                    .unwrap();
                let decision = crate::RuleDecision {
                    action_id: front.original.id,
                    verdict: crate::RuleVerdict::Allow,
                    override_action: None,
                    cost: crate::ResourceDelta {
                        entries: BTreeMap::from([(ResourceKind::Electricity, fee)]),
                    },
                    notes: Vec::new(),
                };
                let paid = frame
                    .control
                    .with_io(|_, _, _, ctx| {
                        PaidRuleOutcome::from_decision_for_test(&decision, MAXIMUM, ctx)
                    })
                    .unwrap();
                frame.ensure_tick_journal_stage().unwrap();
                assert!(
                    frame
                        .commands
                        .stage
                        .as_mut()
                        .unwrap()
                        .apply_final_rule_fee(
                            frame.control,
                            &front.original,
                            &paid,
                            None,
                            &treasury,
                        )
                        .unwrap()
                        .is_none()
                );
                hot.apply_rule_fee_settlement(&StagedRuleFeeSettlement {
                    general: &decision.cost,
                    with_distance: &decision.cost,
                    disposition: RuleActionDisposition::Accepted,
                })
                .unwrap();

                let expected = hot.action_to_event(&front.original).unwrap();
                let transfer = frame
                    .contribute_material_transfer(&front, MAXIMUM, |_, _| Ok(true))
                    .unwrap()
                    .unwrap();
                assert_eq!(
                    expected,
                    WorldEventBody::Domain(transfer.event.value().clone())
                );
                hot.state
                    .apply_domain_event(transfer.event.value(), hot.state.time)
                    .unwrap();
                assert_eq!(hot.material_balance("hardware_part"), 3);
                frame
                    .contribute(|ctx| {
                        assert_eq!(
                            frame.materials.raw_balance(
                                &MaterialLedgerId::World,
                                "hardware_part",
                                ctx
                            )?,
                            3
                        );
                        Ok(())
                    })
                    .unwrap();

                let hot_events = hot.process_due_industrial_completions().unwrap();
                let ids: Vec<_> = hot_events
                    .iter()
                    .map(|event| match &event.body {
                        WorldEventBody::Domain(DomainEvent::FactoryBuilt { job_id, .. }) => *job_id,
                        _ => panic!("native factory census event"),
                    })
                    .collect();
                let expected = if fee == 0 {
                    [2, 9, 3, 11, 5]
                } else {
                    [9, 2, 3, 11, 5]
                };
                assert_eq!(ids, expected);
                assert_eq!(
                    frame.contribute_due_factory_builds(MAXIMUM).unwrap(),
                    hot_events.len()
                );
                let stage = frame.commands.stage.as_ref().unwrap();
                let actual = stage.indexed_lifecycle_fields_for_test().2;
                assert_eq!(
                    &actual[actual.len() - hot_events.len()..],
                    hot_events.as_slice()
                );
                assert_eq!(
                    &*frame.prefix_state_root(MAXIMUM).unwrap(),
                    &hot.current_state_root_hash().unwrap()
                );
                assert_eq!(
                    hot.state
                        .pending_factory_builds
                        .keys()
                        .copied()
                        .collect::<Vec<_>>(),
                    [7]
                );
            },
        );
    }
}

#[test]
fn paid_factory_due_census_rejects_an_alias_before_any_append() {
    let base_source = due_factory_world();
    for issue in [false, true] {
        let mut source = base_source.clone();
        if issue {
            let twin = source.state.pending_factory_builds[&9].clone();
            source.state.pending_factory_builds.insert(100, twin);
        }
        with_frame(
            source,
            || false,
            |frame, _| {
                let result = frame.contribute_due_factory_builds(if issue { MAXIMUM } else { 1 });
                assert!(
                    matches!(
                        result,
                        Err(PagedActionError::Unsupported(
                            "aliased due Factory build ID"
                        ))
                    ) && issue
                        || matches!(
                            result,
                            Err(PagedActionError::Invalid("tick due Factory build capacity"))
                        ) && !issue
                );
                assert!(frame.commands.stage.is_none());
                assert!(frame.pending_builds.settled.is_empty());
                assert_factory_build_root_err(
                    &frame.contribute(|_| Ok(())),
                    "frame.contribute(|_| Ok(()))",
                );
            },
        );
    }
}

#[test]
fn paid_factory_due_census_last_stop_aborts_the_complete_private_batch() {
    let source = due_factory_world();
    let polls = Cell::new(0usize);
    let stop = Cell::new(usize::MAX);
    let armed = Cell::new(false);
    for should_stop in [false, true] {
        with_frame(
            source.clone(),
            || {
                if !armed.get() {
                    return false;
                }
                polls.set(polls.get() + 1);
                polls.get() == stop.get()
            },
            |frame, _| {
                armed.set(true);
                polls.set(0);
                let result = frame.contribute_due_factory_builds(MAXIMUM);
                armed.set(false);
                let count = frame.commands.stage.as_ref().unwrap().private_event_count();
                assert_eq!(count, 5);
                if should_stop {
                    assert_factory_build_root_err(&result, "result");
                    assert_eq!(polls.get(), stop.get());
                    assert_factory_build_root_err(
                        &frame.prefix_state_root(MAXIMUM),
                        "frame.prefix_state_root(MAXIMUM)",
                    );
                    assert!(frame.base.state.factories.is_empty());
                    assert_eq!(frame.base.state.pending_factory_builds.len(), 6);
                } else {
                    assert_eq!(result.unwrap(), count);
                    stop.set(polls.get());
                }
            },
        );
    }
}

#[test]
fn paid_factory_due_census_keeps_a_same_tick_selected_start_pending() {
    let mut source = world(&["Outpost-retained", "Electricity-staged"]);
    source.state.time = 5;
    source
        .state
        .agents
        .get_mut(BUILDER)
        .unwrap()
        .state
        .resources
        .set(ResourceKind::Electricity, 20)
        .unwrap();
    source
        .state
        .material_ledgers
        .get_mut(&actor_ledger())
        .unwrap()
        .insert("ore".into(), 15);
    record_hot_start(&mut source, 0, 3);
    source.state.time = source.state.pending_factory_builds[&3].ready_at - 1;
    source.pending_actions[0].id = 9;
    source.next_action_id = 10;
    let treasury = source.state.resources.clone();
    let retained = source.journal.events.len();
    let mut hot = source.clone();
    with_frame(
        source,
        || false,
        |frame, _| {
            hot.state.time = frame.clock.time();
            let front = frame
                .next_governance_front(MAXIMUM, MAXIMUM)
                .unwrap()
                .unwrap();
            let no_reducer = |_: &str, _: &mut ControlPageContext<'_, _>| Ok(None);
            let cancelled = AtomicBool::new(false);
            let mut worker = RawCommandWorker {
                executable: WorkerExecutableV1::FixturePath(Path::new("no-factory-tail-module")),
                limits: WorkerLimitsV1 {
                    address_space_bytes: MAXIMUM as u64,
                    max_request_bytes: MAXIMUM as u64,
                    max_output_bytes: MAXIMUM as u64,
                    wall_time_ms: 1000,
                },
                cancelled: &cancelled,
                maximum_owned: MAXIMUM,
            };
            let settled = frame
                .run_and_settle_front_rule(
                    &front,
                    TickRulePrefix {
                        treasury: &treasury,
                        read_reducer_state: &no_reducer,
                    },
                    &mut worker,
                    &[],
                    MAXIMUM,
                )
                .unwrap_or_else(|_| panic!("native Factory rule selection"));
            let selected = frame.admitted_rule_action(&front, &settled).unwrap();
            let body = hot.action_to_event(selected).unwrap();
            let id = hot
                .append_event(body, Some(crate::CausedBy::Action(9)))
                .unwrap();
            let result = frame
                .dispatch_settled_action(&front, &mut Some(settled), MAXIMUM)
                .unwrap()
                .expect("selected native Factory start");
            assert_eq!(result.result().id, id);

            let expected = hot.process_due_industrial_completions().unwrap();
            assert_eq!(expected.len(), 1);
            assert!(matches!(
                &expected[0].body,
                WorldEventBody::Domain(DomainEvent::FactoryBuilt { job_id: 3, .. })
            ));
            assert!(hot.state.pending_factory_builds.contains_key(&9));
            assert_eq!(frame.contribute_due_factory_builds(MAXIMUM).unwrap(), 1);
            assert_eq!(frame.contribute_due_factory_builds(MAXIMUM).unwrap(), 0);
            assert_eq!(
                frame
                    .commands
                    .stage
                    .as_ref()
                    .unwrap()
                    .indexed_lifecycle_fields_for_test()
                    .2,
                &hot.journal.events[retained..]
            );
            assert_eq!(
                &*frame.prefix_state_root(MAXIMUM).unwrap(),
                &hot.current_state_root_hash().unwrap()
            );
        },
    );
}

fn assert_factory_build_root_err<T, E: std::fmt::Debug>(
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
