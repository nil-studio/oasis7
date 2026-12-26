//! Shard entry filter (`filter-entries`) and fail-closed test binary process runner (`run-shard`)
//! with wall-clock timeout, stdout/stderr capture/passthrough, libtest count verification,
//! process-group cleanup, and deterministic `results.jsonl` emission.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::json_lite::{JsonValue, jput, jput_str};
use crate::test_bundle::{
    BundleCliArgs, emit_cli_json_result, ensure_real_directory, is_executable_mode, jarr_strs,
    read_checked_json_object, read_checked_json_value, resolve_checked_existing_path,
    sha256_file_and_size, test_bundle_usage,
};
use crate::test_bundle_partition::{
    ParsedBundle, RunnableTestEntry, load_manifest_plan_policy, load_plan_and_policy,
};
use crate::test_bundle_planner::filter_bundle_entries;

const SUMMARY_LINE_CAP: usize = 4096;
const OVER_60S_THRESHOLD: Duration = Duration::from_secs(60);
static OWNER_SEQ: AtomicU64 = AtomicU64::new(1);

fn format_utc_iso8601_now() -> String {
    let dur = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or(Duration::ZERO);
    let (secs, millis) = (dur.as_secs(), dur.subsec_millis());
    let (days, rem) = ((secs / 86_400) as i64, secs % 86_400);
    let (hour, minute, second) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!("{year:04}-{m:02}-{d:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}

fn next_owner_marker() -> String {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    format!("o7ci-{}-{nanos:x}-{}", std::process::id(), OWNER_SEQ.fetch_add(1, Ordering::Relaxed))
}

#[derive(Default)]
struct LibtestLineCapture {
    line: Vec<u8>,
    discard_line: bool,
    summary: Option<(usize, usize, usize)>,
    over_60s_tests: Vec<String>,
    output_bytes: u64,
    serial_threshold: Option<Duration>,
    serial_active: Option<(String, Instant)>,
    serial_line_claimed: bool,
}

impl LibtestLineCapture {
    fn with_serial_threshold(serial_threshold: Option<Duration>) -> Self {
        Self { serial_threshold, ..Self::default() }
    }

    fn record_over_60s_test(&mut self, name: String) {
        if !self.over_60s_tests.contains(&name) {
            self.over_60s_tests.push(name);
        }
    }

    fn close_serial_active(&mut self, now: Instant) {
        if let Some((prev_name, started_at)) = self.serial_active.take()
            && let Some(thresh) = self.serial_threshold
            && now.saturating_duration_since(started_at) >= thresh
        {
            self.record_over_60s_test(prev_name);
        }
    }

    fn maybe_claim_serial_start(&mut self, now: Instant) {
        if self.serial_threshold.is_none() || self.discard_line || self.serial_line_claimed {
            return;
        }
        if let Some((name, is_ignored)) = parse_serial_test_start(&self.line) {
            self.close_serial_active(now);
            self.serial_line_claimed = true;
            if !is_ignored {
                self.serial_active = Some((name, now));
            }
        }
    }

    fn inspect_complete_line(&mut self, now: Instant) {
        if self.discard_line {
            return;
        }
        if self.serial_line_claimed && parse_serial_test_start(&self.line).is_some_and(|(_, ig)| ig) {
            self.serial_active = None;
        }
        if self.line == b"failures:" || contains_subslice(&self.line, b"test result:") {
            self.close_serial_active(now);
        }
        if contains_subslice(&self.line, b"test result:") {
            self.summary = parse_libtest_ok_summary(&self.line);
        } else if contains_subslice(&self.line, b"has been running for over 60 seconds")
            && let Some(name) = parse_libtest_over_60s_test(&self.line)
        {
            self.record_over_60s_test(name);
        }
    }

    fn feed(&mut self, chunk: &[u8]) {
        self.feed_at(chunk, Instant::now());
    }

    fn feed_at(&mut self, chunk: &[u8], now: Instant) {
        self.output_bytes = self.output_bytes.saturating_add(chunk.len() as u64);
        let parts: Vec<&[u8]> = chunk.split(|&b| b == b'\n').collect();
        for (idx, part) in parts.iter().enumerate() {
            let trimmed = part.strip_suffix(b"\r").unwrap_or(part);
            if !self.discard_line && self.line.len() + trimmed.len() <= SUMMARY_LINE_CAP {
                self.line.extend_from_slice(trimmed);
                self.maybe_claim_serial_start(now);
            } else {
                if contains_subslice(&self.line, b"test result:") || contains_subslice(trimmed, b"test result:") {
                    self.summary = None;
                }
                self.line.clear();
                self.discard_line = true;
            }
            if idx + 1 < parts.len() {
                self.inspect_complete_line(now);
                self.line.clear();
                self.discard_line = false;
                self.serial_line_claimed = false;
            }
        }
    }

    fn finish(&mut self) {
        self.finish_at(Instant::now());
    }

    fn finish_at(&mut self, now: Instant) {
        self.inspect_complete_line(now);
        self.close_serial_active(now);
        self.line.clear();
        self.serial_line_claimed = false;
    }
}

fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && haystack.len() >= needle.len() && haystack.windows(needle.len()).any(|w| w == needle)
}

fn normalize_libtest_case_name(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let base = trimmed.strip_suffix(" - should panic").unwrap_or(trimmed).trim();
    if base.is_empty() || base.chars().any(char::is_whitespace) { None } else { Some(base.to_string()) }
}

fn parse_libtest_over_60s_test(line: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(line).ok()?.trim();
    let raw = text.strip_prefix("test ")?.strip_suffix(" has been running for over 60 seconds")?;
    normalize_libtest_case_name(raw)
}

fn parse_serial_test_start(line: &[u8]) -> Option<(String, bool)> {
    let text = std::str::from_utf8(line).ok()?;
    let (raw_name, after_dots) = text.strip_prefix("test ")?.split_once(" ... ")?;
    let name = normalize_libtest_case_name(raw_name)?;
    let rem = after_dots.trim();
    Some((name, rem == "ignored" || rem.starts_with("ignored, ")))
}

fn effective_libtest_threads(default_threads: usize, entry: &RunnableTestEntry) -> usize {
    let mut th = default_threads.max(1);
    if let Some(raw) = entry.env.get("RUST_TEST_THREADS")
        && let Ok(parsed) = raw.trim().parse::<usize>()
        && parsed >= 1
    {
        th = parsed;
    }
    let mut i = 0usize;
    while i < entry.args.len() {
        let arg = entry.args[i].as_str();
        if let Some(val) = arg.strip_prefix("--test-threads=") {
            if let Ok(parsed) = val.trim().parse::<usize>()
                && parsed >= 1
            {
                th = parsed;
            }
        } else if arg == "--test-threads"
            && let Some(val) = entry.args.get(i + 1)
            && let Ok(parsed) = val.trim().parse::<usize>()
            && parsed >= 1
        {
            th = parsed;
            i += 1;
        }
        i += 1;
    }
    th
}

fn parse_libtest_ok_summary(line: &[u8]) -> Option<(usize, usize, usize)> {
    let text = std::str::from_utf8(line).ok()?;
    let rest = &text[text.find("test result: ok. ")? + "test result: ok. ".len()..];
    let (passed_s, after_p) = rest.split_once(" passed; ")?;
    let (failed_s, after_f) = after_p.split_once(" failed; ")?;
    let (ignored_s, _) = after_f.split_once(" ignored;")?;
    for tok in [passed_s, failed_s, ignored_s] {
        if tok.is_empty() || tok.len() > 20 || !tok.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
    }
    Some((passed_s.parse().ok()?, failed_s.parse().ok()?, ignored_s.parse().ok()?))
}

#[cfg(target_os = "linux")]
fn find_owned_linux_pids(marker: &str, pgrp: u32) -> Vec<u32> {
    use std::os::unix::fs::MetadataExt as _;
    let my_uid = fs::metadata("/proc/self").map(|m| m.uid()).ok();
    let Ok(rd) = fs::read_dir("/proc") else {
        return Vec::new();
    };
    let needle = format!("OASIS7_CI_PROCESS_OWNER={marker}");
    let mut found = Vec::new();
    for ent in rd.flatten() {
        let Some(pid) = ent.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else {
            continue;
        };
        let proc_dir = ent.path();
        if my_uid.is_some_and(|uid| fs::metadata(&proc_dir).map(|m| m.uid()).ok() != Some(uid)) {
            continue;
        }
        let Ok(stat_raw) = fs::read_to_string(proc_dir.join("stat")) else {
            continue;
        };
        let Some((_, tail)) = stat_raw.rsplit_once(')') else {
            continue;
        };
        let fields: Vec<&str> = tail.split_whitespace().collect();
        if fields.len() < 4 || fields[0] == "Z" {
            continue;
        }
        if fields[2].parse::<u32>().ok() != Some(pgrp) {
            let Ok(env_bytes) = fs::read(proc_dir.join("environ")) else {
                continue;
            };
            let owned = env_bytes.split(|&b| b == 0).any(|e| {
                e == needle.as_bytes()
                    || (e.starts_with(b"OASIS7_CI_PROCESS_ANCESTORS=")
                        && e["OASIS7_CI_PROCESS_ANCESTORS=".len()..].split(|&b| b == b':').any(|a| a == marker.as_bytes()))
            });
            if !owned {
                continue;
            }
        }
        found.push(pid);
    }
    found
}

fn cleanup_child_processes(child_pid: u32, marker: &str) -> (&'static str, bool) {
    #[cfg(target_os = "linux")]
    {
        if find_owned_linux_pids(marker, child_pid).is_empty() {
            return ("clean", false);
        }
        for sig in ["-TERM", "-KILL"] {
            let pending = find_owned_linux_pids(marker, child_pid);
            if pending.is_empty() {
                break;
            }
            let args: Vec<String> = std::iter::once(sig.to_string()).chain(pending.iter().map(u32::to_string)).collect();
            let _ = Command::new("/bin/kill").args(&args).stdout(Stdio::null()).stderr(Stdio::null()).status();
            thread::sleep(Duration::from_millis(80));
        }
        if find_owned_linux_pids(marker, child_pid).is_empty() { ("clean", true) } else { ("unresolved", true) }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (child_pid, marker);
        ("clean", false)
    }
}

pub struct RunShardOptions<'a> {
    pub bundle_dir: Option<&'a Path>,
    pub repo_root: &'a Path,
    pub results_path: &'a Path,
    pub log_dir: Option<&'a Path>,
    pub jobs: usize,
    pub timeout_override: Option<u64>,
    pub passthrough: bool,
    pub fail_fast: bool,
    pub forbid_over_60s: bool,
    pub over_60s_allowlist: BTreeSet<String>,
}

