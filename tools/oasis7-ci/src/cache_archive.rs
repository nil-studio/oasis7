//! Domain-neutral `oasis7-ci cache-archive` subcommand.
//!
//! Implements bounded workspace-cache archive manifest validation, inode-alias deduplicated
//! USTAR packing/unpacking (`zstd` compact & `gzip`), RFC 8878 single-frame validation,
//! atomic extraction failure cleanup, and GNU tar/gzip outer `actions/cache` wrapper
//! `upload-bound` measurement.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, FileTimes, OpenOptions};
use std::io::{BufWriter, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::cache_archive_tar::{
    TAR_BLOCKSIZE, TAR_RECORDSIZE, build_ustar_reg_header, read_checked_tar_padding,
    read_checked_ustar_header, read_exact_or_truncated, validate_zstd_single_frame,
    verify_tar_record_termination, write_tar_padding, write_tar_record_termination,
};
use crate::cargo_target_fs::{batch_sha256_regular_files, file_stat_snapshot, set_mtime_ns};
use crate::sha256::{Sha256, digest_to_hex, sha256_hex};
use crate::json_lite::{JsonValue, parse_json_strict};
use crate::workspace_cache::to_python_sorted_json;
use crate::workspace_cache_units::validate_cache_rel_path;

#[path = "cargo_build_observer.rs"]
pub mod cargo_build_observer;
#[path = "cargo_target_cache.rs"]
pub mod cargo_target_cache;
#[path = "cargo_target_restore.rs"]
pub mod cargo_target_restore;

pub const DEFAULT_STAGING_BYTES: u64 = 6 * 1024 * 1024 * 1024;
pub const MANIFEST_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_FILES: usize = 20_000;

fn is_hex64(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn now_epoch_ns() -> i128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i128::try_from(d.as_nanos()).unwrap_or(i128::MAX))
}

fn clear_dir_entries(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for ent in entries.flatten() {
        let p = ent.path();
        if let Ok(meta) = fs::symlink_metadata(&p)
            && meta.is_dir()
            && !meta.file_type().is_symlink()
        {
            let _ = fs::remove_dir_all(&p);
        } else {
            let _ = fs::remove_file(&p);
        }
    }
}

#[derive(Debug, Clone)]
struct EntryMeta {
    bytes: u64,
    mode: u32,
    mtime_ns: Option<i64>,
    sha256: Option<String>,
}

#[derive(Debug, Clone)]
struct ParsedArchiveManifest {
    raw: BTreeMap<String, JsonValue>,
    files: BTreeMap<String, EntryMeta>,
    directories: BTreeMap<String, EntryMeta>,
    aliases: Option<BTreeMap<String, String>>,
    logical_bytes: u64,
}

fn parse_entry_meta(val: &JsonValue, is_file: bool) -> Result<EntryMeta, String> {
    let obj = val
        .as_object()
        .ok_or("cache manifest has an invalid file mode")?;
    let mode_i = obj
        .get("mode")
        .and_then(JsonValue::as_int)
        .ok_or("cache manifest has an invalid file mode")?;
    if mode_i < 0 || (mode_i & !0o777) != 0 {
        return Err("cache manifest has an invalid file mode".to_string());
    }
    let bytes = if is_file {
        let b = obj
            .get("bytes")
            .and_then(JsonValue::as_int)
            .ok_or("cache manifest has an invalid file size")?;
        if b < 0 {
            return Err("cache manifest has an invalid file size".to_string());
        }
        u64::try_from(b).unwrap_or(0)
    } else {
        0
    };
    let mtime_ns = obj.get("mtime_ns").and_then(JsonValue::as_int);
    let sha256 = obj
        .get("sha256")
        .and_then(JsonValue::as_str)
        .map(str::to_string);
    Ok(EntryMeta {
        bytes,
        mode: u32::try_from(mode_i).unwrap_or(0),
        mtime_ns,
        sha256,
    })
}

fn validate_archive_aliases(
    raw: &BTreeMap<String, JsonValue>,
    files: &BTreeMap<String, EntryMeta>,
    directories: &BTreeMap<String, EntryMeta>,
) -> Result<BTreeMap<String, String>, String> {
    let env = raw
        .get("archive")
        .and_then(JsonValue::as_object)
        .ok_or("invalid compact workspace archive envelope")?;
    if env.len() != 2
        || env.get("version").and_then(JsonValue::as_int) != Some(1)
        || env.get("aliases").is_none_or(|v| v.as_object().is_none())
    {
        return Err("invalid compact workspace archive envelope".to_string());
    }
    let aliases_obj = env.get("aliases").unwrap().as_object().unwrap();
    let now_ns = now_epoch_ns();
    for meta in files.values().chain(directories.values()) {
        let Some(mt) = meta.mtime_ns else {
            return Err("invalid compact workspace archive timestamp".to_string());
        };
        if mt <= 0 || i128::from(mt) >= now_ns {
            return Err("invalid compact workspace archive timestamp".to_string());
        }
    }
    for meta in files.values() {
        if !meta.sha256.as_deref().is_some_and(is_hex64) {
            return Err("invalid compact workspace archive checksum".to_string());
        }
    }
    let mut aliases = BTreeMap::new();
    for (name, cval) in aliases_obj {
        let Some(canon) = cval.as_str() else {
            return Err("compact archive aliases require an earlier canonical file".to_string());
        };
        aliases.insert(name.clone(), canon.to_string());
    }
    for (name, canon) in &aliases {
        let (Some(f_alias), Some(f_canon)) = (files.get(name), files.get(canon)) else {
            return Err("compact archive aliases require an earlier canonical file".to_string());
        };
        if canon.as_str() >= name.as_str() || aliases.contains_key(canon) {
            return Err("compact archive aliases require an earlier canonical file".to_string());
        }
        if f_alias.bytes != f_canon.bytes
            || f_alias.mode != f_canon.mode
            || f_alias.mtime_ns != f_canon.mtime_ns
            || f_alias.sha256 != f_canon.sha256
        {
            return Err(
                "compact archive alias metadata differs from its canonical file".to_string(),
            );
        }
    }
    Ok(aliases)
}

