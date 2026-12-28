//! Native declarative architecture boundary, Cargo profile closure, and source-rule inspector.
//!
//! Domain-neutral (`R1` zero business crate/path literals): evaluates declarative `rules`,
//! `source_rules`, optional `anchor_reference_rules`, and optional `feature_unification_rules`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::time::Instant;

use crate::arch_check_helpers::{
    allowed_test_path, build_cargo_check_command, build_cargo_tree_command, build_witness,
    canonical_build_dedup_key, cargo_has_configured_build_target, dep_location_json,
    evaluate_anchor_reference_rule, evaluate_feature_unification_rule, expanded_paths,
    extract_metadata_packages, matches_identity, parse_tree_nodes, prefetch_cargo_tree_commands,
    resolved_declaration, run_vec_cmd, str_slice_json,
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
    pub(crate) default_feature_deps: BTreeSet<String>,
    pub(crate) has_lib_target: bool,
    pub(crate) has_bin_target: bool,
    pub(crate) is_proc_macro: bool,
    pub(crate) dependencies: Vec<MetaDep>,
    pub(crate) resolved_deps: Vec<ResolvedEdge>,
}

#[path = "arch_check_config.rs"]
mod arch_check_config;
pub use arch_check_config::validate_architecture_config;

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
    let cargo_build_target_set = cargo_has_configured_build_target(&root);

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
                let dedup_key = canonical_build_dedup_key(
                    pkg,
                    target,
                    &host,
                    def_feats,
                    &pfeats,
                    pmode,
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
                } else if !tracked_changes && completed_checks.contains_key(&dedup_key) {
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
                        JsonValue::Object(completed_checks[&dedup_key].clone()),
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
                            completed_checks.insert(dedup_key, cov);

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
