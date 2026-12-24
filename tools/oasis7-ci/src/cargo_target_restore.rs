//! Cargo `target/` fingerprint cache restoration (`target-restore`).
//!
//! Validates schema-v2 manifest integrity, payload completeness, multi-core SHA-256
//! digests, symlink/traversal safety, optional checkout-root `.d` dep-info rewriting,
//! deterministic `mtime` rebasing, and full atomic rollback across `target/`, `cache/`,
//! and workspace source `mtime` mutations (`R1`, `R2`).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::cache_archive::cargo_target_cache::{
    CACHE_SCHEMA, DEFAULT_TARGET_CACHE_MAX_BYTES, DirMeta, RecordedFile, copy_cache_tree,
    create_sibling_temp_dir, elapsed_json, is_hex16, is_hex64,
    move_path_preserve, now_epoch_ns, path_to_posix, set_dir_mtime_ns,
    set_mtime_ns, snapshot_inputs, validate_cache_location, validate_cache_path, walk_tree,
};
use crate::cargo_target_fs::batch_sha256_regular_files;
use crate::sha256::sha256_hex;
use crate::json_lite::{JsonValue, parse_json_strict};

fn parse_recorded_files(
    val: &JsonValue,
    label: &str,
) -> Result<BTreeMap<String, RecordedFile>, String> {
    let obj = val
        .as_object()
        .ok_or_else(|| format!("cache manifest requires non-empty {label} map"))?;
    if obj.is_empty() {
        return Err(format!("cache manifest requires non-empty {label} map"));
    }
    let now_ns = now_epoch_ns();
    let mut out = BTreeMap::new();
    for (name, v) in obj {
        let m = v.as_object().ok_or("invalid cache file metadata")?;
        let mtime_ns = m
            .get("mtime_ns")
            .and_then(JsonValue::as_int)
            .ok_or("invalid cache timestamp or mode")?;
        let mode_i = m
            .get("mode")
            .and_then(JsonValue::as_int)
            .ok_or("invalid cache timestamp or mode")?;
        let bytes_i = m
            .get("bytes")
            .and_then(JsonValue::as_int)
            .ok_or("invalid cache file length or checksum")?;
        let sha256 = m
            .get("sha256")
            .and_then(JsonValue::as_str)
            .ok_or("invalid cache file length or checksum")?;
        if mtime_ns <= 0 || mtime_ns >= now_ns || mode_i < 0 || (mode_i & !0o777) != 0 {
            return Err("invalid cache timestamp or mode".to_string());
        }
        if bytes_i < 0 || !is_hex64(sha256) {
            return Err("invalid cache file length or checksum".to_string());
        }
        out.insert(
            name.clone(),
            RecordedFile {
                bytes: u64::try_from(bytes_i).unwrap_or(0),
                mode: u32::try_from(mode_i).unwrap_or(0),
                mtime_ns,
                sha256: sha256.to_string(),
            },
        );
    }
    Ok(out)
}

fn parse_dirs_meta(val: &JsonValue) -> Result<BTreeMap<String, DirMeta>, String> {
    let obj = val
        .as_object()
        .ok_or("cache manifest requires non-empty directories map")?;
    if obj.is_empty() {
        return Err("cache manifest requires non-empty directories map".to_string());
    }
    let now_ns = now_epoch_ns();
    let mut out = BTreeMap::new();
    for (name, v) in obj {
        let m = v.as_object().ok_or("invalid cache timestamp or mode")?;
        let mtime_ns = m
            .get("mtime_ns")
            .and_then(JsonValue::as_int)
            .ok_or("invalid cache timestamp or mode")?;
        let mode_i = m
            .get("mode")
            .and_then(JsonValue::as_int)
            .ok_or("invalid cache timestamp or mode")?;
        if mtime_ns <= 0 || mtime_ns >= now_ns || mode_i < 0 || (mode_i & !0o777) != 0 {
            return Err("invalid cache timestamp or mode".to_string());
        }
        out.insert(
            name.clone(),
            DirMeta {
                mode: u32::try_from(mode_i).unwrap_or(0),
                mtime_ns,
            },
        );
    }
    Ok(out)
}

fn parent_dirs_of(rel: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = rel;
    while let Some((parent, _)) = cur.rsplit_once('/') {
        out.push(parent.to_string());
        cur = parent;
    }
    out
}

fn unit_roots_of(dirs: &BTreeMap<String, DirMeta>) -> Result<Vec<String>, String> {
    let mut roots = Vec::new();
    for name in dirs.keys() {
        let has_parent = parent_dirs_of(name).iter().any(|p| dirs.contains_key(p));
        if !has_parent {
            let parts: Vec<&str> = name.split('/').collect();
            if parts.len() < 2 {
                return Err(format!("unsupported cache unit directory: {name}"));
            }
            let parent_name = parts[parts.len() - 2];
            let leaf = parts[parts.len() - 1];
            let valid_hash = leaf
                .rsplit_once('-')
                .is_some_and(|(stem, h)| !stem.is_empty() && is_hex16(h));
            if (parent_name != ".fingerprint" && parent_name != "build") || !valid_hash {
                return Err(format!("unsupported cache unit directory: {name}"));
            }
            roots.push(name.clone());
        }
    }
    roots.sort();
    Ok(roots)
}

fn is_config_path(rel: &str) -> bool {
    let file = rel.rsplit('/').next().unwrap_or(rel);
    if file == "Cargo.toml"
        || file == "Cargo.lock"
        || file == "rust-toolchain"
        || file == "rust-toolchain.toml"
    {
        return true;
    }
    rel.split('/').any(|seg| seg == ".cargo")
}

