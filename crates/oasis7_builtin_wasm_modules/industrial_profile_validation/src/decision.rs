//! Content checks after operator, proposal and field authorization. The host
//! pays for the profile and both factory lookups (staged row before base),
//! binds the old row to the raw key and retains all original event fields.
//! Valid grants neither publication nor authority to execute substitutions.
mod substitution;

use serde::{Deserialize, Serialize};

// Decode typed profiles. Fields without content checks must
// still match their wire types, but do not introduce new rejection rules.
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum LossClass {
    Low,
    Medium,
    High,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Priority {
    Urgent,
    Standard,
}

fn medium() -> LossClass {
    LossClass::Medium
}

fn standard() -> Priority {
    Priority::Standard
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Material {
    kind: String,
    tier: u8,
    category: String,
    stack_limit: i64,
    #[serde(default = "medium", rename = "transport_loss_class")]
    _transport_loss_class: LossClass,
    #[serde(default, rename = "decay_bps_per_tick")]
    _decay_bps_per_tick: i64,
    #[serde(default = "standard", rename = "default_priority")]
    _default_priority: Priority,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Stack {
    #[serde(rename = "kind")]
    _kind: String,
    #[serde(rename = "amount")]
    _amount: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Product {
    product_id: String,
    role_tag: String,
    #[serde(default, rename = "maintenance_sink")]
    _maintenance_sink: Vec<Stack>,
    #[serde(rename = "tradable")]
    _tradable: bool,
    #[serde(default, rename = "unlock_stage")]
    _unlock_stage: String,
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Factory {
    factory_id: String,
    tier: u8,
    recipe_slots: u16,
    #[serde(default)]
    tags: Vec<String>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Material {
        proposal_id: u64,
        profile: Material,
    },
    Product {
        profile: Product,
    },
    // Bind count, each original rule and finally the ordered list of
    // validated IDs to one immutable profile. Never send all rules at once.
    RecipeCount {
        count: u64,
    },
    RecipeRule {
        recipe_id: String,
        rule: Box<substitution::RuleHeader>,
    },
    RecipeChoices {
        field: substitution::Field,
        values: Vec<String>,
    },
    RecipeMaterials {
        values: Vec<substitution::Reference>,
    },
    RecipeConversion {
        conversion: substitution::Conversion,
    },
    RecipeFinish {
        recipe_id: String,
        rule_ids: Vec<String>,
    },
    Factory {
        profile: Factory,
        // Missing evidence must not decode as a paid lookup returning null.
        #[serde(deserialize_with = "Option::deserialize")]
        existing: Option<Factory>,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    InvalidProposal,
    EmptyMaterialKind,
    InvalidMaterialTier,
    EmptyCategory,
    InvalidStackLimit,
    EmptyProductId,
    EmptyRoleTag,
    InvalidSubstitution { error: substitution::Error },
    ReadRules,
    ReadChoices { field: substitution::Field },
    ReadMaterials,
    ReadConversion,
    CheckedRule,
    EmptyRecipeId,
    EmptyFactoryId,
    InvalidFactoryTier,
    InvalidRecipeSlots,
    FactoryConflict,
    Valid,
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::substitution::Field;
    match input {
        Input::Material {
            proposal_id,
            profile,
        } => {
            if proposal_id == 0 {
                InvalidProposal
            } else if profile.kind.trim().is_empty() {
                EmptyMaterialKind
            } else if profile.tier == 0 {
                InvalidMaterialTier
            } else if profile.category.trim().is_empty() {
                EmptyCategory
            } else if profile.stack_limit <= 0 {
                InvalidStackLimit
            } else {
                Valid
            }
        }
        Input::Product { profile } => {
            if profile.product_id.trim().is_empty() {
                EmptyProductId
            } else if profile.role_tag.trim().is_empty() {
                EmptyRoleTag
            } else {
                Valid
            }
        }
        Input::RecipeCount { count } => match substitution::capacity(count) {
            Ok(()) => ReadRules,
            Err(error) => InvalidSubstitution { error },
        },
        Input::RecipeRule { recipe_id, rule } => match rule.validate(&recipe_id) {
            Ok(()) => ReadChoices { field: Field::Specs },
            Err(error) => InvalidSubstitution { error },
        },
        Input::RecipeChoices { field, values } => match substitution::canonical(&values) {
            Err(error) => InvalidSubstitution { error },
            Ok(()) => match field {
                Field::Specs => ReadChoices { field: Field::Quality },
                Field::Quality => ReadChoices { field: Field::Custody },
                Field::Custody => ReadChoices { field: Field::States },
                Field::States => ReadMaterials,
            },
        },
        Input::RecipeMaterials { values } => match substitution::materials(&values) {
            Ok(()) => ReadConversion,
            Err(error) => InvalidSubstitution { error },
        },
        Input::RecipeConversion { conversion } => match substitution::conversion(&conversion) {
            Ok(()) => CheckedRule,
            Err(error) => InvalidSubstitution { error },
        },
        Input::RecipeFinish {
            recipe_id,
            rule_ids,
        } => {
            if let Err(error) = substitution::ordered(&rule_ids) {
                InvalidSubstitution { error }
            } else if recipe_id.trim().is_empty() {
                EmptyRecipeId
            } else {
                Valid
            }
        }
        Input::Factory { profile, existing } => {
            if profile.factory_id.trim().is_empty() {
                EmptyFactoryId
            } else if profile.tier == 0 {
                InvalidFactoryTier
            } else if profile.recipe_slots == 0 {
                InvalidRecipeSlots
            } else if existing.is_some_and(|old| old != profile) {
                FactoryConflict
            } else {
                Valid
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision::*, Input, decide};
    use serde_json::{Value, from_value, json};

    #[test]
    fn material_checks_are_ordered_and_stack_limit_is_signed() {
        let check = |proposal_id: u64, kind: &str, tier: u8, category: &str, stack_limit: i64| {
            let profile = from_value(json!({
                "kind": kind, "tier": tier, "category": category,
                "stack_limit": stack_limit, "decay_bps_per_tick": i64::MIN
            }))
            .unwrap();
            decide(Input::Material {
                proposal_id,
                profile,
            })
        };
        assert_eq!(check(0, "", 0, "", 0), InvalidProposal);
        assert_eq!(check(1, "\u{3000}", 0, "", 0), EmptyMaterialKind);
        assert_eq!(check(1, "m", 0, "", 0), InvalidMaterialTier);
        assert_eq!(check(1, "m", 1, "\t", 0), EmptyCategory);
        assert_eq!(check(1, "m", 1, "c", i64::MIN), InvalidStackLimit);
        assert_eq!(check(1, "m", 1, "c", 0), InvalidStackLimit);
        assert_eq!(check(1, " m ", 1, "c", 1), Valid);
        assert_eq!(check(u64::MAX, "m", u8::MAX, "c", i64::MAX), Valid);
    }

    #[test]
    fn product_only_checks_id_then_role() {
        let check = |id: &str, role: &str| {
            let profile = from_value(json!({
                "product_id": id, "role_tag": role, "tradable": false,
                "maintenance_sink": [{"kind": "", "amount": -1}]
            }))
            .unwrap();
            decide(Input::Product { profile })
        };
        assert_eq!(check(" ", ""), EmptyProductId);
        assert_eq!(check("p", "\n"), EmptyRoleTag);
        assert_eq!(check("p", " r "), Valid);
    }

    #[test]
    fn legacy_recipe_without_rules_still_requires_an_id() {
        assert_eq!(decide(Input::RecipeCount { count: 0 }), ReadRules);
        let check = |id: &str| {
            decide(Input::RecipeFinish {
                recipe_id: id.into(),
                rule_ids: Vec::new(),
            })
        };
        assert_eq!(check("\t"), EmptyRecipeId);
        assert_eq!(check(" r "), Valid);
    }

    fn factory(id: &str, tier: u8, slots: u16, tags: &[&str]) -> Value {
        json!({"factory_id": id, "tier": tier, "recipe_slots": slots, "tags": tags})
    }

    #[test]
    fn factory_fields_precede_exact_equality_including_tag_order() {
        let old = factory(" f ", 2, 3, &["a", "b"]);
        let check = |profile: Value| {
            let input = json!({"kind": "factory", "profile": profile, "existing": old});
            decide(from_value(input).unwrap())
        };
        assert_eq!(check(factory(" ", 0, 0, &[])), EmptyFactoryId);
        assert_eq!(check(factory(" f ", 0, 0, &[])), InvalidFactoryTier);
        assert_eq!(check(factory(" f ", 2, 0, &[])), InvalidRecipeSlots);
        assert_eq!(check(old.clone()), Valid);
        for changed in [
            factory("f", 2, 3, &["a", "b"]),
            factory(" f ", 1, 3, &["a", "b"]),
            factory(" f ", 2, 4, &["a", "b"]),
            factory(" f ", 2, 3, &["b", "a"]),
        ] {
            assert_eq!(check(changed), FactoryConflict);
        }
    }

    #[test]
    fn factory_requires_explicit_lookup_evidence() {
        let profile = factory("f", u8::MAX, u16::MAX, &[]);
        let mut request = json!({"kind": "factory", "profile": profile});
        assert!(from_value::<Input>(request.clone()).is_err());
        request["existing"] = Value::Null;
        assert_eq!(decide(from_value(request).unwrap()), Valid);
    }
}
