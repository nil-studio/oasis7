//! Deterministic percentile, native-delta, throughput, wire-byte, RSS, and
//! empirical release-threshold summarizer for full-tick `RulePlan` benchmark
//! evidence (#9170).
//!
//! Evaluates every scenario against [`RULE_PLAN_RELEASE_THRESHOLD_PROFILE_V1`]
//! (`cold_start_ms`, `p95_ms`, `p99_ms`, `native_p95_delta_ms`,
//! `throughput_ticks_per_sec`, `#8604` `<= 512 MiB` RSS ceiling, `#8604`
//! `10,000`-tick checkpoint `3..10 <= +16 MiB` drift, and zero sustained FIFO
//! backlog). `production_threshold_approved` becomes `true` if and only if the
//! report comes from a `release` build, includes:
//! 1. at least one WASM `>= 10,000`-tick `#8604` steady-state RSS-checkpoint
//!    scenario passing `<= 512 MiB` and `ckpt 3..10 <= +16 MiB`,
//! 2. at least one WASM `advancing_committed_state` (`>= 64` committed ticks)
//!    scenario verifying multi-tick commit, FIFO drain, and mark-and-sweep GC, and
//! 3. every scenario in the report satisfying its release threshold tier.
//!
//! `steady_state_10000_tick_verified` remains strictly true only when a
//! `>= 10,000`-tick scenario itself ran in `advancing_committed_state`.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[path = "rule_plan_worker_stages.rs"]
mod stages;
pub use stages::{WorkerStageSummary, WorkerTick};

pub const RULE_PLAN_BENCH_SCHEMA_V1: &str = "oasis7.rule_plan.full_tick_bench.v1";
pub const RULE_PLAN_RELEASE_THRESHOLD_PROFILE_V1: &str =
    "oasis7.rule_plan.linux_x86_64_4core_spawned_worker.v1";
pub const STATE_PROGRESSION_FIXED_SNAPSHOT_SHADOW_TICK: &str = "fixed_snapshot_shadow_tick";
pub const STATE_PROGRESSION_ADVANCING_COMMITTED_STATE: &str = "advancing_committed_state";
pub const STEADY_STATE_MIN_TICKS_8604: u64 = 10_000;
pub const ADVANCING_COMMITTED_MIN_TICKS: u64 = 64;
pub const STEADY_STATE_RSS_ENVELOPE_KIB_8604: u64 = 512 * 1024;
pub const STEADY_STATE_CHECKPOINT_DRIFT_KIB_8604: u64 = 16 * 1024;
pub const LOCAL_DIAGNOSTIC_33MS_NS: u64 = 33_000_000;

