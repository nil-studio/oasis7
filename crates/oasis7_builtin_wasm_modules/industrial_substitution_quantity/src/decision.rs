//! One whole aggregation domain from the same pinned, validated rule.
//! The host binds the rule identity, domain, key and units to the numeric
//! plan and checks stock, authority and prior consumption before any debit.
use serde::{Deserialize, Serialize};
use std::num::NonZeroU64;

#[derive(Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct Domain {
    id: String,
    version: String,
    digest: String,
}

#[derive(PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Rounding {
    Exact,
    Ceil,
}

#[derive(PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Residual {
    Reject,
    Retain,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ValidatedRule {
    aggregation_domain: Domain,
    source_unit: String,
    target_unit: String,
    executable_target_quantum: NonZeroU64,
    ratio_numerator: NonZeroU64,
    ratio_denominator: NonZeroU64,
    rounding: Rounding,
    residual: Residual,
    source_loss_numerator: u64,
    source_loss_denominator: NonZeroU64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    rule: ValidatedRule,
    domain: Domain,
    domain_key: String,
    source_unit: String,
    target_unit: String,
    total_target: u64,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    InvalidReference,
    DomainMismatch,
    InvalidUnit,
    QuantizationBlocked,
    ArithmeticOverflow,
    Plan {
        source_required: u64,
        source_loss: u64,
        target_executable: u64,
        residual_numerator: u64,
        residual_denominator: u64,
        unmet_target: u64,
    },
}

fn requirement(
    target: u64,
    numerator: NonZeroU64,
    denominator: NonZeroU64,
    rounding: Rounding,
) -> Result<(u64, u64), Decision> {
    // Overflow precedes division even if the mathematical quotient fits.
    let raw = target
        .checked_mul(numerator.get())
        .ok_or(Decision::ArithmeticOverflow)?;
    let quotient = raw / denominator.get();
    let remainder = raw % denominator.get();
    if remainder == 0 {
        return Ok((quotient, 0));
    }
    if rounding == Rounding::Exact {
        return Err(Decision::QuantizationBlocked);
    }
    let rounded = quotient.checked_add(1).ok_or(Decision::ArithmeticOverflow)?;
    Ok((rounded, denominator.get() - remainder))
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    let rule = input.rule;
    let key = input.domain_key;
    if key.is_empty() || key.len() > 256 || key.trim() != key {
        return InvalidReference;
    }
    if input.domain != rule.aggregation_domain {
        return DomainMismatch;
    }
    if input.source_unit != rule.source_unit || input.target_unit != rule.target_unit {
        return InvalidUnit;
    }
    let total = input.total_target;
    if total == 0 || !total.is_multiple_of(rule.executable_target_quantum.get()) {
        return QuantizationBlocked;
    }
    let (source, residual) = match requirement(
        total,
        rule.ratio_numerator,
        rule.ratio_denominator,
        rule.rounding,
    ) {
        Ok(amounts) => amounts,
        Err(error) => return error,
    };
    if residual != 0 && rule.residual == Residual::Reject {
        return QuantizationBlocked;
    }
    // Loss must be integral over the full target, even under Ceil.
    let source_loss = match NonZeroU64::new(rule.source_loss_numerator) {
        None => 0,
        Some(n) => match requirement(total, n, rule.source_loss_denominator, Rounding::Exact) {
            Ok((loss, _)) => loss,
            Err(error) => return error,
        },
    };
    let Some(source_required) = source.checked_add(source_loss) else {
        return ArithmeticOverflow;
    };
    Plan {
        source_required,
        source_loss,
        target_executable: total,
        residual_numerator: residual,
        residual_denominator: rule.ratio_denominator.get(),
        unmet_target: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision::*, Domain, Input, NonZeroU64, Residual, Rounding, ValidatedRule, decide};

    fn positive(n: u64) -> NonZeroU64 {
        NonZeroU64::new(n).unwrap()
    }

    fn sample(total_target: u64) -> Input {
        let domain = Domain {
            id: "cycle".into(),
            version: "1".into(),
            digest: "a".repeat(64),
        };
        Input {
            rule: ValidatedRule {
                aggregation_domain: domain.clone(),
                source_unit: "kg".into(),
                target_unit: "piece".into(),
                executable_target_quantum: positive(2),
                ratio_numerator: positive(7),
                ratio_denominator: positive(5),
                rounding: Rounding::Ceil,
                residual: Residual::Retain,
                source_loss_numerator: 1,
                source_loss_denominator: positive(3),
            },
            domain,
            domain_key: "batch-1".into(),
            source_unit: "kg".into(),
            target_unit: "piece".into(),
            total_target,
        }
    }

    #[test]
    fn key_bytes_precede_full_domain_then_exact_units_then_quantity() {
        for key in [String::new(), " batch".into(), "é".repeat(129)] {
            let mut i = sample(0);
            i.domain_key = key;
            i.domain.version = "2".into();
            assert_eq!(decide(i), InvalidReference);
        }
        let mut i = sample(0);
        i.domain_key = "é".repeat(128);
        i.domain.digest = "b".repeat(64);
        i.target_unit = "wrong".into();
        assert_eq!(decide(i), DomainMismatch);
        let mut i = sample(0);
        i.source_unit = "kg ".into();
        assert_eq!(decide(i), InvalidUnit);
        let mut i = sample(0);
        i.target_unit = "Piece".into();
        assert_eq!(decide(i), InvalidUnit);
    }

    #[test]
    fn zero_and_off_quantum_totals_stop_before_multiplication() {
        assert_eq!(decide(sample(0)), QuantizationBlocked);
        assert_eq!(decide(sample(u64::MAX)), QuantizationBlocked);
        assert_eq!(decide(sample(u64::MAX - 1)), ArithmeticOverflow);
    }

    #[test]
    fn round_the_domain_once_and_preserve_excess_not_remainder() {
        assert_eq!(
            decide(sample(6)),
            Plan {
                source_required: 11,
                source_loss: 2,
                target_executable: 6,
                residual_numerator: 3,
                residual_denominator: 5,
                unmet_target: 0,
            }
        );
        let mut i = sample(10);
        i.rule.source_loss_numerator = 0;
        i.rule.residual = Residual::Reject;
        assert_eq!(
            decide(i),
            Plan {
                source_required: 14,
                source_loss: 0,
                target_executable: 10,
                residual_numerator: 0,
                residual_denominator: 5,
                unmet_target: 0,
            }
        );
    }

    #[test]
    fn exact_or_rejected_excess_stops_before_a_loss_overflow() {
        let mut i = sample(6);
        i.rule.rounding = Rounding::Exact;
        i.rule.source_loss_numerator = u64::MAX;
        assert_eq!(decide(i), QuantizationBlocked);
        let mut i = sample(6);
        i.rule.residual = Residual::Reject;
        i.rule.source_loss_numerator = u64::MAX;
        assert_eq!(decide(i), QuantizationBlocked);
    }

    #[test]
    fn loss_must_be_integral_and_both_product_and_sum_must_fit() {
        assert_eq!(decide(sample(2)), QuantizationBlocked);
        let mut i = sample(6);
        i.rule.source_loss_numerator = u64::MAX;
        assert_eq!(decide(i), ArithmeticOverflow);
        let mut i = sample(2);
        i.rule.source_loss_numerator = u64::MAX / 2;
        i.rule.source_loss_denominator = positive(1);
        assert_eq!(decide(i), ArithmeticOverflow);
    }
}
