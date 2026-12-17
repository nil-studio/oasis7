//! Declarative `execute-lane` engine (`formal-plan`, `shards`, and `required-args` across all 11
//! execution phases) with `R1` zero-business-coupling invariants.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use crate::execute_lane_formal::{
    ExecuteLanePolicy, append_formal_github_output, formal_plan_aggregate, formal_plan_selected,
    formal_shards, plan_str_list,
};
use crate::execute_lane_validate::{
    is_rust_path_selector, is_rust_target_ident, portable_required_packages, required_packages,
    required_tier_only_policy_plan, resolve_ordinary_execution_contract, validate_fast_plan,
    validate_plan_identity,
};
use crate::json_lite::{JsonValue, jput, jput_str, parse_json_strict};
use crate::toml_lite::{TomlTable, TomlValue, parse_toml};

struct WorkspaceManifestEntry {
    rel_dir: String,
    features: BTreeSet<String>,
}

fn load_workspace_manifests(
    repo_root: &Path,
) -> Result<BTreeMap<String, WorkspaceManifestEntry>, String> {
    let root_toml_raw = fs::read_to_string(repo_root.join("Cargo.toml"))
        .map_err(|e| format!("cannot read root Cargo.toml: {e}"))?;
    let root_toml =
        parse_toml(&root_toml_raw).map_err(|e| format!("invalid root Cargo.toml: {e}"))?;
    let ws = root_toml
        .get("workspace")
        .and_then(TomlValue::as_table)
        .ok_or("root Cargo.toml missing [workspace]")?;

    let expand_patterns = |patterns: &[TomlValue]| -> Vec<PathBuf> {
        let mut dirs = Vec::new();
        for pat_val in patterns {
            let Some(pat) = pat_val.as_str() else {
                continue;
            };
            if let Some(prefix) = pat.strip_suffix("/*") {
                let parent = repo_root.join(prefix);
                if let Ok(rd) = fs::read_dir(&parent) {
                    let mut children: Vec<PathBuf> =
                        rd.filter_map(Result::ok).map(|e| e.path()).collect();
                    children.sort();
                    dirs.extend(children);
                }
            } else if pat == "." {
                dirs.push(repo_root.to_path_buf());
            } else {
                dirs.push(repo_root.join(pat));
            }
        }
        dirs
    };

    let excluded: BTreeSet<PathBuf> = ws
        .get("exclude")
        .and_then(TomlValue::as_array)
        .map(|a| expand_patterns(a).into_iter().collect())
        .unwrap_or_default();
    let members = ws
        .get("members")
        .and_then(TomlValue::as_array)
        .ok_or("root [workspace] missing members")?;

    let parse_entry =
        |tbl: &TomlTable, rel_dir: String| -> Option<(String, WorkspaceManifestEntry)> {
            let pkg_name = tbl
                .get("package")
                .and_then(TomlValue::as_table)
                .and_then(|p| p.get("name"))
                .and_then(TomlValue::as_str)?
                .to_string();
            let features = tbl
                .get("features")
                .and_then(TomlValue::as_table)
                .map(|ft| ft.keys().cloned().collect())
                .unwrap_or_default();
            Some((pkg_name, WorkspaceManifestEntry { rel_dir, features }))
        };

    let mut out = BTreeMap::new();
    for dir in expand_patterns(members) {
        if excluded.contains(&dir) || !dir.join("Cargo.toml").is_file() {
            continue;
        }
        let raw = fs::read_to_string(dir.join("Cargo.toml"))
            .map_err(|e| format!("cannot read '{}': {e}", dir.display()))?;
        let tbl = parse_toml(&raw)
            .map_err(|e| format!("invalid '{}': {e}", dir.join("Cargo.toml").display()))?;
        let rel = dir
            .strip_prefix(repo_root)
            .ok()
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        if let Some((name, entry)) = parse_entry(&tbl, rel) {
            out.insert(name, entry);
        }
    }
    Ok(out)
}

