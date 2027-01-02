//! Feed actual private outputs into the next locked Wasmtime guest.
//! These are isolated wire checks, without production selection or writes.
use super::*;

// Keep the invocation constants and the linked request set in lockstep.
macro_rules! guests {
    ($($name:ident => $id:literal),+ $(,)?) => {
        $(const $name: &str = $id;)+
        pub(super) const IDS: &[&str] = &[$($name),+];
    };
}

guests! {
    QUOTE => "currency.tx_fee",
    TRANSFER => "currency.transfer",
    FUND => "currency.treasury_funding",
    OPEN => "organization.case_open",
    CENSUS => "organization.continuity",
    CANDIDATE => "industrial.substitution_candidate",
    CONFIRM => "industrial.substitution_confirmation",
    GRANT => "starter.grant_policy",
    ISSUE => "starter.grant_admission",
    SUPPLY => "gameplay.checkpoint_supply",
    WAR => "gameplay.war_quote",
    CONTAINER => "industrial.output_container",
    REVEAL => "industrial.subsurface_reveal",
    DECLARE => "gameplay.war_admission",
    CONDITIONS => "agent.wake_conditions",
    SELECT => "agent.wake_selection",
    CHARTER => "industrial.regional_charter",
    RECOGNITION => "supply.regional_recognition",
    FRONTIER => "gameplay.frontier_window",
    CARDS => "agent.veteran_doctrine",
    CORRIDOR => "logistics.corridor_settlement",
    ACTIVATE => "logistics.corridor_activation",
    RESEARCH => "industrial.duo_research",
    STORM => "gameplay.storm_mutual_aid",
    CLOSURE => "industrial.research_closure",
    RIGHTS => "industrial.blueprint_rights",
    BOUNTY => "gameplay.outcome_bounty",
    DELIVERY => "logistics.corridor_delivery",
    COLLAB => "organization.collaborative_recognition",
    CHAPTER => "gameplay.peacetime_chapter",
    LEASE => "agent.cognition_lease_close",
    REFUND => "agent.cognition_refund",
    CHAT => "agent.chat_intent_transition",
    PROVISION => "agent.cognition_provision",
    RESERVE => "agent.cognition_reserve",
    REVALIDATE => "agent.wake_revalidation",
    BUDGET => "agent.continuation_budget",
    DISPATCH => "agent.provider_dispatch",
    ADMISSION => "agent.continuation_admission",
    RESUME => "agent.wake_resume",
    BACKFILL => "industrial.slag_backfill",
    CLEAR => "industrial.byproduct_clearance",
    HANDOFF => "logistics.material_handoff",
    RECONCILE => "agent.policy_reconciliation",
    SETTLE => "agent.policy_settlement",
    BUFFER => "industrial.output_buffer",
    OCCUPANCY => "industrial.output_occupancy",
    ORDER => "industrial.order_confirmation",
    SENSOR => "agent.sensor_freshness",
    SERVICE => "industrial.factory_service",
    SLOTS => "industrial.recipe_slots",
    INPUTS => "industrial.recipe_inputs",
    PATHS => "industrial.recipe_path_allocation",
    RESOURCES => "industrial.recipe_resources",
    PLAN => "industrial.recipe_plan_admission",
    YIELD => "industrial.mining_yield",
    OWNER => "agent.policy_owner_lifecycle",
    CHOOSE => "agent.policy_selection",
    POLICY => "agent.standing_policy",
    WEAR => "agent.sensor_survey_wear",
    ACTIVITY => "organization.activity_settlement",
    CLOSE => "organization.activity_close",
    CONTRACT => "economic.contract_settlement",
    REGISTRATION => "organization.activity_registration",
    PICK => "organization.census_selection",
    SUPPLY_DELIVERY => "emergency.supply_delivery",
    ESSENTIAL => "emergency.essential_consumption",
    POWER => "power.generation_settlement",
    ATTENUATE => "power.site_attenuation",
    ENERGY => "power.owner_energy_loop",
}

