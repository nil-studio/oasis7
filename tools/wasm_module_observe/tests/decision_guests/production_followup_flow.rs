//! Private scheduling projections. Each lane starts at the same idle gear
//! factory. The host supplies identities, encodes original diagnostics and
//! models independent snapshots. No events are appended in this fixture.
use super::{CONTAINER, FOLLOW, RESOURCES};
use serde_json::{Value, json};

// Match OutputContainerFull::encode_rule_note including its field order.
// Handle 6 denotes gear. The host retains the raw factory and ledger.
fn note(full: &Value) -> String {
    #[derive(serde::Serialize)]
    struct Full<'a> {
        factory_id: &'a str,
        output_ledger: &'a str,
        blocking_kind: &'a str,
        current_output: &'a Value,
        in_flight_reserved_output: &'a Value,
        planned_output: &'a Value,
        capacity_limit: &'a Value,
        shortfall_capacity: &'a Value,
        distinct_slots_used: &'a Value,
        max_distinct_slots: &'a Value,
        slot_limit_exceeded: &'a Value,
    }
    assert_eq!(full["blocking_kind"], 6);
    let row = Full {
        factory_id: "factory.assembler.mk1",
        output_ledger: "factory:factory.assembler.mk1",
        blocking_kind: "gear",
        current_output: &full["current_output"],
        in_flight_reserved_output: &full["in_flight_reserved_output"],
        planned_output: &full["planned_output"],
        capacity_limit: &full["capacity_limit"],
        shortfall_capacity: &full["shortfall_capacity"],
        distinct_slots_used: &full["distinct_slots_used"],
        max_distinct_slots: &full["max_distinct_slots"],
        slot_limit_exceeded: &full["slot_limit_exceeded"],
    };
    let encoded = serde_json::to_string(&row).unwrap();
    format!(
        "output_container_full:v1:{encoded} (OutputContainerFull: factory={} \
         blocking_kind={} shortfall={}; clear byproducts via ClearByproductToSink \
         or BackfillSlagSubgrade)",
        row.factory_id, row.blocking_kind, row.shortfall_capacity
    )
}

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

    for (lane, history) in [("hot", "captured"), ("paged", "read_original_factory")] {
        let action = "schedule_recipe";
        let idle = json!({"active_jobs":0,"status":"idle"});
        let reject = json!({"kind":"action_rejected","action_id":9});
        step!(FOLLOW, "read_factory", {"kind":"original","action":action});
        let limit = step!(CONTAINER, "read_amounts", {"kind":"capacity","limit":48});
        let full = step!(CONTAINER, "full", {
            "kind":"check","key":6,"limit":limit["limit"],"slots":6,"distinct":1,
            "amounts":{"settled":48,"reserved":0,"planned":1}
        });
        assert_eq!(full["shortfall_capacity"], 1);
        step!(FOLLOW, "classify", {
            "kind":"result","lane":lane,"original_id":9,"before":idle,"event":reject
        });
        let start = step!(FOLLOW, "read_text", {"kind":"classify","reason":{"kind":"rule_denied"}});
        let raw = note(&full);
        let first = step!(FOLLOW, "read_text", {
            "kind":"text","cursor":start["cursor"],"part":&raw[..12],"last":false
        });
        let block = step!(FOLLOW, "block", {
            "kind":"text","cursor":first["cursor"],"part":&raw[12..],"last":true
        });
        assert_eq!(block["blocker_kind"], "output_container_full");
        assert_eq!(block["detail"]["kind"], "joined_notes");

        // Independent resource failures with sufficient output capacity.
        step!(FOLLOW, "read_factory", {"kind":"original","action":action});
        let material = step!(RESOURCES, "read_balance", {
            "kind":"material","route":"schedule","amount":2
        });
        let short = step!(RESOURCES, "short_material", {
            "kind":"balance","route":material["route"],
            "requested":material["requested"],"available":1
        });
        step!(FOLLOW, "classify", {
            "kind":"result","lane":lane,"original_id":9,"before":idle,"event":reject
        });
        let missing = step!(FOLLOW, "block", {
            "kind":"classify","reason":{"kind":"insufficient_material","material":5,
            "requested":short["requested"],"available":short["available"]}
        });
        assert_eq!(missing["blocker_kind"], "material_shortage");
        assert_eq!(missing["detail"]["key"], 5);
        let prefix = missing["detail"]["prefix"].as_str().unwrap();
        assert_eq!(
            format!("{prefix}iron_ingot"),
            "material_shortage:iron_ingot"
        );

        step!(FOLLOW, "read_factory", {"kind":"original","action":action});
        let power = step!(RESOURCES, "read_electricity", {"kind":"power","required":4});
        let low = step!(RESOURCES, "short_power", {
            "kind":"electricity","requested":power["requested"],"available":3
        });
        step!(FOLLOW, "classify", {
            "kind":"result","lane":lane,"original_id":9,"before":idle,"event":reject
        });
        let shortage = step!(FOLLOW, "block", {
            "kind":"classify","reason":{"kind":"insufficient_resource","resource":"electricity",
            "requested":low["requested"],"available":low["available"]}
        });
        assert_eq!(shortage["blocker_kind"], "power_shortage");
        assert_eq!(shortage["detail"]["text"], "power_shortage:electricity");

        // Retry after the last blocker and a top-up. Only the Paged path
        // requests a fresh history read using the original factory.
        step!(FOLLOW, "read_factory", {"kind":"original","action":action});
        let fresh = step!(RESOURCES, "read_electricity", {"kind":"power","required":4});
        step!(RESOURCES, "ready", {
            "kind":"electricity","requested":fresh["requested"],"available":4
        });
        let resumed = step!(FOLLOW, "resume", {
            "kind":"result","lane":lane,"original_id":10,
            "before":{"active_jobs":0,"status":"blocked"},
            "event":{"kind":"recipe_started","job_id":10}
        });
        assert_eq!(resumed["history"], history);
        assert_eq!(resumed["job_id"], 10);
    }
    assert_eq!(calls, 42);
}
