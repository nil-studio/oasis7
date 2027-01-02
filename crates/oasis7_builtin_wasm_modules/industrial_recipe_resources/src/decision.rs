//! Resource checks for admission and local scarcity quotes. The host
//! fixes one ordered maintenance-merged input list and one paid snapshot.
//! Keep the original kind and builder for reads and diagnostics. Never
//! substitute global stock for the factory's input ledger. A failed read,
//! cancellation or missing authority aborts, never pass a synthetic zero.
//!
//! Schedule enters Validate after logistics. Visit every stack before
//! the first balance read. Charge the full original key once per row.
//! For long keys use scalar-aligned parts of at most 4096 UTF-8 bytes.
//! MoreText continues the same key and amount. NextStack advances to
//! the next row. BeginBalances rewinds that exact list for Material.
//!
//! Quote enters Material directly, without Validate or a power check.
//! ReadBalance requires the current row's raw key. Feed the actual signed
//! balance and the unchanged request to Balance. Null marks exhaustion
//! only. Schedule continues to Power and the host's current or preview
//! electricity read. Quote continues to the native bottleneck calculation.
//! Neither a quote nor admission performs a debit.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Route {
    Schedule,
    Quote,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Part {
    text: String,
    more: bool,
    amount: i64,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Validate {
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Part>,
    },
    Material {
        route: Route,
        #[serde(deserialize_with = "Option::deserialize")]
        amount: Option<i64>,
    },
    Balance {
        route: Route,
        requested: i64,
        available: i64,
    },
    Power {
        required: i64,
    },
    Electricity {
        requested: i64,
        available: i64,
    },
    Delay {
        ticks: u32,
    },
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    InvalidStep,
    MoreText,
    NextStack,
    InvalidConsume { amount: i64 },
    BeginBalances,
    InvalidQuoteAmount { amount: i64 },
    ReadBalance { route: Route, requested: i64 },
    ShortMaterial { requested: i64, available: i64 },
    NextMaterial { route: Route },
    CheckPower,
    NegativePower,
    ReadElectricity { requested: i64 },
    ShortPower { requested: i64, available: i64 },
    Ready,
    ReadBottlenecks,
    Quoted { delay: i64, reason: &'static str },
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Input as I;
    match input {
        I::Validate { row: None } => BeginBalances,
        I::Validate { row: Some(row) } => {
            if row.text.len() > 4096 || (row.more && row.text.is_empty()) {
                return InvalidStep;
            }
            if row.amount <= 0 {
                return InvalidConsume { amount: row.amount };
            }
            if !row.text.trim().is_empty() {
                NextStack
            } else if row.more {
                MoreText
            } else {
                InvalidConsume { amount: row.amount }
            }
        }
        I::Material { route, amount } => match (route, amount) {
            (Route::Quote, None) => ReadBottlenecks,
            (Route::Schedule, None) => CheckPower,
            (Route::Quote, Some(amount)) if amount <= 0 => InvalidQuoteAmount { amount },
            (_, Some(requested)) if requested > 0 => ReadBalance { route, requested },
            _ => InvalidStep,
        },
        I::Balance {
            route,
            requested,
            available,
        } => {
            if requested <= 0 {
                InvalidStep
            } else if available < requested {
                ShortMaterial {
                    requested,
                    available,
                }
            } else {
                NextMaterial { route }
            }
        }
        I::Power { required } if required < 0 => NegativePower,
        I::Power { required } => ReadElectricity {
            requested: required,
        },
        I::Electricity {
            requested,
            available,
        } => {
            if requested < 0 {
                InvalidStep
            } else if available < requested {
                ShortPower {
                    requested,
                    available,
                }
            } else {
                Ready
            }
        }
        I::Delay { ticks } => {
            let delay = ticks as i64;
            let reason = match delay {
                0 => "none",
                1 => "local_bottleneck_deficit_moderate",
                _ => "local_bottleneck_deficit_severe",
            };
            Quoted { delay, reason }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision, Decision::*, Input, Input::*, Part, Route::*, decide};

    fn validate(text: &str, more: bool, amount: i64) -> Decision {
        decide(Validate {
            row: Some(Part {
                text: text.into(),
                more,
                amount,
            }),
        })
    }

    #[test]
    fn validate_all_raw_rows_before_first_balance() {
        assert_eq!(validate("iron", false, 1), NextStack);
        assert_eq!(validate(" \u{2003}", true, 1), MoreText);
        assert_eq!(validate(" ", false, 1), InvalidConsume { amount: 1 });
        assert_eq!(validate("iron", false, 0), InvalidConsume { amount: 0 });
        assert_eq!(decide(Validate { row: None }), BeginBalances);
    }

    #[test]
    fn chunk_boundary_is_not_end_of_kind() {
        assert_eq!(validate(&" ".repeat(4096), true, 2), MoreText);
        assert_eq!(validate(" 石", true, 2), NextStack);
        assert_eq!(validate(&" ".repeat(4097), false, 2), InvalidStep);
        assert_eq!(validate("", true, 2), InvalidStep);
    }

    #[test]
    fn schedule_and_quote_have_different_preconditions() {
        let read = |route, amount| decide(Material { route, amount });
        assert_eq!(read(Quote, Some(-1)), InvalidQuoteAmount { amount: -1 });
        assert_eq!(read(Schedule, Some(-1)), InvalidStep);
        assert_eq!(read(Quote, None), ReadBottlenecks);
        assert_eq!(read(Schedule, None), CheckPower);
    }

    #[test]
    fn signed_material_shortfall_and_exact_threshold() {
        for route in [Quote, Schedule] {
            let check = |available| {
                decide(Balance {
                    route,
                    requested: 2,
                    available,
                })
            };
            for available in [i64::MIN, 1] {
                assert_eq!(
                    check(available),
                    ShortMaterial {
                        requested: 2,
                        available
                    }
                );
            }
            assert_eq!(check(2), NextMaterial { route });
        }
    }

    #[test]
    fn zero_power_still_needs_an_electricity_read() {
        assert_eq!(decide(Power { required: -1 }), NegativePower);
        assert_eq!(
            decide(Power { required: 0 }),
            ReadElectricity { requested: 0 }
        );
        let check = |requested, available| {
            decide(Electricity {
                requested,
                available,
            })
        };
        assert_eq!(check(-1, 0), InvalidStep);
        assert_eq!(
            check(0, -1),
            ShortPower {
                requested: 0,
                available: -1
            }
        );
        assert_eq!(check(i64::MAX, i64::MAX), Ready);
    }

    #[test]
    fn delay_labels_preserve_native_cast() {
        for (ticks, reason) in [
            (0, "none"),
            (1, "local_bottleneck_deficit_moderate"),
            (2, "local_bottleneck_deficit_severe"),
            (u32::MAX, "local_bottleneck_deficit_severe"),
        ] {
            assert_eq!(
                decide(Delay { ticks }),
                Quoted {
                    delay: ticks as i64,
                    reason
                }
            );
        }
    }

    #[test]
    fn wire_exhaustion_requires_explicit_null() {
        use serde_json::{from_value, json};
        for invalid in [
            json!({"kind":"validate"}),
            json!({"kind":"material","route":"quote"}),
            json!({"kind":"power","required":1,"available":3}),
        ] {
            assert!(from_value::<Input>(invalid).is_err());
        }
    }
}
