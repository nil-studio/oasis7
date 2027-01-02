//! Exercise unpublished decision guests through the existing builder and
//! in-process Wasmtime executor. No registry, Tick or activation is involved.
use oasis7_wasm_abi::{
    ModuleCallErrorCode, ModuleCallRequest, ModuleLimits, ModuleSandbox, encode_canonical_cbor,
};
use oasis7_wasm_executor::{WasmExecutor, WasmExecutorConfig};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use tools_wasm_build_suite::{BuildReceipt, BuildRequest, DEFAULT_TARGET, run_build};

#[derive(Deserialize)]
struct Case {
    action: Value,
    expected: Value,
}

struct BuildDir(PathBuf);

impl Drop for BuildDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[path = "decision_guests/composition.rs"]
mod composition;

fn check_artifact(id: &str, manifest: &Path, dir: &Path, case: &Case) -> ModuleCallRequest {
    let mut build = BuildRequest::with_defaults(id, manifest);
    build.out_dir = dir.join("out");
    let result = run_build(&build).unwrap();
    let data = fs::read(result.packaged_wasm_path).unwrap();
    let receipt = fs::read(result.receipt_path).unwrap();
    let receipt: BuildReceipt = serde_json::from_slice(&receipt).unwrap();
    assert_eq!(receipt.module_id, id);
    assert_eq!(receipt.target, DEFAULT_TARGET);
    assert_eq!(receipt.wasm_size_bytes, data.len() as u64);
    let hash = result.wasm_hash_sha256.unwrap();
    assert_eq!(receipt.wasm_hash_sha256, hash);
    println!("decision guest {id} bytes={} sha256={hash}", data.len());

    let action = encode_canonical_cbor(&case.action).unwrap();
    let mut envelope = json!({
        "ctx": {
            "time": 9,
            "module_id": id,
            "module_version": "0.1.0",
            "module_kind": "pure",
            "module_role": "domain",
            "stage": "decision_v1"
        },
        "action": action
    });
    let mut request = ModuleCallRequest {
        module_id: id.into(),
        wasm_hash: hash,
        trace_id: "decision-guest".into(),
        entrypoint: "call".into(),
        input: encode_canonical_cbor(&envelope).unwrap(),
        limits: ModuleLimits {
            max_mem_bytes: 64 << 20,
            max_gas: 2_000_000,
            max_call_rate: 0,
            max_output_bytes: 65_536,
            max_effects: 0,
            max_emits: 1,
        },
        wasm_bytes: data.into(),
    };
    let config = WasmExecutorConfig::default();
    let mut executor = WasmExecutor::new_for_deterministic_replay(config).unwrap();
    let out = executor.call(&request).unwrap();
    assert!(out.new_state.is_none() && out.tick_lifecycle.is_none());
    assert!(out.effects.is_empty());
    assert_eq!(out.emits.len(), 1);
    assert_eq!(out.emits[0].kind, format!("{id}.decision.v1"));
    assert_eq!(out.emits[0].payload, case.expected, "{id}");

    envelope["ctx"]["module_version"] = json!("mismatch");
    request.input = encode_canonical_cbor(&envelope).unwrap();
    let fault = executor.call(&request).unwrap_err();
    assert_eq!(fault.code, ModuleCallErrorCode::Trap, "{id}");
    request.input.clear();
    request
}

