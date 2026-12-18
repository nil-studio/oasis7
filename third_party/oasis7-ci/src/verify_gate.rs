//! Declarative `required-gate` and `explicit-full-gate` aggregation verifier (`R1` domain-neutral).
//!
//! Validates selected CI groups and GitHub Actions `needs` results with zero hardcoded business
//! crate or repository job literals. All group/job consolidation tiers and full-tier producer job
//! names are supplied declaratively via `--gate-policy <json>`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;

use crate::arch_feature_policy::is_hex40;
use crate::json_lite::{JsonValue, jput, jput_str, parse_json_strict};

#[derive(Debug, Clone)]
pub struct GatePolicy {
    pub baseline_group: String,
    pub select_job: String,
    pub command_center_group: String,
    pub command_center_target_job: String,
    pub legacy_doc_checker_job: String,
    pub legacy_v1_v4_doc_checker_groups: BTreeSet<String>,
    pub legacy_v3_v4_doc_checker_groups: BTreeSet<String>,
    pub legacy_consolidation_tiers: BTreeMap<i64, BTreeSet<String>>,
    pub workspace_support_group: String,
    pub workspace_support_legacy_job: String,
    pub workspace_support_other_job: String,
    pub workspace_support_other_partition: String,
    pub workspace_support_custody_partition: String,
    pub custody_node_job: String,
    pub direct_custody_jobs: Vec<String>,
    pub native_consolidated_groups: Vec<String>,
    pub native_consolidated_required_groups: BTreeSet<String>,
    pub native_consolidated_target_job: String,
    pub full_legacy_build_job: String,
    pub full_candidate_build_job: String,
    pub full_trusted_build_job: String,
    pub full_trusted_regression_job: String,
    pub full_candidate_regression_job: String,
}

fn req_str(obj: &BTreeMap<String, JsonValue>, key: &str) -> Result<String, String> {
    obj.get(key)
        .and_then(JsonValue::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(ToString::to_string)
        .ok_or_else(|| format!("missing or invalid gate policy string '{key}'"))
}

fn req_str_vec(obj: &BTreeMap<String, JsonValue>, key: &str) -> Result<Vec<String>, String> {
    let arr = obj
        .get(key)
        .and_then(JsonValue::as_array)
        .ok_or_else(|| format!("missing or invalid gate policy list '{key}'"))?;
    arr.iter()
        .map(|v| {
            v.as_str()
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .ok_or_else(|| format!("non-string element in '{key}'"))
        })
        .collect()
}

impl GatePolicy {
    pub fn from_json(val: &JsonValue) -> Result<Self, String> {
        let obj = val.as_object().ok_or("gate policy must be a JSON object")?;
        if obj.get("schema_version").and_then(JsonValue::as_int) != Some(1) {
            return Err("unsupported gate policy schema_version".to_string());
        }
        let tiers_obj = obj
            .get("legacy_consolidation_tiers")
            .and_then(JsonValue::as_object)
            .ok_or("missing legacy_consolidation_tiers")?;
        let mut tiers = BTreeMap::new();
        for v in 1..=5i64 {
            let k = v.to_string();
            let arr = tiers_obj
                .get(&k)
                .and_then(JsonValue::as_array)
                .ok_or_else(|| format!("missing legacy_consolidation_tiers['{k}']"))?;
            let mut set = BTreeSet::new();
            for item in arr {
                let s = item
                    .as_str()
                    .ok_or("non-string in legacy_consolidation_tiers")?;
                set.insert(s.to_string());
            }
            tiers.insert(v, set);
        }
        Ok(Self {
            baseline_group: req_str(obj, "baseline_group")?,
            select_job: req_str(obj, "select_job")?,
            command_center_group: req_str(obj, "command_center_group")?,
            command_center_target_job: req_str(obj, "command_center_target_job")?,
            legacy_doc_checker_job: req_str(obj, "legacy_doc_checker_job")?,
            legacy_v1_v4_doc_checker_groups: req_str_vec(obj, "legacy_v1_v4_doc_checker_groups")?
                .into_iter()
                .collect(),
            legacy_v3_v4_doc_checker_groups: req_str_vec(obj, "legacy_v3_v4_doc_checker_groups")?
                .into_iter()
                .collect(),
            legacy_consolidation_tiers: tiers,
            workspace_support_group: req_str(obj, "workspace_support_group")?,
            workspace_support_legacy_job: req_str(obj, "workspace_support_legacy_job")?,
            workspace_support_other_job: req_str(obj, "workspace_support_other_job")?,
            workspace_support_other_partition: req_str(obj, "workspace_support_other_partition")?,
            workspace_support_custody_partition: req_str(
                obj,
                "workspace_support_custody_partition",
            )?,
            custody_node_job: req_str(obj, "custody_node_job")?,
            direct_custody_jobs: req_str_vec(obj, "direct_custody_jobs")?,
            native_consolidated_groups: req_str_vec(obj, "native_consolidated_groups")?,
            native_consolidated_required_groups: req_str_vec(
                obj,
                "native_consolidated_required_groups",
            )?
            .into_iter()
            .collect(),
            native_consolidated_target_job: req_str(obj, "native_consolidated_target_job")?,
            full_legacy_build_job: req_str(obj, "full_legacy_build_job")?,
            full_candidate_build_job: req_str(obj, "full_candidate_build_job")?,
            full_trusted_build_job: req_str(obj, "full_trusted_build_job")?,
            full_trusted_regression_job: req_str(obj, "full_trusted_regression_job")?,
            full_candidate_regression_job: req_str(obj, "full_candidate_regression_job")?,
        })
    }
}

fn read_non_symlink_string(path: &PathBuf, label: &str) -> Result<String, String> {
    let meta = fs::symlink_metadata(path)
        .map_err(|e| format!("cannot stat {label} '{}': {e}", path.display()))?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(format!(
            "{label} must be a regular non-symlink file: {}",
            path.display()
        ));
    }
    fs::read_to_string(path).map_err(|e| format!("cannot read {label} '{}': {e}", path.display()))
}

