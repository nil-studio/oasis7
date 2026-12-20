//! Ordinary execution-contract and required-package scope loaders for `execute_lane_validate`.

use std::collections::{BTreeMap, BTreeSet};

use crate::execute_lane_formal::ExecuteLanePolicy;
use crate::execute_lane_validate::{is_ident_hyphen, is_rust_path_selector};
use crate::json_lite::JsonValue;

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

pub(crate) fn universal_v2_anchors(scope_cfg: &BTreeMap<String, JsonValue>) -> BTreeSet<String> {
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
