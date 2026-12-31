//! Merge recipe inputs and positive maintenance sinks. Profiles form a
//! paid prefix in positive output order. A missing row is an explicit
//! null, never an implicit substitute for an unpaid or failed read.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Stack {
    kind: String,
    amount: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Order {
    Canonical,
    FirstSeen,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    order: Order,
    consume: Vec<Stack>,
    produce: Vec<Stack>,
    profiles: Vec<Option<Vec<Stack>>>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    ReadProfile { index: usize },
    InvalidPrefix,
    Inputs { stacks: Vec<Stack> },
}

pub fn decide(input: Input) -> Decision {
    let mut merged = BTreeMap::new();
    let mut order = Vec::new();
    let mut add = |kind: String, amount: i64| {
        if !merged.contains_key(&kind) {
            order.push(kind.clone());
        }
        let entry = merged.entry(kind).or_insert(0_i64);
        *entry = entry.saturating_add(amount);
    };
    for stack in input.consume {
        add(stack.kind, stack.amount);
    }
    let mut profiles = input.profiles.into_iter();
    for (index, output) in input.produce.into_iter().enumerate() {
        if output.amount <= 0 {
            continue;
        }
        let Some(profile) = profiles.next() else {
            return Decision::ReadProfile { index };
        };
        if let Some(sinks) = profile {
            for sink in sinks.into_iter().filter(|s| s.amount > 0) {
                add(sink.kind, sink.amount.saturating_mul(output.amount));
            }
        }
    }
    if profiles.next().is_some() {
        return Decision::InvalidPrefix;
    }
    let stacks = match input.order {
        Order::Canonical => merged
            .into_iter()
            .map(|(kind, amount)| Stack { kind, amount })
            .collect(),
        Order::FirstSeen => order
            .into_iter()
            .map(|kind| Stack {
                amount: merged[&kind],
                kind,
            })
            .collect(),
    };
    Decision::Inputs { stacks }
}

#[cfg(test)]
mod tests {
    use super::{Decision, Input, Order, Stack, decide};

    fn stack(kind: &str, amount: i64) -> Stack {
        Stack {
            kind: kind.into(),
            amount,
        }
    }

    fn sample(order: Order, profiles: Vec<Option<Vec<Stack>>>) -> Decision {
        decide(Input {
            order,
            consume: vec![stack("z", 5), stack("a", 0), stack("z", -1)],
            produce: vec![stack("x", 0), stack("y", 1), stack("y", 2)],
            profiles,
        })
    }

    #[test]
    fn profile_indices_follow_the_source_even_for_repeated_outputs() {
        assert_eq!(
            sample(Order::Canonical, vec![]),
            Decision::ReadProfile { index: 1 }
        );
        assert_eq!(
            sample(Order::Canonical, vec![None]),
            Decision::ReadProfile { index: 2 }
        );
        assert_eq!(
            sample(Order::Canonical, vec![None, None, None]),
            Decision::InvalidPrefix
        );
    }

    #[test]
    fn projection_order_only_changes_the_final_iteration() {
        let profiles = || vec![None, Some(vec![stack("m", 2), stack("b", -1), stack("z", 1)])];
        assert_eq!(
            sample(Order::Canonical, profiles()),
            Decision::Inputs {
                stacks: vec![stack("a", 0), stack("m", 4), stack("z", 6)],
            }
        );
        assert_eq!(
            sample(Order::FirstSeen, profiles()),
            Decision::Inputs {
                stacks: vec![stack("z", 6), stack("a", 0), stack("m", 4)],
            }
        );
    }

    #[test]
    fn saturation_is_per_operation_in_source_order() {
        let result = decide(Input {
            order: Order::Canonical,
            consume: vec![stack("a", i64::MAX), stack("a", 2), stack("a", -3)],
            produce: vec![stack("x", 2)],
            profiles: vec![Some(vec![stack("b", i64::MAX)])],
        });
        assert_eq!(
            result,
            Decision::Inputs {
                stacks: vec![stack("a", i64::MAX - 3), stack("b", i64::MAX)],
            }
        );
    }
}
