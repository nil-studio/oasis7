use super::{pos, signed_test_artifact_identity};
use crate::{
    Action, AgentLocationAuthorityV1, CapabilityGrant, DomainEvent, FactoryConstructionPowerMode,
    FactoryConstructionPowerProfileV1, FactoryProfileV1, FactorySiteAuthorityV1, LocationAnchorV1,
    MaterialLedgerId, ModuleAbiContract, ModuleActivation, ModuleChangeSet, ModuleKind,
    ModuleLimits, ModuleManifest, ModuleRole, PolicySet, ProposalDecision, RejectReason, World,
    WorldEventBody, util,
};
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_agent_api::{
    FactoryBuildDecision, FactoryModuleSpec, MaterialStack, RecipeExecutionPlan,
};

fn factory_spec(factory_id: &str, build_time_ticks: u32, recipe_slots: u16) -> FactoryModuleSpec {
    FactoryModuleSpec {
        factory_id: factory_id.to_string(),
        display_name: "Test Factory".to_string(),
        tier: 1,
        tags: vec!["assembly".to_string()],
        build_cost: vec![
            MaterialStack::new("steel_plate", 10),
            MaterialStack::new("circuit_board", 2),
        ],
        build_time_ticks,
        base_power_draw: 5,
        recipe_slots,
        throughput_bps: 10_000,
        maintenance_per_tick: 1,
    }
}

fn authorize_factory_build(
    world: &mut World,
    builder_agent_id: &str,
    site_id: &str,
    factory_id: &str,
) {
    let location_id = format!("location-{site_id}");
    world
        .set_location_anchor(LocationAnchorV1 {
            location_id: location_id.clone(),
            active: true,
            authority_revision: 1,
            effective_at: 0,
        })
        .expect("install location anchor");
    world
        .set_agent_location_authority(AgentLocationAuthorityV1 {
            agent_id: builder_agent_id.to_string(),
            location_id: location_id.clone(),
            active: true,
            authority_revision: 1,
            effective_at: 0,
        })
        .expect("install builder location authority");
    world
        .set_factory_site_authority(FactorySiteAuthorityV1 {
            site_id: site_id.to_string(),
            location_id,
            owner_agent_id: builder_agent_id.to_string(),
            authorized_agent_ids: Vec::new(),
            chunk_ready: true,
            active: true,
            authority_revision: 1,
            registered_at: 0,
        })
        .expect("install factory site authority");
    world
        .set_factory_construction_power_profile(FactoryConstructionPowerProfileV1 {
            factory_id: factory_id.to_string(),
            factory_kind: "test".to_string(),
            source_module_id: None,
            electricity_amount: 10,
            mode: FactoryConstructionPowerMode::StartOnlySink,
            authority_revision: 1,
            active: true,
        })
        .expect("install construction power profile");
    world
        .upsert_factory_profile(FactoryProfileV1 {
            factory_id: factory_id.to_string(),
            tier: 1,
            recipe_slots: 1,
            tags: vec!["assembly".to_string()],
        })
        .expect("install factory capability profile");
    world
        .set_agent_resource_balance(builder_agent_id, ResourceKind::Electricity, 10)
        .expect("seed construction power");
}

fn bind_factory_build_module(world: &mut World, factory_id: &str, module_id: &str) {
    world
        .set_factory_construction_power_profile(FactoryConstructionPowerProfileV1 {
            factory_id: factory_id.to_string(),
            factory_kind: "test".to_string(),
            source_module_id: Some(module_id.to_string()),
            electricity_amount: 10,
            mode: FactoryConstructionPowerMode::StartOnlySink,
            authority_revision: 2,
            active: true,
        })
        .expect("bind construction power profile to module");
}
use oasis7_wasm_abi::{ModuleEmit, ModuleOutput};
use oasis7_wasm_executor::FixedSandbox;
use serde_json::json;

