use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

pub(super) const DEFAULT_SINCE_SECS: u64 = 1800;
pub(super) const MAX_SINCE_SECS: u64 = 86_400;
pub(super) const DEFAULT_LINES_PER_SOURCE: usize = 5_000;
pub(super) const MAX_LINES_PER_SOURCE: usize = 50_000;
pub(super) const DEFAULT_SOURCE_RAW_BYTES: usize = 8 * 1024 * 1024;
pub(super) const MAX_SOURCE_RAW_BYTES: usize = 16 * 1024 * 1024;
pub(super) const UPDATER_STATUS_MAX_BYTES: usize = 64 * 1024;
pub(super) const REVERSE_SCAN_BLOCK_BYTES: usize = 64 * 1024;
pub(super) const DEFAULT_JOURNALCTL_TIMEOUT: Duration = Duration::from_secs(5);
const DEFAULT_JOURNALCTL_BIN: &str = "/usr/bin/journalctl";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum LogSourceId {
    Chain,
    Launcher,
    Gateway,
    Updater,
    NginxAccess,
    NginxError,
}

impl LogSourceId {
    pub(super) const ALL: [Self; 6] = [
        Self::Chain,
        Self::Launcher,
        Self::Gateway,
        Self::Updater,
        Self::NginxAccess,
        Self::NginxError,
    ];

    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Chain => "chain",
            Self::Launcher => "launcher",
            Self::Gateway => "gateway",
            Self::Updater => "updater",
            Self::NginxAccess => "nginx_access",
            Self::NginxError => "nginx_error",
        }
    }

    pub(super) fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim() {
            "chain" => Ok(Self::Chain),
            "launcher" => Ok(Self::Launcher),
            "gateway" => Ok(Self::Gateway),
            "updater" => Ok(Self::Updater),
            "nginx_access" => Ok(Self::NginxAccess),
            "nginx_error" => Ok(Self::NginxError),
            other => Err(format!("unknown log source `{other}`")),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DownloadQuery {
    pub(super) sources: Vec<LogSourceId>,
    pub(super) since_secs: u64,
    pub(super) lines_per_source: usize,
}

impl DownloadQuery {
    pub(super) fn parse_from_target(target: &str) -> Result<Self, String> {
        let mut sources: Option<Vec<LogSourceId>> = None;
        let mut since_secs = DEFAULT_SINCE_SECS;
        let mut lines_per_source = DEFAULT_LINES_PER_SOURCE;

        if let Some((_, query)) = target.split_once('?') {
            for pair in query.split('&') {
                if pair.is_empty() {
                    continue;
                }
                let (key, val) = pair
                    .split_once('=')
                    .ok_or_else(|| format!("malformed query parameter `{pair}`"))?;
                match key {
                    "sources" => {
                        if sources.is_some() {
                            return Err("duplicate `sources` query parameter".to_string());
                        }
                        if val.trim().is_empty() {
                            return Err("`sources` must not be empty".to_string());
                        }
                        if val.trim() == "all" {
                            sources = Some(LogSourceId::ALL.to_vec());
                        } else {
                            let mut set = BTreeSet::new();
                            for item in val.split(',') {
                                set.insert(LogSourceId::parse(item)?);
                            }
                            if set.is_empty() {
                                return Err("`sources` must select at least one source".to_string());
                            }
                            sources = Some(set.into_iter().collect());
                        }
                    }
                    "since_secs" => {
                        let parsed = val
                            .parse::<u64>()
                            .map_err(|_| "`since_secs` must be a positive integer".to_string())?;
                        if !(1..=MAX_SINCE_SECS).contains(&parsed) {
                            return Err(format!(
                                "`since_secs` must be within 1..={MAX_SINCE_SECS}"
                            ));
                        }
                        since_secs = parsed;
                    }
                    "lines" => {
                        let parsed = val
                            .parse::<usize>()
                            .map_err(|_| "`lines` must be a positive integer".to_string())?;
                        if !(1..=MAX_LINES_PER_SOURCE).contains(&parsed) {
                            return Err(format!(
                                "`lines` must be within 1..={MAX_LINES_PER_SOURCE}"
                            ));
                        }
                        lines_per_source = parsed;
                    }
                    other => {
                        return Err(format!("unsupported query parameter `{other}`"));
                    }
                }
            }
        }

        Ok(Self {
            sources: sources.unwrap_or_else(|| LogSourceId::ALL.to_vec()),
            since_secs,
            lines_per_source,
        })
    }
}

#[derive(Debug, Clone)]
pub(super) struct SourceBindings {
    pub(super) journalctl_bin: PathBuf,
    pub(super) journalctl_timeout: Duration,
    pub(super) source_max_raw_bytes: usize,
    pub(super) chain_unit: Option<String>,
    pub(super) chain_runtime_log: Option<PathBuf>,
    pub(super) launcher_unit: Option<String>,
    pub(super) gateway_unit: Option<String>,
    pub(super) updater_unit: Option<String>,
    pub(super) updater_status_json: Option<PathBuf>,
    pub(super) nginx_access_log: Option<PathBuf>,
    pub(super) nginx_error_log: Option<PathBuf>,
}

impl Default for SourceBindings {
    fn default() -> Self {
        Self {
            journalctl_bin: PathBuf::from(DEFAULT_JOURNALCTL_BIN),
            journalctl_timeout: DEFAULT_JOURNALCTL_TIMEOUT,
            source_max_raw_bytes: DEFAULT_SOURCE_RAW_BYTES,
            chain_unit: Some("oasis7-preview-chain.service".to_string()),
            chain_runtime_log: None,
            launcher_unit: Some("oasis7-preview-player.service".to_string()),
            gateway_unit: None,
            updater_unit: Some("oasis7-preview-update.service".to_string()),
            updater_status_json: Some(PathBuf::from("/var/lib/oasis7-preview-updater/status.json")),
            nginx_access_log: Some(PathBuf::from("/var/log/nginx/access.log")),
            nginx_error_log: Some(PathBuf::from("/var/log/nginx/error.log")),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfigFile {
    schema_version: u32,
    #[serde(default)]
    chain_unit: Option<String>,
    #[serde(default)]
    chain_runtime_log: Option<String>,
    #[serde(default)]
    launcher_unit: Option<String>,
    #[serde(default)]
    gateway_unit: Option<String>,
    #[serde(default)]
    updater_unit: Option<String>,
    #[serde(default)]
    updater_status_json: Option<String>,
    #[serde(default)]
    nginx_access_log: Option<String>,
    #[serde(default)]
    nginx_error_log: Option<String>,
    #[serde(default)]
    source_max_raw_mib: Option<u32>,
}

impl SourceBindings {
    pub(super) fn from_optional_config_file(path: Option<&Path>) -> Result<Self, String> {
        let mut bindings = Self::default();
        let Some(config_path) = path else {
            return Ok(bindings);
        };
        validate_safe_config_file_path(config_path)?;
        let content = read_small_regular_file(config_path, 64 * 1024).map_err(|err| {
            format!(
                "failed to read --log-download-config `{}`: {err}",
                config_path.display()
            )
        })?;
        let parsed: RawConfigFile = serde_json::from_slice(&content).map_err(|err| {
            format!(
                "invalid --log-download-config JSON `{}`: {err}",
                config_path.display()
            )
        })?;
        if parsed.schema_version != 1 {
            return Err(format!(
                "--log-download-config schema_version must be 1, got {}",
                parsed.schema_version
            ));
        }
        if let Some(mib) = parsed.source_max_raw_mib {
            if !(1..=16).contains(&mib) {
                return Err("source_max_raw_mib must be within 1..=16".to_string());
            }
            bindings.source_max_raw_bytes = (mib as usize) * 1024 * 1024;
        }
        if let Some(u) = parsed.chain_unit {
            bindings.chain_unit = parse_optional_unit(&u, "chain_unit")?;
        }
        if let Some(p) = parsed.chain_runtime_log {
            bindings.chain_runtime_log = parse_optional_log_path(&p, "chain_runtime_log")?;
        }
        if let Some(u) = parsed.launcher_unit {
            bindings.launcher_unit = parse_optional_unit(&u, "launcher_unit")?;
        }
        if let Some(u) = parsed.gateway_unit {
            bindings.gateway_unit = parse_optional_unit(&u, "gateway_unit")?;
        }
        if let Some(u) = parsed.updater_unit {
            bindings.updater_unit = parse_optional_unit(&u, "updater_unit")?;
        }
        if let Some(p) = parsed.updater_status_json {
            bindings.updater_status_json = parse_optional_log_path(&p, "updater_status_json")?;
        }
        if let Some(p) = parsed.nginx_access_log {
            bindings.nginx_access_log = parse_optional_log_path(&p, "nginx_access_log")?;
        }
        if let Some(p) = parsed.nginx_error_log {
            bindings.nginx_error_log = parse_optional_log_path(&p, "nginx_error_log")?;
        }
        Ok(bindings)
    }
}

fn parse_optional_unit(raw: &str, field: &str) -> Result<Option<String>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    validate_safe_unit_name(trimmed, field)?;
    Ok(Some(trimmed.to_string()))
}

fn parse_optional_log_path(raw: &str, field: &str) -> Result<Option<PathBuf>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let path = PathBuf::from(trimmed);
    validate_safe_log_file_path(&path, field)?;
    Ok(Some(path))
}

pub(super) fn validate_safe_unit_name(unit: &str, field: &str) -> Result<(), String> {
    if unit.is_empty()
        || unit.len() > 128
        || !unit
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphanumeric())
        || !unit.ends_with(".service")
        || !unit
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'@'))
    {
        return Err(format!(
            "{field} `{unit}` must be a safe systemd `.service` unit name"
        ));
    }
    Ok(())
}

