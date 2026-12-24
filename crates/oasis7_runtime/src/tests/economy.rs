use super::pos;
use crate::{
    Action, CapabilityGrant, DomainEvent, MaterialLedgerId, ModuleAbiContract, ModuleActivation,
    ModuleChangeSet, ModuleKind, ModuleLimits, ModuleManifest, ModuleRole, PolicySet,
    ProposalDecision, RejectReason, World, WorldEventBody, util,
};
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_agent_api::{
    FactoryBuildDecision, MaterialStack, ProductValidationDecision, RecipeExecutionPlan,
};
use oasis7_wasm_abi::{ModuleEmit, ModuleOutput};
use oasis7_wasm_executor::FixedSandbox;
use serde_json::json;

#[path = "economy_module_validation_tests.rs"]
mod module_validation_tests;

#[path = "economy_test_support.rs"]
pub(super) mod test_support;
pub(super) use test_support::{authorize_factory_build, bind_factory_build_module, factory_spec};

pub(super) fn activate_pure_module(world: &mut World, module_id: &str, wasm_seed: &[u8]) {
    world.set_policy(PolicySet::allow_all());
    world.add_capability(CapabilityGrant::allow_all("cap.economy"));

    let wasm_hash = util::sha256_hex(wasm_seed);
    world
        .register_module_artifact(wasm_hash.clone(), wasm_seed)
        .expect("register module artifact");

    let manifest = ModuleManifest {
        module_id: module_id.to_string(),
        name: format!("module-{module_id}"),
        version: "0.1.0".to_string(),
        kind: ModuleKind::Pure,
        role: ModuleRole::Domain,
        wasm_hash: wasm_hash.clone(),
        interface_version: "wasm-1".to_string(),
        abi_contract: ModuleAbiContract::default(),
        exports: vec!["call".to_string()],
        subscriptions: Vec::new(),
        required_caps: Vec::new(),
        artifact_identity: Some(super::signed_test_artifact_identity(wasm_hash.as_str())),
        limits: ModuleLimits {
            max_mem_bytes: 1024 * 1024,
            max_gas: 1_000_000,
            max_call_rate: 1024,
            max_output_bytes: 1024 * 1024,
            max_effects: 0,
            max_emits: 8,
        },
    };

    let changes = ModuleChangeSet {
        register: vec![manifest.clone()],
        activate: vec![ModuleActivation {
            module_id: manifest.module_id.clone(),
            version: manifest.version.clone(),
        }],
        ..ModuleChangeSet::default()
    };

    let mut content = serde_json::Map::new();
    content.insert(
        "module_changes".to_string(),
        serde_json::to_value(changes).expect("serialize module changes"),
    );
    let proposal_id = world
        .propose_manifest_update(
            crate::Manifest {
                version: 2,
                content: serde_json::Value::Object(content),
            },
            "tester",
        )
        .expect("propose module activation");
    world
        .shadow_proposal(proposal_id)
        .expect("shadow module proposal");
    world
        .approve_proposal(proposal_id, "tester", ProposalDecision::Approve)
        .expect("approve module proposal");
    world
        .apply_proposal(proposal_id)
        .expect("apply module proposal");
}

