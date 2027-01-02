use super::{POWER, PRICE};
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
    assert_eq!(credit["fuel_after"], 0);
    let seller = &credit["after"];
    let market = json!({"min":1,"max":4,"base":4,"scarcity_bps":5000});
    macro_rules! prepare {
        ($amount:expr, $available:expr, $kind:expr) => {{
            step!(PRICE, "read_owners", {"kind":"amount","amount":$amount});
            step!(PRICE, "read_stock", {
                "kind":"owners","seller":{"kind":"agent","location":8},
                "buyer":{"kind":"agent","location":8}
            });
            step!(PRICE, $kind, {"kind":"stock","amount":$amount,"available":$available})
        }};
    }
    macro_rules! quote {
        ($stock:expr) => {
            step!(PRICE, "quoted", {"kind":"quote","stock":$stock,"market":market})
        };
    }

    // All three previews see the same post-generation stock. The configured
    // ceiling applies to the quote, not to the explicit price within the band.
    for (lane, first, requested) in [
        ("sale", "read_seller", 5),
        ("survival", "read_buyer", 0),
        ("sale", "read_seller", 6),
    ] {
        step!(PRICE, first, {"kind":"request","lane":lane,"requested":requested});
        let stock = prepare!(10, seller, "read_market");
        let quote = quote!(stock["stock"]);
        assert_eq!(quote["quoted"], 4);
        let kind = if requested == 6 {
            "out_of_band"
        } else {
            "resolved"
        };
        let outcome = step!(PRICE, kind, {
            "kind":"resolve","requested":requested,"quoted":quote["quoted"],
            "dynamic":true,"band_bps":2500
        });
        match requested {
            5 => {
                let sale = step!(PRICE, "sale_preview", {
                    "kind":"sale","current":seller,"amount":stock["stock"]["amount"],
                    "price":outcome["price"]
                });
                assert_eq!(sale["remaining"], 14);
                assert_eq!(sale["expected_revenue"], 50);
            }
            0 => {
                let buy = step!(PRICE, "survival_preview", {
                    "kind":"survival","current":3,"amount":stock["stock"]["amount"],
                    "price":outcome["price"]
                });
                assert_eq!(buy["recovered"], 13);
                assert_eq!(buy["price_or_time_cost"], 40);
            }
            _ => assert_eq!(outcome["deviation_bps"], "5000"),
        }
    }

    // An order probe is not a sale. Reopen both owners and stock after
    // crossing the limits. Model a successful simulator transfer separately.
    let probe = prepare!(10, seller, "read_market");
    let provisional = quote!(probe["stock"]);
    let retry = step!(PRICE, "retry_transfer", {
        "kind":"limits","side":"buy","quoted":provisional["quoted"],"sell":4,"buy":4
    });
    step!(PRICE, "prepare", {
        "kind":"request","lane":"transfer","requested":retry["requested"]
    });
    let reopened = prepare!(10, seller, "read_market");
    let fresh = quote!(reopened["stock"]);
    let resolved = step!(PRICE, "resolved", {
        "kind":"resolve","requested":retry["requested"],"quoted":fresh["quoted"],
        "dynamic":true,"band_bps":0
    });
    let amount = reopened["stock"]["amount"].as_i64().unwrap();
    let remaining = seller.as_i64().unwrap().checked_sub(amount).unwrap();
    let received = 3_i64.checked_add(amount).unwrap();
    assert_eq!(remaining + received, 27);
    let event = step!(PRICE, "settlement", {
        "kind":"transferred","amount":amount,"price":resolved["price"]
    });
    assert_eq!(event["settlement_amount"], 40);

    let short = prepare!(15, remaining, "insufficient");
    assert_eq!(short["requested"], 15);
    assert_eq!(short["available"], 14);
    assert_eq!(calls, 37);
}
