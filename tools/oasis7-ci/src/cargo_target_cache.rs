//! Cargo `target/` fingerprint cache recording (`target-record`) and shared
//! dep-info / SHA-256 / path-validation utilities for `target-restore` and `target-stage`.
//!
//! Implements schema-v2 JSON/directory compatibility with strict symlink,
//! traversal, source-input mutation checks, multi-core hashing, and sibling
//! temp-dir atomic swaps using `std` only (`R1`, `R2`).

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::cache_archive::cargo_target_restore::validate_and_rewrite_dep_info;
use crate::json_lite::{JsonValue, parse_json_strict};
use crate::toml_lite::{TomlValue, parse_toml};
use crate::workspace_cache::to_python_sorted_json;

pub const CACHE_SCHEMA: i64 = 2;
pub const DEFAULT_TARGET_CACHE_MAX_BYTES: u64 = 8 * 1024 * 1024 * 1024;
pub const CACHE_LIBRARY_KINDS: &[&str] =
    &["lib", "rlib", "dylib", "cdylib", "staticlib", "proc-macro"];

pub use crate::cargo_target_fs::*;

struct UnhashedLib {
    package: String,
    name: String,
    profile: String,
    filenames: Vec<String>,
    features: Vec<String>,
}

struct RecordState {
    root: PathBuf,
    target: PathBuf,
    selection: String,
    excluded_dirs: BTreeSet<String>,
    inputs: BTreeMap<String, RecordedFile>,
    packages: BTreeMap<String, String>,
    input_owners: BTreeMap<String, Vec<String>>,
    files: BTreeSet<String>,
    dirs: BTreeSet<String>,
    unhashed: BTreeMap<String, UnhashedLib>,
}

impl RecordState {
    fn new(root: &Path, selection: &str, excluded_dirs: BTreeSet<String>) -> Result<Self, String> {
        if selection != "all" && selection != "libraries" {
            return Err(format!("unknown Cargo cache selection: {selection}"));
        }
        let resolved_root = root
            .canonicalize()
            .map_err(|e| format!("cannot resolve root '{}': {e}", root.display()))?;
        for ed in &excluded_dirs {
            validate_cache_path(&resolved_root, ed)?;
            let first = ed.split('/').next().unwrap_or("");
            if ed.is_empty() || ed == "." || first == ".git" || first == "target" {
                return Err(format!("invalid --exclude-dir path: {ed}"));
            }
        }
        let target_raw = resolved_root.join("target");
        let resolved_target = target_raw
            .canonicalize()
            .unwrap_or_else(|_| normalize_abs_path(&target_raw));
        let inputs = snapshot_inputs(&resolved_root, &excluded_dirs)?;
        Ok(Self {
            root: resolved_root,
            target: resolved_target,
            selection: selection.to_string(),
            excluded_dirs,
            inputs,
            packages: BTreeMap::new(),
            input_owners: BTreeMap::new(),
            files: BTreeSet::new(),
            dirs: BTreeSet::new(),
            unhashed: BTreeMap::new(),
        })
    }

