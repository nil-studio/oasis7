//! Shared Cargo `target/` filesystem metadata, SHA-256, tree walk, and copy utilities
//! for `cargo_target_cache` and `cargo_target_restore` (`R1`, `R2`).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs::{self, File, FileTimes, OpenOptions};
use std::io::Read;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::sha256::Sha256;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileMeta {
    pub bytes: u64,
    pub mode: u32,
    pub mtime_ns: i64,
    pub dev: u64,
    pub ino: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedFile {
    pub bytes: u64,
    pub mode: u32,
    pub mtime_ns: i64,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirMeta {
    pub mode: u32,
    pub mtime_ns: i64,
}

pub fn now_epoch_ns() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_nanos()).unwrap_or(i64::MAX))
}

pub fn is_hex16(s: &str) -> bool {
    s.len() == 16 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

pub fn is_hex64(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

pub fn metadata_mtime_ns(meta: &fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|st| st.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| i64::try_from(d.as_nanos()).unwrap_or(i64::MAX))
}

pub fn set_mtime_ns(path: &Path, mtime_ns: i64) -> Result<(), String> {
    let ns = u64::try_from(mtime_ns).map_err(|_| "invalid negative mtime_ns".to_string())?;
    let st = UNIX_EPOCH + Duration::from_nanos(ns);
    let times = FileTimes::new().set_modified(st);
    let f = OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .or_else(|_| OpenOptions::new().read(true).open(path))
        .map_err(|e| format!("cannot open '{}' to set mtime: {e}", path.display()))?;
    f.set_times(times)
        .map_err(|e| format!("cannot set mtime on '{}': {e}", path.display()))
}

pub fn set_dir_mtime_ns(path: &Path, mtime_ns: i64) -> Result<(), String> {
    let ns = u64::try_from(mtime_ns).map_err(|_| "invalid negative mtime_ns".to_string())?;
    let secs = (ns / 1_000_000_000) as i64;
    let nsecs = (ns % 1_000_000_000) as i64;
    let f = File::open(path)
        .map_err(|e| format!("cannot open dir '{}' to set mtime: {e}", path.display()))?;
    let st = UNIX_EPOCH + Duration::new(secs as u64, nsecs as u32);
    let times = FileTimes::new().set_modified(st);
    f.set_times(times)
        .map_err(|e| format!("cannot set dir mtime on '{}': {e}", path.display()))
}

pub fn path_to_posix(path: &Path) -> String {
    let mut parts = Vec::new();
    for comp in path.components() {
        match comp {
            Component::RootDir => parts.push(String::new()),
            Component::CurDir => {}
            Component::ParentDir => parts.push("..".to_string()),
            Component::Normal(s) => parts.push(s.to_string_lossy().into_owned()),
            Component::Prefix(p) => parts.push(p.as_os_str().to_string_lossy().into_owned()),
        }
    }
    if parts.is_empty() {
        ".".to_string()
    } else if parts.len() == 1 && parts[0].is_empty() {
        "/".to_string()
    } else {
        parts.join("/")
    }
}

pub fn validate_cache_path(root: &Path, name: &str) -> Result<PathBuf, String> {
    if name.is_empty() || name == "." || name.contains('\\') || name.contains('\0') {
        return Err("invalid cache path".to_string());
    }
    if name.starts_with('/') || name.ends_with('/') {
        return Err("invalid cache path".to_string());
    }
    let parts: Vec<&str> = name.split('/').collect();
    if parts
        .iter()
        .any(|p| p.is_empty() || *p == "." || *p == "..")
    {
        return Err("invalid cache path".to_string());
    }
    let mut cur = root.to_path_buf();
    for part in parts {
        cur.push(part);
        if let Ok(meta) = fs::symlink_metadata(&cur)
            && meta.file_type().is_symlink()
        {
            return Err("cache paths must not contain symlinks".to_string());
        }
    }
    Ok(cur)
}

pub fn file_sha256_hex(path: &Path) -> Result<String, String> {
    let mut f = File::open(path).map_err(|e| format!("cannot open '{}': {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = f
            .read(&mut buf)
            .map_err(|e| format!("read error on '{}': {e}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for b in digest {
        let _ = write!(hex, "{b:02x}");
    }
    Ok(hex)
}

pub type WalkTreeMaps = (BTreeMap<String, FileMeta>, BTreeMap<String, FileMeta>);

pub fn walk_tree(
    root: &Path,
    excluded: &[&str],
    excluded_paths: &BTreeSet<String>,
) -> Result<WalkTreeMaps, String> {
    let root_meta = fs::symlink_metadata(root)
        .map_err(|_| "cache tree must be an existing directory, not a symlink".to_string())?;
    if root_meta.file_type().is_symlink() || !root_meta.file_type().is_dir() {
        return Err("cache tree must be an existing directory, not a symlink".to_string());
    }
    let mut files = BTreeMap::new();
    let mut dirs = BTreeMap::new();
    walk_recursive(
        root,
        root,
        true,
        excluded,
        excluded_paths,
        &mut files,
        &mut dirs,
    )?;
    Ok((files, dirs))
}

fn walk_recursive(
    root: &Path,
    cur: &Path,
    is_top: bool,
    excluded: &[&str],
    excluded_paths: &BTreeSet<String>,
    files: &mut BTreeMap<String, FileMeta>,
    dirs: &mut BTreeMap<String, FileMeta>,
) -> Result<(), String> {
    let entries =
        fs::read_dir(cur).map_err(|e| format!("cannot read dir '{}': {e}", cur.display()))?;
    let mut names = Vec::new();
    for ent in entries {
        let ent = ent.map_err(|e| format!("dir entry error in '{}': {e}", cur.display()))?;
        let name = ent
            .file_name()
            .into_string()
            .map_err(|_| format!("non-UTF-8 entry in '{}'", cur.display()))?;
        if is_top && excluded.contains(&name.as_str()) {
            continue;
        }
        names.push(name);
    }
    names.sort();
    for name in names {
        let full = cur.join(&name);
        let rel = full
            .strip_prefix(root)
            .map_err(|_| "walk prefix mismatch".to_string())?;
        let rel_str = path_to_posix(rel);
        let meta = fs::symlink_metadata(&full)
            .map_err(|e| format!("cannot stat '{}': {e}", full.display()))?;
        if excluded_paths.contains(&rel_str) {
            if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
                return Err("managed Cargo output must be a real directory".to_string());
            }
            continue;
        }
        let fm = FileMeta {
            bytes: meta.len(),
            mode: meta.permissions().mode() & 0o777,
            mtime_ns: metadata_mtime_ns(&meta),
            dev: meta.dev(),
            ino: meta.ino(),
        };
        if meta.file_type().is_symlink() {
            return Err(format!(
                "cache tree contains a symlink or non-regular input: {rel_str}"
            ));
        } else if meta.file_type().is_file() {
            files.insert(rel_str, fm);
        } else if meta.file_type().is_dir() {
            dirs.insert(rel_str, fm);
            walk_recursive(root, &full, false, excluded, excluded_paths, files, dirs)?;
        } else {
            return Err(format!(
                "cache tree contains a symlink or non-regular input: {rel_str}"
            ));
        }
    }
    Ok(())
}

pub fn snapshot_inputs(
    root: &Path,
    excluded_paths: &BTreeSet<String>,
) -> Result<BTreeMap<String, RecordedFile>, String> {
    let (files, _) = walk_tree(root, &[".git", "target"], excluded_paths)?;
    let mut out = BTreeMap::new();
    for (name, meta) in files {
        let sha256 = file_sha256_hex(&root.join(&name))?;
        out.insert(
            name,
            RecordedFile {
                bytes: meta.bytes,
                mode: meta.mode,
                mtime_ns: meta.mtime_ns,
                sha256,
            },
        );
    }
    Ok(out)
}

pub fn validate_cache_location(
    cache: &Path,
    root: &Path,
    target: &Path,
) -> Result<PathBuf, String> {
    if let Ok(meta) = fs::symlink_metadata(cache)
        && meta.file_type().is_symlink()
    {
        return Err("cache staging directory is a symlink".to_string());
    }
    let abs = if cache.is_absolute() {
        cache.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|e| format!("cannot get cwd: {e}"))?
            .join(cache)
    };
    let resolved = abs
        .canonicalize()
        .unwrap_or_else(|_| normalize_abs_path(&abs));
    for forbidden in [root, target] {
        if resolved.starts_with(forbidden) || forbidden.starts_with(&resolved) {
            return Err("cache staging must be outside checkout and target".to_string());
        }
    }
    Ok(resolved)
}

pub(crate) fn normalize_abs_path(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in p.components() {
        match comp {
            Component::Prefix(x) => out.push(x.as_os_str()),
            Component::RootDir => out.push(comp.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(x) => out.push(x),
        }
    }
    out
}

pub fn compute_sizes(files: &BTreeMap<String, FileMeta>) -> (u64, u64, BTreeMap<String, u64>) {
    let mut seen = BTreeSet::new();
    let mut raw_bytes = 0u64;
    let mut unique_bytes = 0u64;
    let mut by_cat: BTreeMap<String, u64> = BTreeMap::new();
    for (name, info) in files {
        raw_bytes = raw_bytes.saturating_add(info.bytes);
        if seen.insert((info.dev, info.ino)) {
            unique_bytes = unique_bytes.saturating_add(info.bytes);
        }
        let parts: Vec<&str> = name.split('/').collect();
        let mut cat = if parts.len() > 2 {
            format!("{}/{}", parts[0], parts[1])
        } else {
            format!("{}/public", parts[0])
        };
        if parts.len() > 2 && parts[1] == "deps" {
            let ext = Path::new(name)
                .extension()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("executable");
            cat.push('/');
            cat.push_str(ext);
        }
        *by_cat.entry(cat).or_insert(0) += info.bytes;
    }
    (raw_bytes, unique_bytes, by_cat)
}

pub fn copy_cache_tree(
    source: &Path,
    dest: &Path,
    files: &BTreeMap<String, RecordedFile>,
    dirs: &BTreeMap<String, DirMeta>,
    consume_source: bool,
    inodes_src: &BTreeMap<String, (u64, u64)>,
) -> Result<(), String> {
    let mut written: Vec<PathBuf> = Vec::new();
    let mut copied_inodes: BTreeMap<(u64, u64), PathBuf> = BTreeMap::new();
    let res: Result<(), String> = (|| {
        for name in dirs.keys() {
            let d = validate_cache_path(dest, name)?;
            fs::create_dir_all(&d)
                .map_err(|e| format!("cannot create dir '{}': {e}", d.display()))?;
        }
        for (name, meta) in files {
            let src_p = validate_cache_path(source, name)?;
            let dst_p = validate_cache_path(dest, name)?;
            if let Some(parent) = dst_p.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("cannot create parent '{}': {e}", parent.display()))?;
            }
            if dst_p.exists() {
                fs::remove_file(&dst_p)
                    .map_err(|e| format!("cannot replace '{}': {e}", dst_p.display()))?;
            }
            written.push(dst_p.clone());
            let id = inodes_src.get(name).copied();
            if let Some(key) = id
                && let Some(prev) = copied_inodes.get(&key)
            {
                fs::hard_link(prev, &dst_p)
                    .map_err(|e| format!("cannot hardlink '{}': {e}", dst_p.display()))?;
            } else {
                if consume_source {
                    if fs::rename(&src_p, &dst_p).is_err() {
                        fs::copy(&src_p, &dst_p)
                            .map_err(|e| format!("cannot copy '{}': {e}", src_p.display()))?;
                    }
                } else {
                    fs::copy(&src_p, &dst_p)
                        .map_err(|e| format!("cannot copy '{}': {e}", src_p.display()))?;
                }
                if let Some(key) = id {
                    copied_inodes.insert(key, dst_p.clone());
                }
            }
            fs::set_permissions(&dst_p, fs::Permissions::from_mode(meta.mode))
                .map_err(|e| format!("cannot chmod '{}': {e}", dst_p.display()))?;
            set_mtime_ns(&dst_p, meta.mtime_ns)?;
        }
        let mut dir_names: Vec<&String> = dirs.keys().collect();
        dir_names.sort_by_key(|n| std::cmp::Reverse(n.split('/').count()));
        for name in dir_names {
            let meta = &dirs[name];
            let d = validate_cache_path(dest, name)?;
            fs::set_permissions(&d, fs::Permissions::from_mode(meta.mode))
                .map_err(|e| format!("cannot chmod dir '{}': {e}", d.display()))?;
            set_dir_mtime_ns(&d, meta.mtime_ns)?;
        }
        Ok(())
    })();
    if res.is_err() {
        for p in written {
            let _ = fs::remove_file(p);
        }
    }
    res
}

pub(crate) fn match_unit_hash_suffix(file_name: &str, target_name: &str) -> Option<String> {
    for prefix in [format!("lib{target_name}-"), format!("{target_name}-")] {
        if let Some(rest) = file_name.strip_prefix(&prefix)
            && rest.len() >= 16
            && is_hex16(&rest[..16])
        {
            let tail = &rest[16..];
            if tail.is_empty() || tail.starts_with('.') {
                return Some(rest[..16].to_string());
            }
        }
    }
    None
}

pub(crate) fn relative_to_target(root: &Path, target: &Path, raw: &str) -> Result<String, String> {
    let p = Path::new(raw);
    let alias = root.join("target");
    let rel = if let Ok(r) = p.strip_prefix(&alias) {
        r
    } else if let Ok(r) = p.strip_prefix(target) {
        r
    } else {
        return Err(format!("Cargo artifact outside target dir: {raw}"));
    };
    let name = path_to_posix(rel);
    validate_cache_path(target, &name)?;
    Ok(name)
}
