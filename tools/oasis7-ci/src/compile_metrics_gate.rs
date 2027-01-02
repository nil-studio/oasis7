//! Domain-neutral compile-metrics regression gate (`oasis7-ci compile-metrics-gate`).
//!
//! Enforces compile-metrics V2 (and unversioned legacy V1 cold-only) comparison invariants,
//! measurement identity agreement, Git commit OID provenance, finite non-negative metric
//! validation, and regression percentage thresholds with zero external crates (`R2`).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::json_lite::{JsonValue, parse_json_strict};
use crate::sha256::json_escape;

const IDENTITY_FIELDS: &[&str] = &[
    "package",
    "binary",
    "check_only",
    "no_default_features",
    "warm_check_enabled",
];
const LEGACY_IDENTITY_FIELDS: &[&str] = &["package", "binary", "check_only", "no_default_features"];
const KNOWN_METRICS: &[&str] = &[
    "package_count",
    "cargo_check_seconds",
    "cargo_build_release_seconds",
    "release_binary_bytes",
    "cargo_check_warm_seconds",
];

#[path = "compile_metrics_gate_args.rs"]
mod args;
use args::*;

pub fn cmd_compile_metrics_gate(args: &[String]) -> i32 {
    let parsed = match parse_args(args) {
        Ok(Some(a)) => a,
        Ok(None) => return 0,
        Err((code, msg)) => {
            eprintln!("{msg}");
            return code;
        }
    };

    let raw = match read_non_symlink(&parsed.comparison_path) {
        Ok(s) => s,
        Err(err) => {
            println!("gate: FAIL: {err}");
            return 1;
        }
    };
    let doc = match parse_json_strict(&raw) {
        Ok(v) => v,
        Err(err) => {
            println!("gate: FAIL: invalid comparison JSON: {err}");
            return 1;
        }
    };
    let Some(comparison) = doc.as_object() else {
        println!("gate: FAIL: comparison must be a JSON object");
        return 1;
    };

    let current = comparison.get("current");
    let baseline = comparison.get("baseline").filter(|v| !v.is_null());
    let mut failures: Vec<String> = Vec::new();
    let v2 = match comparison.get("schema_version") {
        None => false,
        Some(JsonValue::Int(2)) => true,
        Some(_) => {
            failures.push("comparison schema_version must be 2".to_string());
            true
        }
    };

    let mut validate_payload_schema = |metrics: Option<&JsonValue>, label: &str| {
        let Some(m) = metrics.and_then(JsonValue::as_object) else {
            return;
        };
        if v2 {
            match m.get("schema_version") {
                None => failures.push(format!("{label} metrics is missing schema_version 2")),
                Some(JsonValue::Int(2)) => {}
                Some(_) => failures.push(format!("{label} metrics schema_version must be 2")),
            }
            match m.get("warm_check_enabled") {
                None => failures.push(format!("{label} metrics is missing warm_check_enabled")),
                Some(JsonValue::Bool(_)) => {}
                Some(_) => failures.push(format!("{label} warm_check_enabled must be a boolean")),
            }
            match m.get("cargo_check_warm_seconds") {
                None => {
                    failures.push(format!(
                        "{label} metrics is missing cargo_check_warm_seconds"
                    ));
                }
                Some(warm_val) => {
                    if let Some(enabled) = m.get("warm_check_enabled").and_then(JsonValue::as_bool)
                    {
                        if enabled {
                            if !is_finite_non_negative_number(warm_val) {
                                failures.push(format!(
                                    "{label} cargo_check_warm_seconds must be a finite non-negative number when enabled"
                                ));
                            }
                        } else if !warm_val.is_null() {
                            failures.push(format!(
                                "{label} cargo_check_warm_seconds must be null when warm_check_enabled is false"
                            ));
                        }
                    }
                }
            }
        } else if [
            "schema_version",
            "warm_check_enabled",
            "cargo_check_warm_seconds",
        ]
        .iter()
        .any(|f| m.contains_key(*f))
        {
            failures.push(format!("legacy {label} metrics must be cold-only"));
        }
    };

    validate_payload_schema(current, "current");
    validate_payload_schema(baseline, "baseline");

    let mut validate_v2_metrics = |metrics: Option<&JsonValue>, label: &str| {
        if !v2 {
            return;
        }
        let Some(m) = metrics.and_then(JsonValue::as_object) else {
            return;
        };
        for field in ["package_count", "cargo_check_seconds"] {
            match m.get(field) {
                None => failures.push(format!("{label} metrics is missing {field}")),
                Some(v) if !is_finite_non_negative_number(v) => {
                    failures.push(format!(
                        "{label} metrics {field} must be a finite non-negative number"
                    ));
                }
                _ => {}
            }
        }
        let check_only = m.get("check_only").and_then(JsonValue::as_bool);
        for field in ["cargo_build_release_seconds", "release_binary_bytes"] {
            match m.get(field) {
                None => failures.push(format!("{label} metrics is missing {field}")),
                Some(v) => {
                    if check_only == Some(true) {
                        if !v.is_null() {
                            failures.push(format!(
                                "{label} metrics {field} must be null for check-only measurements"
                            ));
                        }
                    } else if check_only == Some(false) && !is_finite_non_negative_number(v) {
                        failures.push(format!(
                            "{label} metrics {field} must be a finite non-negative number"
                        ));
                    }
                }
            }
        }
        for field in ["wasmtime_present", "wasm_executor_present"] {
            match m.get(field) {
                None => failures.push(format!("{label} metrics is missing {field}")),
                Some(JsonValue::Bool(_)) => {}
                Some(_) => failures.push(format!("{label} metrics {field} must be a boolean")),
            }
        }
    };

    validate_v2_metrics(current, "current");
    validate_v2_metrics(baseline, "baseline");

    if !v2
        && comparison
            .get("measurement_identity")
            .and_then(JsonValue::as_object)
            .is_some_and(|id| id.contains_key("warm_check_enabled"))
    {
        failures.push("legacy comparison must not include warm identity".to_string());
    }
    if parsed.max_cargo_check_warm_pct.is_some() && !v2 {
        failures.push("warm threshold requires V2 metrics".to_string());
    }

    let (oid_length, repository_head) = if parsed.skip_git_check {
        let len = current
            .and_then(JsonValue::as_object)
            .and_then(|m| m.get("commit_oid"))
            .and_then(JsonValue::as_str)
            .map_or(40, |s| if s.len() == 64 { 64 } else { 40 });
        (len, None)
    } else {
        let len = match repository_oid_length(&parsed.repo_root) {
            Ok(l) => l,
            Err(err) => {
                println!("gate: FAIL: {err}");
                return 1;
            }
        };
        let head = match repository_head_oid(&parsed.repo_root, len) {
            Ok(h) => h,
            Err(err) => {
                println!("gate: FAIL: {err}");
                return 1;
            }
        };
        (len, Some(head))
    };

    let identity_fields = if v2 {
        IDENTITY_FIELDS
    } else {
        LEGACY_IDENTITY_FIELDS
    };

    let mut identity_for = |metrics: Option<&JsonValue>,
                            label: &str|
     -> Option<BTreeMap<String, JsonValue>> {
        let Some(m) = metrics.and_then(JsonValue::as_object) else {
            failures.push(format!("{label} metrics must be a JSON object"));
            return None;
        };
        let missing: Vec<&str> = identity_fields
            .iter()
            .copied()
            .filter(|f| !m.contains_key(*f))
            .collect();
        if !missing.is_empty() {
            failures.push(format!(
                "{label} metrics missing measurement identity fields: {}",
                missing.join(", ")
            ));
            return None;
        }
        let mut valid = true;
        if m.get("package")
            .and_then(JsonValue::as_str)
            .is_none_or(str::is_empty)
        {
            valid = false;
            failures.push(format!(
                "{label} measurement identity package must be a non-empty string"
            ));
        }
        let bin_val = m.get("binary");
        let binary_valid = match bin_val {
            Some(JsonValue::Null) => true,
            Some(JsonValue::Str(s)) => !s.is_empty(),
            _ => false,
        };
        if !binary_valid {
            valid = false;
            failures.push(format!(
                "{label} measurement identity binary must be null or a non-empty string"
            ));
        }
        for field in ["check_only", "no_default_features"] {
            if !matches!(m.get(field), Some(JsonValue::Bool(_))) {
                valid = false;
                failures.push(format!(
                    "{label} measurement identity {field} must be a boolean"
                ));
            }
        }
        if let Some(check_only) = m.get("check_only").and_then(JsonValue::as_bool)
            && binary_valid
        {
            let bin_is_null = bin_val.is_some_and(JsonValue::is_null);
            if check_only && !bin_is_null {
                valid = false;
                failures.push(format!(
                    "{label} measurement identity check_only requires binary to be null"
                ));
            }
            if !check_only && bin_is_null {
                valid = false;
                failures.push(format!(
                    "{label} measurement identity release-build requires binary to be a non-empty string"
                ));
            }
        }
        if !valid {
            return None;
        }
        let mut out = BTreeMap::new();
        for f in identity_fields {
            out.insert((*f).to_string(), m[*f].clone());
        }
        Some(out)
    };

    let current_identity = identity_for(current, "current");
    let baseline_identity = if baseline.is_some() {
        identity_for(baseline, "baseline")
    } else {
        None
    };
    match comparison.get("measurement_identity") {
        None | Some(JsonValue::Null) => {
            failures.push("comparison is missing measurement_identity".to_string());
        }
        Some(ci) => {
            if let Some(ref cur_id) = current_identity
                && ci != &JsonValue::Object(cur_id.clone())
            {
                failures.push(
                    "comparison measurement identity does not match current metrics".to_string(),
                );
            }
        }
    }
    if let (Some(cur_id), Some(base_id)) = (&current_identity, &baseline_identity)
        && cur_id != base_id
    {
        let mismatches: Vec<&str> = identity_fields
            .iter()
            .copied()
            .filter(|f| cur_id.get(*f) != base_id.get(*f))
            .collect();
        failures.push(format!(
            "current/baseline measurement identity mismatch: {}",
            mismatches.join(", ")
        ));
    }
    if parsed.max_cargo_check_warm_pct.is_some()
        && let Some(ref cur_id) = current_identity
        && !cur_id
            .get("warm_check_enabled")
            .and_then(JsonValue::as_bool)
            .unwrap_or(false)
    {
        failures.push("warm threshold requires warm_check_enabled to be true".to_string());
    }

    let cur_oid = current.and_then(JsonValue::as_object).and_then(|m| {
        validate_oid_field(
            m.get("commit_oid"),
            "current metrics commit_oid",
            oid_length,
            parsed.skip_git_check,
            &parsed.repo_root,
            &mut failures,
        )
    });
    let rep_cur_oid = validate_oid_field(
        comparison.get("current_commit_oid"),
        "comparison current_commit_oid",
        oid_length,
        parsed.skip_git_check,
        &parsed.repo_root,
        &mut failures,
    );
    if let (Some(c), Some(r)) = (&cur_oid, &rep_cur_oid)
        && c != r
    {
        failures.push(
            "comparison current_commit_oid does not match current metrics commit_oid".to_string(),
        );
    }
    if let Some(ref head) = repository_head {
        if let Some(ref c) = cur_oid
            && c != head
        {
            failures.push("current metrics commit_oid does not match repository HEAD".to_string());
        }
        if let Some(ref r) = rep_cur_oid
            && r != head
        {
            failures
                .push("comparison current_commit_oid does not match repository HEAD".to_string());
        }
    }

    if baseline.is_none() {
        match comparison.get("baseline_ref") {
            None => failures.push("comparison is missing baseline_ref".to_string()),
            Some(v) if !v.is_null() => failures
                .push("comparison baseline_ref must be null without baseline metrics".to_string()),
            _ => {}
        }
        match comparison.get("baseline_commit_oid") {
            None => failures.push("comparison is missing baseline_commit_oid".to_string()),
            Some(v) if !v.is_null() => failures.push(
                "comparison baseline_commit_oid must be null without baseline metrics".to_string(),
            ),
            _ => {}
        }
    } else {
        let base_oid = baseline.and_then(JsonValue::as_object).and_then(|m| {
            validate_oid_field(
                m.get("commit_oid"),
                "baseline metrics commit_oid",
                oid_length,
                parsed.skip_git_check,
                &parsed.repo_root,
                &mut failures,
            )
        });
        let rep_base_oid = match comparison.get("baseline_commit_oid") {
            Some(JsonValue::Str(s)) if !s.is_empty() => validate_oid_field(
                Some(&JsonValue::Str(s.clone())),
                "comparison baseline_commit_oid",
                oid_length,
                parsed.skip_git_check,
                &parsed.repo_root,
                &mut failures,
            ),
            _ => {
                failures.push(
                    "comparison baseline_commit_oid must be a non-empty string with baseline metrics"
                        .to_string(),
                );
                None
            }
        };
        if let (Some(b), Some(r)) = (&base_oid, &rep_base_oid)
            && b != r
        {
            failures.push(
                "comparison baseline_commit_oid does not match baseline metrics commit_oid"
                    .to_string(),
            );
        }
        let rep_base_ref = match comparison.get("baseline_ref") {
            Some(JsonValue::Str(s)) if !s.is_empty() => validate_oid_field(
                Some(&JsonValue::Str(s.clone())),
                "comparison baseline_ref",
                oid_length,
                parsed.skip_git_check,
                &parsed.repo_root,
                &mut failures,
            ),
            _ => {
                failures.push(
                    "comparison baseline_ref must be a non-empty string with baseline metrics"
                        .to_string(),
                );
                None
            }
        };
        if let (Some(r_ref), Some(r_oid)) = (&rep_base_ref, &rep_base_oid)
            && r_ref != r_oid
        {
            failures.push("comparison baseline_ref does not match baseline_commit_oid".to_string());
        }
    }

    if v2
        && (current.and_then(JsonValue::as_object).is_none()
            || (baseline.is_some() && baseline.and_then(JsonValue::as_object).is_none()))
    {
        for f in &failures {
            println!("gate: FAIL: {f}");
        }
        if let Err(e) = write_outputs(&parsed, "FAIL", "invalid payload", &failures, &[]) {
            eprintln!("compile-metrics-gate: {e}");
        }
        return 1;
    }

    if parsed.require_wasmtime_absent
        && current
            .and_then(JsonValue::as_object)
            .and_then(|m| m.get("wasmtime_present"))
            .and_then(JsonValue::as_bool)
            .unwrap_or(false)
    {
        failures.push("current package closure still includes wasmtime".to_string());
    }

    if baseline.is_none() && v2 {
        if !failures.is_empty() {
            for f in &failures {
                println!("gate: FAIL: {f}");
            }
            if let Err(e) = write_outputs(&parsed, "FAIL", "validation failed", &failures, &[]) {
                eprintln!("compile-metrics-gate: {e}");
            }
            return 1;
        }
        let msg = if let Some(warm_thr) = parsed.max_cargo_check_warm_pct {
            format!(
                "no baseline metrics available; warm cargo check threshold {warm_thr:+.2}% not evaluated"
            )
        } else {
            "no baseline metrics available for regression thresholds".to_string()
        };
        if let Err(e) = write_outputs(&parsed, "SKIP", &msg, &[], &[]) {
            eprintln!("compile-metrics-gate: {e}");
            return 2;
        }
        println!("gate: SKIP: {msg}");
        return 0;
    }

    let mut seen_metrics: BTreeSet<String> = BTreeSet::new();
    let mut row_percents: BTreeMap<String, Option<f64>> = BTreeMap::new();
    let mut row_summaries: Vec<RowSummary> = Vec::new();
    match comparison.get("metric_rows") {
        None => failures.push("comparison is missing metric_rows".to_string()),
        Some(v) => match v.as_array() {
            None => failures.push("comparison metric_rows must be a JSON array".to_string()),
            Some(rows) => {
                for (idx, row_val) in rows.iter().enumerate() {
                    let Some(row) = row_val.as_object() else {
                        failures.push(format!(
                            "comparison metric_rows entry {idx} must be a JSON object"
                        ));
                        continue;
                    };
                    let Some(metric) = row
                        .get("metric")
                        .and_then(JsonValue::as_str)
                        .filter(|s| !s.is_empty())
                    else {
                        failures.push(format!(
                            "comparison metric_rows entry {idx} metric must be a non-empty string"
                        ));
                        continue;
                    };
                    if !KNOWN_METRICS.contains(&metric) {
                        failures.push(format!(
                            "comparison metric_rows entry {idx} metric is unsupported: {metric}"
                        ));
                        continue;
                    }
                    if !v2 && metric == "cargo_check_warm_seconds" {
                        failures
                            .push("legacy comparison cannot contain warm metric rows".to_string());
                        continue;
                    }
                    if !seen_metrics.insert(metric.to_string()) {
                        failures.push(format!(
                            "comparison metric_rows contains duplicate metric row for {metric}"
                        ));
                        continue;
                    }
                    let b_val = row.get("baseline").unwrap_or(&JsonValue::Null);
                    let c_val = row.get("current").unwrap_or(&JsonValue::Null);
                    let d_val = row.get("delta").unwrap_or(&JsonValue::Null);
                    let p_val = row.get("percent").unwrap_or(&JsonValue::Null);
                    if v2 {
                        if let Some(bm) = baseline.and_then(JsonValue::as_object) {
                            match bm.get(metric) {
                                Some(exp) if !exp.is_null() && json_values_numerically_equal(b_val, exp) => {}
                                _ => failures.push(format!(
                                    "comparison row {metric} baseline does not match baseline metrics {metric}"
                                )),
                            }
                        }
                        if let Some(cm) = current.and_then(JsonValue::as_object) {
                            match cm.get(metric) {
                                Some(exp) if !exp.is_null() && json_values_numerically_equal(c_val, exp) => {}
                                _ => failures.push(format!(
                                    "comparison row {metric} current does not match current metrics {metric}"
                                )),
                            }
                        }
                    }
                    let b_ok = is_finite_non_negative_number(b_val);
                    let c_ok = is_finite_non_negative_number(c_val);
                    let d_ok = is_finite_number(d_val);
                    let p_ok = is_finite_number(p_val);
                    if !b_ok {
                        failures.push(format!(
                            "comparison row {metric} baseline must be a finite non-negative number"
                        ));
                    }
                    if !c_ok {
                        failures.push(format!(
                            "comparison row {metric} current must be a finite non-negative number"
                        ));
                    }
                    if !d_ok {
                        failures.push(format!(
                            "comparison row {metric} delta must be a finite number"
                        ));
                    }
                    let bf = json_to_f64(b_val).unwrap_or(0.0);
                    let cf = json_to_f64(c_val).unwrap_or(0.0);
                    let df = json_to_f64(d_val).unwrap_or(0.0);
                    let pf = json_to_f64(p_val);
                    if d_ok && b_ok && c_ok && !is_close(df, cf - bf) {
                        failures.push(format!(
                            "comparison row {metric} delta must equal current - baseline"
                        ));
                    }
                    let warm_zero_report_only = metric == "cargo_check_warm_seconds"
                        && parsed.max_cargo_check_warm_pct.is_none()
                        && b_ok
                        && bf == 0.0
                        && p_val.is_null();
                    if !warm_zero_report_only {
                        if p_val.is_null() {
                            failures
                                .push(format!("cannot evaluate {metric} regression percentage"));
                        } else if b_ok && bf == 0.0 {
                            failures.push(format!(
                                "cannot evaluate {metric} regression percentage with zero baseline"
                            ));
                        } else if !p_ok {
                            failures.push(format!(
                                "comparison row {metric} percent must be a finite number"
                            ));
                        } else if b_ok && bf > 0.0 && c_ok {
                            let exp_pct = ((cf - bf) / bf) * 100.0;
                            if let Some(actual_p) = pf
                                && !is_close(actual_p, exp_pct)
                            {
                                failures.push(format!(
                                    "comparison row {metric} percent must equal ((current - baseline) / baseline) * 100"
                                ));
                            }
                        }
                    }
                    let thr = parsed.threshold_for(metric);
                    let status = match (thr, pf) {
                        (Some(t), Some(p)) if p_ok && p > t => "FAIL",
                        (Some(_), Some(_)) if p_ok => "PASS",
                        _ => "INFO",
                    };
                    row_percents.insert(metric.to_string(), if p_ok { pf } else { None });
                    row_summaries.push(RowSummary {
                        metric: metric.to_string(),
                        baseline: bf,
                        current: cf,
                        delta: df,
                        percent: if p_ok { pf } else { None },
                        threshold: thr,
                        status,
                    });
                }
            }
        },
    }

    if v2
        && current
            .and_then(JsonValue::as_object)
            .and_then(|m| m.get("warm_check_enabled"))
            .and_then(JsonValue::as_bool)
            == Some(true)
        && baseline
            .and_then(JsonValue::as_object)
            .and_then(|m| m.get("warm_check_enabled"))
            .and_then(JsonValue::as_bool)
            == Some(true)
        && !seen_metrics.contains("cargo_check_warm_seconds")
    {
        failures.push(
            "comparison is missing cargo_check_warm_seconds row for warm measurements".to_string(),
        );
    }

    if baseline.is_none() {
        if !failures.is_empty() {
            for f in &failures {
                println!("gate: FAIL: {f}");
            }
            if let Err(e) = write_outputs(
                &parsed,
                "FAIL",
                "validation failed",
                &failures,
                &row_summaries,
            ) {
                eprintln!("compile-metrics-gate: {e}");
            }
            return 1;
        }
        let msg = "no baseline metrics available for regression thresholds";
        if let Err(e) = write_outputs(&parsed, "SKIP", msg, &[], &row_summaries) {
            eprintln!("compile-metrics-gate: {e}");
            return 2;
        }
        println!("gate: SKIP: {msg}");
        return 0;
    }

    for metric in KNOWN_METRICS {
        let Some(threshold) = parsed.threshold_for(metric) else {
            continue;
        };
        if !seen_metrics.contains(*metric) {
            failures.push(format!("missing comparison row for {metric}"));
            continue;
        }
        if let Some(Some(pct)) = row_percents.get(*metric)
            && *pct > threshold
        {
            failures.push(format!(
                "{} regressed by {pct:+.2}% (threshold {threshold:+.2}%)",
                metric_label(metric)
            ));
        }
    }

    if !failures.is_empty() {
        for f in &failures {
            println!("gate: FAIL: {f}");
        }
        if let Err(e) = write_outputs(
            &parsed,
            "FAIL",
            "threshold or validation failure",
            &failures,
            &row_summaries,
        ) {
            eprintln!("compile-metrics-gate: {e}");
        }
        return 1;
    }

    let msg = "compile metrics are within configured thresholds";
    if let Err(e) = write_outputs(&parsed, "PASS", msg, &[], &row_summaries) {
        eprintln!("compile-metrics-gate: {e}");
        return 2;
    }
    println!("gate: PASS: {msg}");
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compile_metrics_gate_pass_fail_and_negative_threshold() {
        let dir = std::env::temp_dir().join(format!("ci_cmg_unit_{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("comp.json");
        let cur = "a".repeat(40);
        let base = "b".repeat(40);
        fs::write(&path, format!(
            r#"{{"schema_version":2,"current_commit_oid":"{cur}","baseline_commit_oid":"{base}","baseline_ref":"{base}","measurement_identity":{{"package":"demo","binary":null,"check_only":true,"no_default_features":false,"warm_check_enabled":false}},"current":{{"schema_version":2,"commit_oid":"{cur}","package":"demo","binary":null,"check_only":true,"no_default_features":false,"warm_check_enabled":false,"package_count":10,"cargo_check_seconds":10.5,"cargo_build_release_seconds":null,"release_binary_bytes":null,"cargo_check_warm_seconds":null,"wasmtime_present":false,"wasm_executor_present":false}},"baseline":{{"schema_version":2,"commit_oid":"{base}","package":"demo","binary":null,"check_only":true,"no_default_features":false,"warm_check_enabled":false,"package_count":10,"cargo_check_seconds":10.0,"cargo_build_release_seconds":null,"release_binary_bytes":null,"cargo_check_warm_seconds":null,"wasmtime_present":false,"wasm_executor_present":false}},"metric_rows":[{{"metric":"cargo_check_seconds","baseline":10.0,"current":10.5,"delta":0.5,"percent":5.0}}]}}"#
        )).unwrap();
        let p = path.to_string_lossy().into_owned();
        let missing_json = dir
            .join("no_such_dir")
            .join("out.json")
            .to_string_lossy()
            .into_owned();
        let missing_md = dir
            .join("no_such_dir")
            .join("out.md")
            .to_string_lossy()
            .into_owned();
        assert_eq!(
            cmd_compile_metrics_gate(&[
                "--comparison".into(),
                p.clone(),
                "--skip-git-check".into(),
                "--max-cargo-check-regression-pct".into(),
                "10".into()
            ]),
            0
        );
        assert_eq!(
            cmd_compile_metrics_gate(&[
                "--comparison".into(),
                p.clone(),
                "--skip-git-check".into(),
                "--max-cargo-check-regression-pct".into(),
                "10".into(),
                "--json-out".into(),
                missing_json
            ]),
            2
        );
        assert_eq!(
            cmd_compile_metrics_gate(&[
                "--comparison".into(),
                p.clone(),
                "--skip-git-check".into(),
                "--max-cargo-check-regression-pct".into(),
                "10".into(),
                "--summary-out".into(),
                missing_md
            ]),
            2
        );
        assert_eq!(
            cmd_compile_metrics_gate(&[
                "--comparison".into(),
                p.clone(),
                "--skip-git-check".into(),
                "--max-cargo-check-regression-pct".into(),
                "2".into()
            ]),
            1
        );
        assert_eq!(
            cmd_compile_metrics_gate(&[
                "--comparison".into(),
                p,
                "--skip-git-check".into(),
                "--max-cargo-check-regression-pct".into(),
                "-1".into()
            ]),
            2
        );
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn is_close_rejects_non_finite_and_overflowing_percent() {
        assert!(!is_close(f64::INFINITY, 0.0));
        assert!(!is_close(0.0, f64::INFINITY));
        assert!(!is_close(f64::NAN, 0.0));
        assert!(is_close(10.0, 10.0 + 1e-10));

        let dir = std::env::temp_dir().join(format!("ci_cmg_ovf_{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("ovf.json");
        let cur = "a".repeat(40);
        let base = "b".repeat(40);
        fs::write(&path, format!(
            r#"{{"schema_version":2,"current_commit_oid":"{cur}","baseline_commit_oid":"{base}","baseline_ref":"{base}","measurement_identity":{{"package":"demo","binary":null,"check_only":true,"no_default_features":false,"warm_check_enabled":false}},"current":{{"schema_version":2,"commit_oid":"{cur}","package":"demo","binary":null,"check_only":true,"no_default_features":false,"warm_check_enabled":false,"package_count":10,"cargo_check_seconds":1e300,"cargo_build_release_seconds":null,"release_binary_bytes":null,"cargo_check_warm_seconds":null,"wasmtime_present":false,"wasm_executor_present":false}},"baseline":{{"schema_version":2,"commit_oid":"{base}","package":"demo","binary":null,"check_only":true,"no_default_features":false,"warm_check_enabled":false,"package_count":10,"cargo_check_seconds":1e-300,"cargo_build_release_seconds":null,"release_binary_bytes":null,"cargo_check_warm_seconds":null,"wasmtime_present":false,"wasm_executor_present":false}},"metric_rows":[{{"metric":"cargo_check_seconds","baseline":1e-300,"current":1e300,"delta":1e300,"percent":0.0}}]}}"#
        )).unwrap();
        let p = path.to_string_lossy().into_owned();
        assert_eq!(
            cmd_compile_metrics_gate(&[
                "--comparison".into(),
                p,
                "--skip-git-check".into(),
                "--max-cargo-check-regression-pct".into(),
                "10".into()
            ]),
            1
        );
        let _ = fs::remove_file(&path);
    }
}
