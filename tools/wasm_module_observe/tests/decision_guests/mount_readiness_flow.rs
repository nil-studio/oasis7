//! Private menu -> shortcut -> Hot preview -> menu. The fixture supplies
//! authorized endpoints and a prepared transfer. No ledger is published.
use super::{MOUNT, READINESS};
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

    let selected = step!(READINESS, "selected", {
        "kind":"commission_capability_logistics_drone","agent":1,"assembler_site":7
    });
    let (item, target) = (&selected["item"], &selected["target"]);
    assert_eq!(target, &json!({"class":"site","id":7}));
    let slot = |status: &str, units: Value| json!({"item":item,"target":target,"status":status,"remaining_service_units":units});
    let rows = [slot("retired", json!(0)), slot("active", json!(2))];
    let mut totals = json!({"total":0,"active":0,"remaining":0});
    macro_rules! scan {
        ($row:expr) => {{
            let counted = step!(MOUNT, "read_slot", {
                "kind":"slot","item":item,"target":target,"active":totals["active"],"row":$row
            });
            let out = step!(READINESS, "next_slot", {
                "kind":"slot","item":item,"target":target,"totals":totals,
                "row":$row,"counted":counted
            });
            totals = out["totals"].clone();
        }};
    }
    macro_rules! label {
        ($verdict:expr) => {{
            let end = step!(READINESS, "read_limit", {"kind":"end","totals":totals});
            let limit = step!(MOUNT, $verdict, {
                "kind":"slot","target":target,"item":item,"active":end["active"],"row":null
            });
            step!(READINESS, "label", {
                "kind":"limit","item":item,"totals":totals,"result":limit
            })
        }};
    }
    for row in &rows {
        scan!(row);
    }
    let first = label!("check_service");
    assert_eq!(first["disabled_by_cap"], false);
    assert_eq!(
        first["life"],
        json!({"remaining_service_units":2,"retired":1})
    );

    let mut ledger = Value::Null;
    for (path, expected) in [("menu", "enabled"), ("command", "use_ledger")] {
        let probe = step!(MOUNT, "resolve_site_ledger", {"kind":"target","class":target["class"]});
        step!(READINESS, "read_endpoint", {"kind":"target","path":path,"result":probe});
        let agent = step!(READINESS, "read_candidate", {
            "kind":"endpoint","path":path,"location":77
        });
        assert_eq!(agent["ledger"], "agent");
        let other = step!(READINESS, "read_candidate", {
            "kind":"candidate","path":path,"ledger":agent["ledger"],"target_location":77,
            "location":88
        });
        let local = step!(READINESS, "read_balance", {
            "kind":"candidate","path":path,"ledger":other["ledger"],"target_location":77,
            "location":77
        });
        let choice = step!(READINESS, expected, {
            "kind":"balance","path":path,"ledger":local["ledger"],"balance":1
        });
        if path == "command" {
            assert_eq!(choice["fallback"], false);
            let handles = json!({"agent":8,"assembler":10,"smelter":11});
            ledger = handles[choice["ledger"].as_str().unwrap()].clone();
        }
    }
    assert_eq!(ledger, 10);

    step!(MOUNT, "read_already_commissioned", {
        "kind":"dispatch","operator_exists":true,"decoded":"commission"
    });
    step!(MOUNT, "read_preview_receipt", {
        "kind":"request","chunk":"a:commission_capability_logistics_drone:9","last":true
    });
    let receipt = step!(MOUNT, "read_operator", {
        "kind":"receipt","mount":{"operator":1,"ledger":ledger,"target":target,"item":item},
        "requested":null,"existing":null
    });
    step!(MOUNT, "resolve_consume_ledger", {
        "kind":"operator","exists":true,"target":target["class"],"item":item
    });
    step!(MOUNT, "resolve_site_ledger", {"kind":"target","class":target["class"]});
    let mut count = step!(MOUNT, "read_slot", {"kind":"locations","consume":77,"target":77});
    for row in &rows {
        count = step!(MOUNT, "read_slot", {
            "kind":"slot","target":target,"item":item,"active":count["active"],"row":row
        });
    }
    step!(MOUNT, "check_service", {
        "kind":"slot","target":target,"item":item,"active":count["active"],"row":null
    });
    let material = step!(MOUNT, "read_material", {
        "kind":"service","item":item,"units":receipt["units"]
    });
    assert_eq!(&material["material"], item);
    let transfer = step!(MOUNT, "prepare_transfer", {"kind":"material","item":item,"balance":1});
    assert_eq!(transfer["amount"], 1);
    let staged = step!(MOUNT, "stage_active_slot_and_receipt", {
        "kind":"prepared","ordinal":2,"target_owner":1,"target_location":77,"units":receipt["units"]
    });

    // Append the staged slot after both earlier keys in this private view.
    let added = slot("active", staged["remaining_service_units"].clone());
    scan!(added);
    let full = label!("slot_cap");
    assert_eq!(full["disabled_by_cap"], true);
    assert_eq!(
        full["life"],
        json!({"remaining_service_units":5,"retired":1})
    );

    // Independently probe the unavailable endpoint on the uncapped snapshot.
    step!(READINESS, "requires_colocated_material", {
        "kind":"endpoint","path":"menu","location":null
    });
    let fallback = step!(READINESS, "use_ledger", {
        "kind":"endpoint","path":"command","location":null
    });
    assert_eq!(
        fallback,
        json!({"kind":"use_ledger","ledger":"agent","fallback":true})
    );
    assert_eq!(calls, 39);
}