fn compute_input_refresh(
    root: &Path,
    inputs: &BTreeMap<String, RecordedFile>,
    current: &BTreeMap<String, RecordedFile>,
    owners_val: Option<&JsonValue>,
    unrelated_members: &BTreeSet<String>,
    report: &mut BTreeMap<String, JsonValue>,
) -> Result<(BTreeSet<String>, BTreeSet<String>), String> {
    for name in inputs.keys() {
        validate_cache_path(root, name)?;
        let first = name.split('/').next().unwrap_or("");
        if first == ".git" || first == "target" {
            return Err(format!("invalid cache source input: {name}"));
        }
    }
    let added: BTreeSet<String> = current
        .keys()
        .filter(|k| !inputs.contains_key(*k))
        .cloned()
        .collect();
    let removed: BTreeSet<String> = inputs
        .keys()
        .filter(|k| !current.contains_key(*k))
        .cloned()
        .collect();

    let mut path_changes = BTreeMap::new();
    for (label, set) in [("added", &added), ("removed", &removed)] {
        let mut entry = BTreeMap::new();
        entry.insert("count".to_string(), JsonValue::Int(set.len() as i64));
        entry.insert(
            "paths".to_string(),
            JsonValue::Array(set.iter().take(50).cloned().map(JsonValue::Str).collect()),
        );
        entry.insert("truncated".to_string(), JsonValue::Bool(set.len() > 50));
        path_changes.insert(label.to_string(), JsonValue::Object(entry));
    }
    report.insert(
        "input_path_changes".to_string(),
        JsonValue::Object(path_changes),
    );

    if added.is_empty() && removed.is_empty() {
        return Ok((BTreeSet::new(), BTreeSet::new()));
    }
    let owners_obj = owners_val
        .and_then(JsonValue::as_object)
        .filter(|o| !o.is_empty())
        .ok_or("path changes require Cargo input ownership metadata")?;

    let mut owner_roots = BTreeSet::new();
    let mut generators = BTreeSet::new();
    for (manifest, srcs_val) in owners_obj {
        validate_cache_path(root, manifest)?;
        let leaf = manifest.rsplit('/').next().unwrap_or(manifest);
        let srcs = srcs_val
            .as_array()
            .ok_or_else(|| format!("invalid or changed Cargo input owner: {manifest}"))?;
        if leaf != "Cargo.toml"
            || !inputs.contains_key(manifest)
            || !current.contains_key(manifest)
        {
            return Err(format!("invalid or changed Cargo input owner: {manifest}"));
        }
        let dir = manifest
            .rsplit_once('/')
            .map(|(p, _)| p.to_string())
            .unwrap_or_else(|| ".".to_string());
        owner_roots.insert(dir);
        for sv in srcs {
            let src = sv
                .as_str()
                .ok_or_else(|| format!("invalid generator input in {manifest}"))?;
            validate_cache_path(root, src)?;
            if !inputs.contains_key(src) {
                return Err(format!("unrecorded Cargo generator input: {src}"));
            }
            generators.insert(src.to_string());
        }
    }

    let mut old_dirs: BTreeSet<String> = BTreeSet::new();
    old_dirs.insert(".".to_string());
    for name in inputs.keys() {
        for p in parent_dirs_of(name) {
            old_dirs.insert(p);
        }
    }
    let mut new_dirs: BTreeSet<String> = BTreeSet::new();
    new_dirs.insert(".".to_string());
    for name in current.keys() {
        for p in parent_dirs_of(name) {
            new_dirs.insert(p);
        }
    }
    let mut new_members: BTreeSet<String> = BTreeSet::new();
    if !unrelated_members.is_empty()
        && added
            .iter()
            .any(|n| n.rsplit('/').next().unwrap_or(n) == "Cargo.toml")
    {
        for name in &added {
            if unrelated_members.contains(name) {
                let dir = name
                    .rsplit_once('/')
                    .map(|(p, _)| p.to_string())
                    .unwrap_or_else(|| ".".to_string());
                let under_owner = owner_roots.iter().any(|owner| {
                    owner == "."
                        || dir == *owner
                        || dir
                            .strip_prefix(owner.as_str())
                            .is_some_and(|r| r.starts_with('/'))
                });
                if !old_dirs.contains(&dir) && !under_owner {
                    new_members.insert(dir);
                }
            }
        }
    }
    let bad_cfg = added.iter().chain(removed.iter()).any(|n| {
        let leaf = n.rsplit('/').next().unwrap_or(n);
        let dir = n
            .rsplit_once('/')
            .map(|(p, _)| p.to_string())
            .unwrap_or_else(|| ".".to_string());
        (leaf == "Cargo.toml" && !new_members.contains(&dir))
            || (is_config_path(n) && leaf != "Cargo.toml")
    });
    if bad_cfg {
        return Err("Cargo configuration paths changed".to_string());
    }
    owner_roots.extend(new_members);

    let mut scopes = BTreeSet::new();
    let mut touch_dirs = BTreeSet::new();
    for name in added.iter().chain(removed.iter()) {
        let mut best_owner: Option<&String> = None;
        for owner in &owner_roots {
            let matches = owner == "."
                || name == owner
                || name
                    .strip_prefix(owner.as_str())
                    .is_some_and(|r| r.starts_with('/'));
            if matches
                && best_owner.is_none_or(|b| owner.split('/').count() > b.split('/').count())
            {
                best_owner = Some(owner);
            }
        }
        let scope = if let Some(o) = best_owner {
            o.clone()
        } else {
            parent_dirs_of(name)
                .into_iter()
                .find(|p| old_dirs.contains(p) && new_dirs.contains(p))
                .unwrap_or_else(|| ".".to_string())
        };
        scopes.insert(scope);
        for p in parent_dirs_of(name) {
            if new_dirs.contains(&p) {
                touch_dirs.insert(p);
            }
        }
    }

    let mut refresh = BTreeSet::new();
    for name in current.keys() {
        let in_scope = scopes.iter().any(|sc| {
            sc == "."
                || name == sc
                || name
                    .strip_prefix(sc.as_str())
                    .is_some_and(|r| r.starts_with('/'))
        });
        if generators.contains(name) || in_scope {
            refresh.insert(name.clone());
        }
    }
    report.insert(
        "refreshed_input_scopes".to_string(),
        JsonValue::Array(scopes.iter().take(50).cloned().map(JsonValue::Str).collect()),
    );
    report.insert(
        "refreshed_input_scope_count".to_string(),
        JsonValue::Int(scopes.len() as i64),
    );
    let gen_hits = generators.iter().filter(|g| current.contains_key(*g)).count();
    report.insert(
        "refreshed_generator_inputs".to_string(),
        JsonValue::Int(gen_hits as i64),
    );
    Ok((refresh, touch_dirs))
}

