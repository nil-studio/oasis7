//! Deterministic percentile, native-delta, throughput, wire-byte, and RSS
//! summarizer for full-tick `RulePlan` benchmark evidence (#9170).
//!
//! Strictly facts-only (`production_threshold_approved = false`,
//! `active_path_cutover = false`, `local_33ms_diagnostic_only = true`): never
//! approves production activation thresholds or alters runtime behavior.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

pub const RULE_PLAN_BENCH_SCHEMA_V1: &str = "oasis7.rule_plan.full_tick_bench.v1";
pub const STATE_PROGRESSION_FIXED_SNAPSHOT_SHADOW_TICK: &str = "fixed_snapshot_shadow_tick";
pub const STATE_PROGRESSION_ADVANCING_COMMITTED_STATE: &str = "advancing_committed_state";
pub const STEADY_STATE_MIN_TICKS_8604: u64 = 10_000;
pub const STEADY_STATE_RSS_ENVELOPE_KIB_8604: u64 = 512 * 1024;
pub const STEADY_STATE_CHECKPOINT_DRIFT_KIB_8604: u64 = 16 * 1024;
pub const LOCAL_DIAGNOSTIC_33MS_NS: u64 = 33_000_000;

fn default_state_progression() -> String {
    STATE_PROGRESSION_FIXED_SNAPSHOT_SHADOW_TICK.to_string()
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
pub struct RulePlanBenchScenarioInputV1 {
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
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RulePlanFullTickSummaryV1 {
    pub schema: String,
    pub production_threshold_approved: bool,
    pub active_path_cutover: bool,
    pub local_33ms_diagnostic_only: bool,
    pub steady_state_10000_tick_verified: bool,
    pub steady_state_10000_tick_scenario_count: usize,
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

    let mut native_p95_by_shape: BTreeMap<(String, String, u64, u64, u32, u32, u64), u64> =
        BTreeMap::new();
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

    let mut advancing_10k_count = 0usize;
    let mut fixed_10k_count = 0usize;
    let mut all_within_512mib = true;
    let mut summaries = Vec::with_capacity(report.scenarios.len());

    for (scenario, sorted) in report.scenarios.iter().zip(sorted_by_idx.iter()) {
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

        summaries.push(RulePlanScenarioSummaryV1 {
            scenario_id: scenario.scenario_id.clone(),
            workload_shape: scenario.workload_shape.clone(),
            mode: scenario.mode.clone(),
            state_progression: scenario.state_progression.clone(),
            row_count: scenario.row_count,
            batch_rows: scenario.batch_rows,
            group_count: scenario.group_count,
            node_count: scenario.node_count,
            subscriber_fanout: scenario.subscriber_fanout,
            cold_start_ms: ns_to_ms_3(scenario.cold_start_ns),
            steady_state_ticks: scenario.steady_state_ticks,
            sample_count: sorted.len(),
            p50_ms: ns_to_ms_3(p50),
            p95_ms: ns_to_ms_3(p95),
            p99_ms: ns_to_ms_3(p99),
            max_ms: ns_to_ms_3(max_ns),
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
        });
    }

    let total_scenarios = summaries.len();
    Ok(RulePlanFullTickSummaryV1 {
        schema: RULE_PLAN_BENCH_SCHEMA_V1.to_string(),
        production_threshold_approved: false,
        active_path_cutover: false,
        local_33ms_diagnostic_only: true,
        steady_state_10000_tick_verified: advancing_10k_count > 0,
        steady_state_10000_tick_scenario_count: advancing_10k_count,
        fixed_snapshot_10000_tick_rss_verified: fixed_10k_count > 0,
        fixed_snapshot_10000_tick_scenario_count: fixed_10k_count,
        all_scenarios_10000_ticks: advancing_10k_count == total_scenarios,
        all_within_8604_512mib_envelope: all_within_512mib,
        environment: report.environment.clone(),
        scenarios: summaries,
    })
}

pub fn render_rule_plan_summary_markdown(summary: &RulePlanFullTickSummaryV1) -> String {
    let mut out = String::new();
    out.push_str("# Linux Full-Tick `RulePlan` Release Benchmark Summary (#9170)\n\n");
    out.push_str(&format!(
        "- Environment: `{}` `{}` | `{}` | profile `{}` | logical cores `{}`\n",
        summary.environment.os,
        summary.environment.arch,
        summary.environment.rustc_version,
        summary.environment.profile,
        summary.environment.cpu_logical_cores
    ));
    out.push_str(&format!(
        "- Worker SHA-256: `{}`\n",
        summary.environment.worker_sha256
    ));
    out.push_str(&format!(
        "- Governance & Cutover Posture: `production_threshold_approved = {}`, `active_path_cutover = {}`, `local_33ms_diagnostic_only = {}`\n",
        summary.production_threshold_approved,
        summary.active_path_cutover,
        summary.local_33ms_diagnostic_only
    ));
    out.push_str(&format!(
        "- `#8604` Committed Multi-Tick Steady-State Verification: `steady_state_10000_tick_verified = {}` (`{}/{}` advancing-state scenarios, `all_scenarios_10000_ticks = {}`)\n",
        summary.steady_state_10000_tick_verified,
        summary.steady_state_10000_tick_scenario_count,
        summary.scenarios.len(),
        summary.all_scenarios_10000_ticks,
    ));
    out.push_str(&format!(
        "- Fixed-Snapshot Shadow-Tick 10,000-Iteration RSS Envelope: `fixed_snapshot_10000_tick_rss_verified = {}` (`{}/{}` fixed-snapshot scenarios), `all_within_8604_512mib_envelope = {}`\n\n",
        summary.fixed_snapshot_10000_tick_rss_verified,
        summary.fixed_snapshot_10000_tick_scenario_count,
        summary.scenarios.len(),
        summary.all_within_8604_512mib_envelope
    ));

    out.push_str("## Full-Tick Latency, Native Delta & Throughput\n\n");
    out.push_str("| Scenario | Mode | State Progression | Rows | Batch | Fanout | Cold (ms) | p50 (ms) | p95 (ms) | p99 (ms) | Native p95 Delta (ms) | Ticks/s | Calls | Spawns (Par) | Req/Resp Bytes |\n");
    out.push_str("|---|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|\n");
    for s in &summary.scenarios {
        let delta_str = s
            .native_p95_delta_ms
            .map(|d| format!("{d:+.3}"))
            .unwrap_or_else(|| "n/a".to_string());
        out.push_str(&format!(
            "| `{}` | `{}` | `{}` | {} | {} | {} | {:.3} | {:.3} | {:.3} | {:.3} | {} | {:.2} | {} | {} ({}) | {}/{} |\n",
            s.scenario_id,
            s.mode,
            s.state_progression,
            s.row_count,
            s.batch_rows,
            s.subscriber_fanout,
            s.cold_start_ms,
            s.p50_ms,
            s.p95_ms,
            s.p99_ms,
            delta_str,
            s.throughput_ticks_per_sec,
            s.worker_calls,
            s.worker_spawns,
            s.parallel_worker_spawns,
            s.request_wire_bytes,
            s.response_wire_bytes,
        ));
    }

    out.push_str("\n## Process & Child RSS Observation (KiB)\n\n");
    out.push_str("| Scenario | State Progression | Ticks | Backlog Delta | Parent VmRSS | Parent VmHWM | Waited Child MaxRSS | Cgroup Peak (B) | Exact Tree Peak | `<= 512 MiB` (#8604) | Ckpt 3..10 `<= +16 MiB` |\n");
    out.push_str("|---|---|---:|---:|---:|---:|---:|---:|---|---|---|\n");
    for s in &summary.scenarios {
        let cg = s
            .rss
            .cgroup_memory_peak_bytes
            .map(|b| b.to_string())
            .unwrap_or_else(|| "none".to_string());
        let ckpt = s
            .checkpoint_3_to_10_within_16mib
            .map(|v| format!("`{v}`"))
            .unwrap_or_else(|| "n/a".to_string());
        out.push_str(&format!(
            "| `{}` | `{}` | {} | {} | {} | {} | {} | {} | `{}` | `{}` | {} |\n",
            s.scenario_id,
            s.state_progression,
            s.steady_state_ticks,
            s.pending_fifo_backlog_delta,
            s.rss.parent_vm_rss_kib,
            s.rss.parent_vm_hwm_kib,
            s.rss.waited_child_max_rss_kib,
            cg,
            s.rss.exact_tree_peak,
            s.within_8604_512mib_envelope,
            ckpt,
        ));
    }
    out.push_str("\n> Note: Under `Active-Path-Impact: None` (`state_progression = fixed_snapshot_shadow_tick`), each measured iteration evaluates a disposable shadow tick transaction over the fixed baseline snapshot (`pending_fifo_backlog_delta` reflects single-tick drain from the baseline queue rather than multi-tick committed state accumulation). Parent `VmHWM` and `getrusage(RUSAGE_CHILDREN)` `ru_maxrss` are independent high-water marks and are never summed (`exact_tree_peak = false` unless a dedicated cgroup `memory.peak` is present). `33 ms` is recorded strictly as a local diagnostic indicator; production thresholds and multi-tick committed steady-state verification require separate approval on the `Cutover` slice.\n");
    out
}

pub fn run_summarize_rule_plan_bench(
    request: &SummarizeRulePlanBenchRequest,
) -> Result<RulePlanFullTickSummaryV1, String> {
    let raw = fs::read_to_string(&request.input_path).map_err(|err| {
        format!(
            "read benchmark report {} failed: {err}",
            request.input_path.display()
        )
    })?;
    let report: RulePlanFullTickBenchmarkReportV1 = serde_json::from_str(&raw).map_err(|err| {
        format!(
            "parse benchmark report {} failed: {err}",
            request.input_path.display()
        )
    })?;
    let summary = summarize_rule_plan_benchmark(&report)?;
    if let Some(json_path) = &request.out_json_path {
        if let Some(parent) = Path::new(json_path).parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent).map_err(|e| format!("create dir failed: {e}"))?;
        }
        let encoded = serde_json::to_string_pretty(&summary)
            .map_err(|e| format!("serialize summary JSON failed: {e}"))?;
        fs::write(json_path, format!("{encoded}\n"))
            .map_err(|e| format!("write {} failed: {e}", json_path.display()))?;
    }
    if let Some(md_path) = &request.out_md_path {
        if let Some(parent) = Path::new(md_path).parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent).map_err(|e| format!("create dir failed: {e}"))?;
        }
        let md = render_rule_plan_summary_markdown(&summary);
        fs::write(md_path, md).map_err(|e| format!("write {} failed: {e}", md_path.display()))?;
    }
    Ok(summary)
}