fn parse_archive_manifest(
    metadata: &[u8],
    max_bytes: u64,
) -> Result<ParsedArchiveManifest, String> {
    if metadata.len() > MANIFEST_BYTES {
        return Err("cache manifest exceeds its byte limit".to_string());
    }
    let text = std::str::from_utf8(metadata)
        .map_err(|_| "cache manifest must be valid UTF-8".to_string())?;
    let val = parse_json_strict(text)?;
    let obj = val
        .as_object()
        .ok_or("cache manifest must be an object")?
        .clone();
    let files_obj = obj
        .get("files")
        .and_then(JsonValue::as_object)
        .ok_or("cache manifest has invalid file or directory counts")?;
    let dirs_obj = obj
        .get("directories")
        .and_then(JsonValue::as_object)
        .ok_or("cache manifest has invalid file or directory counts")?;
    if files_obj.is_empty() || files_obj.len() > MAX_FILES || dirs_obj.len() > MAX_FILES {
        return Err("cache manifest has invalid file or directory counts".to_string());
    }
    let mut files = BTreeMap::new();
    let mut logical_bytes: u64 = 0;
    for (name, mval) in files_obj {
        validate_cache_rel_path(name)?;
        let em = parse_entry_meta(mval, true)?;
        logical_bytes = logical_bytes
            .checked_add(em.bytes)
            .ok_or("cache logical payload exceeds the staging budget or is empty")?;
        files.insert(name.clone(), em);
    }
    let mut directories = BTreeMap::new();
    for (name, mval) in dirs_obj {
        validate_cache_rel_path(name)?;
        let em = parse_entry_meta(mval, false)?;
        directories.insert(name.clone(), em);
    }
    if logical_bytes == 0 || logical_bytes > max_bytes {
        return Err("cache logical payload exceeds the staging budget or is empty".to_string());
    }
    let aliases = if obj.contains_key("archive") {
        Some(validate_archive_aliases(&obj, &files, &directories)?)
    } else {
        None
    };
    Ok(ParsedArchiveManifest {
        raw: obj,
        files,
        directories,
        aliases,
        logical_bytes,
    })
}

fn build_archive_stats(m: &ParsedArchiveManifest, compact: bool) -> BTreeMap<String, JsonValue> {
    let empty = BTreeMap::new();
    let aliases = if compact {
        m.aliases.as_ref().unwrap_or(&empty)
    } else {
        &empty
    };
    let dedup: u64 = aliases
        .keys()
        .filter_map(|k| m.files.get(k).map(|f| f.bytes))
        .sum();
    let mut out = BTreeMap::new();
    out.insert(
        "archive_codec".to_string(),
        JsonValue::Str(if compact { "zstd" } else { "gzip" }.to_string()),
    );
    out.insert(
        "archive_logical_bytes".to_string(),
        JsonValue::Int(i64::try_from(m.logical_bytes).unwrap_or(i64::MAX)),
    );
    out.insert(
        "archive_payload_bytes".to_string(),
        JsonValue::Int(i64::try_from(m.logical_bytes.saturating_sub(dedup)).unwrap_or(i64::MAX)),
    );
    out.insert(
        "archive_deduplicated_bytes".to_string(),
        JsonValue::Int(i64::try_from(dedup).unwrap_or(i64::MAX)),
    );
    out.insert(
        "archive_alias_count".to_string(),
        JsonValue::Int(i64::try_from(aliases.len()).unwrap_or(0)),
    );
    out
}

fn safe_target_child(target_root: &Path, rel: &str) -> Result<PathBuf, String> {
    validate_cache_rel_path(rel)?;
    let mut cur = target_root.to_path_buf();
    for part in rel.split('/') {
        cur.push(part);
        if let Ok(meta) = fs::symlink_metadata(&cur)
            && meta.file_type().is_symlink()
        {
            return Err(format!(
                "symlink forbidden in cache target: {}",
                cur.display()
            ));
        }
    }
    Ok(cur)
}

#[cfg(unix)]
fn stat_staged_source(path: &Path) -> Result<(u64, u32, i64, (u64, u64)), String> {
    use std::os::unix::fs::MetadataExt as _;
    let meta = fs::symlink_metadata(path)
        .map_err(|e| format!("cannot stat staged file '{}': {e}", path.display()))?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err("compact archive source differs from its staged metadata".to_string());
    }
    let mode = meta.mode() & 0o777;
    let mtime_ns = meta
        .mtime()
        .saturating_mul(1_000_000_000)
        .saturating_add(meta.mtime_nsec());
    Ok((meta.len(), mode, mtime_ns, (meta.dev(), meta.ino())))
}

#[cfg(not(unix))]
fn stat_staged_source(path: &Path) -> Result<(u64, u32, i64, (u64, u64)), String> {
    let meta = fs::symlink_metadata(path)
        .map_err(|e| format!("cannot stat staged file '{}': {e}", path.display()))?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err("compact archive source differs from its staged metadata".to_string());
    }
    let mtime_ns = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| i64::try_from(d.as_nanos()).unwrap_or(0));
    Ok((meta.len(), 0o644, mtime_ns, (0, 0)))
}

fn set_handle_mtime(path: &Path, file: &File, mtime_ns: Option<i64>) -> Result<(), String> {
    if let Some(ns) = mtime_ns
        && ns >= 0
    {
        let ts = UNIX_EPOCH + Duration::from_nanos(u64::try_from(ns).unwrap_or(0));
        file.set_times(FileTimes::new().set_accessed(ts).set_modified(ts))
            .map_err(|e| format!("set_times failed on '{}': {e}", path.display()))?;
    }
    Ok(())
}

fn apply_mode(path: &Path, mode: u32) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(path, fs::Permissions::from_mode(mode))
            .map_err(|e| format!("chmod failed on '{}': {e}", path.display()))?;
    }
    #[cfg(not(unix))]
    let _ = (path, mode);
    Ok(())
}

fn apply_mtime_then_mode(path: &Path, mode: u32, mtime_ns: Option<i64>) -> Result<(), String> {
    if mtime_ns.is_some_and(|ns| ns >= 0) {
        let f = File::open(path)
            .map_err(|e| format!("open for set_times failed on '{}': {e}", path.display()))?;
        set_handle_mtime(path, &f, mtime_ns)?;
    }
    apply_mode(path, mode)
}

