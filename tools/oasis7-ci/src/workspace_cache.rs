//! Domain-neutral `oasis7-ci workspace-cache` subcommand.
//!
//! Covers deterministic workspace cache identity (`ordinary` 2-tier + non-ordinary),
//! local Cargo dependency closure (`ordinary_members`), shared repository capacity/rotation
//! `save-policy` / `writer-policy`, `trusted-writer` gate, active main `dependency-reserve`,
//! `production-decision` (`present` / `deferred` / `produce`), `observe-save`, and
//! whole-unit `bounded-select`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use crate::json_lite::{JsonValue, parse_json_strict};
use crate::sha256::sha256_hex;
use crate::workspace_cache_units::evaluate_bounded_library_state;

fn is_hex(s: &str, expected_len: usize) -> bool {
    s.len() == expected_len && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn is_source_suffix(s: &str) -> bool {
    let Some((d64, s40)) = s.split_once('-') else {
        return false;
    };
    is_hex(d64, 64) && is_hex(s40, 40)
}

fn is_formal_v2_key(key: &str) -> bool {
    let rest = if let Some(r) = key.strip_prefix("formal-workspace-v2-ubuntu24-X64-") {
        r
    } else if let Some(r) = key.strip_prefix("formal-workspace-v2-ubuntu24-ARM64-") {
        r
    } else {
        return false;
    };
    let Some((ver, after_ver)) = rest.split_once("-nightly-") else {
        return false;
    };
    let ver_parts: Vec<&str> = ver.split('.').collect();
    if ver_parts.len() != 3
        || ver_parts
            .iter()
            .any(|p| p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()))
    {
        return false;
    }
    let parts: Vec<&str> = after_ver.splitn(4, '-').collect();
    if parts.len() != 4 {
        return false;
    }
    let (y, m, d, tail) = (parts[0], parts[1], parts[2], parts[3]);
    y.len() == 4
        && m.len() == 2
        && d.len() == 2
        && [y, m, d]
            .iter()
            .all(|seg| seg.bytes().all(|b| b.is_ascii_digit()))
        && is_source_suffix(tail)
}

pub fn family_for_key(key: &str) -> Option<&'static str> {
    if let Some(tail) = key.strip_prefix("formal-workspace-v3-")
        && is_source_suffix(tail)
    {
        return Some("formal");
    }
    if is_formal_v2_key(key) {
        return Some("formal");
    }
    if let Some(tail) = key.strip_prefix("formal-debug-workspace-v1-")
        && is_source_suffix(tail)
    {
        return Some("formal-debug");
    }
    if let Some(tail) = key.strip_prefix("formal-endpoint-workspace-v1-")
        && is_source_suffix(tail)
    {
        return Some("formal-endpoint");
    }
    if let Some(tail) = key.strip_prefix("ordinary-workspace-v2-")
        && let Some((c64, rest)) = tail.split_once('-')
        && is_hex(c64, 64)
        && is_source_suffix(rest)
    {
        return Some("ordinary");
    }
    if let Some(tail) = key.strip_prefix("ordinary-workspace-v1-")
        && is_source_suffix(tail)
    {
        return Some("ordinary");
    }
    if let Some(tail) = key
        .strip_prefix("ecs-workspace-v1-")
        .or_else(|| key.strip_prefix("ecs-workspace-v2-"))
        && is_source_suffix(tail)
    {
        return Some("ecs");
    }
    None
}

pub fn is_current_key(key: &str) -> bool {
    match family_for_key(key) {
        Some("formal") => key
            .strip_prefix("formal-workspace-v3-")
            .is_some_and(is_source_suffix),
        Some("formal-debug" | "formal-endpoint") => true,
        Some("ordinary") => key.starts_with("ordinary-workspace-v2-"),
        Some("ecs") => key.starts_with("ecs-workspace-v2-"),
        _ => false,
    }
}

pub fn is_supported_key(scope: &str, key: &str) -> bool {
    let fam = family_for_key(key);
    (is_current_key(key) && fam == Some(scope))
        || (scope == "ordinary"
            && fam == Some("ordinary")
            && key.starts_with("ordinary-workspace-v1-"))
}

/// Format a `JsonValue` identically to Python `json.dumps(val, sort_keys=True)` (`(", ", ": ")`, `ensure_ascii=True`).
pub fn to_python_sorted_json(val: &JsonValue) -> String {
    let mut out = String::new();
    write_python_json(val, &mut out);
    out
}

fn write_python_ascii_str(s: &str, out: &mut String) {
    out.push('"');
    for ch in s.chars() {
        let code = u32::from(ch);
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\x08' => out.push_str("\\b"),
            '\x0c' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            _ if code < 0x20 => {
                let _ = write!(out, "\\u{code:04x}");
            }
            _ if code < 0x80 => out.push(ch),
            _ if code <= 0xFFFF => {
                let _ = write!(out, "\\u{code:04x}");
            }
            _ => {
                let u = code - 0x1_0000;
                let hi = 0xD800 + (u >> 10);
                let lo = 0xDC00 + (u & 0x3FF);
                let _ = write!(out, "\\u{hi:04x}\\u{lo:04x}");
            }
        }
    }
    out.push('"');
}

fn write_python_json(val: &JsonValue, out: &mut String) {
    match val {
        JsonValue::Null => out.push_str("null"),
        JsonValue::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        JsonValue::Int(n) => {
            let _ = write!(out, "{n}");
        }
        JsonValue::NumberRaw(raw) => out.push_str(raw),
        JsonValue::Str(s) => write_python_ascii_str(s, out),
        JsonValue::Array(items) => {
            out.push('[');
            for (idx, item) in items.iter().enumerate() {
                if idx > 0 {
                    out.push_str(", ");
                }
                write_python_json(item, out);
            }
            out.push(']');
        }
        JsonValue::Object(map) => {
            out.push('{');
            for (idx, (k, v)) in map.iter().enumerate() {
                if idx > 0 {
                    out.push_str(", ");
                }
                write_python_ascii_str(k, out);
                out.push_str(": ");
                write_python_json(v, out);
            }
            out.push('}');
        }
    }
}

pub fn fingerprint_value(val: &JsonValue) -> String {
    sha256_hex(to_python_sorted_json(val).as_bytes())
}

#[derive(Debug, Clone)]
struct FamilySpec {
    max_upload_bytes: i64,
    keep_generations: i64,
    migration_bytes: Option<i64>,
}

impl FamilySpec {
    fn max_bytes(&self) -> i64 {
        self.keep_generations * self.max_upload_bytes
    }

