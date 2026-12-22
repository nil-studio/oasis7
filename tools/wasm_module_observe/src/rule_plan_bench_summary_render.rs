//! Markdown report rendering and JSON/Markdown file writer for `RulePlan` benchmark summaries.

use super::*;
use std::fs;
use std::path::Path;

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
        "- Release Threshold Profile (`{}`): `all_release_thresholds_satisfied = {}`, `production_threshold_approved = {}`, `local_33ms_diagnostic_only = {}`\n",
        summary.threshold_profile_id,
        summary.all_release_thresholds_satisfied,
        summary.production_threshold_approved,
        summary.local_33ms_diagnostic_only
    ));
    out.push_str(&format!(
        "- `#8604` Steady-State & Committed State-Progression Verification: `fixed_snapshot_10000_tick_rss_verified = {}` (`{}` `>= 10,000`-tick RSS-checkpoint scenarios), `advancing_committed_state_verified = {}` (`{}` committed state-advancing `>= 64`-tick scenarios), `steady_state_10000_tick_verified = {}` (`{}` advancing `>= 10,000`-tick scenarios), `all_within_8604_512mib_envelope = {}`\n\n",
        summary.fixed_snapshot_10000_tick_rss_verified,
        summary.fixed_snapshot_10000_tick_scenario_count,
        summary.advancing_committed_state_verified,
        summary.advancing_committed_state_scenario_count,
        summary.steady_state_10000_tick_verified,
        summary.steady_state_10000_tick_scenario_count,
        summary.all_within_8604_512mib_envelope
    ));

    stages::render(&mut out, &summary.scenarios);
    if summary.scenarios.iter().any(|s| s.end_to_end_ms.is_some()) {
        out.push_str(&format!("## Committed factory wear including submission and GC\n\n- `factory_wear_10000_pair_complete = {}` (coverage only, independent of release approval)\n\n",summary.factory_wear_10000_pair_complete));
        out.push_str("| Scenario | p50 (ms) | p95 (ms) | p99 (ms) |\n|---|---:|---:|---:|\n");
        for s in &summary.scenarios {
            if let Some([p50, p95, p99]) = s.end_to_end_ms {
                out.push_str(&format!(
                    "| `{}` | {p50:.3} | {p95:.3} | {p99:.3} |\n",
                    s.scenario_id
                ));
            }
        }
        out.push('\n');
    }

    out.push_str("## Full-Tick Latency, Native Delta, Throughput & Threshold Gate\n\n");
    out.push_str("| Scenario | Mode | State Progression | Rows | Batch | Fanout | Cold (ms) | p50 (ms) | p95 (ms) | p99 (ms) | Native p95 Delta (ms) | Ticks/s | Threshold Pass | Calls | Spawns (Par) | Req/Resp Bytes |\n");
    out.push_str("|---|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|---:|---:|---:|\n");
    for s in &summary.scenarios {
        let delta_str = s
            .native_p95_delta_ms
            .map(|d| format!("{d:+.3}"))
            .unwrap_or_else(|| "n/a".to_string());
        out.push_str(&format!(
            "| `{}` | `{}` | `{}` | {} | {} | {} | {:.3} | {:.3} | {:.3} | {:.3} | {} | {:.2} | `{}` | {} | {} ({}) | {}/{} |\n",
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
            s.within_release_threshold,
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
    out.push_str("\n> Note: Scenarios with `state_progression = advancing_committed_state` seal and install every completed tick into `PagedActionWorld`, submit and drain fresh FIFO actions with zero backlog accumulation (`pending_fifo_backlog_after = 0`), advance `simulation_tick` and `RootSetV1::height`, and run mark-and-sweep page GC at `#8604` `1,000`-tick checkpoints. Scenarios with `state_progression = fixed_snapshot_shadow_tick` isolate per-scale/topology/fanout full-tick evaluation over a fixed baseline snapshot. Parent `VmHWM` and `getrusage(RUSAGE_CHILDREN)` `ru_maxrss` are independent high-water marks and are never summed (`exact_tree_peak = false` unless a dedicated cgroup `memory.peak` is present). `33 ms` remains a local simulator diagnostic indicator while release approval gates on `oasis7.rule_plan.linux_x86_64_4core_spawned_worker.v1`.\n");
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
