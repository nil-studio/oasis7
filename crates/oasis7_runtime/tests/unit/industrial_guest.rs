//! #11607. Freeze release expectations independently of the guest implementation.
//! The cheap checks cover the current catalog. Only the full tier materializes
//! artifacts and executes the three families through the runtime.
use super::World;
use crate::domains::industrial::bootstrap_economy::{
    m4_bootstrap_module_ids, m4_default_product_profiles, m4_default_recipe_profiles,
};
use std::collections::BTreeSet;

type Cost = &'static [(&'static str, i64)];
// Station, minimum power, bill of materials.
const FACTORIES: &[(&str, i64, Cost)] = &[
    (
        "miner",
        4,
        &[
            ("structural_frame", 8),
            ("circuit_board", 2),
            ("servo_motor", 2),
        ],
    ),
    (
        "smelter",
        6,
        &[
            ("structural_frame", 12),
            ("heat_coil", 4),
            ("refractory_brick", 6),
        ],
    ),
    (
        "assembler",
        8,
        &[
            ("structural_frame", 8),
            ("iron_ingot", 10),
            ("copper_wire", 8),
        ],
    ),
];

struct Recipe {
    station: &'static str,
    kind: &'static str,
    units: i64,
    power: i64,
    cost: Cost,
    waste: Option<&'static str>,
}

impl Recipe {
    fn id(&self) -> String {
        format!("recipe.{}.{}", self.station, self.kind)
    }
}

const RECIPES: &[Recipe] = &[
    Recipe {
        station: "smelter",
        kind: "iron_ingot",
        units: 3,
        power: 8,
        cost: &[("iron_ore", 4), ("carbon_fuel", 1)],
        waste: Some("slag"),
    },
    Recipe {
        station: "smelter",
        kind: "copper_wire",
        units: 4,
        power: 6,
        cost: &[("copper_ore", 3)],
        waste: None,
    },
    Recipe {
        station: "smelter",
        kind: "polymer_resin",
        units: 2,
        power: 7,
        cost: &[("carbon_fuel", 2), ("silicate_ore", 2)],
        waste: Some("waste_resin"),
    },
    Recipe {
        station: "smelter",
        kind: "alloy_plate",
        units: 2,
        power: 9,
        cost: &[("iron_ingot", 2), ("copper_wire", 2)],
        waste: Some("slag"),
    },
    Recipe {
        station: "assembler",
        kind: "gear",
        units: 1,
        power: 4,
        cost: &[("iron_ingot", 2)],
        waste: None,
    },
    Recipe {
        station: "assembler",
        kind: "control_chip",
        units: 1,
        power: 6,
        cost: &[("copper_wire", 4), ("polymer_resin", 2)],
        waste: Some("waste_resin"),
    },
    Recipe {
        station: "assembler",
        kind: "motor_mk1",
        units: 1,
        power: 7,
        cost: &[("gear", 2), ("copper_wire", 3)],
        waste: None,
    },
    Recipe {
        station: "assembler",
        kind: "logistics_drone",
        units: 1,
        power: 12,
        cost: &[("motor_mk1", 2), ("control_chip", 1), ("iron_ingot", 2)],
        waste: Some("assembly_scrap"),
    },
    Recipe {
        station: "assembler",
        kind: "sensor_pack",
        units: 1,
        power: 8,
        cost: &[("control_chip", 1), ("copper_wire", 2)],
        waste: Some("calibration_scrap"),
    },
    Recipe {
        station: "assembler",
        kind: "module_rack",
        units: 1,
        power: 10,
        cost: &[("sensor_pack", 2), ("control_chip", 1)],
        waste: Some("precision_scrap"),
    },
    Recipe {
        station: "assembler",
        kind: "factory_core",
        units: 1,
        power: 14,
        cost: &[("module_rack", 1), ("alloy_plate", 3)],
        waste: Some("structural_waste"),
    },
];

