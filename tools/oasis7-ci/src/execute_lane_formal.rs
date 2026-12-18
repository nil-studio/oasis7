//! Declarative `execute-lane` policy, `formal-plan` selector/aggregator, and Formal `shards`
//! physical shard resolver (`R1` domain-neutral, zero external crates).

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::Path;

use crate::arch_feature_policy::is_hex40;
use crate::json_lite::{JsonValue, parse_json_strict};

#[derive(Debug, Clone)]
pub struct ExecuteLanePolicy {
    pub required_group: String,
    pub required_packages_key: String,
    pub required_wasm_packages_key: String,
    pub umbrella_root_package: String,
    pub top_baseline_group: String,
    pub baseline_group: String,
    pub distfs_group: String,
    pub workspace_support_group: String,
    pub formal_group: String,
    pub formal_core_groups: BTreeSet<String>,
    pub formal_shards: Vec<String>,
    pub formal_select_job: String,
    pub formal_builder_jobs: (String, String),
    pub formal_runner_job: String,
    pub default_baseline_checks: Vec<String>,
    pub deferred_formal_binaries: BTreeSet<String>,
    pub expanded_policy_features: Vec<String>,
}

fn req_str(obj: &BTreeMap<String, JsonValue>, key: &str) -> Result<String, String> {
    obj.get(key)
        .and_then(JsonValue::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(ToString::to_string)
        .ok_or_else(|| format!("missing or invalid execute-lane policy string '{key}'"))
}

fn req_str_vec(obj: &BTreeMap<String, JsonValue>, key: &str) -> Result<Vec<String>, String> {
    let arr = obj
        .get(key)
        .and_then(JsonValue::as_array)
        .ok_or_else(|| format!("missing or invalid execute-lane policy list '{key}'"))?;
    arr.iter()
        .map(|v| {
            v.as_str()
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .ok_or_else(|| format!("non-string element in '{key}'"))
        })
        .collect()
}

impl ExecuteLanePolicy {
    pub fn from_json(val: &JsonValue) -> Result<Self, String> {
        let obj = val
            .as_object()
            .ok_or("execute-lane policy must be a JSON object")?;
        if obj.get("schema_version").and_then(JsonValue::as_int) != Some(1) {
            return Err("unsupported execute-lane policy schema_version".to_string());
        }
        let builders = req_str_vec(obj, "formal_builder_jobs")?;
        if builders.len() != 2 {
            return Err("formal_builder_jobs must list exactly 2 builder jobs".to_string());
        }
        let formal_shards = req_str_vec(obj, "formal_shards")?;
        if formal_shards.is_empty() {
            return Err("formal_shards must not be empty".to_string());
        }
        Ok(Self {
            required_group: req_str(obj, "required_group")?,
            required_packages_key: req_str(obj, "required_packages_key")?,
            required_wasm_packages_key: req_str(obj, "required_wasm_packages_key")?,
            umbrella_root_package: req_str(obj, "umbrella_root_package")?,
            top_baseline_group: obj
                .get("top_baseline_group")
                .and_then(JsonValue::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or("baseline")
                .to_string(),
            baseline_group: req_str(obj, "baseline_group")?,
            distfs_group: req_str(obj, "distfs_group")?,
            workspace_support_group: req_str(obj, "workspace_support_group")?,
            formal_group: req_str(obj, "formal_group")?,
            formal_core_groups: req_str_vec(obj, "formal_core_groups")?
                .into_iter()
                .collect(),
            formal_shards,
            formal_select_job: req_str(obj, "formal_select_job")?,
            formal_builder_jobs: (builders[0].clone(), builders[1].clone()),
            formal_runner_job: req_str(obj, "formal_runner_job")?,
            default_baseline_checks: req_str_vec(obj, "default_baseline_checks")?,
            deferred_formal_binaries: req_str_vec(obj, "deferred_formal_binaries")?
                .into_iter()
                .collect(),
            expanded_policy_features: req_str_vec(obj, "expanded_policy_features")?,
        })
    }

    pub fn load(path: &Path) -> Result<Self, String> {
        let raw = fs::read_to_string(path)
            .map_err(|e| format!("cannot read lane policy '{}': {e}", path.display()))?;
        let val = parse_json_strict(&raw)?;
        Self::from_json(&val)
    }
}

pub fn plan_str_list(
    plan: &BTreeMap<String, JsonValue>,
    key: &str,
    inventory: &[String],
    nonempty: bool,
) -> Result<Vec<String>, String> {
    let arr = plan
        .get(key)
        .and_then(JsonValue::as_array)
        .ok_or_else(|| format!("invalid execution selection: {key}"))?;
    if nonempty && arr.is_empty() {
        return Err(format!("invalid execution selection: {key}"));
    }
    let inv_set: BTreeSet<&str> = inventory.iter().map(String::as_str).collect();
    let mut seen = BTreeSet::new();
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let s = item
            .as_str()
            .ok_or_else(|| format!("invalid execution selection: {key}"))?;
        if !seen.insert(s) || !inv_set.contains(s) {
            return Err(format!("invalid execution selection: {key}"));
        }
        out.push(s.to_string());
    }
    Ok(out)
}

pub fn formal_plan_selected(
    plan: &BTreeMap<String, JsonValue>,
    scope_config: &BTreeMap<String, JsonValue>,
    policy: &ExecuteLanePolicy,
) -> Result<bool, String> {
    let known_groups_arr = scope_config
        .get("groups")
        .and_then(JsonValue::as_array)
        .ok_or("scope config missing 'groups' list")?;
    let mut known_groups = BTreeSet::new();
    for g in known_groups_arr {
        let s = g.as_str().ok_or("non-string group in scope config")?;
        known_groups.insert(s);
    }
    let plan_groups_arr = plan
        .get("groups")
        .and_then(JsonValue::as_array)
        .ok_or("plan missing 'groups' list")?;
    let mut plan_groups = BTreeSet::new();
    for g in plan_groups_arr {
        let s = g.as_str().ok_or("non-string group in plan")?;
        plan_groups.insert(s);
    }
    if known_groups.contains(policy.formal_group.as_str()) {
        return Ok(plan_groups.contains(policy.formal_group.as_str()));
    }
    let scope = plan.get("scope").and_then(JsonValue::as_str).unwrap_or("");
    let intersects_core = plan_groups
        .iter()
        .any(|g| policy.formal_core_groups.contains(*g));
    Ok(scope == "full" || intersects_core)
}

pub fn formal_plan_aggregate(
    selected: bool,
    needs: &BTreeMap<String, JsonValue>,
    policy: &ExecuteLanePolicy,
) -> Result<&'static str, String> {
    let job_res = |job: &str| -> Option<&str> {
        needs
            .get(job)
            .and_then(JsonValue::as_object)
            .and_then(|o| o.get("result"))
            .and_then(JsonValue::as_str)
    };
    if job_res(&policy.formal_select_job) != Some("success") {
        return Err("formal selection failed".to_string());
    }
    let b0 = job_res(&policy.formal_builder_jobs.0);
    let b1 = job_res(&policy.formal_builder_jobs.1);
    if selected {
        if !matches!(
            (b0, b1),
            (Some("success"), Some("skipped")) | (Some("skipped"), Some("success"))
        ) {
            return Err("formal builders require exactly one success and one skipped".to_string());
        }
    } else if (b0, b1) != (Some("skipped"), Some("skipped")) {
        return Err("unselected formal builders must both be skipped".to_string());
    }
    let expected_runner = if selected { "success" } else { "skipped" };
    if job_res(&policy.formal_runner_job) != Some(expected_runner) {
        return Err(format!(
            "{}: expected {expected_runner}",
            policy.formal_runner_job
        ));
    }
    Ok(if selected { "passed" } else { "not_selected" })
}

