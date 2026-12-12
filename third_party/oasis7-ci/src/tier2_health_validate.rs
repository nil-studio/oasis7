//! Shared fail-closed input, direct-API record, pattern, and conservation invariant
//! validators for `oasis7-ci partition-tier2` and `oasis7-ci health`.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use crate::policy_pins::is_printable_ascii;
use crate::sha256::json_escape;
use crate::tier2_health::{
    FailureCategory, PrClass, RunStatus, RunsTelemetryInput, WorkflowRunRecord,
};
use crate::tier2_partition::{
    CPU_PARALLEL_POOL_ID, MAX_PARALLEL_SHARD_COUNT, SERIAL_TEST_THREADS_ARG, SERIAL_TIMING_POOL_ID,
    Tier2PartitionInput, Tier2PartitionPlan, Tier2SuiteSpec,
};
use crate::toml_lite::TomlTable;

pub(crate) fn fmt_str_list(items: &[String]) -> String {
    items
        .iter()
        .map(|s| format!("\"{}\"", json_escape(s)))
        .collect::<Vec<_>>()
        .join(", ")
}

pub(crate) fn read_regular_file(path: &Path, label: &str) -> Result<String, String> {
    let meta = fs::symlink_metadata(path)
        .map_err(|e| format!("cannot stat {label} '{}': {e}", path.display()))?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return Err(format!(
            "{label} '{}' must be a regular non-symlink file",
            path.display()
        ));
    }
    fs::read_to_string(path).map_err(|e| format!("cannot read {label} '{}': {e}", path.display()))
}

pub(crate) fn ensure_nonempty_ascii(val: &str, field: &str, scope: &str) -> Result<(), String> {
    if val.trim().is_empty() || !is_printable_ascii(val) {
        return Err(format!(
            "'{field}' in {scope} must be non-empty printable ASCII"
        ));
    }
    Ok(())
}

pub(crate) fn require_ascii_str(tbl: &TomlTable, key: &str, scope: &str) -> Result<String, String> {
    let s = tbl
        .get(key)
        .ok_or_else(|| format!("missing required key '{key}' in {scope}"))?
        .as_str()
        .ok_or_else(|| format!("'{key}' in {scope} must be string"))?;
    ensure_nonempty_ascii(s, key, scope)?;
    Ok(s.to_string())
}

pub(crate) fn require_int_field(tbl: &TomlTable, key: &str, scope: &str) -> Result<i64, String> {
    tbl.get(key)
        .ok_or_else(|| format!("missing required key '{key}' in {scope}"))?
        .as_int()
        .ok_or_else(|| format!("'{key}' in {scope} must be integer"))
}

pub(crate) fn optional_bool_field(
    tbl: &TomlTable,
    key: &str,
    default_val: bool,
    scope: &str,
) -> Result<bool, String> {
    match tbl.get(key) {
        Some(v) => v
            .as_bool()
            .ok_or_else(|| format!("'{key}' in {scope} must be boolean")),
        None => Ok(default_val),
    }
}

pub(crate) fn emit_cli_err(err: &str, json_out: bool) -> i32 {
    if json_out {
        println!(
            "{{\n  \"valid\": false,\n  \"error\": \"{}\"\n}}",
            json_escape(err)
        );
    } else {
        eprintln!("error: {err}");
    }
    1
}

pub(crate) fn validate_serial_pattern(pat: &str, key: &str) -> Result<(), String> {
    ensure_nonempty_ascii(pat, key, "[policy]")?;
    if pat.strip_suffix('*').unwrap_or(pat).trim().is_empty() {
        return Err(format!(
            "wildcard-only or empty pattern '{pat}' forbidden in {key}"
        ));
    }
    Ok(())
}

pub(crate) fn validate_partition_input(input: &Tier2PartitionInput) -> Result<(), String> {
    if input.suites.is_empty() {
        return Err("Tier-2 suite inventory must not be empty".to_string());
    }
    if !(1..=MAX_PARALLEL_SHARD_COUNT).contains(&input.policy.parallel_shard_count) {
        return Err(format!(
            "parallel_shard_count must be in 1..={MAX_PARALLEL_SHARD_COUNT}, got {}",
            input.policy.parallel_shard_count
        ));
    }
    if input.policy.max_wall_clock_minutes == 0 {
        return Err("max_wall_clock_minutes must be >= 1, got 0".to_string());
    }
    for pat in &input.policy.serial_timing_tag_patterns {
        validate_serial_pattern(pat, "serial_timing_tag_patterns")?;
    }
    for pat in &input.policy.serial_timing_prefix_patterns {
        validate_serial_pattern(pat, "serial_timing_prefix_patterns")?;
    }
    let mut seen_ids = BTreeSet::new();
    for (idx, s) in input.suites.iter().enumerate() {
        let scope = format!("suites[{idx}]");
        ensure_nonempty_ascii(&s.suite_id, "suite_id", &scope)?;
        ensure_nonempty_ascii(&s.binary_name, "binary_name", &scope)?;
        for tag in &s.tags {
            ensure_nonempty_ascii(tag, "tags[]", &scope)?;
        }
        if !seen_ids.insert(s.suite_id.as_str()) {
            return Err(format!("duplicate suite_id '{}' in input", s.suite_id));
        }
    }
    Ok(())
}

