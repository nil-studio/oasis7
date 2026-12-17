//! Declarative `execute-lane` fast-plan, execution-contract, and commit-identity validators
//! (`R1` domain-neutral, zero external crates).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;

use crate::arch_feature_policy::is_hex40;
use crate::execute_lane_formal::{
    ExecuteLanePolicy, plan_str_list, validate_distfs_clippy_handoff,
    validate_private_unit_test_contract, validate_support_handoff,
};
use crate::execute_lane_partitions::{
    ordinary_packages_support_universal_v2, validate_inline_ordinary_partitions,
    validate_ordinary_harness_costs,
};
use crate::json_lite::JsonValue;

const ORDINARY_ARTIFACT_PARTITIONS: [&str; 5] = [
    "controls",
    "runtime",
    "component-libs",
    "integrations-0",
    "integrations-1",
];
const TARGETED_ORDINARY_ARTIFACT_PARTITIONS: [&str; 5] =
    ["controls", "native-0", "native-1", "native-2", "native-3"];
const COMPACT_TARGETED_ORDINARY_ARTIFACT_PARTITIONS: [&str; 3] =
    ["controls", "native-0", "native-1"];
const ALLOWED_UNCONDITIONAL_EXCEPTIONS: [&str; 2] = [
    "test execution policy changed; full features and independent retirement review required",
    "test execution policy changed; required tier locked and architecture profile compile retained",
];
const UNIT_TEST_CONTRACT_FIELDS: [&str; 5] = [
    "ordinary_unit_test_contract_version",
    "ordinary_unit_test_sources",
    "ordinary_unit_test_proof_refs",
    "ordinary_unit_test_excluded_groups",
    "ordinary_unit_test_excluded_targets",
];