    fn record_message(&mut self, msg: &JsonValue) -> Result<(), String> {
        let obj = msg
            .as_object()
            .ok_or("Cargo message must be a JSON object")?;
        let reason = obj.get("reason").and_then(JsonValue::as_str).unwrap_or("");
        if reason == "compiler-artifact" {
            let manifest_raw = obj
                .get("manifest_path")
                .and_then(JsonValue::as_str)
                .ok_or("compiler-artifact missing manifest_path")?;
            let manifest_p = Path::new(manifest_raw);
            let Ok(manifest_rel) = manifest_p.strip_prefix(&self.root) else {
                return Ok(());
            };
            let manifest_name = path_to_posix(manifest_rel);
            let manifest_abs = validate_cache_path(&self.root, &manifest_name)?;
            let target_obj = obj
                .get("target")
                .and_then(JsonValue::as_object)
                .ok_or("compiler-artifact missing target")?;
            let kinds: Vec<String> = target_obj
                .get("kind")
                .and_then(JsonValue::as_array)
                .ok_or("compiler-artifact missing target.kind")?
                .iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect();
            let owners = self.input_owners.entry(manifest_name.clone()).or_default();
            if kinds
                .iter()
                .any(|k| k == "custom-build" || k == "proc-macro")
                && let Some(src_raw) = target_obj.get("src_path").and_then(JsonValue::as_str)
                && let Ok(src_rel) = Path::new(src_raw).strip_prefix(&self.root)
            {
                let src_name = path_to_posix(src_rel);
                validate_cache_path(&self.root, &src_name)?;
                if !owners.contains(&src_name) {
                    owners.push(src_name);
                }
            }
            let profile_test = obj
                .get("profile")
                .and_then(JsonValue::as_object)
                .and_then(|p| p.get("test"))
                .and_then(JsonValue::as_bool)
                .unwrap_or(false);
            if self.selection == "libraries" {
                let is_build = kinds.iter().any(|k| k == "custom-build");
                let all_lib = !kinds.is_empty()
                    && kinds
                        .iter()
                        .all(|k| CACHE_LIBRARY_KINDS.contains(&k.as_str()));
                if !is_build && (profile_test || !all_lib) {
                    return Ok(());
                }
            }
            let manifest_text = fs::read_to_string(&manifest_abs)
                .map_err(|e| format!("cannot read manifest '{}': {e}", manifest_abs.display()))?;
            let toml = parse_toml(&manifest_text)
                .map_err(|e| format!("invalid TOML '{}': {e}", manifest_abs.display()))?;
            let package = toml
                .get("package")
                .and_then(TomlValue::as_table)
                .and_then(|p| p.get("name"))
                .and_then(TomlValue::as_str)
                .ok_or("manifest missing [package].name")?
                .to_string();
            let package_id = obj
                .get("package_id")
                .and_then(JsonValue::as_str)
                .ok_or("compiler-artifact missing package_id")?
                .to_string();
            self.packages.insert(package_id, package.clone());
            let filenames_raw = obj
                .get("filenames")
                .and_then(JsonValue::as_array)
                .ok_or("compiler-artifact missing filenames")?;
            let mut filenames = Vec::with_capacity(filenames_raw.len());
            for v in filenames_raw {
                let s = v.as_str().ok_or("invalid filename in compiler-artifact")?;
                filenames.push(relative_to_target(&self.root, &self.target, s)?);
            }
            if filenames.is_empty() {
                return Err("local Cargo artifact has no files".to_string());
            }
            let target_name = target_obj
                .get("name")
                .and_then(JsonValue::as_str)
                .ok_or("compiler-artifact missing target.name")?
                .replace('-', "_");
            let (profile, unit_hash) = if kinds.iter().any(|k| k == "custom-build") {
                let dir_p = Path::new(&filenames[0])
                    .parent()
                    .ok_or("unsupported build-script layout")?;
                let dir_name = dir_p.file_name().and_then(|s| s.to_str()).unwrap_or("");
                let parent_name = dir_p
                    .parent()
                    .and_then(|p| p.file_name())
                    .and_then(|s| s.to_str())
                    .unwrap_or("");
                if parent_name != "build" {
                    return Err("unsupported build-script layout".to_string());
                }
                let uh = dir_name
                    .rsplit_once('-')
                    .map(|(_, h)| h.to_string())
                    .unwrap_or_default();
                let prof = path_to_posix(
                    dir_p
                        .parent()
                        .and_then(|p| p.parent())
                        .ok_or("unsupported build-script layout")?,
                );
                self.dirs.insert(path_to_posix(dir_p));
                (prof, uh)
            } else {
                let mut hashed: BTreeSet<(String, String)> = BTreeSet::new();
                for name in &filenames {
                    let p = Path::new(name);
                    let fname = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
                    let parent = p.parent();
                    let parent_name = parent
                        .and_then(|pp| pp.file_name())
                        .and_then(|s| s.to_str())
                        .unwrap_or("");
                    if parent_name == "deps"
                        && let Some(uh) = match_unit_hash_suffix(fname, &target_name)
                    {
                        let prof = parent
                            .and_then(|pp| pp.parent())
                            .map(path_to_posix)
                            .unwrap_or_default();
                        hashed.insert((prof, uh));
                    }
                }
                if hashed.is_empty() {
                    let pub_path = self.target.join(&filenames[0]);
                    let pub_meta = fs::symlink_metadata(&pub_path).ok();
                    let prof = Path::new(&filenames[0])
                        .parent()
                        .map(path_to_posix)
                        .unwrap_or_default();
                    let deps_dir = self.target.join(&prof).join("deps");
                    let mut copies = Vec::new();
                    if let (Some(pm), Ok(entries)) = (pub_meta, fs::read_dir(&deps_dir)) {
                        let is_pub_bin = kinds == ["bin"]
                            && obj
                                .get("executable")
                                .and_then(JsonValue::as_str)
                                .and_then(|ex| {
                                    relative_to_target(&self.root, &self.target, ex).ok()
                                })
                                .as_deref()
                                == Some(filenames[0].as_str());
                        for ent in entries.flatten() {
                            let cname = ent.file_name().to_string_lossy().into_owned();
                            let Some(uh) = match_unit_hash_suffix(&cname, &target_name) else {
                                continue;
                            };
                            let cp = ent.path();
                            let Ok(cm) = fs::symlink_metadata(&cp) else {
                                continue;
                            };
                            if cm.file_type().is_symlink() || !cm.file_type().is_file() {
                                continue;
                            }
                            if cm.dev() == pm.dev() && cm.ino() == pm.ino() {
                                hashed.insert((prof.clone(), uh));
                            } else if is_pub_bin
                                && cname == format!("{target_name}-{uh}")
                                && cm.len() == pm.len()
                            {
                                let fp =
                                    format!("{prof}/.fingerprint/{package}-{uh}/bin-{target_name}");
                                if validate_cache_path(&self.target, &fp)
                                    .map(|p| p.is_file())
                                    .unwrap_or(false)
                                {
                                    copies.push((prof.clone(), uh, cp));
                                }
                            }
                        }
                    }
                    if hashed.is_empty() && !copies.is_empty() {
                        let pub_digest = file_sha256_hex(&pub_path)?;
                        for (pr, uh, cp) in copies {
                            if file_sha256_hex(&cp)? == pub_digest {
                                hashed.insert((pr, uh));
                            }
                        }
                    }
                }
                if hashed.is_empty()
                    && !profile_test
                    && kinds
                        .iter()
                        .all(|k| CACHE_LIBRARY_KINDS.contains(&k.as_str()))
                    && kinds.iter().any(|k| k == "dylib" || k == "cdylib")
                {
                    let prof = Path::new(&filenames[0])
                        .parent()
                        .map(|p| {
                            if p.file_name().and_then(|s| s.to_str()) == Some("deps") {
                                p.parent().map(path_to_posix).unwrap_or_default()
                            } else {
                                path_to_posix(p)
                            }
                        })
                        .unwrap_or_default();
                    let features: Vec<String> = obj
                        .get("features")
                        .and_then(JsonValue::as_array)
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|v| v.as_str().map(str::to_string))
                                .collect()
                        })
                        .unwrap_or_default();
                    self.unhashed.insert(
                        format!("{prof}/{target_name}"),
                        UnhashedLib {
                            package,
                            name: target_name,
                            profile: prof,
                            filenames,
                            features,
                        },
                    );
                    return Ok(());
                }
                if hashed.len() != 1 {
                    return Err(format!(
                        "cannot identify a unique local Cargo output unit: {package}/{target_name}"
                    ));
                }
                let (prof, uh) = hashed.into_iter().next().unwrap();
                let deps_dir = self.target.join(&prof).join("deps");
                if let Ok(entries) = fs::read_dir(&deps_dir) {
                    for ent in entries.flatten() {
                        let cname = ent.file_name().to_string_lossy().into_owned();
                        if match_unit_hash_suffix(&cname, &target_name).as_deref()
                            == Some(uh.as_str())
                        {
                            self.files.insert(format!("{prof}/deps/{cname}"));
                        }
                    }
                }
                for name in &filenames {
                    let p = Path::new(name);
                    if p.parent()
                        .and_then(|pp| pp.file_name())
                        .and_then(|s| s.to_str())
                        != Some("deps")
                    {
                        let dep_p = p.with_extension("d");
                        let dep_rel = path_to_posix(&dep_p);
                        if self.target.join(&dep_rel).is_file() {
                            self.files.insert(dep_rel);
                        }
                    }
                }
                (prof, uh)
            };
            if !is_hex16(&unit_hash) {
                return Err("unsupported Cargo unit hash".to_string());
            }
            for f in filenames {
                self.files.insert(f);
            }
            self.dirs
                .insert(format!("{profile}/.fingerprint/{package}-{unit_hash}"));
        } else if reason == "build-script-executed"
            && let Some(pkg_id) = obj.get("package_id").and_then(JsonValue::as_str)
            && let Some(package) = self.packages.get(pkg_id).cloned()
        {
            let out_dir = obj
                .get("out_dir")
                .and_then(JsonValue::as_str)
                .ok_or("build-script-executed missing out_dir")?;
            let rel = relative_to_target(&self.root, &self.target, out_dir)?;
            let dir_p = Path::new(&rel)
                .parent()
                .ok_or("unsupported build-script output layout")?;
            let dir_name = dir_p.file_name().and_then(|s| s.to_str()).unwrap_or("");
            let parent_name = dir_p
                .parent()
                .and_then(|p| p.file_name())
                .and_then(|s| s.to_str())
                .unwrap_or("");
            let Some((stem, uh)) = dir_name.rsplit_once('-') else {
                return Err("unsupported build-script output layout".to_string());
            };
            if parent_name != "build" || stem != package || !is_hex16(uh) {
                return Err("unsupported build-script output layout".to_string());
            }
            let prof = path_to_posix(dir_p.parent().and_then(|p| p.parent()).unwrap());
            self.dirs.insert(path_to_posix(dir_p));
            self.dirs.insert(format!("{prof}/.fingerprint/{dir_name}"));
        }
        Ok(())
    }

    fn finish_unhashed(&mut self) -> Result<(), String> {
        let entries: Vec<UnhashedLib> = std::mem::take(&mut self.unhashed).into_values().collect();
        for entry in entries {
            let fp_root =
                validate_cache_path(&self.target, &format!("{}/.fingerprint", entry.profile))?;
            let deps_root = validate_cache_path(&self.target, &format!("{}/deps", entry.profile))?;
            let marker = format!("lib-{}", entry.name);
            let mut candidates = Vec::new();
            for ent in
                fs::read_dir(&fp_root).map_err(|e| format!("cannot read fingerprint dir: {e}"))?
            {
                let ent = ent.map_err(|e| format!("fingerprint entry error: {e}"))?;
                let cname = ent.file_name().to_string_lossy().into_owned();
                let Some((stem, uh)) = cname.rsplit_once('-') else {
                    continue;
                };
                if stem != entry.package || !is_hex16(uh) {
                    continue;
                }
                let rel = format!("{}/.fingerprint/{cname}", entry.profile);
                let cp = validate_cache_path(&self.target, &rel)?;
                if !cp.is_dir() || !cp.join(&marker).exists() {
                    continue;
                }
                let has_hashed = fs::read_dir(&deps_root)
                    .map(|rd| {
                        rd.flatten().any(|de| {
                            let dn = de.file_name().to_string_lossy().into_owned();
                            match_unit_hash_suffix(&dn, &entry.name).as_deref() == Some(uh)
                        })
                    })
                    .unwrap_or(false);
                if !has_hashed {
                    candidates.push(rel);
                }
            }
            if candidates.len() != 1 {
                return Err(format!(
                    "cannot identify a unique unhashed Cargo library unit: {}/{}",
                    entry.package, entry.name
                ));
            }
            let dir_rel = candidates.pop().unwrap();
            for suffix in [
                marker.clone(),
                format!("{marker}.json"),
                format!("dep-{marker}"),
                "invoked.timestamp".to_string(),
            ] {
                let p = validate_cache_path(&self.target, &format!("{dir_rel}/{suffix}"))?;
                if !p.is_file() {
                    return Err(format!(
                        "incomplete unhashed Cargo library fingerprint: {}/{}",
                        entry.package, entry.name
                    ));
                }
            }
            let meta_text = fs::read_to_string(validate_cache_path(
                &self.target,
                &format!("{dir_rel}/{marker}.json"),
            )?)
            .map_err(|e| format!("cannot read fingerprint json: {e}"))?;
            let meta_json = parse_json_strict(&meta_text)?;
            let feats_str = meta_json
                .as_object()
                .and_then(|o| o.get("features"))
                .and_then(JsonValue::as_str)
                .ok_or("unhashed Cargo library features missing")?;
            let feats_val = parse_json_strict(feats_str)?;
            let parsed_feats: Vec<String> = feats_val
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            if parsed_feats != entry.features {
                return Err(format!(
                    "unhashed Cargo library features changed: {}/{}",
                    entry.package, entry.name
                ));
            }
            for fname in entry.filenames {
                let out_p = validate_cache_path(&self.target, &fname)?;
                if !out_p.is_file() {
                    return Err(format!("missing unhashed Cargo library output: {fname}"));
                }
                self.files.insert(fname.clone());
                let out_name = Path::new(&fname)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .ok_or_else(|| format!("invalid unhashed Cargo library output: {fname}"))?;
                let concrete = format!("{}/deps/{out_name}", entry.profile);
                if fname != concrete {
                    let concrete_p = validate_cache_path(&self.target, &concrete)?;
                    if !concrete_p.is_file() {
                        return Err(format!("unbound unhashed Cargo library output: {fname}"));
                    }
                    let out_m = fs::symlink_metadata(&out_p)
                        .map_err(|e| format!("cannot stat '{fname}': {e}"))?;
                    let conc_m = fs::symlink_metadata(&concrete_p)
                        .map_err(|e| format!("cannot stat '{concrete}': {e}"))?;
                    if conc_m.file_type().is_symlink()
                        || out_m.dev() != conc_m.dev()
                        || out_m.ino() != conc_m.ino()
                    {
                        return Err(format!("unbound unhashed Cargo library output: {fname}"));
                    }
                    self.files.insert(concrete);
                }
                let pub_dep = Path::new(&fname).with_extension("d");
                let pub_dep_rel = path_to_posix(&pub_dep);
                if self.target.join(&pub_dep_rel).is_file() {
                    self.files.insert(pub_dep_rel);
                }
            }
            let dep_info = format!("{}/deps/{}.d", entry.profile, entry.name);
            if !validate_cache_path(&self.target, &dep_info)?.is_file() {
                return Err(format!(
                    "missing unhashed Cargo library dep-info: {}/{}",
                    entry.package, entry.name
                ));
            }
            self.files.insert(dep_info);
            self.dirs.insert(dir_rel);
        }
        Ok(())
    }
}

