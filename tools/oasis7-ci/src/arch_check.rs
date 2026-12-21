//! Native declarative architecture boundary, Cargo profile closure, and source-rule inspector.
//!
//! Domain-neutral (`R1` zero business crate/path literals): evaluates declarative `rules`,
//! `source_rules`, optional `anchor_reference_rules`, and optional `feature_unification_rules`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Instant;

use crate::arch_check_helpers::{
    allowed_test_path, build_witness, dep_location_json, evaluate_anchor_reference_rule,
    evaluate_feature_unification_rule, expanded_paths, extract_metadata_packages, matches_identity,
    parse_tree_nodes, resolved_declaration, run_vec_cmd, str_slice_json,
};
use crate::arch_feature_policy::{parse_feature_policy_entries, run_clean_cmd};
use crate::arch_ordinary_policy::{
    OrdinaryPolicyCheckout, validate_scope_and_tiering_capabilities,
    verify_ordinary_targets_fast_plan,
};
use crate::json_lite::{JsonValue, jput, jput_str, parse_json_strict};
use crate::rust_lexer::{evaluate_source_rule_json, json_str_vec, verify_upstream_anchor};
use crate::sha256::sha256_hex;
use crate::toml_lite::{TomlValue, parse_toml};

pub const ARCH_TOOL_VERSION: i64 = 1;

#[derive(Debug, Clone)]
pub(crate) struct MetaDep {
    pub(crate) name: String,
    pub(crate) rename: Option<String>,
    pub(crate) source: Option<String>,
    pub(crate) path: Option<String>,
    pub(crate) kind: String,
    pub(crate) target: Option<String>,
    pub(crate) optional: bool,
    pub(crate) uses_default_features: bool,
    pub(crate) features: Vec<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct ResolvedEdge {
    pub(crate) pkg: String,
    pub(crate) name: String,
    pub(crate) dep_kinds: Vec<(String, Option<String>)>,
}

#[derive(Debug, Clone)]
pub(crate) struct MetaPackage {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) version: String,
    pub(crate) source: Option<String>,
    pub(crate) manifest_path: String,
    pub(crate) features: BTreeSet<String>,
    pub(crate) has_lib_target: bool,
    pub(crate) has_bin_target: bool,
    pub(crate) is_proc_macro: bool,
    pub(crate) dependencies: Vec<MetaDep>,
    pub(crate) resolved_deps: Vec<ResolvedEdge>,
}