fn target_inventory<'a>(
    plan: &'a BTreeMap<String, JsonValue>,
    version_key: &str,
    targets_key: &str,
    scope_cfg: &BTreeMap<String, JsonValue>,
    policy: &ExecuteLanePolicy,
) -> Result<Vec<&'a BTreeMap<String, JsonValue>>, String> {
    if plan.get(version_key).and_then(JsonValue::as_int) != Some(1) {
        return Err(format!(
            "unsupported ordinary target inventory: {version_key}"
        ));
    }
    let arr = plan
        .get(targets_key)
        .and_then(JsonValue::as_array)
        .filter(|a| !a.is_empty())
        .ok_or_else(|| format!("missing ordinary target inventory: {targets_key}"))?;
    let allowed_pkgs: BTreeSet<String> = required_packages(Some(plan), scope_cfg, policy)?
        .into_iter()
        .collect();
    let req_fields = [
        "package",
        "target_kind",
        "target_name",
        "default_features",
        "features",
        "cases",
    ];
    let mut identities = BTreeSet::new();
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let t = item.as_object().ok_or("invalid ordinary target identity")?;
        if req_fields.iter().any(|k| !t.contains_key(*k))
            || t.keys()
                .any(|k| !req_fields.contains(&k.as_str()) && k != "case_prefixes")
        {
            return Err("invalid ordinary target identity".to_string());
        }
        let pkg = t["package"]
            .as_str()
            .ok_or("invalid ordinary target identity")?;
        let kind = t["target_kind"]
            .as_str()
            .ok_or("invalid ordinary target identity")?;
        let name = t["target_name"]
            .as_str()
            .ok_or("invalid ordinary target identity")?;
        let def_feat = t["default_features"]
            .as_bool()
            .ok_or("invalid ordinary target identity")?;
        if !allowed_pkgs.contains(pkg)
            || !matches!(kind, "lib" | "test")
            || !is_rust_target_ident(name)
        {
            return Err("invalid ordinary target identity".to_string());
        }
        for k in ["features", "cases"] {
            let vals = t[k]
                .as_array()
                .ok_or_else(|| format!("invalid ordinary target {k}"))?;
            if k == "cases" && vals.is_empty() {
                return Err(format!("invalid ordinary target {k}"));
            }
            let mut seen = BTreeSet::new();
            for v in vals {
                let s = v
                    .as_str()
                    .ok_or_else(|| format!("invalid ordinary target {k}"))?;
                if s.is_empty()
                    || s.contains('\n')
                    || s.contains('\r')
                    || !seen.insert(s)
                    || (k == "features" && !is_rust_target_ident(s))
                {
                    return Err(format!("invalid ordinary target {k}"));
                }
            }
        }
        if let Some(cp_val) = t.get("case_prefixes") {
            let cp = cp_val
                .as_array()
                .filter(|a| !a.is_empty())
                .ok_or("invalid ordinary target case prefixes")?;
            if targets_key == "ordinary_risk_targets"
                || plan
                    .get("ordinary_case_prefix_contract_version")
                    .and_then(JsonValue::as_int)
                    != Some(1)
            {
                return Err("invalid ordinary target case prefixes".to_string());
            }
            let mut p_seen = BTreeSet::new();
            let mut prefixes = Vec::with_capacity(cp.len());
            for pv in cp {
                let ps = pv.as_str().ok_or("invalid ordinary target case prefixes")?;
                if !is_rust_path_selector(ps, true) || !p_seen.insert(ps) {
                    return Err("invalid ordinary target case prefixes".to_string());
                }
                prefixes.push(ps);
            }
            for cv in t["cases"].as_array().unwrap() {
                let cs = cv.as_str().unwrap();
                if !prefixes.iter().any(|pfx| cs.starts_with(pfx)) {
                    return Err("invalid ordinary target case prefixes".to_string());
                }
            }
        }
        if !def_feat
            && t["features"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v.as_str() == Some("default"))
        {
            return Err("ordinary target explicitly enables disabled default features".to_string());
        }
        if !identities.insert((pkg.to_string(), kind.to_string(), name.to_string())) {
            return Err("duplicate ordinary target identity".to_string());
        }
        out.push(t);
    }
    Ok(out)
}

fn ordinary_fast_targets<'a>(
    plan_opt: Option<&'a BTreeMap<String, JsonValue>>,
    scope_cfg: &BTreeMap<String, JsonValue>,
    policy: &ExecuteLanePolicy,
) -> Result<Option<Vec<&'a BTreeMap<String, JsonValue>>>, String> {
    let Some(plan) = validate_fast_plan(plan_opt, scope_cfg, policy)? else {
        return Ok(None);
    };
    let prof = plan
        .get("execution_profile")
        .and_then(JsonValue::as_str)
        .unwrap_or("");
    if !plan.contains_key("fast_test_inventory_version")
        || plan.get("scope").and_then(JsonValue::as_str) != Some("targeted")
        || !matches!(prof, "pr-fast" | "main-fast")
        || plan.get("test_policy_changed").and_then(JsonValue::as_bool) == Some(true)
    {
        return Ok(None);
    }
    target_inventory(
        plan,
        "fast_test_inventory_version",
        "ordinary_fast_targets",
        scope_cfg,
        policy,
    )
    .map(Some)
}

fn ordinary_full_fast_targets<'a>(
    plan_opt: Option<&'a BTreeMap<String, JsonValue>>,
    scope_cfg: &BTreeMap<String, JsonValue>,
    policy: &ExecuteLanePolicy,
) -> Result<Option<Vec<&'a BTreeMap<String, JsonValue>>>, String> {
    let Some(plan) = validate_fast_plan(plan_opt, scope_cfg, policy)? else {
        return Ok(None);
    };
    let prof = plan
        .get("execution_profile")
        .and_then(JsonValue::as_str)
        .unwrap_or("");
    if !plan.contains_key("full_fast_test_inventory_version")
        || !matches!(prof, "periodic-full" | "candidate-full")
    {
        return Ok(None);
    }
    target_inventory(
        plan,
        "full_fast_test_inventory_version",
        "ordinary_full_fast_targets",
        scope_cfg,
        policy,
    )
    .map(Some)
}

