//! Row-shuffle / batch-boundary invariance verifier and smoke tests for
//! [`super::run_full_tick_rule_plan_benchmark_to_json`] (#9170).

use super::TickFrame;
use super::fixture::{
    BENCH_MAX_OWNED, GovernedPowerBenchWorld, PowerBenchDomain, PowerBenchPlanShape,
    PowerBenchTopology, bench_cbor_work, bench_no_stop, bench_parent, bench_prologue_budget,
    bench_quota, bench_raw_worker, bench_tx_limits, bootstrap_bench_owner,
    deterministic_power_rows,
};
use crate::world::capability_authorization_command_stage::IndexedCommandControl;
use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_world_state::control_page_cbor::ControlPageContext;
use std::{fs::File, sync::atomic::AtomicBool};

pub(super) fn verify_row_shuffle_and_batch_boundary_invariance(sealed_worker: &File) {
    let rows = deterministic_power_rows(33);
    let mut perm: Vec<usize> = (0..rows.len()).collect();
    perm.reverse();
    perm.swap(3, 19);
    let shuffled: Vec<[u64; 4]> = perm.iter().map(|&idx| rows[idx]).collect();

    let memory = MemoryBudget::new(2 << 30, 0).unwrap();
    let fx_b256 = GovernedPowerBenchWorld::build(
        Some(PowerBenchPlanShape::FourMod(
            PowerBenchTopology::DiamondFanin,
        )),
        rows.len(),
        256,
        0,
        &memory,
    );
    let fx_b7 = GovernedPowerBenchWorld::build(
        Some(PowerBenchPlanShape::FourMod(
            PowerBenchTopology::DiamondFanin,
        )),
        rows.len(),
        7,
        0,
        &memory,
    );

    let eval_with = |fx: &GovernedPowerBenchWorld, input_rows: &[[u64; 4]]| -> Vec<(u64, u64)> {
        let (owner, p) = bootstrap_bench_owner((*fx.target_world).clone(), &memory);
        let staged = {
            let before = owner.roots().clone();
            let mut sink = p.clone();
            let mut q = bench_quota();
            let mut ctx = ControlPageContext::new(
                &memory,
                &mut q,
                bench_cbor_work(),
                32_000_000,
                bench_no_stop,
            )
            .unwrap();
            let mut tx = ExecutionTransaction::begin(
                bench_parent(before),
                [8; 32],
                &p,
                &memory,
                bench_tx_limits(),
            )
            .unwrap();
            let control = IndexedCommandControl::new(
                &mut tx,
                &p,
                &mut sink,
                &mut ctx,
                16_384,
                BENCH_MAX_OWNED,
            )
            .unwrap();
            let stop = AtomicBool::new(false);
            let mut worker = bench_raw_worker(sealed_worker, &stop);
            let mut domain = PowerBenchDomain::new(input_rows.to_vec());
            let _ = TickFrame::begin_before_fifo_with_rule_binding(
                &owner,
                &control,
                &fx.binding,
                &bench_prologue_budget(),
                &mut domain,
                &mut worker,
                &stop,
                BENCH_MAX_OWNED,
            )
            .unwrap();
            domain.staged_rows
        };
        p.clear_ephemeral();
        staged
    };

    let out_b256 = eval_with(&fx_b256, &rows);
    let out_b7 = eval_with(&fx_b7, &rows);
    assert_eq!(out_b256, out_b7, "batch boundary must not alter outputs");

    let out_shuffled = eval_with(&fx_b7, &shuffled);
    for (shuffled_pos, &orig_idx) in perm.iter().enumerate() {
        assert_eq!(
            out_shuffled[shuffled_pos], out_b256[orig_idx],
            "row algorithm must not depend on neighbor rows"
        );
    }
}