    fn rotation_bytes(&self) -> i64 {
        (self.keep_generations + 1) * self.max_upload_bytes
    }
}

#[derive(Debug, Clone)]
struct CachePolicyConfig {
    main_ref: String,
    cache_schema: i64,
    ordinary_restore_contract: i64,
    dependency_rotation_headroom_bytes: i64,
    workflows: BTreeSet<String>,
    ordinary_extra_workflows: BTreeSet<String>,
    dependency_reserve_workflows: BTreeSet<String>,
    ordinary_retry_job: String,
    writers: BTreeMap<String, String>,
    versions: BTreeMap<String, String>,
    families: BTreeMap<String, FamilySpec>,
    pre_writer_jobs: BTreeSet<String>,
    active_writer_pipeline_jobs: BTreeSet<String>,
    formal_trusted_writer_jobs: BTreeSet<String>,
    component_profile_prefixes: BTreeMap<String, String>,
    dependency_writer_prefixes: BTreeMap<String, String>,
}

fn read_non_symlink(path: &Path, label: &str) -> Result<String, String> {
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

fn str_set(obj: &BTreeMap<String, JsonValue>, key: &str) -> Result<BTreeSet<String>, String> {
    let arr = obj
        .get(key)
        .and_then(JsonValue::as_array)
        .ok_or_else(|| format!("policy missing array '{key}'"))?;
    let mut set = BTreeSet::new();
    for item in arr {
        let s = item
            .as_str()
            .ok_or_else(|| format!("policy '{key}' items must be strings"))?;
        set.insert(s.to_string());
    }
    Ok(set)
}

fn str_map(
    obj: &BTreeMap<String, JsonValue>,
    key: &str,
) -> Result<BTreeMap<String, String>, String> {
    let m = obj
        .get(key)
        .and_then(JsonValue::as_object)
        .ok_or_else(|| format!("policy missing object '{key}'"))?;
    let mut out = BTreeMap::new();
    for (k, v) in m {
        let s = v
            .as_str()
            .ok_or_else(|| format!("policy '{key}.{k}' must be a string"))?;
        out.insert(k.clone(), s.to_string());
    }
    Ok(out)
}

fn load_cache_policy(path: &Path) -> Result<CachePolicyConfig, String> {
    let raw = read_non_symlink(path, "workspace cache policy")?;
    let doc = parse_json_strict(&raw)?;
    let obj = doc
        .as_object()
        .ok_or("workspace cache policy must be a JSON object")?;
    if obj.get("schema_version").and_then(JsonValue::as_int) != Some(1) {
        return Err("workspace cache policy schema_version must equal 1".to_string());
    }
    let fams_obj = obj
        .get("families")
        .and_then(JsonValue::as_object)
        .ok_or("policy missing 'families'")?;
    let mut families = BTreeMap::new();
    for (fname, fval) in fams_obj {
        let f = fval
            .as_object()
            .ok_or_else(|| format!("family '{fname}' must be an object"))?;
        let max_up = f
            .get("max_upload_bytes")
            .and_then(JsonValue::as_int)
            .filter(|&n| n > 0)
            .ok_or_else(|| format!("family '{fname}' invalid max_upload_bytes"))?;
        let keep = f
            .get("keep_generations")
            .and_then(JsonValue::as_int)
            .filter(|&n| n > 0)
            .ok_or_else(|| format!("family '{fname}' invalid keep_generations"))?;
        let mig = f
            .get("migration_generations")
            .and_then(JsonValue::as_int)
            .map(|g| g * max_up);
        families.insert(
            fname.clone(),
            FamilySpec {
                max_upload_bytes: max_up,
                keep_generations: keep,
                migration_bytes: mig,
            },
        );
    }
    Ok(CachePolicyConfig {
        main_ref: obj
            .get("main_ref")
            .and_then(JsonValue::as_str)
            .unwrap_or("refs/heads/main")
            .to_string(),
        cache_schema: obj
            .get("cache_schema")
            .and_then(JsonValue::as_int)
            .unwrap_or(2),
        ordinary_restore_contract: obj
            .get("ordinary_restore_contract")
            .and_then(JsonValue::as_int)
            .unwrap_or(2),
        dependency_rotation_headroom_bytes: obj
            .get("dependency_rotation_headroom_bytes")
            .and_then(JsonValue::as_int)
            .ok_or("policy missing dependency_rotation_headroom_bytes")?,
        workflows: str_set(obj, "workflows")?,
        ordinary_extra_workflows: str_set(obj, "ordinary_extra_workflows")?,
        dependency_reserve_workflows: str_set(obj, "dependency_reserve_workflows")?,
        ordinary_retry_job: obj
            .get("ordinary_retry_job")
            .and_then(JsonValue::as_str)
            .unwrap_or("ordinary-cache-retry")
            .to_string(),
        writers: str_map(obj, "writers")?,
        versions: str_map(obj, "versions")?,
        families,
        pre_writer_jobs: str_set(obj, "pre_writer_jobs")?,
        active_writer_pipeline_jobs: str_set(obj, "active_writer_pipeline_jobs")?,
        formal_trusted_writer_jobs: str_set(obj, "formal_trusted_writer_jobs")?,
        component_profile_prefixes: str_map(obj, "component_profile_prefixes")?,
        dependency_writer_prefixes: str_map(obj, "dependency_writer_prefixes")?,
    })
}

pub fn compute_ordinary_members(
    repo_root: &str,
    packages: &[JsonValue],
    variants: &[JsonValue],
    lock_packages: &[JsonValue],
) -> Option<BTreeSet<String>> {
    if variants.is_empty() {
        return None;
    }
    let mut by_name: BTreeMap<String, (&BTreeMap<String, JsonValue>, String)> = BTreeMap::new();
    let root_prefix = format!("{}/", repo_root.trim_end_matches('/'));
    for pkg_val in packages {
        let pkg = pkg_val.as_object()?;
        let name = pkg.get("name")?.as_str()?;
        let manifest_path = pkg.get("manifest_path")?.as_str()?;
        let rel = manifest_path
            .strip_prefix(&root_prefix)
            .unwrap_or(manifest_path)
            .to_string();
        if by_name.insert(name.to_string(), (pkg, rel)).is_some() {
            return None;
        }
    }
    if by_name.len() != packages.len() {
        return None;
    }

    let mut pending: Vec<String> = Vec::new();
    for var_val in variants {
        let arr = var_val.as_array()?;
        if arr.len() < 2 {
            return None;
        }
        let args = arr[1].as_array()?;
        let arg_strs: Option<Vec<&str>> = args.iter().map(JsonValue::as_str).collect();
        let arg_strs = arg_strs?;
        if arg_strs.iter().any(|a| {
            *a == "--workspace"
                || *a == "--all"
                || (a.starts_with("--package="))
                || (a.starts_with("-p") && *a != "-p")
        }) {
            return None;
        }
        let mut roots = Vec::new();
        for pair in arg_strs.windows(2) {
            if pair[0] == "-p" || pair[0] == "--package" {
                roots.push(pair[1]);
            }
        }
        if roots.is_empty() || roots.iter().any(|r| !by_name.contains_key(*r)) {
            return None;
        }
        pending.extend(roots.into_iter().map(str::to_string));
    }

    let mut edges: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (name, (pkg, _)) in &by_name {
        let mut deps_set = BTreeSet::new();
        if let Some(deps) = pkg.get("dependencies").and_then(JsonValue::as_array) {
            for d in deps {
                if let Some(dname) = d
                    .as_object()
                    .and_then(|o| o.get("name"))
                    .and_then(JsonValue::as_str)
                {
                    deps_set.insert(dname.to_string());
                }
            }
        }
        edges.insert(name.clone(), deps_set);
    }
    for lp_val in lock_packages {
        if let Some(lp) = lp_val.as_object()
            && let Some(pname) = lp.get("name").and_then(JsonValue::as_str)
        {
            let entry = edges.entry(pname.to_string()).or_default();
            if let Some(deps) = lp.get("dependencies").and_then(JsonValue::as_array) {
                for d in deps {
                    if let Some(ds) = d.as_str() {
                        let dep_name = ds.split_once(' ').map_or(ds, |(n, _)| n);
                        entry.insert(dep_name.to_string());
                    }
                }
            }
        }
    }

    let mut selected = BTreeSet::new();
    while let Some(name) = pending.pop() {
        if !selected.insert(name.clone()) {
            continue;
        }
        if let Some(neighbors) = edges.get(&name) {
            for dep in neighbors {
                if edges.contains_key(dep) && !selected.contains(dep) {
                    pending.push(dep.clone());
                }
            }
        }
    }

    let mut manifests = BTreeSet::new();
    for name in selected {
        if let Some((_, rel)) = by_name.get(&name) {
            manifests.insert(rel.clone());
        }
    }
    Some(manifests)
}

fn evaluate_ordinary_identity(
    mut configuration: BTreeMap<String, JsonValue>,
    source: &str,
    ordinary_ver: &str,
    restore_contract: i64,
) -> Result<JsonValue, String> {
    configuration.insert(
        "restore_contract".to_string(),
        JsonValue::Int(restore_contract),
    );
    let mut build = BTreeMap::new();
    for field in ["member_manifests", "variants", "dependency_graph"] {
        if let Some(v) = configuration.remove(field) {
            build.insert(field.to_string(), v);
        }
    }
    let raw_variants = build
        .get("variants")
        .and_then(JsonValue::as_array)
        .ok_or("ordinary identity configuration missing 'variants' array")?;
    let mut norm_variants = Vec::with_capacity(raw_variants.len());
    for var_val in raw_variants {
        let arr = var_val
            .as_array()
            .filter(|a| a.len() == 3)
            .ok_or("variant entry must be a 3-element [name, args, features] array")?;
        let name = arr[0].clone();
        let raw_args = arr[1]
            .as_array()
            .ok_or("variant args must be a string array")?;
        let mut args: Vec<String> = raw_args
            .iter()
            .map(|x| x.as_str().map(str::to_string))
            .collect::<Option<_>>()
            .ok_or("variant args elements must be strings")?;
        let mut p_indices = Vec::new();
        for i in 0..args.len().saturating_sub(1) {
            if args[i] == "-p" {
                p_indices.push(i + 1);
            }
        }
        let mut sorted_pkgs: Vec<String> = p_indices.iter().map(|&idx| args[idx].clone()).collect();
        sorted_pkgs.sort();
        for (&idx, pkg) in p_indices.iter().zip(sorted_pkgs) {
            args[idx] = pkg;
        }
        for i in 0..args.len().saturating_sub(1) {
            if args[i] == "--features" {
                let mut feats: Vec<String> = args[i + 1]
                    .replace(',', " ")
                    .split_whitespace()
                    .map(str::to_string)
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect();
                feats.sort();
                args[i + 1] = feats.join(",");
            }
        }
        let raw_feats = arr[2]
            .as_array()
            .ok_or("variant features must be a string array")?;
        let mut sorted_feats: Vec<String> = raw_feats
            .iter()
            .map(|x| x.as_str().map(str::to_string))
            .collect::<Option<_>>()
            .ok_or("variant features elements must be strings")?;
        sorted_feats.sort();
        norm_variants.push(JsonValue::Array(vec![
            name,
            JsonValue::Array(args.into_iter().map(JsonValue::Str).collect()),
            JsonValue::Array(sorted_feats.into_iter().map(JsonValue::Str).collect()),
        ]));
    }
    build.insert("variants".to_string(), JsonValue::Array(norm_variants));

    if let Some(JsonValue::Object(root_obj)) = configuration.get_mut("root_manifest")
        && let Some(JsonValue::Object(ws_obj)) = root_obj.get_mut("workspace")
    {
        ws_obj.remove("dependencies");
    }

    let mut compat_fps = BTreeMap::new();
    for (k, v) in &configuration {
        compat_fps.insert(k.clone(), JsonValue::Str(fingerprint_value(v)));
    }
    let mut build_fps = BTreeMap::new();
    for (k, v) in &build {
        build_fps.insert(k.clone(), JsonValue::Str(fingerprint_value(v)));
    }
    let compat_val = JsonValue::Object(compat_fps);
    let build_val = JsonValue::Object(build_fps);
    let compat_prefix = format!(
        "ordinary-workspace-{ordinary_ver}-{}-",
        fingerprint_value(&compat_val)
    );
    let prefix = format!("{compat_prefix}{}-", fingerprint_value(&build_val));
    let key = format!("{prefix}{source}");

    let mut components = BTreeMap::new();
    components.insert("compat".to_string(), compat_val);
    components.insert("build".to_string(), build_val);

    let mut out = BTreeMap::new();
    out.insert("key".to_string(), JsonValue::Str(key));
    out.insert("prefix".to_string(), JsonValue::Str(prefix));
    out.insert("compat_prefix".to_string(), JsonValue::Str(compat_prefix));
    out.insert("components".to_string(), JsonValue::Object(components));
    Ok(JsonValue::Object(out))
}

fn evaluate_save_or_writer_policy(
    cfg: &CachePolicyConfig,
    entries_arr: &[JsonValue],
    key: &str,
    upload_bytes: i64,
    repository_limit_bytes: Option<i64>,
    reserved_repository_bytes: i64,
    writer_mode: bool,
) -> Result<JsonValue, String> {
    let Some(name) = family_for_key(key) else {
        return Err("workspace cache key is outside the current managed schema".to_string());
    };
    if !(is_current_key(key) || key.starts_with("ordinary-workspace-v1-")) {
        return Err("workspace cache key is outside the current managed schema".to_string());
    }
    if upload_bytes <= 0 {
        return Err("cache upload bound must be positive bytes".to_string());
    }
    if reserved_repository_bytes < 0 {
        return Err("repository rotation reserve must be nonnegative bytes".to_string());
    }
    let spec = cfg
        .families
        .get(name)
        .ok_or_else(|| format!("policy missing family specification for '{name}'"))?;

    let key_stem = key.rsplit_once('-').map_or(key, |(s, _)| s);
    let mut observed: i64 = 0;
    let mut family_bytes: i64 = 0;
    let mut family_has_exact_key = false;
    let mut compatible_ids: Vec<i64> = Vec::new();

    for ent_val in entries_arr {
        let ent = ent_val
            .as_object()
            .ok_or("cache inventory entry must be an object")?;
        let sz = ent
            .get("size_in_bytes")
            .and_then(JsonValue::as_int)
            .ok_or("cache entry missing integer size_in_bytes")?;
        let ekey = ent
            .get("key")
            .and_then(JsonValue::as_str)
            .ok_or("cache entry missing string key")?;
        let eref = ent
            .get("ref")
            .and_then(JsonValue::as_str)
            .ok_or("cache entry missing string ref")?;
        let eid = ent
            .get("id")
            .and_then(JsonValue::as_int)
            .ok_or("cache entry missing integer id")?;
        observed += sz;
        if eref == cfg.main_ref && family_for_key(ekey) == Some(name) {
            family_bytes += sz;
            if ekey == key {
                family_has_exact_key = true;
            }
            if ekey.rsplit_once('-').map_or(ekey, |(s, _)| s) == key_stem {
                compatible_ids.push(eid);
            }
        }
    }
    compatible_ids.sort_unstable();
    let compat_count = i64::try_from(compatible_ids.len()).unwrap_or(0);
    let migration = name == "ecs" && compatible_ids.is_empty();
    let family_limit = if migration {
        spec.migration_bytes
            .unwrap_or_else(|| spec.rotation_bytes())
    } else {
        spec.rotation_bytes()
    };
    let projected = observed + upload_bytes;
    let projected_family = family_bytes + upload_bytes;
    let valid_limit = repository_limit_bytes.filter(|&l| l > 0);

    let mut report = BTreeMap::new();
    let mut allowed = false;
    let mut reason: Option<String> = None;
    if let Some(lim) = valid_limit {
        if projected > lim {
            reason = Some("repository cache capacity gap".to_string());
        } else if projected + reserved_repository_bytes > lim {
            reason = Some("dependency rotation headroom".to_string());
        } else if family_has_exact_key {
            reason = Some("existing immutable key".to_string());
        } else if upload_bytes > spec.max_upload_bytes {
            reason = Some(format!("{name} single upload budget"));
        } else if projected_family > family_limit {
            reason = Some(format!("{name} main family rotation budget"));
        } else {
            allowed = true;
        }
    } else {
        reason = Some("repository cache quota unavailable or invalid".to_string());
    }

    if writer_mode && name != "ordinary" && allowed {
        let lim = valid_limit.unwrap();
        let ord_max = cfg
            .families
            .get("ordinary")
            .map_or(0, |s| s.max_upload_bytes);
        let slot = ord_max.min(lim / 10);
        report.insert(
            "ordinary_workspace_reserved_bytes".to_string(),
            JsonValue::Int(slot),
        );
        if projected + reserved_repository_bytes + slot > lim {
            allowed = false;
            reason = Some("ordinary workspace headroom".to_string());
        }
    }

    report.insert("capacity_allowed".to_string(), JsonValue::Bool(allowed));
    report.insert("family".to_string(), JsonValue::Str(name.to_string()));
    report.insert(
        "effective_repository_budget_bytes".to_string(),
        repository_limit_bytes.map_or(JsonValue::Null, JsonValue::Int),
    );
    report.insert(
        "observed_repository_bytes".to_string(),
        JsonValue::Int(observed),
    );
    report.insert(
        "projected_repository_bytes".to_string(),
        JsonValue::Int(projected),
    );
    report.insert(
        "reserved_repository_bytes".to_string(),
        JsonValue::Int(reserved_repository_bytes),
    );
    report.insert(
        "projected_available_repository_bytes".to_string(),
        valid_limit.map_or(JsonValue::Null, |lim| {
            JsonValue::Int((lim - projected).max(0))
        }),
    );
    report.insert(
        "projected_repository_bytes_with_reserve".to_string(),
        JsonValue::Int(projected + reserved_repository_bytes),
    );
    report.insert(
        "new_payload_upload_bound_bytes".to_string(),
        JsonValue::Int(upload_bytes),
    );
    report.insert(
        "projected_family_bytes".to_string(),
        JsonValue::Int(projected_family),
    );
    report.insert(
        "single_upload_limit_bytes".to_string(),
        JsonValue::Int(spec.max_upload_bytes),
    );
    report.insert(
        "family_resident_limit_bytes".to_string(),
        JsonValue::Int(spec.max_bytes()),
    );
    report.insert(
        "family_rotation_limit_bytes".to_string(),
        JsonValue::Int(spec.rotation_bytes()),
    );
    report.insert(
        "family_migration_limit_bytes".to_string(),
        spec.migration_bytes.map_or(JsonValue::Null, JsonValue::Int),
    );
    report.insert(
        "family_limit_bytes".to_string(),
        JsonValue::Int(family_limit),
    );
    report.insert(
        "migration_admission".to_string(),
        JsonValue::Bool(migration),
    );
    report.insert(
        "admission_basis".to_string(),
        JsonValue::Str(
            if migration {
                "new ECS compatibility migration"
            } else {
                "normal family rotation"
            }
            .to_string(),
        ),
    );
    report.insert(
        "compatible_generations".to_string(),
        JsonValue::Int(compat_count),
    );
    report.insert(
        "rotation_required".to_string(),
        JsonValue::Bool(compat_count >= spec.keep_generations),
    );
    report.insert(
        "compatible_cache_ids".to_string(),
        JsonValue::Array(compatible_ids.into_iter().map(JsonValue::Int).collect()),
    );
    if let Some(r) = reason {
        report.insert("reason".to_string(), JsonValue::Str(r));
    }
    Ok(JsonValue::Object(report))
}

fn verify_trusted_writer(
    cfg: &CachePolicyConfig,
    scope: &str,
    key: &str,
    env_map: &BTreeMap<String, JsonValue>,
    event_payload: Option<&JsonValue>,
    retry: bool,
) -> Result<(), String> {
    let get_env = |k: &str| -> &str { env_map.get(k).and_then(JsonValue::as_str).unwrap_or("") };
    let repository = get_env("GITHUB_REPOSITORY");
    let sha = get_env("GITHUB_SHA");
    let event = get_env("GITHUB_EVENT_NAME");
    let expected_job = if retry {
        cfg.ordinary_retry_job.as_str()
    } else {
        cfg.writers
            .get(scope)
            .ok_or_else(|| format!("unknown workspace cache scope '{scope}'"))?
            .as_str()
    };

    let mut allowed_refs: BTreeSet<String> = cfg
        .workflows
        .iter()
        .map(|wf| format!("{repository}/{wf}@{}", cfg.main_ref))
        .collect();
    if scope == "ordinary" && (event == "push" || event == "schedule") {
        for wf in &cfg.ordinary_extra_workflows {
            allowed_refs.insert(format!("{repository}/{wf}@{}", cfg.main_ref));
        }
    }

    let cache_mode = env_map
        .get("ACTIONS_CACHE_MODE")
        .and_then(JsonValue::as_str)
        .unwrap_or("write");
    if get_env("GITHUB_ACTIONS") != "true"
        || get_env("GITHUB_REF") != cfg.main_ref
        || get_env("GITHUB_JOB") != expected_job
        || !matches!(event, "push" | "schedule" | "workflow_dispatch")
        || get_env("GITHUB_WORKFLOW_SHA") != sha
        || !is_hex(sha, 40)
        || !allowed_refs.contains(get_env("GITHUB_WORKFLOW_REF"))
        || !is_supported_key(scope, key)
        || !key.ends_with(&format!("-{sha}"))
        || !matches!(cache_mode, "write" | "write-only")
    {
        return Err(
            "workspace staging requires the matching current trusted main Rust writer".to_string(),
        );
    }
    if event == "workflow_dispatch" {
        let is_full = event_payload
            .and_then(JsonValue::as_object)
            .and_then(|o| o.get("inputs"))
            .and_then(JsonValue::as_object)
            .and_then(|inp| inp.get("run_mode"))
            .and_then(JsonValue::as_str)
            == Some("full");
        if !is_full {
            return Err("manual workspace staging requires run_mode=full".to_string());
        }
    }
    Ok(())
}

fn inspect_active_ordinary_writer(
    cfg: &CachePolicyConfig,
    jobs: &[JsonValue],
) -> Result<(&'static str, bool), String> {
    let ord_writer = cfg
        .writers
        .get("ordinary")
        .map_or("oasis7-test-build-trusted", String::as_str);
    let mut writer_conclusions = BTreeSet::new();
    let mut maintenance_conclusions = BTreeSet::new();
    let mut retry_completed = false;
    let mut pending_selection = false;

    for job_val in jobs {
        let job = job_val
            .as_object()
            .ok_or("invalid active writer job entry")?;
        let name = job
            .get("name")
            .and_then(JsonValue::as_str)
            .ok_or("invalid active writer job entry")?;
        let leaf = name.rsplit(" / ").next().unwrap_or(name);
        let completed = job.get("status").and_then(JsonValue::as_str) == Some("completed");
        let conclusion = job
            .get("conclusion")
            .and_then(JsonValue::as_str)
            .unwrap_or("");
        if cfg.active_writer_pipeline_jobs.contains(leaf) {
            if !completed {
                return Ok(("active_writer", false));
            }
            if leaf == ord_writer {
                writer_conclusions.insert(conclusion.to_string());
            } else if leaf == "cache-maintenance" {
                maintenance_conclusions.insert(conclusion.to_string());
            } else if leaf == cfg.ordinary_retry_job {
                retry_completed = true;
            }
        } else if !cfg.formal_trusted_writer_jobs.contains(leaf)
            && cfg.pre_writer_jobs.contains(leaf)
            && !completed
        {
            pending_selection = true;
        }
    }

    if writer_conclusions.contains("success") {
        if retry_completed {
            return Ok(("settled_no_writer", true));
        }
        if !maintenance_conclusions.is_empty() && !maintenance_conclusions.contains("success") {
            return Ok(("settled_no_writer", true));
        }
        return Ok(("active_writer", true));
    }
    if !writer_conclusions.is_empty() {
        return Ok(("settled_no_writer", false));
    }
    if jobs.is_empty() || pending_selection {
        return Ok(("pending_selection", false));
    }
    Ok(("settled_no_writer", false))
}

fn evaluate_production_decision(
    cfg: &CachePolicyConfig,
    entries: &[JsonValue],
    runs: &[JsonValue],
    prefix: &str,
    key: &str,
    is_push: bool,
) -> Result<&'static str, String> {
    let prefix_present = entries.iter().any(|e| {
        let Some(o) = e.as_object() else {
            return false;
        };
        o.get("ref").and_then(JsonValue::as_str) == Some(cfg.main_ref.as_str())
            && o.get("size_in_bytes")
                .and_then(JsonValue::as_int)
                .unwrap_or(0)
                > 0
            && o.get("key")
                .and_then(JsonValue::as_str)
                .is_some_and(|k| is_current_key(k) && k.starts_with(prefix))
    });
    if prefix_present {
        return Ok("present");
    }
    if key.len() < 40 {
        return Err("requested ordinary cache key missing 40-hex commit suffix".to_string());
    }
    let sha_tail = &key[key.len() - 40..];
    for run_val in runs {
        let run = run_val
            .as_object()
            .ok_or("active run entry must be an object")?;
        let path = run.get("path").and_then(JsonValue::as_str).unwrap_or("");
        let head_sha = run
            .get("head_sha")
            .and_then(JsonValue::as_str)
            .unwrap_or("");
        let head_branch = run
            .get("head_branch")
            .and_then(JsonValue::as_str)
            .unwrap_or("");
        let event = run.get("event").and_then(JsonValue::as_str).unwrap_or("");
        if cfg.workflows.contains(path)
            && head_sha == sha_tail
            && head_branch == "main"
            && matches!(event, "push" | "schedule" | "workflow_dispatch")
        {
            let jobs = run
                .get("jobs")
                .and_then(JsonValue::as_array)
                .ok_or("active run missing jobs array")?;
            let (state, _) = inspect_active_ordinary_writer(cfg, jobs)?;
            if state == "active_writer" || (state == "pending_selection" && is_push) {
                return Ok("deferred");
            }
        }
    }
    Ok("produce")
}