fn strict_int(obj: &BTreeMap<String, JsonValue>, key: &str) -> Option<i64> {
    match obj.get(key) {
        Some(JsonValue::Int(n)) => Some(*n),
        _ => None,
    }
}

fn str_list(val: Option<&JsonValue>) -> Option<Vec<String>> {
    let arr = val?.as_array()?;
    let mut out = Vec::with_capacity(arr.len());
    for v in arr {
        out.push(v.as_str()?.to_string());
    }
    Some(out)
}

fn consolidation_overrides(
    config: &BTreeMap<String, JsonValue>,
    plan: Option<&BTreeMap<String, JsonValue>>,
    gp: &GatePolicy,
) -> Result<Option<BTreeMap<String, String>>, String> {
    let Some(plan) = plan else {
        return Ok(None);
    };
    let mut offline_v1 = false;
    if plan.contains_key("command_center_offline_version") {
        let Some(off) = strict_int(plan, "command_center_offline_version") else {
            return Err("unsupported command center offline version".to_string());
        };
        if off != 1 {
            return Err("unsupported command center offline version".to_string());
        }
        offline_v1 = true;
        let cfg_off = strict_int(config, "command_center_offline_version");
        let cc_job = config
            .get("group_jobs")
            .and_then(JsonValue::as_object)
            .and_then(|gj| gj.get(&gp.command_center_group))
            .and_then(JsonValue::as_str);
        let plan_cv = strict_int(plan, "contract_job_consolidation_version");
        if cfg_off != Some(1)
            || cc_job != Some(gp.command_center_target_job.as_str())
            || !matches!(plan_cv, Some(5 | 6))
        {
            return Err("untrusted command center offline capability".to_string());
        }
    }
    if !plan.contains_key("contract_job_consolidation_version") {
        return Ok(None);
    }
    let Some(version) = strict_int(plan, "contract_job_consolidation_version") else {
        return Err("unsupported contract job consolidation version".to_string());
    };
    if !(1..=6).contains(&version) {
        return Err("unsupported contract job consolidation version".to_string());
    }
    let Some(cfg_version) = strict_int(config, "contract_job_consolidation_version") else {
        return Err("untrusted contract job consolidation capability".to_string());
    };
    if !(1..=6).contains(&cfg_version) || version > cfg_version {
        return Err("untrusted contract job consolidation capability".to_string());
    }

    let cfg_groups = str_list(config.get("groups")).ok_or("missing configured groups")?;
    let cfg_group_set: BTreeSet<&str> = cfg_groups.iter().map(String::as_str).collect();
    let default_jobs: BTreeSet<String> = cfg_groups.iter().map(|g| g.replace('_', "-")).collect();

    let overrides_obj = config
        .get("group_jobs")
        .and_then(JsonValue::as_object)
        .filter(|m| !m.is_empty())
        .ok_or("missing consolidated group job mapping")?;

    let mut overrides = BTreeMap::new();
    for (grp, jval) in overrides_obj {
        let Some(job) = jval.as_str() else {
            return Err("invalid consolidated group job mapping".to_string());
        };
        if !cfg_group_set.contains(grp.as_str())
            || !default_jobs.contains(job)
            || job == grp.replace('_', "-")
        {
            return Err("invalid consolidated group job mapping".to_string());
        }
        overrides.insert(grp.clone(), job.to_string());
    }

    if version < cfg_version {
        let allowed = gp
            .legacy_consolidation_tiers
            .get(&version)
            .ok_or("unsupported contract job consolidation version")?;
        let mut res: BTreeMap<String, String> = overrides
            .into_iter()
            .filter(|(g, _)| allowed.contains(g))
            .collect();
        if matches!(cfg_version, 5 | 6) {
            for g in &gp.legacy_v1_v4_doc_checker_groups {
                if res.contains_key(g) {
                    res.insert(g.clone(), gp.legacy_doc_checker_job.clone());
                }
            }
            if matches!(version, 3 | 4) {
                for g in &gp.legacy_v3_v4_doc_checker_groups {
                    if res.contains_key(g) {
                        res.insert(g.clone(), gp.legacy_doc_checker_job.clone());
                    }
                }
            }
        }
        return Ok(Some(res));
    }

    if !offline_v1 {
        overrides.remove(&gp.command_center_group);
    }
    Ok(Some(overrides))
}