#[path = "activity_settlement_flow.rs"]
mod activity_settlement_flow;
#[path = "admission_flow.rs"]
mod admission_flow;
#[path = "bound_lease_flow.rs"]
mod bound_lease_flow;
#[path = "buffer_flow.rs"]
mod buffer_flow;
#[path = "census_selection_flow.rs"]
mod census_selection_flow;
#[path = "cognition_flow.rs"]
mod cognition_flow;
#[path = "essential_flow.rs"]
mod essential_flow;
#[path = "industrial_flow.rs"]
mod industrial_flow;
#[path = "mining_flow.rs"]
mod mining_flow;
#[path = "occupancy_flow.rs"]
mod occupancy_flow;
#[path = "owner_energy_flow.rs"]
mod owner_energy_flow;
#[path = "owner_flow.rs"]
mod owner_flow;
#[path = "paged_slots_flow.rs"]
mod paged_slots_flow;
#[path = "policy_flow.rs"]
mod policy_flow;
#[path = "recipe_path_flow.rs"]
mod recipe_path_flow;
#[path = "resource_flow.rs"]
mod resource_flow;
#[path = "resume_flow.rs"]
mod resume_flow;
#[path = "slots_sensor_flow.rs"]
mod slots_sensor_flow;
#[path = "survey_wear_flow.rs"]
mod survey_wear_flow;
#[path = "wake_flow.rs"]
mod wake_flow;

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
    eligible_wakes(&mut invoke);
    regional_limits(&mut invoke);
    frontier_expiry(&mut invoke);
    card_limits(&mut invoke);
    corridor_holds(&mut invoke);
    research_budget(&mut invoke);
    storm_rounding(&mut invoke);
    bounty_funding(&mut invoke);
    delivery_and_recognition(&mut invoke);
    cognition_flow::check(&mut invoke);
    bound_lease_flow::check(&mut invoke);
    wake_flow::check(&mut invoke);
    admission_flow::check(&mut invoke);
    resume_flow::check(&mut invoke);
    industrial_flow::check(&mut invoke);
    policy_flow::check(&mut invoke);
    buffer_flow::check(&mut invoke);
    occupancy_flow::check(&mut invoke);
    paged_slots_flow::check(&mut invoke);
    slots_sensor_flow::check(&mut invoke);
    owner_flow::check(&mut invoke);
    survey_wear_flow::check(&mut invoke);
    mining_flow::check(&mut invoke);
    recipe_path_flow::check(&mut invoke);
    resource_flow::check(&mut invoke);
    activity_settlement_flow::check(&mut invoke);
    census_selection_flow::check(&mut invoke);
    essential_flow::check(&mut invoke);
    owner_energy_flow::check(&mut invoke);
    assert_eq!(calls, 969);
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

fn eligible_wakes(call: &mut impl FnMut(&str, Value) -> Value) {
    let schedule = call(
        CONDITIONS,
        json!({
            "kind":"schedule","row":{"index":0,"total":1},"now":8,
            "derived":null,"at":6
        }),
    );
    assert_eq!(schedule["kind"], "scheduled");
    assert_eq!(schedule["next_wake_tick"], 8);
    let mut wakes = Vec::new();
    for (agent, total, at) in [(0, 2, 12), (1, 1, 6)] {
        let first = call(
            CONDITIONS,
            json!({
                "kind":"evaluate","row":{"index":0,"total":total},"prior":"ready",
                "check":{"kind":"clock","tick":10,"at":at}
            }),
        );
        let result = if total == 2 {
            assert_eq!(first["kind"], "next");
            assert_eq!(first["prior"], "pending");
            let mut reference = json!({
                "kind":"evaluate","row":{"index":first["index"],"total":total},
                "prior":first["prior"],"check":{"kind":"reference","present":true}
            });
            let gc = call(CONDITIONS, reference.clone());
            assert_eq!(gc["kind"], "read_gc");
            reference["check"] = json!({
                "kind":"gc","present":gc["present"],"collected":true
            });
            call(CONDITIONS, reference)
        } else {
            first
        };
        assert_eq!(result["kind"], "verdict");
        if result["status"] == "ready" {
            wakes.push(json!({
                "agent":agent,"continuation":3,"next_wake_tick":schedule["next_wake_tick"],
                "starvation_deadline_tick":14,"eligible_since_tick":8,
                "initial_priority":0,"wake_seq":6
            }));
        } else {
            assert_eq!(result["status"], "expired");
            assert_eq!(result["reason"], "wake_condition_expired");
        }
    }
    let ranked = call(
        SELECT,
        json!({
            "kind":"rank","tick":10,"logical_tick":9,"aging_after_ticks":2,
            "agents":2,"cursor":null,"start":0,"wakes":wakes
        }),
    );
    assert_eq!(ranked["kind"], "ranked");
    assert_eq!(ranked["keys"], json!([[1, 8, 6, 14, 1, 1, 3, 6, 0]]));
    let selected = call(
        SELECT,
        json!({
            "kind":"serve","key":ranked["keys"][0],"max_total":1,"max_per_agent":1,
            "selected":0,"served":0,"cursor_seq":1
        }),
    );
    assert_eq!(selected["kind"], "take");
    assert_eq!(selected["last_agent"], 1);
    assert_eq!(selected["full"], true);
}

