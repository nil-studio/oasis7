use super::*;

fn sample_env() -> RulePlanBenchEnvironmentV1 {
    RulePlanBenchEnvironmentV1 {
        os: "linux".into(),
        arch: "x86_64".into(),
        rustc_version: "rustc 1.96.0".into(),
        profile: "release".into(),
        cpu_logical_cores: 4,
        worker_sha256: "aa".repeat(32),
        artifact_digests: BTreeMap::from([("node_a".into(), "bb".repeat(32))]),
    }
}

fn sample_rss(parent_hwm_kib: u64, child_kib: u64) -> RulePlanBenchRssSampleV1 {
    RulePlanBenchRssSampleV1 {
        parent_vm_rss_kib: parent_hwm_kib / 2,
        parent_vm_hwm_kib: parent_hwm_kib,
        waited_child_max_rss_kib: child_kib,
        cgroup_memory_peak_bytes: None,
        exact_tree_peak: false,
    }
}

#[test]
fn summarize_evaluates_thresholds_and_requires_advancing_wasm_10k_for_release_approval() {
    let samples_native_10k: Vec<u64> = (1..=100).map(|i| i * 20_000).collect();
    let samples_wasm_10k: Vec<u64> = (1..=100).map(|i| i * 50_000 + 35_000_000).collect();
    let samples_native_64: Vec<u64> = (1..=100).map(|i| i * 10_000).collect();
    let samples_serial: Vec<u64> = (1..=100).map(|i| i * 100_000 + 8_000_000).collect();
    let ckpts = vec![
        40_000, 41_000, 42_000, 42_500, 43_000, 43_200, 43_400, 43_500, 43_600, 43_800,
    ];
    let mut report = RulePlanFullTickBenchmarkReportV1 {
        schema: RULE_PLAN_BENCH_SCHEMA_V1.into(),
        environment: sample_env(),
        scenarios: vec![
            RulePlanBenchScenarioInputV1 {
                worker_ticks: None,
                wear_progress: None,
                scenario_id: "steady_10k_native".into(),
                workload_shape: "diamond_4".into(),
                mode: "native_v0".into(),
                state_progression: STATE_PROGRESSION_FIXED_SNAPSHOT_SHADOW_TICK.into(),
                row_count: 256,
                batch_rows: 256,
                group_count: 1,
                node_count: 0,
                subscriber_fanout: 1,
                cold_start_ns: 1_500_000,
                steady_state_ticks: 10_000,
                samples_ns: samples_native_10k,
                total_wall_ns: 20_000_000_000,
                pending_fifo_backlog_before: 1,
                pending_fifo_backlog_after: 0,
                worker_calls: 0,
                worker_spawns: 0,
                parallel_worker_spawns: 0,
                request_wire_bytes: 0,
                response_wire_bytes: 0,
                fuel_used_total: 0,
                state_root_after: "r0".into(),
                rss: sample_rss(64_000, 0),
                rss_checkpoints_1000_kib: ckpts.clone(),
            },
            RulePlanBenchScenarioInputV1 {
                worker_ticks: None,
                wear_progress: None,
                scenario_id: "steady_10k_wasm_1mod".into(),
                workload_shape: "diamond_4".into(),
                mode: "wasm_synonymous_1mod".into(),
                state_progression: STATE_PROGRESSION_FIXED_SNAPSHOT_SHADOW_TICK.into(),
                row_count: 256,
                batch_rows: 256,
                group_count: 1,
                node_count: 1,
                subscriber_fanout: 1,
                cold_start_ns: 45_000_000,
                steady_state_ticks: 10_000,
                samples_ns: samples_wasm_10k,
                total_wall_ns: 400_000_000_000,
                pending_fifo_backlog_before: 1,
                pending_fifo_backlog_after: 0,
                worker_calls: 10_000,
                worker_spawns: 10_000,
                parallel_worker_spawns: 0,
                request_wire_bytes: 20_000_000,
                response_wire_bytes: 2_500_000,
                fuel_used_total: 50_000_000,
                state_root_after: "r0".into(),
                rss: sample_rss(70_000, 29_000),
                rss_checkpoints_1000_kib: ckpts,
            },
            RulePlanBenchScenarioInputV1 {
                worker_ticks: None,
                wear_progress: None,
                scenario_id: "batch_256_native".into(),
                workload_shape: "diamond_4".into(),
                mode: "native_v0".into(),
                state_progression: STATE_PROGRESSION_FIXED_SNAPSHOT_SHADOW_TICK.into(),
                row_count: 256,
                batch_rows: 256,
                group_count: 1,
                node_count: 0,
                subscriber_fanout: 1,
                cold_start_ns: 1_200_000,
                steady_state_ticks: 64,
                samples_ns: samples_native_64,
                total_wall_ns: 500_000_000,
                pending_fifo_backlog_before: 1,
                pending_fifo_backlog_after: 0,
                worker_calls: 0,
                worker_spawns: 0,
                parallel_worker_spawns: 0,
                request_wire_bytes: 0,
                response_wire_bytes: 0,
                fuel_used_total: 0,
                state_root_after: "r0".into(),
                rss: sample_rss(60_000, 0),
                rss_checkpoints_1000_kib: Vec::new(),
            },
            RulePlanBenchScenarioInputV1 {
                worker_ticks: None,
                wear_progress: None,
                scenario_id: "batch_256_serial_4".into(),
                workload_shape: "diamond_4".into(),
                mode: "serial_4_wasm".into(),
                state_progression: STATE_PROGRESSION_FIXED_SNAPSHOT_SHADOW_TICK.into(),
                row_count: 256,
                batch_rows: 256,
                group_count: 1,
                node_count: 4,
                subscriber_fanout: 1,
                cold_start_ns: 42_000_000,
                steady_state_ticks: 64,
                samples_ns: samples_serial,
                total_wall_ns: 1_000_000_000,
                pending_fifo_backlog_before: 1,
                pending_fifo_backlog_after: 0,
                worker_calls: 256,
                worker_spawns: 256,
                parallel_worker_spawns: 0,
                request_wire_bytes: 512_000,
                response_wire_bytes: 64_000,
                fuel_used_total: 1_280_000,
                state_root_after: "r0".into(),
                rss: sample_rss(72_000, 15_200),
                rss_checkpoints_1000_kib: Vec::new(),
            },
        ],
    };

    // Fixed-snapshot-only report passes per-scenario thresholds and 10k RSS check,
    // but must NOT set steady_state_10000_tick_verified or approve production cutover
    // until advancing_committed_state (>= 64 ticks) is also verified!
    let summary = summarize_rule_plan_benchmark(&report).expect("valid summary");
    assert!(summary.all_release_thresholds_satisfied);
    assert!(!summary.steady_state_10000_tick_verified);
    assert!(!summary.advancing_committed_state_verified);
    assert!(!summary.production_threshold_approved);
    assert!(summary.fixed_snapshot_10000_tick_rss_verified);

    let serial = &summary.scenarios[3];
    assert_eq!(serial.p95_ms, 17.5);
    assert_eq!(serial.native_p95_delta_ms, Some(16.55));
    assert!(serial.within_release_threshold);

    // Once the advancing_committed_state WASM pair is also present, approval succeeds!
    report.scenarios[0].state_progression = STATE_PROGRESSION_ADVANCING_COMMITTED_STATE.into();
    report.scenarios[1].state_progression = STATE_PROGRESSION_ADVANCING_COMMITTED_STATE.into();
    let approved = summarize_rule_plan_benchmark(&report).expect("approved summary");
    assert!(approved.steady_state_10000_tick_verified);
    assert!(!approved.factory_wear_10000_pair_complete);
    assert!(approved.advancing_committed_state_verified);
    assert_eq!(approved.steady_state_10000_tick_scenario_count, 2);
    assert_eq!(approved.advancing_committed_state_scenario_count, 2);
    assert!(approved.all_release_thresholds_satisfied);
    assert!(approved.production_threshold_approved);

    let md = render_rule_plan_summary_markdown(&approved);
    assert!(md.contains("production_threshold_approved = true"));
    assert!(md.contains("all_release_thresholds_satisfied = true"));

    // Debug profile fails closed (`production_threshold_approved = false`).
    let mut debug_report = report.clone();
    debug_report.environment.profile = "debug".into();
    assert!(
        !summarize_rule_plan_benchmark(&debug_report)
            .unwrap()
            .production_threshold_approved
    );

    // Checkpoint 3..10 drift > 16 MiB fails closed.
    let mut drift_report = report.clone();
    drift_report.scenarios[1].rss_checkpoints_1000_kib[9] = drift_report.scenarios[1]
        .rss_checkpoints_1000_kib[2]
        + STEADY_STATE_CHECKPOINT_DRIFT_KIB_8604
        + 1;
    let drift_summary = summarize_rule_plan_benchmark(&drift_report).unwrap();
    assert!(!drift_summary.all_release_thresholds_satisfied);
    assert!(!drift_summary.production_threshold_approved);

    // Non-zero backlog fails closed (`production_threshold_approved = false`).
    report.scenarios[1].pending_fifo_backlog_after = 1;
    let failed_backlog = summarize_rule_plan_benchmark(&report).unwrap();
    assert!(!failed_backlog.all_release_thresholds_satisfied);
    assert!(!failed_backlog.production_threshold_approved);
}