fn evaluate_dependency_reserve(
    cfg: &CachePolicyConfig,
    entries: &[JsonValue],
    runs: &[JsonValue],
    pending: bool,
    current_run_id: Option<&str>,
    rust_image_dep_ns: &str,
) -> Result<JsonValue, String> {
    let ceiling = cfg.dependency_rotation_headroom_bytes;
    let mut prefixes = Vec::new();
    if pending {
        prefixes.push("ci-ordinary-image-".to_string());
    }
    let ord_writer = cfg
        .writers
        .get("ordinary")
        .map_or("oasis7-test-build-trusted", String::as_str);

    for run_val in runs {
        let run = run_val
            .as_object()
            .ok_or("active run entry must be an object")?;
        if run.get("head_branch").and_then(JsonValue::as_str) != Some("main") {
            continue;
        }
        let path = run.get("path").and_then(JsonValue::as_str).unwrap_or("");
        if !cfg.dependency_reserve_workflows.contains(path) {
            continue;
        }
        let run_id_str = match run.get("id") {
            Some(JsonValue::Int(n)) => n.to_string(),
            Some(JsonValue::Str(s)) => s.clone(),
            _ => String::new(),
        };
        let jobs = run
            .get("jobs")
            .and_then(JsonValue::as_array)
            .ok_or("active run missing jobs array")?;
        for job_val in jobs {
            let job = job_val.as_object().ok_or("job entry must be an object")?;
            if job.get("status").and_then(JsonValue::as_str) == Some("completed") {
                continue;
            }
            let raw_name = job.get("name").and_then(JsonValue::as_str).unwrap_or("");
            let after_slash = raw_name.rsplit(" / ").next().unwrap_or(raw_name);
            let base_name = after_slash.split(" (").next().unwrap_or(after_slash);
            if base_name == "rust-image-component-cache" {
                let prof = raw_name
                    .split_once(" (")
                    .map_or("", |(_, tail)| tail)
                    .split(',')
                    .next()
                    .unwrap_or("")
                    .trim_end_matches(')');
                let pfx = cfg
                    .component_profile_prefixes
                    .get(prof)
                    .map_or("unknown-component", String::as_str);
                prefixes.push(pfx.to_string());
            } else if base_name == "rust-image-native-cache" {
                prefixes.push(rust_image_dep_ns.to_string());
            } else if let Some(pfx) = cfg.dependency_writer_prefixes.get(base_name) {
                prefixes.push(pfx.clone());
            } else if base_name == ord_writer && Some(run_id_str.as_str()) != current_run_id {
                prefixes.push("ci-ordinary-image-".to_string());
            }
        }
    }

    let mut newest: Vec<&BTreeMap<String, JsonValue>> = Vec::new();
    for e in entries {
        newest.push(e.as_object().ok_or("cache entry must be an object")?);
    }
    newest.sort_by(|a, b| {
        let ca = a
            .get("created_at")
            .and_then(JsonValue::as_str)
            .unwrap_or("");
        let cb = b
            .get("created_at")
            .and_then(JsonValue::as_str)
            .unwrap_or("");
        cb.cmp(ca)
    });

    let mut sum: i64 = 0;
    for pfx in &prefixes {
        let full_pfx = format!("v0-rust-{pfx}");
        let est = newest
            .iter()
            .find(|item| {
                item.get("ref").and_then(JsonValue::as_str) == Some(cfg.main_ref.as_str())
                    && item
                        .get("size_in_bytes")
                        .and_then(JsonValue::as_int)
                        .unwrap_or(0)
                        > 0
                    && item
                        .get("key")
                        .and_then(JsonValue::as_str)
                        .is_some_and(|k| k.starts_with(&full_pfx))
            })
            .and_then(|item| item.get("size_in_bytes"))
            .and_then(JsonValue::as_int)
            .unwrap_or(ceiling);
        sum = sum.saturating_add(est);
    }
    let reserved = ceiling.min(sum);

    let mut out = BTreeMap::new();
    out.insert(
        "reserved_repository_bytes".to_string(),
        JsonValue::Int(reserved),
    );
    out.insert(
        "pending_dependency_prefixes".to_string(),
        JsonValue::Array(prefixes.into_iter().map(JsonValue::Str).collect()),
    );
    Ok(JsonValue::Object(out))
}

