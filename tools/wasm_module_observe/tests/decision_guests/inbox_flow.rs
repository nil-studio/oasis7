//! Private snapshot probes. Host fixtures supply verified identities,
//! original committed rows and scoped progress. No grants, repairs, policy
//! writes or card actions are executed. The fleet pass is separate.
use super::{DECAY, INBOX, SERVICE, SETTLE};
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

    let wear = step!(DECAY, "change", {
        "kind":"finish","current_ppm":200001,"decay_ppm":1
    });
    let policy = step!(SETTLE, "settled_policy", {
        "kind":"settle","last":{"request":9,"disposition":"pending","planned":7},
        "request":9,"active":true,"revision":2,"reserved":7,"settled":5,
        "cap":20,"tick":9,"seq":14,"outcome":{"kind":"mark_outcome_unknown"}
    });
    assert_eq!(policy["reserved"], 7);
    step!(INBOX, "empty", {"kind":"audience","caller":2,"agent":1,"live_owner":3});
    step!(INBOX, "read_window", {"kind":"audience","caller":3,"agent":1,"live_owner":3});
    let event = &policy["event"];
    let unknown = step!(INBOX, "reconcile", {
        "kind":"policy","seq":policy["seq"],
        "policy":{"status":policy["status"],"trigger":event["trigger"],
            "cut":event["blocking_cut_seq"],"request":event["blocking_request_id"]},
        "last":{"request":policy["request"],"disposition":policy["disposition"]}
    });
    assert_eq!(unknown["request"], policy["request"]);
    let sole = &unknown["options"][0];
    assert_eq!(sole["kind"], "reconcile_original_request");
    assert_eq!(sole["creates_new_request_identity"], false);
    // Key 40 identifies the exact prior_outcome_unknown trigger.
    let valid = json!({
        "kind":"contract","card":{"target":7,"priority":unknown["priority"],"cut":unknown["cut"]},
        "trigger":40,"unknown_trigger":40,"count":unknown["options"].as_array().unwrap().len(),
        "first":sole,"gap":false,"has_outputs":false
    });
    let mut injected = valid.clone();
    injected["first"]["creates_new_request_identity"] = json!(true);
    step!(INBOX, "skip", injected);
    let prior = step!(INBOX, "admit", valid);
    step!(INBOX, "skip", {
        "kind":"grant_risk","revoked":false,"now":9,"until":9,"remaining":1
    });

    // Same observed wear on two factories, visited in map order f then f-1.
    let mut cards = Vec::new();
    for (key, name) in [(7, "f"), (8, "f-1")] {
        let cause = step!(INBOX, "read_factory_progress", {
            "kind":"factory","agent":1,"builder":1,"status":"idle",
            "durability":wear["durability_ppm"],"blocker":null
        });
        assert_eq!(cause["observed"], cause["threshold"]);
        let trigger = cause["trigger"]["kind"].as_str().unwrap();
        assert_eq!(trigger, "durability_exhausted");
        let options = step!(INBOX, "options", {"kind":"factory_options","agent_present":true});
        let choices = options["options"].as_array().unwrap();
        assert_eq!(choices[0]["kind"], "clear_output_or_repair_factory");
        let accepted = step!(INBOX, "admit", {
            "kind":"contract","card":{"target":key,"priority":cause["priority"],"cut":null},
            "trigger":41,"unknown_trigger":40,"count":choices.len(),"first":choices[0],
            "gap":false,"has_outputs":false
        });
        cards.push((accepted, format!("dilemma:factory:{name}:{trigger}")));
    }

    let start = step!(INBOX, "selected", {"kind":"start"});
    let first = step!(INBOX, "selected", {
        "kind":"offer","state":start["state"],"incoming":prior["card"]
    });
    let both = step!(INBOX, "selected", {
        "kind":"offer","state":first["state"],"incoming":cards[0].0["card"]
    });
    let compare = step!(INBOX, "compare_id", {
        "kind":"offer","state":both["state"],"incoming":cards[1].0["card"]
    });
    assert_eq!(compare["incumbent"], 1);
    // '-' precedes ':' even though the bare factory ID f sorts first.
    let top = step!(INBOX, "selected", {
        "kind":"id","cursor":compare["cursor"],
        "incoming":{"bytes":cards[1].1.as_bytes(),"last":true},
        "incumbent":{"bytes":cards[0].1.as_bytes(),"last":true}
    });
    assert_eq!(top["state"]["total"], 3);
    assert_eq!(top["state"]["first"]["card"], prior["card"]);
    assert_eq!(top["state"]["second"]["ordinal"], 2);

    // A maintenance quote alone never dismisses a card. Supply its result
    // as a separate post-repair snapshot and vary only the production state.
    step!(SERVICE, "proceed", {"kind":"request","parts":1});
    step!(SERVICE, "proceed", {"kind":"reservation","reserved":false});
    step!(SERVICE, "proceed", {"kind":"jobs","active":0});
    step!(SERVICE, "read_preferred", {
        "kind":"maintain","durability":wear["durability_ppm"],"requested":1,"balances":[]
    });
    let repair = step!(SERVICE, "repair", {
        "kind":"maintain","durability":wear["durability_ppm"],"requested":1,"balances":[1]
    });
    assert_eq!(repair["durability"], 225000);
    step!(INBOX, "skip", {
        "kind":"factory","agent":1,"builder":1,"status":"idle",
        "durability":repair["durability"],"blocker":null
    });
    let blocked = step!(INBOX, "read_factory_progress", {
        "kind":"factory","agent":1,"builder":1,"status":"blocked",
        "durability":repair["durability"],"blocker":42
    });
    assert_eq!(blocked["trigger"]["key"], 42);
    // Independent snapshot with two exhausted intent grants on target 7.
    // The unknown outcome above does not cover a grant or control risk.
    let risk = step!(INBOX, "check_coverage", {
        "kind":"grant_risk","revoked":false,"now":9,"until":9,"remaining":0
    });
    assert_eq!(risk["trigger"], "delegation_grant_budget_exhausted");
    step!(INBOX, "next_card", {"kind":"coverage","target":7,"row":prior["card"]});
    let uncovered = step!(INBOX, "read_grant_progress", {"kind":"coverage","target":7,"row":null});
    let grant = step!(INBOX, "admit", {
        "kind":"contract","card":{"target":7,"priority":risk["priority"],"cut":1},
        "trigger":43,"unknown_trigger":40,"count":uncovered["options"].as_array().unwrap().len(),
        "first":uncovered["options"][0],"gap":false,"has_outputs":false
    });
    step!(INBOX, "check_coverage", {
        "kind":"grant_risk","revoked":false,"now":9,"until":9,"remaining":0
    });
    step!(INBOX, "next_card", {"kind":"coverage","target":7,"row":prior["card"]});
    step!(INBOX, "skip", {"kind":"coverage","target":7,"row":grant["card"]});
    assert_eq!(calls, 33);
}