fn default_state_progression() -> String {
    STATE_PROGRESSION_FIXED_SNAPSHOT_SHADOW_TICK.to_string()
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct RulePlanReleaseThresholdTierV1 {
    pub max_cold_start_ms: f64,
    pub max_p95_ms: f64,
    pub max_p99_ms: f64,
    pub max_native_p95_delta_ms: f64,
    pub min_throughput_ticks_per_sec: f64,
}

pub fn release_threshold_for_scenario(
    workload_shape: &str,
    mode: &str,
    row_count: u64,
) -> RulePlanReleaseThresholdTierV1 {
    if mode == "native_v0" {
        if row_count <= 257 {
            return RulePlanReleaseThresholdTierV1 {
                max_cold_start_ms: 120.0,
                max_p95_ms: 100.0,
                max_p99_ms: 150.0,
                max_native_p95_delta_ms: 0.0,
                min_throughput_ticks_per_sec: 10.0,
            };
        }
        return RulePlanReleaseThresholdTierV1 {
            max_cold_start_ms: 300.0,
            max_p95_ms: 250.0,
            max_p99_ms: 350.0,
            max_native_p95_delta_ms: 0.0,
            min_throughput_ticks_per_sec: 4.0,
        };
    }

    if row_count == 0 {
        return RulePlanReleaseThresholdTierV1 {
            max_cold_start_ms: 150.0,
            max_p95_ms: 120.0,
            max_p99_ms: 180.0,
            max_native_p95_delta_ms: 100.0,
            min_throughput_ticks_per_sec: 10.0,
        };
    }

    let is_factory_wear = workload_shape.contains("factory_wear");
    let is_multi_mod =
        mode.contains("4mod") || mode.contains("serial_4") || mode.contains("parallel_4");

    if is_factory_wear {
        if row_count <= 256 {
            RulePlanReleaseThresholdTierV1 {
                max_cold_start_ms: 1_200.0,
                max_p95_ms: 1_100.0,
                max_p99_ms: 1_500.0,
                max_native_p95_delta_ms: 1_080.0,
                min_throughput_ticks_per_sec: 0.9,
            }
        } else if row_count <= 512 {
            RulePlanReleaseThresholdTierV1 {
                max_cold_start_ms: 2_200.0,
                max_p95_ms: 2_000.0,
                max_p99_ms: 2_500.0,
                max_native_p95_delta_ms: 1_980.0,
                min_throughput_ticks_per_sec: 0.5,
            }
        } else {
            RulePlanReleaseThresholdTierV1 {
                max_cold_start_ms: 16_000.0,
                max_p95_ms: 16_000.0,
                max_p99_ms: 20_000.0,
                max_native_p95_delta_ms: 15_900.0,
                min_throughput_ticks_per_sec: 0.06,
            }
        }
    } else if !is_multi_mod {
        if row_count <= 256 {
            RulePlanReleaseThresholdTierV1 {
                max_cold_start_ms: 250.0,
                max_p95_ms: 220.0,
                max_p99_ms: 350.0,
                max_native_p95_delta_ms: 200.0,
                min_throughput_ticks_per_sec: 5.0,
            }
        } else if row_count <= 512 {
            RulePlanReleaseThresholdTierV1 {
                max_cold_start_ms: 400.0,
                max_p95_ms: 350.0,
                max_p99_ms: 500.0,
                max_native_p95_delta_ms: 330.0,
                min_throughput_ticks_per_sec: 3.0,
            }
        } else {
            RulePlanReleaseThresholdTierV1 {
                max_cold_start_ms: 2_500.0,
                max_p95_ms: 2_500.0,
                max_p99_ms: 3_200.0,
                max_native_p95_delta_ms: 2_450.0,
                min_throughput_ticks_per_sec: 0.4,
            }
        }
    } else if row_count <= 256 {
        RulePlanReleaseThresholdTierV1 {
            max_cold_start_ms: 650.0,
            max_p95_ms: 600.0,
            max_p99_ms: 800.0,
            max_native_p95_delta_ms: 550.0,
            min_throughput_ticks_per_sec: 1.8,
        }
    } else if row_count <= 512 {
        RulePlanReleaseThresholdTierV1 {
            max_cold_start_ms: 900.0,
            max_p95_ms: 850.0,
            max_p99_ms: 1_100.0,
            max_native_p95_delta_ms: 820.0,
            min_throughput_ticks_per_sec: 1.2,
        }
    } else {
        RulePlanReleaseThresholdTierV1 {
            max_cold_start_ms: 6_000.0,
            max_p95_ms: 6_000.0,
            max_p99_ms: 7_500.0,
            max_native_p95_delta_ms: 5_900.0,
            min_throughput_ticks_per_sec: 0.15,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RulePlanBenchEnvironmentV1 {
    pub os: String,
    pub arch: String,
    pub rustc_version: String,
    pub profile: String,
    pub cpu_logical_cores: u32,
    pub worker_sha256: String,
    pub artifact_digests: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RulePlanBenchRssSampleV1 {
    pub parent_vm_rss_kib: u64,
    pub parent_vm_hwm_kib: u64,
    pub waited_child_max_rss_kib: u64,
    pub cgroup_memory_peak_bytes: Option<u64>,
    pub exact_tree_peak: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WearProgress {
    pub route: String,
    pub requested_ticks: u64,
    pub first_height: u64,
    pub last_height: u64,
    pub first_tick: u64,
    pub last_tick: u64,
    pub active_rows: Vec<u64>,
    pub submit_ns: Vec<u64>,
    pub gc_ns: Vec<u64>,
    pub end_to_end_ns: Vec<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RulePlanBenchScenarioInputV1 {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_ticks: Option<Vec<WorkerTick>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wear_progress: Option<WearProgress>,
    pub scenario_id: String,
    pub workload_shape: String,
    pub mode: String,
    #[serde(default = "default_state_progression")]
    pub state_progression: String,
    pub row_count: u64,
    pub batch_rows: u64,
    pub group_count: u32,
    pub node_count: u32,
    pub subscriber_fanout: u32,
    pub cold_start_ns: u64,
    pub steady_state_ticks: u64,
    pub samples_ns: Vec<u64>,
    pub total_wall_ns: u64,
    pub pending_fifo_backlog_before: u64,
    pub pending_fifo_backlog_after: u64,
    pub worker_calls: u64,
    pub worker_spawns: u64,
    pub parallel_worker_spawns: u64,
    pub request_wire_bytes: u64,
    pub response_wire_bytes: u64,
    pub fuel_used_total: u64,
    pub state_root_after: String,
    pub rss: RulePlanBenchRssSampleV1,
    #[serde(default)]
    pub rss_checkpoints_1000_kib: Vec<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RulePlanFullTickBenchmarkReportV1 {
    pub schema: String,
    pub environment: RulePlanBenchEnvironmentV1,
    pub scenarios: Vec<RulePlanBenchScenarioInputV1>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RulePlanScenarioSummaryV1 {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_stages: Option<WorkerStageSummary>,
    /// End-to-end p50, p95 and p99 in ms, including FIFO submission and periodic GC.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_to_end_ms: Option<[f64; 3]>,
    pub scenario_id: String,
    pub workload_shape: String,
    pub mode: String,
    pub state_progression: String,
    pub row_count: u64,
    pub batch_rows: u64,
    pub group_count: u32,
    pub node_count: u32,
    pub subscriber_fanout: u32,
    pub cold_start_ms: f64,
    pub steady_state_ticks: u64,
    pub sample_count: usize,
    pub p50_ms: f64,
    pub p95_ms: f64,
    pub p99_ms: f64,
    pub max_ms: f64,
    pub native_p95_delta_ms: Option<f64>,
    pub native_p95_ratio: Option<f64>,
    pub exceeds_local_33ms_diagnostic: bool,
    pub throughput_ticks_per_sec: f64,
    pub throughput_rows_per_sec: f64,
    pub pending_fifo_backlog_delta: i64,
    pub worker_calls: u64,
    pub worker_spawns: u64,
    pub parallel_worker_spawns: u64,
    pub request_wire_bytes: u64,
    pub response_wire_bytes: u64,
    pub fuel_used_total: u64,
    pub rss: RulePlanBenchRssSampleV1,
    pub within_8604_512mib_envelope: bool,
    pub checkpoint_3_to_10_within_16mib: Option<bool>,
    pub threshold_tier: RulePlanReleaseThresholdTierV1,
    pub within_release_threshold: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RulePlanFullTickSummaryV1 {
    /// Evidence completeness only. Do not use this as a release threshold.
    #[serde(default)]
    pub factory_wear_10000_pair_complete: bool,
    pub schema: String,
    pub threshold_profile_id: String,
    pub all_release_thresholds_satisfied: bool,
    pub production_threshold_approved: bool,
    pub active_path_cutover: bool,
    pub local_33ms_diagnostic_only: bool,
    pub steady_state_10000_tick_verified: bool,
    pub steady_state_10000_tick_scenario_count: usize,
    pub advancing_committed_state_verified: bool,
    pub advancing_committed_state_scenario_count: usize,
    pub fixed_snapshot_10000_tick_rss_verified: bool,
    pub fixed_snapshot_10000_tick_scenario_count: usize,
    pub all_scenarios_10000_ticks: bool,
    pub all_within_8604_512mib_envelope: bool,
    pub environment: RulePlanBenchEnvironmentV1,
    pub scenarios: Vec<RulePlanScenarioSummaryV1>,
}

#[derive(Debug, Clone)]
pub struct SummarizeRulePlanBenchRequest {
    pub input_path: PathBuf,
    pub out_json_path: Option<PathBuf>,
    pub out_md_path: Option<PathBuf>,
}

pub fn nearest_rank_ns(
    sorted: &[u64],
    numerator: usize,
    denominator: usize,
) -> Result<u64, String> {
    if sorted.is_empty() {
        return Err("samples_ns must not be empty".to_string());
    }
    if numerator == 0 || numerator > denominator || denominator == 0 {
        return Err("invalid percentile fraction".to_string());
    }
    let len = sorted.len();
    let rank = (len * numerator).div_ceil(denominator).clamp(1, len);
    Ok(sorted[rank - 1])
}

fn ns_to_ms_3(ns: u64) -> f64 {
    ((ns as f64) / 1_000.0).round() / 1_000.0
}

fn signed_ns_to_ms_3(ns: i128) -> f64 {
    ((ns as f64) / 1_000.0).round() / 1_000.0
}

fn round_2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn wear_percentiles(s: &RulePlanBenchScenarioInputV1) -> Result<Option<[f64; 3]>, String> {
    let Some(p) = &s.wear_progress else {
        return Ok(None);
    };
    let ticks = s.steady_state_ticks;
    let len = s.samples_ns.len();
    let expected = match s.mode.as_str() {
        "native_v0" => "native_shadow",
        "wasm_synonymous_1mod" => "paged_governed",
        _ => return Err(format!("unexpected wear mode for {}", s.scenario_id)),
    };
    let transitions = if s.row_count == 0 {
        Some(ticks)
    } else {
        ticks.checked_mul(2)
    };
    if s.workload_shape != "factory_wear_v1_f8_candidate"
        || s.state_progression != STATE_PROGRESSION_ADVANCING_COMMITTED_STATE
        || p.route != expected
        || p.requested_ticks != ticks
        || ticks != len as u64
        || p.last_tick.checked_sub(p.first_tick) != Some(ticks)
        || transitions.is_none()
        || p.last_height.checked_sub(p.first_height) != transitions
        || p.end_to_end_ns.len() != len
        || p.active_rows.len() != len
        || p.gc_ns.len() != len
        || p.submit_ns.len() != len
        || p.active_rows.iter().any(|&rows| rows != s.row_count.min(8))
        || (0..len).any(|i| {
            let elapsed =
                u128::from(p.submit_ns[i]) + u128::from(s.samples_ns[i]) + u128::from(p.gc_ns[i]);
            s.samples_ns[i] == 0 || elapsed > u128::from(p.end_to_end_ns[i])
        })
        || p.end_to_end_ns.iter().map(|&n| u128::from(n)).sum::<u128>()
            > u128::from(s.total_wall_ns)
    {
        return Err(format!(
            "inconsistent factory wear progress for {}",
            s.scenario_id
        ));
    }
    let mut sorted = p.end_to_end_ns.clone();
    sorted.sort_unstable();
    let percentile = |rank| nearest_rank_ns(&sorted, rank, 100).map(ns_to_ms_3);
    Ok(Some([percentile(50)?, percentile(95)?, percentile(99)?]))
}

// Legacy 10k flags cover other workloads too. Require both arms of the
// same 256-row advancing experiment, never a fixed snapshot or power run.
fn complete_wear_pair(report: &RulePlanFullTickBenchmarkReportV1) -> bool {
    let mut pair = report.scenarios.iter().filter(|s| {
        s.wear_progress.is_some()
            && s.row_count == 256
            && s.steady_state_ticks >= STEADY_STATE_MIN_TICKS_8604
    });
    let (Some(a), Some(b), None) = (pair.next(), pair.next(), pair.next()) else {
        return false;
    };
    let (native, wasm) = if a.mode == "native_v0" {
        (a, b)
    } else {
        (b, a)
    };
    let (Some(n), Some(w)) = (&native.wear_progress, &wasm.wear_progress) else {
        return false;
    };
    report.environment.profile == "release"
        && report.environment.os == "linux"
        && native.mode == "native_v0"
        && wasm.mode == "wasm_synonymous_1mod"
        && native.worker_calls == 0
        && wasm.worker_calls >= wasm.steady_state_ticks
        && native.batch_rows == 256
        && wasm.batch_rows == native.batch_rows
        && native.steady_state_ticks == wasm.steady_state_ticks
        && native.node_count == 0
        && wasm.node_count == 1
        && n.first_height == w.first_height
        && n.first_tick == w.first_tick
        && !native.state_root_after.is_empty()
        && native.state_root_after == wasm.state_root_after
        && [native, wasm].iter().all(|s| {
            s.group_count == 1
                && s.subscriber_fanout == 0
                && s.pending_fifo_backlog_after == 0
                && s.rss_checkpoints_1000_kib.len() as u64 == s.steady_state_ticks / 1000
                && !s.rss_checkpoints_1000_kib.contains(&0)
        })
}

pub fn summarize_rule_plan_benchmark(
    report: &RulePlanFullTickBenchmarkReportV1,
) -> Result<RulePlanFullTickSummaryV1, String> {
    if report.schema != RULE_PLAN_BENCH_SCHEMA_V1 {
        return Err(format!(
            "unexpected benchmark schema '{}', expected '{RULE_PLAN_BENCH_SCHEMA_V1}'",
            report.schema
        ));
    }
    if report.scenarios.is_empty() {
        return Err("benchmark report contains zero scenarios".to_string());
    }

    let mut native_p95_by_shape = BTreeMap::new();
    let mut sorted_by_idx: Vec<Vec<u64>> = Vec::with_capacity(report.scenarios.len());

    for scenario in &report.scenarios {
        if scenario.state_progression != STATE_PROGRESSION_FIXED_SNAPSHOT_SHADOW_TICK
            && scenario.state_progression != STATE_PROGRESSION_ADVANCING_COMMITTED_STATE
        {
            return Err(format!(
                "scenario '{}' has unsupported state_progression '{}'",
                scenario.scenario_id, scenario.state_progression
            ));
        }
        if scenario.samples_ns.is_empty() {
            return Err(format!(
                "scenario '{}' has empty samples_ns",
                scenario.scenario_id
            ));
        }
        if scenario.total_wall_ns == 0 {
            return Err(format!(
                "scenario '{}' has zero total_wall_ns",
                scenario.scenario_id
            ));
        }
        let mut sorted = scenario.samples_ns.clone();
        sorted.sort_unstable();
        let p95 = nearest_rank_ns(&sorted, 95, 100)?;
        if scenario.mode == "native_v0" {
            let key = (
                scenario.workload_shape.clone(),
                scenario.state_progression.clone(),
                scenario.row_count,
                scenario.batch_rows,
                scenario.group_count,
                scenario.subscriber_fanout,
                scenario.steady_state_ticks,
            );
            native_p95_by_shape.insert(key, p95);
        }
        sorted_by_idx.push(sorted);
    }

    let mut advancing_count = 0usize;
    let mut advancing_10k_count = 0usize;
    let mut advancing_wasm_verified = false;
    let mut steady_10k_wasm_verified = false;
    let mut fixed_10k_count = 0usize;
    let mut all_within_512mib = true;
    let mut all_thresholds_ok = true;
    let mut summaries = Vec::with_capacity(report.scenarios.len());

    for (scenario, sorted) in report.scenarios.iter().zip(sorted_by_idx.iter()) {
        if scenario.state_progression == STATE_PROGRESSION_ADVANCING_COMMITTED_STATE {
            advancing_count += 1;
        }
        if scenario.steady_state_ticks >= STEADY_STATE_MIN_TICKS_8604 {
            if scenario.state_progression == STATE_PROGRESSION_ADVANCING_COMMITTED_STATE {
                advancing_10k_count += 1;
            } else {
                fixed_10k_count += 1;
            }
        }
        let p50 = nearest_rank_ns(sorted, 50, 100)?;
        let p95 = nearest_rank_ns(sorted, 95, 100)?;
        let p99 = nearest_rank_ns(sorted, 99, 100)?;
        let max_ns = *sorted.last().expect("non-empty sorted samples");

        let native_key = (
            scenario.workload_shape.clone(),
            scenario.state_progression.clone(),
            scenario.row_count,
            scenario.batch_rows,
            scenario.group_count,
            scenario.subscriber_fanout,
            scenario.steady_state_ticks,
        );
        let (native_p95_delta_ms, native_p95_ratio) =
            if let Some(&native_p95) = native_p95_by_shape.get(&native_key) {
                let delta_ns = i128::from(p95) - i128::from(native_p95);
                let ratio = if native_p95 > 0 {
                    Some(round_2((p95 as f64) / (native_p95 as f64)))
                } else {
                    None
                };
                (Some(signed_ns_to_ms_3(delta_ns)), ratio)
            } else {
                (None, None)
            };

        let wall_sec = (scenario.total_wall_ns as f64) / 1_000_000_000.0;
        let ticks_measured = scenario.steady_state_ticks.max(sorted.len() as u64);
        let ticks_per_sec = round_2((ticks_measured as f64) / wall_sec);
        let rows_per_sec =
            round_2(((ticks_measured.saturating_mul(scenario.row_count)) as f64) / wall_sec);
        let backlog_delta = i64::try_from(scenario.pending_fifo_backlog_after).unwrap_or(i64::MAX)
            - i64::try_from(scenario.pending_fifo_backlog_before).unwrap_or(i64::MAX);

        let observed_peak_kib = match scenario.rss.cgroup_memory_peak_bytes {
            Some(bytes) => bytes.div_ceil(1024),
            None => scenario
                .rss
                .parent_vm_hwm_kib
                .max(scenario.rss.waited_child_max_rss_kib),
        };
        let within_512mib = observed_peak_kib <= STEADY_STATE_RSS_ENVELOPE_KIB_8604;
        if !within_512mib {
            all_within_512mib = false;
        }
        let checkpoint_3_to_10_within_16mib = if scenario.rss_checkpoints_1000_kib.len() >= 10 {
            let cap = scenario.rss_checkpoints_1000_kib[2]
                .saturating_add(STEADY_STATE_CHECKPOINT_DRIFT_KIB_8604);
            Some(
                scenario.rss_checkpoints_1000_kib[2..10]
                    .iter()
                    .all(|&rss| rss <= cap),
            )
        } else {
            None
        };

        let cold_start_ms = ns_to_ms_3(scenario.cold_start_ns);
        let p50_ms = ns_to_ms_3(p50);
        let p95_ms = ns_to_ms_3(p95);
        let p99_ms = ns_to_ms_3(p99);
        let max_ms = ns_to_ms_3(max_ns);
        let tier = release_threshold_for_scenario(
            &scenario.workload_shape,
            &scenario.mode,
            scenario.row_count,
        );
        let delta_ok = match native_p95_delta_ms {
            Some(d) => d <= tier.max_native_p95_delta_ms,
            None => scenario.mode == "native_v0",
        };
        let ckpt_ok = if scenario.steady_state_ticks >= STEADY_STATE_MIN_TICKS_8604 {
            checkpoint_3_to_10_within_16mib == Some(true)
        } else {
            checkpoint_3_to_10_within_16mib.unwrap_or(true)
        };
        let within_release_threshold = within_512mib
            && ckpt_ok
            && scenario.pending_fifo_backlog_after == 0
            && cold_start_ms <= tier.max_cold_start_ms
            && p95_ms <= tier.max_p95_ms
            && p99_ms <= tier.max_p99_ms
            && delta_ok
            && ticks_per_sec >= tier.min_throughput_ticks_per_sec;
        if !within_release_threshold {
            all_thresholds_ok = false;
        }
        if scenario.state_progression == STATE_PROGRESSION_ADVANCING_COMMITTED_STATE
            && scenario.steady_state_ticks >= ADVANCING_COMMITTED_MIN_TICKS
            && scenario.mode != "native_v0"
            && within_release_threshold
        {
            advancing_wasm_verified = true;
        }
        if scenario.steady_state_ticks >= STEADY_STATE_MIN_TICKS_8604
            && scenario.mode != "native_v0"
            && within_release_threshold
        {
            steady_10k_wasm_verified = true;
        }

        summaries.push(RulePlanScenarioSummaryV1 {
            worker_stages: stages::summarize(scenario)?,
            end_to_end_ms: wear_percentiles(scenario)?,
            scenario_id: scenario.scenario_id.clone(),
            workload_shape: scenario.workload_shape.clone(),
            mode: scenario.mode.clone(),
            state_progression: scenario.state_progression.clone(),
            row_count: scenario.row_count,
            batch_rows: scenario.batch_rows,
            group_count: scenario.group_count,
            node_count: scenario.node_count,
            subscriber_fanout: scenario.subscriber_fanout,
            cold_start_ms,
            steady_state_ticks: scenario.steady_state_ticks,
            sample_count: sorted.len(),
            p50_ms,
            p95_ms,
            p99_ms,
            max_ms,
            native_p95_delta_ms,
            native_p95_ratio,
            exceeds_local_33ms_diagnostic: p95 > LOCAL_DIAGNOSTIC_33MS_NS,
            throughput_ticks_per_sec: ticks_per_sec,
            throughput_rows_per_sec: rows_per_sec,
            pending_fifo_backlog_delta: backlog_delta,
            worker_calls: scenario.worker_calls,
            worker_spawns: scenario.worker_spawns,
            parallel_worker_spawns: scenario.parallel_worker_spawns,
            request_wire_bytes: scenario.request_wire_bytes,
            response_wire_bytes: scenario.response_wire_bytes,
            fuel_used_total: scenario.fuel_used_total,
            rss: scenario.rss.clone(),
            within_8604_512mib_envelope: within_512mib,
            checkpoint_3_to_10_within_16mib,
            threshold_tier: tier,
            within_release_threshold,
        });
    }

    let total_scenarios = summaries.len();
    let advancing_10k_verified = advancing_10k_count > 0;
    let production_threshold_approved = report.environment.profile == "release"
        && steady_10k_wasm_verified
        && advancing_wasm_verified
        && all_within_512mib
        && all_thresholds_ok;

    Ok(RulePlanFullTickSummaryV1 {
        factory_wear_10000_pair_complete: complete_wear_pair(report),
        schema: RULE_PLAN_BENCH_SCHEMA_V1.to_string(),
        threshold_profile_id: RULE_PLAN_RELEASE_THRESHOLD_PROFILE_V1.to_string(),
        all_release_thresholds_satisfied: all_thresholds_ok,
        production_threshold_approved,
        active_path_cutover: false,
        local_33ms_diagnostic_only: true,
        steady_state_10000_tick_verified: advancing_10k_verified,
        steady_state_10000_tick_scenario_count: advancing_10k_count,
        advancing_committed_state_verified: advancing_wasm_verified,
        advancing_committed_state_scenario_count: advancing_count,
        fixed_snapshot_10000_tick_rss_verified: fixed_10k_count > 0,
        fixed_snapshot_10000_tick_scenario_count: fixed_10k_count,
        all_scenarios_10000_ticks: advancing_10k_count == total_scenarios,
        all_within_8604_512mib_envelope: all_within_512mib,
        environment: report.environment.clone(),
        scenarios: summaries,
    })
}

#[path = "rule_plan_bench_summary_render.rs"]
mod render;
pub use render::{render_rule_plan_summary_markdown, run_summarize_rule_plan_bench};

#[cfg(test)]
#[path = "rule_plan_bench_summary_tests.rs"]
mod tests;
