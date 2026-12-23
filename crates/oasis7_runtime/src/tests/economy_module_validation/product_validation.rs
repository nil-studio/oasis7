use super::*;
use crate::{CausedBy, ProductValidationReceiptV1, RuntimeCommittedTickContext};

#[path = "product_validation_delivery.rs"]
mod delivery;

#[test]
fn schedule_recipe_with_module_auto_validates_outputs_before_commit() {
    let mut world = logistics_drone_module_recipe_world("factory.recipe.auto_validate");

    world.submit_action(Action::ScheduleRecipeWithModule {
        requester_agent_id: "builder-a".to_string(),
        factory_id: "factory.recipe.auto_validate".to_string(),
        recipe_id: "recipe.assembler.logistics_drone".to_string(),
        module_id: "m4.recipe.logistics_drone".to_string(),
        desired_batches: 1,
        deterministic_seed: 20260214,
    });

    let output = ModuleOutput {
        new_state: None,
        effects: Vec::new(),
        emits: vec![
            ModuleEmit {
                kind: "economy.recipe_execution_plan".to_string(),
                payload: serde_json::to_value(RecipeExecutionPlan::accepted(
                    1,
                    vec![
                        MaterialStack::new("motor_mk1", 2),
                        MaterialStack::new("control_chip", 1),
                        MaterialStack::new("chassis_plate", 1),
                    ],
                    vec![MaterialStack::new("logistics_drone", 1)],
                    vec![MaterialStack::new("assembly_scrap", 1)],
                    10,
                    1,
                ))
                .expect("serialize recipe execution plan"),
            },
            ModuleEmit {
                kind: "economy.product_validation".to_string(),
                payload: serde_json::to_value(ProductValidationDecision::accepted(
                    "logistics_drone",
                    32,
                    true,
                    vec!["fleet_grade".to_string()],
                ))
                .expect("serialize product validation decision"),
            },
        ],
        tick_lifecycle: None,
        output_bytes: 512,
    };
    let mut sandbox = FixedSandbox::succeed(output);
    world
        .step_with_modules(&mut sandbox)
        .expect("start recipe with module");
    assert_eq!(world.pending_recipe_jobs_len(), 1);

    for _ in 0..4 {
        if world.pending_recipe_jobs_len() == 0 {
            break;
        }
        world
            .step_with_modules(&mut sandbox)
            .expect("advance module recipe toward validated completion");
    }
    assert_eq!(world.pending_recipe_jobs_len(), 0);
    let site_ledger = MaterialLedgerId::site("site-1");
    assert_eq!(
        world.ledger_material_balance(&site_ledger, "logistics_drone"),
        1
    );
    assert_eq!(
        world.ledger_material_balance(&site_ledger, "assembly_scrap"),
        1
    );

    let has_product_validated = world.journal().events.iter().any(|event| {
        matches!(
            &event.body,
            WorldEventBody::Domain(DomainEvent::ProductValidated {
                module_id,
                stack,
                ..
            }) if module_id == "m4.product.logistics_drone" && stack.kind == "logistics_drone"
        )
    });
    assert!(has_product_validated);
}