fn policy_expanded_packages(
    plan_opt: Option<&BTreeMap<String, JsonValue>>,
    scope_cfg: &BTreeMap<String, JsonValue>,
    policy: &ExecuteLanePolicy,
    manifests: &BTreeMap<String, WorkspaceManifestEntry>,
) -> Result<Option<BTreeSet<String>>, String> {
    let Some(plan) = validate_fast_plan(plan_opt, scope_cfg, policy)? else {
        return Ok(Some(BTreeSet::new()));
    };
    if plan.get("test_policy_changed").and_then(JsonValue::as_bool) != Some(true)
        || required_tier_only_policy_plan(plan, scope_cfg, policy)
    {
        return Ok(Some(BTreeSet::new()));
    }
    let Some(policy_paths) = plan
        .get("test_policy_paths")
        .and_then(JsonValue::as_array)
        .filter(|a| !a.is_empty())
    else {
        return Ok(None);
    };
    let mut ordered: Vec<(&str, &str)> = manifests
        .iter()
        .map(|(pkg, e)| (e.rel_dir.as_str(), pkg.as_str()))
        .collect();
    ordered.sort_by_key(|b| std::cmp::Reverse(b.0.len()));

    let mut owners = BTreeSet::new();
    for pv in policy_paths {
        let Some(p) = pv.as_str() else {
            return Ok(None);
        };
        if p.is_empty()
            || p.starts_with('/')
            || p.contains('\\')
            || p.split('/').any(|seg| matches!(seg, "" | "." | ".."))
        {
            return Ok(None);
        }
        let mut matched = None;
        for &(rel_dir, pkg) in &ordered {
            if !rel_dir.is_empty() {
                if p == rel_dir || p.starts_with(&format!("{rel_dir}/")) {
                    matched = Some(pkg);
                    break;
                }
            } else if ["src/", "tests/", "examples/", "benches/"]
                .iter()
                .any(|pfx| p.starts_with(pfx))
            {
                matched = Some(pkg);
                break;
            }
        }
        let Some(m) = matched else {
            return Ok(None);
        };
        owners.insert(m.to_string());
    }
    Ok(Some(owners))
}

fn package_features(
    packages: &[String],
    plan_opt: Option<&BTreeMap<String, JsonValue>>,
    scope_cfg: &BTreeMap<String, JsonValue>,
    policy: &ExecuteLanePolicy,
    manifests: &BTreeMap<String, WorkspaceManifestEntry>,
) -> Result<Vec<String>, String> {
    let expanded_opt = policy_expanded_packages(plan_opt, scope_cfg, policy, manifests)?;
    let mut features = Vec::new();
    for pkg in packages {
        let entry = manifests
            .get(pkg)
            .ok_or_else(|| format!("selected package has no workspace manifest: {pkg}"))?;
        let pkg_expanded = match expanded_opt {
            None => true,
            Some(ref set) => set.contains(pkg),
        };
        let tiers: &[&str] = if pkg_expanded {
            &["test_tier_required", "test_tier_full"]
        } else {
            &["test_tier_required"]
        };
        for tier in tiers {
            if entry.features.contains(*tier) {
                features.push(format!("{pkg}/{tier}"));
            }
        }
        if pkg_expanded {
            for extra in &policy.expanded_policy_features {
                if entry.features.contains(extra) {
                    features.push(format!("{pkg}/{extra}"));
                }
            }
        }
    }
    Ok(features)
}