#[derive(Debug, Clone)]
pub struct ShardRunOutcome {
    pub passed: bool,
    pub total: usize,
    pub passed_count: usize,
    pub failed_names: Vec<String>,
    pub records: Vec<JsonValue>,
}

impl ShardRunOutcome {
    pub fn to_summary_json(&self) -> JsonValue {
        let mut m = BTreeMap::new();
        jput(&mut m, "passed", JsonValue::Bool(self.passed));
        jput(&mut m, "selected", JsonValue::Int(i64::try_from(self.total).unwrap_or(0)));
        jput(&mut m, "recorded", JsonValue::Int(i64::try_from(self.records.len()).unwrap_or(0)));
        jput(&mut m, "passed_count", JsonValue::Int(i64::try_from(self.passed_count).unwrap_or(0)));
        jput(&mut m, "failures", jarr_strs(self.failed_names.iter().cloned()));
        JsonValue::Object(m)
    }
}

struct PreparedExecution {
    entry: RunnableTestEntry,
    exe_path: PathBuf,
    cwd_path: PathBuf,
    lib_dir: Option<PathBuf>,
    full_tier_binary: bool,
}

fn is_full_tier_prefix(s: &str) -> bool {
    s.starts_with("required-risk-") || s.starts_with("required-full-fast-")
}

