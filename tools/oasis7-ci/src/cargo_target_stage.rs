//! Pre-recorded Cargo `target/` fingerprint cache staging (`target-stage`).
//!
//! Consumes a completed schema-v2 build-observation state JSON (`cache_begin` /
//! `cache_record` / `cache_finish`), validates canonical generated Cargo target
//! directories and source-input immutability, hashes selected outputs in parallel,
//! and atomically swaps a sibling temp directory into `--cache` (`R1`, `R2`).

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::cache_archive::cargo_target_cache::{
    CACHE_SCHEMA, DEFAULT_TARGET_CACHE_MAX_BYTES, dirs_to_json, elapsed_json,
    recorded_files_to_json, u64_map_to_json,
};
use crate::cache_archive::cargo_target_restore::validate_and_rewrite_dep_info;
use crate::cargo_target_fs::*;
use crate::json_lite::{JsonValue, parse_json_strict};
use crate::workspace_cache::to_python_sorted_json;

pub fn run_target_stage(args: &[String]) -> Result<(), String> {
    let started = Instant::now();
    let mut state_arg: Option<String> = None;
    let mut cache_dir: Option<PathBuf> = None;
    let mut max_bytes = DEFAULT_TARGET_CACHE_MAX_BYTES;
    let mut measure_only = false;
    let mut canonical_manifests: BTreeSet<String> = BTreeSet::new();
    let mut cargo_roots: Vec<String> = Vec::new();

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
            "--state" => state_arg = Some(next_val(&mut i, flag)?),
            "--cache" => cache_dir = Some(PathBuf::from(next_val(&mut i, flag)?)),
            "--max-bytes" => {
                max_bytes = next_val(&mut i, flag)?
                    .parse::<u64>()
                    .map_err(|_| "invalid --max-bytes integer".to_string())?;
            }
            "--measure-only" => measure_only = true,
            "--canonical-manifest" => {
                canonical_manifests.insert(next_val(&mut i, flag)?);
            }
            "--cargo-root" => cargo_roots.push(next_val(&mut i, flag)?),
            other => return Err(format!("unknown argument '{other}' for target-stage")),
        }
        i += 1;
    }

    let state_src = state_arg.ok_or("--state <path|-> is required")?;
    let cache_in = cache_dir.ok_or("--cache <dir> is required")?;

    let state_raw = if state_src == "-" {
        let mut s = String::new();
        std::io::stdin()
            .read_to_string(&mut s)
            .map_err(|e| format!("cannot read state from stdin: {e}"))?;
        s
    } else {
        fs::read_to_string(&state_src)
            .map_err(|e| format!("cannot read state '{}': {e}", state_src))?
    };
    let state_val = parse_json_strict(&state_raw)?;

    let mut report = BTreeMap::new();
    report.insert("save".to_string(), JsonValue::Bool(false));
    report.insert(
        "max_bytes".to_string(),
        JsonValue::Int(i64::try_from(max_bytes).unwrap_or(i64::MAX)),
    );
    report.insert("measure_only".to_string(), JsonValue::Bool(measure_only));

    match stage_inner(
        &state_val,
        &cache_in,
        max_bytes,
        measure_only,
        &canonical_manifests,
        &cargo_roots,
        &mut report,
    ) {
        Ok(()) => {
            report.insert("elapsed_seconds".to_string(), elapsed_json(&started));
            println!("{}", JsonValue::Object(report).to_compact_json());
            Ok(())
        }
        Err(reason) => {
            report.insert("save".to_string(), JsonValue::Bool(false));
            report.insert("reason".to_string(), JsonValue::Str(reason.clone()));
            report.insert("elapsed_seconds".to_string(), elapsed_json(&started));
            println!("{}", JsonValue::Object(report).to_compact_json());
            Err(reason)
        }
    }
}