pub fn pack_workspace_archive(
    staged: &Path,
    destination: &Path,
    max_bytes: u64,
    compact: bool,
) -> Result<JsonValue, String> {
    let started = Instant::now();
    let manifest_path = staged.join("manifest.json");
    let mf_meta = fs::symlink_metadata(&manifest_path)
        .map_err(|e| format!("cannot stat '{}': {e}", manifest_path.display()))?;
    if mf_meta.file_type().is_symlink() || !mf_meta.is_file() {
        return Err("staging manifest.json must be a regular file".to_string());
    }
    if mf_meta.len() > MANIFEST_BYTES as u64 {
        return Err("cache manifest exceeds its byte limit".to_string());
    }
    let mut metadata =
        fs::read(&manifest_path).map_err(|e| format!("cannot read manifest.json: {e}"))?;
    let mut parsed = parse_archive_manifest(&metadata, max_bytes)?;
    if parsed.aliases.is_some() {
        return Err("staging metadata already contains an archive envelope".to_string());
    }

    let mut aliases: BTreeMap<String, String> = BTreeMap::new();
    let target_root = staged.join("target");
    if compact {
        let mut inodes: BTreeMap<(u64, u64), String> = BTreeMap::new();
        for (name, expected) in &parsed.files {
            let src_p = safe_target_child(&target_root, name)?;
            let (sz, mode, mtime_ns, inode) = stat_staged_source(&src_p)?;
            if sz != expected.bytes || mode != expected.mode || Some(mtime_ns) != expected.mtime_ns
            {
                return Err("compact archive source differs from its staged metadata".to_string());
            }
            if inode != (0, 0) {
                if let Some(canon) = inodes.get(&inode) {
                    aliases.insert(name.clone(), canon.clone());
                } else {
                    inodes.insert(inode, name.clone());
                }
            }
        }
        let mut env_obj = BTreeMap::new();
        env_obj.insert("version".to_string(), JsonValue::Int(1));
        env_obj.insert(
            "aliases".to_string(),
            JsonValue::Object(
                aliases
                    .iter()
                    .map(|(k, v)| (k.clone(), JsonValue::Str(v.clone())))
                    .collect(),
            ),
        );
        let mut updated_raw = parsed.raw.clone();
        updated_raw.insert("archive".to_string(), JsonValue::Object(env_obj));
        let serialized = format!(
            "{}\n",
            to_python_sorted_json(&JsonValue::Object(updated_raw))
        );
        metadata = serialized.into_bytes();
        parsed = parse_archive_manifest(&metadata, max_bytes)?;
    }

    let dest_parent = destination
        .parent()
        .ok_or("destination missing parent directory")?;
    fs::create_dir_all(dest_parent)
        .map_err(|e| format!("cannot create destination directory: {e}"))?;
    let pending = dest_parent.join(format!(
        ".tmp-workspace-pack-{}-{}",
        std::process::id(),
        now_epoch_ns()
    ));

    let pack_res = (|| -> Result<(), String> {
        let out_file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&pending)
            .map_err(|e| format!("cannot create pending archive: {e}"))?;
        let mut cmd = if compact {
            let mut c = Command::new("zstd");
            c.args(["-q", "-3", "-T1", "--zstd=wlog=23", "--check", "-c"]);
            c.env_remove("ZSTD_CLEVEL").env_remove("ZSTD_NBTHREADS");
            c
        } else {
            let mut c = Command::new("gzip");
            c.args(["-n", "-1", "-c"]);
            c.env_remove("GZIP");
            c
        };
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::from(out_file))
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("failed to spawn archive compressor: {e}"))?;

        let stream_res = (|| -> Result<(), String> {
            let mut non_alias_sources: Vec<(usize, PathBuf, u64, Option<&str>)> = Vec::new();
            for (index, (name, expected)) in parsed.files.iter().enumerate() {
                if aliases.contains_key(name) {
                    continue;
                }
                let src_p = safe_target_child(&target_root, name)?;
                non_alias_sources.push((index, src_p, expected.bytes, expected.sha256.as_deref()));
            }
            let pre_stats = if compact {
                let paths: Vec<PathBuf> = non_alias_sources.iter().map(|(_, p, _, _)| p.clone()).collect();
                let hashed = batch_sha256_regular_files(&paths).map_err(|_| {
                    "compact archive source checksum or size changed while packing".to_string()
                })?;
                let mut stats = Vec::with_capacity(hashed.len());
                for ((_, _, exp_bytes, exp_sha), (actual_sha, snap)) in
                    non_alias_sources.iter().zip(hashed.into_iter())
                {
                    if snap.bytes != *exp_bytes || Some(actual_sha.as_str()) != *exp_sha {
                        return Err(
                            "compact archive source checksum or size changed while packing"
                                .to_string(),
                        );
                    }
                    stats.push(snap);
                }
                Some(stats)
            } else {
                None
            };

            let raw_stdin = child.stdin.take().ok_or("compressor stdin unavailable")?;
            let mut stdin = BufWriter::with_capacity(256 * 1024, raw_stdin);
            let mut consumed: u64 = 0;
            let mf_hdr = build_ustar_reg_header("manifest.json", metadata.len() as u64, 0o600)?;
            stdin
                .write_all(&mf_hdr)
                .and_then(|()| stdin.write_all(&metadata))
                .map_err(|e| format!("failed writing manifest to compressor: {e}"))?;
            consumed += (TAR_BLOCKSIZE + metadata.len()) as u64;
            consumed += write_tar_padding(&mut stdin, metadata.len() as u64)?;

            let mut buf = vec![0u8; 256 * 1024];
            for (pos, (index, src_p, exp_bytes, _)) in non_alias_sources.iter().enumerate() {
                let mut src_f = File::open(src_p)
                    .map_err(|e| format!("cannot open staged file '{}': {e}", src_p.display()))?;
                if let Some(ref stats) = pre_stats {
                    let cur = src_f
                        .metadata()
                        .map_err(|e| format!("cannot stat staged file '{}': {e}", src_p.display()))?;
                    if file_stat_snapshot(&cur) != stats[pos] {
                        return Err(
                            "compact archive source checksum or size changed while packing"
                                .to_string(),
                        );
                    }
                }
                let member_name = format!("files/{index:06}");
                let hdr = build_ustar_reg_header(&member_name, *exp_bytes, 0o600)?;
                stdin
                    .write_all(&hdr)
                    .map_err(|e| format!("failed writing member header: {e}"))?;
                consumed += TAR_BLOCKSIZE as u64;

                let mut remaining = *exp_bytes;
                while remaining > 0 {
                    let want =
                        usize::try_from(remaining.min(buf.len() as u64)).unwrap_or(buf.len());
                    let n = src_f
                        .read(&mut buf[..want])
                        .map_err(|e| format!("error reading staged source: {e}"))?;
                    if n == 0 {
                        return Err(
                            "compact archive source checksum or size changed while packing"
                                .to_string(),
                        );
                    }
                    stdin
                        .write_all(&buf[..n])
                        .map_err(|e| format!("failed streaming payload to compressor: {e}"))?;
                    remaining -= n as u64;
                }
                let mut extra_byte = [0u8; 1];
                let grew = src_f
                    .read(&mut extra_byte)
                    .map_err(|e| format!("error checking EOF: {e}"))?
                    > 0;
                if grew {
                    return Err(
                        "compact archive source checksum or size changed while packing".to_string(),
                    );
                }
                if let Some(ref stats) = pre_stats {
                    let post = src_f
                        .metadata()
                        .map_err(|e| format!("cannot stat staged file '{}': {e}", src_p.display()))?;
                    if file_stat_snapshot(&post) != stats[pos] {
                        return Err(
                            "compact archive source checksum or size changed while packing"
                                .to_string(),
                        );
                    }
                }
                consumed += *exp_bytes;
                consumed += write_tar_padding(&mut stdin, *exp_bytes)?;
            }
            write_tar_record_termination(&mut stdin, consumed)?;
            stdin
                .flush()
                .map_err(|e| format!("compressor flush failed: {e}"))
        })();

        if let Err(err) = stream_res {
            let _ = child.kill();
            let _ = child.wait();
            return Err(err);
        }
        let status = child
            .wait()
            .map_err(|e| format!("compressor wait failed: {e}"))?;
        if !status.success() {
            return Err("compact workspace archive compression failed".to_string());
        }
        fs::rename(&pending, destination)
            .map_err(|e| format!("failed to finalize archive destination: {e}"))
    })();

    if pack_res.is_err() {
        let _ = fs::remove_file(&pending);
    }
    pack_res?;

    let archive_bytes = fs::metadata(destination)
        .map_err(|e| format!("cannot stat packed archive: {e}"))?
        .len();
    let mut rep = build_archive_stats(&parsed, compact);
    rep.insert(
        "archive_bytes".to_string(),
        JsonValue::Int(i64::try_from(archive_bytes).unwrap_or(i64::MAX)),
    );
    rep.insert(
        "pack_seconds".to_string(),
        JsonValue::NumberRaw(format!("{:.3}", started.elapsed().as_secs_f64())),
    );
    Ok(JsonValue::Object(rep))
}