pub fn execute_runnable_entries(
    entries: &[RunnableTestEntry],
    parsed_bundle: Option<&ParsedBundle>,
    opts: &RunShardOptions<'_>,
) -> Result<ShardRunOutcome, String> {
    if entries.is_empty() {
        return Err("run-shard requires at least one runnable test entry".to_string());
    }
    if opts.jobs == 0 || opts.jobs > 64 {
        return Err(format!("invalid --jobs {} (expected 1..=64)", opts.jobs));
    }
    let cur_dir = std::env::current_dir().map_err(|e| format!("cannot read current_dir: {e}"))?;
    let abs_repo = if opts.repo_root.is_absolute() { opts.repo_root.to_path_buf() } else { cur_dir.join(opts.repo_root) };
    let abs_bundle = opts.bundle_dir.map(|b| if b.is_absolute() { b.to_path_buf() } else { cur_dir.join(b) });
    ensure_real_directory(&abs_repo, "repo-root")?;

    let lib_dir = match abs_bundle.as_deref() {
        Some(bdir) => {
            ensure_real_directory(bdir, "bundle directory")?;
            let cand = bdir.join("lib");
            match fs::symlink_metadata(&cand) {
                Ok(m) if m.file_type().is_symlink() => return Err(format!("symlink forbidden at '{}'", cand.display())),
                Ok(m) if m.file_type().is_dir() => Some(cand),
                _ => None,
            }
        }
        None => None,
    };

    let (mut prepared, mut verified_digests) = (Vec::with_capacity(entries.len()), BTreeSet::new());
    for entry in entries {
        let exe_path = if Path::new(&entry.binary_path).is_absolute() {
            let p = PathBuf::from(&entry.binary_path);
            let meta = fs::symlink_metadata(&p).map_err(|e| format!("missing executable '{}': {e}", p.display()))?;
            if meta.file_type().is_symlink() || !meta.file_type().is_file() {
                return Err(format!("executable '{}' must be a regular non-symlink file", p.display()));
            }
            p
        } else {
            let bdir = abs_bundle.as_deref().ok_or("relative binary_path requires --bundle <dir>")?;
            resolve_checked_existing_path(bdir, &entry.binary_path)?
        };

        let bs_opt = match parsed_bundle {
            Some(pb) => Some(pb.binaries.get(&entry.binary).ok_or_else(|| format!("test entry binary '{}' is absent from bundle manifest", entry.binary))?),
            None => None,
        };
        if let Some(bs) = bs_opt
            && let Some(ref bdir) = abs_bundle
            && exe_path != bdir.join(&bs.path)
        {
            return Err(format!("test entry '{}' binary_path '{}' mismatches manifest path '{}'", entry.binary, entry.binary_path, bs.path));
        }
        if verified_digests.insert((entry.binary.clone(), exe_path.clone())) {
            let (actual_sha, actual_bytes, actual_mode) = sha256_file_and_size(&exe_path)?;
            if !is_executable_mode(actual_mode) {
                return Err(format!("test binary '{}' is not executable (mode {:o})", exe_path.display(), actual_mode));
            }
            if let Some(bs) = bs_opt
                && (actual_sha != bs.sha256 || (bs.bytes > 0 && actual_bytes != bs.bytes))
            {
                return Err(format!("test binary '{}' failed sha256 or byte-size verification", entry.binary));
            }
        }

        let cwd_path = if entry.cwd == "." || entry.cwd.is_empty() {
            abs_repo.clone()
        } else if Path::new(&entry.cwd).is_absolute() {
            PathBuf::from(&entry.cwd)
        } else {
            abs_repo.join(&entry.cwd)
        };
        ensure_real_directory(&cwd_path, "test entry cwd")?;
        let full_tier_binary = bs_opt.is_some_and(|bs| bs.features.iter().any(|f| f == "test_tier_full"))
            || is_full_tier_prefix(&entry.name)
            || is_full_tier_prefix(&entry.binary);
        prepared.push(PreparedExecution { entry: entry.clone(), exe_path, cwd_path, lib_dir: lib_dir.clone(), full_tier_binary });
    }

    if let Some(ldir) = opts.log_dir {
        fs::create_dir_all(ldir).map_err(|e| format!("cannot create log-dir '{}': {e}", ldir.display()))?;
    }
    if let Some(parent) = opts.results_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|e| format!("cannot create results parent '{}': {e}", parent.display()))?;
    }

    let cpus = thread::available_parallelism().map(usize::from).unwrap_or(1).max(1);
    let workers = opts.jobs.min(prepared.len()).max(1);
    let default_threads = (cpus / workers).max(1);

    let cancel_flag = Arc::new(AtomicBool::new(false));
    let results_mutex = Arc::new(Mutex::new(
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(opts.results_path)
            .map_err(|e| format!("cannot open results file '{}': {e}", opts.results_path.display()))?,
    ));
    let mut indexed_records: Vec<Option<(bool, String, JsonValue)>> = vec![None; prepared.len()];

    let mut cursor = 0usize;
    while cursor < prepared.len() {
        if cancel_flag.load(Ordering::Acquire) {
            break;
        }
        if prepared[cursor].entry.exclusive || workers == 1 {
            let log_file = opts.log_dir.map(|d| d.join(format!("{cursor:04}.log")));
            let th = if prepared[cursor].entry.exclusive { 1 } else { default_threads };
            let rec = run_single_child(&prepared[cursor], th, opts.timeout_override, opts.passthrough, opts.forbid_over_60s, &opts.over_60s_allowlist, log_file.as_deref(), &cancel_flag)?;
            let ok = rec.as_object().and_then(|o| o.get("passed")).and_then(JsonValue::as_bool).unwrap_or(false);
            let clean = rec.as_object().and_then(|o| o.get("cleanup_result")).and_then(JsonValue::as_str) == Some("clean");
            append_record_line(&results_mutex, &rec)?;
            indexed_records[cursor] = Some((ok, prepared[cursor].entry.name.clone(), rec));
            if (!ok && opts.fail_fast) || !clean {
                cancel_flag.store(true, Ordering::Release);
            }
            cursor += 1;
            continue;
        }

        let batch_start = cursor;
        while cursor < prepared.len() && !prepared[cursor].entry.exclusive {
            cursor += 1;
        }
        let slice = &prepared[batch_start..cursor];
        let next_rel = AtomicU64::new(0);
        let batch_out: Mutex<Vec<(usize, Result<JsonValue, String>)>> = Mutex::new(Vec::new());

        thread::scope(|s| {
            for _ in 0..workers.min(slice.len()) {
                s.spawn(|| {
                    loop {
                        if opts.fail_fast && cancel_flag.load(Ordering::Acquire) {
                            break;
                        }
                        let rel = usize::try_from(next_rel.fetch_add(1, Ordering::AcqRel)).unwrap_or(usize::MAX);
                        if rel >= slice.len() {
                            break;
                        }
                        let abs_idx = batch_start + rel;
                        let log_file = opts.log_dir.map(|d| d.join(format!("{abs_idx:04}.log")));
                        let mut res = run_single_child(&slice[rel], default_threads, opts.timeout_override, opts.passthrough, opts.forbid_over_60s, &opts.over_60s_allowlist, log_file.as_deref(), &cancel_flag);
                        if let Ok(ref rec) = res {
                            let ok = rec.as_object().and_then(|o| o.get("passed")).and_then(JsonValue::as_bool).unwrap_or(false);
                            if let Err(w_err) = append_record_line(&results_mutex, rec) {
                                cancel_flag.store(true, Ordering::Release);
                                res = Err(w_err);
                            } else if !ok && opts.fail_fast {
                                cancel_flag.store(true, Ordering::Release);
                            }
                        } else {
                            cancel_flag.store(true, Ordering::Release);
                        }
                        batch_out.lock().unwrap().push((abs_idx, res));
                    }
                });
            }
        });

        let mut collected = batch_out.into_inner().unwrap();
        collected.sort_by_key(|(idx, _)| *idx);
        for (abs_idx, res) in collected {
            let rec = res?;
            let ok = rec.as_object().and_then(|o| o.get("passed")).and_then(JsonValue::as_bool).unwrap_or(false);
            indexed_records[abs_idx] = Some((ok, prepared[abs_idx].entry.name.clone(), rec));
        }
    }

    let (mut records, mut passed_count, mut failed_names) = (Vec::with_capacity(prepared.len()), 0usize, Vec::new());
    for (ok, name, rec) in indexed_records.into_iter().flatten() {
        if ok {
            passed_count += 1;
        } else {
            failed_names.push(name);
        }
        records.push(rec);
    }

    let passed = records.len() == prepared.len() && failed_names.is_empty();
    Ok(ShardRunOutcome { passed, total: prepared.len(), passed_count, failed_names, records })
}