fn stale_unhashed_library_fingerprints(
    target: &Path,
    files: &BTreeMap<String, RecordedFile>,
    unit_roots: &[String],
) -> Result<Vec<String>, String> {
    let unit_set: BTreeSet<&str> = unit_roots.iter().map(String::as_str).collect();
    let mut stale = BTreeSet::new();
    for unit_dir in unit_roots {
        let parts: Vec<&str> = unit_dir.split('/').collect();
        if parts.len() < 2 || parts[parts.len() - 2] != ".fingerprint" {
            continue;
        }
        let leaf = parts[parts.len() - 1];
        let Some((package, active_hash)) = leaf.rsplit_once('-') else {
            continue;
        };
        if !is_hex16(active_hash) {
            continue;
        }
        let profile = parts[..parts.len() - 2].join("/");
        let prefix = format!("{unit_dir}/lib-");
        let lib_names: Vec<String> = files
            .keys()
            .filter_map(|name| {
                let tail = name.strip_prefix(&prefix)?;
                if tail.contains('/') || tail.ends_with(".json") {
                    return None;
                }
                let dep_key = format!("{profile}/deps/{tail}.d");
                files.contains_key(&dep_key).then(|| tail.to_string())
            })
            .collect();
        if lib_names.is_empty() {
            continue;
        }
        let fp_rel = format!("{profile}/.fingerprint");
        let fp_root = validate_cache_path(target, &fp_rel)?;
        if !fp_root.exists() {
            continue;
        }
        if !fp_root.is_dir() {
            return Err(format!("cache overlaps a non-directory Cargo path: {fp_rel}"));
        }
        let deps_rel = format!("{profile}/deps");
        let deps_root = validate_cache_path(target, &deps_rel)?;
        if deps_root.exists() && !deps_root.is_dir() {
            return Err(format!("cache overlaps a non-directory Cargo path: {deps_rel}"));
        }
        let deps_names: Vec<String> = if deps_root.is_dir() {
            fs::read_dir(&deps_root)
                .map_err(|e| format!("cannot read deps dir: {e}"))?
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        } else {
            Vec::new()
        };
        for ent in fs::read_dir(&fp_root).map_err(|e| format!("cannot read fp dir: {e}"))? {
            let ent = ent.map_err(|e| format!("fp dir entry error: {e}"))?;
            let cname = ent.file_name().to_string_lossy().into_owned();
            let cand_rel = format!("{fp_rel}/{cname}");
            if unit_set.contains(cand_rel.as_str()) {
                continue;
            }
            let Some((stem, cand_hash)) = cname.rsplit_once('-') else {
                continue;
            };
            if stem != package || !is_hex16(cand_hash) || cand_hash == active_hash {
                continue;
            }
            let cand_path = validate_cache_path(target, &cand_rel)?;
            if !cand_path.is_dir() {
                continue;
            }
            for lib_name in &lib_names {
                let marker = validate_cache_path(target, &format!("{cand_rel}/lib-{lib_name}"))?;
                if !marker.exists() {
                    continue;
                }
                let has_hashed = deps_names.iter().any(|dn| {
                    for pfx in [
                        format!("lib{lib_name}-{cand_hash}"),
                        format!("{lib_name}-{cand_hash}"),
                    ] {
                        if dn == &pfx || dn.starts_with(&format!("{pfx}.")) {
                            return true;
                        }
                    }
                    false
                });
                if !has_hashed {
                    walk_tree(&cand_path, &[], &BTreeSet::new())?;
                    stale.insert(cand_rel.clone());
                    break;
                }
            }
        }
    }
    Ok(stale.into_iter().collect())
}

