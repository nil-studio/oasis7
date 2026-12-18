//! Whole-unit bounded Cargo library cache state selection (`bounded-select`).
//!
//! Domain-neutral Rust implementation of whole-unit Cargo `.fingerprint`/`build` packing
//! under a staging byte ceiling without partial-unit corruption or broken inode aliases.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path};
use std::time::UNIX_EPOCH;

use crate::json_lite::JsonValue;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct FileIdentity {
    dev: u64,
    ino: u64,
}

#[derive(Debug, Clone, Copy)]
struct FileStat {
    size: i64,
    mtime_ns: i128,
    id: Option<FileIdentity>,
}

fn stat_non_symlink(path: &Path) -> Result<FileStat, String> {
    let meta =
        fs::symlink_metadata(path).map_err(|e| format!("cannot stat '{}': {e}", path.display()))?;
    if meta.file_type().is_symlink() {
        return Err(format!(
            "symlink forbidden in workspace cache target: {}",
            path.display()
        ));
    }
    let size = i64::try_from(meta.len()).map_err(|_| "file size overflow".to_string())?;
    let mtime_ns = match meta.modified() {
        Ok(st) => match st.duration_since(UNIX_EPOCH) {
            Ok(d) => i128::try_from(d.as_nanos()).unwrap_or(0),
            Err(_) => 0,
        },
        Err(_) => 0,
    };
    #[cfg(unix)]
    let id = {
        use std::os::unix::fs::MetadataExt as _;
        Some(FileIdentity {
            dev: meta.dev(),
            ino: meta.ino(),
        })
    };
    #[cfg(not(unix))]
    let id = None;
    Ok(FileStat { size, mtime_ns, id })
}

pub(crate) fn validate_cache_rel_path(rel: &str) -> Result<(), String> {
    if rel.is_empty() || rel.starts_with('/') || rel.contains('\\') || rel.contains('\0') {
        return Err(format!("unsafe workspace cache relative path: {rel}"));
    }
    for part in rel.split('/') {
        if part.is_empty() || part == "." || part == ".." {
            return Err(format!("unsafe workspace cache relative path: {rel}"));
        }
    }
    let p = Path::new(rel);
    for comp in p.components() {
        if !matches!(comp, Component::Normal(_)) {
            return Err(format!("unsafe workspace cache relative path: {rel}"));
        }
    }
    Ok(())
}

fn resolve_checked_cache_path(target: &Path, rel: &str) -> Result<std::path::PathBuf, String> {
    validate_cache_rel_path(rel)?;
    let mut cur = target.to_path_buf();
    let root_meta = fs::symlink_metadata(&cur)
        .map_err(|e| format!("cannot stat target root '{}': {e}", cur.display()))?;
    if root_meta.file_type().is_symlink() || !root_meta.is_dir() {
        return Err(format!(
            "target root must be a regular directory: {}",
            cur.display()
        ));
    }
    for part in rel.split('/') {
        cur.push(part);
        let meta = fs::symlink_metadata(&cur)
            .map_err(|e| format!("cannot stat cached entry '{}': {e}", cur.display()))?;
        if meta.file_type().is_symlink() {
            return Err(format!(
                "symlink forbidden in workspace cache target: {}",
                cur.display()
            ));
        }
    }
    Ok(cur)
}

fn walk_cache_directory(
    dir: &Path,
    prefix: &str,
    out: &mut BTreeMap<String, FileStat>,
) -> Result<(), String> {
    let entries =
        fs::read_dir(dir).map_err(|e| format!("cannot read directory '{}': {e}", dir.display()))?;
    let mut names = Vec::new();
    for ent in entries {
        let ent = ent.map_err(|e| format!("directory entry error in '{}': {e}", dir.display()))?;
        let name = ent
            .file_name()
            .into_string()
            .map_err(|_| format!("non-UTF8 filename in '{}'", dir.display()))?;
        names.push(name);
    }
    names.sort();
    for name in names {
        let child = dir.join(&name);
        let rel = format!("{prefix}/{name}");
        let meta = fs::symlink_metadata(&child)
            .map_err(|e| format!("cannot stat '{}': {e}", child.display()))?;
        if meta.file_type().is_symlink() {
            return Err(format!(
                "symlink forbidden in workspace cache directory: {}",
                child.display()
            ));
        }
        if meta.is_dir() {
            walk_cache_directory(&child, &rel, out)?;
        } else if meta.is_file() {
            out.insert(rel, stat_non_symlink(&child)?);
        } else {
            return Err(format!(
                "non-regular file forbidden in workspace cache directory: {}",
                child.display()
            ));
        }
    }
    Ok(())
}