#[test]
fn product_validation_receipt_reuses_accepted_or_rejected_decision_after_crash_window() {
    for (factory_id, accepted) in [
        ("factory.recipe.validation-retry", true),
        ("factory.recipe.validation-reject-retry", false),
    ] {
        let mut world = logistics_drone_module_recipe_world(factory_id);
        let byproducts = if accepted {
            vec![MaterialStack::new("assembly_scrap", 1)]
        } else {
            Vec::new()
        };
        world.submit_action(Action::ScheduleRecipe {
            requester_agent_id: "builder-a".to_string(),
            factory_id: factory_id.to_string(),
            recipe_id: "recipe.assembler.logistics_drone".to_string(),
            plan: RecipeExecutionPlan::accepted(
                1,
                vec![
                    MaterialStack::new("motor_mk1", 2),
                    MaterialStack::new("control_chip", 1),
                    MaterialStack::new("chassis_plate", 1),
                ],
                vec![MaterialStack::new("logistics_drone", 1)],
                byproducts,
                10,
                1,
            ),
            logistics_route_ids: Vec::new(),
            logistics_path_ids: Vec::new(),
        });
        world.step().expect("start recipe");
        let pending = world
            .state()
            .pending_recipe_jobs
            .values()
            .next()
            .expect("pending recipe")
            .clone();
        let decision = if accepted {
            ProductValidationDecision::accepted(
                "logistics_drone",
                32,
                true,
                vec!["fleet_grade".to_string()],
            )
        } else {
            ProductValidationDecision::rejected(
                "logistics_drone",
                0,
                true,
                vec!["fleet_grade".to_string()],
                vec!["stack exceeds limit".to_string()],
            )
        };
        let validation = DomainEvent::ProductValidationRecorded {
            receipt: ProductValidationReceiptV1 {
                job_id: pending.job_id,
                validation_index: Some(0),
                requester_agent_id: pending.requester_agent_id.clone(),
                module_id: "m4.product.logistics_drone".to_string(),
                stack: pending.produce[0].clone(),
                decision,
                failure_detail: None,
            },
        };
        let mut journal = world.journal().clone();
        let event_id = journal
            .events
            .last()
            .map_or(1, |event| event.id.saturating_add(1));
        journal.append(WorldEvent {
            id: event_id,
            time: world.state().time,
            caused_by: None,
            body: WorldEventBody::Domain(validation),
        });
        world = World::from_snapshot(world.snapshot(), journal)
            .expect("recover after committed validation receipt");

        let validation_records_before = world
            .journal()
            .events
            .iter()
            .filter(|event| {
                matches!(
                    &event.body,
                    WorldEventBody::Domain(DomainEvent::ProductValidationRecorded { .. })
                )
            })
            .count();
        let mut sandbox = CaptureContextSandbox::with_outputs(Vec::new());
        world
            .step_with_modules(&mut sandbox)
            .expect("retry due recipe from persisted receipt");
        assert!(
            !sandbox
                .requests
                .iter()
                .any(|request| request.module_id == "m4.product.logistics_drone")
        );
        assert_eq!(world.pending_recipe_jobs_len(), 0);
        assert_eq!(
            world
                .journal()
                .events
                .iter()
                .filter(|event| {
                    matches!(
                        &event.body,
                        WorldEventBody::Domain(DomainEvent::ProductValidationRecorded { .. })
                    )
                })
                .count(),
            validation_records_before,
        );
        if accepted {
            assert_eq!(
                world.ledger_material_balance(&MaterialLedgerId::site("site-1"), "logistics_drone"),
                1
            );
            assert_eq!(
                world
                    .journal()
                    .events
                    .iter()
                    .filter(|event| {
                        matches!(
                            &event.body,
                            WorldEventBody::Domain(DomainEvent::ProductValidated { .. })
                        )
                    })
                    .count(),
                1,
            );
            assert!(world.state().agents["builder-a"].mailbox.iter().any(
                |event| matches!(event, DomainEvent::ProductValidated { stack, .. } if stack.kind == "logistics_drone")
            ));
        } else {
            assert!(
                world
                    .state()
                    .factory_production_failure_dispositions
                    .contains_key(&pending.job_id)
            );
        }
    }
}