pub fn verify_partition_invariants(
    discovered: &[Tier2SuiteSpec],
    plan: &Tier2PartitionPlan,
) -> Result<(), String> {
    if discovered.is_empty() {
        return Err("discovered Tier-2 suite inventory must not be empty".to_string());
    }
    if plan.active_cutover != plan.enable_tier2_dual_pool {
        return Err(
            "active_cutover must equal enable_tier2_dual_pool rollout policy switch".to_string(),
        );
    }
    if plan.serial_timing_pool.pool_id != SERIAL_TIMING_POOL_ID
        || plan.serial_timing_pool.cargo_test_args != [SERIAL_TEST_THREADS_ARG]
        || !plan.serial_timing_pool.exclusive_cpu_isolation
    {
        return Err("serial-timing-pool violated --test-threads=1 isolation contract".to_string());
    }
    if plan.cpu_parallel_pool.pool_id != CPU_PARALLEL_POOL_ID
        || !(1..=MAX_PARALLEL_SHARD_COUNT).contains(&plan.cpu_parallel_pool.shard_count)
        || plan.cpu_parallel_pool.shards.len() != plan.cpu_parallel_pool.shard_count
    {
        return Err("cpu-parallel-pool has invalid shard_count or shard vector length".to_string());
    }

    let mut discovered_ids = BTreeSet::new();
    let mut discovered_total_ms = 0u64;
    for s in discovered {
        ensure_nonempty_ascii(&s.suite_id, "suite_id", "discovered")?;
        ensure_nonempty_ascii(&s.binary_name, "binary_name", "discovered")?;
        if !discovered_ids.insert(s.suite_id.as_str()) {
            return Err(format!("duplicate discovered suite_id '{}'", s.suite_id));
        }
        discovered_total_ms = discovered_total_ms
            .checked_add(s.estimated_duration_ms)
            .ok_or("discovered duration sum overflow")?;
    }

    let mut serial_ids = BTreeSet::new();
    let mut serial_sum_ms = 0u64;
    for s in &plan.serial_timing_pool.suites {
        if !serial_ids.insert(s.suite_id.as_str()) {
            return Err(format!("duplicate serial suite_id '{}'", s.suite_id));
        }
        serial_sum_ms = serial_sum_ms
            .checked_add(s.estimated_duration_ms)
            .ok_or("serial duration sum overflow")?;
    }
    if serial_sum_ms != plan.serial_timing_pool.total_estimated_duration_ms {
        return Err(format!(
            "serial-timing-pool header total {} != actual suite sum {serial_sum_ms}",
            plan.serial_timing_pool.total_estimated_duration_ms
        ));
    }

    let mut parallel_ids = BTreeSet::new();
    let mut parallel_count = 0usize;
    let mut parallel_sum_ms = 0u64;
    let mut computed_max_shard_ms = 0u64;
    for (expected_idx, shard) in plan.cpu_parallel_pool.shards.iter().enumerate() {
        if shard.shard_index != expected_idx {
            return Err(format!(
                "parallel shard_index {} != expected {expected_idx}",
                shard.shard_index
            ));
        }
        let mut shard_sum_ms = 0u64;
        for s in &shard.suites {
            parallel_count += 1;
            if !parallel_ids.insert(s.suite_id.as_str()) {
                return Err(format!("duplicate parallel suite_id '{}'", s.suite_id));
            }
            shard_sum_ms = shard_sum_ms
                .checked_add(s.estimated_duration_ms)
                .ok_or("shard duration sum overflow")?;
        }
        if shard_sum_ms != shard.total_estimated_duration_ms {
            return Err(format!(
                "shard {expected_idx} header total {} != actual suite sum {shard_sum_ms}",
                shard.total_estimated_duration_ms
            ));
        }
        computed_max_shard_ms = computed_max_shard_ms.max(shard_sum_ms);
        parallel_sum_ms = parallel_sum_ms
            .checked_add(shard_sum_ms)
            .ok_or("parallel pool duration sum overflow")?;
    }

    if parallel_sum_ms != plan.cpu_parallel_pool.total_estimated_duration_ms
        || computed_max_shard_ms != plan.cpu_parallel_pool.max_shard_duration_ms
    {
        return Err("cpu-parallel-pool header totals do not match shard suite sums".to_string());
    }
    if !serial_ids.is_disjoint(&parallel_ids) {
        return Err("disjointness invariant failed: serial and parallel pools overlap".to_string());
    }
    let union_ids: BTreeSet<&str> = serial_ids.union(&parallel_ids).copied().collect();
    if union_ids != discovered_ids
        || plan.discovered_suite_count != discovered.len()
        || plan.serial_suite_count != plan.serial_timing_pool.suites.len()
        || plan.parallel_suite_count != parallel_count
        || plan.serial_suite_count + plan.parallel_suite_count != discovered.len()
    {
        return Err("conservation invariant failed: suite union != discovered".to_string());
    }
    let planned_ms = serial_sum_ms
        .checked_add(parallel_sum_ms)
        .ok_or("planned total duration overflow")?;
    if planned_ms != discovered_total_ms {
        return Err(format!(
            "duration conservation failed: planned {planned_ms} != {discovered_total_ms}"
        ));
    }
    if plan.critical_path_ms != serial_sum_ms.max(computed_max_shard_ms) {
        return Err("critical_path_ms does not match max(serial, max_parallel_shard)".to_string());
    }
    Ok(())
}