fn parse_state_inputs(val: Option<&JsonValue>) -> Result<BTreeMap<String, RecordedFile>, String> {
    let obj = val
        .and_then(JsonValue::as_object)
        .ok_or("state inputs must be a JSON object")?;
    let mut out = BTreeMap::new();
    for (name, v) in obj {
        let em = v
            .as_object()
            .ok_or("state input entry must be a JSON object")?;
        let b = em
            .get("bytes")
            .and_then(JsonValue::as_int)
            .ok_or("state input missing bytes")?;
        let mode = em
            .get("mode")
            .and_then(JsonValue::as_int)
            .ok_or("state input missing mode")?;
        let mtime_ns = em
            .get("mtime_ns")
            .and_then(JsonValue::as_int)
            .ok_or("state input missing mtime_ns")?;
        let sha = em
            .get("sha256")
            .and_then(JsonValue::as_str)
            .ok_or("state input missing sha256")?;
        if b < 0 || mode < 0 || (mode & !0o777) != 0 || mtime_ns <= 0 || !is_hex64(sha) {
            return Err(format!("invalid state input metadata for '{name}'"));
        }
        out.insert(
            name.clone(),
            RecordedFile {
                bytes: b as u64,
                mode: mode as u32,
                mtime_ns,
                sha256: sha.to_string(),
            },
        );
    }
    Ok(out)
}

fn validate_generated_cargo_targets(
    state: &BTreeMap<String, JsonValue>,
    root: &Path,
    inputs: &BTreeMap<String, RecordedFile>,
    canonical_manifests: &BTreeSet<String>,
) -> Result<BTreeSet<String>, String> {
    let mut result = BTreeSet::new();
    let Some(records_val) = state.get("generated_cargo_targets") else {
        return Ok(result);
    };
    if records_val.is_null() {
        return Ok(result);
    }
    let Some(records) = records_val.as_object() else {
        return Err("unknown canonical Cargo output declaration".to_string());
    };
    for (manifest, rel_val) in records {
        if !canonical_manifests.contains(manifest) {
            return Err("unknown canonical Cargo output declaration".to_string());
        }
        let Some(relative) = rel_val.as_str() else {
            return Err("canonical Cargo output differs from its manifest".to_string());
        };
        let expected_rel = match Path::new(manifest).parent() {
            Some(p) if !p.as_os_str().is_empty() => path_to_posix(&p.join("target")),
            _ => "target".to_string(),
        };
        if relative != expected_rel {
            return Err("canonical Cargo output differs from its manifest".to_string());
        }
        let path = validate_cache_path(root, relative)?;
        let source = validate_cache_path(root, manifest)?;
        if !inputs.contains_key(manifest) || !source.is_file() {
            return Err("canonical Cargo manifest was not captured".to_string());
        }
        if let Ok(meta) = fs::symlink_metadata(&path)
            && (meta.file_type().is_symlink() || !meta.file_type().is_dir())
        {
            return Err("managed Cargo output must be a real directory".to_string());
        }
        let prefix = format!("{relative}/");
        if inputs
            .keys()
            .any(|name| name == relative || name.starts_with(&prefix))
        {
            return Err("canonical Cargo output contains a captured source input".to_string());
        }
        result.insert(relative.to_string());
    }
    Ok(result)
}

fn parse_string_list(val: Option<&JsonValue>, field: &str) -> Result<Vec<String>, String> {
    let arr = val
        .and_then(JsonValue::as_array)
        .ok_or_else(|| format!("state '{field}' must be an array"))?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let s = item
            .as_str()
            .ok_or_else(|| format!("state '{field}' entries must be strings"))?;
        out.push(s.to_string());
    }
    Ok(out)
}

