//! Node service reward shares for one settlement. The host hashes the report,
//! checks prior processing and reads the epoch budget. Check treasury coverage
//! before allocation for a nonzero budget. Resolve accounts in result order,
//! then validate the signed records, uniqueness and ledger as in publication.
//!
//! The complete call envelope must fit the 65,536-byte decision ABI limit.
//! Never truncate or allocate separate pages: both ranking and totals are global.
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settlement {
    node_id: String,
    awarded_points: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    budget: String,
    settlements: Vec<Settlement>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Share {
    node_id: String,
    amount: String,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    InvalidAmount,
    AwardedPointsOverflow,
    Allocate {
        total: String,
        shares: Vec<Share>,
    },
}

fn amount(value: &str) -> Option<u128> {
    if value.len() > 39 || (value.len() > 1 && value.starts_with('0')) {
        return None;
    }
    if !value.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    value.parse().ok()
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    let Some(budget) = amount(&input.budget) else {
        return InvalidAmount;
    };
    let mut rows = input.settlements;
    if budget == 0 {
        return Allocate {
            total: "0".into(),
            shares: Vec::new(),
        };
    }
    rows.retain(|row| row.awarded_points > 0);
    let Some(points) = rows
        .iter()
        .try_fold(0u64, |sum, row| sum.checked_add(row.awarded_points))
    else {
        return AwardedPointsOverflow;
    };
    if points == 0 {
        return Allocate {
            total: "0".into(),
            shares: Vec::new(),
        };
    }

    // Remainder priority is by points, not by the fractional entitlement.
    // Never combine duplicate rows. Keep their rank in the final stable sort.
    rows.sort_by(|left, right| {
        right
            .awarded_points
            .cmp(&left.awarded_points)
            .then_with(|| left.node_id.cmp(&right.node_id))
    });
    let divisor = u128::from(points);
    let mut distributed = 0u128;
    let mut raw = Vec::with_capacity(rows.len());
    for row in rows {
        let weight = u128::from(row.awarded_points);
        // Both factors in the second product fit u64.
        let base = (budget / divisor).saturating_mul(weight)
            + ((budget % divisor) * weight) / divisor;
        distributed = distributed.saturating_add(base);
        raw.push((row.node_id, base));
    }
    // The sum of fractional parts is strictly less than the row count.
    let mut remaining = budget.saturating_sub(distributed);
    for (_, value) in &mut raw {
        if remaining == 0 {
            break;
        }
        *value = value.saturating_add(1);
        remaining -= 1;
    }
    raw.retain(|(_, value)| *value > 0);
    raw.sort_by(|a, b| a.0.cmp(&b.0));
    let shares = raw
        .into_iter()
        .map(|(node_id, value)| Share {
            node_id,
            amount: value.to_string(),
        })
        .collect();
    Allocate {
        total: input.budget,
        shares,
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision, Decision::*, Input, Settlement, Share, decide};

    fn split(budget: &str, rows: &[(&str, u64)]) -> Decision {
        let settlements = rows
            .iter()
            .map(|&(id, awarded_points)| Settlement {
                node_id: id.into(),
                awarded_points,
            })
            .collect();
        decide(Input {
            budget: budget.into(),
            settlements,
        })
    }

    fn expected(total: u128, rows: &[(&str, u128)]) -> Decision {
        Allocate {
            total: total.to_string(),
            shares: rows
                .iter()
                .map(|&(id, amount)| Share {
                    node_id: id.into(),
                    amount: amount.to_string(),
                })
                .collect(),
        }
    }

    #[test]
    fn zero_budget_precedes_overflow_and_no_awards_leave_the_pool_untouched() {
        let overflow = [("z", u64::MAX), ("a", 1)];
        assert_eq!(split("0", &overflow), expected(0, &[]));
        assert_eq!(split("1", &overflow), AwardedPointsOverflow);
        assert_eq!(split("7", &[]), expected(0, &[]));
        assert_eq!(split("7", &[("b", 0)]), expected(0, &[]));
    }

    #[test]
    fn extra_unit_goes_to_more_points_even_with_a_smaller_fraction() {
        let rows = [("a", 1), ("z", 4), ("ignored", 0)];
        assert_eq!(split("9", &rows), expected(9, &[("a", 1), ("z", 8)]));
    }

    #[test]
    fn ties_use_raw_ids_and_zero_allocations_do_not_request_bindings() {
        let rows = [("z", 5), ("b", 5), (" z", 5), ("a", 5)];
        assert_eq!(split("2", &rows), expected(2, &[(" z", 1), ("a", 1)]));
    }

    #[test]
    fn repeated_nodes_are_not_merged_or_rejected_before_publication() {
        let rows = [("n", 1), ("n", 3), ("n", 3)];
        let result = expected(8, &[("n", 4), ("n", 3), ("n", 1)]);
        assert_eq!(split("8", &rows), result);
    }

    #[test]
    fn full_width_budget_and_points_preserve_exact_shares() {
        let budget = u128::MAX;
        let unit = u128::from(u64::MAX) + 2;
        let rows = [("a", u64::MAX - 1), ("b", 1)];
        let result = expected(budget, &[("a", budget - unit), ("b", unit)]);
        assert_eq!(split(&budget.to_string(), &rows), result);
        let even = [("b", 1), ("a", 1)];
        let halves = [("a", budget / 2 + 1), ("b", budget / 2)];
        assert_eq!(split(&budget.to_string(), &even), expected(budget, &halves));
    }

    #[test]
    fn invalid_wire_amount_is_distinct_from_no_rewards() {
        let overflow = "340282366920938463463374607431768211456";
        for value in ["", "01", "+1", "-1", " 0", "1.0", overflow] {
            assert_eq!(split(value, &[]), InvalidAmount);
        }
    }

    #[test]
    fn small_allocations_conserve_budget_and_emit_only_positive_amounts() {
        for a in 0..5 {
            for b in 0..5 {
                for budget in 0u128..25 {
                    let rows = [("b", b), ("a", a)];
                    let Allocate { total, shares } = split(&budget.to_string(), &rows) else {
                        panic!("valid small allocation");
                    };
                    let mut sum = 0u128;
                    for share in shares {
                        let amount = share.amount.parse::<u128>().unwrap();
                        assert!(amount > 0);
                        sum += amount;
                    }
                    assert_eq!(sum, if a + b == 0 { 0 } else { budget });
                    assert_eq!(total, sum.to_string());
                }
            }
        }
    }
}
