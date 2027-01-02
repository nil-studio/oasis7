//! Wire-only fixture. The host supplies validated identities, authority,
//! full digest handles, ordered map and journal snapshots, and verified
//! receipts. Assume successful validation and atomic commit between requests.
//! Provisioning starts at sequence one. The separate economy journal starts
//! with the old generation's reserve. Retries append to neither journal.
use super::{LEASE, PROVISION, REFUND, RESERVE};
use serde_json::{Value, json};

pub(super) fn check(mut call: impl FnMut(&str, Value) -> Value) {
    let mut calls = 0;
    macro_rules! step {
        ($id:ident, $kind:literal, $action:tt) => {{
            let result = call($id, json!($action));
            assert_eq!(result["kind"], $kind, "{}: {}", $id, result);
            calls += 1;
            result
        }};
    }

    // Generation one still uses a legacy row and an unbound lease (61).
    let request = json!({
        "schema_version":1,"provision_id":2,"account_id":6,"owner_binding":6,
        "owner_generation":2,"world_id":3,"branch_id":4,"reorg_epoch":0,
        "resource":5,"resource_version":7,"policy_revision":8,"allowance":107,
        "authority_context":10,"authority_digest":11,"provisioning_digest":12
    });
    let scope = json!({"account":request["account_id"],"resource":request["resource"]});
    let pair = json!([scope["account"], scope["resource"]]);
    let old = 41;
    let new = 42;
    step!(PROVISION, "scan_bindings", {"kind":"lookup","request":request,"stored":null});
    step!(PROVISION, "scan_bindings", {"kind":"binding","binding":new,"existing":old});
    step!(PROVISION, "read_legacy_balance", {"kind":"binding","binding":new,"existing":null});
    step!(PROVISION, "scan_historical", {"kind":"legacy","present":true});
    step!(PROVISION, "derive_historical_then_remove", {
        "kind":"historical","scope":scope,"row":scope
    });
    let moved = step!(PROVISION, "move_legacy", {
        "kind":"move","historical":old,"removed":{"available":16,"reserved":99},"remaining":0
    });
    assert_eq!(moved["remove_account"].as_bool(), Some(true));
    assert_eq!(moved["binding"], old);
    assert_eq!(moved["balance"], json!({"available":16,"reserved":99}));
    let probe = step!(PROVISION, "read_lease_binding", {
        "kind":"lease","scope":scope,"row":{"id":61,"scope":scope}
    });
    let historical = step!(PROVISION, "bind_lease", {
        "kind":"lease_binding","id":probe["id"],"historical":moved["binding"],"existing":null
    });
    assert_eq!(historical["id"], 61);
    assert_eq!(historical["binding"], old);
    step!(PROVISION, "read_grant", {"kind":"lease","scope":scope,"row":null});
    let grant = step!(PROVISION, "stage_balance", {
        "kind":"grant","binding":new,"allowance":request["allowance"],"tick":9
    });
    let seq = step!(PROVISION, "read_parent", {"kind":"sequence","head":1});
    let event = step!(PROVISION, "stage_event", {
        "kind":"parent","journal_seq":seq["journal_seq"],"last":13
    });
    assert_eq!(
        event,
        json!({"kind":"stage_event","journal_seq":2,"parent":13,"event_kind":"provision"})
    );
    let binding = &grant["binding"];
    assert_eq!(grant["binding"], new);
    assert_eq!(grant["issued_at_tick"], 9);
    assert_eq!(grant["available"], 107);
    assert_eq!(grant["reserved"], 0);

    // The fixture resolves every provision and balance through binding 42.
    let mut reserve = |row: &Value, fingerprint: u64, amount: u64| {
        let bound = binding.is_u64();
        step!(RESERVE, "read_deadline", {
            "kind":"fingerprint","fingerprint":fingerprint,"saved":null,"bound":bound
        });
        step!(RESERVE, "read_migration_provision", {
            "kind":"deadline","tick":9,"valid_until":9,"bound":bound
        });
        let probe = step!(RESERVE, "read_migration_balance", {
            "kind":"migration_provision","pair":pair
        });
        assert_eq!(probe["pair"], pair);
        step!(RESERVE, "derive_lease_id", {"kind":"migration_balance","found":true});
        step!(RESERVE, "read_provision", {"kind":"derived","bound":bound});
        step!(RESERVE, "validate_balance", {"kind":"provision","expected":pair,"actual":pair});
        step!(RESERVE, "read_provisioned", {"kind":"validated","found":true});
        let debit = step!(RESERVE, "read_reserved", {
            "kind":"available","bound":bound,"available":row["available"],"amount":amount
        });
        step!(RESERVE, "reserved", {
            "kind":"reserve","available":debit["available"],"reserved":row["reserved"],
            "amount":amount
        })
    };
    let first = reserve(&grant, 21, 7);
    assert_eq!(first["available"], 100);
    assert_eq!(first["reserved"], 7);
    let second = reserve(&first, 22, 100);
    assert_eq!(second["available"], 0);
    assert_eq!(second["reserved"], 107);
    assert_eq!(second["reserved_amount"], 100);

    // Replay reads the stored receipt or lease, never a fresh credit or debit.
    let saved = step!(PROVISION, "read_receipt", {
        "kind":"lookup","request":request,"stored":{"request":request,"receipt_id":14}
    });
    assert_eq!(saved["receipt_id"], 14);
    step!(PROVISION, "replay", {"kind":"receipt","found":true});
    step!(RESERVE, "read_existing_binding", {
        "kind":"fingerprint","fingerprint":22,"saved":22,"bound":true
    });
    step!(RESERVE, "read_lease", {
        "kind":"existing_binding","requested":binding,"saved":binding
    });
    step!(RESERVE, "replay", {"kind":"lease","found":true});

    let start = step!(LEASE, "read_lease", {"kind":"start","op":"settle"});
    let op = &start["op"];
    let amount = &second["reserved_amount"];
    step!(LEASE, "read_usage", {"kind":"lease","op":op,"found":true});
    step!(LEASE, "read_operation", {
        "kind":"usage","reserved_amount":amount,"consumed_amount":65
    });
    step!(LEASE, "read_status", {"kind":"operation","op":op,"digest":23,"saved":null});
    step!(LEASE, "read_deadline", {"kind":"state","op":op,"status":second["status"]});
    step!(LEASE, "read_binding", {"kind":"deadline","op":op,"tick":9,"valid_until":9});
    let bound = binding.is_u64();
    step!(LEASE, "read_provision", {"kind":"binding","found":bound});
    step!(LEASE, "read_provisioned", {"kind":"provision","expected":pair,"actual":pair});
    let debit = step!(LEASE, "read_available", {
        "kind":"debit","op":op,"bound":bound,"reserved":second["reserved"],
        "reserved_amount":amount,"consumed_amount":65
    });
    let credit = step!(LEASE, "derive_receipt_id", {
        "kind":"credit","available":second["available"],"credit":debit["credit"]
    });
    let paid = step!(LEASE, "closed", {
        "kind":"close","op":op,"reserved_amount":amount,"consumed_amount":65,
        "prior_settled":second["settled_amount"],"available":credit["available"],
        "reserved":debit["reserved"]
    });
    assert_eq!(paid["available"], 35);
    assert_eq!(paid["reserved"], 7);
    assert_eq!(paid["net_amount"], 65);

    // Parent receipt 33, lease 63, settlement key 31 and idempotency key 32.
    step!(REFUND, "read_operation", {"kind":"lease","found":true});
    step!(REFUND, "validate_lease", {"kind":"operation","digest":24,"saved":null});
    let reason = "provider_error";
    step!(REFUND, "read_reason", {
        "kind":"terms","status":paid["status"],"settled":paid["settled_amount"],
        "amount":20,"bytes":reason.len()
    });
    step!(REFUND, "read_parent", {"kind":"reason","text":reason});
    step!(REFUND, "validate_parent", {"kind":"parent","found":true});
    let settlement = paid["operation"] == "settle";
    step!(REFUND, "read_origin", {
        "kind":"receipt","settlement":settlement,"status":paid["status"],
        "lease":63,"expected_lease":63,"consumed":paid["consumed_amount"],
        "settled":paid["settled_amount"],"receipt":33,"parent":33,"linked":33
    });
    step!(REFUND, "read_settlement_digest", {
        "kind":"origin","expected":[31,63,33],"actual":[31,63,33]
    });
    let mut scan = step!(REFUND, "scan", {"kind":"digest","expected":23,"actual":23});
    for (id, hit) in [(61, false), (62, false), (63, false), (63, settlement)] {
        scan = step!(REFUND, "scan", {
            "kind":"header","lease":63,"event_lease":id,"settlement":hit,
            "matches":scan["matches"]
        });
        assert_eq!(scan["capture"], hit);
    }
    step!(REFUND, "read_event", {"kind":"end","matches":scan["matches"]});
    let actual = json!({
        "key":31,"idempotency":32,"resource":scope["resource"],"reserved":paid["reserved_amount"],
        "consumed":paid["consumed_amount"],"released":paid["released_amount"],
        "refunded":paid["refunded_amount"],"net":paid["net_amount"],"has_parent":false,
        "has_reason":!paid["reason"].is_null(),"receipt":33,"status":paid["status"]
    });
    let expected = json!({
        "key":31,"idempotency":32,"resource":5,"reserved":100,"consumed":65,"released":0,
        "refunded":35,"net":65,"has_parent":false,"has_reason":false,"receipt":33,"status":"settled"
    });
    let mut sum = step!(REFUND, "next", {
        "kind":"evidence","expected":expected,"actual":actual
    });

    // The lease iterator visits 61, 62 and 63 in order. The same account
    // has 99 reserved on binding 41, seven on 42 and a closed lease on 42.
    let old_status = json!("reserved");
    let rows = [
        (
            &historical["binding"],
            &moved["balance"]["reserved"],
            &old_status,
            0,
        ),
        (binding, &first["reserved_amount"], &first["status"], 7),
    ];
    for (candidate, reserved, status, total) in rows {
        step!(REFUND, "read_bindings", {
            "kind":"filter","status":status,"account_resource":pair,
            "target":pair,"total":sum["total"]
        });
        sum = step!(REFUND, "next", {
            "kind":"binding","candidate":candidate,"target":binding,
            "total":sum["total"],"reserved":reserved
        });
        assert_eq!(sum["total"], total);
    }
    let end = step!(REFUND, "next", {
        "kind":"filter","status":paid["status"],"account_resource":pair,
        "target":pair,"total":sum["total"]
    });
    step!(REFUND, "bind_balance", {"kind":"lookup","found":true});
    let balance = step!(REFUND, "derive_receipt", {
        "kind":"balance","total":end["total"],"reserved":paid["reserved"],
        "available":paid["available"],"amount":20
    });
    let refund = step!(REFUND, "refunded", {
        "kind":"close","available":balance["available"],"settled":paid["settled_amount"],
        "prior_refund":paid["refunded_amount"],"amount":20
    });
    assert_eq!(
        refund,
        json!({
            "kind":"refunded","available":55,"consumed_amount":65,"released_amount":0,
            "refunded_amount":20,"lease_refunded":55,"net_amount":45
        })
    );
    assert_eq!(calls, 68);
}