pub fn append_formal_github_output(
    github_output: &Path,
    output_key: &str,
    selected: bool,
) -> Result<(), String> {
    let mut f = OpenOptions::new()
        .create(true)
        .append(true)
        .open(github_output)
        .map_err(|e| {
            format!(
                "cannot open github-output '{}': {e}",
                github_output.display()
            )
        })?;
    writeln!(
        f,
        "{output_key}={}",
        if selected { "true" } else { "false" }
    )
    .map_err(|e| format!("cannot write github-output: {e}"))
}

pub fn formal_suites(
    validated_fast_plan: Option<&BTreeMap<String, JsonValue>>,
    policy: &ExecuteLanePolicy,
) -> Result<Vec<String>, String> {
    let Some(plan) = validated_fast_plan else {
        return Ok(policy.formal_shards.clone());
    };
    let selected = plan_str_list(plan, "formal_suites", &policy.formal_shards, false)?;
    let has_formal_group = plan
        .get("groups")
        .and_then(JsonValue::as_array)
        .is_some_and(|arr| {
            arr.iter()
                .any(|v| v.as_str() == Some(policy.formal_group.as_str()))
        });
    if selected.is_empty() == has_formal_group {
        return Err("formal suite selection disagrees with selected groups".to_string());
    }
    let profile = plan
        .get("execution_profile")
        .and_then(JsonValue::as_str)
        .unwrap_or("");
    if plan
        .get("formal_full_profiles_only_version")
        .and_then(JsonValue::as_int)
        == Some(1)
        && matches!(profile, "pr-fast" | "main-fast")
    {
        return Ok(selected);
    }
    let scope = plan.get("scope").and_then(JsonValue::as_str).unwrap_or("");
    if matches!(scope, "full" | "explicit-full")
        || matches!(profile, "periodic-full" | "candidate-full")
    {
        if selected.is_empty() {
            return Err("complete profile is missing formal suites".to_string());
        }
        return Ok(policy.formal_shards.clone());
    }
    Ok(selected)
}

