//! Private projections over one factory's settled slag and the builder's
//! frame ledger. Host fixtures assume authorization, successful paid reads,
//! co-location, valid transfer previews and no held output to refill stock.
//! Model committed balances only after success. No live writes or activation.
use super::{BACKFILL, CLEAR};
use serde_json::{Value, json};

pub(super) fn check(mut call: impl FnMut(&str, Value) -> Value) {
    let mut calls = 0;
    macro_rules! step {
        ($id:ident, $kind:expr, $action:tt) => {{
            let result = call($id, json!($action));
            assert_eq!(result["kind"], $kind, "{}: {}", $id, result);
            calls += 1;
            result
        }};
    }

    // Operator 1, factory 2, exact material "slag" (3). The two chunks
    // classify the raw key already used for the host's balance read.
    let key = json!([[1, 2, 3], 5]);
    step!(CLEAR, "read_receipt", {"kind":"request","chunk":"clear-1","last":true});
    step!(CLEAR, "read_operator", {"kind":"receipt","request":key,"existing":null});
    step!(CLEAR, "read_quote", {"kind":"operator","present":true});
    let prefix = step!(CLEAR, "more_material", {
        "kind":"quote","electricity":5,"stock":12,"amount":key[1],
        "tail":"","chunk":"sl","last":false
    });
    let check = step!(CLEAR, "check_scope", {
        "kind":"quote","electricity":5,"stock":12,"amount":key[1],
        "tail":prefix["tail"],"chunk":"ag","last":true
    });
    let clear = step!(CLEAR, "quoted", {"kind":"scope","quote":check["quote"],"allowed":true});
    assert!(clear["blocking"].is_null());
    assert_eq!(clear["electricity_after"], 2);
    let before = clear["quote"]["available_amount"].as_i64().unwrap();
    let mut stock = before - clear["quote"]["requested_amount"].as_i64().unwrap();
    assert_eq!(stock, 7);
    step!(CLEAR, "read_receipt", {"kind":"request","chunk":"clear-1","last":true});
    step!(CLEAR, "replay", {"kind":"receipt","request":key,"existing":key});

    // Same explicit route-prep request on either side of clearance.
    for (slag, expected) in [(before, "quoted"), (stock, "blocked")] {
        let ask = step!(BACKFILL, "read_quote_agent", {"kind":"quote","base":5,"requested":2});
        step!(BACKFILL, "read_scopes", {
            "kind":"quote_agent","cost":ask["cost"],"present":true,
            "target":"route_prep","consume":6,"agent_ledger":6
        });
        let route = step!(BACKFILL, expected, {
            "kind":"scopes","cost":ask["cost"],"locations":[4,4,4],"available":[slag,3]
        });
        assert_eq!(route["cost"]["slag"], 8);
        if expected == "blocked" {
            assert_eq!(route["reason"], "insufficient_slag");
        }
    }

    // Both specs pass the aggregate quote. Only the second can keep one
    // structural frame per stack. A replay uses the original build job.
    let target = "build_factory";
    let mut saved = Value::Null;
    for (action, second, replay) in [(10, 1, false), (11, 2, false), (12, 2, true)] {
        let prior = replay.then(|| json!({"job":saved["job"]}));
        let outer = step!(BACKFILL, "preview", {
            "kind":"outer","target":target,"action":action,"prior":prior
        });
        assert_eq!(outer["replay"].as_bool(), Some(replay));
        let id = if second == 1 { "build-a" } else { "build-b" };
        step!(BACKFILL, "more_request", {"kind":"request","chunk":" ","last":false});
        step!(BACKFILL, "digest_then_registry", {"kind":"request","chunk":id,"last":true});
        let identity = json!({
            "operator":1,"job":outer["job"],"site":7,"slag_ledger":5,
            "consume_ledger":6,"offset":1,"target_digest":20 + second
        });
        let expected = if replay { "scan_spec" } else { "read_operator" };
        let receipt = step!(BACKFILL, expected, {
            "kind":"receipt","target":target,"expected":identity,"row":saved
        });
        let frame = |amount| json!({"material":"structural_frame","amount":amount});
        let rows = [frame(1), frame(second)];
        let spec = if replay {
            assert_eq!(outer["job"], 11);
            receipt
        } else {
            step!(BACKFILL, "read_quote", {"kind":"operator","present":true});
            let mut base = json!(0);
            for row in &rows {
                let sum = step!(BACKFILL, "next_sum", {"kind":"sum","base":base,"row":row});
                assert_eq!(sum["overflow"].as_bool(), Some(false));
                base = sum["base"].clone();
            }
            let ask = step!(BACKFILL, "read_quote_agent", {
                "kind":"quote","base":base,"requested":identity["offset"]
            });
            step!(BACKFILL, "read_scopes", {
                "kind":"quote_agent","cost":ask["cost"],"present":true,"target":target,
                "consume":identity["consume_ledger"],"agent_ledger":6
            });
            let quote = step!(BACKFILL, "quoted", {
                "kind":"scopes","cost":ask["cost"],"locations":[4,4,4],"available":[stock,3]
            });
            step!(BACKFILL, "scan_spec", {
                "kind":"execute","target":target,"cost":quote["cost"]
            })
        };
        let mut base = json!(0);
        for row in &rows {
            let sum = step!(BACKFILL, "next_sum", {"kind":"sum","base":base,"row":row});
            assert_eq!(sum["overflow"].as_bool(), Some(false));
            base = sum["base"].clone();
        }
        let mut adjust = step!(BACKFILL, "start_adjustment", {
            "kind":"recheck","base":base,"offset":spec["offset"]
        });
        for row in &rows {
            adjust = step!(BACKFILL, "adjusted", {
                "kind":"adjust","remaining":adjust["remaining"],"row":row
            });
            assert_eq!(adjust["amount"], 1);
        }
        let expected = match (second, replay) {
            (1, _) => "adjustment_failed",
            (_, true) => "replay",
            _ => "prepare_transfers",
        };
        let finish = step!(BACKFILL, expected, {
            "kind":"finish","mode":spec["mode"],"remaining":adjust["remaining"]
        });
        if expected == "prepare_transfers" {
            assert!(finish["frames"].is_null());
            stock -= finish["slag"].as_i64().unwrap();
            saved = identity;
        }
    }
    assert_eq!(stock, 3);
    let again = step!(CLEAR, "check_scope", {
        "kind":"quote","electricity":clear["electricity_after"],"stock":stock,
        "amount":key[1],"tail":"","chunk":"slag","last":true
    });
    let denied = step!(CLEAR, "quoted", {
        "kind":"scope","quote":again["quote"],"allowed":true
    });
    assert_eq!(denied["blocking"], "insufficient_stock");
    assert!(denied["electricity_after"].is_null());
    // Separate read-only snapshot with the same stock and depleted power.
    // A blocked clearance quote must not suppress the alternative preview.
    // Stock 3 still requests a one-frame discount, requiring 4 units of slag.
    let view = step!(CLEAR, "comparison", {
        "kind":"compare","tail":"","raw_prefix":"","chunk":"slag","last":true,"settled":stock
    });
    let view_check = step!(CLEAR, "check_scope", {
        "kind":"quote","electricity":0,"stock":stock,"amount":view["clear"],
        "tail":"","chunk":"slag","last":true
    });
    let blocked = step!(CLEAR, "quoted", {
        "kind":"scope","quote":view_check["quote"],"allowed":true
    });
    assert_eq!(blocked["blocking"], "insufficient_electricity");
    let route = call(BACKFILL, view["route"].clone());
    calls += 1;
    assert_eq!(route["kind"], "read_quote_agent");
    assert_eq!(route["cost"], json!({"base":8,"offset":1,"net":7,"slag":4}));
    step!(BACKFILL, "read_scopes", {
        "kind":"quote_agent","cost":route["cost"],"present":true,
        "target":"route_prep","consume":6,"agent_ledger":6
    });
    let denied = step!(BACKFILL, "blocked", {
        "kind":"scopes","cost":route["cost"],"locations":[4,4,4],"available":[stock,1]
    });
    assert_eq!(denied["reason"], "insufficient_slag");
    assert_eq!(calls, 66);
}
