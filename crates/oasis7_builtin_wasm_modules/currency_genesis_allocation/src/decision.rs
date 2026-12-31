//! Run after the host checks prior genesis and supply counters. Pass null
//! until ReadInitialSupply, then bind the same ordered plans and config.
//! Keep start_epoch and the original fields by index, with claimed amount
//! zero. The host still checks the ledger, conservation and publication.
//! Both full envelopes must fit 65,536 bytes. Never rank separate pages.
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    bucket_id: String,
    ratio_bps: u32,
    recipient: String,
    cliff_epochs: u64,
    linear_unlock_epochs: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    plans: Vec<Plan>,
    #[serde(deserialize_with = "Option::deserialize")]
    initial_supply: Option<String>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Share {
    index: usize,
    allocated_amount: String,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    EmptyPlans,
    EmptyBucket { index: usize },
    DuplicateBucket { index: usize },
    EmptyRecipient { index: usize },
    EmptyTreasuryBucket { index: usize },
    NoncanonicalTreasury { index: usize },
    UnsupportedTreasury { index: usize },
    TreasuryLock { index: usize },
    ZeroRatio { index: usize },
    InvalidRatioSum { sum: u64 },
    ReadInitialSupply,
    InvalidAmount,
    ZeroSupply,
    AllocationOverflow { index: usize },
    DistributedOverflow,
    Allocate { shares: Vec<Share> },
}

fn recipient(plan: &Plan, index: usize) -> Result<(), Decision> {
    use self::Decision::*;
    let trimmed = plan.recipient.trim();
    if trimmed.is_empty() {
        return Err(EmptyRecipient { index });
    }
    let Some(raw) = trimmed.strip_prefix("treasury:") else {
        return Ok(());
    };
    let bucket = raw.trim();
    if bucket.is_empty() {
        return Err(EmptyTreasuryBucket { index });
    }
    if raw != bucket || trimmed != plan.recipient.as_str() {
        return Err(NoncanonicalTreasury { index });
    }
    if !matches!(
        bucket,
        "staking_reward_pool"
            | "node_service_reward_pool"
            | "ecosystem_pool"
            | "restricted_starter_claim_liveops_pool"
            | "security_reserve"
    ) {
        return Err(UnsupportedTreasury { index });
    }
    if plan.cliff_epochs != 0 || plan.linear_unlock_epochs != 0 {
        return Err(TreasuryLock { index });
    }
    Ok(())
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
    if input.plans.is_empty() {
        return EmptyPlans;
    }
    let mut seen = BTreeSet::new();
    let mut sum = 0_u64;
    for (index, plan) in input.plans.iter().enumerate() {
        if plan.bucket_id.trim().is_empty() {
            return EmptyBucket { index };
        }
        if !seen.insert(plan.bucket_id.as_str()) {
            return DuplicateBucket { index };
        }
        if let Err(reason) = recipient(plan, index) {
            return reason;
        }
        if plan.ratio_bps == 0 {
            return ZeroRatio { index };
        }
        sum = sum.saturating_add(u64::from(plan.ratio_bps));
    }
    if sum != 10_000 {
        return InvalidRatioSum { sum };
    }
    let Some(value) = input.initial_supply else {
        return ReadInitialSupply;
    };
    let Some(supply) = amount(&value) else {
        return InvalidAmount;
    };
    if supply == 0 {
        return ZeroSupply;
    }

    let mut rows = Vec::with_capacity(input.plans.len());
    let mut distributed = 0_u128;
    for (index, plan) in input.plans.iter().enumerate() {
        let Some(product) = supply.checked_mul(u128::from(plan.ratio_bps)) else {
            return AllocationOverflow { index };
        };
        let share = product / 10_000;
        let Some(next) = distributed.checked_add(share) else {
            return DistributedOverflow;
        };
        distributed = next;
        rows.push((index, plan, share));
    }
    // Ratios sum to 10,000. Each floor loses less than one unit, so a
    // single pass in ratio order always distributes the entire remainder.
    rows.sort_by(|(_, a, _), (_, b, _)| {
        b.ratio_bps
            .cmp(&a.ratio_bps)
            .then_with(|| a.bucket_id.cmp(&b.bucket_id))
    });
    let mut remaining = supply.saturating_sub(distributed);
    for (_, _, share) in &mut rows {
        if remaining == 0 {
            break;
        }
        *share = share.saturating_add(1);
        remaining -= 1;
    }
    rows.sort_by(|a, b| a.1.bucket_id.cmp(&b.1.bucket_id));
    let shares = rows
        .into_iter()
        .map(|(index, _, value)| Share {
            index,
            allocated_amount: value.to_string(),
        })
        .collect();
    Allocate { shares }
}