pub fn run_target_restore(args: &[String]) -> Result<(), String> {
    let started = Instant::now();
    let mut root_dir: Option<PathBuf> = None;
    let mut cache_dir: Option<PathBuf> = None;
    let mut max_bytes = DEFAULT_TARGET_CACHE_MAX_BYTES;
    let mut consume_source = false;
    let mut cargo_roots: Vec<String> = Vec::new();
    let mut unrelated_members: BTreeSet<String> = BTreeSet::new();

    let mut i = 0;
    while i < args.len() {
        let flag = args[i].as_str();
        let next_val = |idx: &mut usize, name: &str| -> Result<String, String> {
            *idx += 1;
            args.get(*idx)
                .cloned()
                .ok_or_else(|| format!("missing value for {name}"))
        };
        match flag {
            "--root" => root_dir = Some(PathBuf::from(next_val(&mut i, flag)?)),
            "--cache" => cache_dir = Some(PathBuf::from(next_val(&mut i, flag)?)),
            "--cargo-root" => cargo_roots.push(next_val(&mut i, flag)?),
            "--unrelated-member" => {
                unrelated_members.insert(next_val(&mut i, flag)?);
            }
            "--max-bytes" => {
                max_bytes = next_val(&mut i, flag)?
                    .parse::<u64>()
                    .map_err(|_| "invalid --max-bytes integer".to_string())?;
            }
            "--consume-source" => consume_source = true,
            other => return Err(format!("unknown argument '{other}' for target-restore")),
        }
        i += 1;
    }
    let root_in = root_dir.ok_or("--root <dir> is required")?;
    let cache_in = cache_dir.ok_or("--cache <dir> is required")?;

    let mut report = BTreeMap::new();
    match restore_with_input_toucher(
        &root_in,
        &cache_in,
        max_bytes,
        consume_source,
        &cargo_roots,
        &unrelated_members,
        &mut report,
        set_mtime_ns,
    ) {
        Ok(()) => {
            report.insert("restored".to_string(), JsonValue::Bool(true));
            report.insert("elapsed_seconds".to_string(), elapsed_json(&started));
            println!("{}", JsonValue::Object(report).to_compact_json());
            Ok(())
        }
        Err(reason) => {
            report.insert("restored".to_string(), JsonValue::Bool(false));
            report.insert("reason".to_string(), JsonValue::Str(reason.clone()));
            report.insert("elapsed_seconds".to_string(), elapsed_json(&started));
            println!("{}", JsonValue::Object(report).to_compact_json());
            Err(reason)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedFileMeta {
    pub dev: u64,
    pub ino: u64,
    pub bytes: u64,
    pub mode: u32,
}

#[derive(Debug, Clone)]
pub struct VerifiedUnpack {
    pub manifest_sha256: String,
    pub verified_files: BTreeMap<String, VerifiedFileMeta>,
}

#[doc(hidden)]
#[allow(clippy::too_many_arguments)]
pub fn restore_with_input_toucher<F>(
    root_in: &Path,
    cache_in: &Path,
    max_bytes: u64,
    consume_source: bool,
    cargo_roots: &[String],
    unrelated_members: &BTreeSet<String>,
    report: &mut BTreeMap<String, JsonValue>,
    touch_input: F,
) -> Result<(), String>
where
    F: FnMut(&Path, i64) -> Result<(), String>,
{
    restore_with_verified_unpack(
        root_in,
        cache_in,
        max_bytes,
        consume_source,
        cargo_roots,
        unrelated_members,
        report,
        None,
        touch_input,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn restore_with_verified_unpack<F>(
    root_in: &Path,
    cache_in: &Path,
    max_bytes: u64,
    consume_source: bool,
    cargo_roots: &[String],
    unrelated_members: &BTreeSet<String>,
    report: &mut BTreeMap<String, JsonValue>,
    verified: Option<&VerifiedUnpack>,
    mut touch_input: F,
) -> Result<(), String>
where
    F: FnMut(&Path, i64) -> Result<(), String>,
{
    let root = root_in
        .canonicalize()
        .map_err(|e| format!("cannot resolve root '{}': {e}", root_in.display()))?;
    let target = {
        let t = root.join("target");
        t.canonicalize().unwrap_or(t)
    };
    let root_str = path_to_posix(&root);
    let target_str = path_to_posix(&target);
    let cache = validate_cache_location(cache_in, &root, &target)?;

    let manifest_path = validate_cache_path(&cache, "manifest.json")?;
    let manifest_raw =
        fs::read_to_string(&manifest_path).map_err(|e| format!("cannot read cache manifest: {e}"))?;
    if let Some(v) = verified
        && sha256_hex(manifest_raw.as_bytes()) != v.manifest_sha256
    {
        return Err("verified unpack manifest digest mismatch".to_string());
    }
    let manifest_val = parse_json_strict(&manifest_raw)?;
    let manifest = manifest_val
        .as_object()
        .ok_or("cache manifest must be an object")?;

    let schema = manifest
        .get("schema_version")
        .and_then(JsonValue::as_int)
        .unwrap_or(-1);
    let old_checkout = manifest
        .get("checkout")
        .and_then(JsonValue::as_str)
        .ok_or("cache checkout, target or schema mismatch")?;
    let old_target = manifest
        .get("target")
        .and_then(JsonValue::as_str)
        .ok_or("cache checkout, target or schema mismatch")?;
    if schema != CACHE_SCHEMA || old_checkout != root_str || old_target != target_str {
        return Err("cache checkout, target or schema mismatch".to_string());
    }

    let files = parse_recorded_files(
        manifest
            .get("files")
            .ok_or("cache manifest requires complete file, directory and source maps")?,
        "files",
    )?;
    let directories = parse_dirs_meta(
        manifest
            .get("directories")
            .ok_or("cache manifest requires complete file, directory and source maps")?,
    )?;
    let inputs = parse_recorded_files(
        manifest
            .get("inputs")
            .ok_or("cache manifest requires complete file, directory and source maps")?,
        "inputs",
    )?;

    let (actual_files, _) = walk_tree(&cache, &[], &BTreeSet::new())?;
    let mut expected_keys = BTreeSet::new();
    expected_keys.insert("manifest.json".to_string());
    for name in files.keys() {
        validate_cache_path(&cache.join("target"), name)?;
        expected_keys.insert(format!("target/{name}"));
    }
    let actual_keys: BTreeSet<String> = actual_files.keys().cloned().collect();
    if actual_keys != expected_keys {
        return Err("cache payload is incomplete or has extra files".to_string());
    }

    let mut excluded_dirs = BTreeSet::new();
    if let Some(ed_val) = manifest.get("excluded_dirs") {
        let arr = ed_val
            .as_array()
            .ok_or("cache manifest excluded_dirs must be an array")?;
        for item in arr {
            let d = item
                .as_str()
                .ok_or("cache manifest excluded_dirs entries must be strings")?;
            validate_cache_path(&root, d)?;
            let first = d.split('/').next().unwrap_or("");
            if d.is_empty() || d == "." || first == ".git" || first == "target" {
                return Err(format!("invalid cache manifest excluded_dir: {d}"));
            }
            if inputs
                .keys()
                .any(|k| k == d || k.strip_prefix(d).is_some_and(|r| r.starts_with('/')))
            {
                return Err(format!("excluded_dir overlaps recorded cache input: {d}"));
            }
            excluded_dirs.insert(d.to_string());
        }
    }
    let current = snapshot_inputs(&root, &excluded_dirs)?;
    let unit_roots = unit_roots_of(&directories)?;
    let (refresh, input_dirs) = compute_input_refresh(
        &root,
        &inputs,
        &current,
        manifest.get("input_owners"),
        unrelated_members,
        report,
    )?;

    let total_bytes: u64 = files
        .values()
        .fold(0u64, |acc, f| acc.saturating_add(f.bytes));
    if total_bytes == 0 || total_bytes > max_bytes {
        return Err("cache payload exceeds budget or is empty".to_string());
    }

    let cache_target = cache.join("target");
    let mut inodes_src = BTreeMap::new();
    let mut checked_parents = BTreeSet::new();
    let mut replaced_outputs = 0usize;
    let mut to_hash: Vec<(&String, PathBuf, &str)> = Vec::with_capacity(files.len());

    for (name, meta) in &files {
        let src_p = validate_cache_path(&cache_target, name)?;
        let info = actual_files
            .get(&format!("target/{name}"))
            .ok_or("cache payload missing file")?;
        if info.bytes != meta.bytes || info.mode != meta.mode {
            return Err(format!("cache payload checksum, size or mode mismatch: {name}"));
        }
        to_hash.push((name, src_p, meta.sha256.as_str()));
        inodes_src.insert(name.clone(), (info.dev, info.ino));
        for parent in parent_dirs_of(name) {
            if checked_parents.insert(parent.clone()) {
                let pd = validate_cache_path(&target, &parent)?;
                if pd.exists() && !pd.is_dir() {
                    return Err(format!("cache overlaps a non-directory Cargo path: {parent}"));
                }
            }
        }
        let dest = validate_cache_path(&target, name)?;
        if dest.exists() {
            if !dest.is_file() {
                return Err(format!("cache overlaps a non-file Cargo output: {name}"));
            }
            replaced_outputs += 1;
        }
    }

    if let Some(v) = verified {
        if v.verified_files.len() != files.len() {
            return Err("verified unpack file count mismatch".to_string());
        }
        for (name, _, _) in &to_hash {
            let meta = &files[*name];
            let (dev, ino) = inodes_src[*name];
            let expected = VerifiedFileMeta {
                dev,
                ino,
                bytes: meta.bytes,
                mode: meta.mode,
            };
            if v.verified_files.get(*name) != Some(&expected) {
                return Err(format!("verified unpack file identity mismatch: {name}"));
            }
        }
    } else {
        let hash_paths: Vec<PathBuf> = to_hash.iter().map(|(_, p, _)| p.clone()).collect();
        let hashed = batch_sha256_regular_files(&hash_paths)?;
        for ((name, _, expected_sha), (actual_sha, _)) in to_hash.iter().zip(hashed.iter()) {
            if actual_sha != *expected_sha {
                return Err(format!("cache payload checksum, size or mode mismatch: {name}"));
            }
        }
    }

    for (name, meta) in &directories {
        let src_d = validate_cache_path(&cache_target, name)?;
        if !src_d.is_dir() {
            return Err("missing cache unit directory or directory mode mismatch".to_string());
        }
        let dm = fs::symlink_metadata(&src_d)
            .map_err(|e| format!("cannot stat '{}': {e}", src_d.display()))?;
        if (dm.permissions().mode() & 0o777) != meta.mode {
            return Err("missing cache unit directory or directory mode mismatch".to_string());
        }
        for parent in parent_dirs_of(name) {
            if checked_parents.insert(parent.clone()) {
                let pd = validate_cache_path(&target, &parent)?;
                if pd.exists() && !pd.is_dir() {
                    return Err(format!("cache overlaps a non-directory Cargo path: {parent}"));
                }
            }
        }
        let dest = validate_cache_path(&target, name)?;
        if dest.exists() && !dest.is_dir() {
            return Err(format!("cache overlaps a non-directory Cargo unit: {name}"));
        }
    }

    let mut overlapping_unit_roots = Vec::new();
    for name in &unit_roots {
        let dest = validate_cache_path(&target, name)?;
        if dest.exists() {
            walk_tree(&dest, &[], &BTreeSet::new())?;
            overlapping_unit_roots.push(name.clone());
        }
    }
    let stale_roots = stale_unhashed_library_fingerprints(&target, &files, &unit_roots)?;
    let mut replaced_roots = overlapping_unit_roots;
    replaced_roots.extend(stale_roots);

    let target_existed = target.exists();
    let mut max_existing_mtime = 0i64;
    if target_existed {
        let (existing_files, _) = walk_tree(&target, &[], &BTreeSet::new())?;
        for (rel, info) in existing_files {
            if files.contains_key(&rel) {
                continue;
            }
            let under_replaced = replaced_roots.iter().any(|rr| {
                rel == *rr
                    || rel
                        .strip_prefix(rr.as_str())
                        .is_some_and(|r| r.starts_with('/'))
            });
            if !under_replaced && info.mtime_ns > max_existing_mtime {
                max_existing_mtime = info.mtime_ns;
            }
        }
        if max_existing_mtime >= now_epoch_ns() {
            return Err("existing Cargo target contains future timestamp".to_string());
        }
    }

    let min_ws_mtime = files
        .values()
        .map(|f| f.mtime_ns)
        .chain(directories.values().map(|d| d.mtime_ns))
        .min()
        .unwrap_or(0);

    let (restore_files, restore_dirs, max_rebased_ns, rebased_outputs) =
        if max_existing_mtime >= min_ws_mtime {
            let max_unchanged_input = current
                .iter()
                .filter(|(name, cur)| {
                    !refresh.contains(*name)
                        && inputs.get(*name).is_some_and(|m| {
                            cur.bytes == m.bytes && cur.mode == m.mode && cur.sha256 == m.sha256
                        })
                })
                .filter_map(|(name, _)| inputs.get(name).map(|m| m.mtime_ns))
                .max()
                .unwrap_or(0);
            let mut uniq: BTreeSet<i64> = files.values().map(|f| f.mtime_ns).collect();
            uniq.extend(directories.values().map(|d| d.mtime_ns));
            let base_ns = max_existing_mtime.max(max_unchanged_input) + 1_000;
            let mut remap = BTreeMap::new();
            for (idx, old_ns) in uniq.iter().enumerate() {
                remap.insert(*old_ns, base_ns + (idx as i64) * 1_000);
            }
            let max_rb = base_ns + (uniq.len() as i64) * 1_000;
            let rf: BTreeMap<String, RecordedFile> = files
                .iter()
                .map(|(k, v)| {
                    let mut c = v.clone();
                    c.mtime_ns = remap[&v.mtime_ns];
                    (k.clone(), c)
                })
                .collect();
            let rd: BTreeMap<String, DirMeta> = directories
                .iter()
                .map(|(k, v)| {
                    let mut c = v.clone();
                    c.mtime_ns = remap[&v.mtime_ns];
                    (k.clone(), c)
                })
                .collect();
            (rf, rd, max_rb, files.len())
        } else {
            (files.clone(), directories.clone(), 0, 0)
        };

    if !cargo_roots.is_empty() {
        for name in files.keys() {
            if name.ends_with(".d") {
                let src_p = validate_cache_path(&cache_target, name)?;
                let text = fs::read_to_string(&src_p)
                    .map_err(|e| format!("cannot read dep-info '{name}': {e}"))?;
                let _ = validate_and_rewrite_dep_info(&text, &root_str, &root_str, cargo_roots)?;
            }
        }
    }

    let mut created_target_dirs_set = BTreeSet::new();
    for name in restore_files.keys() {
        for p in parent_dirs_of(name) {
            if !target.join(&p).exists() {
                created_target_dirs_set.insert(p);
            }
        }
    }
    for name in restore_dirs.keys() {
        if !target.join(name).exists() {
            created_target_dirs_set.insert(name.clone());
        }
        for p in parent_dirs_of(name) {
            if !target.join(&p).exists() {
                created_target_dirs_set.insert(p);
            }
        }
    }
    let mut created_target_dirs: Vec<String> = created_target_dirs_set.into_iter().collect();
    created_target_dirs.sort_by_key(|d| std::cmp::Reverse(d.split('/').count()));

    let needs_target_backup = target_existed
        && (replaced_roots.iter().any(|rr| target.join(rr).is_dir())
            || restore_files.keys().any(|n| target.join(n).is_file()));
    let backup_dir = if needs_target_backup {
        Some(create_sibling_temp_dir(&target.join("restore"), "bak")?)
    } else {
        None
    };
    let mut backed_up_roots: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut backed_up_files: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut touched_inputs: Vec<(PathBuf, i64)> = Vec::new();
    let mut copy_started = false;

    let apply_res: Result<(usize, usize, usize), String> = (|| {
        if let Some(ref bdir) = backup_dir {
            for (idx, rr) in replaced_roots.iter().enumerate() {
                let p = validate_cache_path(&target, rr)?;
                if p.is_dir() {
                    let bak = bdir.join("roots").join(idx.to_string());
                    move_path_preserve(&p, &bak)?;
                    backed_up_roots.push((p, bak));
                }
            }
            for (idx, name) in restore_files.keys().enumerate() {
                let p = validate_cache_path(&target, name)?;
                if p.is_file() {
                    let bak = bdir.join("files").join(idx.to_string());
                    move_path_preserve(&p, &bak)?;
                    backed_up_files.push((p, bak));
                }
            }
        }

        copy_started = true;
        copy_cache_tree(
            &cache_target,
            &target,
            &restore_files,
            &restore_dirs,
            consume_source,
            &inodes_src,
        )?;

        let mut stamp = now_epoch_ns();
        while stamp <= max_rebased_ns {
            std::thread::sleep(Duration::from_millis(1));
            stamp = now_epoch_ns();
        }
        let mut changed = 0usize;
        let mut matched = 0usize;
        let mut refreshed = 0usize;
        for (name, cur) in &current {
            let meta = inputs.get(name);
            let same = meta.is_some_and(|m| {
                cur.bytes == m.bytes && cur.mode == m.mode && cur.sha256 == m.sha256
            });
            if same {
                matched += 1;
            } else {
                changed += 1;
            }
            let dirty = !same || refresh.contains(name);
            if dirty {
                refreshed += 1;
            }
            let p = validate_cache_path(&root, name)?;
            let val = if dirty { stamp } else { meta.unwrap().mtime_ns };
            touched_inputs.push((p.clone(), cur.mtime_ns));
            touch_input(&p, val)?;
        }
        for dir in &input_dirs {
            let p = if dir == "." {
                root.clone()
            } else {
                validate_cache_path(&root, dir)?
            };
            if p.is_dir() {
                let _ = set_dir_mtime_ns(&p, stamp);
            }
        }
        Ok((changed, matched, refreshed))
    })();

    let (changed, matched, refreshed) = match apply_res {
        Ok(counts) => {
            if let Some(ref bdir) = backup_dir {
                let _ = fs::remove_dir_all(bdir);
            }
            counts
        }
        Err(err) => {
            for (p, orig_ns) in touched_inputs.into_iter().rev() {
                let _ = set_mtime_ns(&p, orig_ns);
            }
            if copy_started {
                for name in restore_files.keys() {
                    if let Ok(p) = validate_cache_path(&target, name) {
                        if consume_source
                            && p.is_file()
                            && let Ok(cache_p) = validate_cache_path(&cache_target, name)
                            && !cache_p.exists()
                        {
                            let _ = move_path_preserve(&p, &cache_p);
                        }
                        let _ = fs::remove_file(&p);
                    }
                }
                for name in &unit_roots {
                    if let Ok(p) = validate_cache_path(&target, name)
                        && p.is_dir()
                    {
                        let _ = fs::remove_dir_all(&p);
                    }
                }
                for rel_dir in &created_target_dirs {
                    let _ = fs::remove_dir(target.join(rel_dir));
                }
            }
            for (orig_p, bak_p) in backed_up_files.into_iter().rev() {
                if bak_p.exists() {
                    let _ = move_path_preserve(&bak_p, &orig_p);
                }
            }
            for (orig_p, bak_p) in backed_up_roots.into_iter().rev() {
                if bak_p.exists() {
                    let _ = move_path_preserve(&bak_p, &orig_p);
                }
            }
            if !target_existed {
                let _ = fs::remove_dir(&target);
            }
            if let Some(ref bdir) = backup_dir {
                let _ = fs::remove_dir_all(bdir);
            }
            return Err(err);
        }
    };

    report.insert("changed_inputs".to_string(), JsonValue::Int(changed as i64));
    report.insert("matched_inputs".to_string(), JsonValue::Int(matched as i64));
    report.insert(
        "refreshed_inputs".to_string(),
        JsonValue::Int(refreshed as i64),
    );
    report.insert(
        "replaced_outputs".to_string(),
        JsonValue::Int(replaced_outputs as i64),
    );
    report.insert(
        "replaced_unit_directories".to_string(),
        JsonValue::Int(replaced_roots.len() as i64),
    );
    report.insert(
        "rebased_outputs".to_string(),
        JsonValue::Int(rebased_outputs as i64),
    );
    report.insert(
        "raw_bytes".to_string(),
        JsonValue::Int(i64::try_from(total_bytes).unwrap_or(i64::MAX)),
    );

    Ok(())
}

/// Unescape a single Makefile/Cargo dep-info token list (after `: `).
pub fn unescape_dep_info_paths(raw: &str) -> Result<Vec<String>, String> {
    let folded = raw.replace("\\\r\n", " ").replace("\\\n", " ");
    let mut paths = Vec::new();
    for line in folded.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let after_colon = find_dep_info_colon(trimmed)
            .map(|idx| &trimmed[idx + 1..])
            .unwrap_or(trimmed);
        let bytes = after_colon.as_bytes();
        let mut i = 0usize;
        while i < bytes.len() {
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i >= bytes.len() {
                break;
            }
            let mut token = Vec::new();
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                if bytes[i] == b'\\' {
                    i += 1;
                    if i >= bytes.len() {
                        return Err("dangling escape in dep-info file".to_string());
                    }
                    token.push(bytes[i]);
                    i += 1;
                } else {
                    token.push(bytes[i]);
                    i += 1;
                }
            }
            let s = String::from_utf8(token)
                .map_err(|_| "non-UTF-8 path in dep-info file".to_string())?;
            if !s.is_empty() {
                paths.push(s);
            }
        }
    }
    Ok(paths)
}

fn find_dep_info_colon(line: &str) -> Option<usize> {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 2;
            continue;
        }
        if bytes[i] == b':' {
            return Some(i);
        }
        i += 1;
    }
    None
}

pub fn escape_dep_info_path(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            ' ' | '\\' | '#' | '$' | ':' => {
                out.push('\\');
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    out
}

pub fn validate_and_rewrite_dep_info(
    content: &str,
    old_root: &str,
    new_root: &str,
    cargo_roots: &[String],
) -> Result<String, String> {
    let folded = content.replace("\\\r\n", " ").replace("\\\n", " ");
    let mut out_lines = Vec::new();
    let old_prefix = old_root.trim_end_matches('/');
    let new_prefix = new_root.trim_end_matches('/');
    let norm_cargo: Vec<&str> = cargo_roots
        .iter()
        .map(|s| s.trim_end_matches('/'))
        .filter(|s| !s.is_empty())
        .collect();

    for line in folded.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some(colon_idx) = find_dep_info_colon(line) else {
            return Err("invalid dep-info line missing ':' separator".to_string());
        };
        let target_raw = unescape_single_token(line[..colon_idx].trim())?;
        let target_rewritten =
            rewrite_dep_token(&target_raw, old_prefix, new_prefix, &norm_cargo, true)?;
        let deps = unescape_dep_info_paths(&line[colon_idx..])?;
        let mut rewritten_deps = Vec::with_capacity(deps.len());
        for dep in deps {
            rewritten_deps.push(escape_dep_info_path(&rewrite_dep_token(
                &dep,
                old_prefix,
                new_prefix,
                &norm_cargo,
                false,
            )?));
        }
        out_lines.push(format!(
            "{}: {}",
            escape_dep_info_path(&target_rewritten),
            rewritten_deps.join(" ")
        ));
    }
    Ok(if out_lines.is_empty() {
        String::new()
    } else {
        format!("{}\n", out_lines.join("\n"))
    })
}

fn unescape_single_token(raw: &str) -> Result<String, String> {
    let bytes = raw.as_bytes();
    let mut i = 0;
    let mut out = Vec::new();
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 1;
            if i >= bytes.len() {
                return Err("dangling escape in dep-info target".to_string());
            }
            out.push(bytes[i]);
            i += 1;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| "non-UTF-8 dep-info target".to_string())
}