#[cfg(target_os = "linux")]
mod linux_page_cache {
    use std::fs::{File, OpenOptions};
    use std::os::unix::fs::OpenOptionsExt as _;
    use std::os::unix::io::AsRawFd as _;
    use std::path::{Path, PathBuf};

    const SYNC_FILE_RANGE_WAIT_BEFORE: u32 = 1;
    const SYNC_FILE_RANGE_WRITE: u32 = 2;
    const POSIX_FADV_DONTNEED: i32 = 4;
    const O_NOFOLLOW: i32 = 0x20000;
    const MIN_ADVISE_BYTES: u64 = 64 * 1024;
    const WINDOW_BYTES: u64 = 128 * 1024 * 1024;

    unsafe extern "C" {
        fn sync_file_range(fd: i32, offset: i64, nbytes: i64, flags: u32) -> i32;
        fn posix_fadvise(fd: i32, offset: i64, len: i64, advice: i32) -> i32;
    }

    pub struct LaggedPageCacheReleaser {
        prev_window: Vec<PathBuf>,
        current_window: Vec<PathBuf>,
        current_bytes: u64,
    }

    impl LaggedPageCacheReleaser {
        pub fn new() -> Self {
            Self {
                prev_window: Vec::new(),
                current_window: Vec::new(),
                current_bytes: 0,
            }
        }

        pub fn record_written(&mut self, path: PathBuf, file: &File, bytes: u64) {
            if bytes < MIN_ADVISE_BYTES {
                return;
            }
            let fd = file.as_raw_fd();
            // Kick off asynchronous writeback without blocking the unpack stream.
            unsafe {
                let _ = sync_file_range(fd, 0, 0, SYNC_FILE_RANGE_WRITE);
            }
            self.current_window.push(path);
            self.current_bytes = self.current_bytes.saturating_add(bytes);
            if self.current_bytes >= WINDOW_BYTES {
                self.drain_prev();
                std::mem::swap(&mut self.prev_window, &mut self.current_window);
                self.current_bytes = 0;
            }
        }

        fn evict_path(path: &Path) {
            let Ok(f) = OpenOptions::new()
                .read(true)
                .custom_flags(O_NOFOLLOW)
                .open(path)
            else {
                return;
            };
            let fd = f.as_raw_fd();
            unsafe {
                let _ = sync_file_range(fd, 0, 0, SYNC_FILE_RANGE_WAIT_BEFORE);
                let _ = posix_fadvise(fd, 0, 0, POSIX_FADV_DONTNEED);
            }
        }

        fn drain_prev(&mut self) {
            for path in self.prev_window.drain(..) {
                Self::evict_path(&path);
            }
        }