pub fn merge_formal_configuration(
    candidate: &BTreeMap<String, JsonValue>,
    trusted_opt: Option<&BTreeMap<String, JsonValue>>,
    policy: &ExecuteLanePolicy,
) -> Result<BTreeMap<String, JsonValue>, String> {
    let Some(trusted) = trusted_opt else {
        return Ok(candidate.clone());
    };
    if trusted.get("schema_version").and_then(JsonValue::as_int) != Some(2)
        || candidate.get("schema_version").and_then(JsonValue::as_int) != Some(2)
    {
        return Err("unsupported trusted Formal inventory schema".to_string());
    }
    let mut result = trusted.clone();
    let shard_set: BTreeSet<&str> = policy.formal_shards.iter().map(String::as_str).collect();

    let mut owners: BTreeMap<(String, String), (String, JsonValue)> = BTreeMap::new();
    let t_suites = trusted
        .get("suites")
        .and_then(JsonValue::as_object)
        .ok_or("trusted Formal config missing suites")?;
    for (suite, entries_val) in t_suites {
        let entries = entries_val
            .as_array()
            .ok_or("trusted suite entries must be array")?;
        for entry in entries {
            let e_obj = entry.as_object().ok_or("suite entry must be object")?;
            let bin = e_obj
                .get("binary")
                .and_then(JsonValue::as_str)
                .ok_or("suite entry missing binary")?;
            let name = e_obj
                .get("name")
                .and_then(JsonValue::as_str)
                .ok_or("suite entry missing name")?;
            owners.insert(
                (bin.to_string(), name.to_string()),
                (suite.clone(), entry.clone()),
            );
        }
    }

    let c_suites = candidate
        .get("suites")
        .and_then(JsonValue::as_object)
        .ok_or("candidate Formal config missing suites")?;
    let mut candidate_cases = BTreeSet::new();
    let mut merged_suites = t_suites.clone();
    for (suite, entries_val) in c_suites {
        if !shard_set.contains(suite.as_str()) {
            return Err(format!("unknown logical Formal suite: {suite}"));
        }
        let entries = entries_val
            .as_array()
            .ok_or("candidate suite entries must be array")?;
        for entry in entries {
            let e_obj = entry.as_object().ok_or("suite entry must be object")?;
            let bin = e_obj
                .get("binary")
                .and_then(JsonValue::as_str)
                .ok_or("suite entry missing binary")?
                .to_string();
            let name = e_obj
                .get("name")
                .and_then(JsonValue::as_str)
                .ok_or("suite entry missing name")?
                .to_string();
            let key = (bin, name);
            if !candidate_cases.insert(key.clone()) {
                return Err(format!(
                    "duplicate candidate Formal case: ({}, {})",
                    key.0, key.1
                ));
            }
            if let Some((prev_suite, prev_entry)) = owners.get(&key) {
                if prev_suite != suite || prev_entry != entry {
                    return Err(format!(
                        "candidate changes a trusted Formal case identity: ({}, {})",
                        key.0, key.1
                    ));
                }
            } else {
                let arr = merged_suites
                    .entry(suite.clone())
                    .or_insert_with(|| JsonValue::Array(Vec::new()));
                if let JsonValue::Array(v) = arr {
                    v.push(entry.clone());
                }
                owners.insert(key, (suite.clone(), entry.clone()));
            }
        }
    }
    result.insert("suites".to_string(), JsonValue::Object(merged_suites));

    for key in [
        "binary_dependencies",
        "script_dependencies",
        "shell_tests",
        "legacy_ignored_filters",
        "auxiliary_entries",
    ] {
        if let Some(c_map) = candidate.get(key).and_then(JsonValue::as_object) {
            let mut r_map = result
                .get(key)
                .and_then(JsonValue::as_object)
                .cloned()
                .unwrap_or_default();
            for (owner, c_entries_val) in c_map {
                let c_entries = c_entries_val
                    .as_array()
                    .ok_or_else(|| format!("'{key}' entry must be array"))?;
                let mut combined = r_map
                    .get(owner)
                    .and_then(JsonValue::as_array)
                    .map(<[JsonValue]>::to_vec)
                    .unwrap_or_default();
                for item in c_entries {
                    if !combined.contains(item) {
                        combined.push(item.clone());
                    }
                }
                r_map.insert(owner.clone(), JsonValue::Array(combined));
            }
            result.insert(key.to_string(), JsonValue::Object(r_map));
        }
    }

    let c_env_batches = candidate
        .get("environment_formal_batches")
        .and_then(JsonValue::as_object)
        .ok_or("candidate missing environment_formal_batches")?;
    let mut r_env_batches = result
        .get("environment_formal_batches")
        .and_then(JsonValue::as_object)
        .cloned()
        .unwrap_or_default();
    for (bin, suite_val) in c_env_batches {
        if let Some(prev) = r_env_batches.get(bin)
            && prev != suite_val
        {
            return Err(format!(
                "candidate changes a trusted Formal batch owner: {bin}"
            ));
        }
        r_env_batches.insert(bin.clone(), suite_val.clone());
    }
    result.insert(
        "environment_formal_batches".to_string(),
        JsonValue::Object(r_env_batches),
    );

    if let Some(c_case_shards) = candidate.get("case_shards").and_then(JsonValue::as_object) {
        let mut r_case_shards = result
            .get("case_shards")
            .and_then(JsonValue::as_object)
            .cloned()
            .unwrap_or_default();
        for (bin, entries_val) in c_case_shards {
            let c_entries = entries_val
                .as_object()
                .ok_or("case_shards binary entry must be object")?;
            let mut r_entries = r_case_shards
                .get(bin)
                .and_then(JsonValue::as_object)
                .cloned()
                .unwrap_or_default();
            for (k, v) in c_entries {
                r_entries.insert(k.clone(), v.clone());
            }
            r_case_shards.insert(bin.clone(), JsonValue::Object(r_entries));
        }
        result.insert("case_shards".to_string(), JsonValue::Object(r_case_shards));
    }

    Ok(result)
}

