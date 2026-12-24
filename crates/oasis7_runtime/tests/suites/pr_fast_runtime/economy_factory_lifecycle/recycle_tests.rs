use super::*;

#[test]
fn schedule_recipe_rejects_when_builder_electricity_is_insufficient_even_if_world_has_power() {
    let mut world = World::new();
    register_builder(&mut world, "builder-a");
    build_factory_ready(
        &mut world,
        "builder-a",
        "site-owner-power-reject",
        factory_spec("factory.owner-power-reject", 1, 1, 1),
    );
    world
        .set_ledger_material_balance(
            MaterialLedgerId::site("site-owner-power-reject"),
            "iron_ingot",
            1,
        )
        .expect("seed recipe input");
    world
        .set_agent_resource_balance("builder-a", ResourceKind::Electricity, 0)
        .expect("clear builder electricity");
    world.set_resource_balance(ResourceKind::Electricity, 5);

    let recipe_ledger = MaterialLedgerId::site("site-owner-power-reject");
    let material_before = world.ledger_material_balance(&recipe_ledger, "iron_ingot");
    let journal_start = world.journal().events.len();
    world.submit_action(Action::ScheduleRecipe {
        requester_agent_id: "builder-a".to_string(),
        factory_id: "factory.owner-power-reject".to_string(),
        recipe_id: "recipe.owner-power-reject".to_string(),
        plan: RecipeExecutionPlan::accepted(
            1,
            vec![MaterialStack::new("iron_ingot", 1)],
            vec![MaterialStack::new("control_chip", 1)],
            Vec::new(),
            5,
            2,
        ),
        logistics_route_ids: Vec::new(),
        logistics_path_ids: Vec::new(),
    });
    world
        .step()
        .expect("insufficient owner electricity should be an action rejection");

    assert_eq!(world.pending_recipe_jobs_len(), 0);
    assert_eq!(
        world.ledger_material_balance(&recipe_ledger, "iron_ingot"),
        material_before
    );
    assert_eq!(
        world
            .agent_resource_balance("builder-a", ResourceKind::Electricity)
            .expect("builder electricity"),
        0
    );
    assert_eq!(world.resource_balance(ResourceKind::Electricity), 5);
    let rejection = world.journal().events[journal_start..]
        .iter()
        .find_map(|event| match &event.body {
            WorldEventBody::Domain(DomainEvent::ActionRejected { reason, .. }) => Some(reason),
            _ => None,
        })
        .expect("rejection event");
    match rejection {
        RejectReason::InsufficientResource {
            agent_id,
            kind: ResourceKind::Electricity,
            requested,
            available,
        } => {
            assert_eq!(agent_id, "builder-a");
            assert_eq!(requested, &5);
            assert_eq!(available, &0);
        }
        other => panic!("expected owner-power rejection, got {other:?}"),
    }
}

#[test]
fn recycle_factory_removes_factory_and_returns_materials() {
    let mut world = World::new();
    register_builder(&mut world, "builder-a");
    build_factory_ready(
        &mut world,
        "builder-a",
        "site-1",
        factory_spec("factory.alpha", 1, 1, 1),
    );
    world.step().expect("depreciate once");

    world.submit_action(Action::RecycleFactory {
        operator_agent_id: "builder-a".to_string(),
        factory_id: "factory.alpha".to_string(),
    });
    world.step().expect("recycle factory");

    assert!(!world.has_factory("factory.alpha"));
    let site_ledger = MaterialLedgerId::site("site-1");
    assert!(world.ledger_material_balance(&site_ledger, "steel_plate") > 0);
    assert!(world.ledger_material_balance(&site_ledger, "circuit_board") > 0);

    let last = world.journal().events.last().expect("recycle event");
    match &last.body {
        WorldEventBody::Domain(DomainEvent::FactoryRecycled {
            factory_id,
            recovered,
            ..
        }) => {
            assert_eq!(factory_id, "factory.alpha");
            assert!(!recovered.is_empty());
        }
        other => panic!("expected FactoryRecycled, got {other:?}"),
    }
}