fn append_record_line(file_mutex: &Mutex<File>, rec: &JsonValue) -> Result<(), String> {
    let mut line = rec.to_compact_json();
    line.push('\n');
    let mut guard = file_mutex.lock().map_err(|_| "results mutex poisoned".to_string())?;
    guard.write_all(line.as_bytes()).and_then(|()| guard.flush()).map_err(|e| format!("failed to write results.jsonl: {e}"))
}

#[allow(clippy::too_many_arguments)]
fn run_single_child(
    item: &PreparedExecution,
    default_threads: usize,
    timeout_override: Option<u64>,
    passthrough: bool,
    forbid_over_60s: bool,
    over_60s_allowlist: &BTreeSet<String>,
    log_path: Option<&Path>,
    cancel_flag: &AtomicBool,
) -> Result<JsonValue, String> {
    let started_iso = format_utc_iso8601_now();
    let started = Instant::now();
    let marker = next_owner_marker();
    let timeout_dur = Duration::from_secs(timeout_override.unwrap_or(item.entry.timeout_seconds));

    let mut cmd = Command::new(&item.exe_path);
    cmd.args(&item.entry.args)
        .current_dir(&item.cwd_path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        cmd.process_group(0);
    }

    let mut ancestors: Vec<String> = std::env::var("OASIS7_CI_PROCESS_ANCESTORS")
        .unwrap_or_default()
        .split(':')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    if let Ok(parent_owner) = std::env::var("OASIS7_CI_PROCESS_OWNER")
        && !parent_owner.is_empty()
        && !ancestors.iter().any(|a| a == &parent_owner)
    {
        ancestors.push(parent_owner);
    }

    let threads = if item.entry.exclusive || item.entry.suite != "ordinary" { 1 } else { default_threads.max(1) };
    cmd.env("CARGO_MANIFEST_DIR", &item.cwd_path)
        .env("OASIS7_CI_PROCESS_OWNER", &marker)
        .env("OASIS7_CI_PROCESS_ANCESTORS", ancestors.join(":"))
        .env("RUST_TEST_THREADS", threads.to_string());

    if let Some(ref ldir) = item.lib_dir {
        let sep = if cfg!(windows) { ";" } else { ":" };
        let merged_ld = match std::env::var("LD_LIBRARY_PATH") {
            Ok(prev) if !prev.is_empty() => format!("{}{sep}{prev}", ldir.display()),
            _ => ldir.display().to_string(),
        };
        cmd.env("LD_LIBRARY_PATH", merged_ld);
    }
    for (k, v) in &item.entry.env {
        cmd.env(k, v);
    }

    let log_mutex = match log_path {
        Some(lp) => Some(Arc::new(Mutex::new(File::create(lp).map_err(|e| format!("cannot create log '{}': {e}", lp.display()))?))),
        None => None,
    };

    let mut child = cmd.spawn().map_err(|e| format!("failed to spawn '{}': {e}", item.exe_path.display()))?;
    let child_pid = child.id();
    let child_stdout = child.stdout.take().ok_or("child stdout pipe missing")?;
    let child_stderr = child.stderr.take().ok_or("child stderr pipe missing")?;

    let serial_threshold = if effective_libtest_threads(threads, &item.entry) == 1 {
        Some(OVER_60S_THRESHOLD)
    } else {
        None
    };
    let (out_cap, err_cap) = (
        Arc::new(Mutex::new(LibtestLineCapture::with_serial_threshold(serial_threshold))),
        Arc::new(Mutex::new(LibtestLineCapture::default())),
    );
    let read_err: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));

    let spawn_reader = |mut pipe: Box<dyn Read + Send>,
                        to_stderr: bool,
                        cap_ref: Arc<Mutex<LibtestLineCapture>>,
                        err_ref: Arc<Mutex<Option<String>>>,
                        log_ref: Option<Arc<Mutex<File>>>| {
        thread::spawn(move || {
            let mut buf = [0u8; 32 * 1024];
            loop {
                match pipe.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        let slice = &buf[..n];
                        if let Ok(mut g) = cap_ref.lock() {
                            g.feed(slice);
                        }
                        if let Some(ref lm) = log_ref
                            && let Ok(mut lf) = lm.lock()
                        {
                            let _ = lf.write_all(slice);
                        }
                        if passthrough {
                            if to_stderr {
                                let _ = std::io::stderr().write_all(slice);
                            } else {
                                let _ = std::io::stdout().write_all(slice);
                            }
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(e) => {
                        if let Ok(mut eg) = err_ref.lock() {
                            *eg = Some(e.to_string());
                        }
                        break;
                    }
                }
            }
        })
    };

    let out_h = spawn_reader(Box::new(child_stdout), false, Arc::clone(&out_cap), Arc::clone(&read_err), log_mutex.clone());
    let err_h = spawn_reader(Box::new(child_stderr), true, Arc::clone(&err_cap), Arc::clone(&read_err), log_mutex);

    let (mut timed_out, mut cancelled, mut exit_status) = (false, false, None);
    loop {
        match child.try_wait() {
            Ok(Some(st)) => {
                exit_status = Some(st);
                break;
            }
            Ok(None) => {}
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("wait error on '{}': {e}", item.entry.name));
            }
        }
        if started.elapsed() >= timeout_dur {
            timed_out = true;
            break;
        }
        if cancel_flag.load(Ordering::Acquire) {
            cancelled = true;
            break;
        }
        thread::sleep(Duration::from_millis(8));
    }
    let child_exec_elapsed = started.elapsed();

    if child_exec_elapsed >= timeout_dur {
        timed_out = true;
    }
    if exit_status.is_none() {
        let _ = child.kill();
    }
    let (cleanup_result, leaked_after) = cleanup_child_processes(child_pid, &marker);
    let final_status = exit_status.or_else(|| child.wait().ok());
    let leaked_processes = if timed_out || cancelled { cleanup_result != "clean" } else { leaked_after };

    let _ = out_h.join();
    let _ = err_h.join();

    let (summary, output_bytes, over_60s_tests) = {
        let (mut og, mut eg) = (out_cap.lock().map_err(|_| "capture lock poisoned")?, err_cap.lock().map_err(|_| "capture lock poisoned")?);
        og.finish(); eg.finish();
        let mut slow = og.over_60s_tests.clone();
        for t in &eg.over_60s_tests {
            if !slow.contains(t) {
                slow.push(t.clone());
            }
        }
        if serial_threshold.is_some()
            && slow.is_empty()
            && item.entry.expected_count == Some(1)
            && child_exec_elapsed >= OVER_60S_THRESHOLD
        {
            slow.push(extract_exact_case_arg(&item.entry.args).unwrap_or(item.entry.name.as_str()).to_string());
        }
        (og.summary, og.output_bytes.saturating_add(eg.output_bytes), slow)
    };
    let output_read_error = read_err.lock().map_err(|_| "error lock poisoned")?.clone();

    let exit_code: Option<i64> = final_status.and_then(|st| {
        st.code().map(i64::from).or_else(|| {
            #[cfg(unix)]
            {
                use std::os::unix::process::ExitStatusExt as _;
                st.signal().map(|sig| -i64::from(sig))
            }
            #[cfg(not(unix))]
            {
                None
            }
        })
    });

    let count_ok = match item.entry.expected_count {
        None => true,
        Some(exp) => exp > 0 && output_read_error.is_none() && summary.is_some_and(|(p, f, _)| p == exp && f == 0),
    };
    let enforce_over_60s = forbid_over_60s && item.entry.suite == "ordinary" && !item.full_tier_binary;
    let over_60s_violations: Vec<&String> = if enforce_over_60s {
        over_60s_tests
            .iter()
            .filter(|t| {
                !over_60s_allowlist.contains(t.as_str())
                    && !over_60s_allowlist.contains(&format!("{}::{t}", item.entry.binary))
                    && !over_60s_allowlist.contains(&format!("{}::{t}", item.entry.name))
            })
            .collect()
    } else {
        Vec::new()
    };
    if !over_60s_violations.is_empty() {
        let joined: Vec<&str> = over_60s_violations.iter().map(|s| s.as_str()).collect();
        eprintln!(
            "error: PR-fast >60s test duration gate violated in '{}' (binary '{}'): [{}]; gate scale/soak tests behind #[cfg(feature = \"test_tier_full\")] or optimize below 60s",
            item.entry.name,
            item.entry.binary,
            joined.join(", ")
        );
    }
    let over_60s_budget_ok = over_60s_violations.is_empty();
    let passed = exit_code == Some(0)
        && !timed_out
        && !cancelled
        && count_ok
        && over_60s_budget_ok
        && cleanup_result == "clean"
        && !leaked_processes
        && output_read_error.is_none();

    let elapsed_secs = started.elapsed().as_secs_f64();
    let mut rec = BTreeMap::new();
    jput_str(&mut rec, "suite", &item.entry.suite);
    jput_str(&mut rec, "test_name", &item.entry.name);
    jput_str(&mut rec, "binary", &item.entry.binary);
    if let Some(ref part) = item.entry.partition {
        jput_str(&mut rec, "partition", part);
    }
    if let Some(ref sh) = item.entry.shard {
        jput_str(&mut rec, "shard", sh);
    }
    jput_str(&mut rec, "started_at", started_iso);
    jput(&mut rec, "elapsed_seconds", JsonValue::NumberRaw(format!("{elapsed_secs:.3}")));
    jput(&mut rec, "exit_code", exit_code.map_or(JsonValue::Null, JsonValue::Int));
    jput(&mut rec, "timeout", JsonValue::Bool(timed_out));
    jput(&mut rec, "cancelled", JsonValue::Bool(cancelled));
    jput_str(&mut rec, "cleanup_result", cleanup_result);
    jput(&mut rec, "leaked_processes", JsonValue::Bool(leaked_processes));
    jput(&mut rec, "expected_count", item.entry.expected_count.map_or(JsonValue::Null, |c| JsonValue::Int(i64::try_from(c).unwrap_or(0))));
    jput(&mut rec, "observed_passed", summary.map_or(JsonValue::Null, |(p, _, _)| JsonValue::Int(i64::try_from(p).unwrap_or(0))));
    jput(&mut rec, "count_ok", JsonValue::Bool(count_ok));
    jput(&mut rec, "over_60s_tests", jarr_strs(over_60s_tests));
    jput(&mut rec, "over_60s_budget_ok", JsonValue::Bool(over_60s_budget_ok));
    jput(&mut rec, "output_bytes", JsonValue::Int(i64::try_from(output_bytes).unwrap_or(i64::MAX)));
    jput(&mut rec, "output_suppressed_bytes", JsonValue::Int(0));
    jput(&mut rec, "output_pending_bytes", JsonValue::Int(0));
    jput(&mut rec, "output_read_error", output_read_error.map_or(JsonValue::Null, JsonValue::Str));
    jput(&mut rec, "passed", JsonValue::Bool(passed));
    Ok(JsonValue::Object(rec))
}