fn rewrite_dep_token(
    tok: &str,
    old_root: &str,
    new_root: &str,
    cargo_roots: &[&str],
    allow_relative: bool,
) -> Result<String, String> {
    if tok.contains('\0') || tok.contains('\\') {
        return Err(format!("unsafe dep-info path: {tok}"));
    }
    for seg in tok.split('/') {
        if seg == ".." {
            return Err(format!("dep-info traversal forbidden: {tok}"));
        }
    }
    if tok == old_root {
        return Ok(new_root.to_string());
    }
    if let Some(rest) = tok
        .strip_prefix(old_root)
        .and_then(|s| s.strip_prefix('/'))
    {
        return Ok(format!("{new_root}/{rest}"));
    }
    if tok.starts_with('/') {
        if tok == new_root
            || tok
                .strip_prefix(new_root)
                .is_some_and(|s| s.starts_with('/'))
        {
            return Ok(tok.to_string());
        }
        for cr in cargo_roots {
            if tok == *cr || tok.strip_prefix(*cr).is_some_and(|s| s.starts_with('/')) {
                return Ok(tok.to_string());
            }
        }
        return Err(format!("out-of-root dep-info dependency forbidden: {tok}"));
    }
    if allow_relative || !tok.is_empty() {
        Ok(tok.to_string())
    } else {
        Err("empty dep-info path".to_string())
    }
}