#[test]
fn industrial_integrity_factory_recycled_wrong_operator_is_byte_stable_rejection() {
    let mut world = World::new();
    register_builder(&mut world, "builder-a");
    build_factory_ready(
        &mut world,
        "builder-a",
        "site-recycle-owner",
        factory_spec("factory.recycle-owner", 1, 1, 1),
    );

    let mut replay = world.state().clone();
    let before = serde_json::to_vec(&replay).expect("serialize state before wrong recycle");
    let event = DomainEvent::FactoryRecycled {
        operator_agent_id: "operator-not-builder".to_string(),
        factory_id: "factory.recycle-owner".to_string(),
        recycle_ledger: MaterialLedgerId::site("site-recycle-owner"),
        recovered: vec![MaterialStack::new("steel_plate", 1)],
        durability_ppm: 1_000_000,
    };

    let result = replay.apply_domain_event(&event, replay.time);
    assert!(
        matches!(result, Err(WorldError::ResourceBalanceInvalid { .. })),
        "recycle by a non-builder must fail closed: {result:?}"
    );
    assert_eq!(
        serde_json::to_vec(&replay).expect("serialize state after wrong recycle"),
        before,
        "wrong-operator recycle must not remove the factory or recover materials"
    );
}

#[test]
fn industrial_integrity_duplicate_factory_recycle_is_noop_without_recovery_duplication() {
    let mut world = World::new();
    register_builder(&mut world, "builder-a");
    build_factory_ready(
        &mut world,
        "builder-a",
        "site-1",
        factory_spec("factory.recycle-replay", 1, 1, 1),
    );
    world.submit_action(Action::RecycleFactory {
        operator_agent_id: "builder-a".to_string(),
        factory_id: "factory.recycle-replay".to_string(),
    });
    world.step().expect("recycle factory for replay test");

    let recycled = world
        .journal()
        .events
        .iter()
        .rev()
        .find_map(|event| match &event.body {
            WorldEventBody::Domain(event @ DomainEvent::FactoryRecycled { .. }) => {
                Some(event.clone())
            }
            _ => None,
        })
        .expect("factory recycle event");
    let mut replay = world.state().clone();
    let before = serde_json::to_vec(&replay).expect("serialize state before recycle replay");

    replay
        .apply_domain_event(&recycled, replay.time)
        .expect("duplicate factory recycle should be idempotent");
    assert!(
        serde_json::to_vec(&replay).expect("serialize state after recycle replay") == before,
        "duplicate factory recycle must not duplicate recovered materials or progress"
    );
}

#[test]
fn industrial_integrity_retired_factory_id_rejects_same_id_rebuild_before_sink() {
    let mut world = World::new();
    register_builder(&mut world, "builder-a");
    let spec = factory_spec("factory.retired", 1, 1, 1);
    build_factory_ready(&mut world, "builder-a", "site-1", spec.clone());

    world.submit_action(Action::RecycleFactory {
        operator_agent_id: "builder-a".to_string(),
        factory_id: spec.factory_id.clone(),
    });
    world.step().expect("recycle factory");
    assert!(!world.has_factory(spec.factory_id.as_str()));

    let steel_before = world.material_balance("steel_plate");
    let circuits_before = world.material_balance("circuit_board");
    let journal_start = world.journal().events.len();
    world.submit_action(Action::BuildFactory {
        builder_agent_id: "builder-a".to_string(),
        site_id: "site-1".to_string(),
        spec,
    });
    world
        .step()
        .expect("same-id rebuild should produce an explicit rejection");

    assert_eq!(world.material_balance("steel_plate"), steel_before);
    assert_eq!(world.material_balance("circuit_board"), circuits_before);
    assert_eq!(world.pending_factory_builds_len(), 0);
    assert!(world.journal().events[journal_start..].iter().any(|event| {
        matches!(
            &event.body,
            WorldEventBody::Domain(DomainEvent::ActionRejected {
                reason: RejectReason::RuleDenied { notes },
                ..
            }) if notes.iter().any(|note| note.contains("retired") || note.contains("factory"))
        )
    }));
    assert!(
        !world.journal().events[journal_start..].iter().any(|event| {
            matches!(
                &event.body,
                WorldEventBody::Domain(DomainEvent::FactoryBuildStarted { .. })
            )
        })
    );
}