        pub fn finish(mut self) {
            self.drain_prev();
            for path in self.current_window.drain(..) {
                Self::evict_path(&path);
            }
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod linux_page_cache {
    use std::fs::File;
    use std::path::PathBuf;

    pub struct LaggedPageCacheReleaser;

    impl LaggedPageCacheReleaser {
        pub fn new() -> Self {
            Self
        }

        pub fn record_written(&mut self, _path: PathBuf, _file: &File, _bytes: u64) {}

        pub fn finish(self) {}
    }
}

pub fn unpack_workspace_archive(
    archive: &Path,
    destination: &Path,
    max_bytes: u64,
) -> Result<JsonValue, String> {
    unpack_workspace_archive_verified(archive, destination, max_bytes).map(|(rep, _)| rep)
}

pub(crate) fn unpack_workspace_archive_verified(
    archive: &Path,
    destination: &Path,
    max_bytes: u64,
) -> Result<(JsonValue, cargo_target_restore::VerifiedUnpack), String> {
    let started = Instant::now();
    let maximum = max_bytes
        .saturating_add(MANIFEST_BYTES as u64)
        .saturating_add((MAX_FILES * 1024) as u64);
    let arch_meta = fs::symlink_metadata(archive)
        .map_err(|_| "workspace archive is missing, unsafe or too large".to_string())?;
    if arch_meta.file_type().is_symlink()
        || !arch_meta.is_file()
        || arch_meta.len() == 0
        || arch_meta.len() > maximum
    {
        return Err("workspace archive is missing, unsafe or too large".to_string());
    }
    let dst_meta = fs::symlink_metadata(destination)
        .map_err(|_| "workspace archive requires an empty real extraction directory".to_string())?;
    if dst_meta.file_type().is_symlink()
        || !dst_meta.is_dir()
        || fs::read_dir(destination)
            .map_err(|_| {
                "workspace archive requires an empty real extraction directory".to_string()
            })?
            .next()
            .is_some()
    {
        return Err("workspace archive requires an empty real extraction directory".to_string());
    }

    let mut magic = [0u8; 4];
    {
        let mut f = File::open(archive)
            .map_err(|e| format!("cannot open archive '{}': {e}", archive.display()))?;
        let n = f
            .read(&mut magic)
            .map_err(|e| format!("cannot read archive magic: {e}"))?;
        if n < 2 {
            return Err("unsupported workspace archive compression".to_string());
        }
    }
    let compact = if magic == [0x28, 0xb5, 0x2f, 0xfd] {
        validate_zstd_single_frame(archive, maximum.saturating_add(TAR_RECORDSIZE as u64))?;
        true
    } else if magic[..2] == [0x1f, 0x8b] {
        false
    } else {
        return Err("unsupported workspace archive compression".to_string());
    };

    let src_file = File::open(archive)
        .map_err(|e| format!("cannot open archive '{}': {e}", archive.display()))?;
    let mut cmd = if compact {
        let mut c = Command::new("zstd");
        c.args(["-q", "-d", "-c", "-M64MiB", "--check", "--no-pass-through"]);
        c.env_remove("ZSTD_CLEVEL").env_remove("ZSTD_NBTHREADS");
        c
    } else {
        let mut c = Command::new("gzip");
        c.args(["-d", "-c"]);
        c.env_remove("GZIP");
        c
    };
    let mut child = cmd
        .stdin(Stdio::from(src_file))
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("failed to spawn archive decompressor: {e}"))?;

    let unpack_res = (|| -> Result<(ParsedArchiveManifest, cargo_target_restore::VerifiedUnpack), String> {
        use std::os::unix::fs::MetadataExt as _;

        let mut stdout = child
            .stdout
            .take()
            .ok_or("decompressor stdout unavailable")?;
        let mf_size = read_checked_ustar_header(&mut stdout, "manifest.json")?;
        if mf_size == 0 || mf_size > MANIFEST_BYTES as u64 {
            return Err("cache manifest exceeds its byte limit".to_string());
        }
        let mut metadata = vec![0u8; usize::try_from(mf_size).unwrap_or(0)];
        read_exact_or_truncated(&mut stdout, &mut metadata)?;
        let manifest_sha256 = sha256_hex(&metadata);
        let parsed = parse_archive_manifest(&metadata, max_bytes)?;
        if compact != parsed.aliases.is_some() {
            return Err("workspace archive compression and manifest format differ".to_string());
        }
        let pad_mf = read_checked_tar_padding(&mut stdout, mf_size)?;
        let mut consumed = (TAR_BLOCKSIZE as u64) + mf_size + pad_mf;

        fs::write(destination.join("manifest.json"), &metadata)
            .map_err(|e| format!("failed to write extracted manifest.json: {e}"))?;

        let target_root = destination.join("target");
        let empty_aliases = BTreeMap::new();
        let aliases = parsed.aliases.as_ref().unwrap_or(&empty_aliases);
        let mut buf = vec![0u8; 256 * 1024];
        let mut verified_files: BTreeMap<String, cargo_target_restore::VerifiedFileMeta> =
            BTreeMap::new();
        let mut releaser = linux_page_cache::LaggedPageCacheReleaser::new();

        for (index, (name, expected)) in parsed.files.iter().enumerate() {
            let out_p = safe_target_child(&target_root, name)?;
            if let Some(parent) = out_p.parent() {
                fs::create_dir_all(parent).map_err(|e| format!("cannot create parent dir: {e}"))?;
            }
            if let Some(canon_rel) = aliases.get(name) {
                let canon_p = safe_target_child(&target_root, canon_rel)?;
                fs::hard_link(&canon_p, &out_p)
                    .map_err(|e| format!("hard_link failed for '{name}': {e}"))?;
                if let Some(canon_meta) = verified_files.get(canon_rel).cloned() {
                    verified_files.insert(
                        name.clone(),
                        cargo_target_restore::VerifiedFileMeta {
                            dev: canon_meta.dev,
                            ino: canon_meta.ino,
                            bytes: expected.bytes,
                            mode: expected.mode,
                        },
                    );
                }
                continue;
            }
            let expected_member = format!("files/{index:06}");
            let hdr_size = read_checked_ustar_header(&mut stdout, &expected_member)?;
            if hdr_size != expected.bytes {
                return Err(
                    "workspace archive member differs from the bounded manifest size".to_string(),
                );
            }
            let mut hasher = compact.then(Sha256::new);
            let out_f = {
                let out_f = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&out_p)
                    .map_err(|e| {
                        format!("cannot create extracted file '{}': {e}", out_p.display())
                    })?;
                let mut writer = BufWriter::with_capacity(256 * 1024, out_f);
                let mut remaining = hdr_size;
                while remaining > 0 {
                    let chunk =
                        usize::try_from(remaining.min(buf.len() as u64)).unwrap_or(buf.len());
                    read_exact_or_truncated(&mut stdout, &mut buf[..chunk])?;
                    if let Some(ref mut h) = hasher {
                        h.update(&buf[..chunk]);
                    }
                    writer
                        .write_all(&buf[..chunk])
                        .map_err(|e| format!("write error: {e}"))?;
                    remaining -= chunk as u64;
                }
                writer
                    .into_inner()
                    .map_err(|e| format!("write flush error: {}", e.error()))?
            };
            if let Some(h) = hasher {
                let actual_sha = digest_to_hex(&h.finalize());
                if Some(actual_sha.as_str()) != expected.sha256.as_deref() {
                    return Err("compact archive payload checksum mismatch".to_string());
                }
            }
            apply_mode(&out_p, expected.mode)?;
            set_handle_mtime(
                &out_p,
                &out_f,
                if compact { expected.mtime_ns } else { None },
            )?;
            let meta = out_f
                .metadata()
                .map_err(|e| format!("cannot stat extracted file '{}': {e}", out_p.display()))?;
            verified_files.insert(
                name.clone(),
                cargo_target_restore::VerifiedFileMeta {
                    dev: meta.dev(),
                    ino: meta.ino(),
                    bytes: expected.bytes,
                    mode: expected.mode,
                },
            );
            releaser.record_written(out_p, &out_f, hdr_size);
            let pad = read_checked_tar_padding(&mut stdout, hdr_size)?;
            consumed += (TAR_BLOCKSIZE as u64) + hdr_size + pad;
        }

        verify_tar_record_termination(&mut stdout, consumed)?;
        releaser.finish();

        let mut dir_names: Vec<(&String, &EntryMeta)> = parsed.directories.iter().collect();
        dir_names.sort_by_key(|(n, _)| n.split('/').count());
        for (dname, _) in &dir_names {
            let dp = safe_target_child(&target_root, dname)?;
            fs::create_dir_all(&dp).map_err(|e| format!("mkdir failed: {e}"))?;
        }
        for (dname, dmeta) in dir_names.into_iter().rev() {
            let dp = safe_target_child(&target_root, dname)?;
            apply_mtime_then_mode(&dp, dmeta.mode, if compact { dmeta.mtime_ns } else { None })?;
        }
        Ok((
            parsed,
            cargo_target_restore::VerifiedUnpack {
                manifest_sha256,
                verified_files,
            },
        ))
    })();