fn direct_workspace_support_gate_version(
    config: &BTreeMap<String, JsonValue>,
    plan: Option<&BTreeMap<String, JsonValue>>,
    gp: &GatePolicy,
) -> Result<i64, String> {
    let Some(plan) = plan else {
        return Ok(0);
    };
    if !plan.contains_key("workspace_support_direct_gate_version") {
        return Ok(0);
    }
    let Some(version) = strict_int(plan, "workspace_support_direct_gate_version") else {
        return Err("unsupported direct workspace support gate version".to_string());
    };
    if !(1..=3).contains(&version) {
        return Err("unsupported direct workspace support gate version".to_string());
    }
    let Some(cfg_version) = strict_int(config, "workspace_support_direct_gate_version") else {
        return Err("untrusted direct workspace support gate capability".to_string());
    };
    if !(1..=3).contains(&cfg_version) || version > cfg_version {
        return Err("untrusted direct workspace support gate capability".to_string());
    }

    let plan_groups = str_list(plan.get("groups")).unwrap_or_default();
    let scope = plan.get("scope").and_then(JsonValue::as_str);
    if !plan_groups.contains(&gp.workspace_support_group) {
        if version == 3 && scope != Some("explicit-full") {
            return Ok(3);
        }
        return Err("invalid direct workspace support gate plan".to_string());
    }
    if (scope == Some("explicit-full") && version != 3)
        || strict_int(plan, "workspace_support_partition_version") != Some(1)
    {
        return Err("invalid direct workspace support gate plan".to_string());
    }
    let custody_v1 = strict_int(plan, "custody_execution_version") == Some(1);
    let partitions = str_list(plan.get("workspace_support_partitions"));
    let only_other =
        partitions.as_deref() == Some(std::slice::from_ref(&gp.workspace_support_other_partition));
    if matches!(version, 1 | 3) {
        if custody_v1 || !only_other {
            return Err("invalid direct workspace support gate plan".to_string());
        }
        return Ok(version);
    }
    if custody_v1 {
        let Some(parts) = partitions else {
            return Err("invalid direct workspace support gate plan".to_string());
        };
        if !parts.contains(&gp.workspace_support_custody_partition) {
            return Err("invalid direct workspace support gate plan".to_string());
        }
        return Ok(2);
    }
    if !only_other {
        return Err("invalid direct workspace support gate plan".to_string());
    }
    Ok(2)
}