#[test]
fn product_validation_receipt_with_invalid_identity_does_not_update_preview() {
    let mut world = logistics_drone_module_recipe_world("factory.recipe.validation-preview");
    world.submit_action(Action::ScheduleRecipe {
        requester_agent_id: "builder-a".to_string(),
        factory_id: "factory.recipe.validation-preview".to_string(),
        recipe_id: "recipe.assembler.logistics_drone".to_string(),
        plan: RecipeExecutionPlan::accepted(
            1,
            vec![
                MaterialStack::new("motor_mk1", 2),
                MaterialStack::new("control_chip", 1),
                MaterialStack::new("chassis_plate", 1),
            ],
            vec![MaterialStack::new("logistics_drone", 1)],
            Vec::new(),
            10,
            1,
        ),
        logistics_route_ids: Vec::new(),
        logistics_path_ids: Vec::new(),
    });
    world.step().expect("start recipe");
    let pending = world
        .state()
        .pending_recipe_jobs
        .values()
        .next()
        .expect("pending recipe")
        .clone();
    let mut journal = world.journal().clone();
    journal.append(WorldEvent {
        id: journal.events.last().map_or(1, |event| event.id + 1),
        time: world.state().time,
        caused_by: None,
        body: WorldEventBody::Domain(DomainEvent::ProductValidationRecorded {
            receipt: ProductValidationReceiptV1 {
                job_id: pending.job_id,
                validation_index: Some(0),
                requester_agent_id: pending.requester_agent_id,
                module_id: "m4.product.logistics_drone".to_string(),
                stack: pending.produce[0].clone(),
                decision: ProductValidationDecision::accepted(
                    "wrong_product",
                    0,
                    true,
                    vec!["fleet_grade".to_string()],
                ),
                failure_detail: None,
            },
        }),
    });
    world = World::from_snapshot(world.snapshot(), journal)
        .expect("recover invalid validation receipt");
    assert!(
        world.state().latest_product_validation.is_none(),
        "invalid product identity or stack limit must not update latest preview"
    );
}

#[test]
fn schedule_recipe_with_module_blocks_commit_when_product_validation_fails() {
    let mut world = logistics_drone_module_recipe_world("factory.recipe.auto_reject");

    world.submit_action(Action::ScheduleRecipeWithModule {
        requester_agent_id: "builder-a".to_string(),
        factory_id: "factory.recipe.auto_reject".to_string(),
        recipe_id: "recipe.assembler.logistics_drone".to_string(),
        module_id: "m4.recipe.logistics_drone".to_string(),
        desired_batches: 1,
        deterministic_seed: 20260214,
    });

    let factory_completion_count_before = world
        .state()
        .factories
        .get("factory.recipe.auto_reject")
        .expect("factory state before rejected settlement")
        .production
        .completed_jobs;
    let stable_line_repeat_count_before = world
        .state()
        .factories
        .get("factory.recipe.auto_reject")
        .expect("factory state before rejected settlement")
        .production
        .same_recipe_repeat_count;
    let completed_recipe_jobs_before = world.state().industry_progress.completed_recipe_jobs;
    let industry_stage_before = world.state().industry_progress.stage;

    let output = ModuleOutput {
        new_state: None,
        effects: Vec::new(),
        emits: vec![
            ModuleEmit {
                kind: "economy.recipe_execution_plan".to_string(),
                payload: serde_json::to_value(RecipeExecutionPlan::accepted(
                    1,
                    vec![
                        MaterialStack::new("motor_mk1", 2),
                        MaterialStack::new("control_chip", 1),
                        MaterialStack::new("chassis_plate", 1),
                    ],
                    vec![MaterialStack::new("logistics_drone", 1)],
                    vec![MaterialStack::new("assembly_scrap", 1)],
                    10,
                    1,
                ))
                .expect("serialize recipe execution plan"),
            },
            ModuleEmit {
                kind: "economy.product_validation".to_string(),
                payload: serde_json::to_value(ProductValidationDecision::rejected(
                    "logistics_drone",
                    0,
                    true,
                    vec!["fleet_grade".to_string()],
                    vec!["stack exceeds limit".to_string()],
                ))
                .expect("serialize rejected product validation"),
            },
        ],
        tick_lifecycle: None,
        output_bytes: 512,
    };
    let mut sandbox = FixedSandbox::succeed(output);
    world
        .step_with_modules(&mut sandbox)
        .expect("start recipe with module");
    assert_eq!(world.pending_recipe_jobs_len(), 1);
    let pending = world
        .state()
        .pending_recipe_jobs
        .values()
        .next()
        .expect("pending recipe commitment")
        .clone();

    for _ in 0..4 {
        if world.pending_recipe_jobs_len() == 0 {
            break;
        }
        world
            .step_with_modules(&mut sandbox)
            .expect("advance module recipe toward rejection settlement");
    }
    assert_eq!(world.pending_recipe_jobs_len(), 0);
    let site_ledger = MaterialLedgerId::site("site-1");
    assert_eq!(
        world.ledger_material_balance(&site_ledger, "logistics_drone"),
        0
    );
    assert_eq!(
        world.ledger_material_balance(&site_ledger, "assembly_scrap"),
        0
    );

    let factory = world
        .state()
        .factories
        .get("factory.recipe.auto_reject")
        .expect("factory state after rejected settlement");
    assert_eq!(
        factory.production.completed_jobs, factory_completion_count_before,
        "rejected product validation must not complete a factory job"
    );
    assert_eq!(
        factory.production.same_recipe_repeat_count, stable_line_repeat_count_before,
        "rejected product validation must not advance stable-line progress"
    );
    assert!(
        factory.production.last_completed_recipe_id.is_none(),
        "rejected product validation must not record a completed recipe"
    );
    assert!(
        factory
            .production
            .last_completed_canonical_snapshot
            .is_none(),
        "rejected product validation must not retain stable-line identity"
    );
    assert_eq!(
        world.state().industry_progress.completed_recipe_jobs,
        completed_recipe_jobs_before,
        "rejected product validation must not advance recipe completion progress"
    );
    assert_eq!(
        world.state().industry_progress.stage,
        industry_stage_before,
        "rejected product validation must leave the industry stage unchanged"
    );

    assert_eq!(
        world.state().factory_production_failure_dispositions.len(),
        1,
        "a product-validation rejection must persist exactly one disposition"
    );
    let disposition = world
        .state()
        .factory_production_failure_dispositions
        .get(&pending.job_id)
        .expect("product-validation failure disposition");
    assert_eq!(disposition.action_id, pending.job_id);
    assert_eq!(disposition.requester_agent_id, pending.requester_agent_id);
    assert_eq!(disposition.factory_id, pending.factory_id);
    assert_eq!(disposition.recipe_id, pending.recipe_id);
    assert_eq!(disposition.blocker_kind, "product_validation");
    assert_eq!(
        disposition.blocker_detail,
        "product validation rejected for logistics_drone before production settlement"
    );
    assert_eq!(disposition.disposition_kind, "consumed_lost");
    assert_eq!(disposition.consumed_inputs, pending.consume);
    assert_eq!(disposition.lost_inputs, pending.consume);
    assert_eq!(disposition.consumed_power, pending.power_required);
    assert_eq!(disposition.lost_power, pending.power_required);
    assert_eq!(
        disposition.next_action,
        "inspect_product_validation_and_reschedule"
    );
    assert_eq!(disposition.next_recheck, None);

    let has_rejected = world.journal().events.iter().any(|event| {
        matches!(
            &event.body,
            WorldEventBody::Domain(DomainEvent::ActionRejected {
                reason: RejectReason::RuleDenied { notes },
                ..
            }) if notes.iter().any(|note| note.contains("stack exceeds limit"))
        )
    });
    assert!(has_rejected);
}