#[cfg(test)]
mod tests {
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
    fn summarize_computes_nearest_rank_native_delta_and_distinguishes_state_progression_modes() {
        let samples_native_10k: Vec<u64> = (1..=100).map(|i| i * 20_000).collect();
        let samples_native_64: Vec<u64> = (1..=100).map(|i| i * 10_000).collect();
        let samples_serial: Vec<u64> = (1..=100).map(|i| i * 100_000 + 8_000_000).collect();
        let mut report = RulePlanFullTickBenchmarkReportV1 {
            schema: RULE_PLAN_BENCH_SCHEMA_V1.into(),
            environment: sample_env(),
            scenarios: vec![
                RulePlanBenchScenarioInputV1 {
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
                    total_wall_ns: 2_000_000_000,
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
                    rss_checkpoints_1000_kib: vec![
                        40_000, 41_000, 42_000, 42_500, 43_000, 43_200, 43_400, 43_500, 43_600,
                        43_800,
                    ],
                },
                RulePlanBenchScenarioInputV1 {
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

        let summary = summarize_rule_plan_benchmark(&report).expect("valid summary");
        assert!(!summary.production_threshold_approved);
        assert!(!summary.active_path_cutover);
        assert!(summary.local_33ms_diagnostic_only);
        assert!(!summary.steady_state_10000_tick_verified);
        assert_eq!(summary.steady_state_10000_tick_scenario_count, 0);
        assert!(summary.fixed_snapshot_10000_tick_rss_verified);
        assert_eq!(summary.fixed_snapshot_10000_tick_scenario_count, 1);
        assert!(!summary.all_scenarios_10000_ticks);
        assert!(summary.all_within_8604_512mib_envelope);

        let native_10k = &summary.scenarios[0];
        assert_eq!(
            native_10k.state_progression,
            STATE_PROGRESSION_FIXED_SNAPSHOT_SHADOW_TICK
        );
        assert_eq!(native_10k.p50_ms, 1.0);
        assert_eq!(native_10k.p95_ms, 1.9);
        assert_eq!(native_10k.p99_ms, 1.98);
        assert_eq!(native_10k.native_p95_delta_ms, Some(0.0));
        assert_eq!(native_10k.pending_fifo_backlog_delta, -1);
        assert_eq!(native_10k.checkpoint_3_to_10_within_16mib, Some(true));

        // 64-tick serial pairs against 64-tick native (0.95 ms), NOT 10000-tick native (1.90 ms).
        let serial = &summary.scenarios[2];
        assert_eq!(serial.p95_ms, 17.5);
        assert_eq!(serial.native_p95_delta_ms, Some(16.55));
        assert!(!serial.exceeds_local_33ms_diagnostic);
        assert_eq!(serial.checkpoint_3_to_10_within_16mib, None);

        let md = render_rule_plan_summary_markdown(&summary);
        assert!(md.contains("production_threshold_approved = false"));
        assert!(md.contains("steady_state_10000_tick_verified = false"));
        assert!(md.contains("fixed_snapshot_10000_tick_rss_verified = true"));
        assert!(md.contains("exact_tree_peak = false"));
        assert!(md.contains("+16.550"));

        report.scenarios[0].state_progression = STATE_PROGRESSION_ADVANCING_COMMITTED_STATE.into();
        let advancing_summary =
            summarize_rule_plan_benchmark(&report).expect("valid advancing summary");
        assert!(advancing_summary.steady_state_10000_tick_verified);
        assert_eq!(advancing_summary.steady_state_10000_tick_scenario_count, 1);
        assert!(!advancing_summary.fixed_snapshot_10000_tick_rss_verified);
        assert_eq!(
            advancing_summary.fixed_snapshot_10000_tick_scenario_count,
            0
        );

        report.scenarios[0].state_progression = "invalid_mode".into();
        assert!(summarize_rule_plan_benchmark(&report).is_err());
    }
}