fn evaluate_observe_save(
    cfg: &CachePolicyConfig,
    scope: &str,
    key: &str,
    entries: &[JsonValue],
) -> Result<JsonValue, String> {
    if !is_current_key(key) || family_for_key(key) != Some(scope) {
        return Err("workspace key is outside the current family schema".to_string());
    }
    let mut matches = Vec::new();
    for e in entries {
        let o = e.as_object().ok_or("cache entry must be an object")?;
        if o.get("key").and_then(JsonValue::as_str) == Some(key)
            && o.get("ref").and_then(JsonValue::as_str) == Some(cfg.main_ref.as_str())
        {
            matches.push(o);
        }
    }
    let mut out = BTreeMap::new();
    out.insert("requested_key".to_string(), JsonValue::Str(key.to_string()));
    out.insert("inventory_complete".to_string(), JsonValue::Bool(true));
    out.insert(
        "matching_entries".to_string(),
        JsonValue::Int(i64::try_from(matches.len()).unwrap_or(0)),
    );
    if matches.len() != 1
        || matches[0]
            .get("size_in_bytes")
            .and_then(JsonValue::as_int)
            .unwrap_or(0)
            <= 0
    {
        out.insert("saved_confirmed".to_string(), JsonValue::Bool(false));
        out.insert(
            "reason".to_string(),
            JsonValue::Str("saved cache is missing, empty or has ambiguous versions".to_string()),
        );
        return Ok(JsonValue::Object(out));
    }
    let m = matches[0];
    out.insert("saved_confirmed".to_string(), JsonValue::Bool(true));
    out.insert(
        "cache_id".to_string(),
        m.get("id").cloned().unwrap_or(JsonValue::Null),
    );
    out.insert(
        "cache_version".to_string(),
        m.get("version").cloned().unwrap_or(JsonValue::Null),
    );
    out.insert(
        "remote_compressed_bytes".to_string(),
        m.get("size_in_bytes").cloned().unwrap_or(JsonValue::Null),
    );
    out.insert(
        "created_at".to_string(),
        m.get("created_at").cloned().unwrap_or(JsonValue::Null),
    );
    Ok(JsonValue::Object(out))
}

