//! One internal epoch or one step of a policy projection. The host chooses
//! the effective config, supplies the paid epoch snapshot and enforces
//! genesis, time, uniqueness, supply and conservation before publication.
//! This guest does not authorize externally submitted issuance actions.
use serde::{Deserialize, Serialize};

const BPS: u32 = 10_000;

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Mode {
    Project {},
    Issue {
        staking_reward_bps: u32,
        node_service_reward_bps: u32,
        ecosystem_pool_bps: u32,
        security_reserve_bps: u32,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    pub mode: Mode,
    pub circulating_supply: String,
    pub total_supply: String,
    #[serde(deserialize_with = "Option::deserialize")]
    pub max_supply: Option<String>,
    pub actual_stake_ratio_bps: u32,
    pub target_stake_ratio_bps: u32,
    pub stake_feedback_gain_bps: u32,
    pub base_rate_bps: u32,
    pub min_rate_bps: u32,
    pub max_rate_bps: u32,
    pub epochs_per_year: u32,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    InvalidAmount,
    SkipAboveCap,
    InvalidStake,
    ZeroFrequency,
    InvalidBounds,
    IssuanceOverflow,
    ProjectionOverflow,
    InvalidSplit,
    Projection {
        total_supply: String,
    },
    Issue {
        rate_bps: u32,
        issued: String,
        staking: String,
        node_service: String,
        ecosystem: String,
        security_reserve: String,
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
    let Some(total) = amount(&input.total_supply) else {
        return Decision::InvalidAmount;
    };
    let Some(circulating) = amount(&input.circulating_supply) else {
        return Decision::InvalidAmount;
    };
    let room = match input.max_supply.as_deref() {
        None => u128::MAX,
        Some(value) => {
            let Some(cap) = amount(value) else {
                return Decision::InvalidAmount;
            };
            // An already over-cap endogenous epoch produces no event. A
            // projection still validates the rate and projects zero growth.
            if total > cap && matches!(input.mode, Mode::Issue { .. }) {
                return Decision::SkipAboveCap;
            }
            cap.saturating_sub(total)
        }
    };
    if input.epochs_per_year == 0 && matches!(input.mode, Mode::Project {}) {
        return Decision::ZeroFrequency;
    }
    if input.actual_stake_ratio_bps > BPS {
        return Decision::InvalidStake;
    }
    if input.epochs_per_year == 0 {
        return Decision::ZeroFrequency;
    }
    if input.min_rate_bps > input.max_rate_bps {
        return Decision::InvalidBounds;
    }

    // All three operands are u32. Signed division truncates towards zero.
    let gap = i128::from(input.target_stake_ratio_bps) - i128::from(input.actual_stake_ratio_bps);
    let feedback = gap * i128::from(input.stake_feedback_gain_bps) / i128::from(BPS);
    let rate = (i128::from(input.base_rate_bps) + feedback).clamp(
        i128::from(input.min_rate_bps),
        i128::from(input.max_rate_bps),
    ) as u32;
    let Some(numerator) = circulating.checked_mul(u128::from(rate)) else {
        return Decision::IssuanceOverflow;
    };
    let denominator = u128::from(input.epochs_per_year) * u128::from(BPS);
    let issued = (numerator / denominator).min(room);
    let Mode::Issue {
        staking_reward_bps,
        node_service_reward_bps,
        ecosystem_pool_bps,
        security_reserve_bps,
    } = input.mode
    else {
        return match total.checked_add(issued) {
            Some(next) => Decision::Projection {
                total_supply: next.to_string(),
            },
            None => Decision::ProjectionOverflow,
        };
    };
    let sum = u64::from(staking_reward_bps)
        + u64::from(node_service_reward_bps)
        + u64::from(ecosystem_pool_bps)
        + u64::from(security_reserve_bps);
    if sum != u64::from(BPS) {
        return Decision::InvalidSplit;
    }

    // The three floors cannot sum to more than the issued amount. The
    // security reserve absorbs their remainder, even at a nominal zero share.
    let share = |bps: u32| issued.saturating_mul(u128::from(bps)) / u128::from(BPS);
    let staking = share(staking_reward_bps);
    let node = share(node_service_reward_bps);
    let ecosystem = share(ecosystem_pool_bps);
    Decision::Issue {
        rate_bps: rate,
        issued: issued.to_string(),
        staking: staking.to_string(),
        node_service: node.to_string(),
        ecosystem: ecosystem.to_string(),
        security_reserve: (issued - staking - node - ecosystem).to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision, Input, Mode, decide};

    fn epoch() -> Input {
        Input {
            mode: Mode::Issue {
                staking_reward_bps: 2500,
                node_service_reward_bps: 2500,
                ecosystem_pool_bps: 2500,
                security_reserve_bps: 2500,
            },
            circulating_supply: "10100".into(),
            total_supply: "10100".into(),
            max_supply: None,
            actual_stake_ratio_bps: 5001,
            target_stake_ratio_bps: 5000,
            stake_feedback_gain_bps: 9999,
            base_rate_bps: 100,
            min_rate_bps: 0,
            max_rate_bps: 200,
            epochs_per_year: 1,
        }
    }

    #[test]
    fn negative_feedback_truncates_toward_zero_before_cap_and_split() {
        let mut e = epoch();
        e.max_supply = Some("10107".into());
        let result = Decision::Issue {
            rate_bps: 100,
            issued: "7".into(),
            staking: "1".into(),
            node_service: "1".into(),
            ecosystem: "1".into(),
            security_reserve: "4".into(),
        };
        assert_eq!(decide(e), result);
    }

    #[test]
    fn projection_and_endogenous_over_cap_are_distinct() {
        let mut e = epoch();
        e.max_supply = Some("1".into());
        assert_eq!(decide(e), Decision::SkipAboveCap);
        let mut e = epoch();
        e.max_supply = Some("1".into());
        e.mode = Mode::Project {};
        let result = Decision::Projection {
            total_supply: "10100".into(),
        };
        assert_eq!(decide(e), result);
    }

    #[test]
    fn arithmetic_errors_do_not_become_zero_issuance() {
        let mut e = epoch();
        e.circulating_supply = u128::MAX.to_string();
        assert_eq!(decide(e), Decision::IssuanceOverflow);
        let mut e = epoch();
        e.total_supply = u128::MAX.to_string();
        e.mode = Mode::Project {};
        assert_eq!(decide(e), Decision::ProjectionOverflow);
        let mut e = epoch();
        e.epochs_per_year = 0;
        e.actual_stake_ratio_bps = 10001;
        assert_eq!(decide(e), Decision::InvalidStake);
        let mut e = epoch();
        e.mode = Mode::Project {};
        e.epochs_per_year = 0;
        e.actual_stake_ratio_bps = 10001;
        assert_eq!(decide(e), Decision::ZeroFrequency);
    }

    #[test]
    fn cap_equality_still_returns_an_epoch_and_zero_reserve_takes_dust() {
        let mut e = epoch();
        e.max_supply = Some(e.total_supply.clone());
        let result = Decision::Issue {
            rate_bps: 100,
            issued: "0".into(),
            staking: "0".into(),
            node_service: "0".into(),
            ecosystem: "0".into(),
            security_reserve: "0".into(),
        };
        assert_eq!(decide(e), result);

        let mut e = epoch();
        e.mode = Mode::Issue {
            staking_reward_bps: 3333,
            node_service_reward_bps: 3333,
            ecosystem_pool_bps: 3334,
            security_reserve_bps: 0,
        };
        let result = Decision::Issue {
            rate_bps: 100,
            issued: "101".into(),
            staking: "33".into(),
            node_service: "33".into(),
            ecosystem: "33".into(),
            security_reserve: "2".into(),
        };
        assert_eq!(decide(e), result);
    }

    #[test]
    fn invalid_amount_is_not_a_cap_or_an_empty_balance() {
        let mut e = epoch();
        e.max_supply = Some("01".into());
        assert_eq!(decide(e), Decision::InvalidAmount);
        let mut e = epoch();
        e.circulating_supply = "+1".into();
        assert_eq!(decide(e), Decision::InvalidAmount);
        let mut e = epoch();
        e.total_supply = "340282366920938463463374607431768211456".into();
        assert_eq!(decide(e), Decision::InvalidAmount);
    }

    #[test]
    fn reject_invalid_split_and_rate_bounds() {
        let mut e = epoch();
        if let Mode::Issue {
            security_reserve_bps,
            ..
        } = &mut e.mode
        {
            *security_reserve_bps = 2499;
        }
        assert_eq!(decide(e), Decision::InvalidSplit);
        let mut e = epoch();
        e.min_rate_bps = 201;
        assert_eq!(decide(e), Decision::InvalidBounds);
    }
}