fn stage_inner(
    state_val: &JsonValue,
    cache_in: &Path,
    max_bytes: u64,
    measure_only: bool,
    canonical_manifests: &BTreeSet<String>,
    cargo_roots: &[String],
    report: &mut BTreeMap<String, JsonValue>,
) -> Result<(), String> {
    let state = state_val
        .as_object()
        .ok_or("Cargo cache state must be a JSON object")?;
    let selection = state
        .get("selection")
        .and_then(JsonValue::as_str)
        .unwrap_or("all")
        .to_string();
    report.insert("selection".to_string(), JsonValue::Str(selection.clone()));
    if selection != "all" && selection != "libraries" {
        return Err("unknown Cargo cache selection".to_string());
    }

    let checkout_str = state
        .get("checkout")
        .and_then(JsonValue::as_str)
        .ok_or("state missing checkout")?;
    let target_str = state
        .get("target")
        .and_then(JsonValue::as_str)
        .ok_or("state missing target")?;
    let root = PathBuf::from(checkout_str);
    let target = PathBuf::from(target_str);
    let cache_abs = validate_cache_location(cache_in, &root, &target)?;

    let (all_files, _) = walk_tree(&target, &[], &BTreeSet::new())?;
    let (target_raw, target_unique, target_cats) = compute_sizes(&all_files);
    report.insert(
        "target_raw_bytes".to_string(),
        JsonValue::Int(i64::try_from(target_raw).unwrap_or(i64::MAX)),
    );
    report.insert(
        "target_unique_bytes".to_string(),
        JsonValue::Int(i64::try_from(target_unique).unwrap_or(i64::MAX)),
    );
    report.insert(
        "target_bytes_by_category".to_string(),
        u64_map_to_json(&target_cats),
    );

    let schema = state
        .get("schema_version")
        .and_then(JsonValue::as_int)
        .unwrap_or(-1);
    let complete = state
        .get("complete")
        .and_then(JsonValue::as_bool)
        .unwrap_or(false);
    if schema != CACHE_SCHEMA || !complete {
        let msg = state
            .get("error")
            .and_then(JsonValue::as_str)
            .unwrap_or("incomplete Cargo cache state");
        return Err(msg.to_string());
    }

    let inputs = parse_state_inputs(state.get("inputs"))?;
    let mut excluded_paths =
        validate_generated_cargo_targets(state, &root, &inputs, canonical_manifests)?;
    let mut explicit_excluded_dirs = BTreeSet::new();
    if let Some(ed_val) = state.get("excluded_dirs")
        && !ed_val.is_null()
    {
        for d in parse_string_list(Some(ed_val), "excluded_dirs")? {
            validate_cache_path(&root, &d)?;
            excluded_paths.insert(d.clone());
            explicit_excluded_dirs.insert(d);
        }
    }

    if !measure_only && snapshot_inputs(&root, &excluded_paths)? != inputs {
        return Err("source inputs changed since the build".to_string());
    }

    let state_files = parse_string_list(state.get("files"), "files")?;
    let state_dirs = parse_string_list(state.get("directories"), "directories")?;
    let local_packages = state
        .get("packages")
        .and_then(JsonValue::as_object)
        .map_or(0, BTreeMap::len);

    let mut selected_files: BTreeSet<String> = state_files.into_iter().collect();
    let mut dirs_meta = BTreeMap::new();
    for dir_name in &state_dirs {
        let dp = validate_cache_path(&target, dir_name)?;
        if !dp.is_dir() {
            return Err(format!("missing Cargo unit directory: {dir_name}"));
        }
        let dm = fs::symlink_metadata(&dp)
            .map_err(|e| format!("cannot stat '{}': {e}", dp.display()))?;
        dirs_meta.insert(
            dir_name.clone(),
            DirMeta {
                mode: dm.permissions().mode() & 0o777,
                mtime_ns: metadata_mtime_ns(&dm),
            },
        );
        let (sub_files, sub_dirs) = walk_tree(&dp, &[], &BTreeSet::new())?;
        for sf in sub_files.keys() {
            selected_files.insert(format!("{dir_name}/{sf}"));
        }
        for (sd, sm) in sub_dirs {
            dirs_meta.insert(
                format!("{dir_name}/{sd}"),
                DirMeta {
                    mode: sm.mode,
                    mtime_ns: sm.mtime_ns,
                },
            );
        }
    }

    let mut sel_file_metas = BTreeMap::new();
    for name in &selected_files {
        let fm = all_files
            .get(name)
            .cloned()
            .ok_or_else(|| format!("missing selected Cargo output: {name}"))?;
        sel_file_metas.insert(name.clone(), fm);
    }

    let (raw_bytes, unique_bytes, by_cat) = compute_sizes(&sel_file_metas);
    let eligible = raw_bytes > 0 && raw_bytes <= max_bytes;
    report.insert(
        "raw_bytes".to_string(),
        JsonValue::Int(i64::try_from(raw_bytes).unwrap_or(i64::MAX)),
    );
    report.insert(
        "unique_bytes".to_string(),
        JsonValue::Int(i64::try_from(unique_bytes).unwrap_or(i64::MAX)),
    );
    report.insert("bytes_by_category".to_string(), u64_map_to_json(&by_cat));
    report.insert(
        "local_packages".to_string(),
        JsonValue::Int(local_packages as i64),
    );
    report.insert(
        "cargo_unit_directories".to_string(),
        JsonValue::Int(state_dirs.len() as i64),
    );
    report.insert(
        "file_count".to_string(),
        JsonValue::Int(selected_files.len() as i64),
    );
    report.insert("eligible".to_string(), JsonValue::Bool(eligible));

    if measure_only {
        return Ok(());
    }
    if !eligible {
        report.insert(
            "reason".to_string(),
            JsonValue::Str("workspace selection exceeds budget or is empty".to_string()),
        );
        return Ok(());
    }

    let root_str = path_to_posix(&root);
    let sel_entries: Vec<(&String, &FileMeta)> = sel_file_metas.iter().collect();
    let jobs = if sel_entries.len() >= 4 { None } else { Some(1) };
    let hashed = parallel_map_try(&sel_entries, jobs, |(name, fm)| {
        let fp = validate_cache_path(&target, name)?;
        if !cargo_roots.is_empty()
            && name.ends_with(".d")
            && let Ok(text) = fs::read_to_string(&fp)
        {
            let _ = validate_and_rewrite_dep_info(&text, &root_str, &root_str, cargo_roots)?;
        }
        let sha = file_sha256_hex(&fp)?;
        Ok((
            (*name).clone(),
            RecordedFile {
                bytes: fm.bytes,
                mode: fm.mode,
                mtime_ns: fm.mtime_ns,
                sha256: sha,
            },
            (fm.dev, fm.ino),
        ))
    })?;

    let now_ns = now_epoch_ns();
    for (_, rf, _) in &hashed {
        if rf.mtime_ns >= now_ns {
            return Err("future cache timestamp".to_string());
        }
    }
    for dm in dirs_meta.values() {
        if dm.mtime_ns >= now_ns {
            return Err("future cache timestamp".to_string());
        }
    }
    for im in inputs.values() {
        if im.mtime_ns >= now_ns {
            return Err("future cache timestamp".to_string());
        }
    }

    let mut rec_files = BTreeMap::new();
    let mut inodes_src = BTreeMap::new();
    for (name, rec, ino) in hashed {
        rec_files.insert(name.clone(), rec);
        inodes_src.insert(name, ino);
    }

    let stage_dir = create_sibling_temp_dir(&cache_abs, "stage")?;
    let stage_res = (|| -> Result<(), String> {
        copy_cache_tree(
            &target,
            &stage_dir.join("target"),
            &rec_files,
            &dirs_meta,
            false,
            &inodes_src,
        )?;

        let refreshed_excluded = {
            let mut ex =
                validate_generated_cargo_targets(state, &root, &inputs, canonical_manifests)?;
            ex.extend(explicit_excluded_dirs.iter().cloned());
            ex
        };
        if snapshot_inputs(&root, &refreshed_excluded)? != inputs {
            return Err("source inputs changed while staging".to_string());
        }

        let mut manifest = BTreeMap::new();
        manifest.insert("schema_version".to_string(), JsonValue::Int(CACHE_SCHEMA));
        manifest.insert(
            "checkout".to_string(),
            JsonValue::Str(checkout_str.to_string()),
        );
        manifest.insert("target".to_string(), JsonValue::Str(target_str.to_string()));
        manifest.insert("inputs".to_string(), recorded_files_to_json(&inputs));
        manifest.insert("files".to_string(), recorded_files_to_json(&rec_files));
        manifest.insert("directories".to_string(), dirs_to_json(&dirs_meta));
        manifest.insert(
            "input_owners".to_string(),
            state
                .get("input_owners")
                .cloned()
                .unwrap_or(JsonValue::Null),
        );
        if !explicit_excluded_dirs.is_empty() {
            manifest.insert(
                "excluded_dirs".to_string(),
                JsonValue::Array(
                    explicit_excluded_dirs
                        .iter()
                        .cloned()
                        .map(JsonValue::Str)
                        .collect(),
                ),
            );
        }

        let manifest_bytes = format!("{}\n", to_python_sorted_json(&JsonValue::Object(manifest)));
        let mut mf = File::create(stage_dir.join("manifest.json"))
            .map_err(|e| format!("cannot write manifest.json: {e}"))?;
        mf.write_all(manifest_bytes.as_bytes())
            .and_then(|()| mf.flush())
            .map_err(|e| format!("cannot write manifest.json: {e}"))?;

        atomic_swap_staged_dir(&stage_dir, &cache_abs)
    })();

    if let Err(err) = stage_res {
        let _ = fs::remove_dir_all(&stage_dir);
        return Err(err);
    }

    report.insert("save".to_string(), JsonValue::Bool(true));
    Ok(())
}
