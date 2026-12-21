//! Per-tick parent observations. Intervals from concurrent calls can overlap.
//! No subtraction from wall time or inference about child compilation.
use super::{RulePlanBenchScenarioInputV1, RulePlanScenarioSummaryV1, nearest_rank_ns, ns_to_ms_3};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkerTick {
    pub calls: u64,
    pub spawns: u64,
    pub request_bytes: u64,
    pub response_bytes: u64,
    pub prepare_ns: u64,
    pub wait_and_verify_ns: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WorkerStageSummary {
    pub calls_per_tick: f64,
    pub spawns_per_tick: f64,
    pub request_bytes_per_spawn: Option<f64>,
    pub prepare_p95_ms: f64,
    pub wait_and_verify_p95_ms: f64,
}

pub(super) fn summarize(
    s: &RulePlanBenchScenarioInputV1,
) -> Result<Option<WorkerStageSummary>, String> {
    let Some(ticks) = &s.worker_ticks else {
        return Ok(None);
    };
    let sum = |field: fn(&WorkerTick) -> u64| ticks.iter().map(field).map(u128::from).sum::<u128>();
    if ticks.is_empty()
        || ticks.len() != s.samples_ns.len()
        || ticks.len() as u64 != s.steady_state_ticks
        || sum(|t| t.calls) != u128::from(s.worker_calls)
        || sum(|t| t.spawns) != u128::from(s.worker_spawns)
        || sum(|t| t.request_bytes) != u128::from(s.request_wire_bytes)
        || sum(|t| t.response_bytes) != u128::from(s.response_wire_bytes)
        || ticks
            .iter()
            .any(|t| t.spawns == 0 && *t != WorkerTick::default())
    {
        return Err(format!(
            "inconsistent worker observations for {}",
            s.scenario_id
        ));
    }
    let p95 = |field: fn(&WorkerTick) -> u64| {
        let mut values: Vec<_> = ticks.iter().map(field).collect();
        values.sort_unstable();
        nearest_rank_ns(&values, 95, 100).map(ns_to_ms_3)
    };
    Ok(Some(WorkerStageSummary {
        calls_per_tick: s.worker_calls as f64 / ticks.len() as f64,
        spawns_per_tick: s.worker_spawns as f64 / ticks.len() as f64,
        request_bytes_per_spawn: (s.worker_spawns != 0)
            .then(|| s.request_wire_bytes as f64 / s.worker_spawns as f64),
        prepare_p95_ms: p95(|t| t.prepare_ns)?,
        wait_and_verify_p95_ms: p95(|t| t.wait_and_verify_ns)?,
    }))
}

pub(super) fn render(out: &mut String, scenarios: &[RulePlanScenarioSummaryV1]) {
    if !scenarios.iter().any(|s| s.worker_stages.is_some()) {
        return;
    }
    out.push_str("## Worker stages per steady tick\n\n");
    out.push_str("Preparation includes request encoding and spawn. Wait includes result verification. Parallel intervals may overlap. These p95s are not additive and do not isolate compilation. Missing observations are omitted.\n\n");
    out.push_str("| Scenario | Rows | Batch | Calls/tick | Spawns/tick | Request B/spawn | Prepare p95 (ms) | Wait + verify p95 (ms) |\n|---|---:|---:|---:|---:|---:|---:|---:|\n");
    for s in scenarios {
        if let Some(w) = &s.worker_stages {
            let bytes = w
                .request_bytes_per_spawn
                .map_or_else(|| "n/a".into(), |v| format!("{v:.1}"));
            out.push_str(&format!(
                "| `{}` | {} | {} | {:.2} | {:.2} | {} | {:.3} | {:.3} |\n",
                s.scenario_id,
                s.row_count,
                s.batch_rows,
                w.calls_per_tick,
                w.spawns_per_tick,
                bytes,
                w.prepare_p95_ms,
                w.wait_and_verify_p95_ms,
            ));
        }
    }
    out.push('\n');
}
