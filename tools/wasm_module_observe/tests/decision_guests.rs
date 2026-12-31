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

fn check_artifact(id: &str, manifest: &Path, dir: &Path, case: &Case) {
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
    register(json!([
        ["power.site_attenuation", {
            "action": {
                "kind": "page",
                "gross": 101,
                "now": 7,
                "site": [
                    -1,
                    0,
                    3
                ],
                "remaining": 1,
                "peak_bps": 0,
                "rows": [
                    {
                        "chunk": [
                            -1,
                            0,
                            3
                        ],
                        "status": "forecast",
                        "forecast_tick": 5,
                        "active_from_tick": 7,
                        "active_until_tick": 9,
                        "power_attenuation_bps": 2500
                    }
                ]
            },
            "expected": {
                "kind": "output",
                "amount": 75
            }
        }],
        ["currency.node_points_bridge", {
            "action": {
                "budget": "9",
                "settlements": [
                    {
                        "node_id": "a",
                        "awarded_points": 1
                    },
                    {
                        "node_id": "z",
                        "awarded_points": 4
                    },
                    {
                        "node_id": "ignored",
                        "awarded_points": 0
                    }
                ]
            },
            "expected": {
                "kind": "allocate",
                "total": "9",
                "shares": [
                    {
                        "node_id": "a",
                        "amount": "1"
                    },
                    {
                        "node_id": "z",
                        "amount": "8"
                    }
                ]
            }
        }],
        ["logistics.tariff_settlement", {
            "action": {
                "kind": "share",
                "remaining": 3,
                "accrued": 24
            },
            "expected": {
                "kind": "read_owner",
                "credit": 3,
                "remaining": 0
            }
        }]
    ]));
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
    register(json!([
        ["agent.standing_policy", {
            "action": {
                "settled": 4,
                "reserved": 3,
                "cap": 10,
                "planned": 3,
                "min_quantum": 1,
                "input_sufficient": true,
                "limit": 8,
                "spent": 6,
                "quoted": 2,
                "batches": 2,
                "max_batches": 2,
                "electricity": 9,
                "cost": 4,
                "floor": 5,
                "loss_bps": 7,
                "max_loss_bps": 7,
                "durability_ppm": 6,
                "min_durability_ppm": 6
            },
            "expected": {
                "kind": "admit",
                "next_reserved": 6
            }
        }],
        ["currency.endogenous_fee", {
            "action": {
                "fee_kind": "module_fee",
                "amount": "340282366920938463463374607431768211455",
                "gas_base_fee_burn_bps": 0,
                "slash_burn_bps": 0,
                "module_fee_burn_bps": 10000
            },
            "expected": {
                "kind": "split",
                "burn_amount": "34028236692093846346337460743176821",
                "treasury_amount": "340248338684246369617028269971025034634"
            }
        }],
        ["gameplay.policy_admission", {
            "action": {
                "kind": "proposal",
                "operator": "A",
                "proposer": "A",
                "passed": true,
                "weight": 3
            },
            "expected": {
                "kind": "check_terms"
            }
        }],
        ["module.lifecycle_fees", {
            "action": {
                "kind": "compile",
                "width": "bits64",
                "source_bytes": 1,
                "wasm_bytes": 2048
            },
            "expected": {
                "kind": "electricity",
                "amount": 3
            }
        }],
        ["gameplay.crisis_resolution", {
            "action": {
                "now": 7,
                "success": false,
                "reads": [
                    {
                        "resolver": true
                    },
                    {
                        "key": " c "
                    },
                    {
                        "crisis": {
                            "active": true,
                            "severity": 0,
                            "expires_at": 7
                        }
                    },
                    {
                        "strategy": " cool "
                    }
                ]
            },
            "expected": {
                "kind": "resolve",
                "crisis_id": "c",
                "strategy": "cool",
                "impact": -10
            }
        }],
        ["gameplay.meta_progress", {
            "action": {
                "kind": "apply",
                "track": "work",
                "points": 81,
                "achievement": "tier.work.gold",
                "track_points": 19,
                "total_points": 20,
                "tiers": null,
                "achievements": []
            },
            "expected": {
                "kind": "updated",
                "track_points": 100,
                "total_points": 101,
                "tiers": [
                    "bronze",
                    "gold",
                    "silver"
                ],
                "achievements": [
                    "tier.work.bronze",
                    "tier.work.gold",
                    "tier.work.silver"
                ]
            }
        }],
        ["data.collection", {
            "action": {
                "electricity_cost": 8,
                "data_amount": 1,
                "reads": [
                    {
                        "collector": true
                    },
                    {
                        "unbuilt_lease": false
                    },
                    {
                        "electricity": 7
                    }
                ]
            },
            "expected": {
                "kind": "insufficient",
                "requested": 8,
                "available": 7
            }
        }],
        ["data.permission", {
            "action": {
                "op": "revoke",
                "owner": "owner",
                "grantee": "peer",
                "exists": [
                    true,
                    true
                ],
                "comparison_paid": true
            },
            "expected": {
                "kind": "revoke"
            }
        }],
        ["agent.interface_expansion", {
            "action": {
                "kind": "expand",
                "slots": 127,
                "level": 65535
            },
            "expected": {
                "kind": "expanded",
                "slots": 128,
                "level": 65535
            }
        }]
    ]));
    register(json!([
        ["agent.claim_due", {
            "action": {
                "epoch": 9,
                "forced_idle_reclaim_epochs": 10,
                "grace_deadline_epoch": null,
                "grace_epochs": 4,
                "idle_warning_epochs": 8,
                "phase": "due",
                "read": "unread",
                "release_ready_at_epoch": null,
                "upkeep_paid_through_epoch": 5,
                "upkeep_per_epoch": "100000000000000000000",
                "warning_emitted": false
            },
            "expected": {
                "kind": "read_funding",
                "amount": "400000000000000000000"
            }
        }],
        ["economic.contract_expiry", {
            "action": {
                "now": 9,
                "expires_at": 9,
                "status": "accepted",
                "reputation_stake": 5,
                "fulfillment_kind": "atomic_exchange"
            },
            "expected": {
                "kind": "expire",
                "creator_reputation_delta": -5,
                "counterparty_reputation_delta": -2
            }
        }],
        ["emergency.supply_allocation", {
            "action": {
                "available": 3,
                "needs": [
                    {
                        "need_id": "b",
                        "interval_start": 1,
                        "public_critical": true,
                        "controller_id": "b",
                        "obligation_id": "b",
                        "demand": 2
                    },
                    {
                        "need_id": "a",
                        "interval_start": 1,
                        "public_critical": true,
                        "controller_id": "a",
                        "obligation_id": "a",
                        "demand": 2
                    }
                ]
            },
            "expected": {
                "kind": "allocate",
                "amounts": {
                    "a": 2,
                    "b": 1
                }
            }
        }],
        ["industrial.production_priority", {
            "action": {
                "kind": "recipe",
                "recipe_id": "r",
                "outputs": [
                    "x"
                ],
                "bottleneck_tags": [],
                "roles": [],
                "stocks": [],
                "balances": null
            },
            "expected": {
                "kind": "read_role",
                "index": 0
            }
        }],
        ["market.matching", {
            "action": {
                "ask": 5,
                "bidder_is_seller": false,
                "same_currency": true,
                "offer": 7,
                "order": 1,
                "leader": "none",
                "balance": {
                    "available": 5
                }
            },
            "expected": {
                "replace": {
                    "price": 5
                }
            }
        }],
        ["power.redemption", {
            "action": {
                "redeem_credits": 7,
                "credits_per_power_unit": 3,
                "min_redeem_power_unit": 1,
                "max_redeem_power_per_epoch": 5,
                "redeemed_power_units": 1
            },
            "expected": {
                "kind": "quote",
                "granted_power_units": 2
            }
        }],
        ["currency.vesting", {
            "action": {
                "current_epoch": 16,
                "start_epoch": 10,
                "cliff_epochs": 3,
                "linear_unlock_epochs": 4,
                "allocated_amount": "101",
                "claimed_amount": "10"
            },
            "expected": {
                "kind": "quote",
                "unlocked": "75",
                "releasable": "65"
            }
        }],
        ["currency.epoch_issuance", {
            "action": {
                "mode": {
                    "kind": "issue",
                    "staking_reward_bps": 2500,
                    "node_service_reward_bps": 2500,
                    "ecosystem_pool_bps": 2500,
                    "security_reserve_bps": 2500
                },
                "circulating_supply": "10100",
                "total_supply": "10100",
                "max_supply": null,
                "actual_stake_ratio_bps": 5000,
                "target_stake_ratio_bps": 5000,
                "stake_feedback_gain_bps": 50,
                "base_rate_bps": 100,
                "min_rate_bps": 0,
                "max_rate_bps": 200,
                "epochs_per_year": 1
            },
            "expected": {
                "kind": "issue",
                "rate_bps": 100,
                "issued": "101",
                "staking": "25",
                "node_service": "25",
                "ecosystem": "25",
                "security_reserve": "26"
            }
        }],
        ["starter.pioneer_lease", {
            "action": {
                "mode": "reclaim",
                "reclaimed": false,
                "lease_until_tick": 5,
                "now": 6,
                "reads": [
                    false,
                    false
                ]
            },
            "expected": {
                "kind": "read_pending"
            }
        }]
    ]));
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
    for (id, manifest) in ids {
        let tests = Command::new(env!("CARGO"))
            .args(["test", "--locked", "--lib", "--manifest-path"])
            .arg(&manifest)
            .status()
            .unwrap();
        assert!(tests.success(), "{id}: guest tests failed");
        check_artifact(&id, &manifest, dir, &cases[&id]);
    }
    fs::write(dir.join("complete"), b"ok").unwrap();
}