fn wear_report(ticks: usize) -> RulePlanFullTickBenchmarkReportV1 {
    let scenarios = [false, true].map(|wasm| {
        let mode = if wasm {
            "wasm_synonymous_1mod"
        } else {
            "native_v0"
        };
        RulePlanBenchScenarioInputV1 {
            scenario_id: mode.into(),
            workload_shape: "factory_wear_v1_f8_candidate".into(),
            mode: mode.into(),
            state_progression: STATE_PROGRESSION_ADVANCING_COMMITTED_STATE.into(),
            row_count: 256,
            batch_rows: 256,
            group_count: 1,
            node_count: u32::from(wasm),
            subscriber_fanout: 0,
            cold_start_ns: 1,
            steady_state_ticks: ticks as u64,
            samples_ns: vec![1_000_000; ticks],
            total_wall_ns: ticks as u64 * 3_000_000,
            pending_fifo_backlog_before: 1,
            pending_fifo_backlog_after: 0,
            worker_calls: if wasm { ticks as u64 } else { 0 },
            worker_spawns: 0,
            parallel_worker_spawns: 0,
            request_wire_bytes: 0,
            response_wire_bytes: 0,
            fuel_used_total: 0,
            state_root_after: "root".into(),
            rss: sample_rss(10_000, 0),
            rss_checkpoints_1000_kib: vec![10_000; ticks / 1000],
            worker_ticks: None,
            wear_progress: Some(WearProgress {
                route: if wasm {
                    "paged_governed"
                } else {
                    "native_shadow"
                }
                .into(),
                requested_ticks: ticks as u64,
                first_height: 1,
                last_height: 1 + ticks as u64 * 2,
                first_tick: 11,
                last_tick: 11 + ticks as u64,
                active_rows: vec![8; ticks],
                submit_ns: vec![100_000; ticks],
                gc_ns: vec![0; ticks],
                end_to_end_ns: vec![2_000_000; ticks],
            }),
        }
    });
    RulePlanFullTickBenchmarkReportV1 {
        schema: RULE_PLAN_BENCH_SCHEMA_V1.into(),
        environment: sample_env(),
        scenarios: scenarios.into(),
    }
}