#[cfg(test)]
mod verified_unpack_tests {
    use super::*;
    use crate::cargo_target_fs::next_staging_nonce;
    use std::os::unix::fs::MetadataExt as _;

    fn setup_minimal_cache() -> (PathBuf, PathBuf, VerifiedUnpack) {
        let base = std::env::temp_dir().join(format!(
            "oasis7-verified-unpack-test-{}-{}",
            std::process::id(),
            next_staging_nonce()
        ));
        let root = base.join("repo");
        let cache = base.join("cache");
        let cache_file_dir = cache.join("target/debug/.fingerprint/demo-0123456789abcdef");
        fs::create_dir_all(&cache_file_dir).unwrap();
        fs::create_dir_all(root.join("src")).unwrap();

        let src_file = root.join("src/lib.rs");
        fs::write(&src_file, "pub fn ok() {}\n").unwrap();
        let out_file = cache_file_dir.join("lib-demo");
        let payload = b"demo-rlib-bytes";
        fs::write(&out_file, payload).unwrap();

        let src_meta = fs::symlink_metadata(&src_file).unwrap();
        let out_meta = fs::symlink_metadata(&out_file).unwrap();
        let dir_meta = fs::symlink_metadata(&cache_file_dir).unwrap();
        let root_c = root.canonicalize().unwrap();
        let target_c = root_c.join("target");

        let manifest = format!(
            "{{\"schema_version\":{schema},\"checkout\":\"{checkout}\",\"target\":\"{target}\",\
\"files\":{{\"debug/.fingerprint/demo-0123456789abcdef/lib-demo\":{{\"bytes\":{ob},\"mode\":{om},\"mtime_ns\":{ot},\"sha256\":\"{os}\"}}}},\
\"directories\":{{\"debug/.fingerprint/demo-0123456789abcdef\":{{\"mode\":{dm},\"mtime_ns\":{dt}}}}},\
\"inputs\":{{\"src/lib.rs\":{{\"bytes\":{sb},\"mode\":{sm},\"mtime_ns\":{st},\"sha256\":\"{ss}\"}}}}}}",
            schema = CACHE_SCHEMA,
            checkout = path_to_posix(&root_c),
            target = path_to_posix(&target_c),
            ob = out_meta.len(),
            om = out_meta.permissions().mode() & 0o777,
            ot = out_meta.mtime() * 1_000_000_000 + out_meta.mtime_nsec(),
            os = sha256_hex(payload),
            dm = dir_meta.permissions().mode() & 0o777,
            dt = dir_meta.mtime() * 1_000_000_000 + dir_meta.mtime_nsec(),
            sb = src_meta.len(),
            sm = src_meta.permissions().mode() & 0o777,
            st = src_meta.mtime() * 1_000_000_000 + src_meta.mtime_nsec(),
            ss = sha256_hex(b"pub fn ok() {}\n"),
        );
        fs::write(cache.join("manifest.json"), &manifest).unwrap();

        let mut verified_files = BTreeMap::new();
        verified_files.insert(
            "debug/.fingerprint/demo-0123456789abcdef/lib-demo".to_string(),
            VerifiedFileMeta {
                dev: out_meta.dev(),
                ino: out_meta.ino(),
                bytes: out_meta.len(),
                mode: out_meta.permissions().mode() & 0o777,
            },
        );
        let token = VerifiedUnpack {
            manifest_sha256: sha256_hex(manifest.as_bytes()),
            verified_files,
        };
        (root, cache, token)
    }