fn native_domain_consolidation_version(
    config: &BTreeMap<String, JsonValue>,
    plan: Option<&BTreeMap<String, JsonValue>>,
    gp: &GatePolicy,
) -> Result<i64, String> {
    let Some(plan) = plan else {
        return Ok(0);
    };
    if !plan.contains_key("native_domain_consolidation_version") {
        return Ok(0);
    }
    if strict_int(plan, "native_domain_consolidation_version") != Some(1) {
        return Err("unsupported native domain consolidation version".to_string());
    }
    if strict_int(config, "native_domain_consolidation_version") != Some(1) {
        return Err("untrusted native domain consolidation capability".to_string());
    }
    let groups: BTreeSet<String> = str_list(plan.get("groups"))
        .unwrap_or_default()
        .into_iter()
        .collect();
    let touches_native = gp
        .native_consolidated_groups
        .iter()
        .any(|g| groups.contains(g));
    if touches_native && !gp.native_consolidated_required_groups.is_subset(&groups) {
        return Err(
            "consolidated native domain groups require configured target domain groups".to_string(),
        );
    }
    Ok(1)
}

pub fn configured_group_jobs(
    config: &BTreeMap<String, JsonValue>,
    plan: Option<&BTreeMap<String, JsonValue>>,
    gp: &GatePolicy,
) -> Result<BTreeMap<String, String>, String> {
    let cfg_groups = str_list(config.get("groups")).ok_or("missing configured groups")?;
    let mut jobs: BTreeMap<String, String> = cfg_groups
        .into_iter()
        .map(|g| {
            let j = g.replace('_', "-");
            (g, j)
        })
        .collect();
    if let Some(ov) = consolidation_overrides(config, plan, gp)? {
        for (g, j) in ov {
            jobs.insert(g, j);
        }
    }
    let direct = direct_workspace_support_gate_version(config, plan, gp)?;
    if direct > 0 {
        let custody_v1 =
            plan.is_some_and(|p| strict_int(p, "custody_execution_version") == Some(1));
        let target_job = if direct == 2 && custody_v1 {
            gp.custody_node_job.clone()
        } else {
            gp.workspace_support_other_job.clone()
        };
        jobs.insert(gp.workspace_support_group.clone(), target_job);
    } else if strict_int(config, "workspace_support_direct_gate_version") == Some(3) {
        let plan_groups = plan
            .and_then(|p| str_list(p.get("groups")))
            .unwrap_or_default();
        if !plan_groups.contains(&gp.workspace_support_group) {
            jobs.insert(
                gp.workspace_support_group.clone(),
                gp.workspace_support_other_job.clone(),
            );
        }
    }
    if native_domain_consolidation_version(config, plan, gp)? == 1 {
        for grp in &gp.native_consolidated_groups {
            if jobs.contains_key(grp) {
                jobs.insert(grp.clone(), gp.native_consolidated_target_job.clone());
            }
        }
    }
    Ok(jobs)
}