#[test]
fn worker_ticks_preserve_empty_batches_and_overlapping_intervals() {
    let mut r = wear_report(2);
    let summarize =
        |r: &RulePlanFullTickBenchmarkReportV1| summarize_rule_plan_benchmark(r).unwrap();
    assert!(summarize(&r).scenarios[1].worker_stages.is_none());
    r.scenarios[0].worker_ticks = Some(vec![WorkerTick::default(); 2]);
    let w = &mut r.scenarios[1];
    w.worker_spawns = 4;
    w.parallel_worker_spawns = 4;
    w.worker_calls = 4;
    w.request_wire_bytes = 120;
    w.response_wire_bytes = 40;
    w.worker_ticks = Some(
        [1, 2]
            .map(|i| WorkerTick {
                calls: 2,
                spawns: 2,
                request_bytes: 60,
                response_bytes: 20,
                prepare_ns: i * 100_000,
                wait_and_verify_ns: i * 900_000,
            })
            .into(),
    );
    let summary = summarize(&r);
    let stage = |i: usize| summary.scenarios[i].worker_stages.as_ref().unwrap();
    assert_eq!(stage(0).request_bytes_per_spawn, None);
    assert_eq!(stage(1).request_bytes_per_spawn, Some(30.0));
    assert_eq!(stage(1).spawns_per_tick, 2.0);
    assert_eq!(stage(1).prepare_p95_ms, 0.2);
    assert_eq!(stage(1).wait_and_verify_p95_ms, 1.8);
    assert!(render_rule_plan_summary_markdown(&summary).contains("30.0 | 0.200 | 1.800"));
    for mutation in 0..4 {
        let mut bad = r.clone();
        let ticks = bad.scenarios[1].worker_ticks.as_mut().unwrap();
        match mutation {
            0 => ticks.truncate(1),
            1 => ticks[0].request_bytes += 1,
            2 => ticks[1].spawns = u64::MAX,
            _ => bad.scenarios[0].worker_ticks.as_mut().unwrap()[0].prepare_ns = 1,
        }
        assert!(summarize_rule_plan_benchmark(&bad).is_err());
    }
}

