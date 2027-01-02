//! A sensor mounted at a site owned by someone else. The host holds
//! the original prepared charge, authorized ledger and matching slot.
use super::{BEACONS, EXPIRY, MOUNT, SPATIAL};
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

    let material = step!(MOUNT, "read_material", {
        "kind":"service","item":"sensor_pack","units":2
    });
    let charge = step!(MOUNT, "prepare_transfer", {
        "kind":"material","item":material["material"],"balance":1
    });
    let slot = step!(MOUNT, "stage_active_slot_and_receipt", {
        "kind":"prepared","ordinal":1,"target_owner":9,"target_location":3,"units":2
    });
    for authorized in [true, false] {
        step!(BEACONS, "read_observer", {"kind":"registry","decoded":true});
        step!(SPATIAL, "next_native", {
            "kind":"native","observer":7,"row":{"owner":9,"active":true}
        });
        step!(SPATIAL, "read_compat", {"kind":"native","observer":7,"row":null});
        let lookup = step!(SPATIAL, "read_site", {
            "kind":"compat","observer":7,"row":{
                "owner":slot["owner"],"item":charge["material"],"status":{"state":"active"},
                "units":slot["remaining_service_units"],"target_kind":"site",
                "agent":null,"site":6,"factory":null
            }
        });
        assert_eq!(lookup["site"], 6);
        step!(SPATIAL, "read_grants", {
            "kind":"site","observer":7,"row":{"owner":slot["owner"],"active":true}
        });
        let access = step!(SPATIAL, "access", {
            "kind":"grant","observer":7,"row":authorized.then_some(7)
        });
        let sensor = if authorized {
            step!(SPATIAL, "sensor", {"kind":"membership","result":access})
        } else {
            step!(SPATIAL, "next_compat", {"kind":"membership","result":access});
            step!(SPATIAL, "sensor", {"kind":"compat","observer":7,"row":null})
        };
        assert_eq!(sensor["present"], authorized);
        let position = step!(SPATIAL, "position", {
            "kind":"location","now":8,"row":{"location":3,"active":true,"effective_at":9}
        });
        assert!(position["location"].is_null());
        let chunk = step!(SPATIAL, "chunk", {"kind":"chunk","cm":[-1,0,0]});
        let live = step!(EXPIRY, "before_expiry", {
            "kind":"clock","status":"active","remaining_qty":2,"now":9,"expires_at_tick":10
        });
        let probe = step!(BEACONS, "read_environment", {
            "kind":"clock","result":live,"observer":7,"maker":9,"location":3,
            "position":position,"sensor":sensor
        });
        let distance = step!(BEACONS, "distance", {
            "kind":"environment","probe":probe,"observer":chunk["value"],
            "target":[1,0,0],"radius":1
        });
        let radius = step!(SPATIAL, "radius", distance);
        assert_eq!(radius["within"], false);
        let expected = if authorized { "visible" } else { "skip" };
        let view = step!(BEACONS, expected, {
            "kind":"adjacent","probe":probe,"result":radius
        });
        if authorized {
            let offer = step!(BEACONS, "fulfill", {
                "kind":"action","projection":view,"observer":7,"maker":9,
                "remaining_qty":2,"revision":3
            });
            assert_eq!(offer["disabled"], true);
        }
    }
    assert_eq!(calls, 33);
}