fn default_github_pr_fast_forbid_over_60s() -> bool {
    std::env::var("GITHUB_JOB").ok().as_deref() == Some("oasis7-required")
        && matches!(std::env::var("GITHUB_EVENT_NAME").ok().as_deref(), Some("pull_request" | "merge_group"))
}

fn default_forbid_over_60s() -> Result<bool, String> {
    if let Ok(raw) = std::env::var("OASIS7_CI_FORBID_OVER_60S_TESTS") {
        return match raw.trim() {
            "" => Ok(default_github_pr_fast_forbid_over_60s()),
            "1" | "true" | "TRUE" => Ok(true),
            "0" | "false" | "FALSE" => Ok(false),
            other => Err(format!("invalid OASIS7_CI_FORBID_OVER_60S_TESTS='{other}' (expected 0/1/false/true)")),
        };
    }
    Ok(default_github_pr_fast_forbid_over_60s())
}

fn parse_over_60s_allowlist_array(arr: &[JsonValue], label: &str) -> Result<BTreeSet<String>, String> {
    let mut out = BTreeSet::new();
    for item in arr {
        let s = item.as_str().map(str::trim).filter(|s| !s.is_empty()).ok_or_else(|| format!("{label} entries must be non-empty strings"))?;
        out.insert(s.to_string());
    }
    Ok(out)
}

