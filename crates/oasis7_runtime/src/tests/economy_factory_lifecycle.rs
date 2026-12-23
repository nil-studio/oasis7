use super::pos;
use crate::{
    Action, AgentLocationAuthorityV1, DomainEvent, FactoryConstructionPowerMode,
    FactoryConstructionPowerProfileV1, FactoryProfileV1, FactorySiteAuthorityV1, LocationAnchorV1,
    MaterialLedgerId, RejectReason, World, WorldError, WorldEventBody,
};
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_agent_api::{FactoryModuleSpec, MaterialStack, RecipeExecutionPlan};

pub(super) fn factory_spec(
    factory_id: &str,
    build_time_ticks: u32,
    recipe_slots: u16,
    maintenance_per_tick: i64,
) -> FactoryModuleSpec {
    FactoryModuleSpec {
        factory_id: factory_id.to_string(),
        display_name: "Lifecycle Factory".to_string(),
        tier: 1,
        tags: vec!["lifecycle".to_string()],
        build_cost: vec![
            MaterialStack::new("steel_plate", 10),
            MaterialStack::new("circuit_board", 2),
        ],
        build_time_ticks,
        base_power_draw: 5,
        recipe_slots,
        throughput_bps: 10_000,
        maintenance_per_tick,
    }
}

pub(super) fn register_builder(world: &mut World, agent_id: &str) {
    world.submit_action(Action::RegisterAgent {
        agent_id: agent_id.to_string(),
        pos: pos(0, 0),
    });
    world.step().expect("register builder");
}

pub(super) fn install_factory_authority(
    world: &mut World,
    builder_agent_id: &str,
    site_id: &str,
    factory_id: &str,
    construction_power: i64,
) {
    let location_id = format!("location-{site_id}");
    if !world.state().location_anchors.contains_key(&location_id) {
        world
            .set_location_anchor(LocationAnchorV1 {
                location_id: location_id.clone(),
                active: true,
                authority_revision: 1,
                effective_at: 0,
            })
            .expect("install location anchor");
    }
    let location_revision = world
        .state()
        .agent_location_authorities
        .get(builder_agent_id)
        .map_or(1, |authority| {
            authority.authority_revision.saturating_add(1)
        });
    world
        .set_agent_location_authority(AgentLocationAuthorityV1 {
            agent_id: builder_agent_id.to_string(),
            location_id: location_id.clone(),
            active: true,
            authority_revision: location_revision,
            effective_at: 0,
        })
        .expect("install agent location authority");
    let site_revision = world
        .state()
        .factory_site_authorities
        .get(site_id)
        .map_or(1, |authority| {
            authority.authority_revision.saturating_add(1)
        });
    world
        .set_factory_site_authority(FactorySiteAuthorityV1 {
            site_id: site_id.to_string(),
            location_id,
            owner_agent_id: builder_agent_id.to_string(),
            authorized_agent_ids: Vec::new(),
            chunk_ready: true,
            active: true,
            authority_revision: site_revision,
            registered_at: 0,
        })
        .expect("install factory site authority");
    world
        .set_factory_construction_power_profile(FactoryConstructionPowerProfileV1 {
            factory_id: factory_id.to_string(),
            factory_kind: "lifecycle".to_string(),
            source_module_id: None,
            electricity_amount: construction_power,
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
            tags: vec!["lifecycle".to_string()],
        })
        .expect("install factory capability profile");
}

fn build_factory_ready(
    world: &mut World,
    builder_agent_id: &str,
    site_id: &str,
    spec: FactoryModuleSpec,
) {
    let builder_ledger = MaterialLedgerId::agent(builder_agent_id);
    for stack in &spec.build_cost {
        world
            .set_ledger_material_balance(builder_ledger.clone(), stack.kind.as_str(), stack.amount)
            .expect("seed builder construction material");
    }
    const CONSTRUCTION_POWER: i64 = 10;
    world
        .set_agent_resource_balance(
            builder_agent_id,
            ResourceKind::Electricity,
            CONSTRUCTION_POWER,
        )
        .expect("seed builder construction power");
    install_factory_authority(
        world,
        builder_agent_id,
        site_id,
        spec.factory_id.as_str(),
        CONSTRUCTION_POWER,
    );
    world
        .upsert_factory_profile(FactoryProfileV1 {
            factory_id: spec.factory_id.clone(),
            tier: spec.tier,
            recipe_slots: spec.recipe_slots,
            tags: spec.tags.clone(),
        })
        .expect("install exact factory capability profile");
    world.submit_action(Action::BuildFactory {
        builder_agent_id: builder_agent_id.to_string(),
        site_id: site_id.to_string(),
        spec,
    });
    world.step().expect("start build");
    world.step().expect("complete build");
}

