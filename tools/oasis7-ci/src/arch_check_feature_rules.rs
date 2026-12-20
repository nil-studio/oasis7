//! Declarative feature-unification rule evaluation for `arch_check` (`R1` zero business literals).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::arch_check::MetaPackage;
use crate::arch_check_helpers::run_vec_cmd;
use crate::json_lite::{JsonValue, jput, jput_str};
use crate::rust_lexer::{json_str_vec, verify_upstream_anchor};

pub(crate) fn evaluate_feature_unification_rule(
    repo_root: &Path,
    host: &str,
    packages: &[MetaPackage],
    member_indices: &[usize],
    rule_obj: &BTreeMap<String, JsonValue>,
) -> Result<Vec<JsonValue>, String> {
    let allowed_keys = [
        "key",
        "level",
        "upstream",
        "anchor_package",
        "min_normal_crates",
        "min_build_crates",
        "required_members",
        "representative_roots",
        "wasm_forbidden_crates",
    ];
    if rule_obj.keys().any(|k| !allowed_keys.contains(&k.as_str())) {
        return Err("invalid feature_unification_rules fields".to_string());
    }
    let key = rule_obj
        .get("key")
        .and_then(JsonValue::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or("invalid feature_unification_rules key")?;
    let upstream = rule_obj
        .get("upstream")
        .and_then(JsonValue::as_str)
        .ok_or("invalid feature_unification_rules upstream")?;
    verify_upstream_anchor(repo_root, upstream)?;
    let level = match rule_obj.get("level") {
        None => "error",
        Some(lv) => {
            let ls = lv
                .as_str()
                .ok_or("invalid feature_unification_rules level")?;
            if !matches!(ls, "error" | "warning") {
                return Err("invalid feature_unification_rules level".to_string());
            }
            ls
        }
    };
    let finding_status = if level == "warning" {
        "warning"
    } else {
        "violation"
    };
    let anchor_pkg = rule_obj
        .get("anchor_package")
        .and_then(JsonValue::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or("missing anchor_package")?;
    let min_normal = match rule_obj.get("min_normal_crates") {
        None => 1,
        Some(v) => {
            let n = v.as_int().ok_or("invalid min_normal_crates")?;
            if n < 0 {
                return Err("invalid min_normal_crates".to_string());
            }
            n
        }
    };
    let min_build = match rule_obj.get("min_build_crates") {
        None => 0,
        Some(v) => {
            let n = v.as_int().ok_or("invalid min_build_crates")?;
            if n < 0 {
                return Err("invalid min_build_crates".to_string());
            }
            n
        }
    };
    let req_members = json_str_vec(rule_obj.get("required_members"))?;
    let wasm_forbidden: BTreeSet<String> = json_str_vec(rule_obj.get("wasm_forbidden_crates"))?
        .into_iter()
        .collect();
    let roots_arr = rule_obj
        .get("representative_roots")
        .and_then(JsonValue::as_array)
        .filter(|a| a.len() >= 2)
        .ok_or("feature_unification_rules requires at least two representative_roots")?;
    let mut rep_roots: Vec<(String, Vec<String>)> = Vec::new();
    let mut seen_labels: BTreeSet<String> = BTreeSet::new();
    let allowed_root_keys = ["label", "cargo_args"];
    for rv in roots_arr {
        let ro = rv.as_object().ok_or("invalid representative_roots entry")?;
        if ro.keys().any(|k| !allowed_root_keys.contains(&k.as_str())) {
            return Err("invalid representative_roots entry fields".to_string());
        }
        let label = ro
            .get("label")
            .and_then(JsonValue::as_str)
            .filter(|s| !s.trim().is_empty())
            .ok_or("missing representative_roots.label")?
            .to_string();
        if !seen_labels.insert(label.clone()) {
            return Err(format!("duplicate representative_roots.label: {label}"));
        }
        let args = json_str_vec(Some(
            ro.get("cargo_args")
                .ok_or("missing representative_roots.cargo_args")?,
        ))?;
        if args.is_empty() || args.iter().any(|a| a.trim().is_empty()) {
            return Err(
                "representative_roots.cargo_args must contain non-empty arguments".to_string(),
            );
        }
        rep_roots.push((label, args));
    }

    let member_names: BTreeSet<&str> = member_indices
        .iter()
        .map(|&idx| packages[idx].name.as_str())
        .collect();
    if req_members
        .iter()
        .any(|m| !member_names.contains(m.as_str()))
    {
        return Ok(Vec::new());
    }

    let make_ctx = || {
        let mut m = BTreeMap::new();
        jput(&mut m, "rule", JsonValue::Str(key.to_string()));
        jput_str(&mut m, "view", "source_rule");
        jput(&mut m, "level", JsonValue::Str(level.to_string()));
        jput(&mut m, "upstream", JsonValue::Str(upstream.to_string()));
        m
    };

    let query_tree = |extra_args: &[String], edges: &str, target: &str| {
        let mut cmd = vec![
            "cargo".to_string(),
            "tree".to_string(),
            "--locked".to_string(),
            "--offline".to_string(),
            "--target".to_string(),
            target.to_string(),
            "-e".to_string(),
            edges.to_string(),
            "--prefix".to_string(),
            "none".to_string(),
            "-f".to_string(),
            "{p}|{f}".to_string(),
        ];
        cmd.extend(extra_args.iter().cloned());
        let raw = run_vec_cmd(repo_root, &cmd)?;
        let mut resolved: BTreeMap<String, BTreeSet<Vec<String>>> = BTreeMap::new();
        for line in raw.lines() {
            let mut trimmed = line.trim();
            if let Some(stripped) = trimmed.strip_suffix(" (*)") {
                trimmed = stripped.trim();
            }
            let Some((pkg_part, feats_part)) = trimmed.rsplit_once('|') else {
                continue;
            };
            let pkg_clean = pkg_part.replace(" (proc-macro)", "");
            let pkg_clean = pkg_clean.trim();
            if pkg_clean.is_empty() {
                continue;
            }
            let mut fset: Vec<String> = feats_part
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .collect();
            fset.sort();
            resolved
                .entry(pkg_clean.to_string())
                .or_default()
                .insert(fset);
        }
        Ok::<_, String>(resolved)
    };

    let anchor_args = vec!["-p".to_string(), anchor_pkg.to_string()];
    let anchor_normal = match query_tree(&anchor_args, "normal", host) {
        Ok(m) => m,
        Err(err) => {
            let mut m = make_ctx();
            jput_str(&mut m, "status", "inspection_error");
            jput(&mut m, "reason", JsonValue::Str(err));
            return Ok(vec![JsonValue::Object(m)]);
        }
    };
    let anchor_nb = match query_tree(&anchor_args, "normal,build", host) {
        Ok(m) => m,
        Err(err) => {
            let mut m = make_ctx();
            jput_str(&mut m, "status", "inspection_error");
            jput(&mut m, "reason", JsonValue::Str(err));
            return Ok(vec![JsonValue::Object(m)]);
        }
    };
    let normal_set: BTreeSet<String> = anchor_normal.keys().cloned().collect();
    let build_set: BTreeSet<String> = anchor_nb
        .keys()
        .filter(|k| !normal_set.contains(*k))
        .cloned()
        .collect();

    let mut root_normal = BTreeMap::new();
    let mut root_build = BTreeMap::new();
    for (lbl, rargs) in &rep_roots {
        root_normal.insert(lbl.clone(), query_tree(rargs, "normal", host)?);
        root_build.insert(lbl.clone(), query_tree(rargs, "normal,build", host)?);
    }
    let wasm_map = query_tree(&anchor_args, "normal", "wasm32-unknown-unknown")?;

    let mut findings = Vec::new();
    let baseline_lbl = &rep_roots[0].0;
    let mut compared_normal = 0i64;
    let mut compared_build = 0i64;

    for (edge_kind, closure, by_root, counter, min_req) in [
        (
            "normal",
            &normal_set,
            &root_normal,
            &mut compared_normal,
            min_normal,
        ),
        (
            "build",
            &build_set,
            &root_build,
            &mut compared_build,
            min_build,
        ),
    ] {
        if i64::try_from(closure.len()).unwrap_or(0) < min_req {
            let mut m = make_ctx();
            jput_str(&mut m, "status", "inspection_error");
            jput_str(&mut m, "edge_kind", edge_kind.to_string());
            jput_str(
                &mut m,
                "reason",
                format!("empty {anchor_pkg} {edge_kind} transitive closure"),
            );
            findings.push(JsonValue::Object(m));
            continue;
        }
        let base_map = &by_root[baseline_lbl];
        for pkg_spec in closure {
            let Some(base_feats) = base_map.get(pkg_spec) else {
                let mut m = make_ctx();
                jput_str(&mut m, "status", "inspection_error");
                jput(&mut m, "package", JsonValue::Str(pkg_spec.clone()));
                jput_str(
                    &mut m,
                    "reason",
                    format!(
                        "expected {edge_kind} crate `{pkg_spec}` missing from `{baseline_lbl}`"
                    ),
                );
                findings.push(JsonValue::Object(m));
                continue;
            };
            let mut pkg_compared = false;
            for (other_lbl, _) in &rep_roots[1..] {
                let obs_map = &by_root[other_lbl];
                let Some(obs_feats) = obs_map.get(pkg_spec) else {
                    let mut m = make_ctx();
                    jput_str(&mut m, "status", "inspection_error");
                    jput(&mut m, "package", JsonValue::Str(pkg_spec.clone()));
                    jput_str(
                        &mut m,
                        "reason",
                        format!(
                            "expected {edge_kind} crate `{pkg_spec}` missing from `{other_lbl}`"
                        ),
                    );
                    findings.push(JsonValue::Object(m));
                    continue;
                };
                pkg_compared = true;
                if base_feats != obs_feats {
                    let mut m = make_ctx();
                    jput_str(&mut m, "status", finding_status);
                    jput_str(&mut m, "edge_kind", edge_kind.to_string());
                    jput_str(&mut m, "root_variant", other_lbl.clone());
                    jput(&mut m, "package", JsonValue::Str(pkg_spec.clone()));
                    jput_str(
                        &mut m,
                        "reason",
                        format!(
                            "{edge_kind} transitive dependency `{pkg_spec}` resolved to different feature sets between `{baseline_lbl}` and `{other_lbl}`"
                        ),
                    );
                    findings.push(JsonValue::Object(m));
                }
            }
            if pkg_compared {
                *counter += 1;
            }
        }
    }

    for pkg_spec in wasm_map.keys() {
        let crate_name = pkg_spec.split(' ').next().unwrap_or(pkg_spec);
        if wasm_forbidden.contains(crate_name) {
            let mut m = make_ctx();
            jput_str(&mut m, "status", finding_status);
            jput_str(&mut m, "edge_kind", "wasm32-normal");
            jput(&mut m, "package", JsonValue::Str(pkg_spec.clone()));
            jput_str(
                &mut m,
                "reason",
                format!(
                    "forbidden native/heavy crate `{crate_name}` leaked into {anchor_pkg} wasm32-unknown-unknown closure"
                ),
            );
            findings.push(JsonValue::Object(m));
        }
    }

    if findings.is_empty() {
        let mut m = make_ctx();
        jput(&mut m, "status", JsonValue::Str("pass".to_string()));
        jput(
            &mut m,
            "checked_normal_crates",
            JsonValue::Int(compared_normal),
        );
        jput(
            &mut m,
            "checked_build_crates",
            JsonValue::Int(compared_build),
        );
        jput(
            &mut m,
            "checked_roots",
            JsonValue::Int(i64::try_from(rep_roots.len()).unwrap_or(0)),
        );
        Ok(vec![JsonValue::Object(m)])
    } else {
        Ok(findings)
    }
}
