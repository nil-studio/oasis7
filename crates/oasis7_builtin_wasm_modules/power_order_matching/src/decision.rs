//! Simulator PlacePowerOrder and CancelPowerOrder only. Bind all steps to
//! one private book, request and version. Owner handles are exact ResourceOwner
//! identities. Keep authentication and ensure_owner_exists before Owner.
//! A failed host read is never None. Only sell placement opens seller stock.
//!
//! Stage the counter before collecting every opposite order. Sort the returned
//! (i64, u64, u64) keys ascending. Preserve the original zero-based book index
//! and frozen order even on duplicate IDs. For each removal the host records
//! that original index once. removed_before counts recorded indices strictly
//! below this one. At checks the shifted position. Find scans from zero only
//! on a miss. Use the located index for mutation, never the original index.
//!
//! Probe uses power.market_quote preparation and Limits. Obey StopScan and
//! NextCandidate. RetryTransfer must reopen preparation and resolve the price.
//! Feed either preparation or transfer failure into Attempt. Only the actual
//! PowerTransferred event opens Fill, after rereading the same located slot.
//! Pass the event's raw amount, not predicted or net delivery. Keep all other
//! event fields verbatim. Remove stale rows before checking cancellation IDs.
//!
//! Only a paid end-of-scan is null. Stop at the first terminal decision.
//! The host retains metering, evidence, stock conservation, actual transfers,
//! ordered effects and publication. Replay validates recorded fills and
//! cancellations without running a new auction. No runtime route is enabled.
use serde::{Deserialize, Serialize};

type Key = u64;