fn regional_limits(call: &mut impl FnMut(&str, Value) -> Value) {
    // Bind the historical index width explicitly, regardless of wasm32.
    for (width, expected) in [("bits32", "alloy_plate"), ("bits64", "gear")] {
        let slot = call(
            CHARTER,
            json!({
                "kind":"derive","width":width,"material_word":4_294_967_296_u64,
                "quantity_word":8,"start":5,"duration":10
            }),
        );
        assert_eq!(slot["kind"], "demand");
        assert_eq!(slot["material"], expected);
        let debit = call(
            CHARTER,
            json!({
                "kind":"inventory","available":20,"requested":15,
                "remaining":slot["target"],"matched":0
            }),
        );
        assert_eq!(debit["kind"], "read_reward");
        assert_eq!(debit["accepted"], 12);
        assert_eq!(debit["balance"], 8);
        assert_eq!(debit["surplus"], 3);
        let award = call(
            CHARTER,
            json!({
                "kind":"reward","accepted":debit["accepted"],
                "per_unit":slot["per_unit"],"rewarded":false
            }),
        );
        assert_eq!(award["kind"], "settle");
        assert_eq!(award["credit"], 24);
        assert_eq!(award["domain"], "agent_acquisition");
    }

    // A separate verified manufacturing use, unrelated to charter inventory.
    let pair = call(
        RECOGNITION,
        json!({"kind":"epoch_pair","rewarded":false,"consumed_qty":20}),
    );
    assert_eq!(pair["kind"], "read_assisted");
    let record = call(
        RECOGNITION,
        json!({
            "kind":"assisted","seen":false,"distinct":1,"credit":pair["credit"],
            "facts":{"settlement_id":7,"region_id":8,"site_id":9,"supplied_material":10,
                "consumed_qty":20,"downstream_product_kind":11,"settled_at_tick":140}
        }),
    );
    assert_eq!(record["kind"], "record");
    assert_eq!(record["recognition_domain"], "regional_supply_utility");
    assert_eq!(record["recognition_credit_awarded"], 24);
    let echo = &record["redacted_echo"];
    assert_eq!(echo["consumed_qty"], 20);
    assert_eq!(echo["cumulative_unique_assisted_count"], 2);
    assert_eq!(echo["issues_ledger_reward"], false);
    assert!(echo.get("consumer_owner_id").is_none());
}

fn frontier_expiry(call: &mut impl FnMut(&str, Value) -> Value) {
    let terms = call(
        FRONTIER,
        json!({"kind":"terms","sensor":true,"settled":5,"duration":3}),
    );
    assert_eq!(terms["kind"], "read_site");
    let issue = call(
        FRONTIER,
        json!({"kind":"site","surveyed":false,"expires":terms["expires"]}),
    );
    assert_eq!(issue["kind"], "issued");
    let recipient = call(
        FRONTIER,
        json!({
            "kind":"recipient","holder":11,"recipient":12,
            "remaining":issue["transfer_remaining"]
        }),
    );
    assert_eq!(recipient["kind"], "check_eligibility");
    let transfer = call(
        FRONTIER,
        json!({"kind":"eligibility","eligible":true,"expires":issue["expires_at_tick"]}),
    );
    assert_eq!(transfer["kind"], "transferred");
    assert_eq!(transfer["transfer_remaining"], 0);
    assert_eq!(transfer["expires_at_tick"], 8);
    let check = call(
        FRONTIER,
        json!({
            "kind":"window","op":"consume","now":8,
            "record":{"active":true,"expires":transfer["expires_at_tick"]}
        }),
    );
    assert_eq!(check["kind"], "pioneer_window_expired");
}