#[cfg(test)]
mod tests {
    use super::{Decision, Decision::*, Input, Plan, Share, decide};

    fn row(id: &str, ratio_bps: u32) -> Plan {
        Plan {
            bucket_id: id.into(),
            ratio_bps,
            recipient: "owner".into(),
            cliff_epochs: 0,
            linear_unlock_epochs: 0,
        }
    }

    fn run(plans: Vec<Plan>, supply: Option<&str>) -> Decision {
        decide(Input {
            plans,
            initial_supply: supply.map(String::from),
        })
    }

    fn expected(rows: &[(usize, u128)]) -> Decision {
        let shares = rows
            .iter()
            .map(|&(index, value)| Share {
                index,
                allocated_amount: value.to_string(),
            })
            .collect();
        Allocate { shares }
    }

    #[test]
    fn validate_in_source_order_before_requesting_supply() {
        assert_eq!(run(vec![], None), EmptyPlans);
        let blank = run(vec![row(" ", 0)], None);
        assert_eq!(blank, EmptyBucket { index: 0 });
        let mut bad = row("b", 0);
        bad.recipient.clear();
        let duplicate = run(vec![row("b", 10001), bad], None);
        assert_eq!(duplicate, DuplicateBucket { index: 1 });
        let zero = run(vec![row("x", 0)], None);
        assert_eq!(zero, ZeroRatio { index: 0 });
        let low = run(vec![row("x", 9999)], None);
        assert_eq!(low, InvalidRatioSum { sum: 9999 });
        let padded = vec![row("x", 1), row(" x", 9999)];
        assert_eq!(run(padded, None), ReadInitialSupply);
    }

    #[test]
    fn treasury_syntax_precedes_lock_and_ratio_checks() {
        let check = |recipient: &str| {
            let mut plan = row("a", 0);
            plan.recipient = recipient.into();
            plan.cliff_epochs = 1;
            run(vec![plan], None)
        };
        let index = 0;
        assert_eq!(check(" "), EmptyRecipient { index });
        assert_eq!(check(" treasury: "), EmptyTreasuryBucket { index });
        assert_eq!(check("treasury: x"), NoncanonicalTreasury { index });
        assert_eq!(check("treasury:x"), UnsupportedTreasury { index });
        assert_eq!(check("treasury:ecosystem_pool"), TreasuryLock { index });
        assert_eq!(check(" legacy "), ZeroRatio { index });
    }

    #[test]
    fn direct_liveops_funding_requires_immediate_unlock() {
        let mut plan = row("a", 10000);
        plan.recipient = "treasury:restricted_starter_claim_liveops_pool".into();
        plan.linear_unlock_epochs = 1;
        let locked = run(vec![plan], None);
        assert_eq!(locked, TreasuryLock { index: 0 });
        let mut node = row("n", 10000);
        node.recipient = "treasury:node_service_reward_pool".into();
        assert_eq!(run(vec![node], None), ReadInitialSupply);
    }

    #[test]
    fn rounding_prefers_ratio_then_id_and_emits_in_raw_id_order() {
        let plans = vec![row("z", 5000), row("b", 2500), row("a", 2500)];
        let shares = expected(&[(2, 3), (1, 2), (0, 6)]);
        assert_eq!(run(plans, Some("11")), shares);
        let plans = vec![row("z", 6000), row("b", 4000)];
        let shares = expected(&[(1, 0), (0, 2)]);
        assert_eq!(run(plans, Some("2")), shares);
    }

    #[test]
    fn decimal_wire_errors_are_distinct_from_zero_supply() {
        let overflow = "340282366920938463463374607431768211456";
        let one = |value| run(vec![row("x", 10000)], Some(value));
        for bad in ["", "-1", "+1", "01", " 1", overflow] {
            assert_eq!(one(bad), InvalidAmount);
        }
        assert_eq!(one("0"), ZeroSupply);
    }

    #[test]
    fn multiply_before_division_and_report_the_original_index() {
        let safe = u128::MAX / 10000;
        let ok = run(vec![row("x", 10000)], Some(&safe.to_string()));
        assert_eq!(ok, expected(&[(0, safe)]));
        let plans = vec![row("z", 1), row("a", 9999)];
        let error = run(plans, Some(&u128::MAX.to_string()));
        assert_eq!(error, AllocationOverflow { index: 1 });
    }
}