// Product kind, module category, maximum stack, tradability.
const PRODUCTS: &[(&str, &str, u32, bool)] = &[
    ("iron_ingot", "material", 500, true),
    ("alloy_plate", "material", 400, true),
    ("control_chip", "component", 200, true),
    ("motor_mk1", "component", 128, true),
    ("logistics_drone", "finished", 32, true),
    ("sensor_pack", "component", 96, true),
    ("module_rack", "finished", 48, true),
    ("factory_core", "infrastructure", 24, false),
];

#[test]
fn industrial_guest_vectors_cover_every_shipped_module_and_validator_choice() {
    let mut ids = BTreeSet::new();
    let recipes = m4_default_recipe_profiles();
    let profiles = m4_default_product_profiles();
    for &(station, _, _) in FACTORIES {
        assert!(ids.insert(format!("m4.factory.{station}.mk1")));
    }
    let mut unvalidated = BTreeSet::new();
    for r in RECIPES {
        let id = r.id();
        let profile = recipes
            .iter()
            .find(|p| p.recipe_id == id)
            .expect("missing recipe");
        assert!(
            profile
                .preferred_factory_tags
                .iter()
                .any(|tag| tag == r.station),
            "{id}"
        );
        assert!(ids.insert(format!("m4.{id}")));
        if World::builtin_product_module_for_kind(r.kind).is_none() {
            unvalidated.insert(r.kind);
        }
    }
    assert_eq!(
        unvalidated,
        BTreeSet::from(["copper_wire", "gear", "polymer_resin"])
    );
    for &(kind, category, _, tradable) in PRODUCTS {
        let id = format!("m4.product.{category}.{kind}");
        assert_eq!(
            World::builtin_product_module_for_kind(kind),
            Some(id.as_str())
        );
        assert!(RECIPES.iter().any(|r| r.kind == kind));
        assert_eq!(
            profiles
                .iter()
                .find(|p| p.product_id == kind)
                .unwrap()
                .tradable,
            tradable
        );
        assert!(ids.insert(id));
    }
    let installed = m4_bootstrap_module_ids();
    assert_eq!(ids.len(), installed.len());
    assert_eq!(ids, installed.into_iter().map(str::to_owned).collect());
}

fn stacks(cost: Cost, factor: i64) -> Vec<super::MaterialStack> {
    cost.iter()
        .map(|&(kind, n)| super::MaterialStack::new(kind, n * factor))
        .collect()
}

impl Recipe {
    fn two_batches(&self) -> super::RecipeExecutionPlan {
        super::RecipeExecutionPlan::accepted(
            2,
            stacks(self.cost, 2),
            vec![super::MaterialStack::new(self.kind, 2 * self.units)],
            self.waste
                .into_iter()
                .map(|kind| super::MaterialStack::new(kind, 2))
                .collect(),
            2 * self.power,
            1,
        )
    }
}

#[test]
fn industrial_guest_batch_projection_keeps_the_admitted_plan_and_rejects_excess() {
    use super::{Action, EconomyActionResolution, RejectReason};
    use crate::domains::industrial::industrial_recipe_decision::interpret_recipe_execution_plan;
    for r in RECIPES {
        let factory = format!("factory.{}.mk1", r.station);
        let project = |desired| {
            interpret_recipe_execution_plan("builder", &factory, &r.id(), desired, r.two_batches())
        };
        let EconomyActionResolution::Resolved(Action::ScheduleRecipe {
            requester_agent_id,
            factory_id,
            recipe_id,
            plan,
            logistics_route_ids,
            logistics_path_ids,
        }) = project(3)
        else {
            panic!("{} lost an admissible plan", r.id())
        };
        assert_eq!(plan, r.two_batches());
        assert_eq!(factory_id, factory);
        assert_eq!(recipe_id, r.id());
        assert_eq!(requester_agent_id, "builder");
        assert!(logistics_route_ids.is_empty() && logistics_path_ids.is_empty());
        assert!(matches!(
            project(1),
            EconomyActionResolution::Rejected(RejectReason::RuleDenied { .. })
        ));
    }
}

