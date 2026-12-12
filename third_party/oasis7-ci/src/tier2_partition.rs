//! Tier-2 physical dual-pool (`serial-timing-pool` vs `cpu-parallel-pool`) partition planner.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::sha256::json_escape;
use crate::tier2_health_validate::{
    emit_cli_err, ensure_nonempty_ascii, fmt_str_list, optional_bool_field, read_regular_file,
    require_ascii_str, require_int_field, validate_partition_input, validate_serial_pattern,
};
use crate::toml_lite::{TomlTable, TomlValue, parse_toml};

pub use crate::tier2_health_validate::verify_partition_invariants;

pub const SERIAL_TIMING_POOL_ID: &str = "serial-timing-pool";
pub const CPU_PARALLEL_POOL_ID: &str = "cpu-parallel-pool";
pub const SERIAL_TEST_THREADS_ARG: &str = "--test-threads=1";
pub const DEFAULT_PARALLEL_SHARD_COUNT: usize = 4;
pub const MAX_PARALLEL_SHARD_COUNT: usize = 64;
pub const DEFAULT_MAX_WALL_CLOCK_MINUTES: u64 = 90;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tier2ExecutionMode {
    Default,
    Shadow,
    CandidateFull,
}

impl Tier2ExecutionMode {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw {
            "default" => Ok(Self::Default),
            "shadow" => Ok(Self::Shadow),
            "candidate-full" | "candidate_full" => Ok(Self::CandidateFull),
            other => Err(format!("unsupported execution_mode '{other}'")),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tier2PartitionPolicy {
    pub enable_tier2_dual_pool: bool,
    pub execution_mode: Tier2ExecutionMode,
    pub serial_timing_tag_patterns: Vec<String>,
    pub serial_timing_prefix_patterns: Vec<String>,
    pub parallel_shard_count: usize,
    pub max_wall_clock_minutes: u64,
    pub require_nonempty_serial_matches: bool,
}

impl Default for Tier2PartitionPolicy {
    fn default() -> Self {
        Self {
            enable_tier2_dual_pool: false,
            execution_mode: Tier2ExecutionMode::Default,
            serial_timing_tag_patterns: Vec::new(),
            serial_timing_prefix_patterns: Vec::new(),
            parallel_shard_count: DEFAULT_PARALLEL_SHARD_COUNT,
            max_wall_clock_minutes: DEFAULT_MAX_WALL_CLOCK_MINUTES,
            require_nonempty_serial_matches: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tier2SuiteSpec {
    pub suite_id: String,
    pub binary_name: String,
    pub estimated_duration_ms: u64,
    pub timing_sensitive: bool,
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tier2PartitionInput {
    pub policy: Tier2PartitionPolicy,
    pub suites: Vec<Tier2SuiteSpec>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Tier2PartitionOptions {
    pub candidate_preview: bool,
    pub enforce_budget: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SerialSuiteAssignment {
    pub suite_id: String,
    pub binary_name: String,
    pub estimated_duration_ms: u64,
    pub routing_reasons: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SerialTimingPoolPlan {
    pub pool_id: String,
    pub cargo_test_args: Vec<String>,
    pub exclusive_cpu_isolation: bool,
    pub total_estimated_duration_ms: u64,
    pub suites: Vec<SerialSuiteAssignment>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParallelShardSuite {
    pub suite_id: String,
    pub binary_name: String,
    pub estimated_duration_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParallelShardPlan {
    pub shard_index: usize,
    pub total_estimated_duration_ms: u64,
    pub suites: Vec<ParallelShardSuite>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CpuParallelPoolPlan {
    pub pool_id: String,
    pub shard_count: usize,
    pub total_estimated_duration_ms: u64,
    pub max_shard_duration_ms: u64,
    pub shards: Vec<ParallelShardPlan>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tier2PartitionPlan {
    pub enable_tier2_dual_pool: bool,
    pub active_cutover: bool,
    pub candidate_preview: bool,
    pub rollout_mode: &'static str,
    pub discovered_suite_count: usize,
    pub serial_suite_count: usize,
    pub parallel_suite_count: usize,
    pub conservation_verified: bool,
    pub disjointness_verified: bool,
    pub critical_path_ms: u64,
    pub wall_clock_budget_ms: u64,
    pub within_wall_clock_budget: bool,
    pub unmatched_serial_patterns: Vec<String>,
    pub serial_timing_pool: SerialTimingPoolPlan,
    pub cpu_parallel_pool: CpuParallelPoolPlan,
}

impl Tier2PartitionPlan {
    #[must_use]
    pub fn to_json(&self) -> String {
        let sp = &self.serial_timing_pool;
        let serial_items = sp
            .suites
            .iter()
            .map(|s| {
                format!(
                    "      {{\"suite_id\": \"{}\", \"binary_name\": \"{}\", \"estimated_duration_ms\": {}, \"routing_reasons\": [{}]}}",
                    json_escape(&s.suite_id),
                    json_escape(&s.binary_name),
                    s.estimated_duration_ms,
                    fmt_str_list(&s.routing_reasons)
                )
            })
            .collect::<Vec<_>>()
            .join(",\n");
        let serial_body = if serial_items.is_empty() {
            "[]".to_string()
        } else {
            format!("[\n{serial_items}\n    ]")
        };
        let pp = &self.cpu_parallel_pool;
        let shard_items = pp
            .shards
            .iter()
            .map(|sh| {
                let suites_str = sh
                    .suites
                    .iter()
                    .map(|u| {
                        format!(
                            "{{\"suite_id\": \"{}\", \"binary_name\": \"{}\", \"estimated_duration_ms\": {}}}",
                            json_escape(&u.suite_id),
                            json_escape(&u.binary_name),
                            u.estimated_duration_ms
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                format!(
                    "      {{\"shard_index\": {}, \"total_estimated_duration_ms\": {}, \"suites\": [{suites_str}]}}",
                    sh.shard_index, sh.total_estimated_duration_ms
                )
            })
            .collect::<Vec<_>>()
            .join(",\n");
        let header = format!(
            "{{\n  \"valid\": true,\n  \"enable_tier2_dual_pool\": {},\n  \"active_cutover\": {},\n  \"candidate_preview\": {},\n  \"rollout_mode\": \"{}\",\n  \"discovered_suite_count\": {},\n  \"serial_suite_count\": {},\n  \"parallel_suite_count\": {},\n  \"conservation_verified\": {},\n  \"disjointness_verified\": {},\n  \"critical_path_ms\": {},\n  \"wall_clock_budget_ms\": {},\n  \"within_wall_clock_budget\": {},\n  \"unmatched_serial_patterns\": [{}],\n",
            self.enable_tier2_dual_pool,
            self.active_cutover,
            self.candidate_preview,
            json_escape(self.rollout_mode),
            self.discovered_suite_count,
            self.serial_suite_count,
            self.parallel_suite_count,
            self.conservation_verified,
            self.disjointness_verified,
            self.critical_path_ms,
            self.wall_clock_budget_ms,
            self.within_wall_clock_budget,
            fmt_str_list(&self.unmatched_serial_patterns)
        );
        format!(
            "{header}  \"serial_timing_pool\": {{\n    \"pool_id\": \"{}\",\n    \"cargo_test_args\": [{}],\n    \"exclusive_cpu_isolation\": {},\n    \"total_estimated_duration_ms\": {},\n    \"suites\": {serial_body}\n  }},\n  \"cpu_parallel_pool\": {{\n    \"pool_id\": \"{}\",\n    \"shard_count\": {},\n    \"total_estimated_duration_ms\": {},\n    \"max_shard_duration_ms\": {},\n    \"shards\": [\n{shard_items}\n    ]\n  }}\n}}\n",
            json_escape(&sp.pool_id),
            fmt_str_list(&sp.cargo_test_args),
            sp.exclusive_cpu_isolation,
            sp.total_estimated_duration_ms,
            json_escape(&pp.pool_id),
            pp.shard_count,
            pp.total_estimated_duration_ms,
            pp.max_shard_duration_ms,
        )
    }
}

pub fn load_tier2_input_from_path(path: &Path) -> Result<Tier2PartitionInput, String> {
    parse_tier2_partition_input(&read_regular_file(path, "Tier-2 input file")?)
}

const POLICY_KEYS: &[&str] = &[
    "enable_tier2_dual_pool",
    "execution_mode",
    "serial_timing_tag_patterns",
    "serial_timing_prefix_patterns",
    "parallel_shard_count",
    "max_wall_clock_minutes",
    "require_nonempty_serial_matches",
];

pub fn parse_tier2_partition_input(raw_toml: &str) -> Result<Tier2PartitionInput, String> {
    let root = parse_toml(raw_toml).map_err(|e| e.to_string())?;
    for key in root.keys() {
        if key != "suites" && key != "policy" && !POLICY_KEYS.contains(&key.as_str()) {
            return Err(format!("unknown key '{key}' in Tier-2 partition input"));
        }
    }
    let mut merged = TomlTable::new();
    for &pkey in POLICY_KEYS {
        if let Some(v) = root.get(pkey) {
            merged.insert(pkey.to_string(), v.clone());
        }
    }
    if let Some(sub_val) = root.get("policy") {
        for (k, v) in sub_val.as_table().ok_or("[policy] must be a table")? {
            if !POLICY_KEYS.contains(&k.as_str()) {
                return Err(format!("unknown key '{k}' in [policy]"));
            }
            if merged.insert(k.clone(), v.clone()).is_some() {
                return Err(format!("duplicate policy key '{k}' in input"));
            }
        }
    }
    let policy = parse_partition_policy(&merged)?;
    let suites_arr = root
        .get("suites")
        .and_then(TomlValue::as_array)
        .filter(|a| !a.is_empty())
        .ok_or("missing or empty [[suites]] array in Tier-2 partition input")?;

    let mut seen_ids = BTreeSet::new();
    let mut suites = Vec::with_capacity(suites_arr.len());
    for (idx, item) in suites_arr.iter().enumerate() {
        let scope = format!("[[suites]][{idx}]");
        let tbl = item
            .as_table()
            .ok_or_else(|| format!("{scope} must be a table"))?;
        for key in tbl.keys() {
            if !matches!(
                key.as_str(),
                "suite_id" | "binary_name" | "estimated_duration_ms" | "timing_sensitive" | "tags"
            ) {
                return Err(format!("unknown key '{key}' in {scope}"));
            }
        }
        let suite_id = require_ascii_str(tbl, "suite_id", &scope)?;
        if !seen_ids.insert(suite_id.clone()) {
            return Err(format!("duplicate suite_id '{suite_id}' in [[suites]]"));
        }
        let binary_name = require_ascii_str(tbl, "binary_name", &scope)?;
        let estimated_duration_ms =
            u64::try_from(require_int_field(tbl, "estimated_duration_ms", &scope)?)
                .map_err(|_| format!("'estimated_duration_ms' in {scope} must be >= 0"))?;
        suites.push(Tier2SuiteSpec {
            suite_id,
            binary_name,
            estimated_duration_ms,
            timing_sensitive: optional_bool_field(tbl, "timing_sensitive", false, &scope)?,
            tags: parse_ascii_str_array(tbl, "tags", &scope)?,
        });
    }
    let input = Tier2PartitionInput { policy, suites };
    validate_partition_input(&input)?;
    Ok(input)
}

fn parse_partition_policy(tbl: &TomlTable) -> Result<Tier2PartitionPolicy, String> {
    let mut p = Tier2PartitionPolicy {
        enable_tier2_dual_pool: optional_bool_field(
            tbl,
            "enable_tier2_dual_pool",
            false,
            "policy",
        )?,
        require_nonempty_serial_matches: optional_bool_field(
            tbl,
            "require_nonempty_serial_matches",
            false,
            "policy",
        )?,
        serial_timing_tag_patterns: parse_pattern_array(tbl, "serial_timing_tag_patterns")?,
        serial_timing_prefix_patterns: parse_pattern_array(tbl, "serial_timing_prefix_patterns")?,
        ..Tier2PartitionPolicy::default()
    };
    if let Some(v) = tbl.get("execution_mode") {
        p.execution_mode =
            Tier2ExecutionMode::parse(v.as_str().ok_or("'execution_mode' must be string")?)?;
    }
    if tbl.contains_key("parallel_shard_count") {
        let raw = require_int_field(tbl, "parallel_shard_count", "policy")?;
        p.parallel_shard_count = usize::try_from(raw)
            .ok()
            .filter(|c| (1..=MAX_PARALLEL_SHARD_COUNT).contains(c))
            .ok_or_else(|| {
                format!("parallel_shard_count must be in 1..={MAX_PARALLEL_SHARD_COUNT}, got {raw}")
            })?;
    }
    if tbl.contains_key("max_wall_clock_minutes") {
        let raw = require_int_field(tbl, "max_wall_clock_minutes", "policy")?;
        p.max_wall_clock_minutes = u64::try_from(raw)
            .ok()
            .filter(|m| *m >= 1)
            .ok_or("max_wall_clock_minutes must be >= 1")?;
    }
    Ok(p)
}

fn parse_pattern_array(tbl: &TomlTable, key: &str) -> Result<Vec<String>, String> {
    let patterns = parse_ascii_str_array(tbl, key, "[policy]")?;
    for pat in &patterns {
        validate_serial_pattern(pat, key)?;
    }
    Ok(patterns)
}

fn parse_ascii_str_array(tbl: &TomlTable, key: &str, scope: &str) -> Result<Vec<String>, String> {
    let Some(val) = tbl.get(key) else {
        return Ok(Vec::new());
    };
    val.as_array()
        .ok_or_else(|| format!("'{key}' in {scope} must be array"))?
        .iter()
        .enumerate()
        .map(|(idx, item)| {
            let s = item
                .as_str()
                .ok_or_else(|| format!("'{key}[{idx}]' in {scope} must be string"))?;
            ensure_nonempty_ascii(s, &format!("{key}[{idx}]"), scope)?;
            Ok(s.to_string())
        })
        .collect()
}

pub fn plan_tier2_partition(
    input: &Tier2PartitionInput,
    opts: Tier2PartitionOptions,
) -> Result<Tier2PartitionPlan, String> {
    validate_partition_input(input)?;

    let mut tag_hits = vec![0usize; input.policy.serial_timing_tag_patterns.len()];
    let mut prefix_hits = vec![0usize; input.policy.serial_timing_prefix_patterns.len()];
    let mut serial_suites = Vec::new();
    let mut parallel_candidates: Vec<&Tier2SuiteSpec> = Vec::new();

    for suite in &input.suites {
        let mut reasons = Vec::new();
        if suite.timing_sensitive {
            reasons.push("timing_sensitive".to_string());
        }
        for (i, pat) in input.policy.serial_timing_tag_patterns.iter().enumerate() {
            let matches_tag = suite.tags.iter().any(|t| {
                pat.strip_suffix('*')
                    .map_or_else(|| t == pat, |p| t.starts_with(p))
            });
            if matches_tag {
                tag_hits[i] += 1;
                reasons.push(format!("tag:{pat}"));
            }
        }
        for (i, pat) in input
            .policy
            .serial_timing_prefix_patterns
            .iter()
            .enumerate()
        {
            let p = pat.strip_suffix('*').unwrap_or(pat);
            if suite.suite_id.starts_with(p) || suite.binary_name.starts_with(p) {
                prefix_hits[i] += 1;
                reasons.push(format!("prefix:{pat}"));
            }
        }
        if !reasons.is_empty() {
            serial_suites.push(SerialSuiteAssignment {
                suite_id: suite.suite_id.clone(),
                binary_name: suite.binary_name.clone(),
                estimated_duration_ms: suite.estimated_duration_ms,
                routing_reasons: reasons,
            });
        } else {
            parallel_candidates.push(suite);
        }
    }

    serial_suites.sort_by(|a, b| {
        b.estimated_duration_ms
            .cmp(&a.estimated_duration_ms)
            .then_with(|| a.suite_id.cmp(&b.suite_id))
    });
    let mut serial_total_ms = 0u64;
    for s in &serial_suites {
        serial_total_ms = serial_total_ms
            .checked_add(s.estimated_duration_ms)
            .ok_or("serial_timing_pool duration sum overflow")?;
    }

    parallel_candidates.sort_by(|a, b| {
        b.estimated_duration_ms
            .cmp(&a.estimated_duration_ms)
            .then_with(|| a.suite_id.cmp(&b.suite_id))
    });
    let shard_count = input.policy.parallel_shard_count;
    let mut shards: Vec<ParallelShardPlan> = (0..shard_count)
        .map(|shard_index| ParallelShardPlan {
            shard_index,
            total_estimated_duration_ms: 0,
            suites: Vec::new(),
        })
        .collect();
    let mut parallel_total_ms = 0u64;
    for suite in &parallel_candidates {
        parallel_total_ms = parallel_total_ms
            .checked_add(suite.estimated_duration_ms)
            .ok_or("cpu_parallel_pool duration sum overflow")?;
        let idx = shards
            .iter()
            .min_by_key(|sh| (sh.total_estimated_duration_ms, sh.shard_index))
            .map_or(0, |sh| sh.shard_index);
        shards[idx].total_estimated_duration_ms = shards[idx]
            .total_estimated_duration_ms
            .checked_add(suite.estimated_duration_ms)
            .ok_or("parallel shard duration overflow")?;
        shards[idx].suites.push(ParallelShardSuite {
            suite_id: suite.suite_id.clone(),
            binary_name: suite.binary_name.clone(),
            estimated_duration_ms: suite.estimated_duration_ms,
        });
    }

    let max_shard_duration_ms = shards
        .iter()
        .map(|sh| sh.total_estimated_duration_ms)
        .max()
        .unwrap_or(0);
    let mut unmatched: Vec<String> = input
        .policy
        .serial_timing_tag_patterns
        .iter()
        .enumerate()
        .filter(|(i, _)| tag_hits[*i] == 0)
        .map(|(_, p)| format!("tag:{p}"))
        .collect();
    unmatched.extend(
        input
            .policy
            .serial_timing_prefix_patterns
            .iter()
            .enumerate()
            .filter(|(i, _)| prefix_hits[*i] == 0)
            .map(|(_, p)| format!("prefix:{p}")),
    );

    let critical_path_ms = serial_total_ms.max(max_shard_duration_ms);
    let wall_clock_budget_ms = input
        .policy
        .max_wall_clock_minutes
        .checked_mul(60_000)
        .ok_or("wall-clock budget overflow")?;
    let within_wall_clock_budget = critical_path_ms <= wall_clock_budget_ms;
    let candidate_preview = opts.candidate_preview
        || matches!(
            input.policy.execution_mode,
            Tier2ExecutionMode::Shadow | Tier2ExecutionMode::CandidateFull
        );
    let active_cutover = input.policy.enable_tier2_dual_pool;
    let rollout_mode = match (active_cutover, candidate_preview) {
        (true, _) => "active_cutover",
        (false, true) => "candidate_preview",
        (false, false) => "dark_advisory",
    };

    let mut plan = Tier2PartitionPlan {
        enable_tier2_dual_pool: input.policy.enable_tier2_dual_pool,
        active_cutover,
        candidate_preview,
        rollout_mode,
        discovered_suite_count: input.suites.len(),
        serial_suite_count: serial_suites.len(),
        parallel_suite_count: parallel_candidates.len(),
        conservation_verified: false,
        disjointness_verified: false,
        critical_path_ms,
        wall_clock_budget_ms,
        within_wall_clock_budget,
        unmatched_serial_patterns: unmatched,
        serial_timing_pool: SerialTimingPoolPlan {
            pool_id: SERIAL_TIMING_POOL_ID.to_string(),
            cargo_test_args: vec![SERIAL_TEST_THREADS_ARG.to_string()],
            exclusive_cpu_isolation: true,
            total_estimated_duration_ms: serial_total_ms,
            suites: serial_suites,
        },
        cpu_parallel_pool: CpuParallelPoolPlan {
            pool_id: CPU_PARALLEL_POOL_ID.to_string(),
            shard_count,
            total_estimated_duration_ms: parallel_total_ms,
            max_shard_duration_ms,
            shards,
        },
    };
    verify_partition_invariants(&input.suites, &plan)?;
    plan.conservation_verified = true;
    plan.disjointness_verified = true;

    if input.policy.require_nonempty_serial_matches && !plan.unmatched_serial_patterns.is_empty() {
        return Err(format!(
            "unmatched serial timing pattern(s) matched 0 suites: {}",
            plan.unmatched_serial_patterns.join(", ")
        ));
    }
    if opts.enforce_budget && !plan.within_wall_clock_budget {
        return Err(format!(
            "Tier-2 critical-path estimate {} ms exceeds wall-clock budget {} ms ({} minutes)",
            plan.critical_path_ms, plan.wall_clock_budget_ms, input.policy.max_wall_clock_minutes
        ));
    }
    Ok(plan)
}

pub fn cmd_partition_tier2(args: &[String]) -> i32 {
    let mut input_path: Option<PathBuf> = None;
    let mut json_out = false;
    let mut opts = Tier2PartitionOptions::default();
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
            "--candidate-preview" => opts.candidate_preview = true,
            "--enforce-budget" => opts.enforce_budget = true,
            "--json" => json_out = true,
            "--help" | "-h" => {
                println!(
                    "Usage: oasis7-ci partition-tier2 --input <tier2_suites.toml> [--candidate-preview] [--enforce-budget] [--json]"
                );
                return 0;
            }
            flag => {
                eprintln!("error: unknown argument '{flag}' for partition-tier2");
                return 2;
            }
        }
    }
    let Some(path) = input_path else {
        eprintln!("error: partition-tier2 requires --input <tier2_suites.toml>");
        return 2;
    };
    match load_tier2_input_from_path(&path).and_then(|inp| plan_tier2_partition(&inp, opts)) {
        Ok(p) => {
            if json_out {
                print!("{}", p.to_json());
            } else {
                println!(
                    "ok: Tier-2 dual-pool plan (active_cutover={}, mode={}, suites={}/[serial={}, parallel={}], critical_path_ms={}/{})",
                    p.active_cutover,
                    p.rollout_mode,
                    p.discovered_suite_count,
                    p.serial_suite_count,
                    p.parallel_suite_count,
                    p.critical_path_ms,
                    p.wall_clock_budget_ms
                );
            }
            0
        }
        Err(err) => emit_cli_err(&err, json_out),
    }
}
