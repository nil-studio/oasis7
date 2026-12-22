//! Shared Cargo `target/` filesystem metadata, SHA-256, tree walk, atomic staging,
//! and `std::thread::scope` bounded multi-core helpers (`R1`, `R2`).

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, FileTimes, OpenOptions};
use std::io::Read;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::sha256::{Sha256, digest_to_hex, sha256_regular_file_fast};

static STAGING_SEQ: AtomicU64 = AtomicU64::new(1);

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

#[must_use]
pub fn next_staging_nonce() -> u64 {
    STAGING_SEQ.fetch_add(1, Ordering::Relaxed)
}

#[must_use]
pub fn bounded_worker_count(items: usize, requested_jobs: Option<usize>) -> usize {
    if items <= 1 {
        return 1;
    }
    let hw = std::thread::available_parallelism()
        .map(usize::from)
        .unwrap_or(1)
        .clamp(1, 8);
    let target = match requested_jobs {
        Some(0) | None => hw,
        Some(n) => n.clamp(1, 16),
    };
    target.min(items)
}

pub fn parallel_map_try<T, R, F>(
    items: &[T],
    requested_jobs: Option<usize>,
    worker_fn: F,
) -> Result<Vec<R>, String>
where
    T: Sync,
    R: Send,
    F: Fn(&T) -> Result<R, String> + Sync,
{
    if items.is_empty() {
        return Ok(Vec::new());
    }
    let workers = bounded_worker_count(items.len(), requested_jobs);
    if workers <= 1 {
        let mut out = Vec::with_capacity(items.len());
        for item in items {
            out.push(worker_fn(item)?);
        }
        return Ok(out);
    }

    let next_idx = AtomicUsize::new(0);
    let failed = AtomicBool::new(false);
    let first_err: Mutex<Option<String>> = Mutex::new(None);

    let partials: Vec<Vec<(usize, R)>> = std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(workers);
        for _ in 0..workers {
            handles.push(scope.spawn(|| {
                let mut local = Vec::new();
                loop {
                    if failed.load(Ordering::Relaxed) {
                        break;
                    }
                    let idx = next_idx.fetch_add(1, Ordering::Relaxed);
                    if idx >= items.len() {
                        break;
                    }
                    match worker_fn(&items[idx]) {
                        Ok(val) => local.push((idx, val)),
                        Err(err) => {
                            failed.store(true, Ordering::Relaxed);
                            if let Ok(mut slot) = first_err.lock()
                                && slot.is_none()
                            {
                                *slot = Some(err);
                            }
                            break;
                        }
                    }
                }
                local
            }));
        }
        let mut collected = Vec::with_capacity(workers);
        for h in handles {
            match h.join() {
                Ok(vec) => collected.push(vec),
                Err(_) => {
                    failed.store(true, Ordering::Relaxed);
                    if let Ok(mut slot) = first_err.lock()
                        && slot.is_none()
                    {
                        *slot = Some("parallel worker thread panicked".to_string());
                    }
                }
            }
        }
        collected
    });

    if let Some(err) = first_err.into_inner().unwrap_or(None) {
        return Err(err);
    }
    let mut flat: Vec<(usize, R)> = Vec::with_capacity(items.len());
    for part in partials {
        flat.extend(part);
    }
    flat.sort_by_key(|(idx, _)| *idx);
    if flat.len() != items.len() {
        return Err("parallel worker pool terminated with incomplete results".to_string());
    }
    Ok(flat.into_iter().map(|(_, val)| val).collect())
}

