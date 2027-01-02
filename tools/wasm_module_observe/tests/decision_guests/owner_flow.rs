//! Private, independent snapshots for auto-selection and explicit retry.
//! The host models successful authentication and grant checks. No policy
//! write or external command is authorized by these guest results.
use super::{CHOOSE, OWNER, POLICY};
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

    let policy = json!({
        "revision":7,"status":"active","grant":{"id":4,"revision":2},"source":6,
        "guardrails":{"electricity_floor":3,"max_batch_per_job":2,
                      "max_transit_loss_bps":50,"min_durability_ppm":100},
        "settled":5,"reserved":0,"cap":8,"last":"applied","created":1,"updated":3,"seq":4
    });
    let pause = json!({"kind":"pause","expected":7});
    let read = step!(OWNER, "read_grant", {
        "kind":"lookup","command":pause,"current_grant":policy["grant"]["id"]
    });
    assert_eq!(read["id"], 4);
    let change = step!(OWNER, "changed", {
        "kind":"apply","command":pause,"current":policy,"tick":8,"seq":9
    });
    assert_eq!(change["event"]["kind"], "paused");
    let paused = &change["policy"];
    assert_eq!(paused["revision"], 8);
    assert_eq!(paused["status"], "paused_by_owner");

    // Scope rows are supplied by the host in ledger order. Pausing a
    // matching policy does not make an automatic choice unambiguous.
    let auto = json!({"kind":"resolve","explicit":null,"override_present":false});
    step!(CHOOSE, "read_scope", auto);
    step!(CHOOSE, "read_candidates", {
        "kind":"scope","owner_present":true,"supported":true
    });
    let scope = json!({"object":7,"action":"WorldRule","recipe":null});
    let scan = |first: &Value, ambiguous: bool, row: Value| {
        json!({
            "kind":"row","scope":scope,"first":first,"ambiguous":ambiguous,"policy":row
        })
    };
    let candidate = |id: u64, status: &Value| {
        json!({
            "id":id,"status":status,"object":7,
            "allowed":["WorldRule","ScheduleRecipe"],"recipe":9
        })
    };
    let row = scan(&Value::Null, false, candidate(4, &json!("active")));
    let first = step!(CHOOSE, "next", row);
    assert_eq!(first, json!({"kind":"next","first":4,"ambiguous":false}));
    let row = scan(&first["first"], false, candidate(5, &paused["status"]));
    let both = step!(CHOOSE, "next", row);
    assert_eq!(both["ambiguous"], true);
    let row = scan(&both["first"], true, candidate(6, &json!("revoked")));
    let end = step!(CHOOSE, "next", row);
    let ambiguous = end["ambiguous"].as_bool().unwrap();
    let done = scan(&end["first"], ambiguous, Value::Null);
    step!(CHOOSE, "policy_selection_ambiguous", done);

    let resume = json!({
        "kind":"resume","expected":paused["revision"],"grant":null,"guardrails":null
    });
    let lookup = step!(OWNER, "read_grant", {
        "kind":"lookup","command":resume,"current_grant":paused["grant"]["id"]
    });
    let check = step!(OWNER, "validate_grant", {
        "kind":"apply","command":resume,"current":paused,"tick":9,"seq":10
    });
    assert_eq!(check["next"]["grant"]["id"], lookup["id"]);
    assert_eq!(check["next"]["grant"]["revision"], 2);
    let resumed = step!(OWNER, "changed", {
        "kind":"after_grant","next":check["next"],"source":6,"tick":9,"seq":10
    });
    let active = &resumed["policy"];
    assert_eq!(active["status"], "active");
    assert_eq!(active["revision"], 9);
    assert_eq!(resumed["event"]["kind"], "resumed");
    let guard = &active["guardrails"];
    assert_eq!(guard, &policy["guardrails"]);

    // Select the resumed policy explicitly. Model a paid, authenticated
    // request with its existing reservation, then retry at commit time.
    let explicit = step!(CHOOSE, "selected", {
        "kind":"resolve","explicit":5,"override_present":true
    });
    assert_eq!(explicit["id"], 5);
    let admit = |reserved: &Value| {
        json!({
            "settled":active["settled"],"reserved":reserved,"cap":active["cap"],
            "planned":3,"min_quantum":1,"input_sufficient":true,
            "limit":8,"spent":6,"quoted":2,"batches":2,"max_batches":guard["max_batch_per_job"],
            "electricity":9,"cost":2,"floor":guard["electricity_floor"],
            "loss_bps":0,"max_loss_bps":guard["max_transit_loss_bps"],
            "durability_ppm":100,"min_durability_ppm":guard["min_durability_ppm"]
        })
    };
    let fresh = admit(&active["reserved"]);
    let accepted = step!(POLICY, "admit", fresh);
    let pending = json!({"id":11,"planned":3,"disposition":"pending"});
    for (expected, satisfied) in [(2, false), (3, true)] {
        let probe = step!(CHOOSE, "checked", {
            "kind":"probe","selected":explicit["id"],"explicit":5,"request":11,
            "expected":expected,"record":{"status":active["status"],"last":pending}
        });
        assert_eq!(probe["satisfied"], satisfied);
    }
    let retry = step!(CHOOSE, "previewed", {
        "kind":"preview","allow_same_pending":true,"request":11,
        "reserved":accepted["next_reserved"],"last":pending
    });
    assert_eq!(retry["clear_last"], true);
    assert_eq!(retry["reserved"], active["reserved"]);
    let recheck = admit(&retry["reserved"]);
    assert_eq!(step!(POLICY, "admit", recheck), accepted);
    assert_eq!(calls, 17);
}
