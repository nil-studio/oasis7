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