#[test]
fn build_factory_duplicate_material_stacks_reject_aggregate_cost_atomically() {
    const CONSTRUCTION_POWER: i64 = 10;
    let mut world = World::new();
    register_builder(&mut world, "builder-a");
    let mut spec = factory_spec("factory.duplicate-build-cost", 1, 1, 1);
    spec.build_cost = vec![
        MaterialStack::new("steel_plate", 6),
        MaterialStack::new("steel_plate", 6),
    ];
    let builder_ledger = MaterialLedgerId::agent("builder-a");
    world
        .set_ledger_material_balance(builder_ledger.clone(), "steel_plate", 10)
        .expect("seed aggregate construction material");
    world
        .set_agent_resource_balance("builder-a", ResourceKind::Electricity, CONSTRUCTION_POWER)
        .expect("seed construction power");
    install_factory_authority(
        &mut world,
        "builder-a",
        "site-duplicate-build-cost",
        spec.factory_id.as_str(),
        CONSTRUCTION_POWER,
    );
    let journal_start = world.journal().events.len();

    world.submit_action(Action::BuildFactory {
        builder_agent_id: "builder-a".to_string(),
        site_id: "site-duplicate-build-cost".to_string(),
        spec,
    });
    world
        .step()
        .expect("duplicate construction stacks should become a structured rejection");

    assert_eq!(world.pending_factory_builds_len(), 0);
    assert!(!world.has_factory("factory.duplicate-build-cost"));
    assert_eq!(
        world.ledger_material_balance(&builder_ledger, "steel_plate"),
        10,
        "aggregate rejection must not consume construction material"
    );
    assert!(world.journal().events[journal_start..].iter().any(|event| {
        matches!(
            &event.body,
            WorldEventBody::Domain(DomainEvent::ActionRejected {
                reason: RejectReason::InsufficientMaterial {
                    material_kind,
                    requested,
                    available,
                },
                ..
            }) if material_kind == "steel_plate" && *requested == 12 && *available == 10
        )
    }));
}

#[path = "economy_factory_lifecycle/depreciation_and_maintenance.rs"]
mod depreciation_and_maintenance;

#[path = "economy_factory_lifecycle/site_material_authority.rs"]
mod site_material_authority;

#[path = "economy_factory_lifecycle/receipts.rs"]
mod receipts;

