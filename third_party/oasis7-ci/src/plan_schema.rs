//! Strongly-typed `PlanRequest` schema, TOML parser, and shared validation helpers.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use crate::cache_identity::{CachePolicy, parse_cache_policy_from_table};
use crate::compile_dedup::{CompileUnitEvidence, Phase3bRolloutFlags, PlannedInvocationCheck};
use crate::plan_projection_model::{PlanProjectionSpec, parse_projection_spec};
use crate::policy_pins::{is_printable_ascii, is_safe_identifier};
use crate::sha256::json_escape;
use crate::toml_lite::{TomlTable, TomlValue, parse_toml};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackagePlanSpec {
    pub name: String,
    pub path_prefix: String,
    pub ring: u8,
    pub deps: Vec<String>,
    pub ordinary_package: bool,
    pub groups: Vec<String>,
    pub support_profile: Option<String>,
    pub support_requires_host: bool,
    pub required_wasm: bool,
    pub needs_host_docker: bool,
    pub host_docker_targets: Vec<String>,
    pub host_docker_partitions: Vec<String>,
    pub host_docker_wasm_fixtures: Vec<String>,
    pub needs_linux_gui_libs: bool,
    pub needs_windows_qualification: bool,
    pub isolated_feature_sets: Vec<Vec<String>>,
    pub required_obligations: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteRuleSpec {
    pub globs: Vec<String>,
    pub groups: Vec<String>,
    pub packages: Vec<String>,
    pub test_policy: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VendorPatchSpec {
    pub path_prefix: String,
    pub crate_name: String,
    pub direct_consumers: Vec<String>,
    pub groups: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoutingPlanConfig {
    pub baseline_groups: Vec<String>,
    pub rust_selected_groups: Vec<String>,
    pub docs_globs: Vec<String>,
    pub docs_groups: Vec<String>,
    pub ignored_globs: Vec<String>,
    pub global_full_trigger_globs: Vec<String>,
    pub all_full_groups: Vec<String>,
    pub enforce_ring_hierarchy: bool,
    pub member_manifest_escalates_full: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanRequest {
    pub sample_id: String,
    pub profile: String,
    pub changed_files: Vec<String>,
    pub policy_violations: Vec<String>,
    pub test_policy_changed: bool,
    pub flags: Phase3bRolloutFlags,
    pub routing: RoutingPlanConfig,
    pub packages: Vec<PackagePlanSpec>,
    pub route_rules: Vec<RouteRuleSpec>,
    pub vendor_patches: Vec<VendorPatchSpec>,
    pub invocation_checks: Vec<PlannedInvocationCheck>,
    pub cache_policy: CachePolicy,
    pub abi_env: BTreeMap<String, String>,
    pub projection: PlanProjectionSpec,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanePlacement {
    pub package_name: String,
    pub target_kind: String,
    pub target_name: String,
    pub lane: String,
    pub execution_plane: String,
    pub container_mode: String,
    pub container_user: Option<String>,
    pub docker_socket_allowed: bool,
    pub needs_linux_gui_libs: bool,
    pub isolated_features: Vec<String>,
    pub reason: String,
}

impl LanePlacement {
    #[must_use]
    pub fn to_json_object(&self) -> String {
        let cuser = opt_json_str(self.container_user.as_deref());
        format!(
            "{{\"container_mode\": \"{}\", \"container_user\": {cuser}, \"docker_socket_allowed\": {}, \"execution_plane\": \"{}\", \"isolated_features\": {}, \"lane\": \"{}\", \"needs_linux_gui_libs\": {}, \"package\": \"{}\", \"reason\": \"{}\", \"target_kind\": \"{}\", \"target_name\": \"{}\"}}",
            json_escape(&self.container_mode),
            self.docker_socket_allowed,
            json_escape(&self.execution_plane),
            json_str_slice(&self.isolated_features),
            json_escape(&self.lane),
            self.needs_linux_gui_libs,
            json_escape(&self.package_name),
            json_escape(&self.reason),
            json_escape(&self.target_kind),
            json_escape(&self.target_name),
        )
    }
}

pub fn verify_lane_placement_invariants(placements: &[LanePlacement]) -> Result<(), String> {
    for p in placements {
        if p.lane == "host-docker" || p.docker_socket_allowed {
            if p.container_mode != "host"
                || p.execution_plane != "host-docker"
                || p.container_user.is_some()
            {
                return Err(format!(
                    "R2/#8818 violation: host-docker target '{}:{}:{}' must never enter a rootless container",
                    p.package_name, p.target_kind, p.target_name
                ));
            }
        } else if p.container_mode == "prebuilt-container"
            && (p.docker_socket_allowed || p.container_user.as_deref() != Some("1001:1001"))
        {
            return Err(format!(
                "R2/#8818 violation: prebuilt-container lane for '{}' must run rootless 1001:1001 without docker.sock",
                p.package_name
            ));
        }
    }
    Ok(())
}

pub(crate) fn resolve_forward_host_docker<'a>(
    pkg: &'a PackagePlanSpec,
    pkg_map: &BTreeMap<&'a str, &'a PackagePlanSpec>,
) -> (bool, BTreeSet<String>, BTreeSet<String>) {
    let mut visited = BTreeSet::from([pkg.name.as_str()]);
    let mut stack = vec![pkg];
    let mut needs_hd = false;
    let mut fixtures = BTreeSet::new();
    let mut partitions = BTreeSet::new();
    while let Some(cur) = stack.pop() {
        if cur.needs_host_docker
            || !cur.host_docker_targets.is_empty()
            || !cur.host_docker_wasm_fixtures.is_empty()
        {
            needs_hd = true;
        }
        fixtures.extend(cur.host_docker_wasm_fixtures.iter().cloned());
        partitions.extend(cur.host_docker_partitions.iter().cloned());
        for dep in &cur.deps {
            if let Some(&dep_pkg) = pkg_map.get(dep.as_str())
                && visited.insert(dep_pkg.name.as_str())
            {
                stack.push(dep_pkg);
            }
        }
    }
    (needs_hd, fixtures, partitions)
}

pub fn load_plan_request_from_path(path: &Path) -> Result<PlanRequest, String> {
    parse_plan_request(&read_regular_file(path, "plan request")?)
}

pub fn parse_plan_request(raw_toml: &str) -> Result<PlanRequest, String> {
    let root = parse_toml(raw_toml).map_err(|e| e.to_string())?;
    check_keys(
        &root,
        &[
            "schema_version",
            "sample_id",
            "profile",
            "changed_files",
            "policy_violations",
            "test_policy_changed",
            "phase3b_flags",
            "routing",
            "packages",
            "route_rules",
            "vendor_patches",
            "invocation_checks",
            "images",
            "jobs",
            "cache_families",
            "abi_env",
            "projection",
        ],
        "plan_request top-level",
    )?;
    if let Some(sv) = root.get("schema_version")
        && sv.as_int() != Some(1)
    {
        return Err("plan_request.schema_version must be 1".to_string());
    }
    let sample_id = opt_ascii_str(&root, "sample_id", "plan_request")?
        .unwrap_or_else(|| "plan-request".to_string());
    let profile =
        opt_ascii_str(&root, "profile", "plan_request")?.unwrap_or_else(|| "pr-fast".to_string());
    if !matches!(
        profile.as_str(),
        "pr-fast" | "main-fast" | "periodic-full" | "candidate-full"
    ) {
        return Err(format!("unsupported profile '{profile}'"));
    }
    let changed_files = opt_str_vec(&root, "changed_files", "plan_request")?;
    if changed_files.is_empty() && matches!(profile.as_str(), "pr-fast" | "main-fast") {
        return Err("changed_files must not be empty for fast profiles".to_string());
    }
    for p in &changed_files {
        validate_rel_repo_path(p, "changed_files")?;
    }

    let mut abi_env = BTreeMap::new();
    if let Some(env_val) = root.get("abi_env") {
        let tbl = env_val.as_table().ok_or("[abi_env] must be a table")?;
        for (k, v) in tbl {
            let s = v
                .as_str()
                .ok_or_else(|| format!("[abi_env].{k} must be a string"))?;
            abi_env.insert(k.clone(), s.to_string());
        }
    }

    Ok(PlanRequest {
        sample_id,
        profile,
        changed_files,
        policy_violations: opt_str_vec(&root, "policy_violations", "plan_request")?,
        test_policy_changed: opt_bool_field(&root, "test_policy_changed", false, "plan_request")?,
        flags: Phase3bRolloutFlags::from_optional_toml(root.get("phase3b_flags"))?,
        routing: parse_routing_config(root.get("routing"))?,
        packages: parse_packages_array(root.get("packages"))?,
        route_rules: parse_route_rules(root.get("route_rules"))?,
        vendor_patches: parse_vendor_patches(root.get("vendor_patches"))?,
        invocation_checks: parse_invocation_checks(root.get("invocation_checks"))?,
        cache_policy: parse_cache_policy_from_table(&root)?,
        abi_env,
        projection: parse_projection_spec(root.get("projection"))?,
    })
}

fn parse_routing_config(raw: Option<&TomlValue>) -> Result<RoutingPlanConfig, String> {
    let empty = TomlTable::new();
    let tbl = match raw {
        Some(v) => v.as_table().ok_or("[routing] must be a table")?,
        None => &empty,
    };
    check_keys(
        tbl,
        &[
            "baseline_groups",
            "rust_selected_groups",
            "docs_globs",
            "docs_groups",
            "ignored_globs",
            "global_full_trigger_globs",
            "all_full_groups",
            "enforce_ring_hierarchy",
            "member_manifest_escalates_full",
        ],
        "[routing]",
    )?;
    Ok(RoutingPlanConfig {
        baseline_groups: opt_str_vec_default(tbl, "baseline_groups", &["baseline"], "[routing]")?,
        rust_selected_groups: opt_str_vec_default(
            tbl,
            "rust_selected_groups",
            &["rust_baseline"],
            "[routing]",
        )?,
        docs_globs: opt_str_vec_default(tbl, "docs_globs", &["doc/**/*.md", "*.md"], "[routing]")?,
        docs_groups: opt_str_vec_default(tbl, "docs_groups", &["baseline", "docs"], "[routing]")?,
        ignored_globs: opt_str_vec(tbl, "ignored_globs", "[routing]")?,
        global_full_trigger_globs: opt_str_vec_default(
            tbl,
            "global_full_trigger_globs",
            &["Cargo.toml", "Cargo.lock", "rust-toolchain.toml"],
            "[routing]",
        )?,
        all_full_groups: opt_str_vec_default(
            tbl,
            "all_full_groups",
            &["baseline", "rust_baseline"],
            "[routing]",
        )?,
        enforce_ring_hierarchy: opt_bool_field(tbl, "enforce_ring_hierarchy", false, "[routing]")?,
        member_manifest_escalates_full: opt_bool_field(
            tbl,
            "member_manifest_escalates_full",
            false,
            "[routing]",
        )?,
    })
}

fn parse_packages_array(raw: Option<&TomlValue>) -> Result<Vec<PackagePlanSpec>, String> {
    let Some(val) = raw else {
        return Ok(Vec::new());
    };
    let arr = val
        .as_array()
        .ok_or("[[packages]] must be an array of tables")?;
    let mut seen = BTreeSet::new();
    let mut out = Vec::with_capacity(arr.len());
    for (idx, item) in arr.iter().enumerate() {
        let scope = format!("[[packages]][{idx}]");
        let tbl = item
            .as_table()
            .ok_or_else(|| format!("{scope} must be a table"))?;
        check_keys(
            tbl,
            &[
                "name",
                "path_prefix",
                "ring",
                "deps",
                "ordinary_package",
                "groups",
                "support_profile",
                "support_requires_host",
                "required_wasm",
                "needs_host_docker",
                "host_docker_targets",
                "host_docker_partitions",
                "host_docker_wasm_fixtures",
                "needs_linux_gui_libs",
                "needs_windows_qualification",
                "isolated_feature_sets",
                "required_obligations",
            ],
            &scope,
        )?;
        let name = req_ident(tbl, "name", &scope)?;
        if !seen.insert(name.clone()) {
            return Err(format!("duplicate package '{name}' in [[packages]]"));
        }
        let path_prefix = req_ascii_str(tbl, "path_prefix", &scope)?
            .trim_end_matches('/')
            .to_string();
        validate_rel_repo_path(&path_prefix, &scope)?;
        let mut isolated_feature_sets = Vec::new();
        if let Some(ifs_val) = tbl.get("isolated_feature_sets") {
            let outer = ifs_val
                .as_array()
                .ok_or_else(|| format!("{scope}.isolated_feature_sets must be an array"))?;
            for (f_idx, f_arr_val) in outer.iter().enumerate() {
                let inner = f_arr_val.as_array().ok_or_else(|| {
                    format!("{scope}.isolated_feature_sets[{f_idx}] must be an array")
                })?;
                let mut set = BTreeSet::new();
                for feat_v in inner {
                    let s = feat_v.as_str().ok_or_else(|| {
                        format!("{scope}.isolated_feature_sets[{f_idx}] entries must be strings")
                    })?;
                    if s.trim().is_empty() || !is_printable_ascii(s) {
                        return Err(format!("invalid feature in {scope}.isolated_feature_sets"));
                    }
                    set.insert(s.to_string());
                }
                isolated_feature_sets.push(set.into_iter().collect());
            }
        }
        out.push(PackagePlanSpec {
            name,
            path_prefix,
            ring: parse_ring(tbl.get("ring"), &scope)?,
            deps: opt_str_vec(tbl, "deps", &scope)?,
            ordinary_package: opt_bool_field(tbl, "ordinary_package", true, &scope)?,
            groups: opt_str_vec(tbl, "groups", &scope)?,
            support_profile: opt_ident(tbl, "support_profile", &scope)?,
            support_requires_host: opt_bool_field(tbl, "support_requires_host", false, &scope)?,
            required_wasm: opt_bool_field(tbl, "required_wasm", false, &scope)?,
            needs_host_docker: opt_bool_field(tbl, "needs_host_docker", false, &scope)?,
            host_docker_targets: opt_str_vec(tbl, "host_docker_targets", &scope)?,
            host_docker_partitions: opt_str_vec(tbl, "host_docker_partitions", &scope)?,
            host_docker_wasm_fixtures: opt_str_vec(tbl, "host_docker_wasm_fixtures", &scope)?,
            needs_linux_gui_libs: opt_bool_field(tbl, "needs_linux_gui_libs", false, &scope)?,
            needs_windows_qualification: opt_bool_field(
                tbl,
                "needs_windows_qualification",
                false,
                &scope,
            )?,
            isolated_feature_sets,
            required_obligations: opt_str_vec(tbl, "required_obligations", &scope)?,
        });
    }
    Ok(out)
}

fn parse_route_rules(raw: Option<&TomlValue>) -> Result<Vec<RouteRuleSpec>, String> {
    let Some(val) = raw else {
        return Ok(Vec::new());
    };
    let arr = val.as_array().ok_or("[[route_rules]] must be an array")?;
    let mut out = Vec::with_capacity(arr.len());
    for (idx, item) in arr.iter().enumerate() {
        let scope = format!("[[route_rules]][{idx}]");
        let tbl = item
            .as_table()
            .ok_or_else(|| format!("{scope} must be a table"))?;
        check_keys(
            tbl,
            &["globs", "groups", "packages", "test_policy", "reason"],
            &scope,
        )?;
        let globs = opt_str_vec(tbl, "globs", &scope)?;
        if globs.is_empty() {
            return Err(format!("{scope}.globs must not be empty"));
        }
        let groups = opt_str_vec(tbl, "groups", &scope)?;
        let packages = opt_str_vec(tbl, "packages", &scope)?;
        if groups.is_empty() && packages.is_empty() {
            return Err(format!(
                "{scope} must declare at least one entry in 'groups' or 'packages'"
            ));
        }
        out.push(RouteRuleSpec {
            globs,
            groups,
            packages,
            test_policy: opt_bool_field(tbl, "test_policy", false, &scope)?,
        });
    }
    Ok(out)
}

fn parse_vendor_patches(raw: Option<&TomlValue>) -> Result<Vec<VendorPatchSpec>, String> {
    let Some(val) = raw else {
        return Ok(Vec::new());
    };
    let arr = val
        .as_array()
        .ok_or("[[vendor_patches]] must be an array")?;
    let mut out = Vec::with_capacity(arr.len());
    for (idx, item) in arr.iter().enumerate() {
        let scope = format!("[[vendor_patches]][{idx}]");
        let tbl = item
            .as_table()
            .ok_or_else(|| format!("{scope} must be a table"))?;
        check_keys(
            tbl,
            &["path_prefix", "crate_name", "direct_consumers", "groups"],
            &scope,
        )?;
        let path_prefix = req_ascii_str(tbl, "path_prefix", &scope)?
            .trim_end_matches('/')
            .to_string();
        validate_rel_repo_path(&path_prefix, &scope)?;
        out.push(VendorPatchSpec {
            path_prefix,
            crate_name: req_ident(tbl, "crate_name", &scope)?,
            direct_consumers: opt_str_vec(tbl, "direct_consumers", &scope)?,
            groups: opt_str_vec(tbl, "groups", &scope)?,
        });
    }
    Ok(out)
}

fn parse_invocation_checks(raw: Option<&TomlValue>) -> Result<Vec<PlannedInvocationCheck>, String> {
    let Some(val) = raw else {
        return Ok(Vec::new());
    };
    let arr = val
        .as_array()
        .ok_or("[[invocation_checks]] must be an array")?;
    let mut seen_ids = BTreeSet::new();
    let mut out = Vec::with_capacity(arr.len());
    for (idx, item) in arr.iter().enumerate() {
        let scope = format!("[[invocation_checks]][{idx}]");
        let tbl = item
            .as_table()
            .ok_or_else(|| format!("{scope} must be a table"))?;
        check_keys(
            tbl,
            &[
                "check_id",
                "job_id",
                "command",
                "is_test_execution",
                "satisfies_modes",
                "evidence",
            ],
            &scope,
        )?;
        let check_id = req_ascii_str(tbl, "check_id", &scope)?;
        if !seen_ids.insert(check_id.clone()) {
            return Err(format!("duplicate check_id '{check_id}' in {scope}"));
        }
        let evidence = match tbl.get("evidence") {
            None => None,
            Some(ev_val) => Some(CompileUnitEvidence::from_toml_table(
                ev_val
                    .as_table()
                    .ok_or_else(|| format!("{scope}.evidence must be a table"))?,
                &format!("{scope}.evidence"),
            )?),
        };
        out.push(PlannedInvocationCheck {
            check_id,
            job_id: req_ident(tbl, "job_id", &scope)?,
            command: opt_ascii_str(tbl, "command", &scope)?.unwrap_or_default(),
            is_test_execution: opt_bool_field(tbl, "is_test_execution", false, &scope)?,
            satisfies_modes: opt_str_vec(tbl, "satisfies_modes", &scope)?
                .into_iter()
                .collect(),
            evidence,
            satisfied_by: None,
            identity_sha256: None,
        });
    }
    Ok(out)
}

pub(crate) fn read_regular_file(path: &Path, label: &str) -> Result<String, String> {
    let meta = fs::symlink_metadata(path)
        .map_err(|e| format!("cannot stat {label} '{}': {e}", path.display()))?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return Err(format!(
            "{label} '{}' must be a regular non-symlink file",
            path.display()
        ));
    }
    fs::read_to_string(path).map_err(|e| format!("cannot read {label} '{}': {e}", path.display()))
}

pub(crate) fn usage_err(msg: &str) -> i32 {
    eprintln!("error: {msg}");
    2
}

pub(crate) fn try_collect_flag_override(
    args: &[String],
    idx: &mut usize,
    overrides: &mut Vec<(String, bool)>,
) -> Option<i32> {
    let mut probe = Phase3bRolloutFlags::default();
    let before = *idx;
    match probe.try_apply_cli_arg(args, idx) {
        Ok(true) => {
            let raw_flag = args[before].split('=').next().unwrap_or("");
            let val = match raw_flag {
                "--enable-inline-container-cache" => probe.enable_inline_container_cache,
                "--enable-rust-planner" => probe.enable_rust_planner,
                _ => probe.enable_evidence_compile_dedup,
            };
            overrides.push((raw_flag.to_string(), val));
            Some(0)
        }
        Err(e) => Some(usage_err(&e)),
        Ok(false) => None,
    }
}

pub(crate) fn apply_flag_overrides(flags: &mut Phase3bRolloutFlags, overrides: &[(String, bool)]) {
    for (name, val) in overrides {
        match name.as_str() {
            "--enable-inline-container-cache" => flags.enable_inline_container_cache = *val,
            "--enable-rust-planner" => flags.enable_rust_planner = *val,
            "--enable-evidence-compile-dedup" => flags.enable_evidence_compile_dedup = *val,
            _ => {}
        }
    }
}

pub(crate) fn emit_cli_err(msg: &str, json_out: bool) {
    if json_out {
        println!(
            "{{\"status\": \"error\", \"valid\": false, \"error\": \"{}\"}}",
            json_escape(msg)
        );
    } else {
        eprintln!("error: {msg}");
    }
}

pub(crate) fn check_keys(tbl: &TomlTable, allowed: &[&str], scope: &str) -> Result<(), String> {
    for k in tbl.keys() {
        if !allowed.contains(&k.as_str()) {
            return Err(format!("unknown key '{k}' in {scope}"));
        }
    }
    Ok(())
}

pub(crate) fn req_ascii_str(tbl: &TomlTable, key: &str, scope: &str) -> Result<String, String> {
    let s = tbl
        .get(key)
        .ok_or_else(|| format!("missing required key '{key}' in {scope}"))?
        .as_str()
        .ok_or_else(|| format!("{scope}.{key} must be a string"))?;
    if s.trim().is_empty() || !is_printable_ascii(s) {
        return Err(format!("{scope}.{key} must be non-empty printable ASCII"));
    }
    Ok(s.to_string())
}

pub(crate) fn opt_ascii_str(
    tbl: &TomlTable,
    key: &str,
    scope: &str,
) -> Result<Option<String>, String> {
    match tbl.get(key) {
        None => Ok(None),
        Some(v) => {
            let s = v
                .as_str()
                .ok_or_else(|| format!("{scope}.{key} must be a string"))?;
            if !is_printable_ascii(s) {
                return Err(format!("{scope}.{key} must be printable ASCII"));
            }
            Ok(Some(s.to_string()))
        }
    }
}

pub(crate) fn req_ident(tbl: &TomlTable, key: &str, scope: &str) -> Result<String, String> {
    let s = req_ascii_str(tbl, key, scope)?;
    if !is_safe_identifier(&s) {
        return Err(format!("{scope}.{key} '{s}' is not a safe identifier"));
    }
    Ok(s)
}

pub(crate) fn opt_ident(tbl: &TomlTable, key: &str, scope: &str) -> Result<Option<String>, String> {
    match opt_ascii_str(tbl, key, scope)? {
        None => Ok(None),
        Some(s) if is_safe_identifier(&s) => Ok(Some(s)),
        Some(s) => Err(format!("{scope}.{key} '{s}' is not a safe identifier")),
    }
}

pub(crate) fn opt_bool_field(
    tbl: &TomlTable,
    key: &str,
    default: bool,
    scope: &str,
) -> Result<bool, String> {
    match tbl.get(key) {
        None => Ok(default),
        Some(v) => v
            .as_bool()
            .ok_or_else(|| format!("{scope}.{key} must be a boolean")),
    }
}

pub(crate) fn opt_str_vec(tbl: &TomlTable, key: &str, scope: &str) -> Result<Vec<String>, String> {
    let Some(v) = tbl.get(key) else {
        return Ok(Vec::new());
    };
    let arr = v
        .as_array()
        .ok_or_else(|| format!("{scope}.{key} must be an array"))?;
    let mut out = Vec::with_capacity(arr.len());
    for (idx, item) in arr.iter().enumerate() {
        let s = item
            .as_str()
            .ok_or_else(|| format!("{scope}.{key}[{idx}] must be a string"))?;
        if s.trim().is_empty() || !is_printable_ascii(s) {
            return Err(format!(
                "{scope}.{key}[{idx}] must be non-empty printable ASCII"
            ));
        }
        out.push(s.to_string());
    }
    Ok(out)
}

fn opt_str_vec_default(
    tbl: &TomlTable,
    key: &str,
    defaults: &[&str],
    scope: &str,
) -> Result<Vec<String>, String> {
    if tbl.contains_key(key) {
        opt_str_vec(tbl, key, scope)
    } else {
        Ok(defaults.iter().map(|s| (*s).to_string()).collect())
    }
}

fn parse_ring(raw: Option<&TomlValue>, scope: &str) -> Result<u8, String> {
    let Some(v) = raw else {
        return Ok(1);
    };
    if let Some(n) = v.as_int() {
        u8::try_from(n)
            .ok()
            .filter(|r| *r <= 3)
            .ok_or_else(|| format!("{scope}.ring integer must be in 0..=3"))
    } else if let Some(s) = v.as_str() {
        match s {
            "L0" | "0" => Ok(0),
            "L1" | "1" => Ok(1),
            "L2" | "2" => Ok(2),
            "L3" | "3" => Ok(3),
            other => Err(format!(
                "invalid ring '{other}' in {scope} (expected L0..L3)"
            )),
        }
    } else {
        Err(format!("{scope}.ring must be string or integer"))
    }
}

pub(crate) fn validate_rel_repo_path(path: &str, scope: &str) -> Result<(), String> {
    if path.is_empty()
        || path.starts_with('/')
        || path.contains('\\')
        || !is_printable_ascii(path)
        || path
            .split('/')
            .any(|seg| seg.is_empty() || seg == "." || seg == "..")
    {
        return Err(format!(
            "invalid relative repository path '{path}' in {scope}"
        ));
    }
    Ok(())
}

pub(crate) fn json_str_slice(items: &[String]) -> String {
    let quoted: Vec<String> = items
        .iter()
        .map(|s| format!("\"{}\"", json_escape(s)))
        .collect();
    format!("[{}]", quoted.join(", "))
}

pub(crate) fn opt_json_str(val: Option<&str>) -> String {
    match val {
        Some(s) => format!("\"{}\"", json_escape(s)),
        None => "null".to_string(),
    }
}
