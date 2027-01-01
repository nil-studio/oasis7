//! Protocol gas quote, separate from endogenous transaction charges.
//! The host pins the effective policy epoch and submitted fee options.
//! Amounts use canonical decimal strings to preserve the entire u128 range.
use serde::{Deserialize, Serialize};

const DENOMINATOR: u32 = 10_000;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    base_fee: String,
    #[serde(deserialize_with = "Option::deserialize")]
    priority_tip: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    max_fee: Option<String>,
    gas_base_fee_burn_bps: u32,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    InvalidAmount,
    Overflow,
    MissingLimit,
    BelowRequired,
    ZeroLimit,
    InvalidRate,
    Quoted {
        required_fee: String,
        base_fee: String,
        priority_tip: String,
        burn_amount: String,
        treasury_amount: String,
    },
}

fn amount(s: &str) -> Result<u128, Decision> {
    if s.len() > 39 {
        return Err(Decision::InvalidAmount);
    }
    s.parse::<u128>()
        .ok()
        .filter(|n| n.to_string() == s)
        .ok_or(Decision::InvalidAmount)
}

fn quote(input: Input) -> Result<Decision, Decision> {
    let base = amount(&input.base_fee)?;
    let tip = input
        .priority_tip
        .as_deref()
        .map(amount)
        .transpose()?
        .unwrap_or(0);
    let limit = input.max_fee.as_deref().map(amount).transpose()?;
    let total = base.checked_add(tip).ok_or(Decision::Overflow)?;
    if total > 0 {
        if limit.ok_or(Decision::MissingLimit)? < total {
            return Err(Decision::BelowRequired);
        }
    } else if limit == Some(0) {
        return Err(Decision::ZeroLimit);
    }
    if input.gas_base_fee_burn_bps > DENOMINATOR {
        return Err(Decision::InvalidRate);
    }
    // Only the base can burn. Split before multiplying so even MAX is safe.
    let rate = u128::from(input.gas_base_fee_burn_bps);
    let unit = u128::from(DENOMINATOR);
    let burn = (base / unit) * rate + ((base % unit) * rate) / unit;
    Ok(Decision::Quoted {
        required_fee: total.to_string(),
        base_fee: input.base_fee,
        priority_tip: tip.to_string(),
        burn_amount: burn.to_string(),
        treasury_amount: (total - burn).to_string(),
    })
}

pub fn decide(input: Input) -> Decision {
    quote(input).unwrap_or_else(|failure| failure)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(base: u128, tip: Option<u128>, limit: Option<u128>, rate: u32) -> Decision {
        decide(Input {
            base_fee: base.to_string(),
            priority_tip: tip.map(|value| value.to_string()),
            max_fee: limit.map(|value| value.to_string()),
            gas_base_fee_burn_bps: rate,
        })
    }

    fn split(base: u128, tip: u128, burned: u128) -> Decision {
        Decision::Quoted {
            required_fee: (base + tip).to_string(),
            base_fee: base.to_string(),
            priority_tip: tip.to_string(),
            burn_amount: burned.to_string(),
            treasury_amount: (base + tip - burned).to_string(),
        }
    }

    #[test]
    fn free_accepts_absent_or_positive_limit() {
        assert_eq!(call(0, None, None, 0), split(0, 0, 0));
        assert_eq!(call(0, Some(0), Some(1), 10_000), split(0, 0, 0));
        assert_eq!(call(0, None, Some(0), 10_001), Decision::ZeroLimit);
    }

    #[test]
    fn tip_alone_requires_a_limit_and_never_burns() {
        assert_eq!(call(0, Some(1), None, 10_001), Decision::MissingLimit);
        assert_eq!(call(0, Some(1), Some(1), 10_000), split(0, 1, 0));
    }

    #[test]
    fn overflow_precedes_limit_and_rate() {
        assert_eq!(call(u128::MAX, Some(1), None, u32::MAX), Decision::Overflow);
    }

    #[test]
    fn limit_checks_include_tip_and_precede_rate() {
        assert_eq!(call(4, Some(3), Some(6), 10_001), Decision::BelowRequired);
        assert_eq!(call(4, Some(3), Some(7), 10_001), Decision::InvalidRate);
        assert_eq!(call(0, None, None, u32::MAX), Decision::InvalidRate);
    }

    #[test]
    fn fractional_remainder_goes_to_treasury_with_the_tip() {
        assert_eq!(
            call(10_003, Some(8), Some(10_011), 5000),
            split(10_003, 8, 5001)
        );
        assert_eq!(call(1, None, Some(2), 9999), split(1, 0, 0));
    }

    #[test]
    fn full_width_multiplication_does_not_wrap() {
        let max = u128::MAX;
        assert_eq!(call(max, None, Some(max), 10_000), split(max, 0, max));
        assert_eq!(call(max, None, Some(max), 5000), split(max, 0, max / 2));
        assert_eq!(call(max - 1, Some(1), Some(max), 0), split(max - 1, 1, 0));
    }

    #[test]
    fn reject_noncanonical_amounts() {
        for s in [
            "",
            "00",
            "-1",
            " 1",
            "+1",
            "340282366920938463463374607431768211456",
        ] {
            assert_eq!(amount(s), Err(Decision::InvalidAmount));
        }
    }

    #[test]
    fn nullable_options_must_be_explicit() {
        let mut value = serde_json::json!({
            "base_fee": "0",
            "priority_tip": null,
            "max_fee": null,
            "gas_base_fee_burn_bps": 0
        });
        for field in ["priority_tip", "max_fee"] {
            let mut missing = value.clone();
            missing.as_object_mut().unwrap().remove(field);
            assert!(serde_json::from_value::<Input>(missing).is_err());
        }
        value["assume_paid"] = serde_json::json!(true);
        assert!(serde_json::from_value::<Input>(value).is_err());
    }
}
