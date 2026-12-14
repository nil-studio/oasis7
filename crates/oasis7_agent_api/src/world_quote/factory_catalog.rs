//! Canonical native factory specifications shared by all host entrypoints.
use oasis7_wasm_abi::{FactoryModuleSpec, MaterialStack};

pub const FACTORY_KIND_SMELTER_MK1: &str = "factory.smelter.mk1";
pub const FACTORY_KIND_ASSEMBLER_MK1: &str = "factory.assembler.mk1";

/// Zero-alloc canonical list of all built-in factory kind IDs supported by [`builtin_factory_spec`].
pub const BUILTIN_FACTORY_KIND_IDS: &[&str] =
    &[FACTORY_KIND_SMELTER_MK1, FACTORY_KIND_ASSEMBLER_MK1];

/// Returns `true` if `factory_kind` is an exact canonical built-in factory kind ID.
pub fn is_builtin_factory_kind(factory_kind: &str) -> bool {
    BUILTIN_FACTORY_KIND_IDS.contains(&factory_kind)
}

pub fn builtin_factory_spec(factory_kind: &str, factory_id: &str) -> Option<FactoryModuleSpec> {
    let mut spec = match factory_kind {
        FACTORY_KIND_SMELTER_MK1 => FactoryModuleSpec {
            factory_id: FACTORY_KIND_SMELTER_MK1.to_string(),
            display_name: "Smelter MK1".to_string(),
            tier: 2,
            tags: vec!["smelter".to_string(), "thermal".to_string()],
            build_cost: vec![
                MaterialStack::new("structural_frame", 12),
                MaterialStack::new("heat_coil", 4),
                MaterialStack::new("refractory_brick", 6),
            ],
            build_time_ticks: 1,
            base_power_draw: 20,
            recipe_slots: 2,
            throughput_bps: 10_000,
            maintenance_per_tick: 1,
        },
        FACTORY_KIND_ASSEMBLER_MK1 => FactoryModuleSpec {
            factory_id: FACTORY_KIND_ASSEMBLER_MK1.to_string(),
            display_name: "Assembler MK1".to_string(),
            tier: 3,
            tags: vec!["assembler".to_string(), "precision".to_string()],
            build_cost: vec![
                MaterialStack::new("structural_frame", 8),
                MaterialStack::new("iron_ingot", 10),
                MaterialStack::new("copper_wire", 8),
            ],
            build_time_ticks: 1,
            base_power_draw: 20,
            recipe_slots: 2,
            throughput_bps: 10_000,
            maintenance_per_tick: 1,
        },
        _ => return None,
    };
    spec.factory_id = factory_id.to_string();
    Some(spec)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_factory_kind_ids_match_builtin_factory_spec_1_to_1() {
        let mut unique = std::collections::BTreeSet::new();
        for &kind in BUILTIN_FACTORY_KIND_IDS {
            assert!(unique.insert(kind), "duplicate factory kind ID: {kind}");
            assert!(is_builtin_factory_kind(kind));
            let spec = builtin_factory_spec(kind, "factory.test").expect("canonical factory kind");
            assert_eq!(spec.factory_id, "factory.test");
            assert!(!spec.display_name.is_empty());
        }
        assert_eq!(unique.len(), 2);
    }

    #[test]
    fn builtin_factory_catalog_rejects_aliases_and_noncanonical_ids() {
        for kind in [
            "smelter.mk1",
            "FACTORY.SMELTER.MK1",
            " factory.smelter.mk1",
            "factory.smelter.mk1 ",
            "factory.custom.mk1",
            "",
        ] {
            assert!(
                !is_builtin_factory_kind(kind),
                "unexpected support: {kind:?}"
            );
            assert!(
                builtin_factory_spec(kind, "factory.test").is_none(),
                "unsupported kind {kind:?}"
            );
        }
    }
}