#[test]
#[cfg(all(test, feature = "test_tier_full"))]
fn smoke_rule_plan_bench_verifies_four_mode_parity_and_json_schema() {
    use super::{RULE_PLAN_BENCH_SCHEMA_V1, RulePlanBenchRunConfig};
    use crate::world::paged_actions::raw_command_worker_tests::{binary, install};

    let _heavy_guard = super::super::rule_plan::tests::lock_rule_plan_heavy_test();
    let (file, len) = binary();
    let memory = MemoryBudget::new(len + (64 << 20), 0).unwrap();
    let installed = install(file, len, &memory);
    let out_path = std::env::temp_dir().join(format!(
        "oasis7_rule_plan_bench_smoke_{}.json",
        std::process::id()
    ));
    super::run_full_tick_rule_plan_benchmark_to_json(
        &installed.file,
        &"ab".repeat(32),
        "rustc 1.96.0-smoke",
        &out_path,
        RulePlanBenchRunConfig {
            batch_rows: 2,
            steady_ticks_matrix: 1,
            long_steady_ticks: 2,
            parallel_max_in_flight: 4,
            row_scales: &[0, 1, 3],
        },
    )
    .expect("smoke benchmark");
    let raw = std::fs::read_to_string(&out_path).expect("read smoke JSON");
    let _ = std::fs::remove_file(&out_path);
    let parsed: serde_json::Value = serde_json::from_str(&raw).expect("valid JSON");
    assert_eq!(parsed["schema"], RULE_PLAN_BENCH_SCHEMA_V1);
    let arr = parsed["scenarios"].as_array().unwrap();
    assert!(arr.len() >= 20);
    assert_eq!(arr[0]["state_progression"], "fixed_snapshot_shadow_tick");
    for scenario in arr {
        let ticks = scenario["worker_ticks"].as_array().unwrap();
        assert_eq!(
            ticks.len(),
            scenario["samples_ns"].as_array().unwrap().len()
        );
        for (key, total) in [
            ("calls", "worker_calls"),
            ("spawns", "worker_spawns"),
            ("request_bytes", "request_wire_bytes"),
            ("response_bytes", "response_wire_bytes"),
        ] {
            assert_eq!(
                ticks.iter().map(|t| t[key].as_u64().unwrap()).sum::<u64>(),
                scenario[total].as_u64().unwrap()
            );
        }
        if scenario["row_count"] == 0 {
            for tick in ticks {
                assert_eq!(tick["prepare_ns"], 0);
                assert_eq!(tick["wait_and_verify_ns"], 0);
            }
        }
    }
    for scenario in arr {
        let factory = scenario["workload_shape"]
            .as_str()
            .unwrap()
            .starts_with("factory_wear_");
        if !factory {
            assert!(scenario.get("host_ticks").is_none());
            continue;
        }
        let host = scenario["host_ticks"].as_array().unwrap();
        let worker = scenario["worker_ticks"].as_array().unwrap();
        assert_eq!(host.len(), worker.len());
        for (h, w) in host.iter().zip(worker) {
            assert_eq!(h["batches"], w["calls"]);
            assert_eq!(
                h["sampled_work_calls"].as_u64().unwrap(),
                h["preparation_work_calls"].as_u64().unwrap() / 1021
            );
            if w["calls"] == 0 {
                assert_eq!(h["prepare_call_ns"], 0);
                assert_eq!(h["preparation_work_calls"], 0);
            } else {
                assert!(h["prepare_call_ns"].as_u64().unwrap() > 0);
                assert!(
                    h["canonical_request_bytes"].as_u64().unwrap()
                        > h["artifact_bytes"].as_u64().unwrap()
                );
                assert!(h["preparation_work_calls"].as_u64().unwrap() > 0);
            }
        }
    }
    let last = arr.last().unwrap();
    for tick in last["worker_ticks"].as_array().unwrap() {
        assert!(tick["spawns"].as_u64().unwrap() >= 2);
        assert!(tick["prepare_ns"].as_u64().unwrap() > 0);
        assert!(tick["wait_and_verify_ns"].as_u64().unwrap() > 0);
    }
    assert_eq!(last["state_progression"], "advancing_committed_state");
    assert_eq!(last["pending_fifo_backlog_after"], 0);
    let progress = &last["wear_progress"];
    assert_eq!(progress["route"], "paged_governed");
    assert_eq!(progress["requested_ticks"], 2);
    assert_eq!(progress["active_rows"], serde_json::json!([3, 3]));
    assert_eq!(
        progress["last_tick"].as_u64().unwrap() - progress["first_tick"].as_u64().unwrap(),
        2
    );
    assert_eq!(
        progress["last_height"].as_u64().unwrap() - progress["first_height"].as_u64().unwrap(),
        4
    );
    assert_eq!(
        arr[arr.len() - 2]["wear_progress"]["route"],
        "native_shadow"
    );
    for i in 0..2_usize {
        assert!(
            progress["end_to_end_ns"][i].as_u64().unwrap()
                >= last["samples_ns"][i].as_u64().unwrap()
        );
    }
}