#[derive(Clone, Copy, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Buy,
    Sell,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OwnerKind {
    Agent,
    Location,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    Place { side: Side },
    Cancel {},
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Order {
    id: u64,
    owner: Key,
    side: Side,
    remaining: i64,
    limit: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Position {
    index: u64,
    id: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Live {
    id: u64,
    remaining: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Resource {
    Electricity,
    Other,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Outcome {
    Insufficient { owner: Key, resource: Resource },
    OtherFailure {},
    OtherEvent {},
    Transferred { receipt: Receipt },
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    amount: i64,
    settlement_amount: i64,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Place {
        amount: i64,
        limit: i64,
    },
    Cancel {
        id: u64,
    },
    Owner {
        owner: OwnerKind,
        command: Command,
    },
    Stock {
        amount: i64,
        available: i64,
    },
    Allocate {
        next: u64,
    },
    Rank {
        side: Side,
        original: u64,
        row: Order,
    },
    Locate {
        remaining: i64,
        original: u64,
        removed_before: u64,
    },
    At {
        id: u64,
        index: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        current: Option<u64>,
    },
    Find {
        id: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Position>,
    },
    Pair {
        incoming: Order,
        resting: Order,
    },
    Attempt {
        side: Side,
        resting_id: u64,
        seller: Key,
        outcome: Outcome,
    },
    Seen {
        id: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        prior: Option<u64>,
    },
    Fill {
        remaining: i64,
        resting_id: u64,
        receipt: Receipt,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Live>,
    },
    Finish {
        remaining: i64,
    },
    CancelRow {
        id: u64,
        owner: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Order>,
    },
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    InvalidStep,
    InvalidAmount {
        amount: i64,
    },
    ReadOwner,
    PoolRemoved,
    ReadStock,
    Insufficient {
        requested: i64,
        available: i64,
    },
    ReadCounter,
    Snapshot {
        id: u64,
        next: u64,
    },
    Skip,
    Ranked {
        key: (i64, u64, u64),
    },
    StopScan,
    ReadIndex {
        index: u64,
    },
    Located {
        index: u64,
    },
    FindFirst,
    NextRow,
    NextCandidate,
    AutoCancel {
        id: u64,
    },
    Probe {
        amount: i64,
        seller: Key,
        buyer: Key,
        sell: i64,
        buy: i64,
        sell_id: u64,
        buy_id: u64,
    },
    AppendCancelled {
        id: u64,
    },
    ReadFill {
        receipt: Receipt,
    },
    MissingDuringFill {
        id: u64,
    },
    ExceedsRemaining {
        id: u64,
        remaining: i64,
        amount: i64,
    },
    Filled {
        receipt: Receipt,
        remaining: i64,
        resting_remaining: i64,
        remove: bool,
    },
    Rest {
        remaining: i64,
    },
    Closed,
    ScanCancel,
    NotFound,
    Cancelled {
        id: u64,
        side: Side,
        remaining: i64,
    },
}

fn pair(incoming: Order, resting: Order) -> Decision {
    use self::Decision::*;

    if incoming.side == resting.side || incoming.remaining <= 0 {
        return InvalidStep;
    }
    let (seller, buyer) = match incoming.side {
        Side::Buy => (&resting, &incoming),
        Side::Sell => (&incoming, &resting),
    };
    if seller.limit > buyer.limit {
        return StopScan;
    }
    let amount = incoming.remaining.min(resting.remaining);
    if amount <= 0 {
        return AutoCancel { id: resting.id };
    }
    Probe {
        amount,
        seller: seller.owner,
        buyer: buyer.owner,
        sell: seller.limit,
        buy: buyer.limit,
        sell_id: seller.id,
        buy_id: buyer.id,
    }
}

fn fill(remaining: i64, resting_id: u64, receipt: Receipt, row: Option<Live>) -> Decision {
    use self::Decision::*;

    let Some(live) = row.filter(|row| row.id == resting_id) else {
        return MissingDuringFill { id: resting_id };
    };
    if live.remaining < receipt.amount {
        return ExceedsRemaining {
            id: resting_id,
            remaining: live.remaining,
            amount: receipt.amount,
        };
    }
    if receipt.amount <= 0 || remaining <= 0 {
        return InvalidStep;
    }
    let resting_remaining = live.remaining.saturating_sub(receipt.amount);
    Filled {
        remaining: remaining.saturating_sub(receipt.amount),
        resting_remaining,
        remove: resting_remaining == 0,
        receipt,
    }
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Input as I;

    match input {
        I::Place { amount, .. } if amount <= 0 => InvalidAmount { amount },
        I::Place { limit, .. } if limit < 0 => InvalidAmount { amount: limit },
        I::Cancel { id: 0 } => InvalidAmount { amount: 0 },
        I::Place { .. } | I::Cancel { .. } => ReadOwner,
        I::Owner {
            owner: OwnerKind::Location,
            ..
        } => PoolRemoved,
        I::Owner { command, .. } => match command {
            Command::Place { side: Side::Sell } => ReadStock,
            Command::Place { side: Side::Buy } => ReadCounter,
            Command::Cancel {} => ScanCancel,
        },
        I::Stock { amount, available } => {
            if amount <= 0 {
                InvalidStep
            } else if available < amount {
                Insufficient {
                    requested: amount,
                    available,
                }
            } else {
                ReadCounter
            }
        }
        I::Allocate { next } => {
            let id = next.max(1);
            Snapshot {
                id,
                next: id.saturating_add(1),
            }
        }
        I::Rank {
            side,
            original,
            row,
        } => {
            if side == row.side {
                return Skip;
            }
            // Reverse signed prices without negating i64::MIN.
            let price = match side {
                Side::Buy => row.limit,
                Side::Sell => !row.limit,
            };
            Ranked {
                key: (price, row.id, original),
            }
        }
        I::Locate {
            remaining,
            original,
            removed_before,
        } => {
            if remaining <= 0 {
                return StopScan;
            }
            match original.checked_sub(removed_before) {
                Some(index) => ReadIndex { index },
                None => NextCandidate,
            }
        }
        I::At { id, index, current } => {
            if current == Some(id) {
                Located { index }
            } else {
                FindFirst
            }
        }
        I::Find { id, row } => match row {
            Some(row) if row.id == id => Located { index: row.index },
            Some(_) => NextRow,
            None => NextCandidate,
        },
        I::Pair { incoming, resting } => pair(incoming, resting),
        I::Attempt {
            side,
            resting_id,
            seller,
            outcome,
        } => match outcome {
            Outcome::Insufficient {
                owner,
                resource: Resource::Electricity,
            } if side == Side::Buy && owner == seller => AutoCancel { id: resting_id },
            Outcome::Transferred { receipt } => ReadFill { receipt },
            _ => NextCandidate,
        },
        I::Seen { id, prior } => match prior {
            Some(old) if old == id => NextCandidate,
            Some(_) => NextRow,
            None => AppendCancelled { id },
        },
        I::Fill {
            remaining,
            resting_id,
            receipt,
            row,
        } => fill(remaining, resting_id, receipt, row),
        I::Finish { remaining } if remaining > 0 => Rest { remaining },
        I::Finish { .. } => Closed,
        I::CancelRow { id, owner, row } => match row {
            Some(entry) if entry.id == id && entry.owner == owner => Cancelled {
                id,
                side: entry.side,
                remaining: entry.remaining,
            },
            Some(_) => NextRow,
            None => NotFound,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{Input, decide};
    use serde_json::{Value, json};

    fn run(action: Value) -> Value {
        let bytes = serde_cbor::to_vec(&action).unwrap();
        let input: Input = serde_cbor::from_slice(&bytes).unwrap();
        serde_json::to_value(decide(input)).unwrap()
    }

    fn row(id: u64, owner: u64, side: &str, remaining: i64, limit: i64) -> Value {
        json!({"id":id,"owner":owner,"side":side,"remaining":remaining,"limit":limit})
    }

    #[test]
    fn amount_then_limit_then_owner() {
        let place = |amount: i64, limit: i64| {
            run(json!({"kind":"place","amount":amount,"limit":limit}))
        };
        assert_eq!(place(0, -2)["amount"], 0);
        assert_eq!(place(i64::MIN, -2)["amount"], i64::MIN);
        assert_eq!(place(1, -2)["amount"], -2);
        assert_eq!(place(1, 0)["kind"], "read_owner");
        assert_eq!(run(json!({"kind":"cancel","id":0}))["amount"], 0);
    }

    #[test]
    fn only_agent_sells_probe_stock_before_the_counter() {
        let owner = |kind: &str, side: &str| {
            run(json!({"kind":"owner","owner":kind,"command":{"kind":"place","side":side}}))
        };
        assert_eq!(owner("location", "sell")["kind"], "pool_removed");
        assert_eq!(owner("agent", "buy")["kind"], "read_counter");
        assert_eq!(owner("agent", "sell")["kind"], "read_stock");
        let stock = |n: i64| run(json!({"kind":"stock","amount":4,"available":n}));
        assert_eq!(stock(3)["kind"], "insufficient");
        assert_eq!(stock(4)["kind"], "read_counter");
    }

    #[test]
    fn zero_counter_becomes_one_and_maximum_does_not_wrap() {
        let issue = |n: u64| run(json!({"kind":"allocate","next":n}));
        assert_eq!(issue(0), json!({"kind":"snapshot","id":1,"next":2}));
        assert_eq!(issue(u64::MAX)["id"], u64::MAX);
        assert_eq!(issue(u64::MAX)["next"], u64::MAX);
    }

    #[test]
    fn signed_sort_key_preserves_opposite_price_id_and_original_order() {
        let rank = |side: &str, original: u64, entry: Value| {
            run(json!({"kind":"rank","side":side,"original":original,"row":entry}))
        };
        let buy = row(7, 1, "buy", 2, i64::MIN);
        assert_eq!(rank("buy", 0, buy.clone())["kind"], "skip");
        assert_eq!(rank("sell", 0, buy)["key"][0], i64::MAX);
        let high = row(8, 1, "buy", 2, i64::MAX);
        assert_eq!(rank("sell", 5, high)["key"], json!([i64::MIN,8,5]));
        let equal = row(u64::MAX, 1, "sell", 0, 5);
        let key = rank("buy", 9, equal);
        assert_eq!(key["key"], json!([5,u64::MAX,9]));
    }

    #[test]
    fn locate_stops_before_lookup_and_only_subtracts_prior_removals() {
        let locate = |left, n| {
            run(json!({"kind":"locate","remaining":left,"original":4,"removed_before":n}))
        };
        assert_eq!(locate(0, 2)["kind"], "stop_scan");
        assert_eq!(locate(1, 2)["index"], 2);
        assert_eq!(locate(1, 5)["kind"], "next_candidate");
    }

    #[test]
    fn prefer_shifted_slot_then_first_matching_id_without_owner_filter() {
        let probe = |current: Option<u64>| {
            run(json!({"kind":"at","id":9,"index":3,"current":current}))
        };
        assert_eq!(probe(Some(9))["index"], 3);
        assert_eq!(probe(None)["kind"], "find_first");
        assert_eq!(probe(Some(1))["kind"], "find_first");
        let find = |entry: Value| run(json!({"kind":"find","id":9,"row":entry}));
        assert_eq!(find(json!({"index":0,"id":8}))["kind"], "next_row");
        assert_eq!(find(json!({"index":1,"id":9}))["index"], 1);
        assert_eq!(find(Value::Null)["kind"], "next_candidate");
    }

    #[test]
    fn price_crossing_precedes_empty_order_cleanup() {
        let incoming = row(4, 1, "buy", 2, 3);
        let pair = |r: Value| run(json!({"kind":"pair","incoming":incoming,"resting":r}));
        assert_eq!(pair(row(7, 2, "sell", 0, 4))["kind"], "stop_scan");
        assert_eq!(pair(row(7, 2, "sell", -1, 3))["kind"], "auto_cancel");
        assert_eq!(pair(row(7, 2, "sell", 1, 3))["amount"], 1);
        assert_eq!(pair(row(7, 2, "sell", 8, 3))["amount"], 2);
    }

    #[test]
    fn incoming_sell_assigns_the_resting_buy_and_both_order_ids() {
        let probe = run(json!({
            "kind":"pair","incoming":row(9,12,"sell",3,1),"resting":row(5,22,"buy",4,2)
        }));
        assert_eq!(probe["seller"], 12);
        assert_eq!(probe["sell_id"], 9);
        assert_eq!(probe["buyer"], 22);
        assert_eq!(probe["buy_id"], 5);
        assert_eq!(probe["amount"], 3);
    }

    #[test]
    fn only_buy_side_seller_electricity_shortage_removes_the_resting_order() {
        let attempt = |side: &str, outcome: Value| {
            run(json!({
                "kind":"attempt","side":side,"resting_id":3,"seller":8,"outcome":outcome
            }))
        };
        let short = |owner: u64, resource: &str| {
            json!({"kind":"insufficient","owner":owner,"resource":resource})
        };
        let cancel = attempt("buy", short(8, "electricity"));
        assert_eq!(cancel, json!({"kind":"auto_cancel","id":3}));
        assert_eq!(attempt("sell", short(8, "electricity"))["kind"], "next_candidate");
        assert_eq!(attempt("buy", short(1, "electricity"))["kind"], "next_candidate");
        assert_eq!(attempt("buy", short(8, "other"))["kind"], "next_candidate");
        for kind in ["other_failure", "other_event"] {
            assert_eq!(attempt("buy", json!({"kind":kind}))["kind"], "next_candidate");
        }
    }

    #[test]
    fn cancellation_history_is_unique_in_encounter_order() {
        let seen = |prior: Option<u64>| run(json!({"kind":"seen","id":6,"prior":prior}));
        assert_eq!(seen(Some(3))["kind"], "next_row");
        assert_eq!(seen(Some(6))["kind"], "next_candidate");
        assert_eq!(seen(None), json!({"kind":"append_cancelled","id":6}));
    }

    #[test]
    fn post_transfer_reread_rejects_missing_changed_or_short_rows() {
        let finish = |entry: Value| {
            run(json!({"kind":"fill","remaining":8,"resting_id":7,"row":entry,
                "receipt":{"amount":3,"settlement_amount":12}}))
        };
        assert_eq!(finish(Value::Null)["kind"], "missing_during_fill");
        let changed = finish(json!({"id":5,"remaining":0}));
        assert_eq!(changed["kind"], "missing_during_fill");
        let short = finish(json!({"id":7,"remaining":2}));
        assert_eq!(short["kind"], "exceeds_remaining");
        assert_eq!(short["amount"], 3);
        let exact = finish(json!({"id":7,"remaining":3}));
        assert_eq!(exact["remove"], true);
        assert_eq!(exact["remaining"], 5);
        assert_eq!(exact["receipt"]["settlement_amount"], 12);
        let larger = finish(json!({"id":7,"remaining":8}));
        assert_eq!(larger["remove"], false);
        assert_eq!(larger["resting_remaining"], 5);
    }

    #[test]
    fn accepted_receipt_uses_actual_quantity_and_updated_resting_balance() {
        let event = run(json!({
            "kind":"attempt","side":"sell","seller":2,"resting_id":8,
            "outcome":{"kind":"transferred","receipt":{"amount":4,"settlement_amount":16}}
        }));
        assert_eq!(event["kind"], "read_fill");
        let result = run(json!({
            "kind":"fill","remaining":4,"resting_id":8,"receipt":event["receipt"],
            "row":{"id":8,"remaining":7}
        }));
        assert_eq!(result["remaining"], 0);
        assert_eq!(result["resting_remaining"], 3);
        assert_eq!(result["remove"], false);
        assert_eq!(result["receipt"], event["receipt"]);
    }

    #[test]
    fn only_positive_remainders_rest_on_the_book() {
        let end = |left: i64| run(json!({"kind":"finish","remaining":left}));
        assert_eq!(end(0)["kind"], "closed");
        assert_eq!(end(2), json!({"kind":"rest","remaining":2}));
    }

    #[test]
    fn explicit_cancel_matches_both_id_and_owner() {
        let scan = |entry: Value| {
            run(json!({"kind":"cancel_row","id":9,"owner":2,"row":entry}))
        };
        assert_eq!(scan(row(9, 1, "buy", 2, 1))["kind"], "next_row");
        assert_eq!(scan(row(8, 2, "sell", 2, 1))["kind"], "next_row");
        let cancelled = scan(row(9, 2, "sell", 4, 3));
        assert_eq!(cancelled["side"], "sell");
        assert_eq!(cancelled["remaining"], 4);
        assert_eq!(scan(Value::Null)["kind"], "not_found");
    }

    #[test]
    fn omissions_and_injected_conclusions_are_not_paid_misses() {
        for invalid in [
            json!({"kind":"seen","id":1}),
            json!({"kind":"find","id":1}),
            json!({"kind":"at","id":1,"index":2}),
            json!({"kind":"cancel_row","id":1,"owner":2}),
            json!({"kind":"place","limit":1,"amount":1,"admitted":true}),
            json!({"kind":"owner","owner":"agent","command":{"kind":"cancel","publish":true}}),
        ] {
            assert!(serde_json::from_value::<Input>(invalid).is_err());
        }
    }
}