#[test]
fn build_factory_rejects_unknown_site_or_construction_power_shortage_without_sinks() {
    const CONSTRUCTION_POWER: i64 = 10;
    for (factory_id, site_id, install_site_auth, owner_power, expect_insufficient_power) in [
        (
            "factory.site-unknown",
            "site-not-registered",
            false,
            CONSTRUCTION_POWER,
            false,
        ),
        (
            "factory.site-power-shortage",
            "site-1",
            true,
            CONSTRUCTION_POWER - 1,
            true,
        ),
    ] {
        let mut world = World::new();
        register_builder(&mut world, "builder-a");
        world
            .set_ledger_material_balance(MaterialLedgerId::agent("builder-a"), "steel_plate", 20)
            .expect("seed builder steel");
        world
            .set_ledger_material_balance(MaterialLedgerId::agent("builder-a"), "circuit_board", 4)
            .expect("seed builder circuits");
        world
            .set_agent_resource_balance("builder-a", ResourceKind::Electricity, owner_power)
            .expect("seed builder construction power");
        world.set_resource_balance(ResourceKind::Electricity, CONSTRUCTION_POWER + 100);

        let spec = factory_spec(factory_id, 1, 1, 1);
        if install_site_auth {
            install_factory_authority(
                &mut world,
                "builder-a",
                site_id,
                spec.factory_id.as_str(),
                CONSTRUCTION_POWER,
            );
        }
        let steel_before =
            world.ledger_material_balance(&MaterialLedgerId::agent("builder-a"), "steel_plate");
        let circuits_before =
            world.ledger_material_balance(&MaterialLedgerId::agent("builder-a"), "circuit_board");
        let owner_power_before = world
            .agent_resource_balance("builder-a", ResourceKind::Electricity)
            .expect("builder power before rejection");
        let world_power_before = world.resource_balance(ResourceKind::Electricity);
        let journal_start = world.journal().events.len();

        world.submit_action(Action::BuildFactory {
            builder_agent_id: "builder-a".to_string(),
            site_id: site_id.to_string(),
            spec,
        });
        world
            .step()
            .expect("rejected build should emit domain rejection");

        assert_eq!(world.pending_factory_builds_len(), 0);
        assert!(!world.has_factory(factory_id));
        assert_eq!(
            world.ledger_material_balance(&MaterialLedgerId::agent("builder-a"), "steel_plate"),
            steel_before,
        );
        assert_eq!(
            world.ledger_material_balance(&MaterialLedgerId::agent("builder-a"), "circuit_board"),
            circuits_before,
        );
        assert_eq!(
            world
                .agent_resource_balance("builder-a", ResourceKind::Electricity)
                .expect("builder power after rejection"),
            owner_power_before,
        );
        assert_eq!(
            world.resource_balance(ResourceKind::Electricity),
            world_power_before,
        );
        assert!(world.journal().events[journal_start..].iter().any(|event| {
            match &event.body {
                WorldEventBody::Domain(DomainEvent::ActionRejected { reason, .. }) => {
                    if expect_insufficient_power {
                        matches!(
                            reason,
                            RejectReason::InsufficientResource {
                                kind: ResourceKind::Electricity,
                                ..
                            }
                        )
                    } else {
                        matches!(
                            reason,
                            RejectReason::RuleDenied { notes }
                                if notes.iter().any(|n| n.contains("site_unknown") || n.contains("site"))
                        )
                    }
                }
                _ => false,
            }
        }));
    }
}