    #[test]
    fn verified_unpack_succeeds_on_exact_match_and_fails_closed_on_tamper() {
        let (root, cache, token) = setup_minimal_cache();

        let mut bad_manifest = token.clone();
        bad_manifest.manifest_sha256 = "0".repeat(64);
        let mut rep = BTreeMap::new();
        let err = restore_with_verified_unpack(
            &root,
            &cache,
            1024 * 1024,
            false,
            &[],
            &BTreeSet::new(),
            &mut rep,
            Some(&bad_manifest),
            set_mtime_ns,
        )
        .unwrap_err();
        assert_eq!(err, "verified unpack manifest digest mismatch");

        let mut bad_inode = token.clone();
        bad_inode
            .verified_files
            .get_mut("debug/.fingerprint/demo-0123456789abcdef/lib-demo")
            .unwrap()
            .ino ^= 1;
        let err = restore_with_verified_unpack(
            &root,
            &cache,
            1024 * 1024,
            false,
            &[],
            &BTreeSet::new(),
            &mut rep,
            Some(&bad_inode),
            set_mtime_ns,
        )
        .unwrap_err();
        assert!(err.starts_with("verified unpack file identity mismatch:"), "{err}");

        restore_with_verified_unpack(
            &root,
            &cache,
            1024 * 1024,
            true,
            &[],
            &BTreeSet::new(),
            &mut rep,
            Some(&token),
            set_mtime_ns,
        )
        .unwrap();
        let restored = fs::read(root.join("target/debug/.fingerprint/demo-0123456789abcdef/lib-demo")).unwrap();
        assert_eq!(restored, b"demo-rlib-bytes");

        let _ = fs::remove_dir_all(root.parent().unwrap());
    }
}
