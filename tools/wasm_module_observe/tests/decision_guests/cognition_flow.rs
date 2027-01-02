//! Private wire checks. IDs and digests stand for exact host values.
use super::{CHAT, LEASE, REFUND};
use serde_json::{Value, json};

pub(super) fn check(mut call: impl FnMut(&str, Value) -> Value) {
    let mut step = |id: &str, action: Value, expected: &str| {
        let result = call(id, action);
        assert_eq!(result["kind"], expected, "{id}: {result}");
        result
    };

    // The same legacy balance holds a second reservation of seven.
    let start = step(LEASE, json!({"kind":"start","op":"settle"}), "read_lease");
    let op = &start["op"];
    assert_eq!(start["op"], "settle");
    let found = json!({"kind":"lease","op":op,"found":true});
    step(LEASE, found, "read_usage");
    step(
        LEASE,
        json!({"kind":"usage","reserved_amount":100,"consumed_amount":65}),
        "read_operation",
    );
    step(
        LEASE,
        json!({"kind":"operation","op":op,"digest":4,"saved":null}),
        "read_status",
    );
    step(
        LEASE,
        json!({"kind":"state","op":op,"status":"reserved"}),
        "read_deadline",
    );
    step(
        LEASE,
        json!({"kind":"deadline","op":op,"tick":9,"valid_until":9}),
        "read_binding",
    );
    let binding = json!({"kind":"binding","found":false});
    step(LEASE, binding, "read_legacy");
    let debit = step(
        LEASE,
        json!({
            "kind":"debit","op":op,"bound":false,"reserved":107,
            "reserved_amount":100,"consumed_amount":65
        }),
        "read_available",
    );
    assert_eq!(debit["reserved"], 7);
    assert_eq!(debit["credit"], 35);
    let credit = step(
        LEASE,
        json!({"kind":"credit","available":0,"credit":debit["credit"]}),
        "derive_receipt_id",
    );
    let paid = step(
        LEASE,
        json!({
            "kind":"close","op":op,"reserved_amount":100,"consumed_amount":65,
            "prior_settled":0,"available":credit["available"],"reserved":debit["reserved"]
        }),
        "closed",
    );
    assert_eq!(
        paid,
        json!({
            "kind":"closed","operation":"settle","status":"settled","reserved_amount":100,
            "consumed_amount":65,"settled_amount":65,"released_amount":0,"refunded_amount":35,
            "compensated_amount":0,"net_amount":65,"reason":null,"available":35,"reserved":7
        })
    );

    // Explicit compensation follows validation of the lease and parent.
    let lease = json!({"kind":"lease","found":true});
    step(REFUND, lease, "read_operation");
    step(
        REFUND,
        json!({"kind":"operation","digest":8,"saved":null}),
        "validate_lease",
    );
    let reason = "provider_error";
    step(
        REFUND,
        json!({
            "kind":"terms","status":paid["status"],"settled":paid["settled_amount"],
            "amount":20,"bytes":reason.len()
        }),
        "read_reason",
    );
    let reason = json!({"kind":"reason","text":reason});
    step(REFUND, reason, "read_parent");
    let parent = json!({"kind":"parent","found":true});
    step(REFUND, parent, "validate_parent");
    let settlement = paid["operation"] == "settle";
    step(
        REFUND,
        json!({
            "kind":"receipt","settlement":settlement,"status":paid["status"],
            "lease":3,"expected_lease":3,"consumed":paid["consumed_amount"],
            "settled":paid["settled_amount"],"receipt":7,"parent":7,"linked":7
        }),
        "read_origin",
    );
    // Compare key, lease and receipt before recomputing the usage digest.
    step(
        REFUND,
        json!({"kind":"origin","expected":[1,3,7],"actual":[1,3,7]}),
        "read_settlement_digest",
    );
    let digest = json!({"kind":"digest","expected":4,"actual":4});
    let scan = step(REFUND, digest, "scan");
    assert_eq!(scan, json!({"kind":"scan","matches":0,"capture":false}));
    let hit = step(
        REFUND,
        json!({
            "kind":"header","lease":3,"event_lease":3,"settlement":settlement,
            "matches":scan["matches"]
        }),
        "scan",
    );
    assert_eq!(hit, json!({"kind":"scan","matches":1,"capture":true}));
    step(
        REFUND,
        json!({"kind":"end","matches":hit["matches"]}),
        "read_event",
    );
    let event = json!({
        "key":1,"idempotency":2,"resource":5,"reserved":paid["reserved_amount"],
        "consumed":paid["consumed_amount"],"released":paid["released_amount"],
        "refunded":paid["refunded_amount"],"net":paid["net_amount"],
        "has_parent":false,"has_reason":!paid["reason"].is_null(),
        "receipt":7,"status":paid["status"]
    });
    let expected = json!({
        "key":1,"idempotency":2,"resource":5,"reserved":100,"consumed":65,
        "released":0,"refunded":35,"net":65,"has_parent":false,"has_reason":false,
        "receipt":7,"status":"settled"
    });
    let first = step(
        REFUND,
        json!({"kind":"evidence","expected":expected,"actual":event}),
        "next",
    );
    assert_eq!(first["total"], 0);
    let filter = |account, total: &Value| {
        json!({
            "kind":"filter","status":"reserved","account_resource":[account,5],
            "target":[6,5],"total":total
        })
    };
    let other = step(REFUND, filter(9, &first["total"]), "next");
    assert_eq!(other["total"], 0);
    // Some(0) is a real binding. Only None belongs to this legacy row.
    step(REFUND, filter(6, &other["total"]), "read_bindings");
    let bound = step(
        REFUND,
        json!({
            "kind":"binding","candidate":0,"target":null,
            "total":other["total"],"reserved":99
        }),
        "next",
    );
    assert_eq!(bound["total"], 0);
    step(REFUND, filter(6, &bound["total"]), "read_bindings");
    let legacy = step(
        REFUND,
        json!({
            "kind":"binding","candidate":null,"target":null,
            "total":bound["total"],"reserved":7
        }),
        "next",
    );
    assert_eq!(legacy["total"], 7);
    let lookup = json!({"kind":"lookup","found":true});
    step(REFUND, lookup, "bind_balance");
    let balance = step(
        REFUND,
        json!({
            "kind":"balance","total":legacy["total"],"reserved":paid["reserved"],
            "available":paid["available"],"amount":20
        }),
        "derive_receipt",
    );
    let refund = step(
        REFUND,
        json!({
            "kind":"close","available":balance["available"],"settled":paid["settled_amount"],
            "prior_refund":paid["refunded_amount"],"amount":20
        }),
        "refunded",
    );
    assert_eq!(
        refund,
        json!({
            "kind":"refunded","available":55,"consumed_amount":65,"released_amount":0,
            "refunded_amount":20,"lease_refunded":55,"net_amount":45
        })
    );
    step(
        REFUND,
        json!({"kind":"operation","digest":8,"saved":8}),
        "read_receipt",
    );
    let replay = json!({"kind":"replay","found":true});
    step(REFUND, replay, "return_saved");
    step(
        REFUND,
        json!({"kind":"operation","digest":9,"saved":8}),
        "refund_idempotency_conflict",
    );

    // An accepted intent becomes blocked. It still needs explicit replacement.
    step(
        CHAT,
        json!({
            "kind":"failure_ledger","agent":1,"digest":2,"failure":"blocked",
            "recorded":{"agent":1,"digest":2,"status":"accepted"}
        }),
        "read_failure_current",
    );
    let transition = step(
        CHAT,
        json!({"kind":"failure_current","intent":9,"failure":"blocked","current":9}),
        "transition",
    );
    assert_eq!(transition["status"], "blocked");
    assert_eq!(transition["reason_code"], "provider_unavailable");
    let head = json!({"id":9,"status":transition["status"]});
    step(
        CHAT,
        json!({"kind":"replace","current":head,"replaces":null}),
        "explicit_replacement_required",
    );
    let replacement = step(
        CHAT,
        json!({"kind":"replace","current":head,"replaces":9}),
        "append",
    );
    assert_eq!(
        replacement,
        json!({"kind":"append","supersede":9,"stages":["proposed","submitted","accepted"]})
    );
}