fn validate_safe_config_file_path(path: &Path) -> Result<(), String> {
    if !path.is_absolute() {
        return Err("--log-download-config requires an absolute file path".to_string());
    }
    for comp in path.components() {
        if matches!(comp, Component::ParentDir | Component::CurDir) {
            return Err(
                "--log-download-config must not contain `.` or `..` components".to_string(),
            );
        }
    }
    Ok(())
}

pub(super) fn validate_safe_log_file_path(path: &Path, field: &str) -> Result<(), String> {
    if !path.is_absolute() {
        return Err(format!("{field} must be an absolute path"));
    }
    for comp in path.components() {
        match comp {
            Component::ParentDir | Component::CurDir => {
                return Err(format!("{field} must not contain `.` or `..` components"));
            }
            Component::Normal(part) => {
                let lowered = part.to_string_lossy().to_ascii_lowercase();
                if matches!(
                    lowered.as_str(),
                    "private"
                        | ".ssh"
                        | ".gnupg"
                        | "tokens"
                        | "node-keypair.toml"
                        | "updater.json"
                        | "existing-device.json"
                        | "shadow"
                        | "gshadow"
                ) {
                    return Err(format!(
                        "{field} path `{}` references a restricted secret/config component",
                        path.display()
                    ));
                }
            }
            _ => {}
        }
    }
    let Some(file_name) = path
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
    else {
        return Err(format!("{field} must name a regular file"));
    };
    for forbidden_ext in [".env", ".key", ".pem", ".p12", ".pfx", ".seed", ".token"] {
        if file_name.ends_with(forbidden_ext) || file_name == forbidden_ext.trim_start_matches('.')
        {
            return Err(format!(
                "{field} `{}` must not target credential/environment file `{file_name}`",
                path.display()
            ));
        }
    }
    Ok(())
}

