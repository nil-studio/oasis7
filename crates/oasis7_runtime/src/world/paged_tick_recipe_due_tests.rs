use super::*;
use crate::RecipeJobState;

fn job(id: ActionId, recipe: &str) -> RecipeJobState {
    RecipeJobState {
        industrial_root_ref: None,
        emergency_power_world_binding: None,
        committed_recipe_origin: None,
        job_id: id,
        requester_agent_id: BUILDER.into(),
        factory_id: "other".into(),
        recipe_id: recipe.into(),
        accepted_batches: 1,
        consume: Vec::new(),
        produce: Vec::new(),
        byproducts: Vec::new(),
        power_required: 0,
        power_owner_agent_id: None,
        duration_ticks: 1,
        consume_ledger: MaterialLedgerId::World,
        output_ledger: MaterialLedgerId::World,
        bottleneck_tags: Vec::new(),
        logistics_route_ids: Vec::new(),
        logistics_path_ids: Vec::new(),
        ready_at: 1,
    }
}

#[test]
fn due_queue_tracks_fifo_consumption_and_leaves_the_new_job_pending() {
    let mut source = fixture();
    source.state.material_ledgers.insert(
        MaterialLedgerId::site("input"),
        BTreeMap::from([("ore".into(), 2)]),
    );
    for (id, name) in [
        (45, "outpost"),
        (31, "refine"),
        (19, "refine"),
        (32, "lift"),
        (28, "refine"),
        (81, "energy"),
    ] {
        let mut job = job(id, name);
        match id {
            31 => job.bottleneck_tags.push("ore".into()),
            32 => job.byproducts.push(MaterialStack::new("WATER", 1)),
            81 => job.ready_at = 2,
            28 => job.ready_at = 0,
            _ => {}
        }
        source.state.pending_recipe_jobs.insert(id, job);
    }
    source.submit_action(schedule(false, 1));
    let mut hot = source.clone();
    with_frame(
        source,
        || false,
        |frame, _| {
            hot.state.time = frame.clock.time();
            for after in [false, true] {
                if after {
                    let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                    let event = frame
                        .contribute_schedule_recipe(&front, MAX, |_, _| Ok(true))
                        .unwrap()
                        .unwrap();
                    assert!(matches!(event.value(), DomainEvent::RecipeStarted { .. }));
                    hot.state
                        .apply_domain_event(event.value(), hot.state.time)
                        .unwrap();
                }
                let mut expected = hot
                    .state
                    .pending_recipe_jobs
                    .values()
                    .filter(|j| j.ready_at <= hot.state.time)
                    .collect::<Vec<_>>();
                expected.sort_by_key(|j| {
                    (
                        hot.production_priority_for_recipe_job(j),
                        j.ready_at,
                        j.job_id,
                    )
                });
                let queue = frame.due_recipes(MAX).unwrap();
                let actual = queue.iter().map(|row| row.job_id).collect::<Vec<_>>();
                assert_eq!(
                    actual,
                    expected.iter().map(|j| j.job_id).collect::<Vec<_>>()
                );
                assert_eq!(
                    actual,
                    if after {
                        vec![32, 31, 28, 19, 45]
                    } else {
                        vec![32, 28, 19, 31, 45]
                    }
                );
            }
        },
    );
}

#[test]
fn due_queue_fails_before_dispatch_on_alias_or_insufficient_capacity() {
    let base_source = fixture();
    for alias in [false, true] {
        let mut source = base_source.clone();
        source
            .state
            .pending_recipe_jobs
            .insert(10, job(if alias { 11 } else { 10 }, "ore"));
        with_frame(
            source,
            || false,
            |frame, _| {
                assert_paged_tick_recipe_due_err(
                    &frame.due_recipes(if alias { MAX } else { 1 }),
                    "frame.due_recipes(if alias { MAX } else { 1 })",
                );
                assert!(frame.commands.stage.is_none());
            },
        );
    }
}