fn card_limits(call: &mut impl FnMut(&str, Value) -> Value) {
    let edited = call(
        CARDS,
        json!({"kind":"override","op":"activate","card":{"state":"muted","pinned":false}}),
    );
    assert_eq!(edited["kind"], "check_override_deck");
    let size = call(CARDS, json!({"kind":"measure","current":380,"retired":384}));
    assert_eq!(size["kind"], "card_bytes");
    let charge = call(
        CARDS,
        json!({
            "kind":"charge","state":edited["state"],"total":3713,
            "bytes":size["bytes"],"host32":false
        }),
    );
    assert_eq!(charge["kind"], "charged");
    let verdict = call(
        CARDS,
        json!({"kind":"finish","total":charge["total"],"refs":null}),
    );
    assert_eq!(verdict["kind"], "harness_memory_budget_exceeded");
    assert_eq!(verdict["actual"], 4097);
}

fn corridor_holds(call: &mut impl FnMut(&str, Value) -> Value) {
    let envelope = call(ACTIVATE, json!({"kind":"envelope","json_bytes":4096}));
    assert_eq!(envelope["kind"], "read_schedule");
    let plan = call(
        ACTIVATE,
        json!({
            "kind":"schedule","count":2,"grace":2,"now":2,
            "rows":[
                {"index":0,"opens":3,"due":6,"quantity":6,"price":5,"collateral":2},
                {"index":1,"opens":8,"due":11,"quantity":6,"price":5,"collateral":2},
                null,null
            ]
        }),
    );
    assert_eq!(plan["kind"], "activate");
    let funding = call(
        ACTIVATE,
        json!({
            "kind":"funding","price":plan["price"],"collateral":plan["collateral"],
            "operational":3,"closure":2,"receiver_data":65,"provider_data":24
        }),
    );
    assert_eq!(funding["kind"], "escrow");
    assert_eq!(funding["receiver_debit"], 65);
    assert_eq!(funding["provider_debit"], 24);
    let first = &plan["holds"][0];
    let window = |operation, tick| {
        json!({
            "kind":"window","operation":operation,"tick":tick,"grace":2,
            "checkpoint":{"closed":false,"opens":3,"due":6}
        })
    };
    assert_eq!(call(CORRIDOR, window("deliver", 7))["kind"], "check_range");
    let range = call(
        CORRIDOR,
        json!({"kind":"range","start":0,"end":5,"quantity":6}),
    );
    assert_eq!(range["kind"], "read_range");
    let price = call(
        CORRIDOR,
        json!({"kind":"scan","start":0,"end":5,"prior":null}),
    );
    assert_eq!(price["kind"], "price");
    let delivery = call(
        CORRIDOR,
        json!({
            "kind":"payment","units":price["units"],"unit_price":5,"unit_collateral":2,
            "tick":7,"held":{"price":first[0],"collateral":first[1],"delivered":0,"last":null}
        }),
    );
    assert_eq!(delivery["kind"], "deliver");
    assert_eq!(call(CORRIDOR, window("tail", 8))["kind"], "read_tail");
    let tail = call(
        CORRIDOR,
        json!({
            "kind":"tail","quantity":6,"due":6,"unit_price":5,
            "held":{"price":delivery["price_left"],"collateral":delivery["collateral_left"],
                "delivered":delivery["delivered"],"last":delivery["last"]},
            "blocked":false,"confirmed_storms":0
        }),
    );
    assert_eq!(tail["kind"], "close");
    assert_eq!(tail["paid"], delivery["paid"]);
    assert_eq!(tail["paid"], 25);
    assert_eq!(tail["refund"], 5);
    assert_eq!(delivery["released"], 10);
    assert_eq!(tail["compensated"], 2);
    assert_eq!(tail["released"], 0);
}