// Isolate both nested Cargo and builder metadata from the workspace target.
// Setting process-wide environment variables in a test would race libtest.
#[test]
fn locked_decision_guests_build_and_execute() {
    const CHILD: &str = "OASIS7_DECISION_GUEST_TEST_CHILD";
    if let Some(dir) = std::env::var_os(CHILD) {
        run_guests(Path::new(&dir));
        return;
    }
    // Local Rust-only checkouts may not have the optional wasm target.
    if std::env::var_os("CI").is_none() {
        let installed = Command::new("rustup")
            .args(["target", "list", "--installed"])
            .output();
        if let Ok(output) = installed {
            let list = String::from_utf8_lossy(&output.stdout);
            let available = list.lines().any(|line| line.trim() == DEFAULT_TARGET);
            if output.status.success() && !available {
                eprintln!("skipping guest builds without {DEFAULT_TARGET}");
                return;
            }
        }
    }
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let name = format!("oasis7-decisions-{}-{nonce}", std::process::id());
    // keep(raw_temp_dir): exclusive creation and BuildDir cleanup without extra dependencies.
    let scratch = std::env::temp_dir().join(name);
    fs::create_dir(&scratch).unwrap();
    let scratch = BuildDir(scratch);
    let status = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "locked_decision_guests_build_and_execute",
            "--nocapture",
        ])
        .env(CHILD, &scratch.0)
        .env("CARGO_TARGET_DIR", scratch.0.join("target"))
        .env("OASIS7_WASM_BUILD_STD", "0")
        .status()
        .unwrap();
    assert!(status.success());
    assert!(scratch.0.join("complete").is_file());
}