#[test]
fn product_outputs_resume_original_delivery_without_a_second_call() {
    use super::super::super::recipe_due::Validation;
    use crate::{
        ProductValidationAttemptV1, ProductValidationDecision, ProductValidationDeliveryCursor,
        ProductValidationReceiptV1, WorldEvent,
    };
    let mut source = fixture();
    let mut pending = job(17, "refine");
    let stack = MaterialStack::new("metal", 2);
    pending.produce = vec![stack.clone(); 2];
    pending.byproducts = vec![stack.clone(); 3];
    source.state.pending_recipe_jobs.insert(17, pending);
    let module = "demo.product.metal";
    source
        .module_registry
        .active
        .insert(module.into(), "v3".into());
    let accepted = ProductValidationReceiptV1 {
        job_id: 17,
        validation_index: Some(0),
        requester_agent_id: BUILDER.into(),
        module_id: "old".into(),
        stack: stack.clone(),
        decision: ProductValidationDecision::accepted("metal", 2, true, vec![]),
        failure_detail: None,
    };
    let mut second = accepted.clone();
    second.validation_index = Some(1);
    let mut refused = accepted.clone();
    refused.validation_index = Some(2);
    refused.decision.stack_limit = 1;
    source
        .state
        .product_validation_receipts
        .insert(17, vec![accepted.clone(), second.clone(), refused.clone()]);
    source.state.product_validation_attempts.insert(
        17,
        vec![ProductValidationAttemptV1 {
            job_id: 17,
            validation_index: Some(3),
            requester_agent_id: BUILDER.into(),
            module_id: "old".into(),
            stack: stack.clone(),
        }],
    );
    let mut push = |id, body| {
        source.journal.events.push(WorldEvent {
            id,
            time: 0,
            body: WorldEventBody::Domain(body),
            caused_by: None,
        })
    };
    push(
        u64::MAX,
        DomainEvent::ProductValidationRecorded {
            receipt: accepted.clone(),
        },
    );
    push(
        1,
        DomainEvent::ProductValidated {
            requester_agent_id: BUILDER.into(),
            module_id: "old".into(),
            stack,
            stack_limit: 2,
            tradable: true,
            quality_levels: vec![],
            notes: vec![],
        },
    );
    push(
        2,
        DomainEvent::ProductValidationRecorded {
            receipt: second.clone(),
        },
    );
    source.next_event_id_era = 1;
    source.next_event_id = 3;
    with_frame(
        source,
        || false,
        |frame, _| {
            let queue = frame.due_recipes(MAX).unwrap();
            let mut cursor = ProductValidationDeliveryCursor::default();
            let inspect = |i, cursor: &ProductValidationDeliveryCursor| {
                frame.recipe_validation(&queue[0], i, cursor, MAX).unwrap()
            };
            let Validation::Resume(row, plan) = inspect(0, &cursor) else {
                panic!()
            };
            assert_eq!(row, &accepted);
            assert_eq!(plan.routes, [Some((0, 0)), Some((1, 1))]);
            assert!(plan.delivered);
            cursor.advance_to(1, 1);
            let Validation::Resume(_, plan) = inspect(0, &cursor) else {
                panic!()
            };
            assert_eq!(plan.routes, [None, None]);
            assert!(plan.delivered);
            let Validation::Resume(row, plan) = inspect(1, &cursor) else {
                panic!()
            };
            assert_eq!(row, &second);
            assert_eq!(plan.routes, [Some((2, 1)), None]);
            assert!(!plan.delivered);
            assert!(matches!(inspect(2,&cursor),Validation::Rejected(row) if row==&refused));
            assert!(
                matches!(inspect(3,&cursor),Validation::Interrupted(row) if row.module_id=="old")
            );
            let Validation::Invoke {
                module: id,
                version,
                seed,
            } = inspect(4, &cursor)
            else {
                panic!()
            };
            assert_eq!(
                (id, version, seed),
                (module, "v3", 17 * 1_000_003 + 4 + frame.clock.time())
            );
        },
    );
}

#[test]
fn output_history_matches_hot_after_each_checkpoint_and_duplicate() {
    use crate::{
        ProductValidationAttemptV1, ProductValidationDecision, ProductValidationReceiptV1,
    };
    let mut source = fixture();
    source.state.time = 8;
    let mut hot = source.clone();
    with_frame(
        source,
        || false,
        |frame, _| {
            hot.state.time = frame.clock.time();
            for (job_id, index) in [(20, 0), (5, 1), (20, 1), (20, 0)] {
                let attempt = ProductValidationAttemptV1 {
                    job_id,
                    validation_index: Some(index),
                    requester_agent_id: BUILDER.into(),
                    module_id: "demo.product.metal".into(),
                    stack: MaterialStack::new("metal", 2),
                };
                let receipt = ProductValidationReceiptV1 {
                    job_id,
                    validation_index: Some(index),
                    requester_agent_id: BUILDER.into(),
                    module_id: attempt.module_id.clone(),
                    stack: attempt.stack.clone(),
                    decision: ProductValidationDecision::accepted(
                        "metal",
                        if index == 0 { 2 } else { 1 },
                        true,
                        vec!["standard".into()],
                    ),
                    failure_detail: None,
                };
                for event in [
                    DomainEvent::ProductValidationAttemptStarted { attempt },
                    DomainEvent::ProductValidationRecorded { receipt },
                ] {
                    let writes = frame.prepare_output_history(&event, MAX).unwrap();
                    hot.state
                        .apply_domain_event(&event, hot.state.time)
                        .unwrap();
                    frame.install_output_history(writes);
                    frame.products.cursor.advance_to(2, job_id);
                    hot.state
                        .product_validation_delivery_cursor
                        .advance_to(2, job_id);
                    let actual = frame.prefix_state_root(8 << 20).unwrap();
                    assert_eq!(&*actual, &hot.current_state_root_hash().unwrap());
                }
            }
            assert_eq!(frame.products.history.receipts[&20].0.len(), 2);
            let conflict = DomainEvent::ProductValidationAttemptStarted {
                attempt: ProductValidationAttemptV1 {
                    job_id: 20,
                    validation_index: Some(0),
                    requester_agent_id: BUILDER.into(),
                    module_id: "other".into(),
                    stack: MaterialStack::new("metal", 2),
                },
            };
            assert_paged_tick_recipe_due_err(
                &frame.prepare_output_history(&conflict, MAX),
                "frame.prepare_output_history(&conflict, MAX)",
            );
            assert_eq!(frame.products.history.attempts[&20].0.len(), 2);
        },
    );
}

