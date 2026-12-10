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
                    assert!(result.is_err());
                    assert_eq!(polls.get(), stop.get());
                    assert!(frame.contribute(|_| Ok(())).is_err());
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
