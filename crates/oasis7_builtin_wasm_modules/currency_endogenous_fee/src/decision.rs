//! Protocol-internal fee split after genesis and configuration lookup.
//! External fee actions stay closed. This is not the transaction fee quote.
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fee {
    GasBaseFee,
    SlashPenalty,
    ModuleFee,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    fee_kind: Fee,
    amount: String,
    gas_base_fee_burn_bps: u32,
    slash_burn_bps: u32,
    module_fee_burn_bps: u32,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    InvalidAmount,
    InvalidRate {
        bps: u32,
    },
    Split {
        burn_amount: String,
        treasury_amount: String,
    },
}

pub fn decide(i: Input) -> Decision {
    let Ok(amount) = i.amount.parse::<u128>() else {
        return Decision::InvalidAmount;
    };
    if amount == 0 || amount.to_string() != i.amount {
        return Decision::InvalidAmount;
    }
    let bps = match i.fee_kind {
        Fee::GasBaseFee => i.gas_base_fee_burn_bps,
        Fee::SlashPenalty => i.slash_burn_bps,
        Fee::ModuleFee => i.module_fee_burn_bps,
    };
    if bps > 10_000 {
        return Decision::InvalidRate { bps };
    }
    // Preserve the native saturation point, including at full burn.
    let burn = amount.saturating_mul(u128::from(bps)) / 10_000;
    Decision::Split {
        burn_amount: burn.to_string(),
        treasury_amount: amount.saturating_sub(burn).to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision::*, Fee::*, Input, decide};

    fn fees(amount: &str) -> Input {
        Input {
            fee_kind: GasBaseFee,
            amount: amount.into(),
            gas_base_fee_burn_bps: 3000,
            slash_burn_bps: 5000,
            module_fee_burn_bps: 2000,
        }
    }

    fn split(burn: &str, treasury: &str) -> super::Decision {
        Split {
            burn_amount: burn.into(),
            treasury_amount: treasury.into(),
        }
    }

    #[test]
    fn selects_exactly_one_rate() {
        let run = |fee_kind| {
            decide(Input {
                fee_kind,
                ..fees("100")
            })
        };
        assert_eq!(run(GasBaseFee), split("30", "70"));
        assert_eq!(run(SlashPenalty), split("50", "50"));
        assert_eq!(run(ModuleFee), split("20", "80"));
        let mut i = fees("1");
        i.module_fee_burn_bps = u32::MAX;
        i.gas_base_fee_burn_bps = 9999;
        assert_eq!(decide(i), split("0", "1"));
    }

    #[test]
    fn rejects_noncanonical_and_out_of_range_values() {
        for bad in [
            "0",
            "+1",
            "01",
            " 1",
            "-1",
            "340282366920938463463374607431768211456",
        ] {
            assert_eq!(decide(fees(bad)), InvalidAmount);
        }
        let mut i = fees("100");
        i.gas_base_fee_burn_bps = 10_001;
        assert_eq!(decide(i), InvalidRate { bps: 10_001 });
    }

    #[test]
    fn saturates_product_before_division() {
        let mut i = fees(&u128::MAX.to_string());
        i.gas_base_fee_burn_bps = 10_000;
        assert_eq!(
            decide(i),
            split(
                "34028236692093846346337460743176821",
                "340248338684246369617028269971025034634"
            )
        );
    }
}