#[test]
fn product_validation_module_failure_settles_correlated_blocker_once() {
    let mut world = logistics_drone_module_recipe_world("factory.recipe.validation-failure");
    world.submit_action(Action::ScheduleRecipe {
        requester_agent_id: "builder-a".to_string(),
        factory_id: "factory.recipe.validation-failure".to_string(),
        recipe_id: "recipe.assembler.logistics_drone".to_string(),
        plan: RecipeExecutionPlan::accepted(
            1,
            vec![
                MaterialStack::new("motor_mk1", 2),
                MaterialStack::new("control_chip", 1),
                MaterialStack::new("chassis_plate", 1),
            ],
            vec![MaterialStack::new("logistics_drone", 1)],
            Vec::new(),
            10,
            1,
        ),
        logistics_route_ids: Vec::new(),
        logistics_path_ids: Vec::new(),
    });
    world.step().expect("start recipe before module failure");
    let job_id = world
        .state()
        .pending_recipe_jobs
        .keys()
        .next()
        .copied()
        .expect("pending recipe job");

    // Empty module output is an invalid product-validation response. The
    // due-job loop must turn it into a receipt, rejection, and terminal
    // disposition instead of rolling back the whole tick.
    let mut sandbox = CaptureContextSandbox::with_outputs(Vec::new());
    world
        .step_with_modules(&mut sandbox)
        .expect("invalid product output becomes durable rejection");
    assert_eq!(
        sandbox.requests.len(),
        1,
        "one validator call before failure"
    );
    assert_eq!(world.pending_recipe_jobs_len(), 0);
    let receipt = world
        .state()
        .product_validation_receipts
        .get(&job_id)
        .and_then(|receipts| receipts.first())
        .expect("failed validator receipt");
    assert!(receipt.failure_detail.is_some());
    assert_eq!(
        world
            .state()
            .factory_production_failure_dispositions
            .get(&job_id)
            .map(|disposition| disposition.blocker_kind.as_str()),
        Some("product_validation")
    );
    let attempts = world
        .state()
        .product_validation_attempts
        .get(&job_id)
        .expect("pre-call validation attempt");
    assert_eq!(attempts.len(), 1);

    let calls_after_settlement = sandbox.requests.len();
    world
        .step_with_modules(&mut sandbox)
        .expect("settled validation does not retry");
    assert_eq!(sandbox.requests.len(), calls_after_settlement);
    assert_eq!(
        world.state().factory_production_failure_dispositions.len(),
        1,
        "terminal disposition is exactly once"
    );
}