pub fn cmd_workspace_cache(args: &[String]) -> i32 {
    match run_workspace_cache(args) {
        Ok(()) => 0,
        Err(msg) => {
            eprintln!("ci-workspace-cache: {msg}");
            1
        }
    }
}

fn run_workspace_cache(args: &[String]) -> Result<(), String> {
    let Some(subcmd) = args.first().map(String::as_str) else {
        return Err(
            "missing subcommand (expected identity|writer-policy|trusted-writer|dependency-reserve|production-decision|observe-save|bounded-select)"
                .to_string(),
        );
    };
    let mut policy_path: Option<PathBuf> = None;
    let mut input_path: Option<PathBuf> = None;
    let mut entries_path: Option<PathBuf> = None;
    let mut runs_path: Option<PathBuf> = None;
    let mut env_path: Option<PathBuf> = None;
    let mut event_path: Option<PathBuf> = None;
    let mut state_path: Option<PathBuf> = None;
    let mut output_state_path: Option<PathBuf> = None;
    let mut scope: Option<String> = None;
    let mut key: Option<String> = None;
    let mut prefix: Option<String> = None;
    let mut current_run_id: Option<String> = None;
    let mut rust_image_ns = String::from("ci-rust-build-");
    let mut upload_bytes: Option<i64> = None;
    let mut limit_bytes: Option<i64> = None;
    let mut reserved_bytes: i64 = 0;
    let mut maximum_bytes: Option<i64> = None;
    let mut save_only = false;
    let mut retry = false;
    let mut pending = false;
    let mut is_push = false;

    let mut i = 1;
    while i < args.len() {
        let flag = args[i].as_str();
        let next_val = |idx: &mut usize, name: &str| -> Result<String, String> {
            *idx += 1;
            args.get(*idx)
                .cloned()
                .ok_or_else(|| format!("missing value for {name}"))
        };
        match flag {
            "--policy" => policy_path = Some(PathBuf::from(next_val(&mut i, flag)?)),
            "--input" => input_path = Some(PathBuf::from(next_val(&mut i, flag)?)),
            "--entries-file" => entries_path = Some(PathBuf::from(next_val(&mut i, flag)?)),
            "--runs-file" => runs_path = Some(PathBuf::from(next_val(&mut i, flag)?)),
            "--env-file" => env_path = Some(PathBuf::from(next_val(&mut i, flag)?)),
            "--event-file" => event_path = Some(PathBuf::from(next_val(&mut i, flag)?)),
            "--state-file" => state_path = Some(PathBuf::from(next_val(&mut i, flag)?)),
            "--output-state" => output_state_path = Some(PathBuf::from(next_val(&mut i, flag)?)),
            "--scope" => scope = Some(next_val(&mut i, flag)?),
            "--key" => key = Some(next_val(&mut i, flag)?),
            "--prefix" => prefix = Some(next_val(&mut i, flag)?),
            "--current-run-id" => current_run_id = Some(next_val(&mut i, flag)?),
            "--rust-image-namespace" => rust_image_ns = next_val(&mut i, flag)?,
            "--upload-bytes" => {
                upload_bytes = Some(
                    next_val(&mut i, flag)?
                        .parse::<i64>()
                        .map_err(|_| "invalid --upload-bytes integer".to_string())?,
                );
            }
            "--limit-bytes" => {
                let raw = next_val(&mut i, flag)?;
                if raw != "none" {
                    limit_bytes = Some(
                        raw.parse::<i64>()
                            .map_err(|_| "invalid --limit-bytes integer".to_string())?,
                    );
                }
            }
            "--reserved-bytes" => {
                reserved_bytes = next_val(&mut i, flag)?
                    .parse::<i64>()
                    .map_err(|_| "invalid --reserved-bytes integer".to_string())?;
            }
            "--maximum-bytes" => {
                maximum_bytes = Some(
                    next_val(&mut i, flag)?
                        .parse::<i64>()
                        .map_err(|_| "invalid --maximum-bytes integer".to_string())?,
                );
            }
            "--save-only" => save_only = true,
            "--retry" => retry = true,
            "--pending" => pending = true,
            "--is-push" => is_push = true,
            other => {
                return Err(format!(
                    "unknown argument '{other}' for workspace-cache {subcmd}"
                ));
            }
        }
        i += 1;
    }

    let cfg = load_cache_policy(&policy_path.ok_or("--policy <path> is required")?)?;

    match subcmd {
        "identity" => {
            let inp_p = input_path.ok_or("--input <path> is required")?;
            let doc = parse_json_strict(&read_non_symlink(&inp_p, "identity input")?)?;
            let obj = doc
                .as_object()
                .ok_or("identity input must be a JSON object")?;
            let sc = obj
                .get("scope")
                .and_then(JsonValue::as_str)
                .ok_or("identity input missing 'scope'")?;
            let source = obj
                .get("source_sha")
                .and_then(JsonValue::as_str)
                .ok_or("identity input missing 'source_sha'")?;
            if !is_hex(source, 40) {
                return Err("workspace source is not a complete Git commit".to_string());
            }
            let conf = obj
                .get("configuration")
                .and_then(JsonValue::as_object)
                .ok_or("identity input missing 'configuration' object")?
                .clone();
            let mut result = if sc == "ordinary" {
                let ord_ver = cfg.versions.get("ordinary").map_or("v2", String::as_str);
                evaluate_ordinary_identity(conf, source, ord_ver, cfg.ordinary_restore_contract)?
            } else {
                let ver = cfg
                    .versions
                    .get(sc)
                    .ok_or_else(|| format!("unknown workspace cache scope '{sc}'"))?;
                let digest = fingerprint_value(&JsonValue::Object(conf));
                let pfx = format!("{sc}-workspace-{ver}-{digest}-");
                let k = format!("{pfx}{source}");
                let mut m = BTreeMap::new();
                m.insert("prefix".to_string(), JsonValue::Str(pfx));
                m.insert("key".to_string(), JsonValue::Str(k));
                JsonValue::Object(m)
            };
            if let (Some(repo_root), Some(pkgs), Some(vars), Some(locks)) = (
                obj.get("repo_root").and_then(JsonValue::as_str),
                obj.get("packages").and_then(JsonValue::as_array),
                obj.get("variants").and_then(JsonValue::as_array),
                obj.get("lock_packages").and_then(JsonValue::as_array),
            ) && let JsonValue::Object(ref mut out_map) = result
            {
                let selected = compute_ordinary_members(repo_root, pkgs, vars, locks);
                match selected {
                    Some(sel) => {
                        let root_pfx = format!("{}/", repo_root.trim_end_matches('/'));
                        let mut all_m = BTreeSet::new();
                        for p in pkgs {
                            if let Some(mp) = p
                                .as_object()
                                .and_then(|o| o.get("manifest_path"))
                                .and_then(JsonValue::as_str)
                            {
                                all_m.insert(mp.strip_prefix(&root_pfx).unwrap_or(mp).to_string());
                            }
                        }
                        let unrelated: Vec<JsonValue> = all_m
                            .difference(&sel)
                            .cloned()
                            .map(JsonValue::Str)
                            .collect();
                        out_map.insert(
                            "ordinary_members".to_string(),
                            JsonValue::Array(sel.into_iter().map(JsonValue::Str).collect()),
                        );
                        out_map.insert(
                            "unrelated_ordinary_members".to_string(),
                            JsonValue::Array(unrelated),
                        );
                    }
                    None => {
                        out_map.insert("ordinary_members".to_string(), JsonValue::Null);
                        out_map.insert(
                            "unrelated_ordinary_members".to_string(),
                            JsonValue::Array(Vec::new()),
                        );
                    }
                }
            }
            println!("{}", result.to_compact_json());
            Ok(())
        }
        "writer-policy" => {
            let entries_doc = parse_json_strict(&read_non_symlink(
                &entries_path.ok_or("--entries-file <path> is required")?,
                "entries file",
            )?)?;
            let entries_arr = entries_doc
                .as_array()
                .ok_or("entries file must be a JSON array")?;
            let k = key.ok_or("--key <cache_key> is required")?;
            let up = upload_bytes.ok_or("--upload-bytes <int> is required")?;
            let rep = evaluate_save_or_writer_policy(
                &cfg,
                entries_arr,
                &k,
                up,
                limit_bytes,
                reserved_bytes,
                !save_only,
            )?;
            println!("{}", rep.to_compact_json());
            Ok(())
        }
        "trusted-writer" => {
            let sc = scope.ok_or("--scope <scope> is required")?;
            let k = key.ok_or("--key <cache_key> is required")?;
            let env_doc = parse_json_strict(&read_non_symlink(
                &env_path.ok_or("--env-file <path> is required")?,
                "env file",
            )?)?;
            let env_map = env_doc
                .as_object()
                .ok_or("env file must be a JSON object")?;
            let ev_doc = match event_path {
                Some(p) => Some(parse_json_strict(&read_non_symlink(&p, "event file")?)?),
                None => None,
            };
            verify_trusted_writer(&cfg, &sc, &k, env_map, ev_doc.as_ref(), retry)?;
            println!("{{\"trusted\":true}}");
            Ok(())
        }
        "dependency-reserve" => {
            let entries_doc = parse_json_strict(&read_non_symlink(
                &entries_path.ok_or("--entries-file <path> is required")?,
                "entries file",
            )?)?;
            let runs_doc = parse_json_strict(&read_non_symlink(
                &runs_path.ok_or("--runs-file <path> is required")?,
                "runs file",
            )?)?;
            let rep = evaluate_dependency_reserve(
                &cfg,
                entries_doc
                    .as_array()
                    .ok_or("entries file must be a JSON array")?,
                runs_doc
                    .as_array()
                    .ok_or("runs file must be a JSON array")?,
                pending,
                current_run_id.as_deref(),
                &rust_image_ns,
            )?;
            println!("{}", rep.to_compact_json());
            Ok(())
        }
        "production-decision" => {
            let entries_doc = parse_json_strict(&read_non_symlink(
                &entries_path.ok_or("--entries-file <path> is required")?,
                "entries file",
            )?)?;
            let runs_doc = parse_json_strict(&read_non_symlink(
                &runs_path.ok_or("--runs-file <path> is required")?,
                "runs file",
            )?)?;
            let pfx = prefix.ok_or("--prefix <prefix> is required")?;
            let k = key.ok_or("--key <cache_key> is required")?;
            let dec = evaluate_production_decision(
                &cfg,
                entries_doc
                    .as_array()
                    .ok_or("entries file must be a JSON array")?,
                runs_doc
                    .as_array()
                    .ok_or("runs file must be a JSON array")?,
                &pfx,
                &k,
                is_push,
            )?;
            println!("{{\"decision\":\"{dec}\"}}");
            Ok(())
        }
        "observe-save" => {
            let sc = scope.ok_or("--scope <scope> is required")?;
            let k = key.ok_or("--key <cache_key> is required")?;
            let entries_doc = parse_json_strict(&read_non_symlink(
                &entries_path.ok_or("--entries-file <path> is required")?,
                "entries file",
            )?)?;
            let rep = evaluate_observe_save(
                &cfg,
                &sc,
                &k,
                entries_doc
                    .as_array()
                    .ok_or("entries file must be a JSON array")?,
            )?;
            println!("{}", rep.to_compact_json());
            Ok(())
        }
        "bounded-select" => {
            let st_p = state_path.ok_or("--state-file <path> is required")?;
            let max_b = maximum_bytes.ok_or("--maximum-bytes <int> is required")?;
            let st_doc = parse_json_strict(&read_non_symlink(&st_p, "state file")?)?;
            let (chosen_state, report_map) =
                evaluate_bounded_library_state(&st_doc, max_b, cfg.cache_schema)?;
            if let Some(out_p) = output_state_path {
                fs::write(&out_p, format!("{}\n", chosen_state.to_pretty_json()))
                    .map_err(|e| format!("failed to write output state: {e}"))?;
            }
            let mut out = BTreeMap::new();
            out.insert("report".to_string(), JsonValue::Object(report_map));
            out.insert("state".to_string(), chosen_state);
            println!("{}", JsonValue::Object(out).to_compact_json());
            Ok(())
        }
        other => Err(format!("unknown workspace-cache subcommand '{other}'")),
    }
}