struct NoValidator;
impl oasis7_wasm_abi::ModuleSandbox for NoValidator {
    fn call(
        &mut self,
        _: &oasis7_wasm_abi::ModuleCallRequest,
    ) -> std::result::Result<oasis7_wasm_abi::ModuleOutput, oasis7_wasm_abi::ModuleCallFailure>
    {
        panic!("committed validation must not re-invoke the module")
    }
}

fn worker(cancelled: &AtomicBool) -> RawCommandWorker<'_> {
    RawCommandWorker {
        executable: WorkerExecutableV1::FixturePath(Path::new("no-recipe-retry")),
        limits: WorkerLimitsV1 {
            address_space_bytes: MAX as u64,
            max_request_bytes: MAX as u64,
            max_output_bytes: MAX as u64,
            wall_time_ms: 1000,
        },
        cancelled,
        maximum_owned: MAX,
    }
}

#[test]
fn retained_output_recovery_reuses_journal_positions_and_only_appends_missing_delivery() {
    use crate::{ProductValidationDecision, ProductValidationReceiptV1};
    let base_source = fixture();
    for delivered in [true, false] {
        let mut source = base_source.clone();
        let stack = MaterialStack::new("metal", 2);
        let mut pending = job(17, "refine");
        pending.produce.push(stack.clone());
        source.state.pending_recipe_jobs.insert(17, pending);
        source.next_event_id = u64::MAX;
        let receipt = ProductValidationReceiptV1 {
            job_id: 17,
            validation_index: Some(0),
            requester_agent_id: BUILDER.into(),
            module_id: "old".into(),
            stack: stack.clone(),
            decision: ProductValidationDecision::accepted("metal", 2, true, vec![]),
            failure_detail: None,
        };
        source
            .append_event(
                WorldEventBody::Domain(DomainEvent::ProductValidationRecorded { receipt }),
                None,
            )
            .unwrap();
        if delivered {
            source
                .append_event(
                    WorldEventBody::Domain(DomainEvent::ProductValidated {
                        requester_agent_id: BUILDER.into(),
                        module_id: "old".into(),
                        stack: stack.clone(),
                        stack_limit: 2,
                        tradable: true,
                        quality_levels: vec![],
                        notes: vec![],
                    }),
                    None,
                )
                .unwrap();
        }
        let mut hot = source.clone();
        let start = hot.journal.events.len();
        // The first cursor append evicts one event, shifting the delivery
        // index even when both selected events initially fit.
        let mut bounded = hot.clone();
        bounded.runtime_memory_limits.max_journal_events = start;
        let cancelled = AtomicBool::new(false);
        with_frame(
            source,
            || false,
            |frame, _| {
                bounded.state.time = frame.clock.time();
                hot.state.time = frame.clock.time();
                let mut emitted = Vec::new();
                assert_eq!(
                    hot.resume_product_validation_receipt(
                        17,
                        Some(0),
                        BUILDER,
                        "other",
                        "refine",
                        &stack,
                        &mut NoValidator,
                        &mut emitted
                    )
                    .unwrap(),
                    crate::world::economy_product_validation::ValidationPath::Resume(())
                );
                assert_eq!(
                    bounded
                        .resume_product_validation_receipt(
                            17,
                            Some(0),
                            BUILDER,
                            "other",
                            "refine",
                            &stack,
                            &mut NoValidator,
                            &mut Vec::new()
                        )
                        .unwrap(),
                    crate::world::economy_product_validation::ValidationPath::Resume(())
                );
                assert_eq!(
                    bounded.state.product_validation_delivery_cursor,
                    hot.state.product_validation_delivery_cursor
                );
                assert_eq!(
                    bounded.journal.events,
                    hot.journal.events[hot.journal.events.len() - start..]
                );
                let queue = frame.due_recipes(MAX).unwrap();
                assert!(matches!(
                    frame.resume_accepted_output(&queue[0], 0, &mut worker(&cancelled), MAX),
                    Ok(true)
                ));
                assert!(matches!(
                    frame.validate_due_output(
                        &queue[0],
                        0,
                        &mut worker(&cancelled),
                        MAX,
                        |_| panic!("unexpected retry")
                    ),
                    Ok(None)
                ));
                let stage = frame.commands.stage.as_ref().unwrap();
                let expected = &hot.journal.events[start..];
                assert_eq!(expected.len(), if delivered { 2 } else { 3 });
                assert_eq!(stage.private_event_count(), expected.len());
                for (index, event) in expected.iter().enumerate() {
                    let actual = stage
                        .clone_private_tick_event(frame.control, index, MAX)
                        .unwrap();
                    assert_eq!(actual.value(), event);
                }
                assert_eq!(
                    &*frame.prefix_state_root(8 << 20).unwrap(),
                    &hot.current_state_root_hash().unwrap()
                );
            },
        );
    }
}

fn assert_paged_tick_recipe_due_err<T, E: std::fmt::Debug>(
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