#[test]
fn product_validation_attempt_without_receipt_fails_closed_after_crash() {
    let mut world = logistics_drone_module_recipe_world("factory.recipe.validation-crash");
    world.submit_action(Action::ScheduleRecipe {
        requester_agent_id: "builder-a".to_string(),
        factory_id: "factory.recipe.validation-crash".to_string(),
        recipe_id: "recipe.assembler.logistics_drone".to_string(),
        plan: RecipeExecutionPlan::accepted(
            1,
            vec![
                MaterialStack::new("motor_mk1", 2),
                MaterialStack::new("control_chip", 1),
                MaterialStack::new("chassis_plate", 1),
            ],
            vec![MaterialStack::new("logistics_drone", 1)],
            Vec::new(),
            10,
            1,
        ),
        logistics_route_ids: Vec::new(),
        logistics_path_ids: Vec::new(),
    });
    world.step().expect("start recipe before simulated crash");
    let pending = world
        .state()
        .pending_recipe_jobs
        .values()
        .next()
        .expect("pending recipe")
        .clone();
    let mut journal = world.journal().clone();
    journal.append(WorldEvent {
        id: journal.events.last().map_or(1, |event| event.id + 1),
        time: world.state().time,
        caused_by: None,
        body: WorldEventBody::Domain(DomainEvent::ProductValidationAttemptStarted {
            attempt: crate::ProductValidationAttemptV1 {
                job_id: pending.job_id,
                validation_index: Some(0),
                requester_agent_id: pending.requester_agent_id.clone(),
                module_id: "m4.product.logistics_drone".to_string(),
                stack: pending.produce[0].clone(),
            },
        }),
    });
    world = World::from_snapshot(world.snapshot(), journal)
        .expect("recover after pre-call intent committed");
    let mut sandbox = CaptureContextSandbox::with_outputs(vec![ModuleOutput {
        new_state: None,
        effects: Vec::new(),
        emits: vec![ModuleEmit {
            kind: "economy.product_validation".to_string(),
            payload: serde_json::to_value(ProductValidationDecision::accepted(
                "logistics_drone",
                32,
                true,
                vec!["fleet_grade".to_string()],
            ))
            .expect("serialize would-be retry output"),
        }],
        tick_lifecycle: None,
        output_bytes: 256,
    }]);
    world
        .step_with_modules(&mut sandbox)
        .expect("crash interval must settle fail-closed");
    assert!(
        sandbox.requests.is_empty(),
        "pre-call intent forbids retry call"
    );
    assert_eq!(world.pending_recipe_jobs_len(), 0);
    assert!(
        world
            .state()
            .product_validation_receipts
            .get(&pending.job_id)
            .is_some_and(|receipts| receipts
                .iter()
                .any(|receipt| receipt.failure_detail.is_some()))
    );
    assert!(
        world
            .state()
            .factory_production_failure_dispositions
            .contains_key(&pending.job_id)
    );
}

#[path = "product_validation_checkpoint_tests.rs"]
mod product_validation_checkpoint_tests;