pub fn formal_shards(
    validated_fast_plan: Option<&BTreeMap<String, JsonValue>>,
    candidate_config: &BTreeMap<String, JsonValue>,
    trusted_config: Option<&BTreeMap<String, JsonValue>>,
    policy: &ExecuteLanePolicy,
) -> Result<Vec<String>, String> {
    let selected: BTreeSet<String> = formal_suites(validated_fast_plan, policy)?
        .into_iter()
        .collect();
    let config = merge_formal_configuration(candidate_config, trusted_config, policy)?;
    let suites_obj = config
        .get("suites")
        .and_then(JsonValue::as_object)
        .ok_or("Formal config missing suites")?;
    let overrides = config.get("case_shards").and_then(JsonValue::as_object);

    let mut shards = BTreeSet::new();
    for (suite, entries_val) in suites_obj {
        if !selected.contains(suite) {
            continue;
        }
        let entries = entries_val
            .as_array()
            .ok_or("suite entries must be array")?;
        for entry in entries {
            let e_obj = entry.as_object().ok_or("suite entry must be object")?;
            let bin = e_obj
                .get("binary")
                .and_then(JsonValue::as_str)
                .ok_or("suite entry missing binary")?;
            let name = e_obj
                .get("name")
                .and_then(JsonValue::as_str)
                .ok_or("suite entry missing name")?;
            let target_shard = overrides
                .and_then(|ov| ov.get(bin))
                .and_then(JsonValue::as_object)
                .and_then(|m| m.get(name))
                .and_then(JsonValue::as_str)
                .unwrap_or(suite.as_str());
            shards.insert(target_shard.to_string());
        }
    }

    if let Some(shell_tests) = config.get("shell_tests").and_then(JsonValue::as_object) {
        for (suite, entries_val) in shell_tests {
            if selected.contains(suite) && entries_val.as_array().is_some_and(|a| !a.is_empty()) {
                shards.insert(suite.clone());
            }
        }
    }

    if let Some(env_batches) = config
        .get("environment_formal_batches")
        .and_then(JsonValue::as_object)
    {
        for (bin, suite_val) in env_batches {
            let Some(suite) = suite_val.as_str() else {
                continue;
            };
            if selected.contains(suite) {
                shards.insert(suite.to_string());
                let mut explicit = BTreeSet::new();
                for entries_val in suites_obj.values() {
                    if let Some(entries) = entries_val.as_array() {
                        for entry in entries {
                            if let Some(eo) = entry.as_object()
                                && eo.get("binary").and_then(JsonValue::as_str) == Some(bin)
                                && let Some(nm) = eo.get("name").and_then(JsonValue::as_str)
                            {
                                explicit.insert(nm.to_string());
                            }
                        }
                    }
                }
                if let Some(bin_ov) = overrides
                    .and_then(|ov| ov.get(bin))
                    .and_then(JsonValue::as_object)
                {
                    for (name, shard_val) in bin_ov {
                        if !explicit.contains(name)
                            && let Some(sh) = shard_val.as_str()
                        {
                            shards.insert(sh.to_string());
                        }
                    }
                }
            }
        }
    }

    let known_shards: BTreeSet<&str> = policy.formal_shards.iter().map(String::as_str).collect();
    if shards.iter().any(|s| !known_shards.contains(s.as_str())) {
        return Err("unknown physical Formal shard".to_string());
    }
    if let Some(plan) = validated_fast_plan
        && plan.contains_key("formal_shards")
    {
        let expected: BTreeSet<String> =
            plan_str_list(plan, "formal_shards", &policy.formal_shards, false)?
                .into_iter()
                .collect();
        if !shards.is_subset(&expected) {
            return Err("Formal coverage requires a shard outside the trusted plan".to_string());
        }
    }

    Ok(policy
        .formal_shards
        .iter()
        .filter(|s| shards.contains(*s))
        .cloned()
        .collect())
}