pub fn retired_group_jobs(
    config: &BTreeMap<String, JsonValue>,
    plan: Option<&BTreeMap<String, JsonValue>>,
    gp: &GatePolicy,
) -> Result<BTreeSet<String>, String> {
    let mut retired = BTreeSet::new();
    if let Some(ov) = consolidation_overrides(config, plan, gp)? {
        let active: BTreeSet<String> = configured_group_jobs(config, plan, gp)?
            .into_values()
            .collect();
        for g in ov.keys() {
            let def_job = g.replace('_', "-");
            if !active.contains(&def_job) {
                retired.insert(def_job);
            }
        }
    }
    if direct_workspace_support_gate_version(config, plan, gp)? > 0 {
        retired.insert(gp.workspace_support_legacy_job.clone());
    }
    if native_domain_consolidation_version(config, plan, gp)? == 1 {
        for g in &gp.native_consolidated_groups {
            retired.insert(g.replace('_', "-"));
        }
    }
    Ok(retired)
}

fn need_result<'a>(needs: &'a BTreeMap<String, JsonValue>, job: &str) -> Option<&'a str> {
    needs.get(job)?.as_object()?.get("result")?.as_str()
}

pub fn validate_required_gate(
    plan: &JsonValue,
    needs_val: &JsonValue,
    group_jobs: &BTreeMap<String, String>,
    retired_jobs: &BTreeSet<String>,
    gp: &GatePolicy,
) -> Result<(), String> {
    let needs = needs_val.as_object().ok_or("invalid needs results")?;
    if needs.values().any(|v| v.as_object().is_none()) {
        return Err("invalid needs results".to_string());
    }
    if need_result(needs, &gp.select_job) != Some("success") {
        return Err("select did not succeed".to_string());
    }
    let plan_obj = plan
        .as_object()
        .ok_or("invalid selected groups, missing baseline or duplicate groups")?;
    let chosen = str_list(plan_obj.get("groups"))
        .ok_or("invalid selected groups, missing baseline or duplicate groups")?;
    let chosen_set: BTreeSet<&str> = chosen.iter().map(String::as_str).collect();
    if chosen.len() != chosen_set.len()
        || !chosen_set.contains(gp.baseline_group.as_str())
        || chosen_set.iter().any(|g| !group_jobs.contains_key(*g))
    {
        return Err("invalid selected groups, missing baseline or duplicate groups".to_string());
    }

    for (group, job) in group_jobs {
        let res = need_result(needs, job);
        let ok = if chosen_set.contains(group.as_str()) {
            res == Some("success")
        } else {
            matches!(res, Some("skipped" | "success"))
        };
        if !ok {
            return Err(format!("{group}: unexpected result {res:?}"));
        }
    }

    for job in retired_jobs {
        if !needs.contains_key(job) || need_result(needs, job) != Some("skipped") {
            return Err(format!(
                "{job}: retired consolidated job must be present and skipped"
            ));
        }
    }

    let mut expected_jobs: BTreeSet<String> = BTreeSet::new();
    expected_jobs.insert(gp.select_job.clone());
    expected_jobs.extend(group_jobs.values().cloned());
    expected_jobs.extend(retired_jobs.iter().cloned());

    if group_jobs.contains_key(&gp.workspace_support_group) {
        let direct_v2_custody = strict_int(plan_obj, "workspace_support_direct_gate_version")
            == Some(2)
            && strict_int(plan_obj, "custody_execution_version") == Some(1);
        let other_job = &gp.workspace_support_other_job;
        if needs.contains_key(other_job) && !expected_jobs.contains(other_job) {
            expected_jobs.insert(other_job.clone());
            let res = need_result(needs, other_job);
            let ok = if direct_v2_custody {
                let parts =
                    str_list(plan_obj.get("workspace_support_partitions")).unwrap_or_default();
                if parts.contains(&gp.workspace_support_other_partition) {
                    res == Some("success")
                } else {
                    res == Some("skipped")
                }
            } else {
                matches!(res, Some("skipped" | "success"))
            };
            if !ok {
                return Err(format!("{other_job}: unexpected result {res:?}"));
            }
        }
        for cjob in &gp.direct_custody_jobs {
            if needs.contains_key(cjob) && !expected_jobs.contains(cjob) {
                expected_jobs.insert(cjob.clone());
                let res = need_result(needs, cjob);
                let ok = if direct_v2_custody {
                    res == Some("success")
                } else {
                    matches!(res, Some("skipped" | "success"))
                };
                if !ok {
                    return Err(format!("{cjob}: unexpected result {res:?}"));
                }
            }
        }
    }

    for (job, entry) in needs {
        if !expected_jobs.contains(job) {
            let ok = entry
                .as_object()
                .and_then(|o| o.get("result"))
                .and_then(JsonValue::as_str)
                == Some("success");
            if !ok {
                return Err(format!(
                    "{job}: extra dependency did not explicitly succeed"
                ));
            }
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub fn validate_full_gate(
    plan: &JsonValue,
    needs_val: &JsonValue,
    group_jobs: &BTreeMap<String, String>,
    retired_jobs: &BTreeSet<String>,
    gp: &GatePolicy,
    event_name: &str,
    git_ref: &str,
    workflow_sha: &str,
    source_sha: &str,
    run_mode: &str,
) -> Result<(), String> {
    let plan_obj = plan
        .as_object()
        .ok_or("full gate requires an explicit full plan")?;
    if plan_obj.get("scope").and_then(JsonValue::as_str) != Some("explicit-full") {
        return Err("full gate requires an explicit full plan".to_string());
    }
    let expected_profile = match event_name {
        "schedule" => Some("periodic-full"),
        "workflow_dispatch" => Some("candidate-full"),
        _ => None,
    };
    if expected_profile.is_none()
        || plan_obj
            .get("execution_profile")
            .and_then(JsonValue::as_str)
            != expected_profile
        || (event_name == "workflow_dispatch" && run_mode != "full")
    {
        return Err("full profile does not match its event".to_string());
    }
    if strict_int(plan_obj, "check_inventory_version") != Some(1) {
        return Err("unsupported full check inventory".to_string());
    }
    for key in ["source_sha", "tested_sha", "policy_sha"] {
        let Some(val) = plan_obj.get(key).and_then(JsonValue::as_str) else {
            return Err(format!("invalid full identity: {key}"));
        };
        if !is_hex40(val) {
            return Err(format!("invalid full identity: {key}"));
        }
    }
    let p_src = plan_obj
        .get("source_sha")
        .and_then(JsonValue::as_str)
        .unwrap();
    let p_tst = plan_obj
        .get("tested_sha")
        .and_then(JsonValue::as_str)
        .unwrap();
    let p_pol = plan_obj
        .get("policy_sha")
        .and_then(JsonValue::as_str)
        .unwrap();
    if p_src != source_sha || p_tst != source_sha {
        return Err("full plan must test the exact source commit".to_string());
    }
    if event_name == "schedule"
        && (git_ref != "refs/heads/main" || source_sha != workflow_sha || p_pol != workflow_sha)
    {
        return Err("scheduled full identity is not the trusted main workflow".to_string());
    }

    let chosen = str_list(plan_obj.get("groups")).ok_or("full plan omitted a configured group")?;
    let chosen_set: BTreeSet<String> = chosen.into_iter().collect();
    let all_groups: BTreeSet<String> = group_jobs.keys().cloned().collect();
    if chosen_set != all_groups {
        return Err("full plan omitted a configured group".to_string());
    }

    let needs = needs_val.as_object().ok_or("invalid full needs results")?;
    if needs.values().any(|v| v.as_object().is_none()) {
        return Err("invalid full needs results".to_string());
    }
    let full_only: BTreeSet<&str> = [
        gp.full_legacy_build_job.as_str(),
        gp.full_candidate_build_job.as_str(),
        gp.full_trusted_build_job.as_str(),
        gp.full_trusted_regression_job.as_str(),
        gp.full_candidate_regression_job.as_str(),
    ]
    .into_iter()
    .collect();
    let filtered_needs: BTreeMap<String, JsonValue> = needs
        .iter()
        .filter(|(k, _)| !full_only.contains(k.as_str()))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    validate_required_gate(
        plan,
        &JsonValue::Object(filtered_needs),
        group_jobs,
        retired_jobs,
        gp,
    )?;

    let trusted_source =
        git_ref == "refs/heads/main" && source_sha == workflow_sha && p_pol == workflow_sha;
    let expected_ordinary = if trusted_source {
        (Some("skipped"), Some("success"))
    } else {
        (Some("success"), Some("skipped"))
    };
    let actual_pair = (
        need_result(needs, &gp.full_candidate_build_job),
        need_result(needs, &gp.full_trusted_build_job),
    );
    if needs.contains_key(&gp.full_legacy_build_job) {
        if need_result(needs, &gp.full_legacy_build_job) != Some("success") {
            return Err("full ordinary artifact producer did not succeed".to_string());
        }
        if (needs.contains_key(&gp.full_candidate_build_job)
            || needs.contains_key(&gp.full_trusted_build_job))
            && actual_pair != expected_ordinary
        {
            return Err(
                "full ordinary artifact producers require the exact selected producer".to_string(),
            );
        }
    } else if actual_pair != expected_ordinary {
        return Err("full ordinary artifact producer did not succeed".to_string());
    }

    let (selected, unselected) = if trusted_source {
        (
            gp.full_trusted_regression_job.as_str(),
            gp.full_candidate_regression_job.as_str(),
        )
    } else {
        (
            gp.full_candidate_regression_job.as_str(),
            gp.full_trusted_regression_job.as_str(),
        )
    };
    if need_result(needs, selected) != Some("success")
        || need_result(needs, unselected) != Some("skipped")
    {
        return Err("full tier requires exactly its selected successful producer".to_string());
    }
    Ok(())
}

pub fn cmd_verify_gate(args: &[String]) -> i32 {
    let mut plan_inline: Option<String> = None;
    let mut plan_file: Option<PathBuf> = None;
    let mut needs_inline: Option<String> = None;
    let mut needs_file: Option<PathBuf> = None;
    let mut config_path: Option<PathBuf> = None;
    let mut gate_policy_path: Option<PathBuf> = None;
    let mut full = false;
    let mut event_name = String::new();
    let mut git_ref = String::new();
    let mut workflow_sha = String::new();
    let mut source_sha = String::new();
    let mut run_mode = String::new();
    let mut json_out = false;
    let mut i = 0;

    while i < args.len() {
        match args[i].as_str() {
            "--plan" => {
                let Some(v) = args.get(i + 1) else {
                    eprintln!("error: --plan requires JSON");
                    return 2;
                };
                plan_inline = Some(v.clone());
                i += 2;
            }
            "--plan-file" => {
                let Some(v) = args.get(i + 1) else {
                    eprintln!("error: --plan-file requires a path");
                    return 2;
                };
                plan_file = Some(PathBuf::from(v));
                i += 2;
            }
            "--needs" => {
                let Some(v) = args.get(i + 1) else {
                    eprintln!("error: --needs requires JSON");
                    return 2;
                };
                needs_inline = Some(v.clone());
                i += 2;
            }
            "--needs-file" => {
                let Some(v) = args.get(i + 1) else {
                    eprintln!("error: --needs-file requires a path");
                    return 2;
                };
                needs_file = Some(PathBuf::from(v));
                i += 2;
            }
            "--config" => {
                let Some(v) = args.get(i + 1) else {
                    eprintln!("error: --config requires a path");
                    return 2;
                };
                config_path = Some(PathBuf::from(v));
                i += 2;
            }
            "--gate-policy" => {
                let Some(v) = args.get(i + 1) else {
                    eprintln!("error: --gate-policy requires a path");
                    return 2;
                };
                gate_policy_path = Some(PathBuf::from(v));
                i += 2;
            }
            "--full" => {
                full = true;
                i += 1;
            }
            "--event-name" => {
                let Some(v) = args.get(i + 1) else {
                    eprintln!("error: --event-name requires a value");
                    return 2;
                };
                event_name = v.clone();
                i += 2;
            }
            "--ref" => {
                let Some(v) = args.get(i + 1) else {
                    eprintln!("error: --ref requires a value");
                    return 2;
                };
                git_ref = v.clone();
                i += 2;
            }
            "--workflow-sha" => {
                let Some(v) = args.get(i + 1) else {
                    eprintln!("error: --workflow-sha requires a value");
                    return 2;
                };
                workflow_sha = v.clone();
                i += 2;
            }
            "--source-sha" => {
                let Some(v) = args.get(i + 1) else {
                    eprintln!("error: --source-sha requires a value");
                    return 2;
                };
                source_sha = v.clone();
                i += 2;
            }
            "--run-mode" => {
                let Some(v) = args.get(i + 1) else {
                    eprintln!("error: --run-mode requires a value");
                    return 2;
                };
                run_mode = v.clone();
                i += 2;
            }
            "--json" => {
                json_out = true;
                i += 1;
            }
            "--help" | "-h" => {
                println!(
                    "Usage: oasis7-ci verify-gate (--plan <json>|--plan-file <path>) (--needs <json>|--needs-file <path>) --config <scope.json> --gate-policy <gate_policy.json> [--full --event-name <str> --ref <str> --workflow-sha <sha> --source-sha <sha> [--run-mode <str>]] [--json]"
                );
                return 0;
            }
            other => {
                eprintln!("error: unknown argument '{other}' for verify-gate");
                return 2;
            }
        }
    }

    let run = (|| -> Result<(), String> {
        if plan_inline.is_some() == plan_file.is_some() {
            return Err("exactly one of --plan or --plan-file is required".to_string());
        }
        if needs_inline.is_some() == needs_file.is_some() {
            return Err("exactly one of --needs or --needs-file is required".to_string());
        }
        let cfg_p = config_path.ok_or("--config <path> is required")?;
        let gp_p = gate_policy_path.ok_or("--gate-policy <path> is required")?;
        let cfg_val = parse_json_strict(&read_non_symlink_string(&cfg_p, "scope config")?)?;
        let cfg_obj = cfg_val
            .as_object()
            .ok_or("scope config must be a JSON object")?;
        let gp = GatePolicy::from_json(&parse_json_strict(&read_non_symlink_string(
            &gp_p,
            "gate policy",
        )?)?)?;

        let raw_plan = match &plan_file {
            Some(p) => read_non_symlink_string(p, "plan file")?,
            None => plan_inline.unwrap(),
        };
        let plan_val = parse_json_strict(&raw_plan)?;
        let raw_needs = match &needs_file {
            Some(p) => read_non_symlink_string(p, "needs file")?,
            None => needs_inline.unwrap(),
        };
        let needs_val = parse_json_strict(&raw_needs)?;

        let jobs = configured_group_jobs(cfg_obj, plan_val.as_object(), &gp)?;
        let all_retired = retired_group_jobs(cfg_obj, plan_val.as_object(), &gp)?;
        let needs_keys: BTreeSet<String> = needs_val
            .as_object()
            .map(|m| m.keys().cloned().collect())
            .unwrap_or_default();
        let active_retired: BTreeSet<String> = all_retired
            .into_iter()
            .filter(|j| needs_keys.contains(j))
            .collect();

        if full {
            validate_full_gate(
                &plan_val,
                &needs_val,
                &jobs,
                &active_retired,
                &gp,
                &event_name,
                &git_ref,
                &workflow_sha,
                &source_sha,
                &run_mode,
            )
        } else {
            validate_required_gate(&plan_val, &needs_val, &jobs, &active_retired, &gp)
        }
    })();

    match run {
        Ok(()) => {
            if json_out {
                let mut m = BTreeMap::new();
                jput(&mut m, "passed", JsonValue::Bool(true));
                jput_str(
                    &mut m,
                    "gate",
                    if full {
                        "explicit-full-gate"
                    } else {
                        "required-gate"
                    },
                );
                println!("{}", JsonValue::Object(m).to_pretty_json());
            } else {
                println!("All selected CI groups succeeded.");
            }
            0
        }
        Err(err) => {
            if json_out {
                let mut m = BTreeMap::new();
                jput(&mut m, "passed", JsonValue::Bool(false));
                jput(&mut m, "error", JsonValue::Str(err));
                println!("{}", JsonValue::Object(m).to_pretty_json());
            } else {
                eprintln!("error: {err}");
            }
            1
        }
    }
}
