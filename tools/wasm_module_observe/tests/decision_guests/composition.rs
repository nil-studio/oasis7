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

const SUPPLY: &str = "gameplay.checkpoint_supply";
const WAR: &str = "gameplay.war_quote";

const CONTAINER: &str = "industrial.output_container";
const REVEAL: &str = "industrial.subsurface_reveal";
const DECLARE: &str = "gameplay.war_admission";

pub(super) const IDS: [&str; 14] = [
    QUOTE, TRANSFER, FUND, OPEN, CENSUS, CANDIDATE, CONFIRM, GRANT, ISSUE, SUPPLY, WAR, CONTAINER,
    REVEAL, DECLARE,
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
    checkpoint_quotes(&mut invoke);
    discovery_capacity(&mut invoke);
    mobilization(&mut invoke);
    assert_eq!(calls, 52);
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

fn checkpoint_quotes(call: &mut impl FnMut(&str, Value) -> Value) {
    for (attack, windows, wins) in [(64, 3, false), (68, 4, true)] {
        let terms = call(
            SUPPLY,
            json!({"kind":"quote","participants":4,"intensity":1}),
        );
        assert_eq!(terms["kind"], "scan_routes");
        let mut preview = call(
            SUPPLY,
            json!({
                "kind":"runway","attack":attack,"defense":45,
                "loss":terms["loss"],"upkeep":terms["upkeep"]
            }),
        );
        assert_eq!(preview["kind"], "preview");
        assert_eq!(preview["attacker_windows"], windows);
        assert_eq!(preview["defender_windows"], 3);
        assert_eq!(preview["attacker_wins"], wins);
        preview.as_object_mut().unwrap().remove("kind");
        let mut action = json!({
            "kind":"finish","intensity":1,"attackers":{"members":2,"reputation":0},
            "defenders":{"members":2,"reputation":0},"now":9,"latest":null,
            "pending":false,"affordable":true,"runway":preview
        });
        let result = call(WAR, action.clone());
        assert_eq!(result["kind"], "projection");
        assert_eq!(result["path"], "checkpoint_logistics_v1");
        assert_eq!(result["attacker_wins"], wins);
        let advice = if wins {
            "declare_war"
        } else {
            "stage_checkpoint_supply"
        };
        assert_eq!(result["recommended"], advice);
        action["runway"]["attacker_wins"] = json!(!wins);
        assert_eq!(call(WAR, action)["kind"], "inconsistent_runway");
    }
}

fn discovery_capacity(call: &mut impl FnMut(&str, Value) -> Value) {
    let stack = call(
        CONTAINER,
        json!({"kind":"stack","planned":false,"amount":1,"blank":false}),
    );
    assert_eq!(stack["kind"], "read_aggregate");
    let reserved = call(
        CONTAINER,
        json!({"kind":"add","prior":0,"units":stack["units"]}),
    );
    assert_eq!(reserved["kind"], "store");
    let settled = call(
        CONTAINER,
        json!({
            "kind":"settled","amount":2,"explicit":true,"input":1,
            "output":1,"material":"iron_ore"
        }),
    );
    assert_eq!(settled["kind"], "track");
    let blocked = call(
        REVEAL,
        json!({"kind":"room","occupied":false,"distinct":1,"slots":1}),
    );
    assert_eq!(blocked["kind"], "hold_all");
    let mut extra = json!(0);
    for (delivered, held) in [(2, 4), (0, 6)] {
        let occupied = settled["kind"] == "track";
        let room = call(
            REVEAL,
            json!({"kind":"room","occupied":occupied,"distinct":1,"slots":1}),
        );
        assert_eq!(room["kind"], "read_capacity");
        let split = call(
            REVEAL,
            json!({
                "kind":"split","amount":6,"balance":2,"reserved":reserved["total"],
                "extra":extra,"occupied":occupied,
                "distinct":1,"slots":1,"capacity":5
            }),
        );
        assert_eq!(split["kind"], "partition");
        assert_eq!(split["delivered"], delivered);
        assert_eq!(split["held"], held);
        assert_eq!(split["occupy"], false);
        extra = split["extra"].clone();
        assert_eq!(extra, 2);
    }
}

fn mobilization(call: &mut impl FnMut(&str, Value) -> Value) {
    for (i, electricity, data, ok) in [
        (1, 16, 11, true),
        (1, 15, 11, false),
        (10, 52, 38, true),
        (10, 52, 37, false),
    ] {
        let quote = call(
            WAR,
            json!({
                "kind":"resources","intensity":i,"electricity":electricity,"data":data
            }),
        );
        assert_eq!(quote["kind"], "scan_wars");
        assert_eq!(quote["affordable"], ok);
        // Admission uses independent balances. Never grant permission
        // based on a preview or read data after an electricity shortfall.
        let mut input = json!({
            "kind":"balance","intensity":i,"electricity":electricity,"data":null
        });
        let first = call(DECLARE, input.clone());
        let verdict = if first["kind"] == "read_data" {
            assert_eq!(first["required"], quote["data_required"]);
            input["data"] = json!(data);
            call(DECLARE, input)
        } else {
            assert_eq!(first["resource"], "electricity");
            first
        };
        if ok {
            assert_eq!(verdict["kind"], "declare");
            assert_eq!(verdict["electricity"], quote["electricity_required"]);
            assert_eq!(verdict["data"], quote["data_required"]);
        } else {
            assert_eq!(verdict["kind"], "insufficient");
            let resource = if i == 1 { "electricity" } else { "data" };
            assert_eq!(verdict["resource"], resource);
        }
    }
}