#[test]
fn build_factory_consumes_materials_and_completes_after_delay() {
    let mut world = World::new();
    world.submit_action(Action::RegisterAgent {
        agent_id: "builder-a".to_string(),
        pos: pos(0, 0),
    });
    world.step().expect("register agent");

    world
        .set_ledger_material_balance(MaterialLedgerId::agent("builder-a"), "steel_plate", 20)
        .expect("seed builder steel");
    world
        .set_ledger_material_balance(MaterialLedgerId::agent("builder-a"), "circuit_board", 4)
        .expect("seed builder circuits");
    authorize_factory_build(&mut world, "builder-a", "site-1", "factory.alpha");

    world.submit_action(Action::BuildFactory {
        builder_agent_id: "builder-a".to_string(),
        site_id: "site-1".to_string(),
        spec: factory_spec("factory.alpha", 2, 1),
    });

    world.step().expect("start factory build");
    assert_eq!(world.pending_factory_builds_len(), 1);
    assert!(!world.has_factory("factory.alpha"));
    assert_eq!(
        world.ledger_material_balance(&MaterialLedgerId::agent("builder-a"), "steel_plate"),
        10
    );
    assert_eq!(
        world.ledger_material_balance(&MaterialLedgerId::agent("builder-a"), "circuit_board"),
        2
    );

    let started = world
        .journal()
        .events
        .last()
        .expect("factory build started event");
    match &started.body {
        WorldEventBody::Domain(DomainEvent::FactoryBuildStarted { spec, .. }) => {
            assert_eq!(spec.factory_id, "factory.alpha")
        }
        other => panic!("expected FactoryBuildStarted, got {other:?}"),
    }

    world.step().expect("tick without completion");
    assert_eq!(world.pending_factory_builds_len(), 1);
    assert!(!world.has_factory("factory.alpha"));

    let snapshot_before_prepare = world.snapshot();
    let journal_before_prepare = world.journal().clone();
    let prepared =
        world.prepared_due_economy_event_bodies_for_test(world.state().time.saturating_add(1));
    assert_eq!(world.snapshot(), snapshot_before_prepare);
    assert_eq!(world.journal(), &journal_before_prepare);
    assert!(matches!(
        prepared.as_slice(),
        [WorldEventBody::Domain(DomainEvent::FactoryBuilt { spec, .. })]
            if spec.factory_id == "factory.alpha"
    ));

    world.step().expect("complete factory build");
    assert_eq!(world.pending_factory_builds_len(), 0);
    assert!(world.has_factory("factory.alpha"));

    let completed = world.journal().events.last().expect("factory built event");
    match &completed.body {
        WorldEventBody::Domain(DomainEvent::FactoryBuilt { spec, .. }) => {
            assert_eq!(spec.factory_id, "factory.alpha")
        }
        other => panic!("expected FactoryBuilt, got {other:?}"),
    }
}

#[test]
fn build_factory_prefers_builder_material_ledger_when_available() {
    let mut world = World::new();
    world.submit_action(Action::RegisterAgent {
        agent_id: "builder-a".to_string(),
        pos: pos(0, 0),
    });
    world.step().expect("register agent");

    world
        .set_ledger_material_balance(MaterialLedgerId::agent("builder-a"), "steel_plate", 12)
        .expect("seed builder steel");
    world
        .set_ledger_material_balance(MaterialLedgerId::agent("builder-a"), "circuit_board", 3)
        .expect("seed builder circuits");
    world
        .set_material_balance("steel_plate", 100)
        .expect("seed world steel");
    world
        .set_material_balance("circuit_board", 100)
        .expect("seed world circuits");
    authorize_factory_build(&mut world, "builder-a", "site-1", "factory.ledger");

    world.submit_action(Action::BuildFactory {
        builder_agent_id: "builder-a".to_string(),
        site_id: "site-1".to_string(),
        spec: factory_spec("factory.ledger", 1, 1),
    });
    world.step().expect("start build");

    assert_eq!(
        world.ledger_material_balance(&MaterialLedgerId::agent("builder-a"), "steel_plate"),
        2
    );
    assert_eq!(
        world.ledger_material_balance(&MaterialLedgerId::agent("builder-a"), "circuit_board"),
        1
    );
    assert_eq!(world.material_balance("steel_plate"), 100);
    assert_eq!(world.material_balance("circuit_board"), 100);
}