fn load_over_60s_allowlist(allowlist_file: Option<&Path>, repo_root: &Path) -> Result<BTreeSet<String>, String> {
    if let Some(p) = allowlist_file {
        let (_, val) = read_checked_json_value(p, "over-60s allowlist file")?;
        if let Some(arr) = val.as_array() {
            return parse_over_60s_allowlist_array(arr, "over-60s allowlist file");
        }
        if let Some(arr) = val.as_object().and_then(|o| o.get("pr_fast_over_60s_test_allowlist")).and_then(JsonValue::as_array) {
            return parse_over_60s_allowlist_array(arr, "pr_fast_over_60s_test_allowlist");
        }
        return Err("over-60s allowlist file must be a JSON string array or object with 'pr_fast_over_60s_test_allowlist'".to_string());
    }
    ensure_real_directory(repo_root, "repo-root")?;
    let scripts_dir = repo_root.join("scripts");
    match fs::symlink_metadata(&scripts_dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeSet::new()),
        Ok(m) if m.file_type().is_symlink() => return Err(format!("symlink forbidden at '{}'", scripts_dir.display())),
        _ => {}
    }
    match fs::symlink_metadata(scripts_dir.join("ci-required-scope.json")) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeSet::new()),
        _ => {}
    }
    let checked_scope = resolve_checked_existing_path(repo_root, "scripts/ci-required-scope.json")?;
    let (_, obj) = read_checked_json_object(&checked_scope, "ci-required-scope.json")?;
    if let Some(raw_field) = obj.get("pr_fast_over_60s_test_allowlist") {
        let arr = raw_field.as_array().ok_or("ci-required-scope.json 'pr_fast_over_60s_test_allowlist' must be a JSON array")?;
        return parse_over_60s_allowlist_array(arr, "pr_fast_over_60s_test_allowlist");
    }
    Ok(BTreeSet::new())
}