pub(crate) fn validate_run_record(run: &WorkflowRunRecord, scope: &str) -> Result<(), String> {
    ensure_nonempty_ascii(&run.run_id, "run_id", scope)?;
    ensure_nonempty_ascii(&run.workflow, "workflow", scope)?;
    ensure_nonempty_ascii(&run.failure_signal, "failure_signal", scope)?;

    if run.created_at_epoch_s == 0 || run.completed_at_epoch_s == 0 {
        return Err(format!("{scope} timestamps must be > 0"));
    }
    if run.completed_at_epoch_s < run.created_at_epoch_s {
        return Err(format!(
            "{scope} has negative duration: completed_at_epoch_s ({}) < created_at_epoch_s ({})",
            run.completed_at_epoch_s, run.created_at_epoch_s
        ));
    }
    let expected_e2e = run.completed_at_epoch_s - run.created_at_epoch_s;
    if run.end_to_end_seconds != expected_e2e {
        return Err(format!(
            "{scope} end_to_end_seconds ({}) != completed_at - created_at ({expected_e2e})",
            run.end_to_end_seconds
        ));
    }
    if run.pr_class == PrClass::GovernancePrereqPr && !run.governance_prereq_pr {
        return Err(format!(
            "{scope} must set governance_prereq_pr = true for pr_class 'governance-prereq-pr'"
        ));
    }
    if run.merged_code_pr && run.governance_prereq_pr {
        return Err(format!(
            "{scope} cannot set both merged_code_pr = true and governance_prereq_pr = true"
        ));
    }
    if run.merged_code_pr {
        let is_code_pr = matches!(
            run.pr_class,
            PrClass::OrdinaryCodePr | PrClass::CrossWorkspaceFullPr
        );
        if !is_code_pr || run.status != RunStatus::Success {
            return Err(format!(
                "{scope} merged_code_pr = true is only permitted on succeeded code PR runs (pr_class={}, status={})",
                run.pr_class.as_str(),
                run.status.as_str()
            ));
        }
    }
    match run.status {
        RunStatus::Success | RunStatus::Cancelled => {
            if run.failure_signal != "none" || run.failure_category.is_some() {
                return Err(format!(
                    "{scope} with status '{}' must have failure_signal = 'none' and no failure_category",
                    run.status.as_str()
                ));
            }
        }
        RunStatus::Failure => {
            let expected_cat = FailureCategory::from_failure_signal(&run.failure_signal)
                .map_err(|e| format!("{scope}: {e}"))?;
            if run.failure_category != Some(expected_cat) {
                return Err(format!(
                    "{scope} failure_category {:?} does not match signal '{}'",
                    run.failure_category, run.failure_signal
                ));
            }
        }
    }
    Ok(())
}

pub(crate) fn validate_telemetry_input(input: &RunsTelemetryInput) -> Result<(), String> {
    if input.runs.is_empty() {
        return Err("cannot evaluate CI health on empty runs batch".to_string());
    }
    if let Some(lbl) = &input.window_label {
        ensure_nonempty_ascii(lbl, "window_label", "telemetry")?;
    }
    let mut seen_run_ids = BTreeSet::new();
    for (idx, run) in input.runs.iter().enumerate() {
        let scope = format!("runs[{idx}]");
        validate_run_record(run, &scope)?;
        if !seen_run_ids.insert(run.run_id.as_str()) {
            return Err(format!("duplicate run_id '{}' in runs batch", run.run_id));
        }
    }
    Ok(())
}
