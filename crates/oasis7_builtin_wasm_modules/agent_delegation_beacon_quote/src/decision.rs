//! Electricity quote for an already decoded delegated site beacon command.
//! Bind all steps to that command, the actor and a single paid snapshot.
//! Repeat on revalidation. Never authorize, debit or reserve from this quote.
//!
//! Read the operation's receipt by raw request ID. On a hit use only
//! logistics.beacon_trade Posting/Filling with that receipt for Replay or
//! Conflict. On Replay carry the stored currency, including for a fill.
//! On a miss skip trade admission. ReadSlot requires a second registry read
//! by beacon ID. Map registry decode failures to domain_quote_unavailable
//! at the original read. Budget and cancellation errors abort independently.
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Currency {
    Electricity,
    MainTokenOc,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    BuyMaterial,
    SellMaterial,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Active,
    Closed,
    Cancelled,
    Expired,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Receipt {
    Missing {},
    Conflict {},
    Replay { currency: Currency },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Slot {
    // Site handles share a request-local table keyed by exact, untrimmed IDs.
    site: u64,
    status: Status,
    remaining: i64,
    currency: Currency,
    side: Side,
    unit_price: i64,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Post {
        currency: Currency,
    },
    Fill {},
    Cancel {},
    PostReceipt {
        receipt: Receipt,
        side: Side,
        qty: i64,
        unit_price: i64,
    },
    FillReceipt {
        receipt: Receipt,
        qty: i64,
    },
    Slot {
        requested_site: u64,
        qty: i64,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Slot>,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    ReadPostReceipt,
    ReadFillReceipt,
    ReadSlot,
    DomainQuoteUnavailable,
    DomainQuoteInvalid,
    SettlementCurrencyUnsupported,
    Quote { units: u64 },
}

fn product(qty: i64, unit_price: i64) -> Decision {
    use self::Decision::*;
    let cost = qty.checked_mul(unit_price);
    match cost.and_then(|n| u64::try_from(n).ok()) {
        Some(units) => Quote { units },
        None => DomainQuoteInvalid,
    }
}

fn after_receipt(receipt: Receipt, missing: impl FnOnce() -> Decision) -> Decision {
    use self::Decision::*;
    match receipt {
        Receipt::Missing {} => missing(),
        Receipt::Conflict {} => DomainQuoteUnavailable,
        Receipt::Replay {
            currency: Currency::Electricity,
        } => Quote { units: 0 },
        Receipt::Replay {
            currency: Currency::MainTokenOc,
        } => SettlementCurrencyUnsupported,
    }
}

pub fn decide(input: Input) -> Decision {
    use self::Currency::*;
    use self::Decision::*;
    use self::Input as I;
    use self::Side::*;

    let free = Quote { units: 0 };
    match input {
        I::Cancel {} => free,
        I::Post {
            currency: MainTokenOc,
        } => SettlementCurrencyUnsupported,
        I::Post {
            currency: Electricity,
        } => ReadPostReceipt,
        I::Fill {} => ReadFillReceipt,
        I::PostReceipt {
            receipt,
            side,
            qty,
            unit_price,
        } => after_receipt(receipt, || {
            if qty <= 0 || unit_price <= 0 {
                return DomainQuoteInvalid;
            }
            match side {
                BuyMaterial => product(qty, unit_price),
                SellMaterial => free,
            }
        }),
        I::FillReceipt { receipt, qty } => after_receipt(receipt, || {
            if qty <= 0 {
                DomainQuoteInvalid
            } else {
                ReadSlot
            }
        }),
        I::Slot {
            requested_site,
            qty,
            row,
        } => {
            if qty <= 0 {
                return DomainQuoteInvalid;
            }
            let Some(slot) = row else {
                return DomainQuoteUnavailable;
            };
            // Native quote tests is_active only. Expiry time, revision,
            // self-fill and quantity ceilings belong to trade admission.
            if slot.site != requested_site
                || !matches!(slot.status, Status::Active)
                || slot.remaining <= 0
            {
                return DomainQuoteUnavailable;
            }
            if matches!(slot.currency, MainTokenOc) {
                return SettlementCurrencyUnsupported;
            }
            match slot.side {
                SellMaterial => product(qty, slot.unit_price),
                BuyMaterial => free,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Currency::*;
    use super::Decision::*;
    use super::Side::*;
    use super::*;

    fn post(receipt: Receipt, side: Side, qty: i64, unit_price: i64) -> Decision {
        decide(Input::PostReceipt {
            receipt,
            side,
            qty,
            unit_price,
        })
    }

    fn fill(receipt: Receipt, qty: i64) -> Decision {
        decide(Input::FillReceipt { receipt, qty })
    }

    fn sell() -> Slot {
        Slot {
            site: 2,
            status: Status::Active,
            remaining: 1,
            currency: Electricity,
            side: SellMaterial,
            unit_price: 5,
        }
    }

    fn slot(row: Option<Slot>) -> Decision {
        decide(Input::Slot {
            requested_site: 2,
            qty: 3,
            row,
        })
    }

    #[test]
    fn currency_precedes_post_lookup_and_cancel_needs_no_registry() {
        let start = |currency| decide(Input::Post { currency });
        assert_eq!(start(MainTokenOc), SettlementCurrencyUnsupported);
        assert_eq!(start(Electricity), ReadPostReceipt);
        assert_eq!(decide(Input::Fill {}), ReadFillReceipt);
        assert_eq!(decide(Input::Cancel {}), Quote { units: 0 });
    }

    #[test]
    fn receipt_wins_before_quantity_or_slot_checks() {
        let replay = |currency| Receipt::Replay { currency };
        let retry = post(replay(Electricity), BuyMaterial, 0, -1);
        assert_eq!(retry, Quote { units: 0 });
        assert_eq!(fill(replay(Electricity), 0), Quote { units: 0 });
        assert_eq!(fill(replay(MainTokenOc), 0), SettlementCurrencyUnsupported);
        assert_eq!(fill(Receipt::Conflict {}, 0), DomainQuoteUnavailable);
        let conflict = post(Receipt::Conflict {}, BuyMaterial, 0, 0);
        assert_eq!(conflict, DomainQuoteUnavailable);
    }

    #[test]
    fn both_posts_require_positive_terms_but_only_buys_multiply() {
        let quote = |side, n, p| post(Receipt::Missing {}, side, n, p);
        assert_eq!(quote(SellMaterial, 1, 0), DomainQuoteInvalid);
        assert_eq!(quote(BuyMaterial, 0, 1), DomainQuoteInvalid);
        assert_eq!(quote(SellMaterial, i64::MAX, 2), Quote { units: 0 });
        assert_eq!(quote(BuyMaterial, i64::MAX, 2), DomainQuoteInvalid);
        assert_eq!(quote(BuyMaterial, 2, 5), Quote { units: 10 });
    }

    #[test]
    fn missing_fill_checks_quantity_before_reading_slot() {
        assert_eq!(fill(Receipt::Missing {}, -1), DomainQuoteInvalid);
        assert_eq!(fill(Receipt::Missing {}, 1), ReadSlot);
        assert_eq!(slot(None), DomainQuoteUnavailable);
    }

    #[test]
    fn site_and_activity_precede_currency() {
        let oc = || Slot {
            currency: MainTokenOc,
            ..sell()
        };
        for row in [
            Slot { site: 3, ..oc() },
            Slot {
                remaining: 0,
                ..oc()
            },
            Slot {
                status: Status::Closed,
                ..oc()
            },
        ] {
            assert_eq!(slot(Some(row)), DomainQuoteUnavailable);
        }
        assert_eq!(slot(Some(oc())), SettlementCurrencyUnsupported);
    }

    #[test]
    fn quote_does_not_enforce_fill_ceiling_or_reprice_the_buy_side() {
        assert_eq!(slot(Some(sell())), Quote { units: 15 });
        let buy = Slot {
            side: BuyMaterial,
            unit_price: i64::MAX,
            ..sell()
        };
        assert_eq!(slot(Some(buy)), Quote { units: 0 });
    }

    #[test]
    fn stored_sell_price_uses_signed_product_then_unsigned_conversion() {
        let quote = |unit_price| {
            slot(Some(Slot {
                unit_price,
                ..sell()
            }))
        };
        assert_eq!(quote(i64::MAX), DomainQuoteInvalid);
        assert_eq!(quote(-1), DomainQuoteInvalid);
        assert_eq!(quote(0), Quote { units: 0 });
    }

    #[test]
    fn explicit_slot_miss_survives_cbor_and_extra_fields_fail() {
        let mut input = serde_json::json!({
            "kind": "slot", "requested_site": 2, "qty": 1
        });
        let decode = |value| serde_json::from_value::<Input>(value);
        assert!(decode(input.clone()).is_err());
        input["row"] = serde_json::Value::Null;
        let bytes = serde_cbor::to_vec(&input).unwrap();
        let action = serde_cbor::from_slice::<Input>(&bytes).unwrap();
        assert_eq!(decide(action), DomainQuoteUnavailable);
        input["approved"] = true.into();
        assert!(decode(input).is_err());
    }
}
