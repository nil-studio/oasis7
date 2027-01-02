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

#[path = "execute_lane_formal_handoff.rs"]
mod handoff;
pub(crate) use handoff::{
    validate_distfs_clippy_handoff, validate_private_unit_test_contract, validate_support_handoff,
};
