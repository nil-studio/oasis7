//! Feed actual private outputs into the next locked Wasmtime guest.
//! These are isolated wire checks, without production selection or writes.
use super::*;

const QUOTE: &str = "currency.tx_fee";
const TRANSFER: &str = "currency.transfer";
const FUND: &str = "currency.treasury_funding";
const OPEN: &str = "organization.case_open";
const CENSUS: &str = "organization.continuity";
const CANDIDATE: &str = "industrial.substitution_candidate";
const CONFIRM: &str = "industrial.substitution_confirmation";
const GRANT: &str = "starter.grant_policy";
const ISSUE: &str = "starter.grant_admission";

pub(super) const IDS: [&str; 9] = [
    QUOTE, TRANSFER, FUND, OPEN, CENSUS, CANDIDATE, CONFIRM, GRANT, ISSUE,
];

pub(super) fn check(mut requests: BTreeMap<String, ModuleCallRequest>) {
    assert_eq!(requests.len(), IDS.len());
    let mut executor =
        WasmExecutor::new_for_deterministic_replay(WasmExecutorConfig::default()).unwrap();
    let mut calls = 0;
    let mut invoke = |id: &str, action: Value| {
        let req = requests.get_mut(id).unwrap();
        assert_eq!(req.module_id, id);
        let envelope = json!({
            "ctx": {
                "time": 9, "module_id": id, "module_version": "0.1.0",
                "module_kind": "pure", "module_role": "domain", "stage": "decision_v1"
            },
            "action": encode_canonical_cbor(&action).unwrap()
        });
        req.input = encode_canonical_cbor(&envelope).unwrap();
        let mut out = executor.call(req).unwrap();
        assert!(out.new_state.is_none() && out.tick_lifecycle.is_none());
        assert!(out.effects.is_empty());
        assert_eq!(out.emits.len(), 1);
        let emit = out.emits.pop().unwrap();
        assert_eq!(emit.kind, format!("{id}.decision.v1"));
        calls += 1;
        emit.payload
    };
    fees(&mut invoke);
    dormancy(&mut invoke);
    risk(&mut invoke);
    grants(&mut invoke);
    assert_eq!(calls, 25);
    println!("private composition: {} guests, {calls} calls", IDS.len());
}

fn fees(call: &mut impl FnMut(&str, Value) -> Value) {
    let quote = call(
        QUOTE,
        json!({
            "base_fee":"2", "priority_tip":"1", "max_fee":"3", "gas_base_fee_burn_bps":5000
        }),
    );
    assert_eq!(quote["kind"], "quoted");
    let transfer = call(
        TRANSFER,
        json!({
            "kind":"resolve", "fee_paid":quote["required_fee"],
            "fee_burned":quote["burn_amount"], "fee_treasury":quote["treasury_amount"]
        }),
    );
    assert_eq!(transfer["kind"], "check_endpoints");
    // Both consumers must agree on the same fee split. They do not
    // share a transaction or each other's post-debit account state.
    let mut funding = json!({
        "kind":"settle",
        "request":{
            "funder":7, "bucket":"ecosystem_pool", "amount":"10", "fees":transfer["fees"],
            "account":{"account_id":7,"liquid":"30"},
            "supply":{"circulating":"100","total":"120","burned":"8"},
            "target":{"kind":"read","prior":"20"}, "gas":{"kind":"read","prior":"5"}
        }
    });
    assert_eq!(
        call(FUND, funding.clone()),
        json!({
            "kind":"preview","liquid":"17","circulating":"87",
            "total":"119","burned":"9","target":"30","gas":"7"
        })
    );
    funding["request"]["fees"]["fee_burned"] = json!("2");
    assert_eq!(call(FUND, funding), json!({"kind":"fee_mismatch"}));
}

fn dormancy(call: &mut impl FnMut(&str, Value) -> Value) {
    for (covered, expected) in [(true, "denied"), (false, "read_holder_registration")] {
        let mut input = call(
            OPEN,
            json!({
                "kind":"activity_clock","clock":43201,"baseline":1,"latest":2,"covered":covered
            }),
        );
        assert_eq!(input["kind"], "check_dormancy");
        input["kind"] = json!("dormancy");
        let result = call(CENSUS, input);
        let answer = call(OPEN, json!({"kind":"window","result":result}));
        assert_eq!(answer["kind"], expected);
        if covered {
            assert_eq!(answer["reason"], "organization_inactivity_window_pending");
        }
    }
}

fn risk(call: &mut impl FnMut(&str, Value) -> Value) {
    for recheck in [8, 9] {
        let header = json!({"kind":"risk_header","unit":"kg","consumed":0,"count":1});
        assert_eq!(call(CANDIDATE, header)["kind"], "next_risk");
        let row = json!({"kind":"risk","text":"shipment"});
        assert_eq!(call(CANDIDATE, row)["kind"], "next_risk");
        let end = json!({"kind":"risk_end","now":9,"next_recheck":recheck,"valid_until":9});
        let result = call(CANDIDATE, end);
        match result["kind"].as_str().unwrap() {
            "denied" => {
                assert_eq!(recheck, 8);
                assert_eq!(result["reason"], "substitution_risk_evidence_invalid");
            }
            "risk_valid" => {
                assert_eq!(recheck, 9);
                let publish = json!({
                    "kind":"publish","owner":7,"actor":7,"until":9,"now":9,"cost_count":32
                });
                assert_eq!(call(CONFIRM, publish)["kind"], "read_authority");
            }
            _ => panic!("unexpected risk verdict {result}"),
        }
    }
}

fn grants(call: &mut impl FnMut(&str, Value) -> Value) {
    for status in [json!("issued"), Value::Null] {
        let policy = call(GRANT, json!({"kind":"reissue","status":status}));
        let step = call(ISSUE, json!({"kind":"slot","policy":policy}));
        if status.is_null() {
            assert_eq!(step["kind"], "read_issue_balance");
        } else {
            assert_eq!(step["kind"], "active_or_pending_settlement");
            continue;
        }
        let balances = [
            ("0", "validate_issue"),
            ("1", "seeded_without_reusable_slot"),
        ];
        for (amount, expected) in balances {
            let policy = call(GRANT, json!({"kind":"issue_balance","restricted":amount}));
            let issue = json!({
                "kind":"issue_balance","policy":policy,
                "terms":{
                    "issuer_id":1,"beneficiary_account_id":2,"amount":"25",
                    "issuance_reason":3,"current_epoch":10,"expires_at_epoch":11
                }
            });
            assert_eq!(call(ISSUE, issue)["kind"], expected);
        }
    }
}
