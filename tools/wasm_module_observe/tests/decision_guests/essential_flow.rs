//! Private gear fixture. The host supplies successful authority and location
//! checks, an empty review list and the paid world facts. No writes occur.
use super::{ESSENTIAL, RESOURCES, SUPPLY_DELIVERY};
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

    let interval = 900;
    let now = 959;
    let registration = json!({
        "obligation":1,"beneficiary":2,"controller":3,"region":4,"location":5,
        "registered_at":10,"electricity_per_interval":100,"public_critical":false,
        "recipes":6,"source_ref":7
    });
    step!(SUPPLY_DELIVERY, "check_authority", {"kind":"batch","present":true});
    step!(SUPPLY_DELIVERY, "read_service", {
        "kind":"need","present":true,"actor":8,"provider":8,"allocated":true,
        "quantity":9,"allocation":9,"remaining":9,"now":interval,"interval_start":interval
    });
    step!(SUPPLY_DELIVERY, "check_provider", {
        "kind":"service","beneficiary":2,"location":5,
        "registration":{
            "beneficiary":registration["beneficiary"],"location":registration["location"]
        }
    });
    step!(SUPPLY_DELIVERY, "check_beneficiary", {"kind":"provider_location","valid":true});
    step!(SUPPLY_DELIVERY, "read_reviews", {"kind":"beneficiary_location","valid":true});
    let delivery = step!(SUPPLY_DELIVERY, "prepare_delivery", {
        "kind":"settle","quantity":9,"allocation":9,"remaining":9,
        "reserved":9,"fulfilled":0,"power":null
    });
    assert_eq!(delivery["create_power"], true);
    assert_eq!(delivery["power_remaining"], 9);
    assert_eq!(delivery["delivered"], 9);

    // Paged preparation for one recipe.assembler.gear batch at the last tick.
    let required = 4;
    step!(ESSENTIAL, "read_service", {"kind":"minimum","present":true});
    step!(ESSENTIAL, "check_owner", {
        "kind":"service","actor":2,"registration":registration,"service":registration,
        "registered_at":10,"now":now
    });
    step!(ESSENTIAL, "next_blocked", {
        "kind":"identity","controller":registration["controller"],
        "source_ref":registration["source_ref"],"owner_source":7,"operator":2,
        "owner":{"player":3,"source":7,"primary":2}
    });
    step!(ESSENTIAL, "read_location", {"kind":"blocked","actor":2,"row":null});
    step!(ESSENTIAL, "read_anchor", {
        "kind":"location","actor":2,"location":5,"now":now,
        "row":{"active":true,"agent":2,"location":5,"effective_at":800}
    });
    step!(ESSENTIAL, "read_scope", {
        "kind":"anchor","location":5,"now":now,
        "row":{"active":true,"location":5,"effective_at":800}
    });
    let service = json!({"beneficiary":registration["beneficiary"],"member":12});
    let lookup = step!(ESSENTIAL, "read_power", {
        "kind":"scope","actor":2,"recipe":12,"quantity":required,"now":now,"service":service
    });
    assert_eq!(lookup["interval_start"], interval);
    let cell = json!({
        "beneficiary":registration["beneficiary"],"remaining":delivery["power_remaining"]
    });
    let first = step!(ESSENTIAL, "debit", {
        "kind":"power","actor":2,"quantity":required,"row":cell,"latest":null
    });
    assert_eq!(first["remaining"], 5);

    step!(RESOURCES, "next_stack", {
        "kind":"validate","row":{"text":"iron_ingot","more":false,"amount":2}
    });
    step!(RESOURCES, "begin_balances", {"kind":"validate","row":null});
    let read = step!(RESOURCES, "read_balance", {
        "kind":"material","route":"schedule","amount":2
    });
    let advance = step!(RESOURCES, "next_material", {
        "kind":"balance","requested":read["requested"],"route":read["route"],"available":8
    });
    step!(RESOURCES, "check_power", {
        "kind":"material","route":advance["route"],"amount":null
    });
    let power = step!(RESOURCES, "read_electricity", {"kind":"power","required":required});
    let preview = step!(ESSENTIAL, "preview_power", {
        "kind":"preview","personal":1,"required":power["requested"]
    });
    assert_eq!(preview["available"], 4);
    step!(RESOURCES, "ready", {
        "kind":"electricity","requested":power["requested"],"available":preview["available"]
    });
    // Model a successful RecipeStarted before checking the factory site.
    step!(ESSENTIAL, "prepare_replay", {
        "kind":"factory","path":"paged","required":registration["location"],"location":5
    });

    // Probe subsequent reads of the very same cell with staged debits.
    let second = step!(ESSENTIAL, "debit", {
        "kind":"power","actor":2,"quantity":required,"row":cell,"latest":first["remaining"]
    });
    assert_eq!(second["remaining"], 1);
    step!(ESSENTIAL, "resource_blocked", {
        "kind":"power","actor":2,"quantity":required,"row":cell,"latest":second["remaining"]
    });
    let next = step!(ESSENTIAL, "read_power", {
        "kind":"scope","actor":2,"recipe":12,"quantity":required,"now":960,"service":service
    });
    assert_eq!(next["interval_start"], 960);
    step!(ESSENTIAL, "resource_blocked", {
        "kind":"power","actor":2,"quantity":required,"row":null,"latest":null
    });
    assert_eq!(calls, 27);
}
