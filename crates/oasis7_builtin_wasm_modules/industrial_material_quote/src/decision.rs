//! Policy totals are evaluated once. The caller keeps the paid lookup
//! order, material identity and world balance in the quote envelope.
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Tax {
        electricity_tax_bps: u16,
        data_tax_bps: u16,
    },
    Quote {
        requested_amount: i64,
        local_available_amount: i64,
        transit_loss_bps: i64,
        governance_tax_bps: u16,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Tax {
        governance_tax_bps: u16,
    },
    Quote {
        local_deficit_amount: i64,
        effective_cost_index_ppm: i64,
    },
}

pub fn decide(input: Input) -> Decision {
    match input {
        Input::Tax {
            electricity_tax_bps,
            data_tax_bps,
        } => Decision::Tax {
            governance_tax_bps: electricity_tax_bps.saturating_add(data_tax_bps).min(10_000),
        },
        Input::Quote {
            requested_amount,
            local_available_amount,
            transit_loss_bps,
            governance_tax_bps,
        } => {
            let local_deficit_amount = requested_amount
                .saturating_sub(local_available_amount)
                .max(0);
            let deficit_ratio_bps = if requested_amount > 0 {
                (i128::from(local_deficit_amount) * 10_000 / i128::from(requested_amount)) as i64
            } else {
                0
            };
            let effective_cost_index_ppm = 1_000_000_i64
                .saturating_add(deficit_ratio_bps.saturating_mul(100))
                .saturating_add(transit_loss_bps.saturating_mul(100))
                .saturating_add(i64::from(governance_tax_bps).saturating_mul(100));
            Decision::Quote {
                local_deficit_amount,
                effective_cost_index_ppm,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision, Input, decide};

    #[test]
    fn combined_tax_caps_after_saturating_addition() {
        for (power, data, expected) in [(80, 30, 110), (9_999, 2, 10_000), (u16::MAX, 1, 10_000)] {
            assert_eq!(
                decide(Input::Tax {
                    electricity_tax_bps: power,
                    data_tax_bps: data,
                }),
                Decision::Tax {
                    governance_tax_bps: expected,
                }
            );
        }
    }

    #[test]
    fn truncate_ratio_before_scaling_and_preserve_addition_order() {
        for (request, local, loss, deficit, cost) in [
            (3, 2, 10, 1, 1_336_300),
            (0, 1, 0, 0, 1_002_000),
            (i64::MAX, 0, 0, i64::MAX, 2_002_000),
            (1, 2, i64::MAX, 0, i64::MAX),
            (0, -1, i64::MIN, 1, i64::MIN + 1_002_000),
        ] {
            assert_eq!(
                decide(Input::Quote {
                    requested_amount: request,
                    local_available_amount: local,
                    transit_loss_bps: loss,
                    governance_tax_bps: 20,
                }),
                Decision::Quote {
                    local_deficit_amount: deficit,
                    effective_cost_index_ppm: cost,
                }
            );
        }
    }
}
