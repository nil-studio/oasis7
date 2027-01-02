//! Private menu and independent revalidation probes. Keys 1 and 2 are
//! agents a and b, location 4 is s. No post, release or fill is committed.
use super::{BEACONS, EXPIRY, SPATIAL, TRADE};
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

    step!(BEACONS, "read_registry", {"kind":"menu","registry_present":true});
    step!(BEACONS, "read_observer", {"kind":"registry","decoded":true});
    step!(SPATIAL, "read_compat", {"kind":"native","observer":1,"row":null});
    let sensor = step!(SPATIAL, "sensor", {"kind":"compat","observer":1,"row":null});
    assert_eq!(sensor["present"], false);
    let location = json!({"kind":"location","now":9,"row":{
        "active":true,"effective_at":8,"location":4
    }});
    let position = step!(SPATIAL, "position", location);
    macro_rules! clock {
        ($expiry:expr, $status:expr, $next:expr, $maker:expr, $loc:expr, $obs:expr, $pos:expr) => {{
            let result = step!(EXPIRY, $status, {
                "kind":"clock","status":"active","remaining_qty":3,"now":9,"expires_at_tick":$expiry
            });
            step!(BEACONS, $next, {
                "kind":"clock","result":result,"observer":1,"maker":$maker,"location":$loc,
                "position":$pos,"sensor":$obs
            })
        }};
    }
    clock!(9, "due", "skip", 1, 4, sensor, position);
    let near = clock!(
        10,
        "before_expiry",
        "read_environment",
        2,
        5,
        sensor,
        position
    );
    let distance = step!(BEACONS, "distance", {
        "kind":"environment","probe":near,"observer":[0,0,0],"target":[1,0,0],"radius":1
    });
    let radius = step!(SPATIAL, "radius", distance);
    assert_eq!(radius["within"], true);
    let neighbor = step!(BEACONS, "visible", {"kind":"adjacent","probe":near,"result":radius});
    let here = clock!(
        10,
        "before_expiry",
        "read_environment",
        2,
        4,
        sensor,
        position
    );
    let local = step!(BEACONS, "visible", {
        "kind":"environment","probe":here,"observer":[0,0,0],"target":null,"radius":1
    });
    let own = clock!(
        10,
        "before_expiry",
        "read_environment",
        1,
        6,
        sensor,
        position
    );
    let remote = step!(BEACONS, "visible", {
        "kind":"environment","probe":own,"observer":[0,0,0],"target":null,"radius":1
    });
    assert_eq!(remote["observer_colocated"], true);

    let disabled = step!(BEACONS, "fulfill", {
        "kind":"action","observer":1,"maker":2,"revision":7,"remaining_qty":3,"projection":neighbor
    });
    assert_eq!(disabled["disabled"], true);
    let fill = step!(BEACONS, "fulfill", {
        "kind":"action","observer":1,"maker":2,"revision":5,"remaining_qty":3,"projection":local
    });
    assert_eq!(fill["disabled"], false);
    assert_eq!(fill["taker_agent_ledger"], 1);
    let cancel = step!(BEACONS, "cancel", {
        "kind":"action","observer":1,"maker":1,"revision":8,"remaining_qty":3,"projection":remote
    });
    step!(BEACONS, "read_post_location", {"kind":"post_gate","enabled":true});
    let fresh = step!(SPATIAL, "position", location);
    let post = step!(BEACONS, "post", {"kind":"post","position":fresh,"now":9});
    assert_eq!(post["site"], 4);
    assert_eq!(post["maker_site_ledger"], 4);
    assert_eq!(post["expires_at_tick"], 29);

    // Feed the menu terms back into each operation's own admission.
    step!(TRADE, "check_keys", {"kind":"command","unbuilt_pioneer":false});
    step!(TRADE, "read_receipt", {
        "kind":"keys","request_id":"fill:f:5:a:9","beacon_id":"f","site_id":"s","material_kind":null
    });
    let request = json!({
        "taker":"a","ledger":"agent:a","site_id":"s","beacon_id":"f",
        "qty":fill["fill_qty"],"revision":fill["expected_revision"]
    });
    step!(TRADE, "read_slot", {"kind":"filling","request":request,"receipt":null});
    step!(TRADE, "verify_taker", {
        "kind":"slot","request":request,"now":9,"row":{"site_id":"s","maker":"b",
        "active_status":true,"remaining":3,"revision":5,"expires_at":10}
    });
    step!(EXPIRY, "read_receipt", {
        "kind":"cancel","request_id":"cancel:c:8:a:9","beacon_id":"c","site_id":"r"
    });
    step!(EXPIRY, "read_slot", {
        "kind":"cancel_receipt","maker":"a","site_id":"r","beacon_id":"c",
        "expected_revision":cancel["expected_revision"],"receipt":null
    });
    let release = step!(EXPIRY, "release", {
        "kind":"cancel_slot","maker":"a","site_id":"r",
        "expected_revision":cancel["expected_revision"],"slot":{
            "site_id":"r","maker_owner_id":"a","status":"active","remaining_qty":3,
            "escrow":{"revision":8,"side":"sell_material",
                      "settlement_currency":"electricity","locked_escrow_balance":3}
        }
    });
    assert_eq!(release["new_revision"], 9);
    step!(TRADE, "check_keys", {"kind":"command","unbuilt_pioneer":false});
    step!(TRADE, "read_receipt", {
        "kind":"keys","request_id":"post:s:a:9","beacon_id":"beacon-s-9",
        "site_id":"s","material_kind":post["material_kind"]
    });
    step!(TRADE, "read_post_id", {
        "kind":"posting","receipt":null,"now":9,"request":{
            "maker":"a","ledger":"site:s","site_id":"s","beacon_id":"beacon-s-9",
            "side":post["side"],"material_kind":post["material_kind"],"qty":post["qty"],
            "currency":post["settlement_currency"],
            "unit_price":post["unit_price_electricity_or_oc"],
            "expires_at":post["expires_at_tick"]
        }
    });
    step!(TRADE, "verify_site_and_maker", {"kind":"post_id","occupied":false});

    // A second projection sees a remote order only through a mounted sensor.
    step!(BEACONS, "read_observer", {"kind":"registry","decoded":true});
    let active = step!(SPATIAL, "sensor", {
        "kind":"native","observer":1,"row":{"active":true,"owner":1}
    });
    let position2 = step!(SPATIAL, "position", location);
    let sensed = clock!(
        10,
        "before_expiry",
        "read_environment",
        2,
        6,
        active,
        position2
    );
    let view = step!(BEACONS, "visible", {
        "kind":"environment","probe":sensed,"observer":[0,0,0],"target":null,"radius":1
    });
    assert_eq!(view["observer_colocated"], false);
    assert_eq!(calls, 41);
}