fn activate_pure_module(world: &mut World, module_id: &str, wasm_seed: &[u8]) {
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
        artifact_identity: Some(signed_test_artifact_identity(wasm_hash.as_str())),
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
fn duplicate_direct_material_transfer_journal_event_replays_once_from_snapshot() {
    let mut world = World::new();
    world.submit_action(Action::RegisterAgent {
        agent_id: "operator-a".to_string(),
        pos: pos(0, 0),
    });
    world.step().expect("register operator");
    world
        .set_ledger_material_balance(MaterialLedgerId::site("site-a"), "iron_ingot", 20)
        .expect("seed source");
    let snapshot = world.snapshot();

    world.submit_action(Action::TransferMaterial {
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
    world.step().expect("settle direct transfer");

    let mut journal = world.journal().clone();
    let mut duplicate = journal
        .events
        .iter()
        .rev()
        .find(|event| {
            matches!(
                event.body,
                WorldEventBody::Domain(DomainEvent::MaterialTransferred { .. })
            )
        })
        .expect("direct material transfer event")
        .clone();
    duplicate.id = journal.events.last().expect("journal event").id + 1;
    journal.append(duplicate);

    let restored = World::from_snapshot(snapshot, journal).expect("replay duplicate transfer");
    assert_eq!(
        restored.ledger_material_balance(&MaterialLedgerId::site("site-a"), "iron_ingot"),
        12
    );
    assert_eq!(
        restored.ledger_material_balance(&MaterialLedgerId::site("site-b"), "iron_ingot"),
        8
    );
    assert_eq!(restored.state().direct_material_transfer_receipts.len(), 1);
}

#[test]
fn transfer_material_cross_site_creates_transit_and_applies_loss() {
    let mut world = World::new();
    world.submit_action(Action::RegisterAgent {
        agent_id: "operator-a".to_string(),
        pos: pos(0, 0),
    });
    world.step().expect("register operator");

    world
        .set_ledger_material_balance(MaterialLedgerId::site("site-a"), "copper_wire", 100)
        .expect("seed source");
    world.submit_action(Action::TransferMaterial {
        requester_agent_id: "operator-a".to_string(),
        from_ledger: MaterialLedgerId::site("site-a"),
        to_ledger: MaterialLedgerId::site("site-b"),
        kind: "copper_wire".to_string(),
        amount: 100,
        distance_km: 200,
        priority: None,
        route_id: None,
        route_ids: Vec::new(),
        auto_reroute: false,
    });
    world.step().expect("start transit");

    assert_eq!(
        world.ledger_material_balance(&MaterialLedgerId::site("site-a"), "copper_wire"),
        0
    );
    assert_eq!(world.pending_material_transits_len(), 1);
    assert!(matches!(
        world
            .journal()
            .events
            .last()
            .expect("transit started event")
            .body,
        WorldEventBody::Domain(DomainEvent::MaterialTransitStarted { .. })
    ));

    world.step().expect("tick before completion");
    assert_eq!(world.pending_material_transits_len(), 1);
    world.step().expect("transit completion");
    assert_eq!(world.pending_material_transits_len(), 0);
    assert_eq!(
        world.ledger_material_balance(&MaterialLedgerId::site("site-b"), "copper_wire"),
        90
    );
    assert!(matches!(
        world
            .journal()
            .events
            .last()
            .expect("transit completed event")
            .body,
        WorldEventBody::Domain(DomainEvent::MaterialTransitCompleted {
            received_amount: 90,
            loss_amount: 10,
            ..
        })
    ));
}

#[test]
fn transfer_material_rejects_when_distance_exceeds_limit() {
    let mut world = World::new();
    world.submit_action(Action::RegisterAgent {
        agent_id: "operator-a".to_string(),
        pos: pos(0, 0),
    });
    world.step().expect("register operator");

    world
        .set_ledger_material_balance(MaterialLedgerId::site("site-a"), "iron_ingot", 20)
        .expect("seed source");
    world.submit_action(Action::TransferMaterial {
        requester_agent_id: "operator-a".to_string(),
        from_ledger: MaterialLedgerId::site("site-a"),
        to_ledger: MaterialLedgerId::site("site-b"),
        kind: "iron_ingot".to_string(),
        amount: 5,
        distance_km: 20_001,
        priority: None,
        route_id: None,
        route_ids: Vec::new(),
        auto_reroute: false,
    });
    world.step().expect("reject out of range");

    match &world.journal().events.last().expect("reject event").body {
        WorldEventBody::Domain(DomainEvent::ActionRejected { reason, .. }) => {
            assert!(matches!(
                reason,
                RejectReason::MaterialTransferDistanceExceeded {
                    distance_km: 20_001,
                    max_distance_km: 10_000
                }
            ));
        }
        other => panic!("expected ActionRejected, got {other:?}"),
    }
}

#[test]
fn transfer_material_rejects_when_inflight_capacity_exceeded() {
    let mut world = World::new();
    world.submit_action(Action::RegisterAgent {
        agent_id: "operator-a".to_string(),
        pos: pos(0, 0),
    });
    world.step().expect("register operator");

    world
        .set_ledger_material_balance(MaterialLedgerId::site("site-a"), "iron_ingot", 30)
        .expect("seed source");
    world.submit_action(Action::TransferMaterial {
        requester_agent_id: "operator-a".to_string(),
        from_ledger: MaterialLedgerId::site("site-a"),
        to_ledger: MaterialLedgerId::site("site-b"),
        kind: "iron_ingot".to_string(),
        amount: 10,
        distance_km: 100,
        priority: None,
        route_id: None,
        route_ids: Vec::new(),
        auto_reroute: false,
    });
    world.submit_action(Action::TransferMaterial {
        requester_agent_id: "operator-a".to_string(),
        from_ledger: MaterialLedgerId::site("site-a"),
        to_ledger: MaterialLedgerId::site("site-c"),
        kind: "iron_ingot".to_string(),
        amount: 10,
        distance_km: 100,
        priority: None,
        route_id: None,
        route_ids: Vec::new(),
        auto_reroute: false,
    });
    world.submit_action(Action::TransferMaterial {
        requester_agent_id: "operator-a".to_string(),
        from_ledger: MaterialLedgerId::site("site-a"),
        to_ledger: MaterialLedgerId::site("site-d"),
        kind: "iron_ingot".to_string(),
        amount: 10,
        distance_km: 100,
        priority: None,
        route_id: None,
        route_ids: Vec::new(),
        auto_reroute: false,
    });

    world.step().expect("process transfer actions");
    assert_eq!(world.pending_material_transits_len(), 2);
    match &world
        .journal()
        .events
        .last()
        .expect("third transfer reject")
        .body
    {
        WorldEventBody::Domain(DomainEvent::ActionRejected { reason, .. }) => {
            assert!(matches!(
                reason,
                RejectReason::MaterialTransitCapacityExceeded {
                    in_flight: 2,
                    max_in_flight: 2
                }
            ));
        }
        other => panic!("expected ActionRejected, got {other:?}"),
    }
}

#[test]
fn schedule_recipe_rejects_when_factory_slots_are_full() {
    let mut world = World::new();
    world.submit_action(Action::RegisterAgent {
        agent_id: "builder-a".to_string(),
        pos: pos(0, 0),
    });
    world.step().expect("register agent");

    world
        .set_ledger_material_balance(MaterialLedgerId::agent("builder-a"), "steel_plate", 10)
        .expect("seed builder steel");
    world
        .set_ledger_material_balance(MaterialLedgerId::agent("builder-a"), "circuit_board", 2)
        .expect("seed builder circuits");
    authorize_factory_build(&mut world, "builder-a", "site-1", "factory.slot");

    world.submit_action(Action::BuildFactory {
        builder_agent_id: "builder-a".to_string(),
        site_id: "site-1".to_string(),
        spec: factory_spec("factory.slot", 1, 1),
    });
    world.step().expect("start factory build");
    world.step().expect("factory ready");

    world
        .set_ledger_material_balance(MaterialLedgerId::site("site-1"), "gear", 8)
        .expect("seed site recipe input");
    world
        .set_agent_resource_balance("builder-a", ResourceKind::Electricity, 50)
        .expect("seed builder electricity");
    world.set_resource_balance(ResourceKind::Electricity, 50);

    let plan_a = RecipeExecutionPlan::accepted(
        1,
        vec![MaterialStack::new("gear", 2)],
        vec![MaterialStack::new("module_a", 1)],
        Vec::new(),
        2,
        3,
    );
    world.submit_action(Action::ScheduleRecipe {
        requester_agent_id: "builder-a".to_string(),
        factory_id: "factory.slot".to_string(),
        recipe_id: "recipe.a".to_string(),
        plan: plan_a,
        logistics_route_ids: Vec::new(),
        logistics_path_ids: Vec::new(),
    });
    world.step().expect("start recipe a");
    assert_eq!(world.pending_recipe_jobs_len(), 1);

    let plan_b = RecipeExecutionPlan::accepted(
        1,
        vec![MaterialStack::new("gear", 2)],
        vec![MaterialStack::new("module_b", 1)],
        Vec::new(),
        2,
        1,
    );
    world.submit_action(Action::ScheduleRecipe {
        requester_agent_id: "builder-a".to_string(),
        factory_id: "factory.slot".to_string(),
        recipe_id: "recipe.b".to_string(),
        plan: plan_b,
        logistics_route_ids: Vec::new(),
        logistics_path_ids: Vec::new(),
    });
    world.step().expect("reject recipe b");

    let rejected = world.journal().events.last().expect("rejection event");
    match &rejected.body {
        WorldEventBody::Domain(DomainEvent::ActionRejected { reason, .. }) => match reason {
            RejectReason::FactoryBusy {
                factory_id,
                active_jobs,
                recipe_slots,
            } => {
                assert_eq!(factory_id, "factory.slot");
                assert_eq!(*active_jobs, 1);
                assert_eq!(*recipe_slots, 1);
            }
            other => panic!("expected FactoryBusy reject reason, got {other:?}"),
        },
        other => panic!("expected ActionRejected, got {other:?}"),
    }
}

#[test]
fn build_factory_rejects_when_materials_insufficient() {
    let mut world = World::new();
    world.submit_action(Action::RegisterAgent {
        agent_id: "builder-a".to_string(),
        pos: pos(0, 0),
    });
    world.step().expect("register agent");

    world
        .set_material_balance("steel_plate", 3)
        .expect("seed limited steel");
    world
        .set_material_balance("circuit_board", 2)
        .expect("seed circuits");
    world
        .set_ledger_material_balance(MaterialLedgerId::agent("builder-a"), "steel_plate", 3)
        .expect("seed limited builder steel");
    world
        .set_ledger_material_balance(MaterialLedgerId::agent("builder-a"), "circuit_board", 2)
        .expect("seed builder circuits");
    authorize_factory_build(&mut world, "builder-a", "site-1", "factory.fail");

    world.submit_action(Action::BuildFactory {
        builder_agent_id: "builder-a".to_string(),
        site_id: "site-1".to_string(),
        spec: factory_spec("factory.fail", 1, 1),
    });
    world.step().expect("build rejected");

    let rejected = world.journal().events.last().expect("rejection event");
    match &rejected.body {
        WorldEventBody::Domain(DomainEvent::ActionRejected { reason, .. }) => match reason {
            RejectReason::InsufficientMaterial {
                material_kind,
                requested,
                available,
            } => {
                assert_eq!(material_kind, "steel_plate");
                assert_eq!(*requested, 10);
                assert_eq!(*available, 3);
            }
            other => panic!("expected InsufficientMaterial reject reason, got {other:?}"),
        },
        other => panic!("expected ActionRejected, got {other:?}"),
    }
}

#[test]
fn build_factory_with_module_uses_module_decision() {
    let mut world = World::new();
    world.submit_action(Action::RegisterAgent {
        agent_id: "builder-a".to_string(),
        pos: pos(0, 0),
    });
    world.step().expect("register agent");

    world
        .set_material_balance("steel_plate", 9)
        .expect("seed steel");
    world
        .set_material_balance("circuit_board", 2)
        .expect("seed circuits");

    activate_pure_module(&mut world, "m4.factory.basic", b"factory-module");
    world
        .set_ledger_material_balance(MaterialLedgerId::agent("builder-a"), "steel_plate", 9)
        .expect("seed builder steel");
    world
        .set_ledger_material_balance(MaterialLedgerId::agent("builder-a"), "circuit_board", 2)
        .expect("seed builder circuits");
    authorize_factory_build(&mut world, "builder-a", "site-1", "factory.module");
    bind_factory_build_module(&mut world, "factory.module", "m4.factory.basic");

    world.submit_action(Action::BuildFactoryWithModule {
        builder_agent_id: "builder-a".to_string(),
        site_id: "site-1".to_string(),
        module_id: "m4.factory.basic".to_string(),
        spec: factory_spec("factory.module", 5, 1),
    });

    let output = ModuleOutput {
        new_state: None,
        effects: Vec::new(),
        emits: vec![ModuleEmit {
            kind: "economy.factory_build_decision".to_string(),
            payload: serde_json::to_value(FactoryBuildDecision::accepted(
                vec![
                    MaterialStack::new("steel_plate", 8),
                    MaterialStack::new("circuit_board", 2),
                ],
                1,
            ))
            .expect("serialize factory build decision"),
        }],
        tick_lifecycle: None,
        output_bytes: 256,
    };
    let mut sandbox = FixedSandbox::succeed(output);
    world
        .step_with_modules(&mut sandbox)
        .expect("start factory build with module");

    assert_eq!(
        world.ledger_material_balance(&MaterialLedgerId::agent("builder-a"), "steel_plate"),
        1
    );
    assert_eq!(
        world.ledger_material_balance(&MaterialLedgerId::agent("builder-a"), "circuit_board"),
        0
    );
    assert_eq!(world.pending_factory_builds_len(), 1);

    let started = world
        .journal()
        .events
        .last()
        .expect("factory build started event");
    match &started.body {
        WorldEventBody::Domain(DomainEvent::FactoryBuildStarted { spec, .. }) => {
            assert_eq!(spec.build_time_ticks, 1);
            assert_eq!(spec.build_cost[0].amount, 8);
        }
        other => panic!("expected FactoryBuildStarted, got {other:?}"),
    }

    world
        .step_with_modules(&mut sandbox)
        .expect("complete factory build");
    assert!(world.has_factory("factory.module"));
}

#[test]
fn schedule_recipe_with_module_rejects_when_module_denies() {
    let mut world = World::new();
    world.submit_action(Action::RegisterAgent {
        agent_id: "builder-a".to_string(),
        pos: pos(0, 0),
    });
    world.step().expect("register agent");

    world
        .set_material_balance("steel_plate", 10)
        .expect("seed steel");
    world
        .set_material_balance("circuit_board", 2)
        .expect("seed circuits");
    world
        .set_ledger_material_balance(MaterialLedgerId::agent("builder-a"), "steel_plate", 10)
        .expect("seed builder steel");
    world
        .set_ledger_material_balance(MaterialLedgerId::agent("builder-a"), "circuit_board", 2)
        .expect("seed builder circuits");
    authorize_factory_build(&mut world, "builder-a", "site-1", "factory.recipe.reject");
    world.submit_action(Action::BuildFactory {
        builder_agent_id: "builder-a".to_string(),
        site_id: "site-1".to_string(),
        spec: factory_spec("factory.recipe.reject", 1, 1),
    });
    world.step().expect("start build");
    world.step().expect("build complete");
    activate_pure_module(&mut world, "m4.recipe.reject", b"recipe-reject-module");

    world.submit_action(Action::ScheduleRecipeWithModule {
        requester_agent_id: "builder-a".to_string(),
        factory_id: "factory.recipe.reject".to_string(),
        recipe_id: "recipe.fail".to_string(),
        module_id: "m4.recipe.reject".to_string(),
        desired_batches: 1,
        deterministic_seed: 7,
    });

    let output = ModuleOutput {
        new_state: None,
        effects: Vec::new(),
        emits: vec![ModuleEmit {
            kind: "economy.recipe_execution_plan".to_string(),
            payload: json!({
                "accepted_batches": 0,
                "consume": [],
                "produce": [],
                "byproducts": [],
                "power_required": 0,
                "duration_ticks": 0,
                "reject_reason": "insufficient pressure"
            }),
        }],
        tick_lifecycle: None,
        output_bytes: 256,
    };
    let mut sandbox = FixedSandbox::succeed(output);
    world
        .step_with_modules(&mut sandbox)
        .expect("module denial should turn into action rejected");

    let rejected = world
        .journal()
        .events
        .iter()
        .rev()
        .find(|event| {
            matches!(
                event.body,
                WorldEventBody::Domain(DomainEvent::ActionRejected { .. })
            )
        })
        .expect("rejection event");
    match &rejected.body {
        WorldEventBody::Domain(DomainEvent::ActionRejected { reason, .. }) => match reason {
            RejectReason::RuleDenied { notes } => {
                assert!(
                    notes
                        .iter()
                        .any(|note| note.contains("recipe module denied: insufficient pressure"))
                );
            }
            other => panic!("expected RuleDenied, got {other:?}"),
        },
        other => panic!("expected ActionRejected, got {other:?}"),
    }
}
