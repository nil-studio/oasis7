//! Shared conversion policy for RedeemPower and RedeemPowerSigned.
//! Bind the request to the paid, current reserve row (including FIFO writes).
//! The host rejects zero credits before checking the nonce. A quote runs only
//! after those checks and before balance and reserve sufficiency. The full
//! credit amount is burned even when division leaves a remainder.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    pub redeem_credits: u64,
    pub credits_per_power_unit: u64,
    pub min_redeem_power_unit: i64,
    pub max_redeem_power_per_epoch: i64,
    pub redeemed_power_units: i64,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    ZeroCredits,
    InvalidRate,
    BelowConversion,
    GrantedOverflow,
    InvalidMinimum,
    BelowMinimum { granted_power_units: i64 },
    InvalidEpochCap,
    EpochOverflow,
    EpochCapExceeded { next_redeemed: i64 },
    Quote { granted_power_units: i64 },
}

pub fn decide(input: Input) -> Decision {
    if input.redeem_credits == 0 {
        return Decision::ZeroCredits;
    }
    let Some(units) = input
        .redeem_credits
        .checked_div(input.credits_per_power_unit)
    else {
        return Decision::InvalidRate;
    };
    if units == 0 {
        return Decision::BelowConversion;
    }
    let Ok(granted_power_units) = i64::try_from(units) else {
        return Decision::GrantedOverflow;
    };
    if input.min_redeem_power_unit <= 0 {
        return Decision::InvalidMinimum;
    }
    if granted_power_units < input.min_redeem_power_unit {
        return Decision::BelowMinimum {
            granted_power_units,
        };
    }
    if input.max_redeem_power_per_epoch <= 0 {
        return Decision::InvalidEpochCap;
    }
    let Some(next_redeemed) = input.redeemed_power_units.checked_add(granted_power_units) else {
        return Decision::EpochOverflow;
    };
    if next_redeemed > input.max_redeem_power_per_epoch {
        return Decision::EpochCapExceeded { next_redeemed };
    }
    Decision::Quote {
        granted_power_units,
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision, Input, decide};

    #[test]
    fn conversion_precedes_minimum_and_epoch_checks() {
        for (credits, rate, min, cap, redeemed, expected) in [
            (0, 0, 0, 0, 0, Decision::ZeroCredits),
            (1, 0, 0, 0, 0, Decision::InvalidRate),
            (9, 10, 0, 0, 0, Decision::BelowConversion),
            (i64::MAX as u64 + 1, 1, 0, 0, 0, Decision::GrantedOverflow),
            (10, 10, 0, 0, 0, Decision::InvalidMinimum),
            (
                19,
                10,
                2,
                0,
                0,
                Decision::BelowMinimum {
                    granted_power_units: 1,
                },
            ),
            (20, 10, 2, 0, i64::MAX, Decision::InvalidEpochCap),
            (20, 10, 2, 9, i64::MAX - 1, Decision::EpochOverflow),
            (
                20,
                10,
                2,
                9,
                8,
                Decision::EpochCapExceeded { next_redeemed: 10 },
            ),
            (
                29,
                10,
                2,
                9,
                7,
                Decision::Quote {
                    granted_power_units: 2,
                },
            ),
            (
                u64::MAX,
                2,
                1,
                i64::MAX,
                0,
                Decision::Quote {
                    granted_power_units: i64::MAX,
                },
            ),
        ] {
            let input = Input {
                redeem_credits: credits,
                credits_per_power_unit: rate,
                min_redeem_power_unit: min,
                max_redeem_power_per_epoch: cap,
                redeemed_power_units: redeemed,
            };
            assert_eq!(decide(input), expected, "{input:?}");
        }
    }
}
