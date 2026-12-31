//! Terminal claim amounts after the due decision and refund sink lookup.
//! Bind all amounts to one live claim and keep the Paged diagnostic reserve.
//! The host validates the resulting event, including total versus split,
//! before applying any treasury, supply, account or claim changes.
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bond {
    locked: String,
    restricted: String,
    liquid: String,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Release {
        bond: Bond,
    },
    Reclaim {
        bond: Bond,
        arrears: String,
        penalty_bps: u16,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    InvalidAmount,
    ProvenanceOverflow {
        restricted: String,
        liquid: String,
    },
    ConsumedExceedsLocked {
        consumed: String,
        locked: String,
    },
    Settlement {
        collected: String,
        penalty: String,
        refunded: String,
        restricted: String,
        liquid: String,
    },
}

// Canonical decimal on both sides of the wire, including values beyond u64.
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
    let (bond, reclaim) = match input {
        Input::Release { bond } => (bond, None),
        Input::Reclaim {
            bond,
            arrears,
            penalty_bps,
        } => (bond, Some((arrears, penalty_bps))),
    };
    let Some(locked) = amount(&bond.locked) else {
        return Decision::InvalidAmount;
    };
    let (collected, penalty, refunded) = if let Some((arrears, rate)) = reclaim {
        let Some(due) = amount(&arrears) else {
            return Decision::InvalidAmount;
        };
        let collected = locked.min(due);
        let remaining = locked.saturating_sub(collected);
        // Preserve saturation before division and the stored rate as written.
        let penalty = remaining.saturating_mul(u128::from(rate)) / 10_000;
        (collected, penalty, remaining.saturating_sub(penalty))
    } else {
        (0, 0, locked)
    };

    let Some(restricted) = amount(&bond.restricted) else {
        return Decision::InvalidAmount;
    };
    let Some(liquid) = amount(&bond.liquid) else {
        return Decision::InvalidAmount;
    };
    // The stored total drives settlement. Provenance has its own checked
    // ceiling and determines the split, even on inconsistent historical rows.
    let Some(available) = restricted.checked_add(liquid) else {
        return Decision::ProvenanceOverflow {
            restricted: bond.restricted,
            liquid: bond.liquid,
        };
    };
    let consumed = collected.saturating_add(penalty);
    if consumed > available {
        return Decision::ConsumedExceedsLocked {
            consumed: consumed.to_string(),
            locked: available.to_string(),
        };
    }
    let from_restricted = restricted.min(consumed);
    let from_liquid = consumed.saturating_sub(from_restricted);
    Decision::Settlement {
        collected: collected.to_string(),
        penalty: penalty.to_string(),
        refunded: refunded.to_string(),
        restricted: restricted.saturating_sub(from_restricted).to_string(),
        liquid: liquid.saturating_sub(from_liquid).to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::{Bond, Decision, Input, decide};

    fn bond(locked: u128, restricted: u128, liquid: u128) -> Bond {
        Bond {
            locked: locked.to_string(),
            restricted: restricted.to_string(),
            liquid: liquid.to_string(),
        }
    }

    fn reclaim(bond: Bond, arrears: u128, penalty_bps: u16) -> Decision {
        decide(Input::Reclaim {
            bond,
            arrears: arrears.to_string(),
            penalty_bps,
        })
    }

    fn settlement(
        collected: u128,
        penalty: u128,
        refunded: u128,
        restricted: u128,
        liquid: u128,
    ) -> Decision {
        Decision::Settlement {
            collected: collected.to_string(),
            penalty: penalty.to_string(),
            refunded: refunded.to_string(),
            restricted: restricted.to_string(),
            liquid: liquid.to_string(),
        }
    }

    #[test]
    fn release_preserves_both_sources_and_the_independent_total() {
        let release = |bond| decide(Input::Release { bond });
        let max = u128::MAX;
        let full = release(bond(max, max - 1, 1));
        assert_eq!(full, settlement(0, 0, max, max - 1, 1));
        assert_eq!(release(bond(9, 2, 3)), settlement(0, 0, 9, 2, 3));
    }

    #[test]
    fn collect_first_then_floor_the_penalty_and_spend_restricted_first() {
        let expected = settlement(13, 17, 71, 10, 61);
        assert_eq!(reclaim(bond(101, 40, 61), 13, 2000), expected);
        let spill = settlement(13, 17, 71, 0, 71);
        assert_eq!(reclaim(bond(101, 20, 81), 13, 2000), spill);
    }

    #[test]
    fn arrears_can_exhaust_the_bond_before_any_penalty() {
        let actual = reclaim(bond(8, 3, 5), u128::MAX, u16::MAX);
        assert_eq!(actual, settlement(8, 0, 0, 0, 0));
        let empty = reclaim(bond(0, 0, 0), 1, 1);
        assert_eq!(empty, settlement(0, 0, 0, 0, 0));
    }

    #[test]
    fn wide_product_saturates_before_division() {
        let max = u128::MAX;
        let penalty = max / 10_000;
        let actual = reclaim(bond(max, 0, max), 0, 2000);
        let refund = max - penalty;
        assert_eq!(actual, settlement(0, penalty, refund, 0, refund));
    }

    #[test]
    fn retained_rates_preserve_saturating_charge_and_refund() {
        let max = u128::MAX;
        let actual = reclaim(bond(max, max, 0), max - 10, 20_000);
        assert_eq!(actual, settlement(max - 10, 20, 0, 0, 0));
    }

    #[test]
    fn provenance_sum_is_checked_before_the_consumption_ceiling() {
        let max = u128::MAX;
        let overflow = Decision::ProvenanceOverflow {
            restricted: max.to_string(),
            liquid: "1".into(),
        };
        assert_eq!(reclaim(bond(7, max, 1), 7, 0), overflow);
        let excess = Decision::ConsumedExceedsLocked {
            consumed: "7".into(),
            locked: "5".into(),
        };
        assert_eq!(reclaim(bond(9, 2, 3), 7, 0), excess);
    }

    #[test]
    fn malformed_wire_amounts_are_not_business_rejections() {
        let overflow = "340282366920938463463374607431768211456";
        for value in ["", "00", "+1", "-1", " 1", "1.0", overflow] {
            let mut row = bond(1, 0, 1);
            row.liquid = value.into();
            let release = decide(Input::Release { bond: row });
            assert_eq!(release, Decision::InvalidAmount);
            let invalid = Input::Reclaim {
                bond: bond(1, 0, 1),
                arrears: value.into(),
                penalty_bps: 0,
            };
            assert_eq!(decide(invalid), Decision::InvalidAmount);
        }
    }
}
