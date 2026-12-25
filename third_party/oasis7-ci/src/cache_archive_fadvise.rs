//! Linux lagged writeback and page-cache eviction helper plus fused `unpack-restore` CLI.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::time::Instant;

use crate::cache_archive::{
    DEFAULT_STAGING_BYTES, cargo_target_restore, unpack_workspace_archive_verified,
};
use crate::cargo_target_fs::set_mtime_ns;
use super::JsonValue;

#[cfg(target_os = "linux")]
pub mod linux_page_cache {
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

        pub fn kick_writeback(file: &File, bytes: u64) {
            if bytes < MIN_ADVISE_BYTES {
                return;
            }
            let fd = file.as_raw_fd();
            // Kick off asynchronous writeback without blocking the unpack stream.
            unsafe {
                let _ = sync_file_range(fd, 0, 0, SYNC_FILE_RANGE_WRITE);
            }
        }

        pub fn evict_verified(&self, path: &Path, bytes: u64) {
            if bytes >= MIN_ADVISE_BYTES {
                Self::evict_path(path);
            }
        }

        pub fn record_written(&mut self, path: PathBuf, file: &File, bytes: u64) {
            if bytes < MIN_ADVISE_BYTES {
                return;
            }
            Self::kick_writeback(file, bytes);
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
pub mod linux_page_cache {
    use std::fs::File;
    use std::path::{Path, PathBuf};

    pub struct LaggedPageCacheReleaser;

    impl LaggedPageCacheReleaser {
        pub fn new() -> Self {
            Self
        }

        pub fn kick_writeback(_file: &File, _bytes: u64) {}

        pub fn evict_verified(&self, _path: &Path, _bytes: u64) {}

        pub fn record_written(&mut self, _path: PathBuf, _file: &File, _bytes: u64) {}

        pub fn finish(self) {}
    }
}


pub(crate) const COMPACT_VERIFY_BATCH_BYTES: u64 = 128 * 1024 * 1024;
pub(crate) type PendingCompactVerify = (PathBuf, Option<String>, u64, u64, u64, u32);

pub(crate) fn flush_compact_verify_batch(
    pending: &mut Vec<PendingCompactVerify>,
    pending_bytes: &mut u64,
    releaser: &linux_page_cache::LaggedPageCacheReleaser,
) -> Result<(), String> {
    if pending.is_empty() {
        return Ok(());
    }
    let paths: Vec<PathBuf> = pending.iter().map(|(p, ..)| p.clone()).collect();
    let computed = crate::cargo_target_fs::batch_sha256_regular_files(&paths)?;
    if computed.len() != pending.len() {
        return Err("compact archive payload checksum mismatch".to_string());
    }
    for ((path, expected_sha, dev, ino, bytes, mode), (actual_sha, stat)) in
        pending.drain(..).zip(computed)
    {
        if Some(actual_sha.as_str()) != expected_sha.as_deref()
            || stat.dev != dev
            || stat.ino != ino
            || stat.bytes != bytes
        {
            return Err("compact archive payload checksum mismatch".to_string());
        }
        super::apply_mode(&path, mode)?;
        releaser.evict_verified(&path, bytes);
    }
    *pending_bytes = 0;
    Ok(())
}

pub(crate) fn run_unpack_restore(args: &[String]) -> Result<(), String> {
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