#[test]
fn build_factory_does_not_fallback_to_world_material_ledger_when_builder_ledger_is_empty() {
    let mut world = World::new();
    world.submit_action(Action::RegisterAgent {
        agent_id: "builder-a".to_string(),
        pos: pos(0, 0),
    });
    world.step().expect("register agent");

    let builder_ledger = MaterialLedgerId::agent("builder-a");
    world
        .set_ledger_material_balance(builder_ledger.clone(), "steel_plate", 0)
        .expect("drain builder steel");
    world
        .set_ledger_material_balance(builder_ledger, "circuit_board", 0)
        .expect("drain builder circuits");
    world
        .set_material_balance("steel_plate", 100)
        .expect("seed world steel fallback");
    world
        .set_material_balance("circuit_board", 100)
        .expect("seed world circuits fallback");
    authorize_factory_build(
        &mut world,
        "builder-a",
        "site-1",
        "factory.no-world-fallback",
    );

    world.submit_action(Action::BuildFactory {
        builder_agent_id: "builder-a".to_string(),
        site_id: "site-1".to_string(),
        spec: factory_spec("factory.no-world-fallback", 1, 1),
    });
    world
        .step()
        .expect("reject build without builder materials");

    assert_eq!(
        world.pending_factory_builds_len(),
        0,
        "global materials must not make a build schedulable when the builder ledger is empty"
    );
    assert!(!world.has_factory("factory.no-world-fallback"));
    assert_eq!(world.material_balance("steel_plate"), 100);
    assert_eq!(world.material_balance("circuit_board"), 100);
    assert_eq!(
        world.ledger_material_balance(&MaterialLedgerId::agent("builder-a"), "steel_plate"),
        0
    );
    assert_eq!(
        world.ledger_material_balance(&MaterialLedgerId::agent("builder-a"), "circuit_board"),
        0
    );

    let rejected = world.journal().events.last().expect("rejection event");
    match &rejected.body {
        WorldEventBody::Domain(DomainEvent::ActionRejected { reason, .. }) => match reason {
            RejectReason::InsufficientMaterial {
                material_kind,
                requested,
                available,
            } => {
                assert_eq!(material_kind, "circuit_board");
                assert_eq!(*requested, 2);
                assert_eq!(*available, 0);
            }
            other => panic!("expected InsufficientMaterial reject reason, got {other:?}"),
        },
        other => panic!("expected ActionRejected, got {other:?}"),
    }
}

#[test]
fn schedule_recipe_consumes_inputs_and_power_then_produces_outputs() {
    let mut world = World::new();
    world.submit_action(Action::RegisterAgent {
        agent_id: "builder-a".to_string(),
        pos: pos(0, 0),
    });
    world.step().expect("register agent");

    world
        .set_ledger_material_balance(MaterialLedgerId::agent("builder-a"), "steel_plate", 11)
        .expect("seed builder build steel");
    world
        .set_ledger_material_balance(MaterialLedgerId::agent("builder-a"), "circuit_board", 2)
        .expect("seed builder build circuits");
    authorize_factory_build(&mut world, "builder-a", "site-1", "factory.recipe");

    world.submit_action(Action::BuildFactory {
        builder_agent_id: "builder-a".to_string(),
        site_id: "site-1".to_string(),
        spec: factory_spec("factory.recipe", 1, 1),
    });
    world.step().expect("start factory build");
    world.step().expect("factory ready");
    assert!(world.has_factory("factory.recipe"));

    world
        .set_ledger_material_balance(MaterialLedgerId::site("site-1"), "iron_ingot", 6)
        .expect("seed site recipe input");
    world
        .set_agent_resource_balance("builder-a", ResourceKind::Electricity, 20)
        .expect("seed builder electricity");
    world.set_resource_balance(ResourceKind::Electricity, 20);

    let plan = RecipeExecutionPlan::accepted(
        2,
        vec![MaterialStack::new("iron_ingot", 6)],
        vec![MaterialStack::new("motor_mk1", 2)],
        vec![MaterialStack::new("metal_scrap", 1)],
        7,
        1,
    );

    world.submit_action(Action::ScheduleRecipe {
        requester_agent_id: "builder-a".to_string(),
        factory_id: "factory.recipe".to_string(),
        recipe_id: "recipe.motor.mk1".to_string(),
        plan,
        logistics_route_ids: Vec::new(),
        logistics_path_ids: Vec::new(),
    });

    world.step().expect("start recipe");
    assert_eq!(world.pending_recipe_jobs_len(), 1);
    assert_eq!(
        world.ledger_material_balance(&MaterialLedgerId::site("site-1"), "iron_ingot"),
        0
    );
    assert_eq!(
        world
            .agent_resource_balance("builder-a", ResourceKind::Electricity)
            .expect("builder electricity"),
        13
    );
    assert_eq!(world.resource_balance(ResourceKind::Electricity), 20);

    let started = world.journal().events.last().expect("recipe started event");
    match &started.body {
        WorldEventBody::Domain(DomainEvent::RecipeStarted { recipe_id, .. }) => {
            assert_eq!(recipe_id, "recipe.motor.mk1")
        }
        other => panic!("expected RecipeStarted, got {other:?}"),
    }

    for _ in 0..4 {
        if world.pending_recipe_jobs_len() == 0 {
            break;
        }
        world.step().expect("advance recipe toward completion");
    }
    assert_eq!(world.pending_recipe_jobs_len(), 0);
    assert_eq!(
        world.ledger_material_balance(&MaterialLedgerId::site("site-1"), "motor_mk1"),
        2
    );
    assert_eq!(
        world.ledger_material_balance(&MaterialLedgerId::site("site-1"), "metal_scrap"),
        1
    );

    let completed = world
        .journal()
        .events
        .last()
        .expect("recipe completed event");
    match &completed.body {
        WorldEventBody::Domain(DomainEvent::RecipeCompleted { recipe_id, .. }) => {
            assert_eq!(recipe_id, "recipe.motor.mk1")
        }
        other => panic!("expected RecipeCompleted, got {other:?}"),
    }
}