pub(crate) fn cmd_filter_entries(args: &[String]) -> i32 {
    let cli = match BundleCliArgs::parse(args, "filter-entries") {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: {e}");
            return 2;
        }
    };
    if cli.help {
        println!("{}", test_bundle_usage());
        return 0;
    }
    emit_cli_json_result((|| {
        let ctx = load_manifest_plan_policy(
            cli.manifest.as_deref(),
            cli.bundle.as_deref(),
            cli.plan_file.as_deref(),
            cli.policy_file.as_deref(),
            "filter-entries",
        )?;
        let entries = filter_bundle_entries(
            &ctx.bundle,
            ctx.plan.as_ref(),
            &ctx.policy,
            cli.partition.as_deref(),
            cli.shard.as_deref(),
            cli.suite.as_deref(),
        )?;
        Ok(JsonValue::Array(entries.iter().map(RunnableTestEntry::to_json_value).collect()))
    })())
}

pub(crate) fn cmd_run_shard(args: &[String]) -> i32 {
    let cli = match BundleCliArgs::parse(args, "run-shard") {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: {e}");
            return 2;
        }
    };
    if cli.help {
        println!("{}", test_bundle_usage());
        return 0;
    }
    let Some(res_path) = cli.results else {
        eprintln!("error: run-shard requires --results <results.jsonl>");
        return 2;
    };
    if cli.entries_file.is_none() && cli.bundle.is_none() {
        eprintln!("error: run-shard requires --entries-file <json> or --bundle <dir>");
        return 2;
    }
    let passthrough = cli.passthrough.unwrap_or(true);
    let repo_root = cli.repo_root.unwrap_or_else(|| PathBuf::from("."));

    let exec_res = (|| -> Result<ShardRunOutcome, String> {
        let forbid_over_60s = match cli.forbid_over_60s {
            Some(v) => v,
            None => default_forbid_over_60s()?,
        };
        let over_60s_allowlist = if forbid_over_60s {
            load_over_60s_allowlist(cli.over_60s_allowlist_file.as_deref(), &repo_root)?
        } else {
            BTreeSet::new()
        };
        let parsed_opt = if let Some(ref mf_p) = cli.manifest {
            Some(ParsedBundle::from_manifest(read_checked_json_object(mf_p, "manifest.json")?.1)?)
        } else if let Some(ref bdir) = cli.bundle
            && bdir.join("manifest.json").exists()
        {
            let mf_p = resolve_checked_existing_path(bdir, "manifest.json")?;
            Some(ParsedBundle::from_manifest(read_checked_json_object(&mf_p, "manifest.json")?.1)?)
        } else {
            None
        };

        let entries = if let Some(ref ef) = cli.entries_file {
            let (_, val) = read_checked_json_value(ef, "entries file")?;
            let arr = val
                .as_array()
                .or_else(|| val.as_object().and_then(|o| o.get("entries")).and_then(JsonValue::as_array))
                .ok_or("entries file must be a JSON array or an object with 'entries'")?;
            let mut list = Vec::with_capacity(arr.len());
            for item in arr {
                let mut e = RunnableTestEntry::from_json_value(item)?;
                if e.partition.is_none() {
                    e.partition = cli.partition.clone();
                }
                if e.shard.is_none() {
                    e.shard = cli.shard.clone();
                }
                list.push(e);
            }
            list
        } else {
            let parsed = parsed_opt.as_ref().ok_or("bundle directory is missing manifest.json")?;
            let (plan_obj, policy) = load_plan_and_policy(cli.plan_file.as_deref(), cli.policy_file.as_deref())?;
            filter_bundle_entries(
                parsed,
                plan_obj.as_ref(),
                &policy,
                cli.partition.as_deref(),
                cli.shard.as_deref(),
                cli.suite.as_deref(),
            )?
        };

        let opts = RunShardOptions {
            bundle_dir: cli.bundle.as_deref(),
            repo_root: &repo_root,
            results_path: &res_path,
            log_dir: cli.log_dir.as_deref(),
            jobs: cli.jobs.unwrap_or(1),
            timeout_override: cli.timeout_seconds,
            passthrough,
            fail_fast: cli.fail_fast,
            forbid_over_60s,
            over_60s_allowlist,
        };
        execute_runnable_entries(&entries, parsed_opt.as_ref(), &opts)
    })();

    match exec_res {
        Ok(outcome) => {
            if !passthrough {
                println!("{}", outcome.to_summary_json().to_pretty_json());
            } else {
                eprintln!("shard_execution={}", outcome.to_summary_json().to_compact_json());
            }
            if outcome.passed { 0 } else { 1 }
        }
        Err(err) => {
            eprintln!("error: {err}");
            1
        }
    }
}