#[test]
fn build_factory_site_available_start_only_debits_construction_power_once_and_replays_without_duplication()
 {
    const CONSTRUCTION_POWER: i64 = 10;

    let mut world = World::new();
    register_builder(&mut world, "builder-a");
    world
        .set_ledger_material_balance(MaterialLedgerId::agent("builder-a"), "steel_plate", 20)
        .expect("seed builder steel");
    world
        .set_ledger_material_balance(MaterialLedgerId::agent("builder-a"), "circuit_board", 4)
        .expect("seed builder circuits");
    world
        .set_agent_resource_balance("builder-a", ResourceKind::Electricity, CONSTRUCTION_POWER)
        .expect("seed builder construction power");
    world.set_resource_balance(ResourceKind::Electricity, 100);
    install_factory_authority(
        &mut world,
        "builder-a",
        "site-1",
        "factory.site-power-start-only",
        CONSTRUCTION_POWER,
    );
    let snapshot_before_build = world.snapshot();

    world.submit_action(Action::BuildFactory {
        builder_agent_id: "builder-a".to_string(),
        site_id: "site-1".to_string(),
        spec: factory_spec("factory.site-power-start-only", 1, 1, 1),
    });
    world.step().expect("start site_available factory build");
    assert_eq!(
        world
            .agent_resource_balance("builder-a", ResourceKind::Electricity)
            .expect("builder power after start"),
        0,
        "start_only construction power must debit the owner exactly once at start"
    );
    assert_eq!(world.resource_balance(ResourceKind::Electricity), 100);
    assert_eq!(world.pending_factory_builds_len(), 1);

    // A start-only commitment must not reinterpret later owner-power drift as
    // a second construction sink at completion.
    world
        .set_agent_resource_balance("builder-a", ResourceKind::Electricity, 0)
        .expect("clear owner power after start-only debit");
    world.step().expect("complete start-only factory build");
    assert!(world.has_factory("factory.site-power-start-only"));
    assert_eq!(
        world
            .state()
            .factory_construction_receipts
            .get("factory.site-power-start-only")
            .and_then(|obligation| obligation.material_ledger.clone()),
        Some(MaterialLedgerId::agent("builder-a")),
        "settled construction must retain its source ledger"
    );
    assert_eq!(
        world
            .agent_resource_balance("builder-a", ResourceKind::Electricity)
            .expect("builder power after completion"),
        0,
        "completion must not debit start_only construction power again"
    );

    let mut journal = world.journal().clone();
    let mut duplicate_built = journal
        .events
        .iter()
        .rev()
        .find_map(|event| match &event.body {
            WorldEventBody::Domain(DomainEvent::FactoryBuilt { .. }) => Some(event.clone()),
            _ => None,
        })
        .expect("FactoryBuilt event");
    duplicate_built.id = journal.events.last().expect("journal event").id + 1;
    journal.append(duplicate_built);

    let restored = World::from_snapshot(snapshot_before_build, journal)
        .expect("snapshot/replay must preserve one construction settlement");
    assert_eq!(
        restored.state().factories,
        world.state().factories,
        "replay must preserve the settled factory without duplication"
    );
    assert_eq!(
        restored.state().pending_factory_builds,
        world.state().pending_factory_builds,
        "replay must preserve an empty pending-build set"
    );
    assert_eq!(
        restored.state().settled_factory_build_ids,
        world.state().settled_factory_build_ids,
        "replay must preserve exactly one settled build id"
    );
    let builder_ledger = MaterialLedgerId::agent("builder-a");
    for kind in ["steel_plate", "circuit_board"] {
        assert_eq!(
            restored.ledger_material_balance(&builder_ledger, kind),
            world.ledger_material_balance(&builder_ledger, kind),
            "replay must not duplicate consumed construction material: {kind}"
        );
    }
    assert_eq!(
        restored.agent_resource_balance("builder-a", ResourceKind::Electricity),
        world.agent_resource_balance("builder-a", ResourceKind::Electricity),
        "replay must not duplicate the construction power sink"
    );
    assert_eq!(restored.pending_factory_builds_len(), 0);
    assert!(restored.has_factory("factory.site-power-start-only"));
    assert_eq!(
        restored
            .agent_resource_balance("builder-a", ResourceKind::Electricity)
            .expect("restored builder power"),
        0
    );
}

#[test]
fn factory_depreciation_reduces_durability_each_tick() {
    let mut world = World::new();
    register_builder(&mut world, "builder-a");
    build_factory_ready(
        &mut world,
        "builder-a",
        "site-1",
        factory_spec("factory.alpha", 1, 1, 3),
    );

    let snapshot = world.snapshot();
    let durability_before = snapshot
        .state
        .factories
        .get("factory.alpha")
        .expect("factory exists")
        .durability_ppm;
    assert_eq!(durability_before, 1_000_000);

    world.step().expect("idle tick for depreciation");
    let snapshot = world.snapshot();
    let durability_after = snapshot
        .state
        .factories
        .get("factory.alpha")
        .expect("factory exists")
        .durability_ppm;
    assert_eq!(durability_after, 997_000);

    let last = world.journal().events.last().expect("depreciation event");
    match &last.body {
        WorldEventBody::Domain(DomainEvent::FactoryDurabilityChanged {
            factory_id,
            previous_durability_ppm,
            durability_ppm,
            reason,
        }) => {
            assert_eq!(factory_id, "factory.alpha");
            assert_eq!(*previous_durability_ppm, 1_000_000);
            assert_eq!(*durability_ppm, 997_000);
            assert_eq!(reason, "depreciation_tick");
        }
        other => panic!("expected FactoryDurabilityChanged, got {other:?}"),
    }
}