fn open_regular_nofollow(path: &Path) -> Result<File, String> {
    let sym_meta = fs::symlink_metadata(path)
        .map_err(|err| format!("stat `{}` failed: {err}", path.display()))?;
    if sym_meta.file_type().is_symlink() || !sym_meta.file_type().is_file() {
        return Err(format!(
            "`{}` is not a regular non-symlink file",
            path.display()
        ));
    }
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    }
    let file = opts
        .open(path)
        .map_err(|err| format!("open `{}` failed: {err}", path.display()))?;
    let meta = file
        .metadata()
        .map_err(|err| format!("fstat `{}` failed: {err}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("`{}` is not a regular file", path.display()));
    }
    Ok(file)
}

fn read_small_regular_file(path: &Path, max_bytes: usize) -> Result<Vec<u8>, String> {
    let mut file = open_regular_nofollow(path)?;
    let mut buf = Vec::new();
    let read = (&mut file)
        .take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut buf)
        .map_err(|err| format!("read `{}` failed: {err}", path.display()))?;
    if read > max_bytes {
        return Err(format!(
            "`{}` exceeds max size of {max_bytes} bytes",
            path.display()
        ));
    }
    Ok(buf)
}

#[derive(Debug)]
pub(super) struct RawReadChunk {
    pub(super) archive_path: String,
    pub(super) bytes: Vec<u8>,
}