pub(crate) fn validate_support_handoff(
    plan: &BTreeMap<String, JsonValue>,
    g_seen: &BTreeSet<&str>,
    policy: &ExecuteLanePolicy,
) -> Result<(), String> {
    if plan
        .get("ordinary_support_contract_version")
        .and_then(JsonValue::as_int)
        != Some(1)
        || plan
            .get("fast_execution_version")
            .and_then(JsonValue::as_int)
            != Some(1)
        || plan.get("ordinary_execution").and_then(JsonValue::as_str) != Some("inline")
        || plan
            .get("ordinary_clippy_group")
            .and_then(JsonValue::as_str)
            != Some(policy.baseline_group.as_str())
    {
        return Err("invalid ordinary support handoff capability or Clippy owner".to_string());
    }
    let mut sets: Vec<BTreeSet<String>> = Vec::with_capacity(3);
    for field in [
        "ordinary_support_handoffs",
        "ordinary_support_deferred",
        "workspace_support_profiles",
    ] {
        let arr = plan
            .get(field)
            .and_then(JsonValue::as_array)
            .ok_or_else(|| format!("invalid ordinary support profile inventory: {field}"))?;
        if field == "ordinary_support_handoffs" && arr.is_empty() {
            return Err(format!(
                "invalid ordinary support profile inventory: {field}"
            ));
        }
        let mut s = BTreeSet::new();
        for item in arr {
            let Some(name) = item.as_str() else {
                return Err(format!(
                    "invalid ordinary support profile inventory: {field}"
                ));
            };
            if name.is_empty()
                || !name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
                || !s.insert(name.to_string())
            {
                return Err(format!(
                    "invalid ordinary support profile inventory: {field}"
                ));
            }
        }
        sets.push(s);
    }
    let (handoffs, deferred, remaining) = (&sets[0], &sets[1], &sets[2]);
    let has_ws_grp = g_seen.contains(policy.workspace_support_group.as_str());
    if !handoffs.is_disjoint(deferred)
        || !handoffs.is_disjoint(remaining)
        || !deferred.is_disjoint(remaining)
        || remaining.is_empty() == has_ws_grp
    {
        return Err("ordinary support profiles have overlapping or missing owners".to_string());
    }
    let targets = plan
        .get("ordinary_fast_targets")
        .and_then(JsonValue::as_array)
        .ok_or("support handoff is missing ordinary targets")?;
    let mut t_objs = Vec::with_capacity(targets.len());
    for t in targets {
        t_objs.push(
            t.as_object()
                .ok_or("support handoff is missing ordinary targets")?,
        );
    }
    for owner in handoffs {
        let selected: Vec<&&BTreeMap<String, JsonValue>> = t_objs
            .iter()
            .filter(|t| t.get("package").and_then(JsonValue::as_str) == Some(owner.as_str()))
            .collect();
        let has_lib = selected
            .iter()
            .any(|t| t.get("target_kind").and_then(JsonValue::as_str) == Some("lib"));
        let all_default_unfeatured = selected.iter().all(|t| {
            t.get("default_features").and_then(JsonValue::as_bool) == Some(true)
                && t.get("features")
                    .and_then(JsonValue::as_array)
                    .is_some_and(<[JsonValue]>::is_empty)
        });
        if !has_lib || !all_default_unfeatured {
            return Err("support handoff requires the same complete default library".to_string());
        }
    }
    Ok(())
}

type TargetTriple = (String, String, String);

