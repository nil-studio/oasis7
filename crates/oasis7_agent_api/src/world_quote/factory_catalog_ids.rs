//! Canonical built-in factory kind IDs kept separate from `factory_catalog.rs`
//! so `action_seed_codegen`'s byte fingerprint of `factory_catalog.rs` remains stable.

pub const FACTORY_KIND_SMELTER_MK1: &str = "factory.smelter.mk1";
pub const FACTORY_KIND_ASSEMBLER_MK1: &str = "factory.assembler.mk1";

/// Zero-alloc canonical list of all built-in factory kind IDs supported by
/// [`super::builtin_factory_spec`].
pub const BUILTIN_FACTORY_KIND_IDS: &[&str] =
    &[FACTORY_KIND_SMELTER_MK1, FACTORY_KIND_ASSEMBLER_MK1];

/// Returns `true` if `factory_kind` is an exact canonical built-in factory kind ID.
pub fn is_builtin_factory_kind(factory_kind: &str) -> bool {
    BUILTIN_FACTORY_KIND_IDS.contains(&factory_kind)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world_quote::builtin_factory_spec;

    #[test]
    fn builtin_factory_kind_ids_match_factory_catalog_1_to_1() {
        let mut from_const = std::collections::BTreeSet::new();
        for &kind in BUILTIN_FACTORY_KIND_IDS {
            assert!(from_const.insert(kind), "duplicate factory kind ID: {kind}");
            assert!(is_builtin_factory_kind(kind));
            let spec = builtin_factory_spec(kind, "factory.test").expect("canonical factory kind");
            assert_eq!(spec.factory_id, "factory.test");
            assert!(!spec.display_name.is_empty());
        }

        let catalog_source = include_str!("factory_catalog.rs");
        let mut from_match_arms = std::collections::BTreeSet::new();
        for line in catalog_source.lines() {
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix('"')
                && let Some((literal, after)) = rest.split_once('"')
                && after.trim_start().starts_with("=>")
                && literal.starts_with("factory.")
            {
                assert!(
                    from_match_arms.insert(literal),
                    "duplicate factory_catalog match arm: {literal}"
                );
            }
        }
        assert_eq!(from_const, from_match_arms);
        assert_eq!(BUILTIN_FACTORY_KIND_IDS.len(), 2);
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