pub(crate) fn is_ident_hyphen(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

pub(crate) fn is_rust_target_ident(s: &str) -> bool {
    let mut bytes = s.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

pub(crate) fn is_rust_path_selector(s: &str, trailing_colons_only: bool) -> bool {
    if trailing_colons_only {
        let Some(stripped) = s.strip_suffix("::") else {
            return false;
        };
        if stripped.is_empty() {
            return false;
        }
        return stripped.split("::").all(|seg| {
            let mut b = seg.bytes();
            b.next()
                .is_some_and(|c| c.is_ascii_alphabetic() || c == b'_')
                && b.all(|c| c.is_ascii_alphanumeric() || c == b'_')
        });
    }
    let trimmed = s.strip_suffix("::").unwrap_or(s);
    !trimmed.is_empty()
        && trimmed.split("::").all(|seg| {
            !seg.is_empty() && seg.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
        })
}

fn valid_relative_rs_paths(val: Option<&JsonValue>) -> bool {
    let Some(arr) = val.and_then(JsonValue::as_array) else {
        return false;
    };
    if arr.is_empty() {
        return false;
    }
    let mut seen = BTreeSet::new();
    for item in arr {
        let Some(p) = item.as_str() else {
            return false;
        };
        if !p.ends_with(".rs")
            || p == "build.rs"
            || p.ends_with("/build.rs")
            || p.starts_with('/')
            || p.contains('\\')
            || p.split('/').any(|part| matches!(part, "" | "." | ".."))
            || !seen.insert(p)
        {
            return false;
        }
    }
    true
}

pub fn load_required_packages_from_scope(
    scope_cfg: &BTreeMap<String, JsonValue>,
    policy: &ExecuteLanePolicy,
) -> Result<Vec<String>, String> {
    let derived: Option<Vec<String>> = scope_cfg
        .get("package_capabilities")
        .and_then(JsonValue::as_object)
        .map(|caps| {
            caps.iter()
                .filter_map(|(pkg, cap)| {
                    cap.as_object()
                        .and_then(|o| o.get("ordinary_package"))
                        .and_then(JsonValue::as_bool)
                        .filter(|&b| b)
                        .map(|_| pkg.clone())
                })
                .collect()
        });

    let validate_pkg_list = |arr: &[JsonValue]| -> Result<Vec<String>, String> {
        if arr.is_empty() {
            return Err("empty required package list".to_string());
        }
        let mut seen = BTreeSet::new();
        let mut out = Vec::with_capacity(arr.len());
        for v in arr {
            let s = v.as_str().ok_or("non-string required package")?;
            if s.is_empty() || s.chars().any(char::is_whitespace) || !seen.insert(s) {
                return Err("invalid or duplicate required package".to_string());
            }
            out.push(s.to_string());
        }
        Ok(out)
    };

    if let Some(ref drv) = derived {
        if let Some(legacy_val) = scope_cfg.get(&policy.required_packages_key) {
            let arr = legacy_val
                .as_array()
                .ok_or("invalid required_packages list in scope config")?;
            let leg = validate_pkg_list(arr)?;
            let leg_set: BTreeSet<&str> = leg.iter().map(String::as_str).collect();
            let drv_set: BTreeSet<&str> = drv.iter().map(String::as_str).collect();
            if leg_set != drv_set {
                return Err(
                    "scope config required_packages disagrees with package_capabilities"
                        .to_string(),
                );
            }
            return Ok(leg);
        }
        if drv.is_empty() {
            return Err("no ordinary_package entries in package_capabilities".to_string());
        }
        return Ok(drv.clone());
    }

    let arr = scope_cfg
        .get(&policy.required_packages_key)
        .and_then(JsonValue::as_array)
        .ok_or("scope config missing required_packages")?;
    validate_pkg_list(arr)
}

pub(crate) fn portable_required_packages(scope_cfg: &BTreeMap<String, JsonValue>) -> Vec<String> {
    let Some(caps) = scope_cfg
        .get("package_capabilities")
        .and_then(JsonValue::as_object)
    else {
        return Vec::new();
    };
    caps.iter()
        .filter_map(|(pkg, cap)| {
            cap.as_object()
                .and_then(|o| o.get("required_wasm_build"))
                .and_then(JsonValue::as_bool)
                .filter(|&b| b)
                .map(|_| pkg.clone())
        })
        .collect()
}

fn universal_v2_anchors(scope_cfg: &BTreeMap<String, JsonValue>) -> BTreeSet<String> {
    let Some(caps) = scope_cfg
        .get("package_capabilities")
        .and_then(JsonValue::as_object)
    else {
        return BTreeSet::new();
    };
    caps.iter()
        .filter_map(|(pkg, cap)| {
            cap.as_object()
                .and_then(|o| o.get("splittable_lib_harness"))
                .and_then(JsonValue::as_object)
                .and_then(|s| s.get("universal_v2_anchor"))
                .and_then(JsonValue::as_bool)
                .filter(|&b| b)
                .map(|_| pkg.clone())
        })
        .collect()
}

pub fn resolve_ordinary_execution_contract(
    plan: &BTreeMap<String, JsonValue>,
    policy: &ExecuteLanePolicy,
) -> Result<BTreeMap<String, JsonValue>, String> {
    let raw = plan
        .get("ordinary_execution_contract")
        .and_then(JsonValue::as_object)
        .ok_or(
            "missing required ordinary_execution_contract v1 (S2 plans are unsupported in S5)",
        )?;
    let expected_ver = if plan.contains_key("ordinary_default_production_binary") {
        3
    } else if plan.contains_key("ordinary_production_binary") {
        2
    } else {
        1
    };
    if raw.get("version").and_then(JsonValue::as_int) != Some(expected_ver) {
        return Err("invalid or unsupported ordinary_execution_contract".to_string());
    }
    let mode = raw
        .get("mode")
        .and_then(JsonValue::as_str)
        .ok_or("invalid or unsupported ordinary_execution_contract")?;
    if !matches!(mode, "inline" | "artifact-v1" | "artifact-v2")
        || raw
            .get("candidate_container_eligible")
            .and_then(JsonValue::as_bool)
            .is_none()
        || raw
            .get("supports_universal_v2")
            .and_then(JsonValue::as_bool)
            .is_none()
    {
        return Err("invalid or unsupported ordinary_execution_contract".to_string());
    }
    let aliases = raw
        .get("logical_harness_aliases")
        .and_then(JsonValue::as_object)
        .ok_or("invalid or unsupported ordinary_execution_contract")?;
    let mut alias_vals = BTreeSet::new();
    for (k, v) in aliases {
        let Some(vs) = v.as_str() else {
            return Err("invalid or unsupported ordinary_execution_contract".to_string());
        };
        if !is_ident_hyphen(k) || !is_ident_hyphen(vs) || !alias_vals.insert(vs) {
            return Err("invalid or unsupported ordinary_execution_contract".to_string());
        }
    }
    for list_key in [
        "artifact_partitions",
        "partitions",
        "required_wasm_packages",
        "required_host_docker_wasm_fixtures",
        "delegated_clippy",
    ] {
        let arr = raw
            .get(list_key)
            .and_then(JsonValue::as_array)
            .ok_or("invalid or unsupported ordinary_execution_contract")?;
        if list_key == "partitions" && arr.is_empty() {
            return Err("invalid or unsupported ordinary_execution_contract".to_string());
        }
        let mut seen = BTreeSet::new();
        for item in arr {
            let Some(s) = item.as_str() else {
                return Err("invalid or unsupported ordinary_execution_contract".to_string());
            };
            if s.is_empty() || !seen.insert(s) {
                return Err("invalid or unsupported ordinary_execution_contract".to_string());
            }
            if list_key == "required_host_docker_wasm_fixtures"
                && !matches!(s, "builtin_test_modules" | "provider_preview_wasm")
            {
                return Err("invalid or unsupported ordinary_execution_contract".to_string());
            }
        }
    }
    if let Some(bce) = raw.get("build_container_eligible")
        && bce.as_bool().is_none()
    {
        return Err("invalid or unsupported ordinary_execution_contract".to_string());
    }
    if let Some(hdp_val) = raw.get("host_docker_partitions") {
        let arr = hdp_val
            .as_array()
            .ok_or("invalid or unsupported ordinary_execution_contract")?;
        let mut seen = BTreeSet::new();
        for item in arr {
            let Some(s) = item.as_str() else {
                return Err("invalid or unsupported ordinary_execution_contract".to_string());
            };
            if s.is_empty() || !seen.insert(s) {
                return Err("invalid or unsupported ordinary_execution_contract".to_string());
            }
        }
    }
    if let Some(dfd_val) = raw.get("deferred_host_docker_wasm_fixtures") {
        let arr = dfd_val
            .as_array()
            .ok_or("invalid or unsupported ordinary_execution_contract")?;
        let req_fx: BTreeSet<&str> = raw["required_host_docker_wasm_fixtures"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(JsonValue::as_str)
            .collect();
        let mut seen = BTreeSet::new();
        for item in arr {
            let Some(fx) = item.as_str() else {
                return Err("invalid or unsupported ordinary_execution_contract".to_string());
            };
            if !matches!(fx, "builtin_test_modules" | "provider_preview_wasm")
                || !seen.insert(fx)
                || !req_fx.contains(fx)
            {
                return Err("invalid or unsupported ordinary_execution_contract".to_string());
            }
        }
    }
    let deferred = raw
        .get("deferred_cases")
        .and_then(JsonValue::as_object)
        .ok_or("invalid ordinary execution contract deferred cases")?;
    for (bin, names_val) in deferred {
        if !policy.deferred_formal_binaries.contains(bin) {
            return Err("invalid ordinary execution contract deferred cases".to_string());
        }
        let arr = names_val
            .as_array()
            .filter(|a| !a.is_empty())
            .ok_or("invalid ordinary execution contract deferred cases")?;
        let mut seen = BTreeSet::new();
        for n in arr {
            let Some(ns) = n.as_str() else {
                return Err("invalid ordinary execution contract deferred cases".to_string());
            };
            if !is_rust_path_selector(ns, false) || ns.ends_with("::") || !seen.insert(ns) {
                return Err("invalid ordinary execution contract deferred cases".to_string());
            }
        }
    }
    if let Some(top_def) = plan.get("formal_deferred_ordinary_cases")
        && top_def.as_object() != Some(deferred)
    {
        return Err(
            "ordinary_execution_contract.deferred_cases conflicts with top-level field".to_string(),
        );
    }
    if let Some(top_parts) = plan.get("ordinary_partitions")
        && Some(top_parts) != raw.get("partitions")
    {
        return Err(
            "ordinary_execution_contract.partitions conflicts with ordinary_partitions".to_string(),
        );
    }
    if let Some(top_ap) = plan.get("ordinary_artifact_partitions")
        && Some(top_ap) != raw.get("artifact_partitions")
    {
        return Err(
            "ordinary_execution_contract.artifact_partitions conflicts with top-level field"
                .to_string(),
        );
    }
    if let Some(top_wasm_val) = plan.get(&policy.required_wasm_packages_key) {
        let top_wasm = top_wasm_val.as_array().ok_or(
            "ordinary_execution_contract.required_wasm_packages conflicts with top-level field",
        )?;
        let mut a: Vec<&str> = top_wasm.iter().filter_map(JsonValue::as_str).collect();
        let mut b: Vec<&str> = raw["required_wasm_packages"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(JsonValue::as_str)
            .collect();
        a.sort_unstable();
        b.sort_unstable();
        if a != b || a.len() != top_wasm.len() {
            return Err(
                "ordinary_execution_contract.required_wasm_packages conflicts with top-level field"
                    .to_string(),
            );
        }
    }
    let is_inline = plan.get("ordinary_execution").and_then(JsonValue::as_str) == Some("inline");
    if is_inline != (mode == "inline") {
        return Err(
            "ordinary_execution_contract.mode conflicts with ordinary_execution".to_string(),
        );
    }
    if let Some(ver) = plan
        .get("ordinary_artifact_partition_version")
        .and_then(JsonValue::as_int)
        && matches!(ver, 1 | 2)
        && mode != format!("artifact-v{ver}")
    {
        return Err(
            "ordinary_execution_contract.mode conflicts with artifact partition version"
                .to_string(),
        );
    }
    Ok(raw.clone())
}

fn validate_required_tier_lock(plan: &BTreeMap<String, JsonValue>) -> Result<bool, String> {
    if !plan.contains_key("ordinary_required_tier_lock_version") {
        if plan.contains_key("test_tier_downgrade_paths") {
            return Err("invalid ordinary required tier lock capability".to_string());
        }
        return Ok(false);
    }
    let prof = plan
        .get("execution_profile")
        .and_then(JsonValue::as_str)
        .unwrap_or("");
    let scope = plan.get("scope").and_then(JsonValue::as_str).unwrap_or("");
    if plan
        .get("ordinary_required_tier_lock_version")
        .and_then(JsonValue::as_int)
        != Some(1)
        || plan.get("fast_plan_version").and_then(JsonValue::as_int) != Some(1)
        || !matches!(prof, "pr-fast" | "main-fast")
        || !matches!(scope, "targeted" | "full")
    {
        return Err("invalid ordinary required tier lock capability".to_string());
    }
    if let Some(dg) = plan.get("test_tier_downgrade_paths") {
        if plan.get("test_policy_changed").and_then(JsonValue::as_bool) != Some(true)
            || !valid_relative_rs_paths(Some(dg))
        {
            return Err("invalid ordinary required tier lock capability".to_string());
        }
        let dg_arr = dg.as_array().unwrap();
        let dg_vec: Vec<&str> = dg_arr.iter().filter_map(JsonValue::as_str).collect();
        let mut sorted = dg_vec.clone();
        sorted.sort_unstable();
        let pol_set: BTreeSet<&str> = plan
            .get("test_policy_paths")
            .and_then(JsonValue::as_array)
            .map(|a| a.iter().filter_map(JsonValue::as_str).collect())
            .unwrap_or_default();
        if dg_vec != sorted || dg_vec.iter().any(|p| !pol_set.contains(p)) {
            return Err("invalid ordinary required tier lock capability".to_string());
        }
    }
    Ok(true)
}

fn validate_unconditional_test_policy(
    plan: &BTreeMap<String, JsonValue>,
    scope_cfg: &BTreeMap<String, JsonValue>,
    policy: &ExecuteLanePolicy,
) -> Result<bool, String> {
    if !plan.contains_key("ordinary_unconditional_test_policy_version") {
        return Ok(false);
    }
    let prof = plan
        .get("execution_profile")
        .and_then(JsonValue::as_str)
        .unwrap_or("");
    let exc = plan
        .get("fast_plan_exceptions")
        .and_then(JsonValue::as_array);
    let has_req_grp = plan
        .get("groups")
        .and_then(JsonValue::as_array)
        .is_some_and(|a| {
            a.iter()
                .any(|v| v.as_str() == Some(policy.required_group.as_str()))
        });
    let forbidden = [
        "fast_execution_version",
        "ordinary_partition_version",
        "ordinary_fast_targets",
        "ordinary_full_fast_targets",
    ]
    .iter()
    .any(|k| plan.contains_key(*k));
    let exc_ok = exc.is_some_and(|a| {
        a.len() == 1
            && a[0]
                .as_str()
                .is_some_and(|s| ALLOWED_UNCONDITIONAL_EXCEPTIONS.contains(&s))
    });
    if plan
        .get("ordinary_unconditional_test_policy_version")
        .and_then(JsonValue::as_int)
        != Some(1)
        || scope_cfg
            .get("ordinary_unconditional_test_policy_version")
            .and_then(JsonValue::as_int)
            != Some(1)
        || plan.get("fast_plan_version").and_then(JsonValue::as_int) != Some(1)
        || plan.get("scope").and_then(JsonValue::as_str) != Some("targeted")
        || !matches!(prof, "pr-fast" | "main-fast")
        || plan.get("test_policy_changed").and_then(JsonValue::as_bool) != Some(true)
        || plan.contains_key("test_tier_downgrade_paths")
        || !exc_ok
        || !has_req_grp
        || plan.get("ordinary_execution").and_then(JsonValue::as_str) == Some("inline")
        || forbidden
        || !valid_relative_rs_paths(plan.get("test_policy_paths"))
    {
        return Err("invalid ordinary unconditional test policy capability".to_string());
    }
    Ok(true)
}

pub(crate) fn required_tier_only_policy_plan(
    plan: &BTreeMap<String, JsonValue>,
    scope_cfg: &BTreeMap<String, JsonValue>,
    policy: &ExecuteLanePolicy,
) -> bool {
    validate_required_tier_lock(plan).unwrap_or(false)
        || validate_unconditional_test_policy(plan, scope_cfg, policy).unwrap_or(false)
}

pub fn validate_fast_plan<'a>(
    plan_opt: Option<&'a BTreeMap<String, JsonValue>>,
    scope_cfg: &BTreeMap<String, JsonValue>,
    policy: &ExecuteLanePolicy,
) -> Result<Option<&'a BTreeMap<String, JsonValue>>, String> {
    let Some(plan) = plan_opt else {
        return Ok(None);
    };
    if let Some(v) = plan.get("ordinary_case_prefix_contract_version")
        && (v.as_int() != Some(1)
            || plan.get("fast_plan_version").and_then(JsonValue::as_int) != Some(1))
    {
        return Err(
            "invalid ordinary execution capability: ordinary_case_prefix_contract_version"
                .to_string(),
        );
    }
    validate_required_tier_lock(plan)?;
    validate_unconditional_test_policy(plan, scope_cfg, policy)?;

    let formal_full_only = plan.contains_key("formal_full_profiles_only_version");
    if formal_full_only
        && (plan
            .get("formal_full_profiles_only_version")
            .and_then(JsonValue::as_int)
            != Some(1)
            || !plan.contains_key("fast_plan_version"))
    {
        return Err("invalid Formal full-profile capability".to_string());
    }
    if plan.contains_key("formal_deferred_ordinary_cases") && !formal_full_only {
        return Err("deferred ordinary Formal cases require a compatible capability".to_string());
    }
    let has_risk = plan.contains_key("risk_test_inventory_version")
        || plan.contains_key("ordinary_risk_targets");
    if has_risk {
        let prof = plan
            .get("execution_profile")
            .and_then(JsonValue::as_str)
            .unwrap_or("");
        let has_req = plan
            .get("groups")
            .and_then(JsonValue::as_array)
            .is_some_and(|a| {
                a.iter()
                    .any(|v| v.as_str() == Some(policy.required_group.as_str()))
            });
        if !plan.contains_key("risk_test_inventory_version")
            || !plan.contains_key("ordinary_risk_targets")
            || !plan.contains_key("fast_plan_version")
            || plan
                .get("risk_test_inventory_version")
                .and_then(JsonValue::as_int)
                != Some(1)
            || !matches!(prof, "pr-fast" | "main-fast")
            || !has_req
            || plan.contains_key("ordinary_fast_targets")
            || plan.get("ordinary_execution").and_then(JsonValue::as_str) == Some("inline")
        {
            return Err("invalid ordinary risk target capability".to_string());
        }
    }
    let has_distfs_clippy = plan.contains_key("distfs_clippy_contract_version")
        || plan.contains_key("distfs_clippy_group");
    let has_private_unit = UNIT_TEST_CONTRACT_FIELDS
        .iter()
        .any(|k| plan.contains_key(*k));
    let has_support = [
        "ordinary_support_contract_version",
        "ordinary_support_handoffs",
        "ordinary_support_deferred",
    ]
    .iter()
    .any(|k| plan.contains_key(*k));
    let has_partitioned = [
        "ordinary_partition_version",
        "ordinary_artifact_partition_version",
        "ordinary_partitions",
        "ordinary_artifact_delivery_version",
        "ordinary_harness_costs",
        "ordinary_dynamic_partition_version",
        "ordinary_universal_sharding_version",
        "ordinary_controls_in_rust_baseline_version",
        "ordinary_wasm_group",
    ]
    .iter()
    .any(|k| plan.contains_key(*k));
    if !plan.contains_key("fast_plan_version") {
        if has_distfs_clippy {
            return Err("DistFS Clippy handoff requires a compatible fast plan".to_string());
        }
        if has_partitioned {
            return Err("ordinary partitions require a compatible fast plan".to_string());
        }
        if has_support {
            return Err("support handoff requires a compatible fast plan".to_string());
        }
        if has_private_unit {
            return Err("private unit-test contract requires a compatible fast plan".to_string());
        }
        if plan
            .get("fast_execution_version")
            .and_then(JsonValue::as_int)
            == Some(1)
        {
            return Err("inline execution requires a compatible fast plan".to_string());
        }
        return Ok(None);
    }
    let prof = plan
        .get("execution_profile")
        .and_then(JsonValue::as_str)
        .unwrap_or("");
    let scope = plan.get("scope").and_then(JsonValue::as_str).unwrap_or("");
    let groups_arr = plan
        .get("groups")
        .and_then(JsonValue::as_array)
        .ok_or("unsupported fast execution plan")?;
    let mut g_seen = BTreeSet::new();
    for g in groups_arr {
        let Some(gs) = g.as_str() else {
            return Err("unsupported fast execution plan".to_string());
        };
        if !g_seen.insert(gs) {
            return Err("unsupported fast execution plan".to_string());
        }
    }
    if let Some(tpc) = plan.get("test_policy_changed")
        && tpc.as_bool().is_none()
    {
        return Err("unsupported fast execution plan".to_string());
    }
    if plan.get("fast_plan_version").and_then(JsonValue::as_int) != Some(1)
        || !matches!(
            prof,
            "pr-fast" | "main-fast" | "periodic-full" | "candidate-full"
        )
        || !matches!(scope, "targeted" | "full" | "explicit-full")
    {
        return Err("unsupported fast execution plan".to_string());
    }

    let contract = if plan.contains_key("ordinary_execution_contract") {
        Some(resolve_ordinary_execution_contract(plan, policy)?)
    } else {
        None
    };
    if let Some(ref c) = contract
        && c.get("deferred_cases")
            .and_then(JsonValue::as_object)
            .is_some_and(|m| !m.is_empty())
        && !formal_full_only
    {
        return Err("deferred ordinary Formal cases require a compatible capability".to_string());
    }
    if formal_full_only {
        let complete = matches!(prof, "periodic-full" | "candidate-full");
        let suites = plan_str_list(plan, "formal_suites", &policy.formal_shards, complete)?;
        let shards = plan_str_list(plan, "formal_shards", &policy.formal_shards, complete)?;
        let shard_set: BTreeSet<&str> = policy.formal_shards.iter().map(String::as_str).collect();
        let suite_set: BTreeSet<&str> = suites.iter().map(String::as_str).collect();
        if complete != (scope == "explicit-full")
            || complete != g_seen.contains(policy.formal_group.as_str())
            || (complete && suite_set != shard_set)
            || (!complete && (!suites.is_empty() || !shards.is_empty()))
        {
            return Err(
                "Formal full-profile selection disagrees with execution profile".to_string(),
            );
        }
        let empty_deferred = BTreeMap::new();
        let deferred = if let Some(ref c) = contract {
            c.get("deferred_cases")
                .and_then(JsonValue::as_object)
                .ok_or("invalid deferred ordinary Formal inventory")?
        } else if let Some(raw_def) = plan.get("formal_deferred_ordinary_cases") {
            raw_def
                .as_object()
                .ok_or("invalid deferred ordinary Formal inventory")?
        } else {
            &empty_deferred
        };
        if (complete && !deferred.is_empty())
            || deferred
                .keys()
                .any(|k| !policy.deferred_formal_binaries.contains(k))
        {
            return Err("invalid deferred ordinary Formal inventory".to_string());
        }
        for names_val in deferred.values() {
            let arr = names_val
                .as_array()
                .filter(|a| !a.is_empty())
                .ok_or("invalid deferred ordinary Formal case")?;
            let mut seen = BTreeSet::new();
            for n in arr {
                let Some(ns) = n.as_str() else {
                    return Err("invalid deferred ordinary Formal case".to_string());
                };
                if !is_rust_path_selector(ns, false) || ns.ends_with("::") || !seen.insert(ns) {
                    return Err("invalid deferred ordinary Formal case".to_string());
                }
            }
        }
    }
    if let Some(fe_val) = plan.get("fast_execution_version") {
        let fe = fe_val.as_int().ok_or("invalid fast execution capability")?;
        if fe == 1 {
            if plan.get("ordinary_execution").and_then(JsonValue::as_str) != Some("inline")
                || !matches!(prof, "pr-fast" | "main-fast")
                || scope != "targeted"
                || plan.get("test_policy_changed").and_then(JsonValue::as_bool) == Some(true)
                || !g_seen.contains(policy.required_group.as_str())
                || plan
                    .get("fast_test_inventory_version")
                    .and_then(JsonValue::as_int)
                    != Some(1)
                || plan
                    .get("ordinary_fast_targets")
                    .and_then(JsonValue::as_array)
                    .is_none_or(<[JsonValue]>::is_empty)
            {
                return Err(
                    "inline execution requires a bounded ordinary fast inventory".to_string(),
                );
            }
            if plan.contains_key("rust_baseline_checks") {
                plan_str_list(
                    plan,
                    "rust_baseline_checks",
                    &policy.default_baseline_checks,
                    false,
                )?;
            }
            let cg = plan
                .get("ordinary_clippy_group")
                .and_then(JsonValue::as_str)
                .unwrap_or(policy.required_group.as_str());
            if cg != policy.required_group && cg != policy.baseline_group {
                return Err("invalid ordinary Clippy group".to_string());
            }
            if cg == policy.baseline_group && !g_seen.contains(policy.baseline_group.as_str()) {
                return Err("ordinary Clippy owner is not a selected required group".to_string());
            }
        }
    }
    if has_private_unit {
        validate_private_unit_test_contract(plan, &g_seen, policy)?;
    }
    if plan.contains_key("ordinary_controls_in_rust_baseline_version")
        || plan.contains_key("ordinary_wasm_group")
    {
        let av = plan
            .get("ordinary_artifact_partition_version")
            .and_then(JsonValue::as_int)
            .unwrap_or(0);
        if plan
            .get("ordinary_controls_in_rust_baseline_version")
            .and_then(JsonValue::as_int)
            != Some(1)
            || !matches!(av, 1 | 2)
            || plan.contains_key("fast_execution_version")
            || plan.get("ordinary_execution").and_then(JsonValue::as_str) == Some("inline")
            || plan
                .get("ordinary_clippy_group")
                .and_then(JsonValue::as_str)
                != Some(policy.baseline_group.as_str())
            || plan.get("ordinary_wasm_group").and_then(JsonValue::as_str)
                != Some(policy.baseline_group.as_str())
            || !g_seen.contains(policy.baseline_group.as_str())
            || !g_seen.contains(policy.required_group.as_str())
        {
            return Err("invalid ordinary controls in rust-baseline capability".to_string());
        }
    }
    if has_support {
        validate_support_handoff(plan, &g_seen, policy)?;
    }
    if has_distfs_clippy {
        validate_distfs_clippy_handoff(plan, contract.as_ref(), &g_seen, scope_cfg, policy)?;
    }
    if let Some(hc) = plan.get("ordinary_harness_costs") {
        if plan
            .get("ordinary_artifact_partition_version")
            .and_then(JsonValue::as_int)
            != Some(2)
        {
            return Err("ordinary harness costs require artifact v2".to_string());
        }
        validate_ordinary_harness_costs(hc)?;
    }
    if let Some(dv) = plan.get("ordinary_dynamic_partition_version")
        && (dv.as_int() != Some(1)
            || plan
                .get("ordinary_artifact_partition_version")
                .and_then(JsonValue::as_int)
                != Some(2)
            || !plan.contains_key("ordinary_harness_costs"))
    {
        return Err("invalid ordinary dynamic partition capability".to_string());
    }
    if let Some(deliv) = plan.get("ordinary_artifact_delivery_version") {
        let dv = deliv
            .as_int()
            .filter(|v| matches!(*v, 1 | 2))
            .ok_or("invalid ordinary artifact delivery capability")?;
        if plan
            .get("ordinary_artifact_partition_version")
            .and_then(JsonValue::as_int)
            != Some(dv)
        {
            return Err("invalid ordinary artifact delivery capability".to_string());
        }
    }
    let anchors = universal_v2_anchors(scope_cfg);
    let mut universal_v2 = false;
    if let Some(uv) = plan.get("ordinary_universal_sharding_version") {
        if uv.as_int() != Some(1)
            || plan
                .get("ordinary_artifact_partition_version")
                .and_then(JsonValue::as_int)
                != Some(2)
            || plan
                .get("ordinary_artifact_delivery_version")
                .and_then(JsonValue::as_int)
                != Some(2)
            || !plan.contains_key("ordinary_harness_costs")
            || !matches!(scope, "targeted" | "full")
            || !matches!(prof, "pr-fast" | "main-fast")
            || plan
                .get("test_policy_changed")
                .and_then(JsonValue::as_bool)
                .is_none()
            || !ordinary_packages_support_universal_v2(plan, &anchors, policy)
        {
            return Err("invalid ordinary universal sharding capability".to_string());
        }
        universal_v2 = true;
    }
    if let Some(ref c) = contract
        && c.get("supports_universal_v2").and_then(JsonValue::as_bool) != Some(universal_v2)
    {
        return Err(
            "ordinary_execution_contract.supports_universal_v2 conflicts with plan capabilities"
                .to_string(),
        );
    }
    if let Some(av_val) = plan.get("ordinary_artifact_partition_version") {
        let av = av_val
            .as_int()
            .filter(|v| matches!(*v, 1 | 2))
            .ok_or("invalid complete ordinary artifact partitions")?;
        if plan.contains_key("ordinary_partition_version")
            || plan.contains_key("fast_execution_version")
            || plan.get("ordinary_execution").and_then(JsonValue::as_str) == Some("inline")
            || !g_seen.contains(policy.required_group.as_str())
        {
            return Err("invalid complete ordinary artifact partitions".to_string());
        }
        let strip_controls = plan
            .get("ordinary_controls_in_rust_baseline_version")
            .and_then(JsonValue::as_int)
            == Some(1);
        let mk_layout = |raw_parts: &[&str]| -> Vec<String> {
            raw_parts
                .iter()
                .filter(|&&p| p != "controls" || !strip_controls)
                .map(|s| (*s).to_string())
                .collect()
        };
        let actual_parts: Vec<String> = if let Some(ref c) = contract {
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
        let mut allowed = vec![mk_layout(if av == 1 {
            &ORDINARY_ARTIFACT_PARTITIONS
        } else {
            &TARGETED_ORDINARY_ARTIFACT_PARTITIONS
        })];
        if av == 2
            && plan
                .get("ordinary_dynamic_partition_version")
                .and_then(JsonValue::as_int)
                == Some(1)
            && scope == "targeted"
            && (plan.get("test_policy_changed").and_then(JsonValue::as_bool) == Some(false)
                || required_tier_only_policy_plan(plan, scope_cfg, policy))
        {
            allowed.push(mk_layout(&COMPACT_TARGETED_ORDINARY_ARTIFACT_PARTITIONS));
        }
        if let Some(ref c) = contract {
            let art_parts: Vec<String> = c["artifact_partitions"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(JsonValue::as_str)
                .map(ToString::to_string)
                .collect();
            if !allowed.contains(&art_parts) {
                return Err("unsupported ordinary artifact partition layout".to_string());
            }
            if actual_parts != art_parts {
                return Err("invalid complete ordinary artifact partitions".to_string());
            }
        } else if !allowed.contains(&actual_parts) {
            return Err("invalid complete ordinary artifact partitions".to_string());
        }

        let pol_req = scope_cfg
            .get("targeted_policy_required_packages")
            .and_then(JsonValue::as_object);
        let host_pkgs: Vec<&str> = pol_req
            .and_then(|o| o.get("runtime_host_packages"))
            .and_then(JsonValue::as_array)
            .map(|a| a.iter().filter_map(JsonValue::as_str).collect())
            .unwrap_or_default();
        let viewer_pkg = pol_req
            .and_then(|o| o.get("viewer_runtime_package"))
            .and_then(JsonValue::as_str)
            .unwrap_or("");
        let req_pkgs_arr = plan
            .get(&policy.required_packages_key)
            .and_then(JsonValue::as_array);
        let targeted_policy = scope == "targeted"
            && matches!(prof, "pr-fast" | "main-fast")
            && plan.get("test_policy_changed").and_then(JsonValue::as_bool) == Some(true)
            && !plan.contains_key("ordinary_fast_targets")
            && !plan.contains_key("ordinary_full_fast_targets")
            && !host_pkgs.is_empty()
            && !viewer_pkg.is_empty()
            && req_pkgs_arr.is_some_and(|arr| {
                let s: BTreeSet<&str> = arr.iter().filter_map(JsonValue::as_str).collect();
                host_pkgs.iter().any(|hp| s.contains(hp))
                    && s.iter().any(|p| anchors.contains(*p))
                    && s.contains(viewer_pkg)
            });

        if av == 1 && !matches!(scope, "full" | "explicit-full") && !targeted_policy {
            return Err("invalid complete ordinary artifact partitions".to_string());
        }
        if av == 2 {
            let deliv_v2 = plan
                .get("ordinary_artifact_delivery_version")
                .and_then(JsonValue::as_int)
                == Some(2);
            let scope_ok = scope == "targeted" || (scope == "full" && deliv_v2);
            let tpc_ok = plan.get("test_policy_changed").and_then(JsonValue::as_bool)
                == Some(false)
                || universal_v2;
            let req_pkgs_intersect = req_pkgs_arr.is_some_and(|a| {
                a.iter()
                    .filter_map(JsonValue::as_str)
                    .any(|p| anchors.contains(p))
            });
            if !scope_ok
                || !matches!(prof, "pr-fast" | "main-fast")
                || !tpc_ok
                || req_pkgs_arr.is_none()
                || (!req_pkgs_intersect && !universal_v2)
                || plan.contains_key("ordinary_fast_targets")
                || plan.contains_key("ordinary_full_fast_targets")
            {
                return Err("invalid complete ordinary artifact partitions".to_string());
            }
        }
    } else if has_partitioned {
        validate_inline_ordinary_partitions(plan, contract.as_ref(), scope_cfg, policy)?;
    }
    Ok(Some(plan))
}

fn git_head_sha(repo_root: &Path) -> Result<String, String> {
    let out = Command::new("git")
        .args(["-C", repo_root.to_str().unwrap_or("."), "rev-parse", "HEAD"])
        .output()
        .map_err(|e| format!("failed to invoke git rev-parse HEAD: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git rev-parse HEAD failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

pub fn validate_plan_identity(
    plan_opt: Option<&BTreeMap<String, JsonValue>>,
    scope_cfg: &BTreeMap<String, JsonValue>,
    policy: &ExecuteLanePolicy,
    repo_root: &Path,
    head_sha_override: Option<&str>,
    source_sha_override: Option<&str>,
) -> Result<(), String> {
    let Some(plan) = validate_fast_plan(plan_opt, scope_cfg, policy)? else {
        return Ok(());
    };
    let arch = match plan.get("architecture") {
        Some(v) => v
            .as_object()
            .ok_or("invalid execution architecture identity")?,
        None => &BTreeMap::new(),
    };
    let tested_actual = match head_sha_override {
        Some(s) => s.to_string(),
        None => git_head_sha(repo_root)?,
    };
    let source_env = std::env::var("SOURCE_SHA").ok();
    let source_actual = source_sha_override
        .or(source_env.as_deref())
        .unwrap_or(&tested_actual);

    for (key, actual) in [
        ("tested", tested_actual.as_str()),
        ("source", source_actual),
    ] {
        let top_field = format!("{key}_sha");
        let mut claims = Vec::new();
        if let Some(v) = plan.get(&top_field) {
            claims.push(v);
        }
        if let Some(v) = arch.get(key) {
            claims.push(v);
        }
        if claims.is_empty()
            || claims
                .iter()
                .any(|c| c.as_str().is_none_or(|s| !is_hex40(s) || s != actual))
        {
            return Err(format!("execution plan {key} commit mismatch"));
        }
    }
    Ok(())
}

pub fn required_packages(
    plan_opt: Option<&BTreeMap<String, JsonValue>>,
    scope_cfg: &BTreeMap<String, JsonValue>,
    policy: &ExecuteLanePolicy,
) -> Result<Vec<String>, String> {
    let mut inventory = load_required_packages_from_scope(scope_cfg, policy)?;
    let Some(plan) = validate_fast_plan(plan_opt, scope_cfg, policy)? else {
        return Ok(inventory);
    };
    let has_req_group = plan
        .get("groups")
        .and_then(JsonValue::as_array)
        .is_some_and(|a| {
            a.iter()
                .any(|v| v.as_str() == Some(policy.required_group.as_str()))
        });
    if !has_req_group {
        return Err("ordinary build is not selected by plan".to_string());
    }
    let scope = plan.get("scope").and_then(JsonValue::as_str).unwrap_or("");
    let prof = plan
        .get("execution_profile")
        .and_then(JsonValue::as_str)
        .unwrap_or("");
    let is_full = matches!(scope, "full" | "explicit-full")
        || matches!(prof, "periodic-full" | "candidate-full");
    if plan.get("test_policy_changed").and_then(JsonValue::as_bool) == Some(true) && is_full {
        let arr = plan
            .get(&policy.required_packages_key)
            .and_then(JsonValue::as_array)
            .filter(|a| !a.is_empty())
            .ok_or_else(|| {
                format!(
                    "invalid execution selection: {}",
                    policy.required_packages_key
                )
            })?;
        let mut seen = BTreeSet::new();
        for item in arr {
            let s = item.as_str().filter(|s| !s.is_empty()).ok_or_else(|| {
                format!(
                    "invalid execution selection: {}",
                    policy.required_packages_key
                )
            })?;
            if !seen.insert(s) {
                return Err(format!(
                    "invalid execution selection: {}",
                    policy.required_packages_key
                ));
            }
        }
        return Ok(inventory);
    }

    let mut effective_plan = plan.clone();
    let root_pkg = &policy.umbrella_root_package;
    let plan_has_root = plan
        .get(&policy.required_packages_key)
        .and_then(JsonValue::as_array)
        .is_some_and(|a| a.iter().any(|v| v.as_str() == Some(root_pkg.as_str())));
    if !inventory.contains(root_pkg) && plan_has_root {
        if matches!(scope, "full" | "explicit-full") {
            let filtered: Vec<JsonValue> = plan[&policy.required_packages_key]
                .as_array()
                .unwrap()
                .iter()
                .filter(|v| v.as_str() != Some(root_pkg.as_str()))
                .cloned()
                .collect();
            effective_plan.insert(
                policy.required_packages_key.clone(),
                JsonValue::Array(filtered),
            );
        } else if scope == "targeted"
            && (plan.contains_key("fast_test_inventory_version")
                || (plan.get("test_policy_changed").and_then(JsonValue::as_bool) == Some(true)
                    && plan.contains_key("ordinary_artifact_delivery_version")))
        {
            inventory.push(root_pkg.clone());
        }
    }
    let selected = plan_str_list(
        &effective_plan,
        &policy.required_packages_key,
        &inventory,
        true,
    )?;
    if is_full { Ok(inventory) } else { Ok(selected) }
}
