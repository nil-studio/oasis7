//! Journaled survey fixture. The host supplies two ordered mounts and a
//! successful credit and reveal write. No production state is changed.
use super::{REVEAL, SENSOR, WEAR};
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

    let trigger = "sensor_pack_survey";
    let operator = 7;
    let site = 2;
    // The foreign pack covers the requested site. Our pack covers a
    // different site and location. Both are live at the settlement tick.
    let mount = |key: u64, owner: u64, target: u64| {
        json!({
            "outer_key":key,"owner":owner,"item":"sensor_pack","status":"active",
            "remaining_service_units":1,"target":{"class":"site","id":target}
        })
    };
    let foreign = mount(8, 4, site);
    let owned = mount(9, operator, 3);
    let visibility = |slot: &Value| {
        json!({
            "item":slot["item"],"status":slot["status"],"target":slot["target"],
            "remaining_service_units":slot["remaining_service_units"]
        })
    };

    step!(REVEAL, "read_freshness", {"kind":"slot","revealed":false,"trigger":trigger});
    let clock = step!(SENSOR, "read_registry", {"kind":"current","now":31});
    let scan = step!(SENSOR, "next", {"kind":"registry","decoded":true});
    let covered = step!(SENSOR, "next", {
        "kind":"slot","observer":operator,"scope":site,"count":scan["count"],
        "row":visibility(&foreign)
    });
    assert_eq!(covered["count"], 1);
    let lookup = step!(SENSOR, "read_site", {
        "kind":"slot","observer":operator,"scope":site,"count":covered["count"],
        "row":visibility(&owned)
    });
    assert_eq!(lookup["id"], 3);
    let other = step!(SENSOR, "next", {
        "kind":"site","scope":lookup["scope"],"count":lookup["count"],
        "row":{"active":true,"location":6}
    });
    assert_eq!(other["count"], covered["count"]);
    let end = step!(SENSOR, "read_time", {
        "kind":"slot","observer":operator,"scope":site,"count":other["count"],"row":null
    });
    let view = step!(SENSOR, "freshness", {
        "kind":"finish","count":end["count"],"assessed_tick":clock["assessed_tick"],
        "base_ttl_ticks":clock["base_ttl_ticks"],"now":31
    });
    assert_eq!(view["active_sensor_pack_slots"], 1);
    step!(REVEAL, "read_factory", {
        "kind":"survey","eligible":view["hazard_forecast_eligible"]
    });
    step!(REVEAL, "read_container", {"kind":"factory","site":site,"factory_site":site});
    let delivery = call(REVEAL, json!({"kind":"container","configured":false}));
    calls += 1;

    // No hold. Model the successful receipt only after the delivery decision.
    let receipt = match delivery["kind"].as_str() {
        Some("deliver_original") => json!({
            "outcome":"revealed","trigger":trigger,"settled_at_tick":31
        }),
        _ => panic!("unexpected delivery decision {delivery}"),
    };
    step!(WEAR, "read_mode", {
        "kind":"start","trigger":receipt["trigger"],"outcome":receipt["outcome"]
    });
    step!(WEAR, "read_registry", {"kind":"charter","mode":"active_v1"});
    step!(WEAR, "next", {"kind":"registry","decoded":true});
    let debit_row = |slot: &Value| {
        json!({
            "outer_key":slot["outer_key"],"item":slot["item"],"owner":slot["owner"],
            "status":slot["status"],"remaining_service_units":slot["remaining_service_units"]
        })
    };
    step!(WEAR, "next", {
        "kind":"slot","operator":operator,"settled_at_tick":receipt["settled_at_tick"],
        "row":debit_row(&foreign)
    });
    let debit = step!(WEAR, "debit", {
        "kind":"slot","operator":operator,"settled_at_tick":receipt["settled_at_tick"],
        "row":debit_row(&owned)
    });
    assert_eq!(
        debit,
        json!({
            "kind":"debit","outer_key":owned["outer_key"],"remaining_service_units":0,
            "retirement":{"retired_at_tick":31,"reason":"sensor_pack_service_units_exhausted"}
        })
    );

    let retry = step!(REVEAL, "already_revealed", {
        "kind":"slot","trigger":trigger,"revealed":receipt["outcome"] == "revealed"
    });
    step!(WEAR, "skip", {"kind":"start","trigger":trigger,"outcome":retry["kind"]});
    assert_eq!(calls, 18);
}