// Keep the exact set of successful requests in the Rust test target.
// Each guest gets a second invocation with an intentionally wrong version.
fn decision_cases() -> BTreeMap<String, Case> {
    // Bound macro expansion and reject duplicate IDs, even within a batch.
    let mut cases = BTreeMap::new();
    let mut register = |batch: Value| {
        let entries: Vec<(String, Case)> = serde_json::from_value(batch).unwrap();
        for (id, case) in entries {
            assert!(cases.insert(id, case).is_none(), "duplicate guest case");
        }
    };
    #[path = "decision_guests/token_fees_transfers_funding.rs"]
    mod token_fees_transfers_funding;
    register(token_fees_transfers_funding::cases());
    #[path = "decision_guests/corridor_research_storm.rs"]
    mod corridor_research_storm;
    register(corridor_research_storm::cases());
    #[path = "decision_guests/frontier_doctrine_corridor.rs"]
    mod frontier_doctrine_corridor;
    register(frontier_doctrine_corridor::cases());
    #[path = "decision_guests/attestation_authorization_freeze.rs"]
    mod attestation_authorization_freeze;
    register(attestation_authorization_freeze::cases());
    #[path = "decision_guests/capacity_observation_successor.rs"]
    mod capacity_observation_successor;
    register(capacity_observation_successor::cases());
    register(json!([
        ["organization.alliance_admission", {
            "action": {
                "kind": "row",
                "scan": "joiner",
                "actor": "member",
                "current": " member"
            },
            "expected": {
                "kind": "read_next"
            }
        }],
        ["economic.contract_admission", {
            "action": {
                "balance": {
                    "transfer": 120,
                    "stake": 6,
                    "rate": {
                        "electricity": {
                            "tax_bps": 9500,
                            "fee_bps": 800
                        }
                    },
                    "available": 240
                }
            },
            "expected": {
                "kind": "read_creator_window",
                "tax": 120,
                "base": 6
            }
        }],
        ["logistics.route_registration", {
            "action": {
                "kind": "terms",
                "raw_kind": "　ÄORE  Fe ",
                "distance_km": 10000,
                "capacity_units": 1,
                "tariff_electricity_per_unit": 0
            },
            "expected": {
                "kind": "hash_route",
                "normalized_kind": "Äore  fe"
            }
        }]
    ]));
    register(json!([
        ["industrial.profile_validation", {
            "action": {
                "kind": "factory",
                "profile": {
                    "factory_id": "mill",
                    "tier": 2,
                    "recipe_slots": 3,
                    "tags": [
                        "b",
                        "a"
                    ]
                },
                "existing": {
                    "factory_id": "mill",
                    "tier": 2,
                    "recipe_slots": 3,
                    "tags": [
                        "a",
                        "b"
                    ]
                }
            },
            "expected": {
                "kind": "factory_conflict"
            }
        }],
        ["industrial.substitution_quantity", {
            "action": {
                "rule": {
                    "aggregation_domain": {
                        "id": "cycle",
                        "version": "1",
                        "digest": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                    },
                    "source_unit": "kg",
                    "target_unit": "piece",
                    "executable_target_quantum": 2,
                    "ratio_numerator": 7,
                    "ratio_denominator": 5,
                    "rounding": "ceil",
                    "residual": "retain",
                    "source_loss_numerator": 1,
                    "source_loss_denominator": 3
                },
                "domain": {
                    "id": "cycle",
                    "version": "1",
                    "digest": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                },
                "domain_key": "batch-1",
                "source_unit": "kg",
                "target_unit": "piece",
                "total_target": 6
            },
            "expected": {
                "kind": "plan",
                "source_required": 11,
                "source_loss": 2,
                "target_executable": 6,
                "residual_numerator": 3,
                "residual_denominator": 5,
                "unmet_target": 0
            }
        }]
    ]));
    #[path = "decision_guests/wear_acceptance_mount.rs"]
    mod wear_acceptance_mount;
    register(wear_acceptance_mount::cases());
    #[path = "decision_guests/delivery_collaboration_chapter.rs"]
    mod delivery_collaboration_chapter;
    register(delivery_collaboration_chapter::cases());
    #[path = "decision_guests/submission_request_maintenance.rs"]
    mod submission_request_maintenance;
    register(submission_request_maintenance::cases());
    #[path = "decision_guests/estate_depot_settlement.rs"]
    mod estate_depot_settlement;
    register(estate_depot_settlement::cases());
    #[path = "decision_guests/organization_continuity_checks.rs"]
    mod organization_continuity_checks;
    register(organization_continuity_checks::cases());
    #[path = "decision_guests/policy_selection_survey.rs"]
    mod policy_selection_survey;
    register(policy_selection_survey::cases());
    #[path = "decision_guests/activity_census_energy.rs"]
    mod activity_census_energy;
    register(activity_census_energy::cases());
    #[path = "decision_guests/configuration_readiness.rs"]
    mod configuration_readiness;
    register(configuration_readiness::cases());
    #[path = "decision_guests/spatial_production.rs"]
    mod spatial_production;
    register(spatial_production::cases());
    #[path = "decision_guests/route_power_inbox.rs"]
    mod route_power_inbox;
    register(route_power_inbox::cases());
    #[path = "decision_guests/membership_orders_summary.rs"]
    mod membership_orders_summary;
    register(membership_orders_summary::cases());
    #[path = "decision_guests/mining_schedule.rs"]
    mod mining_schedule;
    register(mining_schedule::cases());
    #[path = "decision_guests/buffer_occupancy_slots_sensor.rs"]
    mod buffer_occupancy_slots_sensor;
    register(buffer_occupancy_slots_sensor::cases());
    #[path = "decision_guests/clearance_backfill_policy.rs"]
    mod clearance_backfill_policy;
    register(clearance_backfill_policy::cases());
    #[path = "decision_guests/dispatch_admission_resume.rs"]
    mod dispatch_admission_resume;
    register(dispatch_admission_resume::cases());
    #[path = "decision_guests/allowance_reservation_wake.rs"]
    mod allowance_reservation_wake;
    register(allowance_reservation_wake::cases());
    #[path = "decision_guests/cognition_and_intent.rs"]
    mod cognition_and_intent;
    register(cognition_and_intent::cases());
    #[path = "decision_guests/slot_genesis_review.rs"]
    mod slot_genesis_review;
    register(slot_genesis_review::cases());
    #[path = "decision_guests/supply_visibility_confirmation.rs"]
    mod supply_visibility_confirmation;
    register(supply_visibility_confirmation::cases());
    #[path = "decision_guests/power_rewards_transit.rs"]
    mod power_rewards_transit;
    register(power_rewards_transit::cases());
    register(json!([
        ["gameplay.proposal_admission", {
            "action": {
                "kind": "option_text",
                "raw": "  A  B "
            },
            "expected": {
                "kind": "probe_option",
                "value": "A  B"
            }
        }],
        ["gameplay.vote_admission", {
            "action": {
                "kind": "snapshot_lookup",
                "row_key": " inner ",
                "identity": {
                    "status": "active",
                    "cap": 2
                },
                "weight": 3
            },
            "expected": {
                "kind": "above_cap",
                "row_key": " inner ",
                "limit": 2
            }
        }],
        ["logistics.route_selection", {
            "action": {
                "kind": "compare",
                "candidate": {
                    "distance_km": 100,
                    "tariff": 300,
                    "loss": 5,
                    "hops": 2
                },
                "prior": {
                    "distance_km": 101,
                    "tariff": 0,
                    "loss": 5,
                    "hops": 1
                }
            },
            "expected": {
                "kind": "replace"
            }
        }]
    ]));
    #[path = "decision_guests/organization_registration_deposits.rs"]
    mod organization_registration_deposits;
    register(organization_registration_deposits::cases());
    #[path = "decision_guests/beacon_continuation_recipe.rs"]
    mod beacon_continuation_recipe;
    register(beacon_continuation_recipe::cases());
    #[path = "decision_guests/order_and_supply_recovery.rs"]
    mod order_and_supply_recovery;
    register(order_and_supply_recovery::cases());
    #[path = "decision_guests/container_reveal_war.rs"]
    mod container_reveal_war;
    register(container_reveal_war::cases());
    #[path = "decision_guests/transfer_war_owner.rs"]
    mod transfer_war_owner;
    register(transfer_war_owner::cases());
    #[path = "decision_guests/drone_order_completion.rs"]
    mod drone_order_completion;
    register(drone_order_completion::cases());
    #[path = "decision_guests/policy_and_data.rs"]
    mod policy_and_data;
    register(policy_and_data::cases());
    #[path = "decision_guests/continuity_case_lifecycle.rs"]
    mod continuity_case_lifecycle;
    register(continuity_case_lifecycle::cases());
    #[path = "decision_guests/release_delivery_termination.rs"]
    mod release_delivery_termination;
    register(release_delivery_termination::cases());
    #[path = "decision_guests/settlement_and_issuance.rs"]
    mod settlement_and_issuance;
    register(settlement_and_issuance::cases());
    #[path = "decision_guests/lots_and_outcrop.rs"]
    mod lots_and_outcrop;
    register(lots_and_outcrop::cases());
    #[path = "decision_guests/trade_task_threat.rs"]
    mod trade_task_threat;
    register(trade_task_threat::cases());
    register(json!([
        ["emergency.minimum_service", {
            "action": {
                "kind": "paged_row",
                "requested": {
                    "location_id": "plant",
                    "region_id": "north"
                },
                "stored": {
                    "location_id": "plant",
                    "region_id": "south"
                },
                "beneficiary_id": "owner",
                "stored_beneficiary_id": "owner",
                "scope_conflict": false
            },
            "expected": {
                "kind": "scanned",
                "scope_conflict": true,
                "probe_recipes": true
            }
        }],
        ["industrial.order_eligibility", {
            "action": {
                "kind": "authorized_agent",
                "purpose": "order",
                "owner": "agent-a",
                "id": "agent-a"
            },
            "expected": {
                "kind": "read_order_factory"
            }
        }],
        ["organization.notice", {
            "action": {
                "kind": "action_lookup",
                "restricted": true,
                "index": 1,
                "present": true
            },
            "expected": {
                "kind": "lookup",
                "action": "residual_distribution"
            }
        }]
    ]));
    #[path = "decision_guests/industrial_substitution.rs"]
    mod industrial_substitution;
    register(industrial_substitution::cases());
    #[path = "decision_guests/interface_crisis_build.rs"]
    mod interface_crisis_build;
    register(interface_crisis_build::cases());
    #[path = "decision_guests/lifecycle_claim_grant.rs"]
    mod lifecycle_claim_grant;
    register(lifecycle_claim_grant::cases());
    register(json!([
        ["logistics.dispatch", {
            "action": {
                "kind": "priority",
                "requested": null,
                "route": "urgent"
            },
            "expected": {
                "kind": "priority",
                "priority": "urgent",
                "reason": "route_priority"
            }
        }],
        ["industrial.recipe_compatibility", {
            "action": {
                "kind": "tags",
                "preferred": [
                    "refining",
                    " smelt "
                ],
                "factory": [
                    "SMELT"
                ]
            },
            "expected": "allow"
        }],
        ["organization.continuity", {
            "action": {
                "kind": "dormancy",
                "clock": 43210,
                "observation_start": 10,
                "latest_activity": null
            },
            "expected": "open_dormancy"
        }],
        ["industrial.factory_service", {
            "action": {
                "kind": "maintain",
                "requested": 7,
                "durability": 990000,
                "balances": [
                    2,
                    7
                ]
            },
            "expected": {
                "kind": "repair",
                "ledger": "world",
                "parts": 1,
                "durability": 1000000
            }
        }],
        ["industrial.material_quote", {
            "action": {
                "kind": "quote",
                "requested_amount": 3,
                "local_available_amount": 2,
                "transit_loss_bps": 10,
                "governance_tax_bps": 20
            },
            "expected": {
                "kind": "quote",
                "local_deficit_amount": 1,
                "effective_cost_index_ppm": 1336300
            }
        }],
        ["industrial.recipe_inputs", {
            "action": {
                "order": "canonical",
                "consume": [
                    {
                        "kind": "z",
                        "amount": 5
                    }
                ],
                "produce": [
                    {
                        "kind": "x",
                        "amount": 2
                    }
                ],
                "profiles": [
                    [
                        {
                            "kind": "a",
                            "amount": 2
                        },
                        {
                            "kind": "z",
                            "amount": 1
                        }
                    ]
                ]
            },
            "expected": {
                "kind": "inputs",
                "stacks": [
                    {
                        "kind": "a",
                        "amount": 4
                    },
                    {
                        "kind": "z",
                        "amount": 7
                    }
                ]
            }
        }],
        ["market.order_admission", {
            "action": {
                "kind": "bid",
                "bidder": "buyer",
                "offer": 8,
                "reads": [
                    {
                        "artifact": true
                    },
                    {
                        "owner": "seller"
                    },
                    {
                        "unbuilt_lease": false
                    },
                    {
                        "balance": 5
                    }
                ]
            },
            "expected": {
                "kind": "insufficient",
                "requested": 8,
                "available": 5
            }
        }],
        ["market.artifact_disposition", {
            "action": {
                "kind": "registry_instance",
                "module": "module.one",
                "instance_module": "module.one"
            },
            "expected": {
                "kind": "next_registry"
            }
        }],
        ["currency.treasury_distribution", {
            "action": {
                "has_genesis": true,
                "proposal_id": 3,
                "proposal": "approved",
                "distribution_id": " batch ",
                "bucket_id": " security_reserve ",
                "distributions": [
                    {
                        "account_id": " x ",
                        "amount": "18446744073709551616"
                    }
                ],
                "reads": [
                    {
                        "distributed": false
                    },
                    {
                        "balance": "18446744073709551616"
                    }
                ]
            },
            "expected": {
                "kind": "distribute",
                "distribution_id": "batch",
                "bucket_id": "security_reserve",
                "total": "18446744073709551616",
                "distributions": [
                    {
                        "account_id": "x",
                        "amount": "18446744073709551616"
                    }
                ]
            }
        }]
    ]));
    #[path = "decision_guests/release_collection_top_up.rs"]
    mod release_collection_top_up;
    register(release_collection_top_up::cases());
    #[path = "decision_guests/bond_remedy_progression.rs"]
    mod bond_remedy_progression;
    register(bond_remedy_progression::cases());
    #[path = "decision_guests/badges_supply_delegation.rs"]
    mod badges_supply_delegation;
    register(badges_supply_delegation::cases());
    #[path = "decision_guests/merit_windows_quotes_construction.rs"]
    mod merit_windows_quotes_construction;
    register(merit_windows_quotes_construction::cases());
    #[path = "decision_guests/movement_book_quote.rs"]
    mod movement_book_quote;
    register(movement_book_quote::cases());
    #[path = "decision_guests/power_movement_review.rs"]
    mod power_movement_review;
    register(power_movement_review::cases());
    #[path = "decision_guests/remedy_package_rings.rs"]
    mod remedy_package_rings;
    register(remedy_package_rings::cases());
    #[path = "decision_guests/research_closure_blueprint_bounty.rs"]
    mod research_closure_blueprint_bounty;
    register(research_closure_blueprint_bounty::cases());
    #[path = "decision_guests/wake_charter_recognition.rs"]
    mod wake_charter_recognition;
    register(wake_charter_recognition::cases());
    #[path = "decision_guests/handoff_weight_wake.rs"]
    mod handoff_weight_wake;
    register(handoff_weight_wake::cases());
    #[path = "decision_guests/quote_credit_milestone.rs"]
    mod quote_credit_milestone;
    register(quote_credit_milestone::cases());
    #[path = "decision_guests/offer_assembler_loss.rs"]
    mod offer_assembler_loss;
    register(offer_assembler_loss::cases());
    #[path = "decision_guests/starter_and_body_guards.rs"]
    mod starter_and_body_guards;
    register(starter_and_body_guards::cases());
    #[path = "decision_guests/root_start_delivery.rs"]
    mod root_start_delivery;
    register(root_start_delivery::cases());
    #[path = "decision_guests/policy_evidence_profiles.rs"]
    mod policy_evidence_profiles;
    register(policy_evidence_profiles::cases());
    cases
}