#[derive(Debug, Serialize)]
pub(super) struct SourceManifestEntry {
    pub(super) status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) shared_with: Option<String>,
    pub(super) files: Vec<String>,
    pub(super) lines: usize,
    pub(super) raw_bytes: usize,
    pub(super) truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) error: Option<String>,
}

pub(super) fn read_regular_file_tail(
    path: &Path,
    max_lines: usize,
    max_bytes: usize,
) -> Result<(Vec<u8>, usize, bool), String> {
    if max_lines == 0 || max_bytes == 0 {
        return Ok((Vec::new(), 0, true));
    }
    let mut file = open_regular_nofollow(path)?;
    let file_len = file
        .metadata()
        .map_err(|err| format!("fstat `{}` failed: {err}", path.display()))?
        .len();
    if file_len == 0 {
        return Ok((Vec::new(), 0, false));
    }

    let mut pos = file_len;
    let mut collected_rev: Vec<Vec<u8>> = Vec::new();
    let mut total_bytes = 0usize;
    let mut newline_count = 0usize;
    let mut trailing_non_newline = true;
    let mut truncated = false;

    while pos > 0 && total_bytes < max_bytes {
        let step = (pos.min(REVERSE_SCAN_BLOCK_BYTES as u64) as usize)
            .min(max_bytes.saturating_sub(total_bytes));
        if step == 0 {
            truncated = true;
            break;
        }
        let next_pos = pos - step as u64;
        file.seek(SeekFrom::Start(next_pos))
            .map_err(|err| format!("seek `{}` failed: {err}", path.display()))?;
        let mut block = vec![0u8; step];
        file.read_exact(&mut block)
            .map_err(|err| format!("read `{}` failed: {err}", path.display()))?;

        if total_bytes == 0 && block.last() == Some(&b'\n') {
            trailing_non_newline = false;
        }

        let target_newlines = if trailing_non_newline {
            max_lines
        } else {
            max_lines.saturating_add(1)
        };

        let mut cut_idx: Option<usize> = None;
        for (idx, &byte) in block.iter().enumerate().rev() {
            if byte == b'\n' {
                newline_count += 1;
                if newline_count >= target_newlines {
                    cut_idx = Some(idx + 1);
                    break;
                }
            }
        }

        if let Some(start) = cut_idx {
            let tail_slice = block[start..].to_vec();
            total_bytes += tail_slice.len();
            collected_rev.push(tail_slice);
            if next_pos > 0 || start > 0 {
                truncated = true;
            }
            break;
        }

        total_bytes += block.len();
        collected_rev.push(block);
        pos = next_pos;
        if pos > 0 && total_bytes >= max_bytes {
            truncated = true;
            break;
        }
    }

    let mut out = Vec::with_capacity(total_bytes);
    for chunk in collected_rev.into_iter().rev() {
        out.extend_from_slice(&chunk);
    }
    let lines = count_lines(&out);
    Ok((out, lines, truncated))
}

fn count_lines(bytes: &[u8]) -> usize {
    if bytes.is_empty() {
        return 0;
    }
    let nl = bytes.iter().filter(|&&b| b == b'\n').count();
    if bytes.last() == Some(&b'\n') {
        nl
    } else {
        nl + 1
    }
}