    let (parsed, verified) = match unpack_res {
        Ok(p) => {
            let status = match child.wait() {
                Ok(st) => st,
                Err(e) => {
                    clear_dir_entries(destination);
                    return Err(format!("decompressor wait failed: {e}"));
                }
            };
            if !status.success() {
                clear_dir_entries(destination);
                return Err(
                    "compact workspace archive decompression or checksum failed".to_string()
                );
            }
            p
        }
        Err(err) => {
            let _ = child.kill();
            let _ = child.wait();
            clear_dir_entries(destination);
            return Err(err);
        }
    };

    let mut rep = build_archive_stats(&parsed, compact);
    rep.insert(
        "archive_bytes".to_string(),
        JsonValue::Int(i64::try_from(arch_meta.len()).unwrap_or(i64::MAX)),
    );
    rep.insert(
        "unpack_seconds".to_string(),
        JsonValue::NumberRaw(format!("{:.3}", started.elapsed().as_secs_f64())),
    );
    Ok((JsonValue::Object(rep), verified))
}

#[cfg(unix)]
type UploadIdentity = (u64, u64, u64, i64, i64, u32, u64);

#[cfg(unix)]
fn upload_file_identity(archive: &Path) -> Result<UploadIdentity, String> {
    use std::os::unix::fs::MetadataExt as _;
    let m = fs::symlink_metadata(archive)
        .map_err(|_| "workspace cache upload requires one nonempty regular file".to_string())?;
    if m.file_type().is_symlink() || !m.is_file() || m.nlink() != 1 || m.len() == 0 {
        return Err("workspace cache upload requires one nonempty regular file".to_string());
    }
    let mtime_ns = m
        .mtime()
        .saturating_mul(1_000_000_000)
        .saturating_add(m.mtime_nsec());
    let ctime_ns = m
        .ctime()
        .saturating_mul(1_000_000_000)
        .saturating_add(m.ctime_nsec());
    Ok((
        m.dev(),
        m.ino(),
        m.len(),
        mtime_ns,
        ctime_ns,
        m.mode(),
        m.nlink(),
    ))
}

#[cfg(not(unix))]
fn upload_file_identity(archive: &Path) -> Result<u64, String> {
    let m = fs::symlink_metadata(archive)
        .map_err(|_| "workspace cache upload requires one nonempty regular file".to_string())?;
    if m.file_type().is_symlink() || !m.is_file() || m.len() == 0 {
        return Err("workspace cache upload requires one nonempty regular file".to_string());
    }
    Ok(m.len())
}

fn compute_relpath_posix(target: &Path, base: &Path) -> Result<String, String> {
    let t_comps: Vec<Component<'_>> = target.components().collect();
    let b_comps: Vec<Component<'_>> = base.components().collect();
    if t_comps.first() != b_comps.first() {
        return Err("workspace cache path is outside the upload size contract".to_string());
    }
    let common = t_comps
        .iter()
        .zip(b_comps.iter())
        .take_while(|(a, b)| a == b)
        .count();
    let mut parts: Vec<String> = Vec::new();
    for _ in common..b_comps.len() {
        parts.push("..".to_string());
    }
    for comp in &t_comps[common..] {
        let s = comp.as_os_str().to_str().ok_or("non-UTF8 archive path")?;
        parts.push(s.to_string());
    }
    if parts.is_empty() {
        Ok(".".to_string())
    } else {
        Ok(parts.join("/"))
    }
}

pub fn measure_upload_bound(archive: &Path, root: &Path) -> Result<JsonValue, String> {
    if std::env::var_os("TAR_OPTIONS").is_some_and(|v| !v.is_empty())
        || std::env::var_os("GZIP").is_some_and(|v| !v.is_empty())
    {
        return Err(
            "custom tar/gzip options are outside the cache upload size contract".to_string(),
        );
    }
    let tar_ver_out = Command::new("tar")
        .arg("--version")
        .output()
        .map_err(|e| format!("failed to run tar --version: {e}"))?;
    let tar_ver = String::from_utf8_lossy(&tar_ver_out.stdout);
    if !tar_ver.lines().next().unwrap_or("").contains("GNU tar") {
        return Err("workspace cache upload sizing requires GNU tar".to_string());
    }
    let gz_ver_out = Command::new("gzip")
        .arg("--version")
        .output()
        .map_err(|e| format!("failed to run gzip --version: {e}"))?;
    let gz_ver = String::from_utf8_lossy(&gz_ver_out.stdout);
    let gz_first = gz_ver.lines().next().unwrap_or("");
    let gz_prefix_ok = gz_first
        .strip_prefix("gzip ")
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|ver| ver.split_once('.'))
        .is_some_and(|(maj, min)| {
            !maj.is_empty()
                && maj.bytes().all(|b| b.is_ascii_digit())
                && !min.is_empty()
                && min
                    .bytes()
                    .take_while(|b| *b != b'.')
                    .all(|b| b.is_ascii_digit())
        });
    if !gz_prefix_ok || !gz_ver.contains("Free Software Foundation") {
        return Err("workspace cache upload sizing requires GNU gzip".to_string());
    }

