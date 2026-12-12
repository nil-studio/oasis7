//! Read-only CI health, deterministic failure attribution, and `R6` three-perspective
//! cost/latency reporter (`oasis7-ci health`), plus re-exports of Tier-2 dual-pool planning.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use crate::policy_pins::is_printable_ascii;
use crate::sha256::json_escape;
use crate::tier2_health_validate::{
    emit_cli_err, ensure_nonempty_ascii, fmt_str_list, optional_bool_field, read_regular_file,
    require_ascii_str, require_int_field, validate_run_record, validate_telemetry_input,
};
use crate::toml_lite::{TomlTable, TomlValue, parse_toml};

pub use crate::tier2_partition::*;

pub const PHASE3B_P50_TARGET_SECONDS: u64 = 480;
pub const PHASE3B_P90_TARGET_SECONDS: u64 = 720;
pub const PHASE4_MIN_SAMPLE_COUNT: usize = 30;
pub const PHASE4_P95_TARGET_SECONDS: u64 = 600;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrClass {
    OrdinaryCodePr,
    DocsOnly,
    CrossWorkspaceFullPr,
    GovernancePrereqPr,
    MainPush,
    PeriodicOrCandidateFull,
    CacheMaintenance,
    EngineRelease,
}

impl PrClass {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::OrdinaryCodePr => "ordinary-code-pr",
            Self::DocsOnly => "docs-only",
            Self::CrossWorkspaceFullPr => "cross-workspace-full-pr",
            Self::GovernancePrereqPr => "governance-prereq-pr",
            Self::MainPush => "main-push",
            Self::PeriodicOrCandidateFull => "periodic-full",
            Self::CacheMaintenance => "cache-maintenance",
            Self::EngineRelease => "engine-release",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw {
            "ordinary-code-pr" | "ordinary_code_pr" => Ok(Self::OrdinaryCodePr),
            "docs-only" | "docs_only" => Ok(Self::DocsOnly),
            "cross-workspace-full-pr" | "cross_workspace_full_pr" => Ok(Self::CrossWorkspaceFullPr),
            "governance-prereq-pr" | "governance_prereq_pr" => Ok(Self::GovernancePrereqPr),
            "push" | "main-push" | "main_push" | "main-fast" => Ok(Self::MainPush),
            "periodic-full" | "periodic_full" | "candidate-full" | "candidate_full" => {
                Ok(Self::PeriodicOrCandidateFull)
            }
            "cache-maintenance" | "cache_maintenance" | "image-and-cache-writer" => {
                Ok(Self::CacheMaintenance)
            }
            "engine-release" | "engine_release" | "ci-release" | "replay" => {
                Ok(Self::EngineRelease)
            }
            other => Err(format!("unsupported pr_class '{other}'")),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunnerClass {
    StandardUbuntu2404,
    PriorityLarger,
}

impl RunnerClass {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw {
            "ubuntu-24.04" | "standard-ubuntu-24.04" | "standard_ubuntu_24_04" => {
                Ok(Self::StandardUbuntu2404)
            }
            "priority-larger" | "priority_larger" | "ubuntu-24.04-larger" | "larger-runner" => {
                Ok(Self::PriorityLarger)
            }
            other => Err(format!("unsupported runner_class '{other}'")),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheState {
    Warm,
    Cold,
}

impl CacheState {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw {
            "warm" | "warm_hit" | "warm-hit" => Ok(Self::Warm),
            "cold" | "cold_miss" | "cold-miss" => Ok(Self::Cold),
            other => Err(format!("unsupported cache_state '{other}'")),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunStatus {
    Success,
    Failure,
    Cancelled,
}

impl RunStatus {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Failure => "failure",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw {
            "success" => Ok(Self::Success),
            "failure" | "timed_out" => Ok(Self::Failure),
            "cancelled" | "superseded" => Ok(Self::Cancelled),
            other => Err(format!("unsupported run status '{other}'")),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum FailureCategory {
    CodeRegression,
    TimingContention,
    CacheColdDegradation,
    InfraFlake,
}

impl FailureCategory {
    pub const ALL: [Self; 4] = [
        Self::CodeRegression,
        Self::TimingContention,
        Self::CacheColdDegradation,
        Self::InfraFlake,
    ];

    const fn slot(self) -> usize {
        match self {
            Self::CodeRegression => 0,
            Self::TimingContention => 1,
            Self::CacheColdDegradation => 2,
            Self::InfraFlake => 3,
        }
    }

    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::CodeRegression => "code_regression",
            Self::TimingContention => "timing_contention",
            Self::CacheColdDegradation => "cache_cold_degradation",
            Self::InfraFlake => "infra_flake",
        }
    }

    #[must_use]
    pub fn diagnosis(self) -> &'static str {
        match self {
            Self::CodeRegression => {
                "Deterministic compile or assertion failure; inspect failing target logs and re-verify affected package or candidate-full without masking failure."
            }
            Self::TimingContention => {
                "Timing-window lease or quorum heartbeat timeout under multi-core contention; isolate suite into serial-timing-pool (--test-threads=1) via partition-tier2."
            }
            Self::CacheColdDegradation => {
                "Cold-cache miss exceeded lane wall-clock budget; audit paired cache-identity alignment with main cache-maintenance writer while preserving cold-cache correctness."
            }
            Self::InfraFlake => {
                "Transient hosted runner or container pull interruption; separate from known_degraded code regressions and re-verify via candidate-full."
            }
        }
    }

    pub fn from_failure_signal(signal: &str) -> Result<Self, String> {
        match signal {
            "compile_or_assertion"
            | "compile_error"
            | "assertion_failure"
            | "deterministic_regression" => Ok(Self::CodeRegression),
            "timing_lease_timeout" | "quorum_heartbeat_timeout" | "timing_window_contention" => {
                Ok(Self::TimingContention)
            }
            "cache_cold_miss_timeout" | "cache_eviction_stall" | "cold_cache_timeout" => {
                Ok(Self::CacheColdDegradation)
            }
            "runner_infra_transient"
            | "runner_lost"
            | "network_pull_transient"
            | "hosted_runner_preempted" => Ok(Self::InfraFlake),
            "none" => Err("failed run cannot declare failure_signal = 'none'".to_string()),
            other => Err(format!("unrecognized failure_signal '{other}'")),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowRunRecord {
    pub run_id: String,
    pub workflow: String,
    pub pr_class: PrClass,
    pub runner_class: RunnerClass,
    pub cache_state: CacheState,
    pub created_at_epoch_s: u64,
    pub completed_at_epoch_s: u64,
    pub end_to_end_seconds: u64,
    pub billed_runner_minutes: u64,
    pub merged_code_pr: bool,
    pub governance_prereq_pr: bool,
    pub status: RunStatus,
    pub failure_signal: String,
    pub failure_category: Option<FailureCategory>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunsTelemetryInput {
    pub window_label: Option<String>,
    pub runs: Vec<WorkflowRunRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrdinaryPrLatencySummary {
    pub sample_count: usize,
    pub warm_sample_count: usize,
    pub cold_sample_count: usize,
    pub combines_warm_and_cold: bool,
    pub qualification_status: &'static str,
    pub min_seconds: Option<u64>,
    pub p50_seconds: Option<u64>,
    pub p90_seconds: Option<u64>,
    pub p95_seconds: Option<u64>,
    pub max_seconds: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CostAccountingSummary {
    pub total_pool_billed_minutes: u64,
    pub merged_code_pr_count: usize,
    pub amortized_billed_minutes_hundredths: Option<u64>,
    pub governance_prereq_pr_count: usize,
    pub governance_prereq_target_met: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailureCategoryReport {
    pub category: FailureCategory,
    pub count: usize,
    pub run_ids: Vec<String>,
    pub diagnosis: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailureAttributionSummary {
    pub total_failed_runs: usize,
    pub code_regression_count: usize,
    pub timing_contention_count: usize,
    pub cache_cold_degradation_count: usize,
    pub infra_flake_count: usize,
    pub categories: Vec<FailureCategoryReport>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HealthReport {
    pub read_only_advisory: bool,
    pub window_label: Option<String>,
    pub total_runs: usize,
    pub succeeded_runs: usize,
    pub failed_runs: usize,
    pub cancelled_runs: usize,
    pub latency: OrdinaryPrLatencySummary,
    pub cost: CostAccountingSummary,
    pub failure_attribution: FailureAttributionSummary,
    pub phase3b_exit_target_met: bool,
    pub phase4_ready: bool,
    pub phase4_blocking_reasons: Vec<String>,
}

#[must_use]
pub fn nearest_rank_percentile(sorted: &[u64], pct: usize) -> Option<u64> {
    if sorted.is_empty() || pct == 0 || pct > 100 {
        return None;
    }
    let rank_1 = (pct as u128 * sorted.len() as u128).div_ceil(100);
    let idx = usize::try_from(rank_1.saturating_sub(1)).unwrap_or(0);
    sorted.get(idx.min(sorted.len() - 1)).copied()
}

fn opt_num(v: Option<u64>) -> String {
    v.map_or_else(|| "null".to_string(), |n| n.to_string())
}

impl HealthReport {
    #[must_use]
    pub fn to_json(&self) -> String {
        let mut out = String::with_capacity(1280);
        let win_json = self
            .window_label
            .as_ref()
            .map_or_else(|| "null".to_string(), |l| format!("\"{}\"", json_escape(l)));
        let amort_json = self.cost.amortized_billed_minutes_hundredths.map_or_else(
            || "null".to_string(),
            |h| format!("{}.{:02}", h / 100, h % 100),
        );
        let cat_lines = self
            .failure_attribution
            .categories
            .iter()
            .map(|cat| {
                format!(
                    "      {{\"category\": \"{}\", \"count\": {}, \"run_ids\": [{}], \"diagnosis\": \"{}\"}}",
                    cat.category.as_str(),
                    cat.count,
                    fmt_str_list(&cat.run_ids),
                    json_escape(cat.diagnosis)
                )
            })
            .collect::<Vec<_>>()
            .join(",\n");

        let _ = write!(
            out,
            "{{\n  \"valid\": true,\n  \"read_only_advisory\": {},\n  \"window_label\": {win_json},\n  \"total_runs\": {},\n  \"succeeded_runs\": {},\n  \"failed_runs\": {},\n  \"cancelled_runs\": {},\n  \"phase3b_exit_target_met\": {},\n  \"phase4_ready\": {},\n  \"phase4_blocking_reasons\": [{}],\n  \"latency\": {{\n    \"sample_count\": {},\n    \"warm_sample_count\": {},\n    \"cold_sample_count\": {},\n    \"combines_warm_and_cold\": {},\n    \"qualification_status\": \"{}\",\n    \"min_seconds\": {},\n    \"p50_seconds\": {},\n    \"p90_seconds\": {},\n    \"p95_seconds\": {},\n    \"max_seconds\": {}\n  }},\n  \"cost\": {{\n    \"total_pool_billed_minutes\": {},\n    \"merged_code_pr_count\": {},\n    \"amortized_billed_minutes_per_merged_code_pr\": {amort_json},\n    \"governance_prereq_pr_count\": {},\n    \"governance_prereq_target_met\": {}\n  }},\n  \"failure_attribution\": {{\n    \"total_failed_runs\": {},\n    \"code_regression\": {},\n    \"timing_contention\": {},\n    \"cache_cold_degradation\": {},\n    \"infra_flake\": {},\n    \"categories\": [\n{cat_lines}\n    ]\n  }}\n}}\n",
            self.read_only_advisory,
            self.total_runs,
            self.succeeded_runs,
            self.failed_runs,
            self.cancelled_runs,
            self.phase3b_exit_target_met,
            self.phase4_ready,
            fmt_str_list(&self.phase4_blocking_reasons),
            self.latency.sample_count,
            self.latency.warm_sample_count,
            self.latency.cold_sample_count,
            self.latency.combines_warm_and_cold,
            json_escape(self.latency.qualification_status),
            opt_num(self.latency.min_seconds),
            opt_num(self.latency.p50_seconds),
            opt_num(self.latency.p90_seconds),
            opt_num(self.latency.p95_seconds),
            opt_num(self.latency.max_seconds),
            self.cost.total_pool_billed_minutes,
            self.cost.merged_code_pr_count,
            self.cost.governance_prereq_pr_count,
            self.cost.governance_prereq_target_met,
            self.failure_attribution.total_failed_runs,
            self.failure_attribution.code_regression_count,
            self.failure_attribution.timing_contention_count,
            self.failure_attribution.cache_cold_degradation_count,
            self.failure_attribution.infra_flake_count,
        );
        out
    }
}

pub fn load_runs_telemetry_from_path(path: &Path) -> Result<RunsTelemetryInput, String> {
    parse_runs_telemetry(&read_regular_file(path, "telemetry input file")?)
}

pub fn parse_runs_telemetry(raw_toml: &str) -> Result<RunsTelemetryInput, String> {
    let root = parse_toml(raw_toml).map_err(|e| e.to_string())?;
    for key in root.keys() {
        if key != "window_label" && key != "runs" {
            return Err(format!("unknown key '{key}' in runs telemetry input"));
        }
    }
    let window_label = match root.get("window_label") {
        Some(v) => {
            let s = v.as_str().ok_or("'window_label' must be string")?;
            ensure_nonempty_ascii(s, "window_label", "telemetry")?;
            Some(s.to_string())
        }
        None => None,
    };
    let runs_arr = root
        .get("runs")
        .and_then(TomlValue::as_array)
        .filter(|a| !a.is_empty())
        .ok_or("missing or empty [[runs]] array in telemetry input")?;

    let mut seen_run_ids = BTreeSet::new();
    let mut runs = Vec::with_capacity(runs_arr.len());
    for (idx, item) in runs_arr.iter().enumerate() {
        let scope = format!("[[runs]][{idx}]");
        let tbl = item
            .as_table()
            .ok_or_else(|| format!("{scope} must be a table"))?;
        let record = parse_single_run(tbl, &scope)?;
        if !seen_run_ids.insert(record.run_id.clone()) {
            return Err(format!("duplicate run_id '{}' in [[runs]]", record.run_id));
        }
        runs.push(record);
    }
    Ok(RunsTelemetryInput { window_label, runs })
}

fn parse_single_run(tbl: &TomlTable, scope: &str) -> Result<WorkflowRunRecord, String> {
    for key in tbl.keys() {
        if !matches!(
            key.as_str(),
            "run_id"
                | "workflow"
                | "pr_class"
                | "runner_class"
                | "cache_state"
                | "created_at_epoch_s"
                | "run_started_at_epoch_s"
                | "completed_at_epoch_s"
                | "billed_runner_minutes"
                | "merged_code_pr"
                | "governance_prereq_pr"
                | "status"
                | "failure_signal"
        ) {
            return Err(format!("unknown key '{key}' in {scope}"));
        }
    }

    let run_id = match tbl.get("run_id") {
        Some(TomlValue::Str(s)) if !s.trim().is_empty() && is_printable_ascii(s) => s.clone(),
        Some(TomlValue::Int(n)) if *n > 0 => n.to_string(),
        _ => return Err(format!("invalid or missing 'run_id' in {scope}")),
    };
    let workflow = require_ascii_str(tbl, "workflow", scope)?;
    let pr_class = PrClass::parse(&require_ascii_str(tbl, "pr_class", scope)?)?;
    let runner_class = RunnerClass::parse(&require_ascii_str(tbl, "runner_class", scope)?)?;
    let cache_state = CacheState::parse(&require_ascii_str(tbl, "cache_state", scope)?)?;

    let created_raw = require_int_field(tbl, "created_at_epoch_s", scope)?;
    let completed_raw = require_int_field(tbl, "completed_at_epoch_s", scope)?;
    if created_raw <= 0 || completed_raw <= 0 {
        return Err(format!("{scope} timestamps must be > 0"));
    }
    if completed_raw < created_raw {
        return Err(format!(
            "{scope} has negative duration: completed_at_epoch_s ({completed_raw}) < created_at_epoch_s ({created_raw})"
        ));
    }
    if let Some(sv) = tbl.get("run_started_at_epoch_s") {
        let sraw = sv
            .as_int()
            .ok_or_else(|| format!("'run_started_at_epoch_s' in {scope} must be integer"))?;
        if sraw < created_raw || completed_raw < sraw {
            return Err(format!("{scope} has out-of-order run_started_at_epoch_s"));
        }
    }

    let created_at_epoch_s = u64::try_from(created_raw).map_err(|_| "invalid created_at")?;
    let completed_at_epoch_s = u64::try_from(completed_raw).map_err(|_| "invalid completed_at")?;
    let billed_runner_minutes =
        u64::try_from(require_int_field(tbl, "billed_runner_minutes", scope)?)
            .map_err(|_| format!("'billed_runner_minutes' in {scope} must be >= 0"))?;

    let merged_code_pr = optional_bool_field(tbl, "merged_code_pr", false, scope)?;
    let default_gov = pr_class == PrClass::GovernancePrereqPr;
    let governance_prereq_pr =
        optional_bool_field(tbl, "governance_prereq_pr", default_gov, scope)?;

    let status = RunStatus::parse(&require_ascii_str(tbl, "status", scope)?)?;
    let failure_signal = if tbl.contains_key("failure_signal") {
        require_ascii_str(tbl, "failure_signal", scope)?
    } else if matches!(status, RunStatus::Success | RunStatus::Cancelled) {
        "none".to_string()
    } else {
        return Err(format!("missing 'failure_signal' on failed run in {scope}"));
    };

    let failure_category = match status {
        RunStatus::Success | RunStatus::Cancelled if failure_signal == "none" => None,
        RunStatus::Success | RunStatus::Cancelled => {
            return Err(format!(
                "{scope} has status = '{}' with failure_signal '{failure_signal}'",
                status.as_str()
            ));
        }
        RunStatus::Failure => Some(
            FailureCategory::from_failure_signal(&failure_signal)
                .map_err(|e| format!("{scope}: {e}"))?,
        ),
    };

    let record = WorkflowRunRecord {
        run_id,
        workflow,
        pr_class,
        runner_class,
        cache_state,
        created_at_epoch_s,
        completed_at_epoch_s,
        end_to_end_seconds: completed_at_epoch_s - created_at_epoch_s,
        billed_runner_minutes,
        merged_code_pr,
        governance_prereq_pr,
        status,
        failure_signal,
        failure_category,
    };
    validate_run_record(&record, scope)?;
    Ok(record)
}

pub fn evaluate_ci_health(input: &RunsTelemetryInput) -> Result<HealthReport, String> {
    validate_telemetry_input(input)?;

    let mut total_pool_billed_minutes = 0u64;
    let mut merged_code_pr_count = 0usize;
    let mut governance_prereq_pr_count = 0usize;
    let mut succeeded_runs = 0usize;
    let mut failed_runs = 0usize;
    let mut cancelled_runs = 0usize;
    let mut ordinary_latencies = Vec::new();
    let mut warm_sample_count = 0usize;
    let mut cold_sample_count = 0usize;
    let mut buckets: [Vec<String>; 4] = Default::default();

    for run in &input.runs {
        let duration_s = run.completed_at_epoch_s - run.created_at_epoch_s;
        total_pool_billed_minutes = total_pool_billed_minutes
            .checked_add(run.billed_runner_minutes)
            .ok_or("total_pool_billed_minutes overflow")?;
        if run.merged_code_pr {
            merged_code_pr_count += 1;
        }
        if run.governance_prereq_pr || run.pr_class == PrClass::GovernancePrereqPr {
            governance_prereq_pr_count += 1;
        }

        match run.status {
            RunStatus::Success => {
                succeeded_runs += 1;
                if run.runner_class == RunnerClass::StandardUbuntu2404
                    && run.pr_class == PrClass::OrdinaryCodePr
                    && !run.governance_prereq_pr
                {
                    ordinary_latencies.push(duration_s);
                    match run.cache_state {
                        CacheState::Warm => warm_sample_count += 1,
                        CacheState::Cold => cold_sample_count += 1,
                    }
                }
            }
            RunStatus::Failure => {
                failed_runs += 1;
                let cat = run.failure_category.ok_or("missing failure_category")?;
                buckets[cat.slot()].push(run.run_id.clone());
            }
            RunStatus::Cancelled => {
                cancelled_runs += 1;
            }
        }
    }

    let attributed: usize = buckets.iter().map(Vec::len).sum();
    if attributed != failed_runs
        || succeeded_runs + failed_runs + cancelled_runs != input.runs.len()
    {
        return Err("failure attribution conservation invariant violated".to_string());
    }

    ordinary_latencies.sort_unstable();
    let sample_count = ordinary_latencies.len();
    let p50_seconds = nearest_rank_percentile(&ordinary_latencies, 50);
    let p90_seconds = nearest_rank_percentile(&ordinary_latencies, 90);
    let p95_seconds = nearest_rank_percentile(&ordinary_latencies, 95);

    let is_qualified =
        sample_count >= PHASE4_MIN_SAMPLE_COUNT && warm_sample_count > 0 && cold_sample_count > 0;
    let qualification_status = if sample_count < PHASE4_MIN_SAMPLE_COUNT {
        "observational_only (insufficient_sample)"
    } else if !is_qualified {
        "unqualified (missing_warm_or_cold_cache_samples)"
    } else {
        "qualified"
    };

    let phase3b_exit_target_met = is_qualified
        && p50_seconds.is_some_and(|p| p <= PHASE3B_P50_TARGET_SECONDS)
        && p90_seconds.is_some_and(|p| p <= PHASE3B_P90_TARGET_SECONDS);

    let mut reasons = Vec::new();
    if sample_count < PHASE4_MIN_SAMPLE_COUNT {
        reasons.push(format!(
            "sample_count ({sample_count}) < {PHASE4_MIN_SAMPLE_COUNT}"
        ));
    }
    if warm_sample_count == 0 {
        reasons.push("warm_sample_count == 0".to_string());
    }
    if cold_sample_count == 0 {
        reasons.push("cold_sample_count == 0".to_string());
    }
    match p95_seconds {
        Some(p95) if p95 > PHASE4_P95_TARGET_SECONDS => {
            reasons.push(format!("p95_seconds ({p95}) > {PHASE4_P95_TARGET_SECONDS}"));
        }
        None => reasons.push("missing_p95_samples".to_string()),
        Some(_) => {}
    }
    if merged_code_pr_count == 0 {
        reasons.push("merged_code_pr_count == 0".to_string());
    }
    if governance_prereq_pr_count > 0 {
        reasons.push(format!(
            "governance_prereq_pr_count ({governance_prereq_pr_count}) > 0"
        ));
    }
    let phase4_ready = reasons.is_empty();

    let amortized_billed_minutes_hundredths = if merged_code_pr_count > 0 {
        let denom = merged_code_pr_count as u128;
        let scaled = ((total_pool_billed_minutes as u128) * 100 + (denom / 2)) / denom;
        Some(u64::try_from(scaled).map_err(|_| "amortized cost overflow")?)
    } else {
        None
    };

    let categories: Vec<FailureCategoryReport> = FailureCategory::ALL
        .into_iter()
        .zip(buckets)
        .map(|(category, run_ids)| FailureCategoryReport {
            category,
            count: run_ids.len(),
            run_ids,
            diagnosis: category.diagnosis(),
        })
        .collect();

    Ok(HealthReport {
        read_only_advisory: true,
        window_label: input.window_label.clone(),
        total_runs: input.runs.len(),
        succeeded_runs,
        failed_runs,
        cancelled_runs,
        latency: OrdinaryPrLatencySummary {
            sample_count,
            warm_sample_count,
            cold_sample_count,
            combines_warm_and_cold: true,
            qualification_status,
            min_seconds: ordinary_latencies.first().copied(),
            p50_seconds,
            p90_seconds,
            p95_seconds,
            max_seconds: ordinary_latencies.last().copied(),
        },
        cost: CostAccountingSummary {
            total_pool_billed_minutes,
            merged_code_pr_count,
            amortized_billed_minutes_hundredths,
            governance_prereq_pr_count,
            governance_prereq_target_met: governance_prereq_pr_count == 0,
        },
        failure_attribution: FailureAttributionSummary {
            total_failed_runs: failed_runs,
            code_regression_count: categories[0].count,
            timing_contention_count: categories[1].count,
            cache_cold_degradation_count: categories[2].count,
            infra_flake_count: categories[3].count,
            categories,
        },
        phase3b_exit_target_met,
        phase4_ready,
        phase4_blocking_reasons: reasons,
    })
}

pub fn cmd_health(args: &[String]) -> i32 {
    let mut input_path: Option<PathBuf> = None;
    let mut json_out = false;
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--input" => {
                let Some(val) = it.next() else {
                    eprintln!("error: --input requires a path argument");
                    return 2;
                };
                input_path = Some(PathBuf::from(val));
            }
            "--json" => json_out = true,
            "--help" | "-h" => {
                println!("Usage: oasis7-ci health --input <runs_telemetry.toml> [--json]");
                return 0;
            }
            flag => {
                eprintln!("error: unknown argument '{flag}' for health");
                return 2;
            }
        }
    }
    let Some(path) = input_path else {
        eprintln!("error: health requires --input <runs_telemetry.toml>");
        return 2;
    };
    match load_runs_telemetry_from_path(&path).and_then(|inp| evaluate_ci_health(&inp)) {
        Ok(r) => {
            if json_out {
                print!("{}", r.to_json());
            } else {
                println!(
                    "ok: CI health report (runs={}, ok={}, fail={}, cancel={}, samples={}[w={},c={}], p95={:?}s, pool_min={}, phase3b={}, phase4={})",
                    r.total_runs,
                    r.succeeded_runs,
                    r.failed_runs,
                    r.cancelled_runs,
                    r.latency.sample_count,
                    r.latency.warm_sample_count,
                    r.latency.cold_sample_count,
                    r.latency.p95_seconds,
                    r.cost.total_pool_billed_minutes,
                    r.phase3b_exit_target_met,
                    r.phase4_ready
                );
            }
            0
        }
        Err(err) => emit_cli_err(&err, json_out),
    }
}