fn run_guests(dir: &Path) {
    let tools = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = tools.parent().unwrap().parent().unwrap();
    let root = root.join("crates/oasis7_builtin_wasm_modules");
    let cases = decision_cases();
    let mut ids = Vec::new();
    for entry in fs::read_dir(root).unwrap() {
        let dir = entry.unwrap().path();
        if !dir.join("Cargo.toml").is_file() {
            continue;
        }
        let source = fs::read_to_string(dir.join("src/lib.rs")).unwrap();
        if !source.contains("../../_templates/business_decision_v1.rs") {
            continue;
        }
        let id = source
            .lines()
            .find_map(|s| s.strip_prefix("const MODULE_ID: &str = \""))
            .and_then(|s| s.strip_suffix("\";"))
            .expect("literal decision module ID");
        let name = dir.file_name().unwrap().to_str().unwrap();
        assert_eq!(name, id.replace('.', "_"));
        ids.push((id.to_owned(), dir.join("Cargo.toml")));
    }
    ids.sort();
    assert!(!ids.is_empty());
    let discovered: Vec<_> = ids.iter().map(|(id, _)| id).collect();
    let expected: Vec<_> = cases.keys().collect();
    assert_eq!(discovered, expected, "decision guest coverage changed");
    let mut linked = BTreeMap::new();
    for (id, manifest) in ids {
        let tests = Command::new(env!("CARGO"))
            .args(["test", "--locked", "--lib", "--manifest-path"])
            .arg(&manifest)
            .status()
            .unwrap();
        assert!(tests.success(), "{id}: guest tests failed");
        let request = check_artifact(&id, &manifest, dir, &cases[&id]);
        if composition::IDS.contains(&id.as_str()) {
            linked.insert(id, request);
        }
    }
    composition::check(linked);
    fs::write(dir.join("complete"), b"ok").unwrap();
}