#[test]
fn industrial_integrity_retired_factory_id_rejects_stale_factory_built_replay() {
    let mut world = World::new();
    register_builder(&mut world, "builder-a");
    let spec = factory_spec("factory.retired.replay", 1, 1, 1);
    build_factory_ready(&mut world, "builder-a", "site-1", spec);
    let stale_built = world
        .journal()
        .events
        .iter()
        .find_map(|event| match &event.body {
            WorldEventBody::Domain(event @ DomainEvent::FactoryBuilt { .. }) => Some(event.clone()),
            _ => None,
        })
        .expect("original factory-built event");

    world.submit_action(Action::RecycleFactory {
        operator_agent_id: "builder-a".to_string(),
        factory_id: "factory.retired.replay".to_string(),
    });
    world.step().expect("recycle factory");
    assert!(!world.has_factory("factory.retired.replay"));

    let mut replay = world.state().clone();
    let before = serde_json::to_vec(&replay).expect("serialize state before stale build replay");
    let result = replay.apply_domain_event(&stale_built, replay.time);
    assert!(
        matches!(result, Err(WorldError::ResourceBalanceInvalid { .. })),
        "stale FactoryBuilt must fail closed: {result:?}"
    );
    assert!(
        serde_json::to_vec(&replay).expect("serialize state after stale build replay") == before,
        "stale FactoryBuilt must not mutate retired state"
    );
    assert!(!replay.factories.contains_key("factory.retired.replay"));
}

#[test]
fn industrial_integrity_unknown_factory_built_fails_without_state_mutation() {
    let mut world = World::new();
    register_builder(&mut world, "builder-a");

    let unknown_built = DomainEvent::FactoryBuilt {
        job_id: 9_999,
        builder_agent_id: "builder-a".to_string(),
        site_id: "site-unknown".to_string(),
        spec: factory_spec("factory.unknown-built", 1, 1, 1),
    };
    let mut replay = world.state().clone();
    let before = serde_json::to_vec(&replay).expect("serialize state before unknown build");

    let result = replay.apply_domain_event(&unknown_built, replay.time);
    assert!(
        matches!(result, Err(WorldError::ResourceBalanceInvalid { .. })),
        "unknown FactoryBuilt must fail closed: {result:?}"
    );
    assert_eq!(
        serde_json::to_vec(&replay).expect("serialize state after unknown build"),
        before,
        "unknown FactoryBuilt must not mutate state"
    );
}

#[test]
fn industrial_integrity_retired_factory_id_keeps_old_recycle_replay_byte_stable() {
    let mut world = World::new();
    register_builder(&mut world, "builder-a");
    let spec = factory_spec("factory.retired.recycle-replay", 1, 1, 1);
    build_factory_ready(&mut world, "builder-a", "site-1", spec);
    let replacement = world
        .state()
        .factories
        .get("factory.retired.recycle-replay")
        .cloned()
        .expect("factory before recycle");

    world.submit_action(Action::RecycleFactory {
        operator_agent_id: "builder-a".to_string(),
        factory_id: "factory.retired.recycle-replay".to_string(),
    });
    world.step().expect("recycle factory");
    let recycled = world
        .journal()
        .events
        .iter()
        .rev()
        .find_map(|event| match &event.body {
            WorldEventBody::Domain(event @ DomainEvent::FactoryRecycled { .. }) => {
                Some(event.clone())
            }
            _ => None,
        })
        .expect("factory recycle event");

    // Simulate a stale same-ID replacement in the replay target.  A retired
    // identity must prevent the old recycle disposition from deleting it.
    let mut replay = world.state().clone();
    replay
        .factories
        .insert(replacement.factory_id.clone(), replacement);
    let before = serde_json::to_vec(&replay).expect("serialize state before old recycle replay");
    replay
        .apply_domain_event(&recycled, replay.time)
        .expect("old recycle replay should be idempotent");
    assert!(
        serde_json::to_vec(&replay).expect("serialize state after old recycle replay") == before,
        "old FactoryRecycled replay must not mutate a retired identity"
    );
    assert!(
        replay
            .factories
            .contains_key("factory.retired.recycle-replay")
    );
}