#[test]
fn schedule_recipe_rejects_invalid_byproduct_before_any_resource_sink() {
    let mut world = World::new();
    world.submit_action(Action::RegisterAgent {
        agent_id: "builder-a".to_string(),
        pos: pos(0, 0),
    });
    world.step().expect("register agent");

    world
        .set_ledger_material_balance(MaterialLedgerId::agent("builder-a"), "steel_plate", 11)
        .expect("seed builder build steel");
    world
        .set_ledger_material_balance(MaterialLedgerId::agent("builder-a"), "circuit_board", 2)
        .expect("seed builder build circuits");
    authorize_factory_build(&mut world, "builder-a", "site-1", "factory.invalid.bundle");
    world.submit_action(Action::BuildFactory {
        builder_agent_id: "builder-a".to_string(),
        site_id: "site-1".to_string(),
        spec: factory_spec("factory.invalid.bundle", 1, 1),
    });
    world.step().expect("start factory build");
    world.step().expect("factory ready");

    world
        .set_ledger_material_balance(MaterialLedgerId::site("site-1"), "iron_ingot", 1)
        .expect("seed site recipe input");
    world
        .set_agent_resource_balance("builder-a", ResourceKind::Electricity, 5)
        .expect("seed builder recipe power");
    let journal_before = world.journal().events.len();

    world.submit_action(Action::ScheduleRecipe {
        requester_agent_id: "builder-a".to_string(),
        factory_id: "factory.invalid.bundle".to_string(),
        recipe_id: "recipe.invalid.bundle".to_string(),
        plan: RecipeExecutionPlan::accepted(
            1,
            vec![MaterialStack::new("iron_ingot", 1)],
            vec![MaterialStack::new("motor_mk1", 1)],
            vec![MaterialStack::new("metal_scrap", -1)],
            1,
            1,
        ),
        logistics_route_ids: Vec::new(),
        logistics_path_ids: Vec::new(),
    });
    world.step().expect("reject invalid output bundle");

    assert!(
        world.journal().events[journal_before..]
            .iter()
            .any(|event| {
                matches!(
                    &event.body,
                    WorldEventBody::Domain(DomainEvent::ActionRejected {
                        reason: RejectReason::RuleDenied { notes },
                        ..
                    }) if notes.iter().any(|note| note.contains("byproduct"))
                )
            })
    );
    assert_eq!(world.pending_recipe_jobs_len(), 0);
    assert_eq!(
        world.ledger_material_balance(&MaterialLedgerId::site("site-1"), "iron_ingot"),
        1
    );
    assert_eq!(
        world
            .agent_resource_balance("builder-a", ResourceKind::Electricity)
            .expect("builder recipe power"),
        5
    );
    assert_eq!(
        world.ledger_material_balance(&MaterialLedgerId::site("site-1"), "motor_mk1"),
        0
    );
    assert_eq!(
        world.ledger_material_balance(&MaterialLedgerId::site("site-1"), "metal_scrap"),
        0
    );
}