pub fn validate_architecture_config(config: &JsonValue) -> Result<(), String> {
    let obj = config.as_object().ok_or("invalid rule document")?;
    let allowed = [
        "revision",
        "rules",
        "feature_policy",
        "source_rules",
        "anchor_reference_rules",
        "feature_unification_rules",
    ];
    if !obj.contains_key("revision")
        || !obj.contains_key("rules")
        || obj.keys().any(|k| !allowed.contains(&k.as_str()))
        || obj.get("revision").and_then(JsonValue::as_int) != Some(ARCH_TOOL_VERSION)
    {
        return Err("invalid rule document".to_string());
    }
    let rules = obj
        .get("rules")
        .and_then(JsonValue::as_array)
        .filter(|a| !a.is_empty())
        .ok_or("invalid rule document")?;
    if let Some(fp) = obj.get("feature_policy") {
        let _ = parse_feature_policy_entries(fp)?;
    }

    let mut seen_keys = BTreeSet::new();
    if let Some(sr_val) = obj.get("source_rules") {
        let sr_arr = sr_val.as_array().ok_or("source_rules must be a list")?;
        let req = ["file", "key", "level", "owner", "upstream"];
        let opt = [
            "allowed_entries",
            "allowed_macros",
            "exceptions",
            "forbidden_calls",
            "forbidden_macros",
            "forbidden_methods",
            "forbidden_paths",
            "function_prefixes",
            "functions",
        ];
        for srule in sr_arr {
            let so = srule.as_object().ok_or("invalid source rule fields")?;
            if req.iter().any(|k| !so.contains_key(*k))
                || so
                    .keys()
                    .any(|k| !req.contains(&k.as_str()) && !opt.contains(&k.as_str()))
            {
                return Err("invalid source rule fields".to_string());
            }
            let k = so
                .get("key")
                .and_then(JsonValue::as_str)
                .filter(|s| !s.trim().is_empty())
                .ok_or("duplicate or invalid source rule key")?;
            if !seen_keys.insert(k.to_string()) {
                return Err("duplicate or invalid source rule key".to_string());
            }
            let up = so
                .get("upstream")
                .and_then(JsonValue::as_str)
                .ok_or("source rule upstream must include path#anchor")?;
            if up.matches('#').count() != 1 {
                return Err("source rule upstream must include path#anchor".to_string());
            }
            let lvl = so
                .get("level")
                .and_then(JsonValue::as_str)
                .ok_or("invalid source rule level")?;
            if !matches!(lvl, "error" | "warning") {
                return Err("invalid source rule level".to_string());
            }
            let _ = so
                .get("file")
                .and_then(JsonValue::as_str)
                .filter(|s| !s.trim().is_empty())
                .ok_or("invalid source rule file")?;
            let has_fns = so
                .get("functions")
                .and_then(JsonValue::as_array)
                .is_some_and(|a| !a.is_empty());
            let has_pfxs = so
                .get("function_prefixes")
                .and_then(JsonValue::as_array)
                .is_some_and(|a| !a.is_empty());
            if !has_fns && !has_pfxs {
                return Err("source rule must register functions or function_prefixes".to_string());
            }
            for lf in opt {
                if let Some(v) = so.get(lf)
                    && v.as_array().is_none()
                {
                    return Err(format!("source rule field must be a list: {lf}"));
                }
            }
        }
    }

    let rule_req = [
        "allows",
        "declaration_kinds",
        "exceptions",
        "forbidden",
        "key",
        "kinds",
        "profiles",
        "required_profiles",
        "roots",
        "upstream",
    ];
    let rule_opt = [
        "empty_default",
        "forbidden_feature_tokens",
        "test_edges",
        "test_kinds",
    ];
    for r_val in rules {
        let ro = r_val.as_object().ok_or("invalid rule fields")?;
        if rule_req.iter().any(|k| !ro.contains_key(*k))
            || ro
                .keys()
                .any(|k| !rule_req.contains(&k.as_str()) && !rule_opt.contains(&k.as_str()))
        {
            return Err("invalid rule fields".to_string());
        }
        let k = ro
            .get("key")
            .and_then(JsonValue::as_str)
            .ok_or("duplicate key or missing roots")?;
        let roots = ro
            .get("roots")
            .and_then(JsonValue::as_array)
            .filter(|a| !a.is_empty())
            .ok_or("duplicate key or missing roots")?;
        if !seen_keys.insert(k.to_string()) {
            return Err("duplicate key or missing roots".to_string());
        }
        let up = ro
            .get("upstream")
            .and_then(JsonValue::as_str)
            .ok_or("upstream must include path#anchor")?;
        if up.matches('#').count() != 1 {
            return Err("upstream must include path#anchor".to_string());
        }
        let forbidden = ro
            .get("forbidden")
            .and_then(JsonValue::as_array)
            .ok_or("invalid package identity")?;
        for ident in roots.iter().chain(forbidden.iter()) {
            let io = ident.as_object().ok_or("invalid package identity")?;
            if !io.contains_key("name")
                || io
                    .keys()
                    .any(|ik| !matches!(ik.as_str(), "name" | "version" | "source"))
            {
                return Err("invalid package identity".to_string());
            }
        }
        let kinds = json_str_vec(ro.get("kinds"))?;
        let decl_kinds = json_str_vec(ro.get("declaration_kinds"))?;
        for kl in [&kinds, &decl_kinds] {
            if kl
                .iter()
                .any(|x| !matches!(x.as_str(), "normal" | "build" | "dev"))
            {
                return Err("invalid edge kinds".to_string());
            }
        }
        let kinds_set: BTreeSet<&str> = kinds.iter().map(String::as_str).collect();
        if kinds_set != BTreeSet::from(["normal", "build"]) {
            return Err("production graph must contain exactly normal/build kinds".to_string());
        }
        if let Some(tk) = ro.get("test_kinds") {
            let tk_vec = json_str_vec(Some(tk))?;
            let tk_set: BTreeSet<&str> = tk_vec.iter().map(String::as_str).collect();
            if tk_set != BTreeSet::from(["normal", "build"])
                && tk_set != BTreeSet::from(["normal", "build", "dev"])
            {
                return Err("invalid test closure kinds".to_string());
            }
        }
        let req_profs = json_str_vec(ro.get("required_profiles"))?;
        let req_prof_set: BTreeSet<&str> = req_profs.iter().map(String::as_str).collect();
        if req_profs.is_empty() || req_prof_set.len() != req_profs.len() {
            return Err("invalid required profile registry".to_string());
        }
        if ro
            .get("exceptions")
            .and_then(JsonValue::as_array)
            .is_none_or(|a| !a.is_empty())
        {
            return Err("migration exceptions are not supported in revision 1".to_string());
        }
        let profiles = ro
            .get("profiles")
            .and_then(JsonValue::as_array)
            .ok_or("invalid profile fields")?;
        let mut prof_ids = BTreeSet::new();
        for p_val in profiles {
            let po = p_val.as_object().ok_or("invalid profile fields")?;
            let p_keys = ["default_features", "features", "id", "mode", "target"];
            if po.len() != 5 || p_keys.iter().any(|pk| !po.contains_key(*pk)) {
                return Err("invalid profile fields".to_string());
            }
            let pid = po
                .get("id")
                .and_then(JsonValue::as_str)
                .ok_or("invalid or duplicate profile")?;
            let ptgt = po
                .get("target")
                .and_then(JsonValue::as_str)
                .ok_or("invalid or duplicate profile")?;
            let pmode = po
                .get("mode")
                .and_then(JsonValue::as_str)
                .ok_or("invalid or duplicate profile")?;
            if !prof_ids.insert(pid.to_string())
                || ptgt == "all"
                || !matches!(pmode, "production" | "test")
            {
                return Err("invalid or duplicate profile".to_string());
            }
            if po
                .get("default_features")
                .and_then(JsonValue::as_bool)
                .is_none()
                || po.get("features").and_then(JsonValue::as_array).is_none()
            {
                return Err("invalid feature selection".to_string());
            }
        }
        if let Some(te_val) = ro.get("test_edges") {
            let te_arr = te_val.as_array().ok_or("invalid test edge allowance")?;
            let te_keys = [
                "cfg",
                "default_features",
                "dependency",
                "features",
                "kind",
                "profiles",
                "purpose",
                "root",
                "target",
                "upstream",
            ];
            for allow_val in te_arr {
                let ao = allow_val.as_object().ok_or("invalid test edge allowance")?;
                if ao.len() != te_keys.len() || te_keys.iter().any(|ak| !ao.contains_key(*ak)) {
                    return Err("invalid test edge allowance".to_string());
                }
                let purpose = ao.get("purpose").and_then(JsonValue::as_str).unwrap_or("");
                let aup = ao.get("upstream").and_then(JsonValue::as_str).unwrap_or("");
                if purpose.is_empty()
                    || !aup.contains('#')
                    || ao
                        .get("default_features")
                        .and_then(JsonValue::as_bool)
                        .is_none()
                    || ao.get("features").and_then(JsonValue::as_array).is_none()
                {
                    return Err("imprecise test edge allowance".to_string());
                }
                let akind = ao.get("kind").and_then(JsonValue::as_str).unwrap_or("");
                let atgt = ao.get("target").and_then(JsonValue::as_str).unwrap_or("");
                let aprofs = json_str_vec(ao.get("profiles"))?;
                if akind != "dev"
                    || atgt.is_empty()
                    || atgt == "all"
                    || aprofs.is_empty()
                    || aprofs.iter().any(|ap| !prof_ids.contains(ap))
                {
                    return Err(
                        "test edge allowance requires exact dev kind/target/profiles".to_string(),
                    );
                }
                for side in ["root", "dependency"] {
                    let so = ao
                        .get(side)
                        .and_then(JsonValue::as_object)
                        .ok_or("test allowance requires precise package source identity")?;
                    if !so.contains_key("name")
                        || !so.contains_key("source")
                        || so
                            .keys()
                            .any(|sk| !matches!(sk.as_str(), "name" | "source" | "version"))
                    {
                        return Err(
                            "test allowance requires precise package source identity".to_string()
                        );
                    }
                }
            }
        }
    }
    Ok(())
}

