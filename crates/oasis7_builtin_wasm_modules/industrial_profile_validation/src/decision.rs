//! Content checks after operator, proposal and field authorization. The host
//! pays for the profile and both factory lookups (staged row before base),
//! binds the old row to the raw key and retains all original event fields.
//! Valid grants neither publication nor authority to execute substitutions.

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

mod substitution {
    //! Substitution profiles grant no execution authority. Keep first-error
    //! order aligned with oasis7_agent_api::recipe_substitution.
    use serde::{Deserialize, Serialize};

    pub const MAX_SUBSTITUTION_RULES: usize = 64;
    pub const MAX_SUBSTITUTION_CHOICES: usize = 32;
    const MAX_REF_BYTES: usize = 256;

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct Reference {
        pub id: String,
        pub version: String,
        pub digest: String,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub enum Rounding {
        Exact,
        Ceil,
    }
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub enum Residual {
        Reject,
        Retain,
    }
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
    pub enum Conversion {
        None,
        Required { converter: Reference },
    }

    /// All causal dimensions are explicit immutable authority references, including
    /// explicit zero/no-impact profiles. Equality of strings alone proves no cause.
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct Impacts {
        pub outputs: Reference,
        pub quality: Reference,
        pub power: Reference,
        pub time: Reference,
        pub byproducts: Reference,
        pub terminal: Reference,
        pub value_class: Reference,
        pub logistics: Reference,
        pub buffer: Reference,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct RuleHeader {
        pub rule: Reference,
        pub recipe: Reference,
        pub input_edge: String,
        pub required_material: Reference,
        pub owner_ledger_path_policy: Reference,
        pub source_unit: String,
        pub target_unit: String,
        /// Source units required per target unit, before explicit source loss.
        pub ratio_numerator: u64,
        pub ratio_denominator: u64,
        pub executable_target_quantum: u64,
        pub rounding: Rounding,
        pub residual: Residual,
        /// Quantization is over this fixed canonical batch/cycle domain.
        pub aggregation_domain: Reference,
        /// Additional source loss units per target unit; must resolve exactly.
        pub source_loss_numerator: u64,
        pub source_loss_denominator: u64,
        pub impacts: Impacts,
        pub disposition_policy: Reference,
        pub recheck_policy: Reference,
    }

    #[derive(Debug, PartialEq, Eq, Serialize)]
    #[serde(rename_all = "snake_case")]
    pub enum Error {
        InvalidReference,
        RecipeMismatch,
        InvalidRatio,
        InvalidUnit,
        InvalidQuantum,
        NonCanonicalSet,
        CapacityExceeded,
    }

    fn reference(value: &str) -> Result<(), Error> {
        if value.is_empty() || value.len() > MAX_REF_BYTES || value.trim() != value {
            return Err(Error::InvalidReference);
        }
        Ok(())
    }
    impl Reference {
        fn validate(&self) -> Result<(), Error> {
            reference(&self.id)?;
            reference(&self.version)?;
            if self.digest.len() != 64
                || !self
                    .digest
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            {
                return Err(Error::InvalidReference);
            }
            Ok(())
        }
    }
    pub(super) fn canonical(values: &[String]) -> Result<(), Error> {
        if values.is_empty() || values.len() > MAX_SUBSTITUTION_CHOICES {
            return Err(Error::CapacityExceeded);
        }
        for value in values {
            reference(value)?;
        }
        if values.windows(2).any(|pair| pair[0] >= pair[1]) {
            return Err(Error::NonCanonicalSet);
        }
        Ok(())
    }
    impl RuleHeader {
        pub(super) fn validate(&self, expected_recipe_id: &str) -> Result<(), Error> {
            for item in [
                &self.rule,
                &self.recipe,
                &self.required_material,
                &self.owner_ledger_path_policy,
                &self.aggregation_domain,
                &self.disposition_policy,
                &self.recheck_policy,
                &self.impacts.outputs,
                &self.impacts.quality,
                &self.impacts.power,
                &self.impacts.time,
                &self.impacts.byproducts,
                &self.impacts.terminal,
                &self.impacts.value_class,
                &self.impacts.logistics,
                &self.impacts.buffer,
            ] {
                item.validate()?;
            }
            if self.recipe.id != expected_recipe_id {
                return Err(Error::RecipeMismatch);
            }
            reference(&self.input_edge)?;
            for unit in [&self.source_unit, &self.target_unit] {
                reference(unit).map_err(|_| Error::InvalidUnit)?;
            }
            if self.ratio_numerator == 0
                || self.ratio_denominator == 0
                || self.source_loss_denominator == 0
            {
                return Err(Error::InvalidRatio);
            }
            if self.executable_target_quantum == 0 {
                return Err(Error::InvalidQuantum);
            }
            Ok(())
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
    #[serde(rename_all = "snake_case")]
    pub enum Field {
        Specs,
        Quality,
        Custody,
        States,
    }

    pub(super) fn materials(values: &[Reference]) -> Result<(), Error> {
        if values.is_empty() || values.len() > MAX_SUBSTITUTION_CHOICES {
            return Err(Error::CapacityExceeded);
        }
        for material in values {
            material.validate()?;
        }
        if values.windows(2).any(|p| p[0].id >= p[1].id) {
            return Err(Error::NonCanonicalSet);
        }
        Ok(())
    }

    pub(super) fn conversion(value: &Conversion) -> Result<(), Error> {
        if let Conversion::Required { converter } = value {
            converter.validate()?;
        }
        Ok(())
    }

    pub(super) fn capacity(count: u64) -> Result<(), Error> {
        if count > MAX_SUBSTITUTION_RULES as u64 {
            return Err(Error::CapacityExceeded);
        }
        Ok(())
    }

    pub(super) fn ordered(ids: &[String]) -> Result<(), Error> {
        capacity(ids.len() as u64)?;
        if ids.windows(2).any(|p| p[0] >= p[1]) {
            return Err(Error::NonCanonicalSet);
        }
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn item(id: &str) -> Reference {
            Reference {
                id: id.into(),
                version: "v1".into(),
                digest: "a".repeat(64),
            }
        }

        fn sample(id: &str) -> RuleHeader {
            RuleHeader {
                rule: item(id),
                recipe: item("r"),
                input_edge: "input".into(),
                required_material: item("ore"),
                owner_ledger_path_policy: item("ledger"),
                source_unit: "kg".into(),
                target_unit: "kg".into(),
                ratio_numerator: 1,
                ratio_denominator: 1,
                executable_target_quantum: 1,
                rounding: Rounding::Exact,
                residual: Residual::Reject,
                aggregation_domain: item("batch"),
                source_loss_numerator: 0,
                source_loss_denominator: 1,
                impacts: Impacts {
                    outputs: item("outputs"),
                    quality: item("quality"),
                    power: item("power"),
                    time: item("time"),
                    byproducts: item("byproducts"),
                    terminal: item("terminal"),
                    value_class: item("value"),
                    logistics: item("logistics"),
                    buffer: item("buffer"),
                },
                disposition_policy: item("disposition"),
                recheck_policy: item("recheck"),
            }
        }

        #[test]
        fn rule_count_before_items_and_strict_id_order_after_items() {
            use super::super::{Decision::*, Input::*, decide};

            let check = |rules: Vec<RuleHeader>, recipe_id: &str| {
                let count = rules.len() as u64;
                match decide(RecipeCount { count }) {
                    ReadRules => {}
                    other => return other,
                }
                let mut rule_ids = Vec::new();
                for rule in rules {
                    let id = rule.rule.id.clone();
                    match decide(RecipeRule {
                        recipe_id: recipe_id.into(),
                        rule: Box::new(rule),
                    }) {
                        ReadChoices { field: Field::Specs } => {}
                        other => return other,
                    }
                    for (field, expected) in [
                        (Field::Specs, ReadChoices { field: Field::Quality }),
                        (Field::Quality, ReadChoices { field: Field::Custody }),
                        (Field::Custody, ReadChoices { field: Field::States }),
                        (Field::States, ReadMaterials),
                    ] {
                        let step = RecipeChoices {
                            field,
                            values: vec!["value".into()],
                        };
                        assert_eq!(decide(step), expected);
                    }
                    let values = vec![item("a"), item("b")];
                    assert_eq!(decide(RecipeMaterials { values }), ReadConversion);
                    let conversion = Conversion::None;
                    assert_eq!(decide(RecipeConversion { conversion }), CheckedRule);
                    rule_ids.push(id);
                }
                decide(RecipeFinish {
                    recipe_id: recipe_id.into(),
                    rule_ids,
                })
            };
            let reject = |error| InvalidSubstitution { error };
            let many = vec![sample(""); 65];
            assert_eq!(check(many, ""), reject(Error::CapacityExceeded));
            assert_eq!(check(vec![sample("a")], ""), reject(Error::RecipeMismatch));
            assert_eq!(check(vec![sample("a"), sample("b")], "r"), Valid);
            let mut rules = vec![sample("a"), sample("a")];
            let bad = reject(Error::NonCanonicalSet);
            assert_eq!(check(rules.clone(), "r"), bad);
            rules[1].source_loss_denominator = 0;
            assert_eq!(check(rules, "r"), reject(Error::InvalidRatio));
        }

        #[test]
        fn all_impact_references_precede_recipe_and_quantum() {
            let mut r = sample("a");
            r.impacts.buffer.digest = "A".repeat(64);
            r.executable_target_quantum = 0;
            assert_eq!(r.validate("bad"), Err(Error::InvalidReference));
            r.impacts.buffer = item("buffer");
            assert_eq!(r.validate("r"), Err(Error::InvalidQuantum));
            r.target_unit = " kg".into();
            assert_eq!(r.validate("r"), Err(Error::InvalidUnit));
        }

        #[test]
        fn sets_require_valid_references_and_canonical_order() {
            let bad = Conversion::Required { converter: item("") };
            assert_eq!(conversion(&bad), Err(Error::InvalidReference));
            let reverse = [item("b"), item("a")];
            assert_eq!(materials(&reverse), Err(Error::NonCanonicalSet));
            let invalid = [item("b"), item("")];
            assert_eq!(materials(&invalid), Err(Error::InvalidReference));
            let too_many = vec!["a".into(); 33];
            assert_eq!(canonical(&too_many), Err(Error::CapacityExceeded));
            let oversize = ["界".repeat(86)];
            assert_eq!(canonical(&oversize), Err(Error::InvalidReference));
        }

        #[test]
        fn largest_lists_fit_individually_in_the_real_envelope() {
            use serde_json::{Value, json};

            let wire = |action: Value| {
                let action = serde_cbor::to_vec(&action).unwrap();
                let envelope = json!({
                    "ctx": {
                        "time": u64::MAX, "module_id": crate::MODULE_ID,
                        "module_version": crate::VERSION, "module_kind": "pure",
                        "module_role": "domain", "stage": "decision_v1"
                    },
                    "action": action
                });
                serde_cbor::to_vec(&envelope).unwrap()
            };
            let ids: Vec<_> = (0..64).map(|i| format!("{i:0256}")).collect();
            let values = &ids[..32];
            let refs: Vec<_> = values
                .iter()
                .map(|id| Reference {
                    version: id.clone(),
                    ..item(id)
                })
                .collect();
            let limit = crate::INPUT_LIMIT;
            let oversized = wire(json!([values, values, values, values]));
            assert!(oversized.len() > limit);
            let check = |action: Value, expected: &str| {
                let request = wire(action);
                assert!(request.len() <= limit);
                let output: Value = serde_cbor::from_slice(&crate::dispatch(&request)).unwrap();
                assert_eq!(output["emits"][0]["payload"]["kind"], expected);
            };
            canonical(values).unwrap();
            materials(&refs).unwrap();
            ordered(&ids).unwrap();
            let choices = json!({"kind": "recipe_choices", "field": "specs", "values": values});
            check(choices, "read_choices");
            let allowed = json!({"kind": "recipe_materials", "values": refs});
            check(allowed, "read_conversion");
            let finish = json!({"kind": "recipe_finish", "recipe_id": ids[0], "rule_ids": ids});
            check(finish, "valid");
        }
    }
}