fn research_budget(call: &mut impl FnMut(&str, Value) -> Value) {
    let activation = call(RESEARCH, json!({"kind":"payer","balance":[58710,456]}));
    assert_eq!(activation["kind"], "activated");
    let step = call(
        RESEARCH,
        json!({"kind":"spend","op":"begin","operational":activation["operational"]}),
    );
    assert_eq!(step["kind"], "apply");
    assert_eq!(step["update"], "in_progress");
    assert_eq!(step["operational"]["transitions"], 23);
    assert_eq!(step["operational"]["balance"], json!([23690, 184]));
    assert_eq!(activation["closure"]["balance"], json!([32960, 256]));
    // Hold arithmetic only. Both work units and the roster are fixed facts.
    let mut operational = step["operational"].clone();
    for op in ["record", "begin", "record", "close"] {
        let next = call(
            RESEARCH,
            json!({"kind":"spend","op":op,"operational":operational}),
        );
        assert_eq!(next["kind"], "apply");
        operational = next["operational"].clone();
    }
    let signed = call(
        CLOSURE,
        json!({"kind":"sign","spent":[6180,48],"operational":operational}),
    );
    assert_eq!(signed["kind"], "signed");
    assert_eq!(signed["operational"]["transitions"], 18);
    let plan = call(
        CLOSURE,
        json!({
            "kind":"close","expired":false,"allocated":false,
            "completed":[true,null,null,true,null,null,null,null],
            "template":"duo_lead_support7000_3000","now":19,
            "operational":signed["operational"],"closure":activation["closure"]
        }),
    );
    assert_eq!(plan["kind"], "read_payer");
    assert_eq!(plan["refund"], json!([33990, 264]));
    let settled = call(
        CLOSURE,
        json!({
            "kind":"settle","payer":activation["balance"],"spent":signed["spent"],
            "operational_steps":plan["operational_steps"],
            "closure_steps":plan["closure_steps"],"refund":plan["refund"]
        }),
    );
    assert_eq!(settled["kind"], "closed");
    assert_eq!(settled["payer"], json!([33990, 264]));
    assert_eq!(settled["spent"], json!([24720, 192]));
    let allocation = &plan["allocation"];
    let rights = call(
        RIGHTS,
        json!({
            "kind":"revision","expected":1,"rights":{
                "ready":allocation["handoff_ready"],"revision":allocation["rights_revision"]
            }
        }),
    );
    assert_eq!(rights["kind"], "scan_holders");
}

fn storm_rounding(call: &mut impl FnMut(&str, Value) -> Value) {
    let plan = call(STORM, json!({"kind":"allocate","pot":"100","total":"180"}));
    assert_eq!(plan["kind"], "prorate");
    let mut distributed = json!("0");
    let mut ranks = Vec::new();
    // Keep the native scan order. Merge private ranks before assigning dust.
    for ordinal in 0..3 {
        let share = call(
            STORM,
            json!({
                "kind":"share","pot":"100","total":"180","amount":"60",
                "ordinal":ordinal,"distributed":distributed
            }),
        );
        assert_eq!(share["kind"], "floor");
        assert_eq!(share["amount"], "33");
        distributed = share["distributed"].clone();
        ranks.push((
            share["rank"][0].as_str().unwrap().to_owned(),
            share["rank"][1].as_u64().unwrap(),
            share["amount"].as_str().unwrap().to_owned(),
        ));
    }
    ranks.reverse();
    ranks.sort_unstable();
    assert_eq!(ranks[0].1, 0);
    let dust = call(
        STORM,
        json!({"kind":"dust","pot":"100","distributed":distributed,"host32":false}),
    );
    assert_eq!(dust["kind"], "increment_first");
    let bonus = call(
        STORM,
        json!({"kind":"bonus","left":dust["count"],"prior":ranks[0].2}),
    );
    assert_eq!(bonus["kind"], "update");
    assert_eq!(bonus["amount"], "34");
    assert_eq!(bonus["left"], 0);
}

fn bounty_funding(call: &mut impl FnMut(&str, Value) -> Value) {
    for (requested, liquid, restricted, expected) in [
        ("7", "7", "0", "commit"),
        ("7", "5", "2", "restricted_balance_not_eligible_for_escrow"),
        ("0", "7", "0", "invalid_escrow_amount"),
        ("7", "5", "1", "insufficient_liquid_oc"),
    ] {
        let request = call(
            BOUNTY,
            json!({
                "kind":"prepare_funding","attempted":"0","requested":requested,
                "liquid":liquid,"restricted":restricted,"held":"0"
            }),
        );
        assert_eq!(request["kind"], "funding");
        let decision = call(STORM, request);
        if expected == "commit" {
            assert_eq!(decision["kind"], "eligible");
            assert_eq!(decision["locked"], requested);
        } else {
            assert_eq!(decision["kind"], expected);
        }
        let result = call(BOUNTY, decision);
        assert_eq!(result["kind"], expected);
        if expected == "commit" {
            assert_eq!(result["lifecycle"], "active_locked");
            assert_eq!(result["locked_in_oc"], requested);
            assert_eq!(result["payout_out_oc"], "0");
            assert_eq!(result["refunded_out_oc"], "0");
            assert_eq!(result["consume_world_receipt"], false);
        }
    }
}

