use super::*;
use crate::{
    Action, AgentLocationAuthorityV1, FactoryConstructionPowerMode,
    FactoryConstructionPowerProfileV1, FactoryProfileV1, FactorySiteAuthorityV1, LocationAnchorV1,
    World,
};
use oasis7_agent_api::MaterialStack;
use oasis7_agent_api::world_action::GeoPos;
use oasis7_formal_protocol::incremental_value::ValueIoBudget;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::CanonicalCborWorkV1;
use std::cell::Cell;

const BUILDER: &str = "builder";
const SITE: &str = "registered-site";
const LOCATION: &str = "anchor";
const FACTORY: &str = "factory.test-funded-admission";
const LIMIT: usize = 1 << 20;

fn fixture() -> (World, FactoryModuleSpec) {
    let mut world = World::new();
    world.submit_action(Action::RegisterAgent {
        agent_id: BUILDER.into(),
        pos: GeoPos::new(0, 0, 0),
    });
    world.step().unwrap();
    world
        .set_location_anchor(LocationAnchorV1 {
            location_id: LOCATION.into(),
            active: true,
            authority_revision: 1,
            effective_at: 0,
        })
        .unwrap();
    world
        .set_agent_location_authority(AgentLocationAuthorityV1 {
            agent_id: BUILDER.into(),
            location_id: LOCATION.into(),
            active: true,
            authority_revision: 1,
            effective_at: 0,
        })
        .unwrap();
    world
        .set_factory_site_authority(FactorySiteAuthorityV1 {
            site_id: SITE.into(),
            location_id: LOCATION.into(),
            owner_agent_id: BUILDER.into(),
            authorized_agent_ids: Vec::new(),
            chunk_ready: true,
            active: true,
            authority_revision: 1,
            registered_at: 0,
        })
        .unwrap();
    let spec = FactoryModuleSpec {
        factory_id: FACTORY.into(),
        display_name: "Paid build".into(),
        tier: 1,
        tags: vec!["route".into()],
        build_cost: vec![
            MaterialStack::new("steel", 2),
            MaterialStack::new("copper", 5),
            MaterialStack::new("steel", 3),
        ],
        build_time_ticks: 4,
        base_power_draw: 0,
        throughput_bps: 10_000,
        recipe_slots: 1,
        maintenance_per_tick: 0,
    };
    world
        .upsert_factory_profile(FactoryProfileV1 {
            factory_id: FACTORY.into(),
            tier: 1,
            recipe_slots: 1,
            tags: vec![" ROUTE ".into(), "route".into()],
        })
        .unwrap();
    world
        .set_factory_construction_power_profile(FactoryConstructionPowerProfileV1 {
            factory_id: FACTORY.into(),
            factory_kind: "test".into(),
            source_module_id: None,
            electricity_amount: 8,
            mode: FactoryConstructionPowerMode::StartOnlySink,
            authority_revision: 1,
            active: true,
        })
        .unwrap();
    world
        .set_agent_resource_balance(BUILDER, ResourceKind::Electricity, 8)
        .unwrap();
    for kind in ["copper", "steel"] {
        world
            .set_ledger_material_balance(MaterialLedgerId::agent(BUILDER), kind, 5)
            .unwrap();
    }
    (world, spec)
}

struct Latest<'a> {
    world: &'a World,
    electricity: Option<i64>,
    material: Option<(&'a str, i64)>,
    accessed_power: Cell<bool>,
    material_reads: Cell<usize>,
}

impl<'a> Latest<'a> {
    fn hot(world: &'a World) -> Self {
        Self {
            world,
            electricity: None,
            material: None,
            accessed_power: Cell::new(false),
            material_reads: Cell::new(0),
        }
    }
}

impl<C: FnMut() -> bool> PaidBuildAdmissionRead<C> for Latest<'_> {
    fn builder_exists(&self, id: &str, _: &mut ControlPageContext<'_, C>) -> PaidResult<bool> {
        Ok(self.world.state.agents.contains_key(id))
    }

    fn factory_retired(&self, _: &str, _: &mut ControlPageContext<'_, C>) -> PaidResult<bool> {
        Ok(false)
    }

    fn factory_occupied(&self, _: &str, _: &mut ControlPageContext<'_, C>) -> PaidResult<bool> {
        Ok(false)
    }

    fn electricity(&self, builder: &str, _: &mut ControlPageContext<'_, C>) -> PaidResult<i64> {
        self.accessed_power.set(true);
        Ok(self.electricity.unwrap_or_else(|| {
            self.world
                .agent_resource_balance(builder, ResourceKind::Electricity)
                .unwrap()
        }))
    }

    fn material_balance(
        &self,
        ledger: &MaterialLedgerId,
        kind: &str,
        _: &mut ControlPageContext<'_, C>,
    ) -> PaidResult<i64> {
        self.material_reads.set(self.material_reads.get() + 1);
        assert_eq!(ledger, &MaterialLedgerId::agent(BUILDER));
        Ok(self.material.filter(|(key, _)| *key == kind).map_or_else(
            || self.world.ledger_material_balance(ledger, kind),
            |(_, amount)| amount,
        ))
    }
}