#[test]
fn wear_requires_matched_advancing_arms_and_checkpoints() {
    let complete = |r: &RulePlanFullTickBenchmarkReportV1| {
        summarize_rule_plan_benchmark(r)
            .unwrap()
            .factory_wear_10000_pair_complete
    };
    assert!(!complete(&wear_report(257)));
    let mut r = wear_report(10_000);
    assert!(complete(&r));
    let summary = summarize_rule_plan_benchmark(&r).unwrap();
    assert_eq!(summary.scenarios[1].end_to_end_ms, Some([2.0; 3]));
    assert!(
        render_rule_plan_summary_markdown(&summary)
            .contains("factory_wear_10000_pair_complete = true")
    );
    r.scenarios[0].state_root_after = "different".into();
    assert!(!complete(&r));
    r.scenarios[0].state_root_after = "root".into();
    r.scenarios[1].rss_checkpoints_1000_kib.pop();
    assert!(!complete(&r));
    r.scenarios.pop();
    assert!(!complete(&r));
}

#[test]
fn wear_rejects_silent_caps_inactive_load_and_mismatched_clocks() {
    for case in 0..8 {
        let mut report = wear_report(257);
        let s = &mut report.scenarios[1];
        let p = s.wear_progress.as_mut().unwrap();
        match case {
            0 => p.requested_ticks = 10_000,
            1 => p.last_height -= 1,
            2 => p.last_tick -= 1,
            3 => p.active_rows[256] = 0,
            4 => p.end_to_end_ns.truncate(256),
            5 => s.samples_ns.truncate(256),
            6 => s.state_progression = STATE_PROGRESSION_FIXED_SNAPSHOT_SHADOW_TICK.into(),
            _ => p.route = "bench".into(),
        }
        assert!(
            summarize_rule_plan_benchmark(&report).is_err(),
            "case {case}"
        );
    }
}
