//! Private power pricing for sale and survival previews and simulator transfers.
//! Pin the request, identities, paid reads and configuration to one attempt.
//! Keep the viewer's outer validation and snapshot creation. ReadSeller and
//! ReadBuyer require an agent and capture its current level and state before
//! Amount. Direct transfers start Amount after Prepare. Order probes start
//! at Amount with the candidate fill, without a requested price.
//!
//! Read both owners in order, propagating lookup failures. Keep the simulator's
//! chunk generation before Owners. Location handles are exact within the frame.
//! Only colocated agents can proceed, so prepared loss is zero. ReadMarket
//! carries the actual stock to Quote. Bind each continuation to the preceding
//! result. A matched order must prepare again, including a fresh stock read.
//!
//! Preview results never authorize writes. Transferred is only for the event
//! after the simulator has successfully removed and added the electricity.
//! The host retains authentication, conservation, diagnostics, state labels,
//! book mutation and publication. No monetary debit is implied.
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lane {
    Sale,
    Survival,
    Transfer,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Owner {
    Agent { location: u64 },
    Pool {},
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Buy,
    Sell,
}

#[derive(Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Stock {
    amount: i64,
    available: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Market {
    min: i64,
    max: i64,
    base: i64,
    scarcity_bps: i64,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Request {
        lane: Lane,
        requested: i64,
    },
    Amount {
        amount: i64,
    },
    Owners {
        seller: Owner,
        buyer: Owner,
    },
    Stock {
        amount: i64,
        available: i64,
    },
    Quote {
        stock: Stock,
        market: Market,
    },
    Limits {
        side: Side,
        quoted: i64,
        sell: i64,
        buy: i64,
    },
    Resolve {
        requested: i64,
        quoted: i64,
        dynamic: bool,
        band_bps: i64,
    },
    Sale {
        current: i64,
        amount: i64,
        price: i64,
    },
    Survival {
        current: i64,
        amount: i64,
        price: i64,
    },
    Transferred {
        amount: i64,
        price: i64,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    InvalidStep,
    InvalidAmount {
        amount: i64,
    },
    ReadSeller,
    ReadBuyer,
    Prepare,
    ReadOwners,
    PoolRemoved,
    NotColocated,
    ReadStock,
    Insufficient {
        requested: i64,
        available: i64,
    },
    ReadMarket {
        stock: Stock,
    },
    Quoted {
        quoted: i64,
    },
    StopScan,
    NextCandidate,
    RetryTransfer {
        requested: i64,
    },
    OutOfBand {
        requested: i64,
        quoted: i64,
        band_bps: i64,
        deviation_bps: String,
    },
    Resolved {
        price: i64,
    },
    SalePreview {
        remaining: i64,
        expected_revenue: i64,
    },
    SurvivalPreview {
        recovered: i64,
        price_or_time_cost: i64,
    },
    Settlement {
        settlement_amount: i64,
    },
}

fn market_price(stock: &Stock, market: Market) -> i64 {
    let min = market.min.max(0);
    let max = market.max.max(min);
    let base = market.base.clamp(min, max);
    // The native helper admits scarcity; current transfer callers check
    // stock first, so that pressure is zero for every executable quote.
    let pressure = if stock.available <= 0 {
        market.scarcity_bps
    } else {
        i128::from(stock.amount)
            .saturating_mul(10_000)
            .saturating_div(i128::from(stock.available))
            .saturating_sub(10_000)
            .clamp(0, i128::from(market.scarcity_bps)) as i64
    };
    // Preserve the native narrowing before the saturated addition.
    let premium = (i128::from(base).saturating_mul(i128::from(pressure)) / 10_000) as i64;
    base.saturating_add(premium).clamp(min, max)
}

fn resolve(requested: i64, quoted: i64, dynamic: bool, band_bps: i64) -> Decision {
    use self::Decision::*;

    if requested < 0 || quoted < 0 {
        return InvalidStep;
    }
    if !dynamic {
        return Resolved { price: requested };
    }
    if requested == 0 {
        return Resolved { price: quoted };
    }
    let deviation = (i128::from(requested) - i128::from(quoted))
        .abs()
        .saturating_mul(10_000)
        .saturating_div(i128::from(quoted.max(1)));
    if deviation > i128::from(band_bps) {
        return OutOfBand {
            requested,
            quoted,
            band_bps,
            // The exact diagnostic can be wider than a CBOR or JSON u64.
            deviation_bps: deviation.to_string(),
        };
    }
    Resolved { price: requested }
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;

    match input {
        Input::Request { lane, requested } => {
            if requested < 0 {
                return InvalidAmount { amount: requested };
            }
            match lane {
                Lane::Sale => ReadSeller,
                Lane::Survival => ReadBuyer,
                Lane::Transfer => Prepare,
            }
        }
        Input::Amount { amount } if amount <= 0 => InvalidAmount { amount },
        Input::Amount { .. } => ReadOwners,
        Input::Owners { seller, buyer } => match (seller, buyer) {
            (Owner::Agent { location: a }, Owner::Agent { location: b }) => {
                if a == b {
                    ReadStock
                } else {
                    NotColocated
                }
            }
            _ => PoolRemoved,
        },
        Input::Stock { amount, available } => {
            if amount <= 0 {
                InvalidStep
            } else if available < amount {
                Insufficient {
                    requested: amount,
                    available,
                }
            } else {
                ReadMarket {
                    stock: Stock { amount, available },
                }
            }
        }
        Input::Quote { stock, market } => {
            if stock.amount <= 0 || stock.available < stock.amount || market.scarcity_bps < 0 {
                return InvalidStep;
            }
            Quoted {
                quoted: market_price(&stock, market),
            }
        }
        Input::Limits {
            side,
            quoted,
            sell,
            buy,
        } => {
            if quoted < 0 || sell < 0 || buy < 0 || sell > buy {
                InvalidStep
            } else if quoted >= sell && quoted <= buy {
                RetryTransfer { requested: quoted }
            } else if matches!(side, Side::Buy) && quoted < sell
                || matches!(side, Side::Sell) && quoted > buy
            {
                StopScan
            } else {
                NextCandidate
            }
        }
        Input::Resolve {
            requested,
            quoted,
            dynamic,
            band_bps,
        } => resolve(requested, quoted, dynamic, band_bps),
        Input::Sale {
            current,
            amount,
            price,
        } => {
            if amount <= 0 || current < amount || price < 0 {
                return InvalidStep;
            }
            SalePreview {
                remaining: current.saturating_sub(amount),
                expected_revenue: amount.saturating_mul(price),
            }
        }
        Input::Survival {
            current,
            amount,
            price,
        } => {
            if amount <= 0 || price < 0 {
                return InvalidStep;
            }
            let cost = amount.saturating_mul(price);
            match current.checked_add(amount) {
                Some(recovered) => SurvivalPreview {
                    recovered,
                    price_or_time_cost: cost,
                },
                None => InvalidAmount { amount },
            }
        }
        Input::Transferred { amount, price } => {
            if amount <= 0 || price < 0 {
                return InvalidStep;
            }
            Settlement {
                settlement_amount: amount.saturating_mul(price),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Input, Market, Stock, decide, market_price};
    use serde_json::{Value, json};

    fn run(input: Value) -> Value {
        let bytes = serde_cbor::to_vec(&input).unwrap();
        let request: Input = serde_cbor::from_slice(&bytes).unwrap();
        serde_json::to_value(decide(request)).unwrap()
    }

    fn price(requested: i64, quoted: i64, dynamic: bool, band: i64) -> Value {
        run(json!({
            "kind":"resolve","requested":requested,"quoted":quoted,
            "dynamic":dynamic,"band_bps":band
        }))
    }

    #[test]
    fn negative_price_precedes_the_distinct_first_reads() {
        for (lane, next) in [
            ("sale", "read_seller"),
            ("survival", "read_buyer"),
            ("transfer", "prepare"),
        ] {
            let request = |n: i64| run(json!({"kind":"request","lane":lane,"requested":n}));
            let invalid = json!({"kind":"invalid_amount","amount":i64::MIN});
            assert_eq!(request(i64::MIN), invalid);
            assert_eq!(request(0)["kind"], next);
        }
        assert_eq!(run(json!({"kind":"amount","amount":0}))["kind"], "invalid_amount");
        assert_eq!(run(json!({"kind":"amount","amount":1}))["kind"], "read_owners");
    }

    #[test]
    fn both_owners_must_be_colocated_agents_before_stock() {
        let agent = json!({"kind":"agent","location":u64::MAX});
        let with = |buyer: Value| run(json!({"kind":"owners","seller":agent,"buyer":buyer}));
        assert_eq!(with(json!({"kind":"pool"}))["kind"], "pool_removed");
        let other = json!({"kind":"agent","location":u64::MAX - 1});
        assert_eq!(with(other)["kind"], "not_colocated");
        assert_eq!(with(agent.clone())["kind"], "read_stock");
    }

    #[test]
    fn insufficient_stock_cannot_be_used_for_a_premium() {
        let short = run(json!({"kind":"stock","amount":10,"available":9}));
        assert_eq!(short, json!({"kind":"insufficient","requested":10,"available":9}));
        for (available, scarcity) in [(9, 5000), (10, -1)] {
            let result = run(json!({
                "kind":"quote","stock":{"amount":10,"available":available},
                "market":{"min":0,"max":20,"base":8,"scarcity_bps":scarcity}
            }));
            assert_eq!(result["kind"], "invalid_step");
        }
    }

    #[test]
    fn clamp_floor_then_ceiling_then_base_even_with_extreme_supply() {
        let quote = |min: i64, max: i64, base: i64| {
            run(json!({
                "kind":"quote","stock":{"amount":i64::MAX,"available":i64::MAX},
                "market":{"min":min,"max":max,"base":base,"scarcity_bps":i64::MAX}
            }))
        };
        assert_eq!(quote(-1, -2, 9)["quoted"], 0);
        assert_eq!(quote(7, 2, i64::MIN)["quoted"], 7);
        assert_eq!(quote(0, 8, i64::MAX)["quoted"], 8);
        assert_eq!(quote(0, i64::MAX, i64::MAX)["quoted"], i64::MAX);
    }

    #[test]
    fn native_helper_caps_pressure_and_narrows_before_addition() {
        let raw = |available, base, scarcity_bps| {
            market_price(
                &Stock {
                    amount: 12,
                    available,
                },
                Market {
                    min: 0,
                    max: i64::MAX,
                    base,
                    scarcity_bps,
                },
            )
        };
        assert_eq!(raw(10, 100, 5000), 120);
        assert_eq!(raw(10, 100, 1500), 115);
        assert_eq!(raw(0, 100, 1500), 115);
        assert_eq!(raw(0, i64::MAX, 1), i64::MAX);
        assert_eq!(raw(0, i64::MAX, 20_000), i64::MAX - 2);
    }

    #[test]
    fn only_dynamic_zero_selects_the_quote() {
        assert_eq!(price(0, 4, true, 0)["price"], 4);
        assert_eq!(price(0, 4, false, 0)["price"], 0);
        assert_eq!(price(i64::MAX, 4, false, 0)["price"], i64::MAX);
    }

    #[test]
    fn deviation_is_symmetric_truncated_and_inclusive() {
        for requested in [2, 4] {
            assert_eq!(price(requested, 3, true, 3333)["price"], requested);
            assert_eq!(price(requested, 3, true, 3332)["deviation_bps"], "3333");
        }
        assert_eq!(price(1, 0, true, 10_000)["price"], 1);
        assert_eq!(price(1, i64::MAX, true, 9999)["price"], 1);
    }

    #[test]
    fn zero_quote_retains_the_full_width_rejection_detail() {
        let rejected = price(i64::MAX, 0, true, i64::MAX);
        assert_eq!(rejected["kind"], "out_of_band");
        assert_eq!(rejected["deviation_bps"], "92233720368547758070000");
        assert_eq!(rejected["requested"], i64::MAX);
        assert_eq!(rejected["quoted"], 0);
        assert_eq!(rejected["band_bps"], i64::MAX);
    }

    #[test]
    fn order_limits_preserve_the_direction_of_the_scan() {
        let limits = |side: &str, quoted: i64| {
            run(json!({"kind":"limits","side":side,"quoted":quoted,"sell":4,"buy":5}))
        };
        assert_eq!(limits("buy", 3)["kind"], "stop_scan");
        assert_eq!(limits("sell", 3)["kind"], "next_candidate");
        assert_eq!(limits("sell", 6)["kind"], "stop_scan");
        assert_eq!(limits("buy", 6)["kind"], "next_candidate");
        assert_eq!(limits("buy", 4)["requested"], 4);
        assert_eq!(limits("sell", 5)["requested"], 5);
    }

    #[test]
    fn seller_and_transfer_saturate_but_recovery_is_checked() {
        let sale = run(json!({"kind":"sale","amount":2,"current":2,"price":i64::MAX}));
        assert_eq!(sale["remaining"], 0);
        assert_eq!(sale["expected_revenue"], i64::MAX);
        let event = run(json!({"kind":"transferred","amount":2,"price":i64::MAX}));
        assert_eq!(event["settlement_amount"], i64::MAX);
        let recovery = run(json!({
            "kind":"survival","current":i64::MAX,"amount":2,"price":i64::MAX
        }));
        assert_eq!(recovery, json!({"kind":"invalid_amount","amount":2}));
    }

    #[test]
    fn the_host_cannot_inject_a_loss_or_omit_pricing_facts() {
        for input in [
            json!({"kind":"transferred","amount":1,"price":3,"loss":0}),
            json!({"kind":"resolve","requested":1,"dynamic":false,"quoted":1}),
            json!({"kind":"owners","seller":{"kind":"pool","id":1},"buyer":{"kind":"pool"}}),
            json!({"kind":"quote","stock":{"amount":2,"available":3},
                "market":{"min":0,"max":8,"base":1,"scarcity_bps":8,"quoted":3}}),
        ] {
            assert!(serde_json::from_value::<Input>(input).is_err());
        }
    }
}
