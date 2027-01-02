//! Simulator order fixture. Use the private generation balance as the post-
//! generation snapshot. Exercise fresh pricing after a crossed quote. Stock
//! movement below is local arithmetic, not a live resource transfer.
use super::{AUCTION, POWER, PRICE};
use serde_json::{Value, json};

pub(super) fn check(call: &mut impl FnMut(&str, Value) -> Value) {
    let mut calls = 0;
    macro_rules! step {
        ($id:ident, $kind:expr, $action:tt) => {{
            let result = call($id, json!($action));
            assert_eq!(result["kind"], $kind, "{}: {}", $id, result);
            calls += 1;
            result
        }};
    }

    let plant = step!(POWER, "profile", {
        "kind":"profile","factory_id":"factory.power.thermal.mk1","tags":[]
    });
    let credit = step!(POWER, "credited", {
        "kind":"plan","plant":plant["plant"],"path":"gross","reason":"depreciation_tick",
        "current_ppm":1000,"previous_ppm":1000,"next_ppm":999,"status":"running",
        "fuel_available":1,"owner_electricity":0
    });
    assert_eq!(credit["after"], 24);

    step!(AUCTION, "read_owner", {"kind":"place","amount":15,"limit":5});
    step!(AUCTION, "read_counter", {
        "kind":"owner","owner":"agent","command":{"kind":"place","side":"buy"}
    });
    let counter = step!(AUCTION, "snapshot", {"kind":"allocate","next":9});
    assert_eq!(counter["next"], 10);
    let mut incoming = json!({
        "id":counter["id"],"owner":99,"side":"buy","remaining":15,"limit":5
    });
    let mut book = vec![
        json!({"id":8,"owner":88,"side":"sell","remaining":10,"limit":4}),
        json!({"id":7,"owner":77,"side":"sell","remaining":8,"limit":4}),
        json!({"id":6,"owner":66,"side":"sell","remaining":5,"limit":6}),
    ];
    let mut ranked = Vec::new();
    for (original, order) in book.iter().enumerate() {
        let rank = step!(AUCTION, "ranked", {
            "kind":"rank","side":incoming["side"],"original":original,"row":order
        });
        let key: (i64, u64, usize) = serde_json::from_value(rank["key"].clone()).unwrap();
        ranked.push((key, order.clone()));
    }
    ranked.sort_by_key(|(key, _)| *key);
    assert_eq!(ranked[0].1["id"], 7);
    assert_eq!(ranked[1].1["id"], 8);
    assert_eq!(ranked[2].1["id"], 6);

    macro_rules! prepare {
        ($amount:expr, $available:expr, $kind:expr) => {{
            step!(PRICE, "read_owners", {"kind":"amount","amount":$amount});
            step!(PRICE, "read_stock", {
                "kind":"owners","seller":{"kind":"agent","location":1},
                "buyer":{"kind":"agent","location":1}
            });
            step!(PRICE, $kind, {"kind":"stock","amount":$amount,"available":$available})
        }};
    }
    let market = json!({"min":1,"max":7,"base":4,"scarcity_bps":5000});
    let mut removed = Vec::new();
    for ((_, id, original), row) in ranked {
        let before = removed.iter().filter(|&&index| index < original).count();
        let shifted = step!(AUCTION, "read_index", {
            "kind":"locate","remaining":incoming["remaining"],
            "original":original,"removed_before":before
        });
        let index = shifted["index"].as_u64().unwrap() as usize;
        let at = step!(AUCTION, "located", {
            "kind":"at","id":id,"index":index,"current":book[index]["id"]
        });
        let index = at["index"].as_u64().unwrap() as usize;
        let expected = if id == 6 { "stop_scan" } else { "probe" };
        let pair = step!(AUCTION, expected, {"kind":"pair","incoming":incoming,"resting":row});
        if pair["kind"] == "stop_scan" {
            assert_eq!(original, 2);
            assert_eq!(index, 0);
            break;
        }
        assert_eq!(pair["buyer"], 99);
        assert_eq!(pair["buy_id"], counter["id"]);
        assert_eq!(pair["sell_id"], id);
        if pair["seller"] == 77 {
            let short = prepare!(pair["amount"], 0, "insufficient");
            assert_eq!(short["requested"], 8);
            let stale = step!(AUCTION, "auto_cancel", {
                "kind":"attempt","side":incoming["side"],"resting_id":id,"seller":pair["seller"],
                "outcome":{"kind":short["kind"],"owner":pair["seller"],"resource":"electricity"}
            });
            assert_eq!(book.remove(index)["id"], stale["id"]);
            let cancelled = step!(AUCTION, "append_cancelled", {
                "kind":"seen","id":stale["id"],"prior":null
            });
            assert_eq!(cancelled["id"], 7);
            removed.push(original);
            continue;
        }

        assert_eq!(pair["seller"], 88);
        let stock = prepare!(pair["amount"], credit["after"], "read_market");
        let quote = step!(PRICE, "quoted", {
            "kind":"quote","stock":stock["stock"],"market":market
        });
        let retry = step!(PRICE, "retry_transfer", {
            "kind":"limits","side":incoming["side"],"quoted":quote["quoted"],
            "sell":pair["sell"],"buy":pair["buy"]
        });
        step!(PRICE, "prepare", {
            "kind":"request","lane":"transfer","requested":retry["requested"]
        });
        let fresh = prepare!(pair["amount"], credit["after"], "read_market");
        let reopened = step!(PRICE, "quoted", {
            "kind":"quote","stock":fresh["stock"],"market":market
        });
        let resolved = step!(PRICE, "resolved", {
            "kind":"resolve","requested":retry["requested"],"quoted":reopened["quoted"],
            "dynamic":true,"band_bps":0
        });
        let amount = fresh["stock"]["amount"].as_i64().unwrap();
        let debit = credit["after"].as_i64().unwrap().checked_sub(amount).unwrap();
        let received = 0_i64.checked_add(amount).unwrap();
        assert_eq!((debit, received), (14, 10));
        let settlement = step!(PRICE, "settlement", {
            "kind":"transferred","amount":amount,"price":resolved["price"]
        });
        let effect = step!(AUCTION, "read_fill", {
            "kind":"attempt","side":incoming["side"],"resting_id":id,"seller":pair["seller"],
            "outcome":{"kind":"transferred","receipt":{
                "amount":amount,"settlement_amount":settlement["settlement_amount"]
            }}
        });
        let live = &book[index];
        let fill = step!(AUCTION, "filled", {
            "kind":"fill","remaining":incoming["remaining"],"resting_id":id,
            "receipt":effect["receipt"],"row":{"id":live["id"],"remaining":live["remaining"]}
        });
        assert_eq!(fill["receipt"]["settlement_amount"], 40);
        assert_eq!(fill["remove"], true);
        assert_eq!(fill["resting_remaining"], 0);
        assert_eq!(book.remove(index)["id"], 8);
        removed.push(original);
        incoming["remaining"] = fill["remaining"].clone();
    }
    let rest = step!(AUCTION, "rest", {"kind":"finish","remaining":incoming["remaining"]});
    assert_eq!(rest["remaining"], 5);
    book.push(incoming);

    step!(AUCTION, "read_owner", {"kind":"cancel","id":counter["id"]});
    step!(AUCTION, "scan_cancel", {"kind":"owner","owner":"agent","command":{"kind":"cancel"}});
    step!(AUCTION, "next_row", {
        "kind":"cancel_row","id":counter["id"],"owner":99,"row":book[0]
    });
    let cancelled = step!(AUCTION, "cancelled", {
        "kind":"cancel_row","id":counter["id"],"owner":99,"row":book[1]
    });
    assert_eq!(cancelled["remaining"], rest["remaining"]);
    assert_eq!(cancelled["side"], "buy");
    assert_eq!(calls, 41);
}