pub fn recorded_files_to_json(map: &BTreeMap<String, RecordedFile>) -> JsonValue {
    let mut obj = BTreeMap::new();
    for (k, v) in map {
        let mut em = BTreeMap::new();
        em.insert(
            "bytes".to_string(),
            JsonValue::Int(i64::try_from(v.bytes).unwrap_or(i64::MAX)),
        );
        em.insert("mode".to_string(), JsonValue::Int(i64::from(v.mode)));
        em.insert("mtime_ns".to_string(), JsonValue::Int(v.mtime_ns));
        em.insert("sha256".to_string(), JsonValue::Str(v.sha256.clone()));
        obj.insert(k.clone(), JsonValue::Object(em));
    }
    JsonValue::Object(obj)
}

pub fn dirs_to_json(map: &BTreeMap<String, DirMeta>) -> JsonValue {
    let mut obj = BTreeMap::new();
    for (k, v) in map {
        let mut dm = BTreeMap::new();
        dm.insert("mode".to_string(), JsonValue::Int(i64::from(v.mode)));
        dm.insert("mtime_ns".to_string(), JsonValue::Int(v.mtime_ns));
        obj.insert(k.clone(), JsonValue::Object(dm));
    }
    JsonValue::Object(obj)
}

pub fn run_target_record(args: &[String]) -> Result<(), String> {
    let started = Instant::now();
    let mut root_dir: Option<PathBuf> = None;
    let mut cache_dir: Option<PathBuf> = None;
    let mut messages_path: Option<PathBuf> = None;
    let mut selection = "all".to_string();
    let mut max_bytes = DEFAULT_TARGET_CACHE_MAX_BYTES;
    let mut cargo_roots: Vec<String> = Vec::new();
    let mut excluded_dirs: BTreeSet<String> = BTreeSet::new();
    let mut measure_only = false;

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
            "--messages" => messages_path = Some(PathBuf::from(next_val(&mut i, flag)?)),
            "--selection" => selection = next_val(&mut i, flag)?,
            "--cargo-root" => cargo_roots.push(next_val(&mut i, flag)?),
            "--exclude-dir" => {
                excluded_dirs.insert(next_val(&mut i, flag)?);
            }
            "--max-bytes" => {
                max_bytes = next_val(&mut i, flag)?
                    .parse::<u64>()
                    .map_err(|_| "invalid --max-bytes integer".to_string())?;
            }
            "--measure-only" => measure_only = true,
            other => return Err(format!("unknown argument '{other}' for target-record")),
        }
        i += 1;
    }
    let root = root_dir.ok_or("--root <dir> is required")?;
    let cache = cache_dir.ok_or("--cache <dir> is required")?;

    let mut state = RecordState::new(&root, &selection, excluded_dirs)?;
    let reader: Box<dyn BufRead> = if let Some(mp) = messages_path {
        let f =
            File::open(&mp).map_err(|e| format!("cannot open messages '{}': {e}", mp.display()))?;
        Box::new(BufReader::new(f))
    } else {
        Box::new(BufReader::new(std::io::stdin()))
    };
    for line in reader.lines() {
        let line = line.map_err(|e| format!("failed reading messages: {e}"))?;
        let trimmed = line.trim();
        if !trimmed.starts_with('{') {
            continue;
        }
        let msg = parse_json_strict(trimmed)?;
        state.record_message(&msg)?;
    }

    if snapshot_inputs(&state.root, &state.excluded_dirs)? != state.inputs {
        return Err("source inputs changed during the build".to_string());
    }
    state.finish_unhashed()?;

    let cache_abs = validate_cache_location(&cache, &state.root, &state.target)?;
    let (all_files, _) = walk_tree(&state.target, &[], &BTreeSet::new())?;
    let (target_raw, target_unique, target_cats) = compute_sizes(&all_files);

    let mut selected_files = state.files.clone();
    let mut dirs_meta = BTreeMap::new();
    for dir_name in &state.dirs {
        let dp = validate_cache_path(&state.target, dir_name)?;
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

    let mut report = BTreeMap::new();
    report.insert(
        "selection".to_string(),
        JsonValue::Str(state.selection.clone()),
    );
    report.insert(
        "max_bytes".to_string(),
        JsonValue::Int(i64::try_from(max_bytes).unwrap_or(i64::MAX)),
    );
    report.insert("measure_only".to_string(), JsonValue::Bool(measure_only));
    report.insert(
        "raw_bytes".to_string(),
        JsonValue::Int(i64::try_from(raw_bytes).unwrap_or(i64::MAX)),
    );
    report.insert(
        "unique_bytes".to_string(),
        JsonValue::Int(i64::try_from(unique_bytes).unwrap_or(i64::MAX)),
    );
    report.insert(
        "target_raw_bytes".to_string(),
        JsonValue::Int(i64::try_from(target_raw).unwrap_or(i64::MAX)),
    );
    report.insert(
        "target_unique_bytes".to_string(),
        JsonValue::Int(i64::try_from(target_unique).unwrap_or(i64::MAX)),
    );
    report.insert(
        "local_packages".to_string(),
        JsonValue::Int(state.packages.len() as i64),
    );
    report.insert(
        "cargo_unit_directories".to_string(),
        JsonValue::Int(state.dirs.len() as i64),
    );
    report.insert(
        "file_count".to_string(),
        JsonValue::Int(selected_files.len() as i64),
    );
    report.insert("eligible".to_string(), JsonValue::Bool(eligible));
    report.insert("bytes_by_category".to_string(), u64_map_to_json(&by_cat));
    report.insert(
        "target_bytes_by_category".to_string(),
        u64_map_to_json(&target_cats),
    );

    if measure_only {
        report.insert("save".to_string(), JsonValue::Bool(false));
        report.insert("elapsed_seconds".to_string(), elapsed_json(&started));
        println!("{}", JsonValue::Object(report).to_compact_json());
        return Ok(());
    }
    if !eligible {
        report.insert("save".to_string(), JsonValue::Bool(false));
        report.insert(
            "reason".to_string(),
            JsonValue::Str("workspace selection exceeds budget or is empty".to_string()),
        );
        report.insert("elapsed_seconds".to_string(), elapsed_json(&started));
        println!("{}", JsonValue::Object(report).to_compact_json());
        return Ok(());
    }

    let root_str = path_to_posix(&state.root);
    let now_ns = now_epoch_ns();
    for fm in sel_file_metas.values() {
        if fm.mtime_ns >= now_ns {
            return Err("future cache timestamp".to_string());
        }
    }
    for dm in dirs_meta.values() {
        if dm.mtime_ns >= now_ns {
            return Err("future cache timestamp".to_string());
        }
    }
    for im in state.inputs.values() {
        if im.mtime_ns >= now_ns {
            return Err("future cache timestamp".to_string());
        }
    }

    let sel_entries: Vec<(&String, &FileMeta)> = sel_file_metas.iter().collect();
    let jobs = if sel_entries.len() >= 4 { None } else { Some(1) };
    let hashed = parallel_map_try(&sel_entries, jobs, |(name, fm)| {
        let fp = validate_cache_path(&state.target, name)?;
        if !cargo_roots.is_empty()
            && name.ends_with(".d")
            && let Ok(text) = fs::read_to_string(&fp)
        {
            let _ = validate_and_rewrite_dep_info(&text, &root_str, &root_str, &cargo_roots)?;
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

    let mut rec_files = BTreeMap::new();
    let mut inodes_src = BTreeMap::new();
    for (name, rec, ino) in hashed {
        rec_files.insert(name.clone(), rec);
        inodes_src.insert(name, ino);
    }

    let stage_dir = create_sibling_temp_dir(&cache_abs, "record")?;
    let stage_res = (|| -> Result<(), String> {
        copy_cache_tree(
            &state.target,
            &stage_dir.join("target"),
            &rec_files,
            &dirs_meta,
            false,
            &inodes_src,
        )?;

        if snapshot_inputs(&state.root, &state.excluded_dirs)? != state.inputs {
            return Err("source inputs changed while staging".to_string());
        }

        let mut manifest = BTreeMap::new();
        manifest.insert("schema_version".to_string(), JsonValue::Int(CACHE_SCHEMA));
        manifest.insert("checkout".to_string(), JsonValue::Str(root_str));
        manifest.insert(
            "target".to_string(),
            JsonValue::Str(path_to_posix(&state.target)),
        );
        manifest.insert("inputs".to_string(), recorded_files_to_json(&state.inputs));
        manifest.insert("files".to_string(), recorded_files_to_json(&rec_files));
        manifest.insert("directories".to_string(), dirs_to_json(&dirs_meta));
        let mut owners_obj = BTreeMap::new();
        for (k, v) in &state.input_owners {
            owners_obj.insert(
                k.clone(),
                JsonValue::Array(v.iter().cloned().map(JsonValue::Str).collect()),
            );
        }
        manifest.insert("input_owners".to_string(), JsonValue::Object(owners_obj));
        if !state.excluded_dirs.is_empty() {
            manifest.insert(
                "excluded_dirs".to_string(),
                JsonValue::Array(
                    state
                        .excluded_dirs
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
    report.insert("elapsed_seconds".to_string(), elapsed_json(&started));
    println!("{}", JsonValue::Object(report).to_compact_json());
    Ok(())
}

pub(crate) fn u64_map_to_json(m: &BTreeMap<String, u64>) -> JsonValue {
    let mut obj = BTreeMap::new();
    for (k, v) in m {
        obj.insert(
            k.clone(),
            JsonValue::Int(i64::try_from(*v).unwrap_or(i64::MAX)),
        );
    }
    JsonValue::Object(obj)
}

pub fn elapsed_json(started: &Instant) -> JsonValue {
    let ms = started.elapsed().as_millis();
    let secs = (ms as f64) / 1000.0;
    JsonValue::NumberRaw(format!("{secs:.3}"))
}