#[test]
fn recycle_factory_rejects_when_recipe_job_is_active() {
    let mut world = World::new();
    register_builder(&mut world, "builder-a");
    build_factory_ready(
        &mut world,
        "builder-a",
        "site-1",
        factory_spec("factory.alpha", 1, 1, 1),
    );

    world
        .set_ledger_material_balance(MaterialLedgerId::site("site-1"), "iron_ingot", 1)
        .expect("seed recipe input");
    world
        .set_agent_resource_balance("builder-a", ResourceKind::Electricity, 10)
        .expect("seed builder electricity");
    world.set_resource_balance(ResourceKind::Electricity, 10);
    world.submit_action(Action::ScheduleRecipe {
        requester_agent_id: "builder-a".to_string(),
        factory_id: "factory.alpha".to_string(),
        recipe_id: "chip".to_string(),
        plan: RecipeExecutionPlan::accepted(
            1,
            vec![MaterialStack::new("iron_ingot", 1)],
            vec![MaterialStack::new("control_chip", 1)],
            Vec::new(),
            1,
            3,
        ),
        logistics_route_ids: Vec::new(),
        logistics_path_ids: Vec::new(),
    });
    world.step().expect("schedule recipe");
    assert_eq!(world.pending_recipe_jobs_len(), 1);

    world.submit_action(Action::RecycleFactory {
        operator_agent_id: "builder-a".to_string(),
        factory_id: "factory.alpha".to_string(),
    });
    world.step().expect("recycle attempt");

    assert!(world.has_factory("factory.alpha"));
    let last = world.journal().events.last().expect("recycle reject");
    match &last.body {
        WorldEventBody::Domain(DomainEvent::ActionRejected {
            reason: RejectReason::FactoryBusy { factory_id, .. },
            ..
        }) => assert_eq!(factory_id, "factory.alpha"),
        other => panic!("expected FactoryBusy rejection, got {other:?}"),
    }
}

#[test]
fn industrial_integrity_direct_factory_recycle_with_active_recipe_is_byte_stable_rejection() {
    let mut world = World::new();
    register_builder(&mut world, "builder-a");
    build_factory_ready(
        &mut world,
        "builder-a",
        "site-1",
        factory_spec("factory.active-wip", 1, 1, 1),
    );

    world
        .set_ledger_material_balance(MaterialLedgerId::site("site-1"), "iron_ingot", 1)
        .expect("seed recipe input");
    world
        .set_agent_resource_balance("builder-a", ResourceKind::Electricity, 10)
        .expect("seed builder electricity");
    world.set_resource_balance(ResourceKind::Electricity, 10);
    world.submit_action(Action::ScheduleRecipe {
        requester_agent_id: "builder-a".to_string(),
        factory_id: "factory.active-wip".to_string(),
        recipe_id: "recipe.active-wip".to_string(),
        plan: RecipeExecutionPlan::accepted(
            1,
            vec![MaterialStack::new("iron_ingot", 1)],
            vec![MaterialStack::new("control_chip", 1)],
            Vec::new(),
            1,
            3,
        ),
        logistics_route_ids: Vec::new(),
        logistics_path_ids: Vec::new(),
    });
    world.step().expect("start recipe with active WIP");
    assert_eq!(world.pending_recipe_jobs_len(), 1);
    assert_eq!(
        world.ledger_material_balance(&MaterialLedgerId::site("site-1"), "iron_ingot"),
        0
    );
    assert_eq!(
        world
            .agent_resource_balance("builder-a", ResourceKind::Electricity)
            .expect("builder exists"),
        9
    );

    let mut replay = world.state().clone();
    let pending_before = replay.pending_recipe_jobs.clone();
    let material_ledgers_before = replay.material_ledgers.clone();
    let agent_before = replay
        .agents
        .get("builder-a")
        .cloned()
        .expect("builder state");
    let factory_before = replay
        .factories
        .get("factory.active-wip")
        .cloned()
        .expect("active factory state");
    let before = serde_json::to_vec(&replay).expect("serialize state before active-WIP recycle");
    let event = DomainEvent::FactoryRecycled {
        operator_agent_id: "builder-a".to_string(),
        factory_id: "factory.active-wip".to_string(),
        recycle_ledger: MaterialLedgerId::site("site-1"),
        recovered: vec![MaterialStack::new("steel_plate", 1)],
        durability_ppm: 1_000_000,
    };

    let result = replay.apply_domain_event(&event, replay.time);
    assert!(
        matches!(result, Err(WorldError::ResourceBalanceInvalid { .. })),
        "direct recycle reducer event must reject a factory with active WIP: {result:?}"
    );
    assert_eq!(
        serde_json::to_vec(&replay).expect("serialize state after active-WIP recycle"),
        before,
        "rejected active-WIP recycle must be byte-stable"
    );
    assert_eq!(
        replay.pending_recipe_jobs, pending_before,
        "rejected active-WIP recycle must preserve the pending recipe job"
    );
    assert_eq!(
        replay.material_ledgers, material_ledgers_before,
        "rejected active-WIP recycle must preserve consumed material balances"
    );
    assert_eq!(
        replay.agents.get("builder-a"),
        Some(&agent_before),
        "rejected active-WIP recycle must preserve consumed electricity and activity state"
    );
    assert_eq!(
        replay.factories.get("factory.active-wip"),
        Some(&factory_before),
        "rejected active-WIP recycle must preserve the factory state"
    );
}