#[test]
fn factory_depreciation_preparation_is_sorted_and_non_mutating() {
    let mut world = World::new();
    register_builder(&mut world, "builder-a");
    build_factory_ready(
        &mut world,
        "builder-a",
        "site-z",
        factory_spec("factory.zeta", 1, 1, 3),
    );
    build_factory_ready(
        &mut world,
        "builder-a",
        "site-a",
        factory_spec("factory.alpha", 1, 1, 2),
    );
    world
        .step()
        .expect("advance both factories past their build tick");
    let snapshot_before = world.snapshot();
    let journal_before = world.journal().clone();

    let prepared = world.prepare_factory_depreciation_event_bodies_for_test();

    assert_eq!(world.snapshot(), snapshot_before);
    assert_eq!(world.journal(), &journal_before);
    let factory_ids = prepared
        .iter()
        .map(|body| match body {
            WorldEventBody::Domain(DomainEvent::FactoryDurabilityChanged {
                factory_id, ..
            }) => factory_id.as_str(),
            other => panic!("expected prepared depreciation event, got {other:?}"),
        })
        .collect::<Vec<_>>();
    assert_eq!(factory_ids, vec!["factory.alpha", "factory.zeta"]);
}

#[test]
fn factory_depreciation_scales_with_active_recipe_load() {
    let mut world = World::new();
    register_builder(&mut world, "builder-a");
    build_factory_ready(
        &mut world,
        "builder-a",
        "site-1",
        factory_spec("factory.load", 1, 2, 3),
    );
    world
        .set_ledger_material_balance(MaterialLedgerId::site("site-1"), "iron_ingot", 2)
        .expect("seed recipe input");
    world
        .set_agent_resource_balance("builder-a", ResourceKind::Electricity, 20)
        .expect("seed builder electricity");
    world.set_resource_balance(ResourceKind::Electricity, 20);
    world.submit_action(Action::ScheduleRecipe {
        requester_agent_id: "builder-a".to_string(),
        factory_id: "factory.load".to_string(),
        recipe_id: "recipe.load".to_string(),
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
    world.step().expect("start recipe");
    assert_eq!(world.pending_recipe_jobs_len(), 1);

    let durability_before_loaded_tick = world
        .snapshot()
        .state
        .factories
        .get("factory.load")
        .expect("factory exists")
        .durability_ppm;
    assert_eq!(durability_before_loaded_tick, 997_000);

    world.step().expect("depreciation under load");

    let durability_after_loaded_tick = world
        .snapshot()
        .state
        .factories
        .get("factory.load")
        .expect("factory exists")
        .durability_ppm;
    assert_eq!(
        durability_before_loaded_tick - durability_after_loaded_tick,
        4_500
    );
}

#[test]
fn schedule_recipe_uses_factory_builder_electricity_and_debits_owner() {
    let mut world = World::new();
    register_builder(&mut world, "builder-a");
    build_factory_ready(
        &mut world,
        "builder-a",
        "site-owner-power",
        factory_spec("factory.owner-power", 1, 1, 1),
    );
    world
        .set_ledger_material_balance(MaterialLedgerId::site("site-owner-power"), "iron_ingot", 1)
        .expect("seed recipe input");
    world
        .set_agent_resource_balance("builder-a", ResourceKind::Electricity, 5)
        .expect("seed builder electricity");
    world.set_resource_balance(ResourceKind::Electricity, 0);

    world.submit_action(Action::ScheduleRecipe {
        requester_agent_id: "builder-a".to_string(),
        factory_id: "factory.owner-power".to_string(),
        recipe_id: "recipe.owner-power".to_string(),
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
        .expect("schedule recipe with owner electricity");

    assert_eq!(world.pending_recipe_jobs_len(), 1);
    assert_eq!(
        world
            .agent_resource_balance("builder-a", ResourceKind::Electricity)
            .expect("builder electricity"),
        0,
        "recipe power must debit the factory builder ledger"
    );
    assert_eq!(
        world.resource_balance(ResourceKind::Electricity),
        0,
        "world electricity must not be used as an implicit payer"
    );
}

#[path = "economy_factory_lifecycle_recycle_tests.rs"]
mod recycle_tests;