pub fn create_sibling_temp_dir(target_dir: &Path, label: &str) -> Result<PathBuf, String> {
    let parent = target_dir
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| format!("target directory '{}' has no parent", target_dir.display()))?;
    if parent.exists() {
        let pm = fs::symlink_metadata(parent)
            .map_err(|e| format!("cannot stat parent '{}': {e}", parent.display()))?;
        if pm.file_type().is_symlink() || !pm.file_type().is_dir() {
            return Err(format!(
                "staging parent '{}' must be a real non-symlink directory",
                parent.display()
            ));
        }
    } else {
        fs::create_dir_all(parent)
            .map_err(|e| format!("cannot create parent '{}': {e}", parent.display()))?;
    }
    let base_name = target_dir
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("cache");
    let pid = std::process::id();
    for _ in 0..16 {
        let cand = parent.join(format!(
            ".{base_name}.{label}.{pid}.{}.{}",
            now_epoch_ns(),
            next_staging_nonce()
        ));
        match fs::create_dir(&cand) {
            Ok(()) => return Ok(cand),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                return Err(format!(
                    "cannot create sibling staging dir '{}': {e}",
                    cand.display()
                ));
            }
        }
    }
    Err(format!(
        "exhausted retries creating sibling staging dir in '{}'",
        parent.display()
    ))
}