fn target_native_arguments(target: &BTreeMap<String, JsonValue>) -> Vec<String> {
    let mut args = vec![
        "-p".to_string(),
        target["package"].as_str().unwrap().to_string(),
    ];
    if target["target_kind"].as_str() == Some("lib") {
        args.push("--lib".to_string());
    } else {
        args.push("--test".to_string());
        args.push(target["target_name"].as_str().unwrap().to_string());
    }
    if target["default_features"].as_bool() == Some(false) {
        args.push("--no-default-features".to_string());
    }
    let feats: Vec<&str> = target["features"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(JsonValue::as_str)
        .collect();
    if !feats.is_empty() {
        args.push("--features".to_string());
        args.push(feats.join(","));
    }
    args
}

fn load_distfs_clippy_commands(
    scope_cfg: &BTreeMap<String, JsonValue>,
    policy: &ExecuteLanePolicy,
    repo_root: &Path,
    manifests: &BTreeMap<String, WorkspaceManifestEntry>,
) -> Result<Vec<Vec<String>>, String> {
    let groups = scope_cfg
        .get("package_groups")
        .and_then(JsonValue::as_object)
        .ok_or("invalid DistFS Clippy command contract")?;
    let caps = scope_cfg
        .get("package_capabilities")
        .and_then(JsonValue::as_object)
        .ok_or("invalid DistFS Clippy command contract")?;
    let commands = scope_cfg
        .get("distfs_clippy_commands")
        .and_then(JsonValue::as_array)
        .filter(|a| a.len() == 2)
        .ok_or("invalid DistFS Clippy command contract")?;
    if scope_cfg
        .get("distfs_clippy_contract_version")
        .and_then(JsonValue::as_int)
        != Some(1)
    {
        return Err("invalid DistFS Clippy command contract".to_string());
    }

    let mut members = Vec::new();
    for (pkg, owners_val) in groups {
        if owners_val.as_array().is_some_and(|a| {
            a.iter()
                .any(|v| v.as_str() == Some(policy.distfs_group.as_str()))
        }) {
            if !pkg.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                || caps
                    .get(pkg)
                    .and_then(JsonValue::as_object)
                    .and_then(|c| c.get("ordinary_package"))
                    .and_then(JsonValue::as_bool)
                    .is_none()
            {
                return Err("invalid DistFS Clippy command owners".to_string());
            }
            members.push(pkg.clone());
        }
    }
    let endpoint_cfg = scope_cfg
        .get("artifact_build_contracts")
        .and_then(JsonValue::as_object)
        .and_then(|a| a.get("endpoint_binary"))
        .and_then(JsonValue::as_object)
        .and_then(|e| e.get("package"))
        .and_then(JsonValue::as_str);
    let endpoints: Vec<String> = members
        .iter()
        .filter(|pkg| {
            let is_ord = caps[*pkg].as_object().unwrap()["ordinary_package"]
                .as_bool()
                .unwrap();
            !is_ord && endpoint_cfg.is_none_or(|ep| ep == pkg.as_str())
        })
        .cloned()
        .collect();
    let mut libraries: Vec<String> = members
        .into_iter()
        .filter(|pkg| !endpoints.contains(pkg))
        .collect();
    libraries.sort();
    if libraries.len() < 2 || endpoints.len() != 1 {
        return Err("incomplete DistFS Clippy command owners".to_string());
    }
    let mut expected_libs = Vec::new();
    for pkg in &libraries {
        expected_libs.push("-p".to_string());
        expected_libs.push(pkg.clone());
    }
    expected_libs.push("--lib".to_string());

    let parse_argv = |v: &JsonValue| -> Option<Vec<String>> {
        v.as_array()?
            .iter()
            .map(|x| x.as_str().map(ToString::to_string))
            .collect()
    };
    let cmd0 = parse_argv(&commands[0]).ok_or("incomplete or invalid DistFS Clippy commands")?;
    let cmd1 = parse_argv(&commands[1]).ok_or("incomplete or invalid DistFS Clippy commands")?;
    let ep_pkg = &endpoints[0];
    let ep_rel_dir = manifests
        .get(ep_pkg)
        .map(|m| m.rel_dir.as_str())
        .ok_or("incomplete or invalid DistFS Clippy commands")?;
    let bin_ok = cmd1.len() == 5
        && cmd1[..4] == ["-p", ep_pkg.as_str(), "--lib", "--bin"]
        && !cmd1[4].is_empty()
        && cmd1[4]
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && repo_root
            .join(ep_rel_dir)
            .join("src/bin")
            .join(format!("{}.rs", cmd1[4]))
            .is_file();
    if cmd0 != expected_libs || !bin_ok {
        return Err("incomplete or invalid DistFS Clippy commands".to_string());
    }
    Ok(vec![cmd0, cmd1])
}

pub fn compute_required_arguments(
    phase: &str,
    plan_opt: Option<&BTreeMap<String, JsonValue>>,
    scope_cfg: &BTreeMap<String, JsonValue>,
    policy: &ExecuteLanePolicy,
    repo_root: &Path,
) -> Result<Vec<String>, String> {
    let plan = validate_fast_plan(plan_opt, scope_cfg, policy)?;
    match phase {
        "distfs-industry" => {
            let targets = ordinary_fast_targets(plan, scope_cfg, policy)?;
            let ind = scope_cfg
                .get("distfs_industry_target")
                .and_then(JsonValue::as_object);
            let ind_pkg = ind
                .and_then(|o| o.get("package"))
                .and_then(JsonValue::as_str);
            let ind_kind = ind
                .and_then(|o| o.get("target_kind"))
                .and_then(JsonValue::as_str);
            let ind_name = ind
                .and_then(|o| o.get("target_name"))
                .and_then(JsonValue::as_str);
            let selected = match targets {
                None => true,
                Some(ref list) => list.iter().any(|t| {
                    let tp = t["package"].as_str();
                    (tp == Some(policy.umbrella_root_package.as_str()) || tp == ind_pkg)
                        && t["target_kind"].as_str() == ind_kind
                        && t["target_name"].as_str() == ind_name
                }),
            };
            Ok(vec![if selected { "run" } else { "skip" }.to_string()])
        }
        "distfs-clippy-group" => {
            if let Some(p) = plan
                && p.get("distfs_clippy_contract_version")
                    .and_then(JsonValue::as_int)
                    == Some(1)
            {
                let _ = ordinary_fast_targets(Some(p), scope_cfg, policy)?;
                let g = p
                    .get("distfs_clippy_group")
                    .and_then(JsonValue::as_str)
                    .ok_or("missing distfs_clippy_group")?;
                return Ok(vec![g.to_string()]);
            }
            Ok(vec![policy.distfs_group.clone()])
        }
        "clippy-group" => {
            if let Some(p) = plan {
                if p.get("fast_execution_version").and_then(JsonValue::as_int) == Some(1) {
                    let _ = ordinary_fast_targets(Some(p), scope_cfg, policy)?;
                    let g = p
                        .get("ordinary_clippy_group")
                        .and_then(JsonValue::as_str)
                        .unwrap_or(policy.required_group.as_str());
                    return Ok(vec![g.to_string()]);
                }
                if p.get("ordinary_controls_in_rust_baseline_version")
                    .and_then(JsonValue::as_int)
                    == Some(1)
                {
                    let g = p
                        .get("ordinary_clippy_group")
                        .and_then(JsonValue::as_str)
                        .ok_or("missing ordinary_clippy_group")?;
                    return Ok(vec![g.to_string()]);
                }
            }
            Ok(vec![policy.required_group.clone()])
        }
        "wasm-group" => {
            if let Some(p) = plan
                && p.get("ordinary_controls_in_rust_baseline_version")
                    .and_then(JsonValue::as_int)
                    == Some(1)
            {
                let g = p
                    .get("ordinary_wasm_group")
                    .and_then(JsonValue::as_str)
                    .ok_or("missing ordinary_wasm_group")?;
                return Ok(vec![g.to_string()]);
            }
            Ok(vec![policy.required_group.clone()])
        }
        "baseline-checks" => {
            if let Some(p) = plan
                && p.get("fast_execution_version").and_then(JsonValue::as_int) == Some(1)
            {
                let _ = ordinary_fast_targets(Some(p), scope_cfg, policy)?;
                return plan_str_list(
                    p,
                    "rust_baseline_checks",
                    &policy.default_baseline_checks,
                    false,
                );
            }
            Ok(policy.default_baseline_checks.clone())
        }
        "wasm" => {
            let portable = portable_required_packages(scope_cfg);
            let pkgs = match plan {
                None => portable,
                Some(p) => {
                    if p.contains_key("ordinary_execution_contract") {
                        let c = resolve_ordinary_execution_contract(p, policy)?;
                        c["required_wasm_packages"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .filter_map(JsonValue::as_str)
                            .map(ToString::to_string)
                            .collect()
                    } else {
                        let sel =
                            plan_str_list(p, &policy.required_wasm_packages_key, &portable, false)?;
                        let scope = p.get("scope").and_then(JsonValue::as_str).unwrap_or("");
                        let prof = p
                            .get("execution_profile")
                            .and_then(JsonValue::as_str)
                            .unwrap_or("");
                        if matches!(scope, "full" | "explicit-full")
                            || matches!(prof, "periodic-full" | "candidate-full")
                        {
                            portable
                        } else {
                            sel
                        }
                    }
                }
            };
            let mut out = Vec::new();
            for pkg in &pkgs {
                out.push("-p".to_string());
                out.push(pkg.clone());
            }
            if !pkgs.is_empty() {
                out.extend(
                    ["--lib", "--target", "wasm32-unknown-unknown", "--locked"]
                        .into_iter()
                        .map(ToString::to_string),
                );
            }
            Ok(out)
        }
        "packages" => required_packages(plan, scope_cfg, policy),
        "native" => {
            let pkgs = required_packages(plan, scope_cfg, policy)?;
            let mut out = Vec::new();
            for pkg in &pkgs {
                out.push("-p".to_string());
                out.push(pkg.clone());
            }
            out.push("--tests".to_string());
            if plan.is_none() {
                out.push("--features".to_string());
                out.push("test_tier_required".to_string());
                return Ok(out);
            }
            let manifests = load_workspace_manifests(repo_root)?;
            let feats = package_features(&pkgs, plan, scope_cfg, policy, &manifests)?;
            if !feats.is_empty() {
                out.push("--features".to_string());
                out.push(feats.join(","));
            }
            Ok(out)
        }
        _ => Err(format!("unknown ordinary command phase '{phase}'")),
    }
}

pub fn compute_required_native_commands(
    plan_opt: Option<&BTreeMap<String, JsonValue>>,
    scope_cfg: &BTreeMap<String, JsonValue>,
    policy: &ExecuteLanePolicy,
    repo_root: &Path,
) -> Result<Vec<Vec<String>>, String> {
    let plan = validate_fast_plan(plan_opt, scope_cfg, policy)?;
    if let Some(targets) = ordinary_fast_targets(plan, scope_cfg, policy)? {
        let p = plan.unwrap();
        let handoffs: BTreeSet<&str> = p
            .get("ordinary_support_handoffs")
            .and_then(JsonValue::as_array)
            .map(|a| a.iter().filter_map(JsonValue::as_str).collect())
            .unwrap_or_default();
        let mut support: BTreeSet<&str> = handoffs.clone();
        if let Some(def) = p
            .get("ordinary_support_deferred")
            .and_then(JsonValue::as_array)
        {
            support.extend(def.iter().filter_map(JsonValue::as_str));
        }
        let mut cmds: Vec<Vec<String>> = targets
            .iter()
            .filter(|t| !handoffs.contains(t["package"].as_str().unwrap()))
            .map(|t| target_native_arguments(t))
            .collect();
        for pkg in support {
            cmds.push(vec![
                "-p".to_string(),
                pkg.to_string(),
                "--all-targets".to_string(),
            ]);
        }
        if p.get("distfs_clippy_contract_version")
            .and_then(JsonValue::as_int)
            == Some(1)
        {
            let manifests = load_workspace_manifests(repo_root)?;
            cmds.extend(load_distfs_clippy_commands(
                scope_cfg, policy, repo_root, &manifests,
            )?);
        }
        return Ok(cmds);
    }

    let mut cmds = vec![compute_required_arguments(
        "native", plan, scope_cfg, policy, repo_root,
    )?];
    if let Some(ff_targets) = ordinary_full_fast_targets(plan, scope_cfg, policy)? {
        for t in ff_targets {
            cmds.push(target_native_arguments(t));
        }
    }
    if let Some(p) = plan
        && p.contains_key("risk_test_inventory_version")
    {
        let r_targets = target_inventory(
            p,
            "risk_test_inventory_version",
            "ordinary_risk_targets",
            scope_cfg,
            policy,
        )?;
        for t in &r_targets {
            let feats: Vec<&str> = t["features"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(JsonValue::as_str)
                .collect();
            if t["target_kind"].as_str() != Some("test")
                || t["default_features"].as_bool() != Some(true)
                || feats != ["test_tier_full"]
            {
                return Err(
                    "risk targets require complete default-feature full integrations".to_string(),
                );
            }
        }
        if p.get("test_policy_changed").and_then(JsonValue::as_bool) == Some(true) {
            let manifests = load_workspace_manifests(repo_root)?;
            if let Some(expanded) =
                policy_expanded_packages(Some(p), scope_cfg, policy, &manifests)?
            {
                for t in r_targets {
                    if !expanded.contains(t["package"].as_str().unwrap()) {
                        cmds.push(target_native_arguments(t));
                    }
                }
            }
        } else {
            for t in r_targets {
                cmds.push(target_native_arguments(t));
            }
        }
    }
    Ok(cmds)
}

pub fn validate_ordinary_partition_selection(
    plan_opt: Option<&BTreeMap<String, JsonValue>>,
    partition: &str,
    scope_cfg: &BTreeMap<String, JsonValue>,
    policy: &ExecuteLanePolicy,
) -> Result<(), String> {
    let plan = validate_fast_plan(plan_opt, scope_cfg, policy)?;
    let partitions: Vec<String> = match plan {
        None => vec!["all".to_string()],
        Some(p) => {
            if p.contains_key("ordinary_execution_contract") {
                let c = resolve_ordinary_execution_contract(p, policy)?;
                c["partitions"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter_map(JsonValue::as_str)
                    .map(ToString::to_string)
                    .collect()
            } else if let Some(arr) = p.get("ordinary_partitions").and_then(JsonValue::as_array) {
                arr.iter()
                    .filter_map(JsonValue::as_str)
                    .map(ToString::to_string)
                    .collect()
            } else {
                vec!["all".to_string()]
            }
        }
    };
    if let Some(p) = plan
        && matches!(
            p.get("ordinary_artifact_partition_version")
                .and_then(JsonValue::as_int),
            Some(1 | 2)
        )
    {
        if !partitions.iter().any(|x| x == partition) {
            return Err("unknown complete ordinary artifact partition".to_string());
        }
        return Ok(());
    }
    if !partitions.iter().any(|x| x == partition) {
        return Err("unknown ordinary partition for the complete parent plan".to_string());
    }
    if partition == "all" {
        return Ok(());
    }
    let targets = ordinary_fast_targets(plan, scope_cfg, policy)?.unwrap_or_default();
    if !targets
        .iter()
        .any(|t| t["package"].as_str() == Some(partition))
    {
        return Err("ordinary partition has no complete targets".to_string());
    }
    Ok(())
}

fn load_json_obj(path: &Path, label: &str) -> Result<BTreeMap<String, JsonValue>, String> {
    let raw = fs::read_to_string(path)
        .map_err(|e| format!("cannot read {label} '{}': {e}", path.display()))?;
    parse_json_strict(&raw)?
        .as_object()
        .cloned()
        .ok_or_else(|| format!("{label} must be a JSON object"))
}

pub fn run_execute_lane_cli(args: &[String]) -> Result<String, String> {
    let Some(sub) = args.first().map(String::as_str) else {
        return Err(
            "execute-lane requires a subcommand: formal-plan | shards | required-args".to_string(),
        );
    };
    let mut plan_file: Option<PathBuf> = None;
    let mut plan_inline: Option<String> = None;
    let mut scope_cfg_path: Option<PathBuf> = None;
    let mut lane_policy_path: Option<PathBuf> = None;
    let mut formal_cfg_path: Option<PathBuf> = None;
    let mut formal_auth_path: Option<PathBuf> = None;
    let mut github_output: Option<PathBuf> = None;
    let mut output_key = "run_formal_process".to_string();
    let mut needs_inline: Option<String> = None;
    let mut selected_flag: Option<bool> = None;
    let mut phase = "native".to_string();
    let mut ordinary_partition: Option<String> = None;
    let mut repo_root = PathBuf::from(".");
    let mut head_sha: Option<String> = None;
    let mut source_sha: Option<String> = None;
    let mut skip_identity_check = false;
    let mut json_out = false;

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--plan-file" | "--plan" if sub != "formal-plan" || args[i] == "--plan-file" => {
                i += 1;
                plan_file = Some(PathBuf::from(
                    args.get(i).ok_or("missing path for --plan-file")?,
                ));
            }
            "--plan" => {
                i += 1;
                let v = args.get(i).ok_or("missing value for --plan")?;
                if v.trim_start().starts_with('{') {
                    plan_inline = Some(v.clone());
                } else {
                    plan_file = Some(PathBuf::from(v));
                }
            }
            "--plan-json" => {
                i += 1;
                plan_inline = Some(args.get(i).ok_or("missing JSON for --plan-json")?.clone());
            }
            "--config" => {
                i += 1;
                scope_cfg_path = Some(PathBuf::from(
                    args.get(i).ok_or("missing path for --config")?,
                ));
            }
            "--lane-policy" => {
                i += 1;
                lane_policy_path = Some(PathBuf::from(
                    args.get(i).ok_or("missing path for --lane-policy")?,
                ));
            }
            "--formal-config" => {
                i += 1;
                formal_cfg_path = Some(PathBuf::from(
                    args.get(i).ok_or("missing path for --formal-config")?,
                ));
            }
            "--formal-authority" => {
                i += 1;
                formal_auth_path = Some(PathBuf::from(
                    args.get(i).ok_or("missing path for --formal-authority")?,
                ));
            }
            "--github-output" => {
                i += 1;
                github_output = Some(PathBuf::from(
                    args.get(i).ok_or("missing path for --github-output")?,
                ));
            }
            "--output-key" => {
                i += 1;
                output_key = args.get(i).ok_or("missing value for --output-key")?.clone();
            }
            "--needs" => {
                i += 1;
                needs_inline = Some(args.get(i).ok_or("missing JSON for --needs")?.clone());
            }
            "--selected" => {
                i += 1;
                let s = args.get(i).ok_or("missing value for --selected")?;
                selected_flag = match s.as_str() {
                    "true" => Some(true),
                    "false" => Some(false),
                    _ => return Err("--selected must be 'true' or 'false'".to_string()),
                };
            }
            "--phase" => {
                i += 1;
                phase = args.get(i).ok_or("missing value for --phase")?.clone();
            }
            "--ordinary-partition" => {
                i += 1;
                ordinary_partition = Some(
                    args.get(i)
                        .ok_or("missing value for --ordinary-partition")?
                        .clone(),
                );
            }
            "--repo-root" => {
                i += 1;
                repo_root = PathBuf::from(args.get(i).ok_or("missing dir for --repo-root")?);
            }
            "--head-sha" => {
                i += 1;
                head_sha = Some(args.get(i).ok_or("missing value for --head-sha")?.clone());
            }
            "--source-sha" => {
                i += 1;
                source_sha = Some(args.get(i).ok_or("missing value for --source-sha")?.clone());
            }
            "--skip-identity-check" => skip_identity_check = true,
            "--json" => json_out = true,
            other => return Err(format!("unknown argument '{other}' for execute-lane {sub}")),
        }
        i += 1;
    }

    let policy = ExecuteLanePolicy::load(
        lane_policy_path
            .as_deref()
            .ok_or("--lane-policy <path> is required")?,
    )?;
    let plan_obj = if let Some(raw) = plan_inline {
        Some(
            parse_json_strict(&raw)?
                .as_object()
                .cloned()
                .ok_or("plan must be a JSON object")?,
        )
    } else if let Some(ref pf) = plan_file {
        Some(load_json_obj(pf, "plan")?)
    } else {
        None
    };

    if let Some(ref p) = plan_obj
        && sub != "formal-plan"
    {
        let scope_empty = BTreeMap::new();
        let sc = if let Some(ref sp) = scope_cfg_path {
            load_json_obj(sp, "scope config")?
        } else {
            scope_empty
        };
        let _ = resolve_ordinary_execution_contract(p, &policy)?;
        if validate_fast_plan(Some(p), &sc, &policy)?.is_none() {
            return Err("explicit execution plan must be versioned".to_string());
        }
    }

    match sub {
        "formal-plan" => {
            if let Some(raw_needs) = needs_inline {
                let sel = selected_flag.ok_or("missing --selected for formal-plan --needs")?;
                let needs_obj = parse_json_strict(&raw_needs)?
                    .as_object()
                    .cloned()
                    .ok_or("--needs must be a JSON object")?;
                let status = formal_plan_aggregate(sel, &needs_obj, &policy)?;
                if json_out {
                    let mut m = BTreeMap::new();
                    jput_str(&mut m, "status", status);
                    jput(&mut m, "selected", JsonValue::Bool(sel));
                    Ok(JsonValue::Object(m).to_pretty_json())
                } else {
                    Ok(status.to_string())
                }
            } else {
                let p = plan_obj
                    .as_ref()
                    .ok_or("formal-plan selection requires --plan or --plan-file")?;
                let sc = load_json_obj(
                    scope_cfg_path
                        .as_deref()
                        .ok_or("formal-plan selection requires --config")?,
                    "scope config",
                )?;
                let sel = formal_plan_selected(p, &sc, &policy)?;
                if let Some(ref go) = github_output {
                    append_formal_github_output(go, &output_key, sel)?;
                }
                if json_out {
                    let mut m = BTreeMap::new();
                    jput(&mut m, "selected", JsonValue::Bool(sel));
                    Ok(JsonValue::Object(m).to_pretty_json())
                } else {
                    Ok(format!(
                        "{output_key}={}",
                        if sel { "true" } else { "false" }
                    ))
                }
            }
        }
        "shards" => {
            let sc = match scope_cfg_path {
                Some(ref sp) => load_json_obj(sp, "scope config")?,
                None => BTreeMap::new(),
            };
            let validated = validate_fast_plan(plan_obj.as_ref(), &sc, &policy)?;
            let fc_path = formal_cfg_path
                .as_deref()
                .ok_or("shards requires --formal-config <suites.json>")?;
            let cand_fc = load_json_obj(fc_path, "Formal config")?;
            let trusted_fc = match formal_auth_path {
                Some(ref ap) => Some(load_json_obj(ap, "Formal authority")?),
                None => None,
            };
            let list = formal_shards(validated, &cand_fc, trusted_fc.as_ref(), &policy)?;
            let arr = JsonValue::Array(list.into_iter().map(JsonValue::Str).collect());
            Ok(arr.to_compact_json())
        }
        "required-args" => {
            let sc = load_json_obj(
                scope_cfg_path
                    .as_deref()
                    .ok_or("required-args requires --config <scope.json>")?,
                "scope config",
            )?;
            if !skip_identity_check {
                validate_plan_identity(
                    plan_obj.as_ref(),
                    &sc,
                    &policy,
                    &repo_root,
                    head_sha.as_deref(),
                    source_sha.as_deref(),
                )?;
            }
            match phase.as_str() {
                "partition" => {
                    let part = ordinary_partition
                        .as_deref()
                        .ok_or("partition validation requires --ordinary-partition")?;
                    validate_ordinary_partition_selection(plan_obj.as_ref(), part, &sc, &policy)?;
                    if json_out {
                        let mut m = BTreeMap::new();
                        jput(&mut m, "valid", JsonValue::Bool(true));
                        jput_str(&mut m, "ordinary_partition", part);
                        Ok(JsonValue::Object(m).to_pretty_json())
                    } else {
                        Ok(String::new())
                    }
                }
                "native-commands" => {
                    let cmds = compute_required_native_commands(
                        plan_obj.as_ref(),
                        &sc,
                        &policy,
                        &repo_root,
                    )?;
                    let j_cmds = JsonValue::Array(
                        cmds.into_iter()
                            .map(|c| JsonValue::Array(c.into_iter().map(JsonValue::Str).collect()))
                            .collect(),
                    );
                    Ok(j_cmds.to_compact_json())
                }
                "distfs-clippy-commands" => {
                    let manifests = load_workspace_manifests(&repo_root)?;
                    let cmds = load_distfs_clippy_commands(&sc, &policy, &repo_root, &manifests)?;
                    if json_out {
                        let j_cmds = JsonValue::Array(
                            cmds.into_iter()
                                .map(|c| {
                                    JsonValue::Array(c.into_iter().map(JsonValue::Str).collect())
                                })
                                .collect(),
                        );
                        Ok(j_cmds.to_compact_json())
                    } else {
                        Ok(cmds
                            .into_iter()
                            .map(|c| c.join(" "))
                            .collect::<Vec<_>>()
                            .join("\n"))
                    }
                }
                other => {
                    let args_out = compute_required_arguments(
                        other,
                        plan_obj.as_ref(),
                        &sc,
                        &policy,
                        &repo_root,
                    )?;
                    if json_out {
                        let mut m = BTreeMap::new();
                        jput(
                            &mut m,
                            "arguments",
                            JsonValue::Array(args_out.into_iter().map(JsonValue::Str).collect()),
                        );
                        Ok(JsonValue::Object(m).to_pretty_json())
                    } else {
                        Ok(args_out.join("\n"))
                    }
                }
            }
        }
        other => Err(format!("unknown execute-lane subcommand '{other}'")),
    }
}

pub fn cmd_execute_lane(args: &[String]) -> i32 {
    match run_execute_lane_cli(args) {
        Ok(out) => {
            if !out.is_empty() {
                println!("{out}");
            }
            0
        }
        Err(err) => {
            eprintln!("ci-execute-lane: {err}");
            1
        }
    }
}