fn extract_exact_case_arg(args: &[String]) -> Option<&str> {
    let mut has_exact = false;
    let mut skip_next = false;
    let mut positional: Option<&str> = None;
    for arg in args {
        if skip_next {
            skip_next = false;
            continue;
        }
        match arg.as_str() {
            "--exact" => has_exact = true,
            "--skip" | "--test-threads" | "--format" | "--color" | "--logfile" => skip_next = true,
            s if s.starts_with('-') => {}
            s => positional = Some(s),
        }
    }
    if has_exact { positional } else { None }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serial_capture_tracks_slow_nocapture_ignored_and_should_panic_cases() {
        let t0 = Instant::now();
        let mut cap = LibtestLineCapture::with_serial_threshold(Some(Duration::from_secs(60)));
        cap.feed_at(b"\nrunning 4 tests\ntest mod_a::fast_case ... ", t0);
        cap.feed_at(b"ok\ntest mod_a::ign_case ... ignored, reason\ntest mod_a::tricky_slow ... ", t0 + Duration::from_secs(1));
        cap.feed_at(b"ok\nstill running inside nocapture\n", t0 + Duration::from_secs(2));
        cap.feed_at(b"ok\ntest mod_a::panic_slow - should panic ... ", t0 + Duration::from_secs(62));
        cap.feed_at(b"ok\n\ntest result: ok. 3 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out\n", t0 + Duration::from_secs(123));
        cap.finish_at(t0 + Duration::from_secs(190));

        assert_eq!(cap.summary, Some((3, 0, 1)));
        assert_eq!(cap.over_60s_tests, vec!["mod_a::tricky_slow".to_string(), "mod_a::panic_slow".to_string()]);
    }

    #[test]
    fn effective_threads_respects_env_and_cli_overrides() {
        let mut entry = RunnableTestEntry {
            suite: "ordinary".to_string(),
            name: "u".to_string(),
            binary: "b".to_string(),
            binary_path: "bin/b".to_string(),
            args: Vec::new(),
            cwd: ".".to_string(),
            expected_count: Some(1),
            exclusive: false,
            timeout_seconds: 600,
            mode: "batch".to_string(),
            env: BTreeMap::new(),
            partition: None,
            shard: None,
            estimated_ms: None,
        };
        assert_eq!(effective_libtest_threads(2, &entry), 2);
        entry.env.insert("RUST_TEST_THREADS".to_string(), "1".to_string());
        assert_eq!(effective_libtest_threads(2, &entry), 1);
        entry.args = vec!["--test-threads=4".to_string()];
        assert_eq!(effective_libtest_threads(2, &entry), 4);
        entry.args = vec!["--test-threads".to_string(), "1".to_string()];
        assert_eq!(effective_libtest_threads(2, &entry), 1);
    }
}