pub fn atomic_swap_staged_dir(staged_dir: &Path, target_dir: &Path) -> Result<(), String> {
    if let Ok(meta) = fs::symlink_metadata(target_dir) {
        if meta.file_type().is_symlink() {
            return Err("cache staging directory is a symlink".to_string());
        }
        let parent = target_dir
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .ok_or_else(|| format!("target directory '{}' has no parent", target_dir.display()))?;
        let base_name = target_dir
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("cache");
        let backup = parent.join(format!(
            ".{base_name}.old.{}.{}.{}",
            std::process::id(),
            now_epoch_ns(),
            next_staging_nonce()
        ));
        fs::rename(target_dir, &backup).map_err(|e| {
            format!(
                "cannot move previous directory '{}' aside: {e}",
                target_dir.display()
            )
        })?;
        if let Err(err) = fs::rename(staged_dir, target_dir) {
            let _ = fs::rename(&backup, target_dir);
            return Err(format!(
                "cannot finalize staged directory '{}': {err}",
                target_dir.display()
            ));
        }
        let _ = fs::remove_dir_all(&backup);
        Ok(())
    } else {
        fs::rename(staged_dir, target_dir).map_err(|e| {
            format!(
                "cannot finalize staged directory '{}': {e}",
                target_dir.display()
            )
        })
    }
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
    if let Some(digest) = sha256_regular_file_fast(path, None) {
        return Ok(digest);
    }
    let mut f = File::open(path).map_err(|e| format!("cannot open '{}': {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        match f.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => hasher.update(&buf[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(format!("read error on '{}': {e}", path.display())),
        }
    }
    Ok(digest_to_hex(&hasher.finalize()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileStatSnapshot {
    pub dev: u64,
    pub ino: u64,
    pub bytes: u64,
    pub mtime_sec: i64,
    pub mtime_nsec: i64,
}

#[must_use]
pub fn file_stat_snapshot(meta: &fs::Metadata) -> FileStatSnapshot {
    FileStatSnapshot {
        dev: meta.dev(),
        ino: meta.ino(),
        bytes: meta.len(),
        mtime_sec: meta.mtime(),
        mtime_nsec: meta.mtime_nsec(),
    }
}

fn sha256sum_batch_unix(
    batch: &[(PathBuf, FileStatSnapshot)],
) -> Option<Vec<(String, FileStatSnapshot)>> {
    let mut cmd = Command::new("sha256sum");
    cmd.arg("-z").arg("--");
    for (p, _) in batch {
        cmd.arg(p);
    }
    let out = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() || !out.stdout.ends_with(&[0]) {
        return None;
    }
    let records: Vec<&[u8]> = out.stdout[..out.stdout.len() - 1].split(|&b| b == 0).collect();
    if records.len() != batch.len() {
        return None;
    }
    let mut results = Vec::with_capacity(batch.len());
    for ((path, pre_stat), rec) in batch.iter().zip(records.iter()) {
        if rec.len() < 66 {
            return None;
        }
        let hex = std::str::from_utf8(&rec[..64]).ok()?;
        if !hex
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return None;
        }
        if &rec[64..66] != b"  " && &rec[64..66] != b" *" {
            return None;
        }
        if &rec[66..] != path.as_os_str().as_bytes() {
            return None;
        }
        let post_meta = fs::symlink_metadata(path).ok()?;
        if post_meta.file_type().is_symlink() || !post_meta.is_file() {
            return None;
        }
        let post_stat = file_stat_snapshot(&post_meta);
        if post_stat != *pre_stat {
            return None;
        }
        results.push((hex.to_owned(), post_stat));
    }
    Some(results)
}

/// Compute SHA-256 digests and TOCTOU stat snapshots for regular non-symlink files
/// in parallel using batched `sha256sum -z --` (fast across all file sizes even under
/// `-O0` `oasis7-ci` builds), falling back cleanly to `file_sha256_hex` when unavailable.
pub fn batch_sha256_regular_files(
    paths: &[PathBuf],
) -> Result<Vec<(String, FileStatSnapshot)>, String> {
    if paths.is_empty() {
        return Ok(Vec::new());
    }
    const MAX_BATCH_FILES: usize = 64;
    const MAX_BATCH_BYTES: u64 = 32 * 1024 * 1024;

    let mut batches: Vec<Vec<(PathBuf, FileStatSnapshot)>> = Vec::new();
    let mut current: Vec<(PathBuf, FileStatSnapshot)> = Vec::new();
    let mut current_bytes: u64 = 0;

    for path in paths {
        let meta = fs::symlink_metadata(path)
            .map_err(|e| format!("cannot stat '{}': {e}", path.display()))?;
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(format!("expected regular non-symlink file '{}'", path.display()));
        }
        let snap = file_stat_snapshot(&meta);
        if !current.is_empty()
            && (current.len() >= MAX_BATCH_FILES
                || current_bytes.saturating_add(snap.bytes) > MAX_BATCH_BYTES)
        {
            batches.push(std::mem::take(&mut current));
            current_bytes = 0;
        }
        current_bytes = current_bytes.saturating_add(snap.bytes);
        current.push((path.clone(), snap));
    }
    if !current.is_empty() {
        batches.push(current);
    }

    let jobs = if batches.len() >= 2 { None } else { Some(1) };
    let nested = parallel_map_try(&batches, jobs, |batch| {
        if let Some(fast) = sha256sum_batch_unix(batch) {
            return Ok(fast);
        }
        let mut out = Vec::with_capacity(batch.len());
        for (path, pre_stat) in batch {
            let digest = file_sha256_hex(path)?;
            let post_meta = fs::symlink_metadata(path)
                .map_err(|e| format!("cannot stat '{}': {e}", path.display()))?;
            if post_meta.file_type().is_symlink() || !post_meta.is_file() {
                return Err(format!("expected regular non-symlink file '{}'", path.display()));
            }
            let post_stat = file_stat_snapshot(&post_meta);
            if post_stat != *pre_stat {
                return Err(format!("file '{}' changed while hashing", path.display()));
            }
            out.push((digest, post_stat));
        }
        Ok(out)
    })?;
    Ok(nested.into_iter().flatten().collect())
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
    let entries: Vec<(String, FileMeta)> = files.into_iter().collect();
    let jobs = if entries.len() >= 4 { None } else { Some(1) };
    let hashed = parallel_map_try(&entries, jobs, |(name, meta)| {
        let sha256 = file_sha256_hex(&root.join(name))?;
        Ok((
            name.clone(),
            RecordedFile {
                bytes: meta.bytes,
                mode: meta.mode,
                mtime_ns: meta.mtime_ns,
                sha256,
            },
        ))
    })?;
    Ok(hashed.into_iter().collect())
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
    let mut deferred_source_unlinks: Vec<PathBuf> = Vec::new();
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
                if consume_source {
                    deferred_source_unlinks.push(src_p);
                }
            } else {
                if consume_source {
                    if fs::rename(&src_p, &dst_p).is_err() {
                        fs::copy(&src_p, &dst_p)
                            .map_err(|e| format!("cannot copy '{}': {e}", src_p.display()))?;
                        deferred_source_unlinks.push(src_p);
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
    match res {
        Ok(()) => {
            for src_p in deferred_source_unlinks {
                let _ = fs::remove_file(src_p);
            }
            Ok(())
        }
        Err(err) => {
            for p in written {
                let _ = fs::remove_file(p);
            }
            Err(err)
        }
    }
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

fn copy_path_preserve_all(src: &Path, dst: &Path) -> Result<(), String> {
    let meta = fs::symlink_metadata(src).map_err(|e| format!("cannot stat '{}': {e}", src.display()))?;
    if meta.file_type().is_symlink() {
        return Err(format!("refusing to copy symlink '{}'", src.display()));
    }
    let mode = meta.permissions().mode() & 0o777;
    let mtime_ns = metadata_mtime_ns(&meta);
    if meta.is_dir() {
        fs::create_dir_all(dst).map_err(|e| format!("cannot create backup dir '{}': {e}", dst.display()))?;
        for ent in fs::read_dir(src).map_err(|e| format!("cannot read dir '{}': {e}", src.display()))? {
            let ent = ent.map_err(|e| format!("dir entry error: {e}"))?;
            copy_path_preserve_all(&ent.path(), &dst.join(ent.file_name()))?;
        }
        fs::set_permissions(dst, fs::Permissions::from_mode(mode)).map_err(|e| format!("cannot chmod '{}': {e}", dst.display()))?;
        let _ = set_dir_mtime_ns(dst, mtime_ns);
        Ok(())
    } else if meta.is_file() {
        fs::copy(src, dst).map_err(|e| format!("cannot copy '{}': {e}", src.display()))?;
        fs::set_permissions(dst, fs::Permissions::from_mode(mode)).map_err(|e| format!("cannot chmod '{}': {e}", dst.display()))?;
        let _ = set_mtime_ns(dst, mtime_ns);
        Ok(())
    } else {
        Err(format!("unsupported non-regular file '{}'", src.display()))
    }
}

pub fn move_path_preserve(src: &Path, dst: &Path) -> Result<(), String> {
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("cannot create backup parent '{}': {e}", parent.display()))?;
    }
    if fs::rename(src, dst).is_ok() {
        return Ok(());
    }
    let is_dir = fs::symlink_metadata(src)
        .map_err(|e| format!("cannot stat '{}': {e}", src.display()))?
        .is_dir();
    if let Err(err) = copy_path_preserve_all(src, dst) {
        if is_dir {
            let _ = fs::remove_dir_all(dst);
        } else {
            let _ = fs::remove_file(dst);
        }
        return Err(err);
    }
    if is_dir {
        fs::remove_dir_all(src).map_err(|e| format!("cannot remove original dir '{}': {e}", src.display()))
    } else {
        fs::remove_file(src).map_err(|e| format!("cannot remove original file '{}': {e}", src.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn batch_sha256_matches_single_file_and_rejects_symlinks() {
        let base = std::env::temp_dir().join(format!(
            "oasis7-batch-sha256-{}-{}",
            std::process::id(),
            next_staging_nonce()
        ));
        fs::create_dir_all(&base).unwrap();

        assert!(batch_sha256_regular_files(&[]).unwrap().is_empty());

        let mut paths = Vec::new();
        for idx in 0..70usize {
            let p = base.join(format!("file {idx:03}.bin"));
            fs::write(&p, format!("payload-{idx}-{}", "x".repeat(idx * 17))).unwrap();
            paths.push(p);
        }
        let batch = batch_sha256_regular_files(&paths).unwrap();
        assert_eq!(batch.len(), paths.len());
        for (p, (digest, snap)) in paths.iter().zip(batch.iter()) {
            assert_eq!(digest, &file_sha256_hex(p).unwrap());
            assert_eq!(snap.bytes, fs::metadata(p).unwrap().len());
        }

        let link = base.join("escape.link");
        symlink(&paths[0], &link).unwrap();
        assert!(batch_sha256_regular_files(&[link]).is_err());

        let _ = fs::remove_dir_all(&base);
    }
}