    let workspace = match std::env::var_os("GITHUB_WORKSPACE").filter(|v| !v.is_empty()) {
        Some(ws) => fs::canonicalize(ws).map_err(|e| format!("invalid GITHUB_WORKSPACE: {e}"))?,
        None => fs::canonicalize(root).map_err(|e| format!("invalid workspace root: {e}"))?,
    };
    let archive_abs = if archive.is_absolute() {
        archive.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|e| e.to_string())?
            .join(archive)
    };
    let relative = compute_relpath_posix(&archive_abs, &workspace)?;
    if relative.len() > 4096
        || relative.starts_with('-')
        || relative.chars().any(|c| (c as u32) < 32)
    {
        return Err("workspace cache path is outside the upload size contract".to_string());
    }
    let before = upload_file_identity(&archive_abs)?;

    let tmp_dir = std::env::temp_dir().join(format!(
        "oasis7-ci-wrapper-{}-{}",
        std::process::id(),
        now_epoch_ns()
    ));
    fs::create_dir_all(&tmp_dir).map_err(|e| format!("cannot create temp dir: {e}"))?;
    let manifest_txt = tmp_dir.join("manifest.txt");
    let total_res = (|| -> Result<i64, String> {
        fs::write(&manifest_txt, format!("{relative}\n"))
            .map_err(|e| format!("cannot write wrapper manifest: {e}"))?;
        let mut child = Command::new("tar")
            .args([
                "--posix",
                "-cf",
                "-",
                "--exclude",
                "cache.tzst",
                "-P",
                "-C",
                workspace.to_str().ok_or("non-UTF8 workspace")?,
                "--files-from",
                manifest_txt.to_str().ok_or("non-UTF8 manifest")?,
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("failed to spawn GNU tar: {e}"))?;
        let mut stdout = child.stdout.take().ok_or("tar stdout unavailable")?;
        let mut total: i64 = 0;
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = stdout
                .read(&mut buf)
                .map_err(|e| format!("tar read failed: {e}"))?;
            if n == 0 {
                break;
            }
            total += i64::try_from(n).unwrap_or(0);
        }
        let st = child.wait().map_err(|e| format!("tar wait failed: {e}"))?;
        if !st.success() {
            return Err("GNU tar cache wrapper sizing failed".to_string());
        }
        Ok(total)
    })();
    let _ = fs::remove_dir_all(&tmp_dir);
    let total = total_res?;

    if upload_file_identity(&archive_abs)? != before {
        return Err("workspace cache archive changed during upload sizing".to_string());
    }
    let bounded_tar = total + (TAR_RECORDSIZE as i64);
    let extra_small = (((128i64 << 10) - bounded_tar).max(0)) >> 11;
    let zstd = bounded_tar + (bounded_tar >> 8) + extra_small;
    let gzip_bound = bounded_tar + 5 * ((bounded_tar + 16_383) / 16_384 + 1) + 18;
    let upload_bound_bytes = zstd.max(gzip_bound);

    let mut out = BTreeMap::new();
    out.insert("outer_tar_bytes".to_string(), JsonValue::Int(total));
    out.insert(
        "outer_tar_bound_bytes".to_string(),
        JsonValue::Int(bounded_tar),
    );
    out.insert("outer_zstd_bound_bytes".to_string(), JsonValue::Int(zstd));
    out.insert(
        "outer_gzip_bound_bytes".to_string(),
        JsonValue::Int(gzip_bound),
    );
    out.insert(
        "upload_bound_bytes".to_string(),
        JsonValue::Int(upload_bound_bytes),
    );
    Ok(JsonValue::Object(out))
}