fn load_distfs_clippy_targets(
    scope_cfg: &BTreeMap<String, JsonValue>,
) -> Result<(BTreeSet<TargetTriple>, BTreeSet<TargetTriple>), String> {
    if scope_cfg
        .get("distfs_clippy_contract_version")
        .and_then(JsonValue::as_int)
        != Some(1)
    {
        return Err("invalid DistFS Clippy capability".to_string());
    }
    let keys_arr = scope_cfg
        .get("distfs_clippy_target_keys")
        .and_then(JsonValue::as_array)
        .filter(|a| !a.is_empty())
        .ok_or("invalid DistFS Clippy target keys")?;
    let mut keys: Vec<&str> = Vec::with_capacity(keys_arr.len());
    for k in keys_arr {
        let s = k
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("invalid DistFS Clippy target keys")?;
        keys.push(s);
    }
    let mut sorted_keys = keys.clone();
    sorted_keys.sort_unstable();
    sorted_keys.dedup();
    if keys != sorted_keys {
        return Err("invalid DistFS Clippy target keys".to_string());
    }
    let inventory = scope_cfg
        .get("ordinary_fast_targets")
        .and_then(JsonValue::as_object)
        .ok_or("invalid DistFS Clippy target keys")?;

    let mut fl_set = BTreeSet::new();
    if let Some(fl_val) = scope_cfg.get("distfs_clippy_featureless_target_keys") {
        let fl_arr = fl_val
            .as_array()
            .ok_or("invalid DistFS Clippy featureless target keys")?;
        let mut fl_vec: Vec<&str> = Vec::with_capacity(fl_arr.len());
        for fk in fl_arr {
            let s = fk
                .as_str()
                .ok_or("invalid DistFS Clippy featureless target keys")?;
            if !keys.contains(&s) {
                return Err("invalid DistFS Clippy featureless target keys".to_string());
            }
            fl_vec.push(s);
            fl_set.insert(s);
        }
        let mut fl_sorted = fl_vec.clone();
        fl_sorted.sort_unstable();
        fl_sorted.dedup();
        if fl_vec != fl_sorted {
            return Err("invalid DistFS Clippy featureless target keys".to_string());
        }
    }

    let mut identities = BTreeSet::new();
    let mut featureless = BTreeSet::new();
    for key in &keys {
        let t = inventory
            .get(*key)
            .and_then(JsonValue::as_object)
            .ok_or_else(|| format!("invalid DistFS Clippy target: {key}"))?;
        let pkg = t
            .get("package")
            .and_then(JsonValue::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| format!("invalid DistFS Clippy target: {key}"))?;
        let kind = t
            .get("target_kind")
            .and_then(JsonValue::as_str)
            .filter(|s| matches!(*s, "lib" | "test"))
            .ok_or_else(|| format!("invalid DistFS Clippy target: {key}"))?;
        let name = t
            .get("target_name")
            .and_then(JsonValue::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| format!("invalid DistFS Clippy target: {key}"))?;
        let feats: Option<Vec<&str>> = t
            .get("features")
            .and_then(JsonValue::as_array)
            .and_then(|a| a.iter().map(JsonValue::as_str).collect());
        let feats_ok = match feats.as_deref() {
            Some(["test_tier_required"]) => true,
            Some([]) if fl_set.contains(key) => true,
            _ => false,
        };
        if t.get("default_features").and_then(JsonValue::as_bool) != Some(false) || !feats_ok {
            return Err(format!("invalid DistFS Clippy target: {key}"));
        }
        let id = (pkg.to_string(), kind.to_string(), name.to_string());
        if !identities.insert(id.clone()) {
            return Err("duplicate DistFS Clippy target identity".to_string());
        }
        if fl_set.contains(key) {
            featureless.insert(id);
        }
    }
    Ok((identities, featureless))
}