pub fn inspect_architecture(
    repo_root: &Path,
    config: &JsonValue,
    supplement: Option<&JsonValue>,
    builds: bool,
    selected_profiles: Option<&BTreeSet<String>>,
    plan: Option<&JsonValue>,
) -> Result<(JsonValue, bool), String> {
    validate_architecture_config(config)?;
    let root = repo_root
        .canonicalize()
        .map_err(|e| format!("cannot canonicalize repo_root: {e}"))?;
    let lock_path = root.join("Cargo.lock");
    let lock_bytes = fs::read(&lock_path).map_err(|_| "missing Cargo.lock".to_string())?;
    let lock_sha256 = sha256_hex(&lock_bytes);

    let toolchain = run_clean_cmd(&root, &["rustc", "-vV"])?;
    let host = toolchain
        .lines()
        .find_map(|l| l.strip_prefix("host: "))
        .ok_or("rustc -vV missing host triple")?
        .trim()
        .to_string();

    let mut commands: Vec<Vec<String>> = Vec::new();
    let meta_argv = [
        "cargo",
        "metadata",
        "--offline",
        "--locked",
        "--all-features",
        "--format-version",
        "1",
    ];
    commands.push(meta_argv.iter().map(|s| (*s).to_string()).collect());
    let meta_json = parse_json_strict(&run_clean_cmd(&root, &meta_argv)?)?;
    let (packages, member_indices) = extract_metadata_packages(&meta_json)?;
    let members: Vec<&MetaPackage> = member_indices.iter().map(|&i| &packages[i]).collect();

    let tested_head = run_clean_cmd(&root, &["git", "rev-parse", "HEAD"])?
        .trim()
        .to_string();
    let tested_tree = run_clean_cmd(&root, &["git", "rev-parse", "HEAD^{tree}"])?
        .trim()
        .to_string();
    let tracked_changes = !run_clean_cmd(
        &root,
        &["git", "status", "--porcelain", "--untracked-files=no"],
    )?
    .trim()
    .is_empty();
    let source_sha = std::env::var("SOURCE_SHA").unwrap_or_else(|_| tested_head.clone());

    let arch_plan = match plan {
        Some(p) => match p.as_object().and_then(|o| o.get("architecture")) {
            None => BTreeMap::new(),
            Some(a) => a.as_object().cloned().ok_or("invalid architecture plan")?,
        },
        None => BTreeMap::new(),
    };

    let ordinary_checkout = OrdinaryPolicyCheckout {
        repo_root: &root,
        tested_head: &tested_head,
        expected_source_sha: &source_sha,
        clean: !tracked_changes,
    };
    let scope_supported =
        validate_scope_and_tiering_capabilities(&ordinary_checkout, plan, &arch_plan, &members)?;
    let ordinary_policy_ok = scope_supported
        && verify_ordinary_targets_fast_plan(
            &ordinary_checkout,
            plan,
            &arch_plan,
            &packages,
            &members,
        )?;

    let mut targeted = scope_supported
        && arch_plan.get("version").and_then(JsonValue::as_int) == Some(1)
        && arch_plan.get("mode").and_then(JsonValue::as_str) == Some("targeted");
    let mut inputs = BTreeSet::new();
    if targeted {
        let pkg_list = arch_plan
            .get("packages")
            .and_then(JsonValue::as_array)
            .ok_or("invalid trusted architecture inputs")?;
        for pv in pkg_list {
            let ps = pv.as_str().ok_or("invalid trusted architecture inputs")?;
            inputs.insert(ps.to_string());
        }
        let arch_tested = arch_plan
            .get("tested")
            .and_then(JsonValue::as_str)
            .ok_or("trusted architecture plan does not match tested HEAD")?;
        let resolved_tested = run_clean_cmd(
            &root,
            &["git", "rev-parse", &format!("{arch_tested}^{{commit}}")],
        )?
        .trim()
        .to_string();
        if resolved_tested != tested_head {
            return Err("trusted architecture plan does not match tested HEAD".to_string());
        }
        if tracked_changes {
            targeted = false;
            inputs.clear();
        }
    }
    let ordinary_targets = targeted && !tracked_changes && ordinary_policy_ok;

    let mut graph_ms: u128 = 0;
    let mut build_ms: u128 = 0;
    let mut graph_profiles: i64 = 0;
    let mut build_profiles: i64 = 0;
    let mut deferred_build_profiles: i64 = 0;
    let mut deduplicated_build_profiles: i64 = 0;
    let mut completed_checks: BTreeMap<Vec<String>, BTreeMap<String, JsonValue>> = BTreeMap::new();
    let mut results: Vec<JsonValue> = Vec::new();
    let cargo_build_target_set =
        std::env::var_os("CARGO_BUILD_TARGET").is_some_and(|val| !val.is_empty());

    let cfg_obj = config.as_object().unwrap();
    let rules = cfg_obj.get("rules").and_then(JsonValue::as_array).unwrap();

    // Prefetch all unique read-only `cargo tree` queries concurrently across up to 4 workers
    // while keeping rule/root/profile evaluation and JSON output strictly deterministic.
    let mut unique_tree_cmds: BTreeSet<Vec<String>> = BTreeSet::new();
    for rule_val in rules {
        let rule = rule_val.as_object().unwrap();
        let roots = rule.get("roots").and_then(JsonValue::as_array).unwrap();
        let kinds = json_str_vec(rule.get("kinds"))?;
        let profiles = rule.get("profiles").and_then(JsonValue::as_array).unwrap();
        for ident_val in roots {
            let ident = ident_val.as_object().unwrap();
            let matched_roots: Vec<&MetaPackage> = members
                .iter()
                .copied()
                .filter(|m| matches_identity(ident, m))
                .collect();
            if matched_roots.len() != 1 {
                continue;
            }
            let pkg = matched_roots[0];
            for prof_val in profiles {
                let prof = prof_val.as_object().unwrap();
                let pid = prof.get("id").and_then(JsonValue::as_str).unwrap();
                if let Some(sel) = selected_profiles
                    && !sel.contains(pid)
                {
                    continue;
                }
                let pfeats = json_str_vec(prof.get("features"))?;
                if pfeats.iter().any(|f| !pkg.features.contains(f)) {
                    continue;
                }
                let ptgt_raw = prof.get("target").and_then(JsonValue::as_str).unwrap();
                let target = if ptgt_raw == "host" {
                    host.as_str()
                } else {
                    ptgt_raw
                };
                let pmode = prof.get("mode").and_then(JsonValue::as_str).unwrap();
                let def_feats = prof
                    .get("default_features")
                    .and_then(JsonValue::as_bool)
                    .unwrap();
                let tree_cmd =
                    build_cargo_tree_command(&pkg.name, target, def_feats, &pfeats, &kinds, pmode);
                if pmode == "test" {
                    let mut prod_cmd = tree_cmd.clone();
                    if let Some(pos) = prod_cmd.iter().position(|x| x == "--edges") {
                        prod_cmd[pos + 1] = "normal,build".to_string();
                    }
                    unique_tree_cmds.insert(prod_cmd);
                }
                unique_tree_cmds.insert(tree_cmd);
            }
        }
    }
    let prefetch_started = Instant::now();
    let prefetched_trees = prefetch_cargo_tree_commands(&root, unique_tree_cmds);
    graph_ms += prefetch_started.elapsed().as_millis();

    for rule_val in rules {
        let rule = rule_val.as_object().unwrap();
        let rule_key = rule.get("key").and_then(JsonValue::as_str).unwrap();
        let upstream = rule.get("upstream").and_then(JsonValue::as_str).unwrap();
        verify_upstream_anchor(&root, upstream)?;
        let roots = rule.get("roots").and_then(JsonValue::as_array).unwrap();
        let forbidden = rule.get("forbidden").and_then(JsonValue::as_array).unwrap();
        let decl_kinds = json_str_vec(rule.get("declaration_kinds"))?;
        let kinds = json_str_vec(rule.get("kinds"))?;
        let req_profs: BTreeSet<String> = json_str_vec(rule.get("required_profiles"))?
            .into_iter()
            .collect();
        let profiles = rule.get("profiles").and_then(JsonValue::as_array).unwrap();

        for ident_val in roots {
            let ident = ident_val.as_object().unwrap();
            let matched_roots: Vec<&MetaPackage> = members
                .iter()
                .copied()
                .filter(|m| matches_identity(ident, m))
                .collect();
            if matched_roots.len() != 1 {
                return Err(format!(
                    "root identity missing/ambiguous: {}",
                    ident_val.to_compact_json()
                ));
            }
            let pkg = matched_roots[0];
            let make_base_ctx = || {
                let mut m = BTreeMap::new();
                jput(&mut m, "rule", JsonValue::Str(rule_key.to_string()));
                jput(&mut m, "root", JsonValue::Str(pkg.id.clone()));
                jput(&mut m, "upstream", JsonValue::Str(upstream.to_string()));
                jput(&mut m, "allows", rule.get("allows").unwrap().clone());
                jput(
                    &mut m,
                    "exceptions",
                    rule.get("exceptions").unwrap().clone(),
                );
                jput(
                    &mut m,
                    "declaration_kinds",
                    rule.get("declaration_kinds").unwrap().clone(),
                );
                m
            };

            let registered_ids: BTreeSet<String> = profiles
                .iter()
                .filter_map(|p| p.as_object()?.get("id")?.as_str().map(ToString::to_string))
                .collect();
            for missing_id in req_profs.difference(&registered_ids) {
                let mut m = make_base_ctx();
                jput_str(&mut m, "status", "coverage_gap");
                jput_str(&mut m, "reason", "required profile not registered");
                jput(&mut m, "profile_id", JsonValue::Str(missing_id.clone()));
                results.push(JsonValue::Object(m));
            }

            // Direct declaration check
            for dep in &pkg.dependencies {
                if !decl_kinds.contains(&dep.kind) {
                    continue;
                }
                for forb_val in forbidden {
                    let forb = forb_val.as_object().unwrap();
                    if forb.get("name").and_then(JsonValue::as_str) != Some(dep.name.as_str()) {
                        continue;
                    }
                    let candidates = resolved_declaration(pkg, dep, &packages);
                    if candidates.is_empty() && forb.len() > 1 {
                        return Err(format!(
                            "cannot resolve constrained declaration: {}",
                            dep.name
                        ));
                    }
                    if forb.len() == 1 || candidates.iter().any(|c| matches_identity(forb, c)) {
                        let mut m = make_base_ctx();
                        jput_str(&mut m, "status", "violation");
                        jput_str(&mut m, "view", "declaration");
                        jput(&mut m, "forbidden", forb_val.clone());
                        jput(&mut m, "edge", dep_location_json(pkg, dep));
                        results.push(JsonValue::Object(m));
                    }
                }
            }

            // Manifest [features] check (`empty_default` & `forbidden_feature_tokens`)
            let manifest_raw = fs::read_to_string(&pkg.manifest_path)
                .map_err(|e| format!("cannot read '{}': {e}", pkg.manifest_path))?;
            let manifest_toml = parse_toml(&manifest_raw)
                .map_err(|e| format!("invalid TOML '{}': {e}", pkg.manifest_path))?;
            let empty_default = rule
                .get("empty_default")
                .and_then(JsonValue::as_bool)
                .unwrap_or(false);
            let forb_tokens: BTreeSet<String> = json_str_vec(rule.get("forbidden_feature_tokens"))?
                .into_iter()
                .collect();
            if let Some(feat_tbl) = manifest_toml.get("features").and_then(TomlValue::as_table) {
                if empty_default
                    && feat_tbl
                        .get("default")
                        .and_then(TomlValue::as_array)
                        .is_some_and(|a| !a.is_empty())
                {
                    let mut m = make_base_ctx();
                    jput_str(&mut m, "status", "violation");
                    jput(&mut m, "view", JsonValue::Str("features".to_string()));
                    jput_str(&mut m, "edge", "features.default");
                    results.push(JsonValue::Object(m));
                }
                for (fkey, fvals) in feat_tbl {
                    if let Some(arr) = fvals.as_array() {
                        for item in arr {
                            if let Some(val_str) = item.as_str() {
                                let last_seg = val_str.rsplit('/').next().unwrap_or(val_str);
                                let feat_name = last_seg.strip_prefix("dep:").unwrap_or(last_seg);
                                if forb_tokens.contains(feat_name) {
                                    let mut m = make_base_ctx();
                                    jput_str(&mut m, "status", "violation");
                                    jput_str(&mut m, "view", "features");
                                    jput_str(&mut m, "edge", format!("features.{fkey}"));
                                    jput_str(&mut m, "value", val_str.to_string());
                                    results.push(JsonValue::Object(m));
                                }
                            }
                        }
                    }
                }
            }

            // Per-profile Cargo tree & check
            for prof_val in profiles {
                let prof = prof_val.as_object().unwrap();
                let pid = prof.get("id").and_then(JsonValue::as_str).unwrap();
                let ptgt_raw = prof.get("target").and_then(JsonValue::as_str).unwrap();
                let target = if ptgt_raw == "host" {
                    host.as_str()
                } else {
                    ptgt_raw
                };
                let pmode = prof.get("mode").and_then(JsonValue::as_str).unwrap();
                let def_feats = prof
                    .get("default_features")
                    .and_then(JsonValue::as_bool)
                    .unwrap();
                let pfeats = json_str_vec(prof.get("features"))?;

                let make_scope = || {
                    let mut m = make_base_ctx();
                    jput(&mut m, "profile", prof_val.clone());
                    jput(&mut m, "target", JsonValue::Str(target.to_string()));
                    m
                };

                if let Some(sel) = selected_profiles
                    && !sel.contains(pid)
                {
                    let mut m = make_scope();
                    jput_str(&mut m, "status", "coverage_gap");
                    jput_str(&mut m, "reason", "required profile not selected");
                    results.push(JsonValue::Object(m));
                    continue;
                }

                let missing_feats: Vec<String> = pfeats
                    .iter()
                    .filter(|f| !pkg.features.contains(*f))
                    .cloned()
                    .collect();
                if !missing_feats.is_empty() {
                    let mut m = make_scope();
                    jput_str(&mut m, "status", "coverage_gap");
                    jput_str(
                        &mut m,
                        "reason",
                        format!("unregistered features: {missing_feats:?}"),
                    );
                    results.push(JsonValue::Object(m));
                    continue;
                }

                let tree_cmd =
                    build_cargo_tree_command(&pkg.name, target, def_feats, &pfeats, &kinds, pmode);
                commands.push(tree_cmd.clone());

                let started = Instant::now();
                let tree_raw = match prefetched_trees.get(&tree_cmd) {
                    Some(res) => res.clone(),
                    None => run_vec_cmd(&root, &tree_cmd),
                };
                let tree_res = tree_raw.and_then(|out| parse_tree_nodes(&out, &packages));
                let nodes = match tree_res {
                    Ok(n) => n,
                    Err(err) => {
                        let mut m = make_scope();
                        jput_str(&mut m, "status", "inspection_error");
                        jput(&mut m, "reason", JsonValue::Str(err));
                        jput(&mut m, "command", str_slice_json(&tree_cmd));
                        results.push(JsonValue::Object(m));
                        continue;
                    }
                };

                let mut prod_children: BTreeSet<String> = BTreeSet::new();
                let mut closure_nodes = nodes.clone();
                if pmode == "test" {
                    let mut prod_cmd = tree_cmd.clone();
                    if let Some(pos) = prod_cmd.iter().position(|x| x == "--edges") {
                        prod_cmd[pos + 1] = "normal,build".to_string();
                    }
                    commands.push(prod_cmd.clone());
                    let prod_raw = match prefetched_trees.get(&prod_cmd) {
                        Some(res) => res.clone(),
                        None => run_vec_cmd(&root, &prod_cmd),
                    };
                    match prod_raw.and_then(|out| parse_tree_nodes(&out, &packages)) {
                        Ok(pnodes) => {
                            for (p_idx, path, _) in &pnodes {
                                if path.len() == 2 {
                                    prod_children.insert(packages[*p_idx].id.clone());
                                }
                            }
                            let test_kinds = rule
                                .get("test_kinds")
                                .map(|tk| json_str_vec(Some(tk)).unwrap_or_default())
                                .unwrap_or_else(|| {
                                    vec![
                                        "normal".to_string(),
                                        "build".to_string(),
                                        "dev".to_string(),
                                    ]
                                });
                            if !test_kinds.iter().any(|k| k == "dev") {
                                closure_nodes = pnodes;
                            }
                        }
                        Err(err) => {
                            let mut m = make_scope();
                            jput_str(&mut m, "status", "inspection_error");
                            jput(&mut m, "reason", JsonValue::Str(err));
                            jput(&mut m, "command", str_slice_json(&prod_cmd));
                            results.push(JsonValue::Object(m));
                            continue;
                        }
                    }
                }

                let profile_start = results.len();
                for (dep_idx, path, enabled) in expanded_paths(&closure_nodes, |child_idx| {
                    let child = &packages[child_idx];
                    !prod_children.contains(&child.id) && allowed_test_path(rule, prof, pkg, child)
                }) {
                    let dep = &packages[dep_idx];
                    if forbidden
                        .iter()
                        .filter_map(JsonValue::as_object)
                        .any(|f| matches_identity(f, dep))
                    {
                        let edges_json = match build_witness(&path, &packages, &host, target) {
                            Ok(w) => w,
                            Err(err) => {
                                let mut m = make_scope();
                                jput_str(&mut m, "status", "inspection_error");
                                jput(&mut m, "reason", JsonValue::Str(err));
                                results.push(JsonValue::Object(m));
                                continue;
                            }
                        };
                        let mut m = make_scope();
                        jput_str(&mut m, "status", "violation");
                        jput(&mut m, "view", JsonValue::Str("closure".to_string()));
                        jput(&mut m, "forbidden", JsonValue::Str(dep.id.clone()));
                        jput(&mut m, "enabled_features", str_slice_json(&enabled));
                        let path_ids: Vec<String> =
                            path.iter().map(|&idx| packages[idx].id.clone()).collect();
                        jput(&mut m, "path", str_slice_json(&path_ids));
                        jput(&mut m, "edges", edges_json);
                        jput(&mut m, "command", str_slice_json(&tree_cmd));
                        results.push(JsonValue::Object(m));
                    }
                }
                graph_ms += started.elapsed().as_millis();
                graph_profiles += 1;
                let graph_ok = results.len() == profile_start;
                let affected: Vec<String> = nodes
                    .iter()
                    .filter(|(p_idx, _, _)| {
                        packages[*p_idx].source.is_none() && inputs.contains(&packages[*p_idx].name)
                    })
                    .map(|(p_idx, _, _)| packages[*p_idx].name.clone())
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect();
                let required = !targeted || !affected.is_empty();
                {
                    let mut m = make_scope();
                    jput_str(
                        &mut m,
                        "status",
                        if graph_ok { "pass" } else { "violation" }.to_string(),
                    );
                    jput(&mut m, "view", JsonValue::Str("closure".to_string()));
                    jput(&mut m, "build_required", JsonValue::Bool(required));
                    jput(&mut m, "changed_inputs", str_slice_json(&affected));
                    results.push(JsonValue::Object(m));
                }

                let build_cmd = build_cargo_check_command(
                    &pkg.name,
                    target,
                    &host,
                    def_feats,
                    &pfeats,
                    pmode,
                    pkg.has_lib_target,
                    pkg.has_bin_target,
                    cargo_build_target_set,
                );

                if !builds {
                    let mut m = make_scope();
                    jput_str(&mut m, "status", "coverage_gap");
                    m.insert(
                        "reason".to_string(),
                        JsonValue::Str("graph inspected; target build not executed".to_string()),
                    );
                    results.push(JsonValue::Object(m));
                } else if !required {
                    let mut m = make_scope();
                    jput_str(&mut m, "status", "not_required");
                    jput(&mut m, "view", JsonValue::Str("build".to_string()));
                    jput_str(&mut m, "reason", "no changed input in profile graph");
                    results.push(JsonValue::Object(m));
                } else if ordinary_targets {
                    deferred_build_profiles += 1;
                    let mut m = make_scope();
                    jput_str(&mut m, "status", "deferred_to_full");
                    jput(&mut m, "view", JsonValue::Str("build".to_string()));
                    m.insert(
                        "reason".to_string(),
                        JsonValue::Str(
                            "validated ordinary fast targets cover every direct input; extra profile compilation remains in full"
                                .to_string(),
                        ),
                    );
                    jput_str(&mut m, "build_policy", "ordinary-targets");
                    jput(&mut m, "deferred_command", str_slice_json(&build_cmd));
                    results.push(JsonValue::Object(m));
                } else if !tracked_changes && completed_checks.contains_key(&build_cmd) {
                    deduplicated_build_profiles += 1;
                    let mut m = make_scope();
                    jput_str(&mut m, "status", "covered_by_same_run");
                    jput(&mut m, "view", JsonValue::Str("build".to_string()));
                    jput_str(
                        &mut m,
                        "reason",
                        "identical Cargo check already succeeded in this architecture inspection"
                            .to_string(),
                    );
                    jput_str(&mut m, "build_policy", "architecture-exact-command-dedup");
                    jput(&mut m, "deferred_command", str_slice_json(&build_cmd));
                    jput(
                        &mut m,
                        "covered_by",
                        JsonValue::Object(completed_checks[&build_cmd].clone()),
                    );
                    results.push(JsonValue::Object(m));
                } else {
                    commands.push(build_cmd.clone());
                    let b_start = Instant::now();
                    let b_res = run_vec_cmd(&root, &build_cmd);
                    build_ms += b_start.elapsed().as_millis();
                    build_profiles += 1;
                    match b_res {
                        Ok(_) => {
                            let mut cov = BTreeMap::new();
                            jput(&mut cov, "rule", JsonValue::Str(rule_key.to_string()));
                            jput(&mut cov, "root", JsonValue::Str(pkg.id.clone()));
                            jput(&mut cov, "profile", JsonValue::Str(pid.to_string()));
                            completed_checks.insert(build_cmd.clone(), cov);

                            let mut m = make_scope();
                            jput(&mut m, "status", JsonValue::Str("pass".to_string()));
                            jput(&mut m, "view", JsonValue::Str("build".to_string()));
                            jput(&mut m, "command", str_slice_json(&build_cmd));
                            let reason = if targeted {
                                format!("changed inputs: {}", affected.join(", "))
                            } else {
                                "full matrix".to_string()
                            };
                            jput(&mut m, "reason", JsonValue::Str(reason));
                            results.push(JsonValue::Object(m));
                        }
                        Err(err) => {
                            let mut m = make_scope();
                            jput_str(&mut m, "status", "inspection_error");
                            jput(&mut m, "reason", JsonValue::Str(err));
                            jput(&mut m, "command", str_slice_json(&build_cmd));
                            results.push(JsonValue::Object(m));
                        }
                    }
                }
            }
        }
    }

    if let Some(sr_arr) = cfg_obj.get("source_rules").and_then(JsonValue::as_array) {
        for sr_val in sr_arr {
            if let Some(sr_obj) = sr_val.as_object() {
                results.extend(evaluate_source_rule_json(&root, sr_obj)?);
            }
        }
    }

    let sup_obj = match supplement {
        None => None,
        Some(sv) => {
            let so = sv
                .as_object()
                .ok_or("invalid architecture supplement document")?;
            let allowed_sup = [
                "schema_version",
                "anchor_reference_rules",
                "feature_unification_rules",
            ];
            if so.keys().any(|k| !allowed_sup.contains(&k.as_str())) {
                return Err("invalid architecture supplement fields".to_string());
            }
            if let Some(ver) = so.get("schema_version")
                && ver.as_int() != Some(1)
            {
                return Err("unsupported architecture supplement schema_version".to_string());
            }
            Some(so)
        }
    };

    let mut seen_sup_keys: BTreeSet<String> = rules
        .iter()
        .filter_map(|rv| {
            rv.as_object()?
                .get("key")?
                .as_str()
                .map(ToString::to_string)
        })
        .collect();
    if let Some(sr_arr) = cfg_obj.get("source_rules").and_then(JsonValue::as_array) {
        for sv in sr_arr {
            if let Some(sk) = sv
                .as_object()
                .and_then(|o| o.get("key"))
                .and_then(JsonValue::as_str)
            {
                seen_sup_keys.insert(sk.to_string());
            }
        }
    }
    for doc in [Some(cfg_obj), sup_obj].into_iter().flatten() {
        if let Some(ar_raw) = doc.get("anchor_reference_rules") {
            let ar_arr = ar_raw
                .as_array()
                .ok_or("anchor_reference_rules must be a list")?;
            for ar_val in ar_arr {
                let ar_obj = ar_val
                    .as_object()
                    .ok_or("invalid anchor_reference_rules entry")?;
                let rk = ar_obj
                    .get("key")
                    .and_then(JsonValue::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .ok_or("invalid anchor_reference_rules key")?;
                if !seen_sup_keys.insert(rk.to_string()) {
                    return Err(format!("duplicate supplement rule key: {rk}"));
                }
                results.extend(evaluate_anchor_reference_rule(&root, ar_obj)?);
            }
        }
        if let Some(fu_raw) = doc.get("feature_unification_rules") {
            let fu_arr = fu_raw
                .as_array()
                .ok_or("feature_unification_rules must be a list")?;
            for fu_val in fu_arr {
                let fu_obj = fu_val
                    .as_object()
                    .ok_or("invalid feature_unification_rules entry")?;
                let rk = fu_obj
                    .get("key")
                    .and_then(JsonValue::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .ok_or("invalid feature_unification_rules key")?;
                if !seen_sup_keys.insert(rk.to_string()) {
                    return Err(format!("duplicate supplement rule key: {rk}"));
                }
                results.extend(evaluate_feature_unification_rule(
                    &root,
                    &host,
                    &packages,
                    &member_indices,
                    fu_obj,
                )?);
            }
        }
    }

    let rules_sha256 = sha256_hex(config.to_compact_json().as_bytes());
    let mut selection_map = BTreeMap::new();
    jput_str(
        &mut selection_map,
        "mode",
        if targeted { "targeted" } else { "full" }.to_string(),
    );
    jput(
        &mut selection_map,
        "inputs",
        str_slice_json(&inputs.into_iter().collect::<Vec<_>>()),
    );
    jput(&mut selection_map, "plan", JsonValue::Object(arch_plan));
    jput_str(
        &mut selection_map,
        "build_policy",
        if ordinary_targets {
            "ordinary-targets"
        } else {
            "profile-matrix"
        }
        .to_string(),
    );

    let mut evidence = BTreeMap::new();
    jput(&mut evidence, "source_sha", JsonValue::Str(source_sha));
    jput(&mut evidence, "tested_head", JsonValue::Str(tested_head));
    jput(&mut evidence, "tested_tree", JsonValue::Str(tested_tree));
    jput(
        &mut evidence,
        "tracked_changes",
        JsonValue::Bool(tracked_changes),
    );
    jput(&mut evidence, "lock_sha256", JsonValue::Str(lock_sha256));
    jput(
        &mut evidence,
        "tool_version",
        JsonValue::Int(ARCH_TOOL_VERSION),
    );
    jput(
        &mut evidence,
        "rule_revision",
        JsonValue::Int(ARCH_TOOL_VERSION),
    );
    jput(&mut evidence, "rules_sha256", JsonValue::Str(rules_sha256));
    jput(&mut evidence, "toolchain", JsonValue::Str(toolchain));
    jput(&mut evidence, "host", JsonValue::Str(host));
    jput(&mut evidence, "selection", JsonValue::Object(selection_map));

    let mut timings = BTreeMap::new();
    jput(
        &mut timings,
        "graph_ms",
        JsonValue::Int(i64::try_from(graph_ms).unwrap_or(0)),
    );
    jput(
        &mut timings,
        "build_ms",
        JsonValue::Int(i64::try_from(build_ms).unwrap_or(0)),
    );
    jput(
        &mut timings,
        "graph_profiles",
        JsonValue::Int(graph_profiles),
    );
    jput(
        &mut timings,
        "build_profiles",
        JsonValue::Int(build_profiles),
    );
    jput(
        &mut timings,
        "deferred_build_profiles",
        JsonValue::Int(deferred_build_profiles),
    );
    jput(
        &mut timings,
        "deduplicated_build_profiles",
        JsonValue::Int(deduplicated_build_profiles),
    );

    let passed = results.iter().all(|r| {
        r.as_object()
            .and_then(|o| o.get("status"))
            .and_then(JsonValue::as_str)
            .is_some_and(|st| {
                matches!(
                    st,
                    "pass"
                        | "not_required"
                        | "deferred_to_full"
                        | "covered_by_same_run"
                        | "warning"
                )
            })
    });

    let mut report = BTreeMap::new();
    jput(&mut report, "evidence", JsonValue::Object(evidence));
    jput(&mut report, "timings", JsonValue::Object(timings));
    jput(
        &mut report,
        "commands",
        JsonValue::Array(commands.iter().map(|c| str_slice_json(c)).collect()),
    );
    jput(&mut report, "results", JsonValue::Array(results));
    Ok((JsonValue::Object(report), passed))
}

fn build_cargo_tree_command(
    pkg_name: &str,
    target: &str,
    def_feats: bool,
    pfeats: &[String],
    kinds: &[String],
    pmode: &str,
) -> Vec<String> {
    let mut cmd = vec![
        "cargo".to_string(),
        "tree".to_string(),
        "--offline".to_string(),
        "--locked".to_string(),
        "--package".to_string(),
        pkg_name.to_string(),
        "--target".to_string(),
        target.to_string(),
    ];
    if !def_feats {
        cmd.push("--no-default-features".to_string());
    }
    if !pfeats.is_empty() {
        cmd.push("--features".to_string());
        cmd.push(pfeats.join(","));
    }
    let mut edge_kinds = kinds.to_vec();
    if pmode == "test" && !edge_kinds.iter().any(|k| k == "dev") {
        edge_kinds.push("dev".to_string());
    }
    cmd.extend([
        "--edges".to_string(),
        edge_kinds.join(","),
        "--prefix".to_string(),
        "depth".to_string(),
        "--format".to_string(),
        "{p}|{f}".to_string(),
        "--charset".to_string(),
        "ascii".to_string(),
    ]);
    cmd
}

#[allow(clippy::too_many_arguments)]
fn build_cargo_check_command(
    pkg_name: &str,
    target: &str,
    host: &str,
    def_feats: bool,
    pfeats: &[String],
    pmode: &str,
    has_lib_target: bool,
    has_bin_target: bool,
    cargo_build_target_set: bool,
) -> Vec<String> {
    let mut cmd = vec![
        "cargo".to_string(),
        "check".to_string(),
        "--offline".to_string(),
        "--locked".to_string(),
        "--package".to_string(),
        pkg_name.to_string(),
    ];
    // Omit redundant `--target <host>` when building for the host triple without an explicit
    // `CARGO_BUILD_TARGET` override so Cargo reuses the warm `target/debug/deps` cache instead
    // of recompiling all workspace and third-party dependencies into `target/<host>/debug/deps`.
    // Cross-target profiles (e.g. `wasm32-unknown-unknown`) always retain explicit `--target`.
    if target != host || cargo_build_target_set {
        cmd.push("--target".to_string());
        cmd.push(target.to_string());
    }
    if !def_feats {
        cmd.push("--no-default-features".to_string());
    }
    if !pfeats.is_empty() {
        cmd.push("--features".to_string());
        cmd.push(pfeats.join(","));
    }
    if pmode == "test" {
        cmd.push("--tests".to_string());
    } else if has_lib_target || !has_bin_target {
        cmd.push("--lib".to_string());
    } else {
        cmd.push("--bins".to_string());
    }
    cmd
}

fn prefetch_cargo_tree_commands(
    root: &Path,
    unique_cmds: BTreeSet<Vec<String>>,
) -> BTreeMap<Vec<String>, Result<String, String>> {
    let cmds: Vec<Vec<String>> = unique_cmds.into_iter().collect();
    if cmds.is_empty() {
        return BTreeMap::new();
    }
    let worker_count = thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .clamp(1, 4)
        .min(cmds.len());
    if worker_count <= 1 {
        return cmds
            .into_iter()
            .map(|cmd| {
                let res = run_vec_cmd(root, &cmd);
                (cmd, res)
            })
            .collect();
    }
    let next_idx = AtomicUsize::new(0);
    let mut outputs: Vec<(Vec<String>, Result<String, String>)> = Vec::with_capacity(cmds.len());
    thread::scope(|scope| {
        let mut handles = Vec::with_capacity(worker_count);
        for _ in 0..worker_count {
            handles.push(scope.spawn(|| {
                let mut local = Vec::new();
                loop {
                    let idx = next_idx.fetch_add(1, Ordering::Relaxed);
                    if idx >= cmds.len() {
                        break;
                    }
                    let cmd = &cmds[idx];
                    let res = run_vec_cmd(root, cmd);
                    local.push((cmd.clone(), res));
                }
                local
            }));
        }
        for handle in handles {
            if let Ok(local) = handle.join() {
                outputs.extend(local);
            }
        }
    });
    outputs.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::{build_cargo_check_command, build_cargo_tree_command};

    #[test]
    fn cargo_check_omits_redundant_host_target_unless_override_set() {
        let host = "x86_64-unknown-linux-gnu";
        let feats = vec!["feat_a".to_string()];
        let host_cmd = build_cargo_check_command(
            "pkg_a",
            host,
            host,
            false,
            &feats,
            "production",
            true,
            false,
            false,
        );
        assert!(
            !host_cmd.iter().any(|a| a == "--target"),
            "host check should omit --target to reuse warm target/debug/deps: {host_cmd:?}"
        );
        assert_eq!(
            host_cmd,
            vec![
                "cargo",
                "check",
                "--offline",
                "--locked",
                "--package",
                "pkg_a",
                "--no-default-features",
                "--features",
                "feat_a",
                "--lib",
            ]
        );

        let override_cmd =
            build_cargo_check_command("pkg_a", host, host, true, &[], "test", true, false, true);
        assert!(
            override_cmd.windows(2).any(|w| w == ["--target", host]),
            "CARGO_BUILD_TARGET override must keep explicit --target: {override_cmd:?}"
        );
        assert_eq!(override_cmd.last().map(String::as_str), Some("--tests"));

        let wasm_cmd = build_cargo_check_command(
            "pkg_a",
            "wasm32-unknown-unknown",
            host,
            true,
            &[],
            "production",
            false,
            true,
            false,
        );
        assert!(
            wasm_cmd
                .windows(2)
                .any(|w| w == ["--target", "wasm32-unknown-unknown"]),
            "cross-target check must keep explicit --target: {wasm_cmd:?}"
        );
        assert_eq!(wasm_cmd.last().map(String::as_str), Some("--bins"));
    }

    #[test]
    fn cargo_tree_always_retains_explicit_target_and_dev_edges_for_test_mode() {
        let kinds = vec!["normal".to_string(), "build".to_string()];
        let cmd = build_cargo_tree_command(
            "pkg_a",
            "x86_64-unknown-linux-gnu",
            false,
            &[],
            &kinds,
            "test",
        );
        assert!(
            cmd.windows(2)
                .any(|w| w == ["--target", "x86_64-unknown-linux-gnu"])
        );
        assert!(cmd.windows(2).any(|w| w == ["--edges", "normal,build,dev"]));
    }
}