fn delivery_and_recognition(call: &mut impl FnMut(&str, Value) -> Value) {
    // Two units of the same seven-unit receipt already cover [0, 2).
    let request = call(
        DELIVERY,
        json!({
            "kind":"request","found":true,"start":2,"end":7,
            "electricity":false,"has_event":true
        }),
    );
    assert_eq!(request, json!({"kind":"read_consumed","units":5}));
    let evidence = call(
        DELIVERY,
        json!({"kind":"units","tick":7,"arrived":7,"used":2,"units":request["units"]}),
    );
    assert_eq!(
        evidence,
        json!({"kind":"settle_evidence","tick":7,"next_used":7})
    );
    // Only the proof tick is inside the delivery window. Credit at processing time.
    let window = call(
        CORRIDOR,
        json!({
            "kind":"window","operation":"deliver","tick":evidence["tick"],"grace":2,
            "checkpoint":{"closed":false,"opens":3,"due":6}
        }),
    );
    assert_eq!(window["kind"], "check_range");
    let range = call(
        CORRIDOR,
        json!({"kind":"range","start":2,"end":7,"quantity":8}),
    );
    assert_eq!(range["kind"], "read_range");
    let scan = call(
        CORRIDOR,
        json!({"kind":"scan","start":2,"end":7,"prior":[0,2]}),
    );
    assert_eq!(scan["kind"], "read_range");
    let price = call(
        CORRIDOR,
        json!({"kind":"scan","start":2,"end":7,"prior":null}),
    );
    assert_eq!(price["kind"], "price");
    assert_eq!(price["units"], request["units"]);
    let payment = call(
        CORRIDOR,
        json!({
            "kind":"payment","units":price["units"],"unit_price":5,"unit_collateral":2,
            "tick":evidence["tick"],"held":{"price":30,"collateral":12,"delivered":2,"last":7}
        }),
    );
    assert_eq!(
        payment,
        json!({
            "kind":"deliver","paid":25,"released":10,"price_left":5,
            "collateral_left":2,"delivered":7,"last":7
        })
    );
    let payout = call(
        DELIVERY,
        json!({
            "kind":"payout","paid":payment["paid"],"released":payment["released"],"now":9
        }),
    );
    let expected = json!({"kind":"pay_provider","data":35,"credited_at":9});
    assert_eq!(payout, expected);
    // The checkpoint has one unit left, but this receipt has none.
    let denied = call(
        DELIVERY,
        json!({
            "kind":"units","tick":evidence["tick"],"arrived":7,
            "used":evidence["next_used"],"units":1
        }),
    );
    assert_eq!(denied["kind"], "settled_logistics_receipt_units_exhausted");

    // Final row of the second evidence pass. Recognition only prefills a quote.
    let recognition = call(
        COLLAB,
        json!({
            "kind":"row","category":"co_authored_blueprint_or_corridor_delivery",
            "cursor":{"pass":"public","total":4,"index":3,"corridor":2,"public":0}
        }),
    );
    assert_eq!(recognition["kind"], "recognized");
    assert_eq!(recognition["tier"], "t2_corridor_syndicate");
    let quote = call(COLLAB, json!({"kind":"quote","tier":recognition["tier"]}));
    assert_eq!(
        quote,
        json!({
            "kind":"prefill","code":"prefill.corridor_syndicate.v1",
            "production_bonus_bps":0,"tax_discount_bps":0,
            "governance_voting_bonus_bps":0,"slot_cap_bonus":0
        })
    );
    let monument = call(COLLAB, json!({"kind":"key","receipt":null}));
    assert_eq!(monument["kind"], "save_monument");
    assert_eq!(monument["enters_distributable_estate"], false);
    let end = call(
        CHAPTER,
        json!({"kind":"end","now":payout["credited_at"],"end":9}),
    );
    assert_eq!(end["kind"], "mark_finalized_and_scan_roots");
    let archive = call(
        CHAPTER,
        json!({"kind":"header","season":1,"theme":2,"now":payout["credited_at"]}),
    );
    assert_eq!(
        archive,
        json!({
            "kind":"publish_archive","season_id":1,"chapter_theme_code":2,
            "finalized_at_tick":9,"minted_oc_reward":"0","governance_voting_bonus_bps":0
        })
    );
}