pub(crate) fn validate_distfs_clippy_handoff(
    plan: &BTreeMap<String, JsonValue>,
    contract: Option<&BTreeMap<String, JsonValue>>,
    g_seen: &BTreeSet<&str>,
    scope_cfg: &BTreeMap<String, JsonValue>,
    policy: &ExecuteLanePolicy,
) -> Result<(), String> {
    let (distfs_targets, featureless_ids) = load_distfs_clippy_targets(scope_cfg)?;
    let mut expected_delegated: Vec<String> = distfs_targets
        .iter()
        .map(|(p, k, n)| format!("{p}:{k}:{n}"))
        .collect();
    expected_delegated.sort();
    let expected_pkgs: Vec<String> = distfs_targets
        .iter()
        .map(|(p, _, _)| p.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();

    let actual_parts: Vec<String> = if let Some(c) = contract {
        c["partitions"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(JsonValue::as_str)
            .map(ToString::to_string)
            .collect()
    } else {
        plan.get("ordinary_partitions")
            .and_then(JsonValue::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(JsonValue::as_str)
                    .map(ToString::to_string)
                    .collect()
            })
            .unwrap_or_default()
    };

    if let Some(c) = contract {
        let deleg: Vec<String> = c["delegated_clippy"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(JsonValue::as_str)
            .map(ToString::to_string)
            .collect();
        if deleg != expected_delegated {
            return Err("invalid complete native DistFS Clippy handoff".to_string());
        }
    }

    let arch = plan.get("architecture").and_then(JsonValue::as_object);
    let arch_ok = arch.is_some_and(|a| {
        a.get("build_policy_version").and_then(JsonValue::as_int) == Some(1)
            && a.get("build_policy").and_then(JsonValue::as_str) == Some("ordinary-targets")
            && a.get("mode").and_then(JsonValue::as_str) == Some("targeted")
            && a.get("consumer_groups")
                .and_then(JsonValue::as_object)
                .and_then(|cg| cg.get(&policy.distfs_group))
                .is_some_and(|v| match v {
                    JsonValue::Bool(b) => *b,
                    JsonValue::Array(arr) => !arr.is_empty(),
                    _ => false,
                })
    });
    let prof = plan
        .get("execution_profile")
        .and_then(JsonValue::as_str)
        .unwrap_or("");
    let is_empty_arr = |k: &str| {
        plan.get(k)
            .and_then(JsonValue::as_array)
            .is_some_and(<[JsonValue]>::is_empty)
    };
    let targets = plan
        .get("ordinary_fast_targets")
        .and_then(JsonValue::as_array);

    if plan
        .get("distfs_clippy_contract_version")
        .and_then(JsonValue::as_int)
        != Some(1)
        || plan.get("distfs_clippy_group").and_then(JsonValue::as_str)
            != Some(policy.baseline_group.as_str())
        || plan
            .get("fast_execution_version")
            .and_then(JsonValue::as_int)
            != Some(1)
        || plan.get("ordinary_execution").and_then(JsonValue::as_str) != Some("inline")
        || plan
            .get("ordinary_clippy_group")
            .and_then(JsonValue::as_str)
            != Some(policy.baseline_group.as_str())
        || plan
            .get("ordinary_partition_version")
            .and_then(JsonValue::as_int)
            != Some(1)
        || actual_parts != expected_pkgs
        || plan.get("scope").and_then(JsonValue::as_str) != Some("targeted")
        || !matches!(prof, "pr-fast" | "main-fast")
        || plan.get("test_policy_changed").and_then(JsonValue::as_bool) != Some(false)
        || !is_empty_arr("fast_plan_exceptions")
        || !is_empty_arr("formal_suites")
        || !is_empty_arr(&policy.required_wasm_packages_key)
        || !g_seen.contains(policy.distfs_group.as_str())
        || !g_seen.contains(policy.baseline_group.as_str())
        || !g_seen.contains(policy.required_group.as_str())
        || !arch_ok
        || targets.is_none_or(|a| a.len() != distfs_targets.len())
    {
        return Err("invalid complete native DistFS Clippy handoff".to_string());
    }

    let mut actual_ids = BTreeSet::new();
    for item in targets.unwrap() {
        let t = item
            .as_object()
            .ok_or("invalid complete native DistFS Clippy handoff")?;
        let pkg = t
            .get("package")
            .and_then(JsonValue::as_str)
            .ok_or("invalid complete native DistFS Clippy handoff")?;
        let kind = t
            .get("target_kind")
            .and_then(JsonValue::as_str)
            .ok_or("invalid complete native DistFS Clippy handoff")?;
        let name = t
            .get("target_name")
            .and_then(JsonValue::as_str)
            .ok_or("invalid complete native DistFS Clippy handoff")?;
        let id = (pkg.to_string(), kind.to_string(), name.to_string());
        let feats: Option<Vec<&str>> = t
            .get("features")
            .and_then(JsonValue::as_array)
            .and_then(|a| a.iter().map(JsonValue::as_str).collect());
        let feats_ok = match feats.as_deref() {
            Some(["test_tier_required"]) => true,
            Some([]) if featureless_ids.contains(&id) => true,
            _ => false,
        };
        if t.get("default_features").and_then(JsonValue::as_bool) != Some(false) || !feats_ok {
            return Err("invalid complete native DistFS Clippy handoff".to_string());
        }
        actual_ids.insert(id);
    }
    if actual_ids != distfs_targets {
        return Err("invalid complete native DistFS Clippy handoff".to_string());
    }
    Ok(())
}

pub(crate) fn validate_private_unit_test_contract(
    plan: &BTreeMap<String, JsonValue>,
    g_seen: &BTreeSet<&str>,
    policy: &ExecuteLanePolicy,
) -> Result<(), String> {
    let required_fields = [
        "ordinary_unit_test_contract_version",
        "ordinary_unit_test_sources",
        "ordinary_unit_test_proof_refs",
        "ordinary_unit_test_excluded_groups",
        "ordinary_unit_test_excluded_targets",
    ];
    let prof = plan
        .get("execution_profile")
        .and_then(JsonValue::as_str)
        .unwrap_or("");
    let is_empty_arr = |k: &str| {
        plan.get(k)
            .and_then(JsonValue::as_array)
            .is_some_and(<[JsonValue]>::is_empty)
    };
    let expected_groups: BTreeSet<&str> = [
        policy.top_baseline_group.as_str(),
        policy.baseline_group.as_str(),
        policy.required_group.as_str(),
    ]
    .into_iter()
    .collect();
    let targets = plan
        .get("ordinary_fast_targets")
        .and_then(JsonValue::as_array);
    let single_lib_target = targets.and_then(|a| {
        if a.len() == 1 {
            a[0].as_object()
                .filter(|t| t.get("target_kind").and_then(JsonValue::as_str) == Some("lib"))
        } else {
            None
        }
    });

    if required_fields.iter().any(|k| !plan.contains_key(*k))
        || plan
            .get("ordinary_unit_test_contract_version")
            .and_then(JsonValue::as_int)
            != Some(1)
        || plan.get("scope").and_then(JsonValue::as_str) != Some("targeted")
        || !matches!(prof, "pr-fast" | "main-fast")
        || plan.get("test_policy_changed").and_then(JsonValue::as_bool) != Some(false)
        || !is_empty_arr("fast_plan_exceptions")
        || plan
            .get("fast_execution_version")
            .and_then(JsonValue::as_int)
            != Some(1)
        || plan.get("ordinary_execution").and_then(JsonValue::as_str) != Some("inline")
        || plan
            .get("ordinary_clippy_group")
            .and_then(JsonValue::as_str)
            != Some(policy.baseline_group.as_str())
        || *g_seen != expected_groups
        || !is_empty_arr("formal_suites")
        || !is_empty_arr(&policy.required_wasm_packages_key)
        || single_lib_target.is_none()
    {
        return Err("invalid private unit-test execution contract".to_string());
    }

    let t0 = single_lib_target.unwrap();
    let owner = t0
        .get("package")
        .and_then(JsonValue::as_str)
        .filter(|s| !s.is_empty())
        .ok_or("incomplete private unit-test source evidence")?;
    let t0_name = t0
        .get("target_name")
        .and_then(JsonValue::as_str)
        .filter(|s| !s.is_empty())
        .ok_or("incomplete private unit-test source evidence")?;

    let req_pkgs_ok = plan
        .get(&policy.required_packages_key)
        .and_then(JsonValue::as_array)
        .is_some_and(|a| a.len() == 1 && a[0].as_str() == Some(owner));
    let inputs = plan
        .get("ordinary_unit_test_sources")
        .and_then(JsonValue::as_object)
        .filter(|m| !m.is_empty())
        .ok_or("incomplete private unit-test source evidence")?;
    let inputs_ok = inputs.iter().all(|(path, pkg_val)| {
        pkg_val.as_str() == Some(owner)
            && path.ends_with(".rs")
            && !path.starts_with('/')
            && !path.contains('\\')
            && !path.split('/').any(|p| matches!(p, "" | "." | ".."))
            && path.chars().all(|c| (c as u32) >= 32)
    });

    let refs_arr = plan
        .get("ordinary_unit_test_proof_refs")
        .and_then(JsonValue::as_array)
        .filter(|a| !a.is_empty())
        .ok_or("incomplete private unit-test source evidence")?;
    let mut ref_set = BTreeSet::new();
    for r in refs_arr {
        let Some(rs) = r.as_str() else {
            return Err("incomplete private unit-test source evidence".to_string());
        };
        if !is_hex40(rs) || !ref_set.insert(rs) {
            return Err("incomplete private unit-test source evidence".to_string());
        }
    }
    let arch = plan
        .get("architecture")
        .and_then(JsonValue::as_object)
        .ok_or("incomplete private unit-test source evidence")?;
    let must_refs = [
        plan.get("source_sha").and_then(JsonValue::as_str),
        plan.get("tested_sha").and_then(JsonValue::as_str),
        arch.get("base").and_then(JsonValue::as_str),
    ];
    let refs_cover = must_refs
        .iter()
        .all(|opt| opt.is_some_and(|s| ref_set.contains(s)));

    let excluded_arr = plan
        .get("ordinary_unit_test_excluded_groups")
        .and_then(JsonValue::as_array)
        .ok_or("incomplete private unit-test source evidence")?;
    let mut excl_seen = BTreeSet::new();
    for eg in excluded_arr {
        let Some(gs) = eg.as_str() else {
            return Err("incomplete private unit-test source evidence".to_string());
        };
        if gs == policy.baseline_group
            || gs == policy.required_group
            || !policy.formal_core_groups.contains(gs)
            || !excl_seen.insert(gs)
        {
            return Err("incomplete private unit-test source evidence".to_string());
        }
    }

    let omitted_arr = plan
        .get("ordinary_unit_test_excluded_targets")
        .and_then(JsonValue::as_array)
        .ok_or("incomplete private unit-test source evidence")?;
    let omitted_ok = omitted_arr.iter().all(|item| {
        let Some(obj) = item.as_object() else {
            return false;
        };
        if obj.len() != 3 {
            return false;
        }
        let (Some(op), Some(okind), Some(oname)) = (
            obj.get("package").and_then(JsonValue::as_str),
            obj.get("target_kind").and_then(JsonValue::as_str),
            obj.get("target_name").and_then(JsonValue::as_str),
        ) else {
            return false;
        };
        !op.is_empty()
            && !oname.is_empty()
            && matches!(okind, "lib" | "test")
            && (op, okind, oname) != (owner, "lib", t0_name)
    });

    if !req_pkgs_ok || !inputs_ok || !refs_cover || !omitted_ok {
        return Err("incomplete private unit-test source evidence".to_string());
    }
    Ok(())
}