// tier_full(wasm_fixture): Materialize all M4 factory, recipe and product artifacts for Wasmtime.
#[cfg(all(feature = "wasmtime", feature = "test_tier_full"))]
pub(crate) mod real {
    use super::*;
    use crate::domains::industrial::{
        economy::{EconomyActionResolution, ModuleCallFailure, ModuleOutput, ModuleSandbox},
        industrial_factory_decision::{FactoryBuildModuleOutcome, resolve_factory_build_output},
        industrial_product_decision::resolve_product_validation_output,
        industrial_recipe_decision::resolve_recipe_execution_output,
    };
    use crate::{Action, RejectReason};
    use oasis7_agent_api::{
        FactoryBuildDecision, FactoryBuildRequest, FactoryModuleSpec, MaterialStack,
        ProductValidationRequest, RecipeExecutionPlan, RecipeExecutionRequest,
    };
    use oasis7_wasm_abi::ModuleCallRequest;
    use oasis7_wasm_executor::WasmExecutor;

    // Capture the real guest output once. Hot evaluates with the production
    // request encoder. Reuse that output at the Paged resolver boundary.
    struct Guest<'a> {
        wasm: &'a mut WasmExecutor,
        expected: &'a str,
        output: Option<ModuleOutput>,
    }

    impl<'a> Guest<'a> {
        fn new(wasm: &'a mut WasmExecutor, expected: &'a str) -> Self {
            Self {
                wasm,
                expected,
                output: None,
            }
        }
    }

    impl ModuleSandbox for Guest<'_> {
        fn call(&mut self, req: &ModuleCallRequest) -> Result<ModuleOutput, ModuleCallFailure> {
            assert!(self.output.is_none(), "duplicate industrial call");
            assert_eq!(req.module_id, self.expected);
            assert_eq!(req.wasm_hash, crate::util::sha256_hex(&req.wasm_bytes));
            assert!(
                crate::m4_builtin_manifest_hash_tokens(self.expected)
                    .unwrap()
                    .contains(&req.wasm_hash)
            );
            let out = self.wasm.call(req)?;
            assert!(
                out.new_state.is_none() && out.effects.is_empty() && out.tick_lifecycle.is_none()
            );
            assert_eq!(out.emits.len(), 1);
            self.output = Some(out.clone());
            Ok(out)
        }
    }

    pub(crate) fn factories(world: &mut World, wasm: &mut WasmExecutor) {
        for &(station, power, cost) in FACTORIES {
            let id = format!("factory.{station}.mk1");
            let module = format!("m4.{id}");
            let spec = FactoryModuleSpec {
                factory_id: id.clone(),
                display_name: station.into(),
                tier: 1,
                tags: vec![station.into()],
                build_cost: vec![],
                build_time_ticks: 99,
                base_power_draw: 1,
                recipe_slots: 1,
                throughput_bps: 10_000,
                maintenance_per_tick: 1,
            };
            for (available, expected) in [
                (power, FactoryBuildDecision::accepted(stacks(cost, 1), 1)),
                (
                    power - 1,
                    FactoryBuildDecision::rejected(format!(
                        "insufficient power required={power} available={}",
                        power - 1
                    )),
                ),
            ] {
                let req = FactoryBuildRequest {
                    factory_id: id.clone(),
                    site_id: "site".into(),
                    builder: "builder".into(),
                    available_inputs: stacks(cost, 1),
                    available_inputs_by_ledger: None,
                    available_power: available,
                };
                let mut guest = Guest::new(wasm, &module);
                let hot = world
                    .evaluate_factory_build_with_module(&module, 1, &req, &mut guest)
                    .unwrap();
                assert_eq!(hot, expected, "{id}");
                let paged = resolve_factory_build_output(&spec, &guest.output.unwrap()).unwrap();
                match paged {
                    FactoryBuildModuleOutcome::CandidateSpec(actual) => {
                        assert!(expected.accepted);
                        assert_eq!(actual.build_cost, expected.consume);
                        assert_eq!(actual.build_time_ticks, 1);
                    }
                    FactoryBuildModuleOutcome::Rejected(RejectReason::RuleDenied { .. }) => {
                        assert!(!expected.accepted)
                    }
                    _ => panic!("unexpected rejection for {id}"),
                }
            }
        }
    }

    pub(crate) fn recipes(world: &mut World, wasm: &mut WasmExecutor) {
        for r in RECIPES {
            let id = r.id();
            let module = format!("m4.{id}");
            let factory = format!("factory.{}.mk1", r.station);
            let (first, units) = r.cost[0];
            // Same desired count, different limiting resource. Missing stock
            // wins over insufficient power when both would yield zero.
            for (inputs, available, expected) in [
                (stacks(r.cost, 2), 3 * r.power, r.two_batches()),
                (stacks(r.cost, 3), 3 * r.power - 1, r.two_batches()),
                (
                    vec![],
                    0,
                    RecipeExecutionPlan::rejected(format!(
                        "insufficient material kind={first} required_per_batch={units} available=0"
                    )),
                ),
            ] {
                let req = RecipeExecutionRequest {
                    recipe_id: id.clone(),
                    factory_id: factory.clone(),
                    desired_batches: 3,
                    available_inputs: inputs,
                    available_inputs_by_ledger: None,
                    available_power: available,
                    deterministic_seed: 17,
                };
                let mut guest = Guest::new(wasm, &module);
                let hot = world
                    .evaluate_recipe_with_module(&module, 2, &req, &mut guest)
                    .unwrap();
                assert_eq!(hot, expected, "{id}");
                let paged = resolve_recipe_execution_output(
                    "builder",
                    &factory,
                    &id,
                    3,
                    &guest.output.unwrap(),
                )
                .unwrap();
                match paged {
                    EconomyActionResolution::Resolved(Action::ScheduleRecipe { plan, .. }) => {
                        assert!(!expected.is_rejected());
                        assert_eq!(plan, expected);
                    }
                    EconomyActionResolution::Rejected(RejectReason::RuleDenied { .. }) => {
                        assert!(expected.is_rejected())
                    }
                    _ => panic!("unexpected resolution for {id}"),
                }
            }
        }
    }

    pub(crate) fn products(world: &mut World, wasm: &mut WasmExecutor) {
        for kind in ["copper_wire", "gear", "polymer_resin"] {
            assert_eq!(world.resolve_product_module_for_stack(kind), None);
        }
        for &(kind, category, limit, tradable) in PRODUCTS {
            let module = format!("m4.product.{category}.{kind}");
            assert_eq!(
                world.resolve_product_module_for_stack_ref(kind),
                Some(module.as_str())
            );
            for index in [None, Some(0)] {
                for amount in [i64::from(limit), i64::from(limit) + 1] {
                    let req = ProductValidationRequest {
                        product_id: kind.into(),
                        stack: MaterialStack::new(kind, amount),
                        deterministic_seed: 19,
                    };
                    let mut guest = Guest::new(wasm, &module);
                    let hot = world
                        .evaluate_product_with_module(&module, 3, index, &req, &mut guest)
                        .unwrap();
                    assert_eq!(hot.product_id, kind);
                    assert_eq!(hot.stack_limit, limit);
                    assert_eq!(hot.tradable, tradable);
                    assert_eq!(hot.accepted, amount <= i64::from(limit));
                    let paged = resolve_product_validation_output(
                        "builder",
                        &module,
                        &req.stack,
                        &guest.output.unwrap(),
                    )
                    .unwrap();
                    match paged {
                        EconomyActionResolution::Resolved(Action::ValidateProduct {
                            stack,
                            decision,
                            ..
                        }) => {
                            assert!(hot.accepted);
                            assert_eq!(stack, req.stack);
                            assert_eq!(decision, hot);
                        }
                        EconomyActionResolution::Rejected(RejectReason::RuleDenied { .. }) => {
                            assert!(!hot.accepted)
                        }
                        _ => panic!("unexpected resolution for {kind}"),
                    }
                }
            }
        }
    }
}
