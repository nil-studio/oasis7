//! Bind each read to the same built-in factory and one-batch recipe.
//! Maintenance is the canonical industrial.recipe_inputs result, including
//! positive product sinks. Only a quote permits the subsequent product and
//! recipe profile reads for the host digest. Read errors abort the operation.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stack {
    kind: String,
    amount: i64,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Read {
    FactoryMissing,
    Factory { build_cost: Vec<Stack> },
    RecipeMissing,
    Recipe { power_required: i64 },
    Maintenance { stacks: Vec<Stack> },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    input_batches: u32,
    reads: Vec<Read>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    ReadFactory,
    ReadRecipe,
    ReadMaintenance,
    InvalidPrefix,
    // Native rejection suffixes after ordinary_starter_.
    InputBatchesInvalid,
    FactoryUnavailable,
    RecipeUnavailable,
    MaterialInvalid,
    MaterialOverflow,
    PowerInvalid,
    Quote {
        materials: BTreeMap<String, i64>,
        electricity: i64,
    },
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;

    if !(1..=16).contains(&input.input_batches) {
        return InputBatchesInvalid;
    }
    let batches = i64::from(input.input_batches);
    let mut reads = input.reads.into_iter();
    let build = match reads.next() {
        None => return ReadFactory,
        Some(Read::FactoryMissing) if reads.len() == 0 => return FactoryUnavailable,
        Some(Read::Factory { build_cost }) => build_cost,
        _ => return InvalidPrefix,
    };
    let power = match reads.next() {
        None => return ReadRecipe,
        Some(Read::RecipeMissing) if reads.len() == 0 => return RecipeUnavailable,
        Some(Read::Recipe { power_required }) => power_required,
        _ => return InvalidPrefix,
    };
    let consume = match reads.next() {
        None => return ReadMaintenance,
        Some(Read::Maintenance { stacks }) if reads.len() == 0 => stacks,
        _ => return InvalidPrefix,
    };
    if consume.windows(2).any(|pair| pair[0].kind >= pair[1].kind) {
        return InvalidPrefix;
    }

    // Validate in factory order first, then scale the maintenance-inclusive
    // inputs. The checked package sum is distinct from the saturating recipe.
    let mut materials = BTreeMap::<String, i64>::new();
    for (stacks, factor) in [(build, 1), (consume, batches)] {
        for stack in stacks {
            if stack.amount <= 0 || stack.kind.is_empty() {
                return MaterialInvalid;
            }
            let Some(amount) = stack.amount.checked_mul(factor) else {
                return MaterialOverflow;
            };
            let value = materials.entry(stack.kind).or_default();
            let Some(total) = value.checked_add(amount) else {
                return MaterialOverflow;
            };
            *value = total;
        }
    }
    let scaled = power.checked_mul(batches);
    let Some(electricity) = scaled.filter(|amount| *amount > 0) else {
        return PowerInvalid;
    };
    Quote {
        materials,
        electricity,
    }
}

#[cfg(test)]
mod tests {
    use super::Decision::*;
    use super::{Decision, Input, Read, Stack, decide};
    use std::collections::BTreeMap;

    fn stack(kind: &str, amount: i64) -> Stack {
        Stack {
            kind: kind.into(),
            amount,
        }
    }

    fn run(input_batches: u32, reads: Vec<Read>) -> Decision {
        decide(Input {
            input_batches,
            reads,
        })
    }

    fn price(batches: u32, build_cost: Vec<Stack>, stacks: Vec<Stack>, power: i64) -> Decision {
        let reads = vec![
            Read::Factory { build_cost },
            Read::Recipe {
                power_required: power,
            },
            Read::Maintenance { stacks },
        ];
        run(batches, reads)
    }

    #[test]
    fn batch_bounds_precede_all_reads() {
        for count in [0, 17, u32::MAX] {
            assert_eq!(run(count, vec![]), InputBatchesInvalid);
        }
        for count in [1, 16] {
            assert_eq!(run(count, vec![]), ReadFactory);
        }
    }

    #[test]
    fn even_invalid_build_costs_wait_for_recipe_and_maintenance() {
        let factory = || Read::Factory {
            build_cost: vec![stack("", 0)],
        };
        assert_eq!(run(1, vec![Read::FactoryMissing]), FactoryUnavailable);
        assert_eq!(run(1, vec![factory()]), ReadRecipe);
        let missing = run(1, vec![factory(), Read::RecipeMissing]);
        assert_eq!(missing, RecipeUnavailable);
        let recipe = Read::Recipe { power_required: 0 };
        assert_eq!(run(1, vec![factory(), recipe]), ReadMaintenance);
    }

    #[test]
    fn prefix_and_canonical_order_are_binding() {
        assert_eq!(run(1, vec![Read::RecipeMissing]), InvalidPrefix);
        let extra = vec![Read::FactoryMissing, Read::RecipeMissing];
        assert_eq!(run(1, extra), InvalidPrefix);
        for next in ["a", "z"] {
            let rows = vec![stack("z", 1), stack(next, 1)];
            assert_eq!(price(1, vec![], rows, 1), InvalidPrefix);
        }
    }

    #[test]
    fn build_once_and_scale_combined_inputs_without_trimming_keys() {
        let build = vec![stack("ore", 2), stack("ore", 3), stack(" ", 1)];
        let rows = vec![stack("oil", 1), stack("ore", 4)];
        let items = [(" ".into(), 1), ("oil".into(), 16), ("ore".into(), 69)];
        let expected = Quote {
            materials: BTreeMap::from(items),
            electricity: 112,
        };
        assert_eq!(price(16, build, rows, 7), expected);
    }

    #[test]
    fn first_material_error_wins_over_later_stacks_and_power() {
        let max = || stack("x", i64::MAX);
        let rows = vec![stack("", 1)];
        let build = vec![max(), stack("x", 1)];
        assert_eq!(price(1, build, rows, 0), MaterialOverflow);
        for bad in [stack("", 1), stack("x", 0), stack("x", -1)] {
            let result = price(2, vec![bad], vec![max()], 0);
            assert_eq!(result, MaterialInvalid);
        }
    }

    #[test]
    fn checked_multiplication_and_cross_source_addition() {
        let max = || vec![stack("x", i64::MAX)];
        assert_eq!(price(2, vec![], max(), 1), MaterialOverflow);
        let sum = price(1, max(), vec![stack("x", 1)], 1);
        assert_eq!(sum, MaterialOverflow);
    }

    #[test]
    fn electricity_must_be_positive_and_fit_after_scaling() {
        for power in [0, -1, i64::MIN, i64::MAX] {
            assert_eq!(price(2, vec![], vec![], power), PowerInvalid);
        }
        let expected = Quote {
            materials: BTreeMap::new(),
            electricity: i64::MAX,
        };
        assert_eq!(price(1, vec![], vec![], i64::MAX), expected);
    }
}