fn run_unpack_restore(args: &[String]) -> Result<(), String> {
    let started = Instant::now();
    let mut archive_path: Option<PathBuf> = None;
    let mut dest_dir: Option<PathBuf> = None;
    let mut root_dir: Option<PathBuf> = None;
    let mut max_bytes = DEFAULT_STAGING_BYTES;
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
            "--archive" => archive_path = Some(PathBuf::from(next_val(&mut i, flag)?)),
            "--destination" => dest_dir = Some(PathBuf::from(next_val(&mut i, flag)?)),
            "--root" => root_dir = Some(PathBuf::from(next_val(&mut i, flag)?)),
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
            other => return Err(format!("unknown argument '{other}' for unpack-restore")),
        }
        i += 1;
    }
    let ap = archive_path.ok_or("--archive <path> is required")?;
    let dst = dest_dir.ok_or("--destination <dir> is required")?;
    let root_in = root_dir.ok_or("--root <dir> is required")?;

    let (unpack_rep, verified) = unpack_workspace_archive_verified(&ap, &dst, max_bytes)?;
    let mut report = BTreeMap::new();
    if let JsonValue::Object(map) = unpack_rep {
        report.extend(map);
    }
    report.insert("verified_unpack".to_string(), JsonValue::Bool(true));

    match cargo_target_restore::restore_with_verified_unpack(
        &root_in,
        &dst,
        max_bytes,
        consume_source,
        &cargo_roots,
        &unrelated_members,
        &mut report,
        Some(&verified),
        set_mtime_ns,
    ) {
        Ok(()) => {
            report.insert("restored".to_string(), JsonValue::Bool(true));
            report.insert(
                "elapsed_seconds".to_string(),
                JsonValue::NumberRaw(format!("{:.3}", started.elapsed().as_secs_f64())),
            );
            println!("{}", JsonValue::Object(report).to_compact_json());
            Ok(())
        }
        Err(reason) => {
            report.insert("restored".to_string(), JsonValue::Bool(false));
            report.insert("reason".to_string(), JsonValue::Str(reason.clone()));
            report.insert(
                "elapsed_seconds".to_string(),
                JsonValue::NumberRaw(format!("{:.3}", started.elapsed().as_secs_f64())),
            );
            println!("{}", JsonValue::Object(report).to_compact_json());
            Err(reason)
        }
    }
}

pub fn cmd_cache_archive(args: &[String]) -> i32 {
    let result = match args.first().map(String::as_str) {
        Some("target-record") => cargo_target_cache::run_target_record(&args[1..]),
        Some("target-stage") => crate::cargo_target_stage::run_target_stage(&args[1..]),
        Some("target-restore") => cargo_target_restore::run_target_restore(&args[1..]),
        Some("unpack-restore") => run_unpack_restore(&args[1..]),
        Some("scan-bin-deps") => cargo_build_observer::run_scan_bin_deps(&args[1..]),
        Some("parse-build-stream") => cargo_build_observer::run_parse_build_stream(&args[1..]),
        _ => run_cache_archive(args),
    };
    match result {
        Ok(()) => 0,
        Err(msg) => {
            eprintln!("ci-cache-archive: {msg}");
            1
        }
    }
}

fn run_cache_archive(args: &[String]) -> Result<(), String> {
    let Some(subcmd) = args.first().map(String::as_str) else {
        return Err(
            "missing subcommand (expected validate-manifest|validate-zstd-frame|pack|unpack|unpack-restore|upload-bound|target-record|target-stage|target-restore|scan-bin-deps|parse-build-stream)"
                .to_string(),
        );
    };
    let mut staged_dir: Option<PathBuf> = None;
    let mut archive_path: Option<PathBuf> = None;
    let mut dest_dir: Option<PathBuf> = None;
    let mut manifest_path: Option<PathBuf> = None;
    let mut root_dir = PathBuf::from(".");
    let mut max_bytes = DEFAULT_STAGING_BYTES;
    let mut max_expanded: Option<u64> = None;
    let mut compact = false;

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
            "--staged" => staged_dir = Some(PathBuf::from(next_val(&mut i, flag)?)),
            "--archive" => archive_path = Some(PathBuf::from(next_val(&mut i, flag)?)),
            "--destination" => dest_dir = Some(PathBuf::from(next_val(&mut i, flag)?)),
            "--manifest" => manifest_path = Some(PathBuf::from(next_val(&mut i, flag)?)),
            "--root" => root_dir = PathBuf::from(next_val(&mut i, flag)?),
            "--max-bytes" => {
                max_bytes = next_val(&mut i, flag)?
                    .parse::<u64>()
                    .map_err(|_| "invalid --max-bytes integer".to_string())?;
            }
            "--max-expanded" => {
                max_expanded = Some(
                    next_val(&mut i, flag)?
                        .parse::<u64>()
                        .map_err(|_| "invalid --max-expanded integer".to_string())?,
                );
            }
            "--compact" => compact = true,
            other => {
                return Err(format!(
                    "unknown argument '{other}' for cache-archive {subcmd}"
                ));
            }
        }
        i += 1;
    }

    match subcmd {
        "validate-manifest" => {
            let mp = manifest_path.ok_or("--manifest <path> is required")?;
            let raw = fs::read(&mp).map_err(|e| format!("cannot read manifest: {e}"))?;
            let parsed = parse_archive_manifest(&raw, max_bytes)?;
            let stats = build_archive_stats(&parsed, compact || parsed.aliases.is_some());
            println!("{}", JsonValue::Object(stats).to_compact_json());
            Ok(())
        }
        "validate-zstd-frame" => {
            let ap = archive_path.ok_or("--archive <path> is required")?;
            let me = max_expanded.unwrap_or_else(|| {
                max_bytes
                    .saturating_add(MANIFEST_BYTES as u64)
                    .saturating_add((MAX_FILES * 1024 + TAR_RECORDSIZE) as u64)
            });
            validate_zstd_single_frame(&ap, me)?;
            println!("{{\"valid\":true}}");
            Ok(())
        }
        "pack" => {
            let st = staged_dir.ok_or("--staged <dir> is required")?;
            let ap = archive_path.ok_or("--archive <path> is required")?;
            let rep = pack_workspace_archive(&st, &ap, max_bytes, compact)?;
            println!("{}", rep.to_compact_json());
            Ok(())
        }
        "unpack" => {
            let ap = archive_path.ok_or("--archive <path> is required")?;
            let dst = dest_dir.ok_or("--destination <dir> is required")?;
            let rep = unpack_workspace_archive(&ap, &dst, max_bytes)?;
            println!("{}", rep.to_compact_json());
            Ok(())
        }
        "upload-bound" => {
            let ap = archive_path.ok_or("--archive <path> is required")?;
            let rep = measure_upload_bound(&ap, &root_dir)?;
            println!("{}", rep.to_compact_json());
            Ok(())
        }
        other => Err(format!("unknown cache-archive subcommand '{other}'")),
    }
}
