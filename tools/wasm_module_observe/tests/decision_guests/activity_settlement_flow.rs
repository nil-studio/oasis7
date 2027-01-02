//! Private, successful atomic settlement followed by a one-source close.
//! The host fixture supplies the authorized row, verified bindings, owner
//! probes and a validated close cursor. No registration stages are pending.
use super::{ACTIVITY, CLOSE, CONTRACT, REGISTRATION};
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

    let transfer = 10;
    let settled = step!(CONTRACT, "settle", {
        "now":30,"success":true,"transfer":transfer,"tax":2,
        "reward_creator":0,"reward_counterparty":0,
        "reads":[
            {"kind":"contract","found":true,"accepted":true,"service":false},
            {"kind":"operator","exists":true},
            {"kind":"balance","party":"creator","value":17},
            {"kind":"compared","equal":false},
            {"kind":"balance","party":"counterparty","value":0},
            {"kind":"treasury","value":0},
            {"kind":"final_work"}
        ]
    });
    assert_eq!(settled["creator"]["balance"], 5);
    assert_eq!(settled["counterparty"]["balance"], transfer);
    assert_eq!(settled["treasury"], 2);
    let now = &settled["pair_settled_at"];
    assert_eq!(now, &json!(30));

    step!(ACTIVITY, "scan_registrations", {
        "kind":"start","world":1,"atomic_exchange":true,"settled":true,
        "success":true,"transfer":transfer
    });
    let id = "contract-a";
    let ready = step!(ACTIVITY, "prepared", {
        "kind":"receipt_key","now":now,"contract_bytes":id.len()
    });
    let raw = format!("{}{id}", ready["prefix"].as_str().unwrap());
    assert_eq!(raw, "economic-contract-settlement:contract-a");
    let key = 8; // Exact handle of raw in this fixture.
    let outer = step!(ACTIVITY, "lookup_source", {
        "kind":"row","outer":5,"world":1,"registered":1
    });
    assert_eq!(outer["key"], 5);
    let candidate = step!(ACTIVITY, "lookup_effect", {
        "kind":"outer_source","organization":5,"present":true
    });
    let prior = step!(ACTIVITY, "read_registration", {
        "kind":"prior","organization":candidate["organization"],"present":false
    });
    let source = step!(ACTIVITY, "lookup_source", {
        "kind":"registration","organization":prior["organization"],"present":true
    });
    let org = &source["key"];
    assert_eq!(org, &outer["key"]);
    step!(ACTIVITY, "hash_terms", {
        "kind":"source","row":{"binding":1,"registered_at":20},"registered":1,
        "now":now,"expires":30,"creator":2,"counterparty":3,
        "transfer":transfer,"settlement":10
    });
    step!(ACTIVITY, "check_creator", {"kind":"terms","calculated":6,"stored":6});
    step!(ACTIVITY, "check_counterparty", {"kind":"creator","matches":true});
    step!(ACTIVITY, "resolve_owner", {"kind":"counterparty","matches":true});
    step!(ACTIVITY, "read_alliance", {"kind":"owner","resolved":true});
    let roster = step!(REGISTRATION, "scan_members", {"kind":"alliance","present":true});
    step!(ACTIVITY, "next_member", {"kind":"membership","result":roster});
    let member = step!(REGISTRATION, "next_member", {
        "kind":"member","counterparty":{"player":11,"root":12},"owner":{"player":13,"root":14}
    });
    step!(ACTIVITY, "next_member", {"kind":"membership","result":member});
    let sized = step!(ACTIVITY, "size_effect", {"kind":"end_members"});
    let read = step!(ACTIVITY, "lookup_receipt", {
        "kind":"effect","organization":org,"lane":"paged","integrity":sized["integrity"],"key":key
    });
    let receipt = step!(ACTIVITY, "record", {
        "kind":"receipt","organization":read["organization"],"key":read["key"],
        "now":now,"present":false
    });
    assert_eq!(receipt["organization"], 5);
    assert_eq!(receipt["key"], key);
    assert_eq!(receipt["world_tick"], 30);
    assert_eq!(receipt["external_atomic_exchange_settlement"], true);

    step!(CLOSE, "hash_terms", {"kind":"source","present":true});
    step!(CLOSE, "check_settlement", {
        "kind":"terms","calculated":6,"stored":6,"binding":1,"registered":1,"status":"settled"
    });
    let probe = step!(CLOSE, "read_receipt", {
        "kind":"settlement","success":true,"transfer":transfer,"settlement":10,"settled_at":now
    });
    let verify = |tick: &Value| {
        json!({
            "kind":"receipt","settled_at":probe["tick"],"receipt_tick":tick,
            "external_atomic_exchange_settlement":receipt["external_atomic_exchange_settlement"]
        })
    };
    let exact = verify(&receipt["world_tick"]);
    let matched = step!(CLOSE, "next_source", exact);
    let closed = step!(CLOSE, "complete", {
        "kind":"end_scan","integrity":matched["kind"] == "next_source","now":now,
        "close_cursor":29,"started_at":20,"pause":"running"
    });
    assert_eq!(closed["through"], receipt["world_tick"]);

    // Same terminal row with a stale preexisting receipt. Observation must
    // not overwrite it. Closing the catalogue catches the stale tick.
    step!(ACTIVITY, "next", {
        "kind":"receipt","organization":read["organization"],"key":read["key"],
        "now":now,"present":true
    });
    let stale = verify(&json!(29));
    let failed = step!(CLOSE, "integrity_failed", stale);
    let paused = step!(CLOSE, "pause_and_cancel", {
        "kind":"end_scan","integrity":failed["kind"] == "next_source","now":now,
        "close_cursor":29,"started_at":20,"pause":"running"
    });
    assert_eq!(paused["reason"], "activity_source_integrity_failed");
    assert_eq!(calls, 27);
}