fn is_hex16(s: &str) -> bool {
    s.len() == 16 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn extract_dir_unit_hash16(name: &str) -> Option<(&str, &str)> {
    let (stem, hash) = name.rsplit_once('-')?;
    if !stem.is_empty() && is_hex16(hash) {
        Some((stem, hash))
    } else {
        None
    }
}

/// Matches Python `re.fullmatch(r'.+-([0-9a-f]{16})(?:\..+)?', filename)` (greedy `.+` tries rightmost `-` first).
fn extract_file_unit_hash16(filename: &str) -> Option<&str> {
    let bytes = filename.as_bytes();
    for idx in (1..bytes.len()).rev() {
        if bytes[idx] == b'-' && idx + 17 <= bytes.len() {
            let cand = &filename[idx + 1..idx + 17];
            if !is_hex16(cand) {
                continue;
            }
            let rest = &filename[idx + 17..];
            if rest.is_empty() || (rest.starts_with('.') && rest.len() >= 2) {
                return Some(cand);
            }
        }
    }
    None
}

fn parent_posix(rel: &str) -> &str {
    match rel.rsplit_once('/') {
        Some((p, _)) => p,
        None => ".",
    }
}

fn basename(rel: &str) -> &str {
    match rel.rsplit_once('/') {
        Some((_, b)) => b,
        None => rel,
    }
}

fn with_suffix_d(rel: &str) -> String {
    let (dir, base) = match rel.rsplit_once('/') {
        Some((d, b)) => (Some(d), b),
        None => (None, rel),
    };
    let stem = match base.rsplit_once('.') {
        Some((s, _)) if !s.is_empty() => s,
        _ => base,
    };
    match dir {
        Some(d) => format!("{d}/{stem}.d"),
        None => format!("{stem}.d"),
    }
}

fn has_dot_d_suffix(rel: &str) -> bool {
    let base = basename(rel);
    matches!(base.rsplit_once('.'), Some((s, "d")) if !s.is_empty())
}

fn is_under_dir(rel: &str, dir: &str) -> bool {
    rel == dir
        || (rel.len() > dir.len() && rel.starts_with(dir) && rel.as_bytes()[dir.len()] == b'/')
}

pub fn evaluate_bounded_library_state(
    state_val: &JsonValue,
    maximum: i64,
    expected_cache_schema: i64,
) -> Result<(JsonValue, BTreeMap<String, JsonValue>), String> {
    let state = state_val
        .as_object()
        .ok_or("workspace state must be a JSON object")?;
    if state.get("schema_version").and_then(JsonValue::as_int) != Some(expected_cache_schema)
        || state.get("complete").and_then(JsonValue::as_bool) != Some(true)
        || state.get("selection").and_then(JsonValue::as_str) != Some("libraries")
        || maximum <= 0
    {
        return Err(
            "bounded selection requires a complete library state and positive budget".to_string(),
        );
    }
    let target_str = state
        .get("target")
        .and_then(JsonValue::as_str)
        .ok_or("workspace state missing target path")?;
    let target = Path::new(target_str);

    let files_arr = state
        .get("files")
        .and_then(JsonValue::as_array)
        .ok_or("workspace state missing files array")?;
    let dirs_arr = state
        .get("directories")
        .and_then(JsonValue::as_array)
        .ok_or("workspace state missing directories array")?;

    let mut files = BTreeSet::new();
    for item in files_arr {
        let s = item
            .as_str()
            .ok_or("workspace state files entries must be strings")?;
        files.insert(s.to_string());
    }
    let mut directories = BTreeSet::new();
    for item in dirs_arr {
        let s = item
            .as_str()
            .ok_or("workspace state directories entries must be strings")?;
        directories.insert(s.to_string());
    }

    let mut fingerprints: BTreeMap<(String, String), String> = BTreeMap::new();
    let mut builds: BTreeSet<String> = BTreeSet::new();
    for name in &directories {
        resolve_checked_cache_path(target, name)?;
        let parent = parent_posix(name);
        let parent_leaf = basename(parent);
        let dir_leaf = basename(name);
        let Some((_, hash16)) = extract_dir_unit_hash16(dir_leaf) else {
            return Err(format!("unsupported bounded Cargo unit directory: {name}"));
        };
        if parent_leaf != ".fingerprint" && parent_leaf != "build" {
            return Err(format!("unsupported bounded Cargo unit directory: {name}"));
        }
        let unit_profile = parent_posix(parent).to_string();
        let unit = (unit_profile, hash16.to_string());
        if parent_leaf == "build" {
            builds.insert(name.clone());
        } else if let std::collections::btree_map::Entry::Vacant(e) = fingerprints.entry(unit) {
            e.insert(name.clone());
        } else {
            return Err(format!("ambiguous bounded Cargo unit hash: {name}"));
        }
    }

    let fp_values: BTreeSet<String> = fingerprints.values().cloned().collect();
    let has_baseline = state.contains_key("ordinary_baseline_units");
    let mut baseline: BTreeSet<String> = BTreeSet::new();
    if let Some(bl_val) = state.get("ordinary_baseline_units") {
        let bl_arr = bl_val
            .as_array()
            .ok_or("ordinary baseline must name unique recorded Cargo fingerprints")?;
        for item in bl_arr {
            let Some(s) = item.as_str() else {
                return Err(
                    "ordinary baseline must name unique recorded Cargo fingerprints".to_string(),
                );
            };
            if !fp_values.contains(s) || !baseline.insert(s.to_string()) {
                return Err(
                    "ordinary baseline must name unique recorded Cargo fingerprints".to_string(),
                );
            }
        }
    }

    let mut unhashed: BTreeSet<String> = BTreeSet::new();
    let mut pinned_packages: BTreeSet<(String, String)> = BTreeSet::new();
    if let Some(uh_obj) = state
        .get("unhashed_libraries")
        .and_then(JsonValue::as_object)
    {
        for entry_val in uh_obj.values() {
            let entry = entry_val
                .as_object()
                .ok_or("unhashed_libraries entry must be an object")?;
            let profile = entry
                .get("profile")
                .and_then(JsonValue::as_str)
                .ok_or("unhashed_libraries entry missing profile")?
                .trim_end_matches('/');
            let pkg = entry
                .get("package")
                .and_then(JsonValue::as_str)
                .ok_or("unhashed_libraries entry missing package")?;
            let lib_name = entry
                .get("name")
                .and_then(JsonValue::as_str)
                .ok_or("unhashed_libraries entry missing name")?;
            pinned_packages.insert((profile.to_string(), pkg.to_string()));
            if let Some(fnames) = entry.get("filenames").and_then(JsonValue::as_array) {
                for fn_val in fnames {
                    let fname = fn_val
                        .as_str()
                        .ok_or("unhashed_libraries filename must be a string")?;
                    unhashed.insert(fname.to_string());
                    unhashed.insert(format!("{profile}/deps/{}", basename(fname)));
                    if basename(parent_posix(fname)) != "deps" {
                        unhashed.insert(with_suffix_d(fname));
                    }
                }
            }
            unhashed.insert(format!("{profile}/deps/{lib_name}.d"));
        }
    }

    #[derive(Default)]
    struct UnitGroup {
        files: BTreeSet<String>,
        directories: BTreeSet<String>,
        bytes: i64,
        stamp: i128,
    }

    let mut groups: BTreeMap<String, UnitGroup> = BTreeMap::new();
    for fp_name in &fp_values {
        let mut dirs = BTreeSet::new();
        dirs.insert(fp_name.clone());
        groups.insert(
            fp_name.clone(),
            UnitGroup {
                files: BTreeSet::new(),
                directories: dirs,
                bytes: 0,
                stamp: 0,
            },
        );
    }

    let build_units: BTreeSet<(String, String)> = builds
        .iter()
        .map(|b| {
            (
                parent_posix(parent_posix(b)).to_string(),
                basename(b).to_string(),
            )
        })
        .collect();
    let mut pinned: BTreeSet<String> = BTreeSet::new();
    for ((unit_profile, _), fp_name) in &fingerprints {
        let fp_leaf = basename(fp_name);
        let pkg = fp_leaf.rsplit_once('-').map_or(fp_leaf, |(s, _)| s);
        if pinned_packages.contains(&(unit_profile.clone(), pkg.to_string()))
            || build_units.contains(&(unit_profile.clone(), fp_leaf.to_string()))
        {
            pinned.insert(fp_name.clone());
        }
    }

    let mut file_stats: BTreeMap<String, FileStat> = BTreeMap::new();
    let mut recorded_inodes: BTreeMap<(String, FileIdentity), BTreeSet<String>> = BTreeMap::new();
    for name in &files {
        let full = resolve_checked_cache_path(target, name)?;
        let st = stat_non_symlink(&full)?;
        file_stats.insert(name.clone(), st);
        let parent = parent_posix(name);
        if basename(parent) == "deps"
            && let Some(h16) = extract_file_unit_hash16(basename(name))
        {
            let unit = (parent_posix(parent).to_string(), h16.to_string());
            if let (Some(fp_owner), Some(fid)) = (fingerprints.get(&unit), st.id) {
                recorded_inodes
                    .entry((unit.0, fid))
                    .or_default()
                    .insert(fp_owner.clone());
            }
        }
    }

    let mut public_owners: BTreeMap<String, String> = BTreeMap::new();
    for name in &files {
        let parent = parent_posix(name);
        if basename(parent) == "deps" || has_dot_d_suffix(name) || unhashed.contains(name) {
            continue;
        }
        let st = file_stats[name];
        if let Some(fid) = st.id
            && let Some(owners) = recorded_inodes.get(&(parent.to_string(), fid))
        {
            if owners.len() > 1 {
                return Err(format!("ambiguous bounded public Cargo output: {name}"));
            }
            if let Some(owner) = owners.iter().next() {
                public_owners.insert(name.clone(), owner.clone());
                let dep_info = with_suffix_d(name);
                if files.contains(&dep_info) {
                    if let Some(prev) = public_owners.get(&dep_info) {
                        if prev != owner {
                            return Err(format!(
                                "ambiguous bounded public Cargo dep-info: {dep_info}"
                            ));
                        }
                    } else {
                        public_owners.insert(dep_info, owner.clone());
                    }
                }
            }
        }
    }

    let mut support = UnitGroup {
        files: BTreeSet::new(),
        directories: builds.clone(),
        bytes: 0,
        stamp: 0,
    };
    for name in &files {
        if builds.iter().any(|b| is_under_dir(name, b)) || unhashed.contains(name) {
            support.files.insert(name.clone());
            continue;
        }
        if let Some(owner) = public_owners.get(name) {
            groups.get_mut(owner).unwrap().files.insert(name.clone());
            continue;
        }
        let parent = parent_posix(name);
        let unit = extract_file_unit_hash16(basename(name))
            .map(|h| (parent_posix(parent).to_string(), h.to_string()));
        let Some(fp_owner) = unit.as_ref().and_then(|u| fingerprints.get(u)) else {
            return Err(format!("unbound bounded Cargo output: {name}"));
        };
        if basename(parent) != "deps" {
            return Err(format!("unbound bounded Cargo output: {name}"));
        }
        groups.get_mut(fp_owner).unwrap().files.insert(name.clone());
    }

    if groups
        .iter()
        .any(|(name, grp)| grp.files.is_empty() && !pinned.contains(name))
    {
        return Err("bounded Cargo fingerprint has no recorded output".to_string());
    }
    groups.insert("support".to_string(), support);
    pinned.insert("support".to_string());

    let mut all_inodes: BTreeMap<FileIdentity, BTreeSet<String>> = BTreeMap::new();
    for (gname, grp) in &mut groups {
        let mut selected: BTreeMap<String, FileStat> = BTreeMap::new();
        for f in &grp.files {
            selected.insert(f.clone(), file_stats[f]);
        }
        for d in &grp.directories {
            let full_d = resolve_checked_cache_path(target, d)?;
            walk_cache_directory(&full_d, d, &mut selected)?;
        }
        grp.bytes = selected.values().map(|s| s.size).sum();
        grp.stamp = selected.values().map(|s| s.mtime_ns).max().unwrap_or(0);
        for st in selected.values() {
            if let Some(fid) = st.id {
                all_inodes.entry(fid).or_default().insert(gname.clone());
            }
        }
    }
    for owners in all_inodes.values() {
        if owners.len() > 1 {
            for o in owners {
                pinned.insert(o.clone());
            }
        }
    }

    let mut retained = pinned.clone();
    let mut used: i64 = retained.iter().map(|n| groups[n].bytes).sum();
    if used > maximum {
        return Err("mandatory Cargo support units exceed bounded staging budget".to_string());
    }
    let pool: Vec<String> = if has_baseline {
        baseline.difference(&pinned).cloned().collect()
    } else {
        groups
            .keys()
            .filter(|k| !pinned.contains(*k))
            .cloned()
            .collect()
    };
    let mut ordered = pool;
    ordered.sort_by(|a, b| {
        let ga = &groups[a];
        let gb = &groups[b];
        ga.stamp
            .cmp(&gb.stamp)
            .then_with(|| ga.bytes.cmp(&gb.bytes))
            .then_with(|| a.cmp(b))
    });
    for name in ordered {
        let b = groups[&name].bytes;
        if used + b <= maximum {
            retained.insert(name);
            used += b;
        }
    }

    let mut chosen_files = BTreeSet::new();
    let mut chosen_dirs = BTreeSet::new();
    for name in &retained {
        chosen_files.extend(groups[name].files.iter().cloned());
        chosen_dirs.extend(groups[name].directories.iter().cloned());
    }
    if chosen_files.is_empty() || chosen_dirs.is_empty() {
        return Err("no complete Cargo library unit fits bounded staging budget".to_string());
    }

    let omitted: Vec<String> = groups
        .keys()
        .filter(|k| !retained.contains(*k))
        .cloned()
        .collect();
    let omitted_baseline: Vec<String> = baseline
        .iter()
        .filter(|k| !retained.contains(*k))
        .cloned()
        .collect();
    let retained_baseline: Vec<String> = baseline
        .iter()
        .filter(|k| retained.contains(*k))
        .cloned()
        .collect();
    let policy_label = if has_baseline {
        "whole-units-ordinary-baseline-only-v3"
    } else {
        "whole-units-oldest-v2"
    };

    let mut rep = BTreeMap::new();
    rep.insert(
        "selection_policy".to_string(),
        JsonValue::Str(policy_label.to_string()),
    );
    rep.insert(
        "selection_budget_bytes".to_string(),
        JsonValue::Int(maximum),
    );
    rep.insert(
        "selection_candidate_bytes".to_string(),
        JsonValue::Int(groups.values().map(|g| g.bytes).sum()),
    );
    rep.insert("selection_retained_bytes".to_string(), JsonValue::Int(used));
    rep.insert(
        "retained_unit_groups".to_string(),
        JsonValue::Int(
            i64::try_from(retained.iter().filter(|n| n.as_str() != "support").count()).unwrap_or(0),
        ),
    );
    rep.insert(
        "omitted_unit_groups".to_string(),
        JsonValue::Int(i64::try_from(omitted.len()).unwrap_or(0)),
    );
    rep.insert(
        "omitted_unit_samples".to_string(),
        JsonValue::Array(
            omitted
                .iter()
                .take(50)
                .cloned()
                .map(JsonValue::Str)
                .collect(),
        ),
    );
    rep.insert(
        "omitted_unit_samples_truncated".to_string(),
        JsonValue::Bool(omitted.len() > 50),
    );
    rep.insert(
        "ordinary_baseline_unit_groups".to_string(),
        JsonValue::Int(i64::try_from(baseline.len()).unwrap_or(0)),
    );
    rep.insert(
        "ordinary_baseline_bytes".to_string(),
        JsonValue::Int(baseline.iter().map(|n| groups[n].bytes).sum()),
    );
    rep.insert(
        "retained_ordinary_baseline_unit_groups".to_string(),
        JsonValue::Int(i64::try_from(retained_baseline.len()).unwrap_or(0)),
    );
    rep.insert(
        "retained_ordinary_baseline_bytes".to_string(),
        JsonValue::Int(retained_baseline.iter().map(|n| groups[n].bytes).sum()),
    );
    rep.insert(
        "omitted_ordinary_baseline_unit_groups".to_string(),
        JsonValue::Int(i64::try_from(omitted_baseline.len()).unwrap_or(0)),
    );
    rep.insert(
        "omitted_ordinary_baseline_unit_samples".to_string(),
        JsonValue::Array(
            omitted_baseline
                .iter()
                .take(50)
                .cloned()
                .map(JsonValue::Str)
                .collect(),
        ),
    );
    rep.insert(
        "omitted_ordinary_baseline_unit_samples_truncated".to_string(),
        JsonValue::Bool(omitted_baseline.len() > 50),
    );

    let mut new_state = state.clone();
    new_state.insert(
        "files".to_string(),
        JsonValue::Array(chosen_files.into_iter().map(JsonValue::Str).collect()),
    );
    new_state.insert(
        "directories".to_string(),
        JsonValue::Array(chosen_dirs.into_iter().map(JsonValue::Str).collect()),
    );
    if has_baseline {
        new_state.insert(
            "ordinary_baseline_units".to_string(),
            JsonValue::Array(retained_baseline.into_iter().map(JsonValue::Str).collect()),
        );
    }

    Ok((JsonValue::Object(new_state), rep))
}