pub(super) fn collect_journal_unit(
    journalctl_bin: &Path,
    unit: &str,
    since_secs: u64,
    max_lines: usize,
    max_bytes: usize,
    timeout: Duration,
) -> Result<(Vec<u8>, usize, bool), String> {
    if max_lines == 0 || max_bytes == 0 {
        return Ok((Vec::new(), 0, true));
    }
    let since_arg = format!("-{since_secs}s");
    let lines_arg = max_lines.to_string();
    let mut cmd = Command::new(journalctl_bin);
    cmd.env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("LC_ALL", "C")
        .args([
            "--no-pager",
            "--utc",
            "--output=short-iso-precise",
            "-u",
            unit,
            "--since",
            since_arg.as_str(),
            "-n",
            lines_arg.as_str(),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|err| format!("spawn journalctl for `{unit}` failed: {err}"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "journalctl stdout unavailable".to_string())?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| "journalctl stderr unavailable".to_string())?;

    let read_cap = max_bytes.saturating_add(1);
    let (out_tx, out_rx) = mpsc::sync_channel(1);
    thread::spawn(move || {
        let mut buf = Vec::new();
        let res = stdout
            .take(read_cap as u64)
            .read_to_end(&mut buf)
            .map(|_| buf);
        let _ = out_tx.send(res);
    });
    let (err_tx, err_rx) = mpsc::sync_channel(1);
    thread::spawn(move || {
        let mut buf = Vec::new();
        let res = stderr.take(4096).read_to_end(&mut buf).map(|_| buf);
        let _ = err_tx.send(res);
    });

    let start = Instant::now();
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) => {
                if start.elapsed() >= timeout {
                    timed_out = true;
                    let _ = child.kill();
                    break child.wait();
                }
                thread::sleep(Duration::from_millis(15));
            }
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                break Err(err);
            }
        }
    };

    if timed_out {
        let _ = out_rx.recv_timeout(Duration::from_millis(50));
        let _ = err_rx.recv_timeout(Duration::from_millis(50));
        return Err(format!(
            "journalctl for `{unit}` timed out after {}ms",
            timeout.as_millis()
        ));
    }

    let mut out_bytes = out_rx
        .recv_timeout(Duration::from_secs(1))
        .map_err(|_| "journalctl stdout reader timed out".to_string())?
        .map_err(|err| format!("read journalctl stdout failed: {err}"))?;
    let err_bytes = err_rx
        .recv_timeout(Duration::from_secs(1))
        .ok()
        .and_then(Result::ok)
        .unwrap_or_default();
    let exit_status = status.map_err(|err| format!("wait journalctl failed: {err}"))?;
    let hit_byte_cap = out_bytes.len() > max_bytes;
    if !exit_status.success() && !hit_byte_cap {
        let detail = String::from_utf8_lossy(&err_bytes).trim().to_string();
        return Err(if detail.is_empty() {
            format!("journalctl exited with {exit_status}")
        } else {
            format!("journalctl exited with {exit_status}: {detail}")
        });
    }

    let mut truncated = false;
    if hit_byte_cap {
        out_bytes.truncate(max_bytes);
        truncated = true;
    }
    let lines = count_lines(&out_bytes);
    if lines >= max_lines {
        truncated = true;
    }
    Ok((out_bytes, lines, truncated))
}