fn paid(read: &Latest<'_>, request: BuildRequest<'_>) -> DomainEvent {
    let memory = MemoryBudget::new(LIMIT, 0).unwrap();
    let mut io = ValueIoBudget {
        nodes_remaining: 1024,
        read_bytes_remaining: LIMIT as u64,
        write_bytes_remaining: LIMIT as u64,
    };
    let work = CanonicalCborWorkV1 {
        visits_remaining: LIMIT as u64,
        bytes_remaining: LIMIT as u64,
        max_depth: 64,
        max_map_keys: 256,
        max_key_bytes: 4096,
    };
    let mut ctx = ControlPageContext::new(&memory, &mut io, work, LIMIT as u64, || false).unwrap();
    let owned = prepare_paid_build_admission(
        &read.world.state,
        read.world.state.time,
        request,
        read,
        &Default::default(),
        LIMIT,
        &mut ctx,
    )
    .unwrap();
    let event = owned.value().clone();
    drop(owned);
    drop(ctx);
    assert_eq!(memory.used(), 0);
    event
}

fn request(spec: &FactoryModuleSpec) -> BuildRequest<'_> {
    BuildRequest {
        action_id: 81,
        builder: BUILDER,
        site: SITE,
        spec,
    }
}

#[test]
fn latest_payer_and_aggregate_materials_match_hot_from_the_same_rows() {
    let (world, spec) = fixture();
    let request = request(&spec);
    let event = paid(&Latest::hot(&world), request);
    assert_eq!(event, build_admission_hot(&world, request, true).unwrap());
    let DomainEvent::FactoryBuildStarted {
        construction_power_obligation: Some(obligation),
        ..
    } = event
    else {
        panic!("factory build did not start")
    };
    assert_eq!(obligation.electricity_before, Some(8));
    assert_eq!(obligation.electricity_after, Some(0));
    assert_eq!(
        obligation.material_balances_after.unwrap().get("steel"),
        Some(&0)
    );

    let mut latest = Latest::hot(&world);
    latest.material = Some(("steel", 4));
    assert!(matches!(
        paid(&latest, request),
        DomainEvent::ActionRejected {
            reason: RejectReason::InsufficientMaterial { material_kind, requested: 5, available: 4 },
            ..
        } if material_kind == "steel"
    ));
    assert_eq!(latest.material_reads.get(), 2);
}

#[test]
fn authorization_and_power_still_precede_reads_of_later_material_costs() {
    let (world, mut spec) = fixture();
    spec.build_cost.push(MaterialStack::new("", 0));
    let mut latest = Latest::hot(&world);
    let bad_site = BuildRequest {
        site: "not-registered",
        ..request(&spec)
    };
    assert_eq!(
        paid(&latest, bad_site),
        build_admission_hot(&world, bad_site, true).unwrap()
    );
    assert!(!latest.accessed_power.get());
    assert_eq!(latest.material_reads.get(), 0);

    latest.electricity = Some(7);
    assert!(matches!(
        paid(&latest, request(&spec)),
        DomainEvent::ActionRejected {
            reason: RejectReason::InsufficientResource {
                kind: ResourceKind::Electricity,
                requested: 8,
                available: 7,
                ..
            },
            ..
        }
    ));
    assert_eq!(latest.material_reads.get(), 0);
}

#[test]
fn starter_rule_and_profile_diagnostic_remain_exact() {
    let (world, mut spec) = fixture();
    spec.tags = vec!["incompatible".into()];
    let latest = Latest::hot(&world);
    let different_profile = request(&spec);
    assert_eq!(
        paid(&latest, different_profile),
        DomainEvent::ActionRejected {
            action_id: 81,
            reason: RejectReason::RuleDenied {
                notes: vec![format!(
                    "factory profile tags mismatch: factory_id={FACTORY} profile=[\"route\"] spec=[\"incompatible\"]"
                )],
            },
        },
    );
    spec.factory_id = crate::STARTER_ASSEMBLER_FACTORY_ID.into();
    let gated = request(&spec);
    assert_eq!(
        paid(&latest, gated),
        build_admission_hot(&world, gated, true).unwrap()
    );
    assert!(!latest.accessed_power.get());
}