#[test]
fn schedule_recipe_reads_and_writes_site_material_ledger() {
    let mut world = World::new();
    world.submit_action(Action::RegisterAgent {
        agent_id: "builder-a".to_string(),
        pos: pos(0, 0),
    });
    world.step().expect("register agent");

    world
        .set_ledger_material_balance(MaterialLedgerId::agent("builder-a"), "steel_plate", 20)
        .expect("seed builder steel");
    world
        .set_ledger_material_balance(MaterialLedgerId::agent("builder-a"), "circuit_board", 4)
        .expect("seed builder circuits");
    authorize_factory_build(
        &mut world,
        "builder-a",
        "site-ledger",
        "factory.site.ledger",
    );

    world.submit_action(Action::BuildFactory {
        builder_agent_id: "builder-a".to_string(),
        site_id: "site-ledger".to_string(),
        spec: factory_spec("factory.site.ledger", 1, 1),
    });
    world.step().expect("start factory build");
    world.step().expect("factory ready");
    assert!(world.has_factory("factory.site.ledger"));

    world
        .set_ledger_material_balance(MaterialLedgerId::site("site-ledger"), "iron_ingot", 6)
        .expect("seed site iron");
    world
        .set_agent_resource_balance("builder-a", ResourceKind::Electricity, 20)
        .expect("seed builder electricity");
    world.set_resource_balance(ResourceKind::Electricity, 20);

    let plan = RecipeExecutionPlan::accepted(
        2,
        vec![MaterialStack::new("iron_ingot", 6)],
        vec![MaterialStack::new("motor_mk1", 2)],
        vec![MaterialStack::new("metal_scrap", 1)],
        7,
        1,
    );
    world.submit_action(Action::ScheduleRecipe {
        requester_agent_id: "builder-a".to_string(),
        factory_id: "factory.site.ledger".to_string(),
        recipe_id: "recipe.site.ledger".to_string(),
        plan,
        logistics_route_ids: Vec::new(),
        logistics_path_ids: Vec::new(),
    });

    world.step().expect("start recipe");
    assert_eq!(
        world.ledger_material_balance(&MaterialLedgerId::site("site-ledger"), "iron_ingot"),
        0
    );
    world.step().expect("complete recipe");
    assert_eq!(
        world.ledger_material_balance(&MaterialLedgerId::site("site-ledger"), "motor_mk1"),
        2
    );
    assert_eq!(
        world.ledger_material_balance(&MaterialLedgerId::site("site-ledger"), "metal_scrap"),
        1
    );
}

#[test]
fn transfer_material_distance_zero_moves_immediately() {
    let mut world = World::new();
    world.submit_action(Action::RegisterAgent {
        agent_id: "operator-a".to_string(),
        pos: pos(0, 0),
    });
    world.step().expect("register operator");

    world
        .set_ledger_material_balance(MaterialLedgerId::site("site-a"), "iron_ingot", 20)
        .expect("seed source");
    let transfer_id = world.submit_action(Action::TransferMaterial {
        requester_agent_id: "operator-a".to_string(),
        from_ledger: MaterialLedgerId::site("site-a"),
        to_ledger: MaterialLedgerId::site("site-b"),
        kind: "iron_ingot".to_string(),
        amount: 8,
        distance_km: 0,
        priority: None,
        route_id: None,
        route_ids: Vec::new(),
        auto_reroute: false,
    });
    world.step().expect("transfer material");

    assert_eq!(
        world.ledger_material_balance(&MaterialLedgerId::site("site-a"), "iron_ingot"),
        12
    );
    assert_eq!(
        world.ledger_material_balance(&MaterialLedgerId::site("site-b"), "iron_ingot"),
        8
    );
    assert_eq!(world.pending_material_transits_len(), 0);
    assert!(matches!(
        world
            .journal()
            .events
            .last()
            .expect("material transfer event")
            .body,
        WorldEventBody::Domain(DomainEvent::MaterialTransferred {
            transfer_id: Some(event_transfer_id),
            ..
        }) if event_transfer_id == transfer_id
    ));
}

#[path = "economy_transfer_and_module_schedule_tests.rs"]
mod economy_transfer_and_module_schedule_tests;