pub(super) fn collect_single_source(
    source: LogSourceId,
    requested_set: &[LogSourceId],
    bindings: &SourceBindings,
    query: &DownloadQuery,
    remaining_bundle_bytes: usize,
) -> (Vec<RawReadChunk>, SourceManifestEntry, bool) {
    if remaining_bundle_bytes == 0 {
        return (
            Vec::new(),
            SourceManifestEntry {
                status: "unavailable".to_string(),
                shared_with: None,
                files: Vec::new(),
                lines: 0,
                raw_bytes: 0,
                truncated: true,
                error: Some("bundle raw byte cap reached".to_string()),
            },
            true,
        );
    }

    if source == LogSourceId::Gateway
        && bindings.gateway_unit.is_none()
        && requested_set.contains(&LogSourceId::Launcher)
    {
        return (
            Vec::new(),
            SourceManifestEntry {
                status: "shared".to_string(),
                shared_with: Some("launcher".to_string()),
                files: Vec::new(),
                lines: 0,
                raw_bytes: 0,
                truncated: false,
                error: None,
            },
            false,
        );
    }

    let per_source_cap = bindings
        .source_max_raw_bytes
        .min(MAX_SOURCE_RAW_BYTES)
        .min(remaining_bundle_bytes);
    let mut acc = SourceAccumulator::default();

    match source {
        LogSourceId::Chain => {
            if let Some(ref unit) = bindings.chain_unit {
                let budget = per_source_cap.saturating_sub(acc.used);
                if budget > 0 {
                    let res = collect_journal_unit(
                        &bindings.journalctl_bin,
                        unit,
                        query.since_secs,
                        query.lines_per_source,
                        budget,
                        bindings.journalctl_timeout,
                    );
                    acc.record("logs/chain.journal.log", res, remaining_bundle_bytes);
                }
            }
            if let Some(ref path) = bindings.chain_runtime_log {
                let budget = per_source_cap.saturating_sub(acc.used);
                if budget > 0 {
                    let res =
                        validate_safe_log_file_path(path, "chain_runtime_log").and_then(|()| {
                            read_regular_file_tail(path, query.lines_per_source, budget)
                        });
                    acc.record("logs/chain.runtime.log", res, remaining_bundle_bytes);
                }
            }
        }
        LogSourceId::Launcher => {
            if let Some(ref unit) = bindings.launcher_unit {
                let res = collect_journal_unit(
                    &bindings.journalctl_bin,
                    unit,
                    query.since_secs,
                    query.lines_per_source,
                    per_source_cap,
                    bindings.journalctl_timeout,
                );
                acc.record("logs/launcher.journal.log", res, remaining_bundle_bytes);
            } else {
                acc.errors.push("launcher_unit disabled".to_string());
            }
        }
        LogSourceId::Gateway => {
            let effective_unit = bindings
                .gateway_unit
                .as_deref()
                .or(bindings.launcher_unit.as_deref());
            if let Some(unit) = effective_unit {
                let res = collect_journal_unit(
                    &bindings.journalctl_bin,
                    unit,
                    query.since_secs,
                    query.lines_per_source,
                    per_source_cap,
                    bindings.journalctl_timeout,
                );
                acc.record("logs/gateway.journal.log", res, remaining_bundle_bytes);
            } else {
                acc.errors.push("gateway_unit unavailable".to_string());
            }
        }
        LogSourceId::Updater => {
            if let Some(ref unit) = bindings.updater_unit {
                let res = collect_journal_unit(
                    &bindings.journalctl_bin,
                    unit,
                    query.since_secs,
                    query.lines_per_source,
                    per_source_cap,
                    bindings.journalctl_timeout,
                );
                acc.record("logs/updater.journal.log", res, remaining_bundle_bytes);
            }
            if let Some(ref status_path) = bindings.updater_status_json {
                let budget = per_source_cap
                    .saturating_sub(acc.used)
                    .min(UPDATER_STATUS_MAX_BYTES);
                if budget > 0 {
                    let res = validate_safe_log_file_path(status_path, "updater_status_json")
                        .and_then(|()| read_regular_file_tail(status_path, 500, budget));
                    acc.record("logs/updater.status.json", res, remaining_bundle_bytes);
                }
            }
        }
        LogSourceId::NginxAccess => {
            if let Some(ref path) = bindings.nginx_access_log {
                let res = validate_safe_log_file_path(path, "nginx_access_log").and_then(|()| {
                    read_regular_file_tail(path, query.lines_per_source, per_source_cap)
                });
                acc.record("logs/nginx.access.log", res, remaining_bundle_bytes);
            } else {
                acc.errors.push("nginx_access_log disabled".to_string());
            }
        }
        LogSourceId::NginxError => {
            if let Some(ref path) = bindings.nginx_error_log {
                let res = validate_safe_log_file_path(path, "nginx_error_log").and_then(|()| {
                    read_regular_file_tail(path, query.lines_per_source, per_source_cap)
                });
                acc.record("logs/nginx.error.log", res, remaining_bundle_bytes);
            } else {
                acc.errors.push("nginx_error_log disabled".to_string());
            }
        }
    }

    acc.into_result()
}

#[derive(Default)]
struct SourceAccumulator {
    chunks: Vec<RawReadChunk>,
    errors: Vec<String>,
    used: usize,
    total_lines: usize,
    any_truncated: bool,
    hit_bundle_cap: bool,
}

impl SourceAccumulator {
    fn record(
        &mut self,
        archive_path: &str,
        res: Result<(Vec<u8>, usize, bool), String>,
        remaining_bundle_bytes: usize,
    ) {
        match res {
            Ok((bytes, lines, trunc)) => {
                self.used += bytes.len();
                self.total_lines += lines;
                if trunc {
                    self.any_truncated = true;
                }
                if self.used >= remaining_bundle_bytes {
                    self.hit_bundle_cap = true;
                }
                self.chunks.push(RawReadChunk {
                    archive_path: archive_path.to_string(),
                    bytes,
                });
            }
            Err(err) => self.errors.push(err),
        }
    }

    fn into_result(self) -> (Vec<RawReadChunk>, SourceManifestEntry, bool) {
        let files: Vec<String> = self.chunks.iter().map(|c| c.archive_path.clone()).collect();
        let status = if files.is_empty() {
            "unavailable".to_string()
        } else {
            "ok".to_string()
        };
        let error = if self.errors.is_empty() {
            None
        } else {
            Some(self.errors.join("; "))
        };
        (
            self.chunks,
            SourceManifestEntry {
                status,
                shared_with: None,
                files,
                lines: self.total_lines,
                raw_bytes: self.used,
                truncated: self.any_truncated,
                error,
            },
            self.hit_bundle_cap,
        )
    }
}
