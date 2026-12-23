use super::*;

#[test]
fn product_validation_checkpoint_is_published_before_validator_call() {
    let mut world = logistics_drone_module_recipe_world("factory.recipe.validation-checkpoint");
    world.submit_action(Action::ScheduleRecipe {
        requester_agent_id: "builder-a".to_string(),
        factory_id: "factory.recipe.validation-checkpoint".to_string(),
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
    world.step().expect("start recipe before checkpoint");

    let context = RuntimeCommittedTickContext {
        height: world.state().time.saturating_add(1),
        slot: world.state().time,
        epoch: 0,
        node_block_hash: String::new(),
        action_root: String::new(),
        authority_node_id: "test-authority".to_string(),
        committed_at_unix_ms: 0,
    };
    let mut checkpoint = None;
    let mut sandbox = CaptureContextSandbox::with_outputs(Vec::new());
    world
        .step_with_modules_for_committed_context_with_product_validation_checkpoint(
            &mut sandbox,
            &context,
            &mut |staged| {
                let attempt = staged
                    .state()
                    .product_validation_attempts
                    .values()
                    .flat_map(|attempts| attempts.iter())
                    .next()
                    .expect("checkpoint must contain pre-call validation intent");
                assert_eq!(attempt.module_id, "m4.product.logistics_drone");
                checkpoint = Some(staged.clone());
                Ok(())
            },
        )
        .expect("checkpointed product validation");

    assert_eq!(
        sandbox.requests.len(),
        1,
        "validator is called once after publish"
    );
    let checkpoint = checkpoint.expect("durable checkpoint callback");
    assert!(checkpoint.journal().events.iter().any(|event| matches!(
        &event.body,
        WorldEventBody::Domain(DomainEvent::ProductValidationAttemptStarted { .. })
    )));

    let mut recovered = World::from_snapshot(checkpoint.snapshot(), checkpoint.journal().clone())
        .expect("recover from pre-call checkpoint");
    let mut retry_sandbox = CaptureContextSandbox::with_outputs(Vec::new());
    recovered
        .step_with_modules(&mut retry_sandbox)
        .expect("recovery must fail closed after an unpublished receipt");
    assert!(retry_sandbox.requests.is_empty());
    assert!(
        recovered
            .state()
            .factory_production_failure_dispositions
            .values()
            .any(|disposition| disposition.blocker_kind == "product_validation")
    );
}

#[test]
fn product_validation_intent_recovery_preserves_predecessor_prologue() {
    let mut world = logistics_drone_module_recipe_world("factory.recipe.validation-prologue");
    world.submit_action(Action::ScheduleRecipe {
        requester_agent_id: "builder-a".to_string(),
        factory_id: "factory.recipe.validation-prologue".to_string(),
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
    world
        .step()
        .expect("start recipe before prologue checkpoint");
    let baseline_durability = world
        .journal()
        .events
        .iter()
        .filter(|event| {
            matches!(
                &event.body,
                WorldEventBody::Domain(DomainEvent::FactoryDurabilityChanged { .. })
            )
        })
        .count();

    let context = RuntimeCommittedTickContext {
        height: world.state().time.saturating_add(1),
        slot: world.state().time,
        epoch: 0,
        node_block_hash: String::new(),
        action_root: String::new(),
        authority_node_id: "test-authority".to_string(),
        committed_at_unix_ms: 0,
    };
    let mut checkpoint = None;
    let mut sandbox = CaptureContextSandbox::with_outputs(Vec::new());
    world
        .step_with_modules_for_committed_context_with_product_validation_checkpoint(
            &mut sandbox,
            &context,
            &mut |staged| {
                checkpoint = Some(staged.clone());
                Ok(())
            },
        )
        .expect("uninterrupted product validation failure must settle");
    let checkpoint = checkpoint.expect("pre-call checkpoint");
    let checkpoint_durability = checkpoint
        .journal()
        .events
        .iter()
        .filter(|event| {
            matches!(
                &event.body,
                WorldEventBody::Domain(DomainEvent::FactoryDurabilityChanged { .. })
            )
        })
        .count();
    assert_eq!(
        checkpoint_durability.saturating_sub(baseline_durability),
        1,
        "the committed tick prologue must depreciate exactly once"
    );
    let checkpoint_durability_ppm = checkpoint
        .state()
        .factories
        .get("factory.recipe.validation-prologue")
        .expect("factory at checkpoint")
        .durability_ppm;

    // The continuation API is the uninterrupted control for a published
    // intent. A snapshot/journal round trip models the crash boundary.
    let mut uninterrupted = checkpoint.clone();
    let mut uninterrupted_sandbox = CaptureContextSandbox::with_outputs(Vec::new());
    uninterrupted
        .step_with_modules_for_committed_context_after_product_validation_intent(
            &mut uninterrupted_sandbox,
            &context,
        )
        .expect("continue published intent");

    let mut crash_recovered =
        World::from_snapshot(checkpoint.snapshot(), checkpoint.journal().clone())
            .expect("recover crash checkpoint");
    let mut retry_sandbox = CaptureContextSandbox::with_outputs(Vec::new());
    crash_recovered
        .step_with_modules_for_committed_context_after_product_validation_intent(
            &mut retry_sandbox,
            &context,
        )
        .expect("resume after crash");
    assert!(
        retry_sandbox.requests.is_empty(),
        "retry must not call validator"
    );

    let recovered_durability = crash_recovered
        .journal()
        .events
        .iter()
        .filter(|event| {
            matches!(
                &event.body,
                WorldEventBody::Domain(DomainEvent::FactoryDurabilityChanged { .. })
            )
        })
        .count();
    assert_eq!(recovered_durability, checkpoint_durability);
    assert_eq!(
        crash_recovered
            .state()
            .factories
            .get("factory.recipe.validation-prologue")
            .expect("recovered factory")
            .durability_ppm,
        checkpoint_durability_ppm,
        "recovery must not depreciate the factory a second time"
    );
    assert_eq!(
        serde_json::to_vec(crash_recovered.journal()).expect("serialize recovered journal"),
        serde_json::to_vec(uninterrupted.journal()).expect("serialize control journal"),
        "crash and uninterrupted continuation event roots must match"
    );
    assert_eq!(
        serde_json::to_vec(crash_recovered.state()).expect("serialize recovered state"),
        serde_json::to_vec(uninterrupted.state()).expect("serialize control state"),
        "crash and uninterrupted continuation execution states must match"
    );
}

#[test]
fn schedule_recipe_module_failure_is_correlated_action_rejection() {
    let mut world = logistics_drone_module_recipe_world("factory.recipe.schedule-failure");
    world.submit_action(Action::ScheduleRecipeWithModule {
        requester_agent_id: "builder-a".to_string(),
        factory_id: "factory.recipe.schedule-failure".to_string(),
        recipe_id: "recipe.assembler.logistics_drone".to_string(),
        module_id: "m4.recipe.logistics_drone".to_string(),
        desired_batches: 1,
        deterministic_seed: 20260902,
    });
    let journal_start = world.journal().events.len();
    let mut sandbox = CaptureContextSandbox::with_outputs(Vec::new());
    world
        .step_with_modules(&mut sandbox)
        .expect("schedule module failure becomes durable rejection");
    assert_eq!(sandbox.requests.len(), 1);
    assert_eq!(world.pending_recipe_jobs_len(), 0);
    assert!(world.journal().events[journal_start..].iter().any(|event| {
        matches!(
            &event.body,
            WorldEventBody::Domain(DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied { notes },
            }) if *action_id > 0
                && notes.iter().any(|note| note.contains("economy module evaluation failed"))
        )
    }));
}

#[test]
fn schedule_recipe_module_failure_blocks_resets_stable_line_and_recovers() {
    let factory_id = "factory.recipe.schedule-failure-recovery";
    let recipe_id = "recipe.assembler.logistics_drone";
    let plan = RecipeExecutionPlan::accepted(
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
    );
    let mut world = logistics_drone_module_recipe_world(factory_id);

    // Establish a non-zero stable-line candidate through the normal reducer
    // before exercising the module failure path.
    world.submit_action(Action::ScheduleRecipe {
        requester_agent_id: "builder-a".to_string(),
        factory_id: factory_id.to_string(),
        recipe_id: recipe_id.to_string(),
        plan: plan.clone(),
        logistics_route_ids: Vec::new(),
        logistics_path_ids: Vec::new(),
    });
    world.step().expect("seed stable-line recipe");
    world.step().expect("complete stable-line recipe");
    let stable_factory = world
        .state()
        .factories
        .get(factory_id)
        .expect("factory after stable-line recipe");
    assert_eq!(stable_factory.production.same_recipe_repeat_count, 1);
    assert!(
        stable_factory
            .production
            .last_completed_canonical_snapshot
            .is_some()
    );

    world.submit_action(Action::ScheduleRecipeWithModule {
        requester_agent_id: "builder-a".to_string(),
        factory_id: factory_id.to_string(),
        recipe_id: recipe_id.to_string(),
        module_id: "m4.recipe.logistics_drone".to_string(),
        desired_batches: 1,
        deterministic_seed: 20260902,
    });
    let journal_start = world.journal().events.len();
    let mut sandbox = CaptureContextSandbox::with_outputs(Vec::new());
    world
        .step_with_modules(&mut sandbox)
        .expect("module failure becomes durable blocker");
    assert_eq!(sandbox.requests.len(), 1);
    assert_eq!(world.pending_recipe_jobs_len(), 0);

    let action_id = world.journal().events[journal_start..]
        .iter()
        .find_map(|event| match &event.body {
            WorldEventBody::Domain(DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied { notes },
            }) if notes
                .iter()
                .any(|note| note.contains("economy module evaluation failed")) =>
            {
                Some(*action_id)
            }
            _ => None,
        })
        .expect("module failure action rejection");
    let blocker_event = world.journal().events[journal_start..]
        .iter()
        .find(|event| {
            matches!(
                &event.body,
                WorldEventBody::Domain(DomainEvent::FactoryProductionBlocked {
                    action_id: blocked_action_id,
                    factory_id: blocked_factory,
                    recipe_id: blocked_recipe,
                    blocker_kind,
                    blocker_detail,
                    ..
                }) if *blocked_action_id == action_id
                    && blocked_factory == factory_id
                    && blocked_recipe == recipe_id
                    && blocker_kind == "module_failure"
                    && blocker_detail.contains("economy module evaluation failed")
            )
        })
        .expect("correlated module-failure blocker");
    assert_eq!(
        blocker_event.caused_by,
        Some(CausedBy::Action(action_id)),
        "blocker is causally correlated to the rejected action"
    );

    let blocked_factory = world
        .state()
        .factories
        .get(factory_id)
        .expect("factory after module failure blocker");
    assert_eq!(
        blocked_factory.production.status,
        FactoryProductionStatus::Blocked
    );
    assert_eq!(blocked_factory.production.active_jobs, 0);
    assert_eq!(blocked_factory.production.same_recipe_repeat_count, 0);
    assert!(
        blocked_factory
            .production
            .last_completed_recipe_id
            .is_none()
    );
    assert!(
        blocked_factory
            .production
            .last_completed_canonical_snapshot
            .is_none()
    );
    assert_eq!(
        blocked_factory.production.current_blocker_kind.as_deref(),
        Some("module_failure")
    );
    assert!(
        blocked_factory
            .production
            .current_blocker_detail
            .as_deref()
            .is_some_and(|detail| detail.contains("economy module evaluation failed"))
    );

    // Restore the input ledger and use the direct scheduler as the executable
    // recovery/recheck path. It must resume the blocked factory and create a
    // fresh pending job after the reset.
    for (kind, amount) in [("motor_mk1", 2), ("control_chip", 1), ("chassis_plate", 1)] {
        world
            .set_ledger_material_balance(MaterialLedgerId::site("site-1"), kind, amount)
            .expect("seed recovery input");
    }
    world.submit_action(Action::ScheduleRecipe {
        requester_agent_id: "builder-a".to_string(),
        factory_id: factory_id.to_string(),
        recipe_id: recipe_id.to_string(),
        plan,
        logistics_route_ids: Vec::new(),
        logistics_path_ids: Vec::new(),
    });
    let recovery_journal_start = world.journal().events.len();
    world
        .step()
        .expect("direct schedule recovers blocked factory");
    assert!(
        world.journal().events[recovery_journal_start..]
            .iter()
            .any(|event| {
                matches!(
                    &event.body,
                    WorldEventBody::Domain(DomainEvent::FactoryProductionResumed {
                        factory_id: resumed_factory,
                        recipe_id: resumed_recipe,
                        previous_blocker_kind,
                        ..
                    }) if resumed_factory == factory_id
                        && resumed_recipe == recipe_id
                        && previous_blocker_kind.as_deref() == Some("module_failure")
                )
            })
    );
    let recovered_factory = world
        .state()
        .factories
        .get(factory_id)
        .expect("factory after recovery schedule");
    assert_eq!(
        recovered_factory.production.status,
        FactoryProductionStatus::Running
    );
    assert_eq!(recovered_factory.production.active_jobs, 1);
    assert!(recovered_factory.production.current_blocker_kind.is_none());
}

#[test]
fn product_validation_failure_disposition_survives_non_empty_snapshot_roundtrip() {
    let world = settled_product_validation_rejection_world("factory.receipt.snapshot");
    let expected = world
        .state()
        .factory_production_failure_dispositions
        .clone();
    let expected_validation_receipts = world.state().product_validation_receipts.clone();
    assert!(!expected.is_empty());
    assert!(!expected_validation_receipts.is_empty());

    let restored = World::from_snapshot(world.snapshot(), world.journal().clone())
        .expect("restore product-validation disposition snapshot");
    assert_eq!(
        restored.state().factory_production_failure_dispositions,
        expected,
        "non-empty failure disposition must survive snapshot replay"
    );
    assert_eq!(
        restored.state().product_validation_receipts,
        expected_validation_receipts,
        "product validation receipt must survive snapshot replay"
    );
}

#[test]
fn product_validation_failure_disposition_exact_replay_is_idempotent_and_byte_stable() {
    let world = settled_product_validation_rejection_world("factory.receipt.replay");
    let blocker = product_validation_blocker_event(&world);
    let mut replay = world.state().clone();
    let before = serde_json::to_vec(&replay).expect("serialize state before exact replay");

    replay
        .apply_domain_event(&blocker, replay.time)
        .expect("exact product-validation blocker replay");

    assert_eq!(
        serde_json::to_vec(&replay).expect("serialize state after exact replay"),
        before,
        "exact same-ID disposition replay must be byte-stable"
    );
}

#[test]
fn product_validation_failure_disposition_conflicting_same_id_rejects_without_mutation() {
    let world = settled_product_validation_rejection_world("factory.receipt.conflict");
    let mut blocker = product_validation_blocker_event(&world);
    if let DomainEvent::FactoryProductionBlocked { blocker_detail, .. } = &mut blocker {
        blocker_detail.push_str(" (conflict)");
    }

    let mut replay = world.state().clone();
    let before = serde_json::to_vec(&replay).expect("serialize state before conflicting replay");
    let result = replay.apply_domain_event(&blocker, replay.time);
    assert!(
        matches!(result, Err(WorldError::ResourceBalanceInvalid { .. })),
        "conflicting same-ID disposition must fail closed: {result:?}"
    );
    assert_eq!(
        serde_json::to_vec(&replay).expect("serialize state after conflicting replay"),
        before,
        "conflicting same-ID disposition must not mutate state"
    );
}
