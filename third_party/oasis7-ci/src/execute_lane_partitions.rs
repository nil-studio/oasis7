//! Partition layout and harness-cost validators for `oasis7-ci execute-lane` (`R1` domain-neutral).

use std::collections::{BTreeMap, BTreeSet};

use crate::arch_feature_policy::is_hex40;
use crate::execute_lane_formal::ExecuteLanePolicy;
use crate::execute_lane_validate::{is_ident_hyphen, is_rust_path_selector, is_rust_target_ident};
use crate::json_lite::JsonValue;

pub(crate) fn validate_ordinary_harness_costs(val: &JsonValue) -> Result<(), String> {
    let Some(obj) = val.as_object() else {
        return Err("invalid ordinary harness cost profile".to_string());
    };
    let fb = obj
        .get("fallback_ms")
        .and_then(JsonValue::as_int)
        .unwrap_or(0);
    if obj.len() != 4
        || obj.get("version").and_then(JsonValue::as_int) != Some(1)
        || !(1..=3_600_000).contains(&fb)
    {
        return Err("invalid ordinary harness cost profile".to_string());
    }
    let ev = obj
        .get("evidence")
        .and_then(JsonValue::as_object)
        .filter(|e| e.len() == 5)
        .ok_or("invalid ordinary harness cost evidence")?;
    let ev_ok = ["run_id", "run_attempt"].iter().all(|k| {
        ev.get(*k)
            .and_then(JsonValue::as_int)
            .is_some_and(|n| n >= 1)
    }) && ["source_sha", "tested_sha", "policy_sha"]
        .iter()
        .all(|k| ev.get(*k).and_then(JsonValue::as_str).is_some_and(is_hex40));
    if !ev_ok {
        return Err("invalid ordinary harness cost evidence".to_string());
    }
    let rows = obj
        .get("harnesses")
        .and_then(JsonValue::as_array)
        .filter(|a| !a.is_empty() && a.len() <= 4096)
        .ok_or("invalid ordinary harness cost inventory")?;
    let mut seen = BTreeSet::new();
    for item in rows {
        let r = item
            .as_object()
            .filter(|o| o.len() == 7)
            .ok_or("invalid ordinary harness cost item")?;
        let (Some(pkg), Some(kind), Some(tname), Some(var), Some(mode), Some(sel), Some(ms)) = (
            r.get("package").and_then(JsonValue::as_str),
            r.get("target_kind").and_then(JsonValue::as_str),
            r.get("target_name").and_then(JsonValue::as_str),
            r.get("variant").and_then(JsonValue::as_str),
            r.get("mode").and_then(JsonValue::as_str),
            r.get("selector").and_then(JsonValue::as_str),
            r.get("elapsed_ms").and_then(JsonValue::as_int),
        ) else {
            return Err("invalid ordinary harness cost item".to_string());
        };
        let sel_ok = if mode == "batch" {
            sel.is_empty()
        } else {
            is_rust_path_selector(sel, false)
        };
        if !is_ident_hyphen(pkg)
            || !is_ident_hyphen(tname)
            || !is_ident_hyphen(var)
            || !matches!(kind, "lib" | "bin" | "test")
            || !matches!(mode, "batch" | "filter" | "exact")
            || !sel_ok
            || !(1..=3_600_000).contains(&ms)
            || !seen.insert((pkg, kind, tname, var, mode, sel))
        {
            return Err("invalid ordinary harness cost item".to_string());
        }
    }
    Ok(())
}

pub(crate) fn ordinary_packages_support_universal_v2(
    plan: &BTreeMap<String, JsonValue>,
    anchors: &BTreeSet<String>,
    policy: &ExecuteLanePolicy,
) -> bool {
    let Some(pkgs) = plan
        .get(&policy.required_packages_key)
        .and_then(JsonValue::as_array)
        .filter(|a| !a.is_empty())
    else {
        return false;
    };
    let mut selected = BTreeSet::new();
    for p in pkgs {
        let Some(s) = p.as_str() else {
            return false;
        };
        selected.insert(s);
    }
    if selected.iter().any(|s| anchors.contains(*s)) {
        return true;
    }
    let Some(harnesses) = plan
        .get("ordinary_harness_costs")
        .and_then(JsonValue::as_object)
        .and_then(|o| o.get("harnesses"))
        .and_then(JsonValue::as_array)
    else {
        return false;
    };
    let count = harnesses
        .iter()
        .filter(|row| {
            row.as_object().is_some_and(|r| {
                r.get("package")
                    .and_then(JsonValue::as_str)
                    .is_some_and(|p| selected.contains(p))
                    && r.get("variant").and_then(JsonValue::as_str) != Some("required-full")
            })
        })
        .count();
    count >= 4
}

fn inline_dedicated_packages(scope_cfg: &BTreeMap<String, JsonValue>) -> BTreeSet<String> {
    let Some(caps) = scope_cfg
        .get("package_capabilities")
        .and_then(JsonValue::as_object)
    else {
        return BTreeSet::new();
    };
    caps.iter()
        .filter_map(|(pkg, cap)| {
            cap.as_object()
                .and_then(|o| o.get("inline_dedicated_partition"))
                .and_then(JsonValue::as_bool)
                .filter(|&b| b)
                .map(|_| pkg.clone())
        })
        .collect()
}

pub(crate) fn validate_inline_ordinary_partitions(
    plan: &BTreeMap<String, JsonValue>,
    contract: Option<&BTreeMap<String, JsonValue>>,
    scope_cfg: &BTreeMap<String, JsonValue>,
    policy: &ExecuteLanePolicy,
) -> Result<(), String> {
    let targets = plan
        .get("ordinary_fast_targets")
        .and_then(JsonValue::as_array)
        .filter(|a| !a.is_empty());
    let wasm_empty = plan
        .get(&policy.required_wasm_packages_key)
        .and_then(JsonValue::as_array)
        .is_some_and(<[JsonValue]>::is_empty);
    if plan
        .get("ordinary_partition_version")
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
        || !wasm_empty
        || targets.is_none()
    {
        return Err("invalid ordinary partition capability".to_string());
    }
    let mut pkg_set = BTreeSet::new();
    for item in targets.unwrap() {
        let Some(pkg) = item
            .as_object()
            .and_then(|o| o.get("package"))
            .and_then(JsonValue::as_str)
        else {
            return Err("invalid ordinary partition capability".to_string());
        };
        if !is_rust_target_ident(pkg) {
            return Err("invalid ordinary partition capability".to_string());
        }
        pkg_set.insert(pkg.to_string());
    }
    let packages: Vec<String> = pkg_set.into_iter().collect();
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
            .filter(|a| !a.is_empty() && a.iter().all(|v| v.as_str().is_some()))
            .ok_or(
                "ordinary partitions must cover the complete parent target inventory exactly once",
            )?
            .iter()
            .filter_map(JsonValue::as_str)
            .map(ToString::to_string)
            .collect()
    };
    let allowed: Vec<Vec<String>> = if contract.is_some() {
        let mut a = vec![vec!["all".to_string()]];
        if packages.len() >= 2 {
            a.push(packages);
        }
        a
    } else {
        let dedicated = inline_dedicated_packages(scope_cfg);
        if packages.len() >= 2 && packages.iter().all(|p| dedicated.contains(p)) {
            vec![packages]
        } else {
            vec![vec!["all".to_string()]]
        }
    };
    if !allowed.contains(&actual_parts) {
        return Err(
            "ordinary partitions must cover the complete parent target inventory exactly once"
                .to_string(),
        );
    }
    Ok(())
}
