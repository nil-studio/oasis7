use chrono::Utc;
use serde::Serialize;
use std::collections::BTreeMap;
use std::io::Write;
use std::net::{IpAddr, TcpStream};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

mod auth_and_limits;
mod collector;
mod redact_and_archive;
#[cfg(test)]
mod tests;

use auth_and_limits::{
    BulkheadPermit, LogDownloadBulkhead, MAX_RAW_BYTES_PER_10M, PostAuthQuota, PreAuthBlockReason,
    PreAuthIpLimiter, QuotaRejectReason, reject_query_credentials, resolve_client_ip,
    verify_bearer_token,
};
use collector::{
    DownloadQuery, LogSourceId, MAX_LINES_PER_SOURCE, MAX_SINCE_SECS, MAX_SOURCE_RAW_BYTES,
    SourceBindings, SourceManifestEntry, collect_single_source,
};
use redact_and_archive::{UstarBuilder, redact_log_bytes};

pub(super) const OPS_LOG_SOURCES_ROUTE: &str = "/api/ops/logs/sources";
pub(super) const OPS_LOG_DOWNLOAD_ROUTE: &str = "/api/ops/logs/download";
pub(super) const LOG_DOWNLOAD_TOKEN_SHA256_ENV: &str = "OASIS7_LOG_DOWNLOAD_TOKEN_SHA256";

pub(super) const DEFAULT_RATE_PER_10M: u32 = 6;
pub(super) const MAX_RATE_PER_10M: u32 = 60;
pub(super) const DEFAULT_MAX_RAW_MIB: u32 = 32;
pub(super) const MAX_BUNDLE_RAW_MIB: u32 = 64;

const HTTP_EXPORT_WRITE_DEADLINE: Duration = Duration::from_secs(20);
const HTTP_EXPORT_CHUNK_WRITE_TIMEOUT: Duration = Duration::from_secs(5);
const HTTP_WRITE_CHUNK_BYTES: usize = 32 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct LogDownloadCliConfig {
    pub(super) enabled: bool,
    pub(super) config_path: Option<PathBuf>,
    pub(super) rate_per_10m: u32,
    pub(super) max_raw_mib: u32,
}

impl Default for LogDownloadCliConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            config_path: None,
            rate_per_10m: DEFAULT_RATE_PER_10M,
            max_raw_mib: DEFAULT_MAX_RAW_MIB,
        }
    }
}

pub(super) fn is_ops_log_route(path_only: &str) -> bool {
    path_only == "/api/ops/logs" || path_only.starts_with("/api/ops/logs/")
}

#[derive(Debug)]
pub(super) enum OpsLogHttpResponse {
    Json {
        status: u16,
        retry_after_secs: Option<u64>,
        allow_get_only: bool,
        body: serde_json::Value,
    },
    GzipArchive {
        filename: String,
        bytes: Vec<u8>,
        permit: BulkheadPermit,
    },
}

impl OpsLogHttpResponse {
    fn json_error(status: u16, error_code: &str, message: &str) -> Self {
        Self::Json {
            status,
            retry_after_secs: None,
            allow_get_only: status == 405,
            body: serde_json::json!({
                "ok": false,
                "error_code": error_code,
                "message": message,
            }),
        }
    }

    fn rate_limited(error_code: &str, message: &str, retry_after_secs: u64) -> Self {
        let retry = retry_after_secs.max(1);
        Self::Json {
            status: 429,
            retry_after_secs: Some(retry),
            allow_get_only: false,
            body: serde_json::json!({
                "ok": false,
                "error_code": error_code,
                "message": message,
                "retry_after_secs": retry,
            }),
        }
    }
}

#[derive(Debug, Serialize)]
struct BundleManifest {
    schema_version: u32,
    exported_at_utc: String,
    trace_session_id: String,
    query: ManifestQuerySummary,
    bundle_truncated: bool,
    total_raw_bytes: usize,
    sources: BTreeMap<String, SourceManifestEntry>,
}

#[derive(Debug, Serialize)]
struct ManifestQuerySummary {
    since_secs: u64,
    lines_per_source: usize,
    requested_sources: Vec<String>,
}

pub(super) struct OpsLogDownloadService {
    expected_token_sha256: Option<[u8; 32]>,
    bindings: SourceBindings,
    max_bundle_raw_bytes: usize,
    trace_session_id: String,
    pre_auth: Mutex<PreAuthIpLimiter>,
    bulkhead: LogDownloadBulkhead,
    quota: Mutex<PostAuthQuota>,
}

impl OpsLogDownloadService {
    pub(super) fn from_cli_and_os_env(
        cli: &LogDownloadCliConfig,
        raw_digest_env: Option<&std::ffi::OsStr>,
        trace_session_id: String,
    ) -> Result<Option<Self>, String> {
        if !cli.enabled {
            return Ok(None);
        }
        let utf8_digest = match raw_digest_env {
            Some(os_val) => Some(os_val.to_str().ok_or_else(|| {
                format!(
                    "`{LOG_DOWNLOAD_TOKEN_SHA256_ENV}` must be valid UTF-8 64-character hex SHA-256"
                )
            })?),
            None => None,
        };
        Self::from_cli_and_env(cli, utf8_digest, trace_session_id)
    }

    pub(super) fn from_cli_and_env(
        cli: &LogDownloadCliConfig,
        raw_digest_env: Option<&str>,
        trace_session_id: String,
    ) -> Result<Option<Self>, String> {
        if !cli.enabled {
            return Ok(None);
        }
        if !(1..=MAX_RATE_PER_10M).contains(&cli.rate_per_10m) {
            return Err(format!(
                "--log-download-rate-per-10m must be within 1..={MAX_RATE_PER_10M}, got {}",
                cli.rate_per_10m
            ));
        }
        if !(1..=MAX_BUNDLE_RAW_MIB).contains(&cli.max_raw_mib) {
            return Err(format!(
                "--log-download-max-raw-mib must be within 1..={MAX_BUNDLE_RAW_MIB}, got {}",
                cli.max_raw_mib
            ));
        }
        let expected_token_sha256 = match raw_digest_env.map(str::trim).filter(|s| !s.is_empty()) {
            Some(raw_digest) => Some(auth_and_limits::parse_token_sha256_hex(raw_digest)?),
            None => None,
        };
        let bindings = SourceBindings::from_optional_config_file(cli.config_path.as_deref())?;

        Ok(Some(Self::with_bindings(
            expected_token_sha256,
            bindings,
            cli.rate_per_10m,
            (cli.max_raw_mib as usize) * 1024 * 1024,
            MAX_RAW_BYTES_PER_10M,
            trace_session_id,
        )))
    }

    fn with_bindings(
        expected_token_sha256: Option<[u8; 32]>,
        bindings: SourceBindings,
        rate_per_10m: u32,
        max_bundle_raw_bytes: usize,
        max_raw_bytes_per_10m: u64,
        trace_session_id: String,
    ) -> Self {
        Self {
            expected_token_sha256,
            bindings,
            max_bundle_raw_bytes,
            trace_session_id,
            pre_auth: Mutex::new(PreAuthIpLimiter::new()),
            bulkhead: LogDownloadBulkhead::new(),
            quota: Mutex::new(PostAuthQuota::with_byte_cap(
                rate_per_10m,
                max_raw_bytes_per_10m,
            )),
        }
    }

    pub(super) fn handle_request(
        &self,
        method: &str,
        target: &str,
        raw_request: &str,
        peer_ip: IpAddr,
        now: Instant,
    ) -> OpsLogHttpResponse {
        let client_ip = resolve_client_ip(peer_ip, raw_request);
        let path_only = target.split('?').next().unwrap_or(target);

        {
            let Ok(mut pre_auth) = self.pre_auth.lock() else {
                return OpsLogHttpResponse::json_error(
                    500,
                    "internal_error",
                    "pre-auth limiter lock poisoned",
                );
            };
            if let Err(block) = pre_auth.check_and_record_request(client_ip, now) {
                let (code, msg, retry) = match block {
                    PreAuthBlockReason::IpLockedOut { retry_after_secs } => (
                        "ip_locked_out",
                        "too many failed authentication attempts; IP temporarily locked",
                        retry_after_secs,
                    ),
                    PreAuthBlockReason::IpRateExceeded { retry_after_secs } => (
                        "ip_rate_limited",
                        "per-IP request rate exceeded",
                        retry_after_secs,
                    ),
                };
                tracing::warn!(
                    event = "ops_log_download",
                    %client_ip,
                    route = path_only,
                    outcome = code,
                    retry_after_secs = retry,
                    "ops log request rejected by pre-auth limiter"
                );
                return OpsLogHttpResponse::rate_limited(code, msg, retry);
            }
        }

        if !method.eq_ignore_ascii_case("GET") {
            return OpsLogHttpResponse::json_error(
                405,
                "method_not_allowed",
                "only GET is supported on diagnostic log endpoints",
            );
        }

        if let Err(msg) = reject_query_credentials(target) {
            tracing::warn!(
                event = "ops_log_download",
                %client_ip,
                route = path_only,
                outcome = "query_credentials_forbidden",
                "rejected credential parameter in URL query"
            );
            return OpsLogHttpResponse::json_error(400, "query_credentials_forbidden", msg);
        }

        if let Some(ref expected_digest) = self.expected_token_sha256
            && let Err(auth_err) = verify_bearer_token(raw_request, expected_digest)
        {
            let locked_secs = self
                .pre_auth
                .lock()
                .ok()
                .and_then(|mut limiter| limiter.record_auth_failure(client_ip, now));
            tracing::warn!(
                event = "ops_log_download",
                %client_ip,
                route = path_only,
                outcome = "unauthorized",
                reason = auth_err,
                lockout_triggered_secs = locked_secs.unwrap_or(0),
                "ops log authentication failed"
            );
            return OpsLogHttpResponse::json_error(
                401,
                "unauthorized",
                "valid Authorization Bearer token is required",
            );
        }

        match path_only {
            OPS_LOG_SOURCES_ROUTE => self.handle_sources(target, client_ip, now),
            OPS_LOG_DOWNLOAD_ROUTE => self.handle_download(target, client_ip, now),
            _ => OpsLogHttpResponse::json_error(404, "not_found", "unknown diagnostic log route"),
        }
    }

    fn handle_sources(&self, target: &str, client_ip: IpAddr, now: Instant) -> OpsLogHttpResponse {
        if target.split_once('?').is_some_and(|(_, q)| !q.is_empty()) {
            return OpsLogHttpResponse::json_error(
                400,
                "invalid_query",
                "/api/ops/logs/sources does not accept query parameters",
            );
        }
        let Ok(mut quota) = self.quota.lock() else {
            return OpsLogHttpResponse::json_error(500, "internal_error", "quota lock poisoned");
        };
        let snap = quota.snapshot(now);
        tracing::info!(
            event = "ops_log_sources",
            %client_ip,
            outcome = "ok",
            auth_required = self.expected_token_sha256.is_some(),
            remaining_exports = snap.remaining_exports_in_window,
            "queried ops log sources and quota"
        );
        OpsLogHttpResponse::Json {
            status: 200,
            retry_after_secs: None,
            allow_get_only: false,
            body: serde_json::json!({
                "ok": true,
                "auth_required": self.expected_token_sha256.is_some(),
                "sources": LogSourceId::ALL.iter().map(|s| s.as_str()).collect::<Vec<_>>(),
                "in_flight": self.bulkhead.in_flight(),
                "limits": {
                    "max_concurrent_downloads": 1,
                    "max_bundle_raw_bytes": self.max_bundle_raw_bytes,
                    "source_max_raw_bytes": self.bindings.source_max_raw_bytes.min(MAX_SOURCE_RAW_BYTES),
                    "max_since_secs": MAX_SINCE_SECS,
                    "max_lines_per_source": MAX_LINES_PER_SOURCE,
                },
                "quota": {
                    "window_secs": 600,
                    "max_exports_per_10m": snap.max_exports_per_10m,
                    "used_exports_in_window": snap.used_exports_in_window,
                    "remaining_exports_in_window": snap.remaining_exports_in_window,
                    "max_raw_bytes_per_10m": snap.max_raw_bytes_per_10m,
                    "used_raw_bytes_in_window": snap.used_raw_bytes_in_window,
                    "remaining_raw_bytes_in_window": snap.remaining_raw_bytes_in_window,
                    "cooldown_remaining_secs": snap.cooldown_remaining_secs,
                }
            }),
        }
    }

    fn handle_download(&self, target: &str, client_ip: IpAddr, now: Instant) -> OpsLogHttpResponse {
        let query = match DownloadQuery::parse_from_target(target) {
            Ok(q) => q,
            Err(err) => {
                return OpsLogHttpResponse::json_error(400, "invalid_query", &err);
            }
        };

        let Some(permit) = self.bulkhead.try_acquire() else {
            tracing::warn!(
                event = "ops_log_download",
                %client_ip,
                outcome = "export_in_progress",
                "rejected concurrent log download while another export is active"
            );
            return OpsLogHttpResponse::rate_limited(
                "export_in_progress",
                "another diagnostic log export is already in progress",
                10,
            );
        };

        {
            let Ok(mut quota) = self.quota.lock() else {
                return OpsLogHttpResponse::json_error(
                    500,
                    "internal_error",
                    "quota lock poisoned",
                );
            };
            if let Err(reject) = quota.check_admission(now) {
                let (code, msg, retry) = match reject {
                    QuotaRejectReason::Cooldown { retry_after_secs } => (
                        "cooldown_active",
                        "minimum cooldown between log downloads has not elapsed",
                        retry_after_secs,
                    ),
                    QuotaRejectReason::CountExceeded { retry_after_secs } => (
                        "download_quota_exceeded",
                        "10-minute log download count quota exceeded",
                        retry_after_secs,
                    ),
                    QuotaRejectReason::BytesExceeded { retry_after_secs } => (
                        "byte_quota_exceeded",
                        "10-minute log download byte quota exceeded",
                        retry_after_secs,
                    ),
                };
                tracing::warn!(
                    event = "ops_log_download",
                    %client_ip,
                    outcome = code,
                    retry_after_secs = retry,
                    "rejected log download due to post-auth quota"
                );
                return OpsLogHttpResponse::rate_limited(code, msg, retry);
            }
        }

        let started = Instant::now();
        let now_utc = Utc::now();
        let mtime_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let mut tar = UstarBuilder::new(mtime_secs);
        let mut total_raw_bytes = 0usize;
        let mut bundle_truncated = false;
        let mut manifest_sources = BTreeMap::new();

        for &source in &query.sources {
            let remaining = self.max_bundle_raw_bytes.saturating_sub(total_raw_bytes);
            let (chunks, entry, hit_cap) =
                collect_single_source(source, &query.sources, &self.bindings, &query, remaining);
            if hit_cap {
                bundle_truncated = true;
            }
            for chunk in chunks {
                total_raw_bytes += chunk.bytes.len();
                let redacted = redact_log_bytes(&chunk.bytes);
                if let Err(err) = tar.add_regular_file(&chunk.archive_path, &redacted) {
                    return OpsLogHttpResponse::json_error(500, "archive_error", &err);
                }
            }
            manifest_sources.insert(source.as_str().to_string(), entry);
        }

        let manifest = BundleManifest {
            schema_version: 1,
            exported_at_utc: now_utc.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
            trace_session_id: self.trace_session_id.clone(),
            query: ManifestQuerySummary {
                since_secs: query.since_secs,
                lines_per_source: query.lines_per_source,
                requested_sources: query
                    .sources
                    .iter()
                    .map(|s| s.as_str().to_string())
                    .collect(),
            },
            bundle_truncated,
            total_raw_bytes,
            sources: manifest_sources,
        };
        let manifest_bytes = match serde_json::to_vec_pretty(&manifest) {
            Ok(mut bytes) => {
                bytes.push(b'\n');
                bytes
            }
            Err(_) => {
                return OpsLogHttpResponse::json_error(
                    500,
                    "manifest_error",
                    "failed to serialize archive manifest",
                );
            }
        };
        if let Err(err) = tar.add_regular_file("manifest.json", &manifest_bytes) {
            return OpsLogHttpResponse::json_error(500, "archive_error", &err);
        }
        let gz_bytes = tar.finish_gzip();

        let finish_instant = now + started.elapsed();
        if let Ok(mut quota) = self.quota.lock() {
            quota.record_completed(finish_instant, total_raw_bytes as u64);
        }

        let filename = format!(
            "oasis7-ecs-logs-{}.tar.gz",
            now_utc.format("%Y%m%dT%H%M%SZ")
        );
        tracing::info!(
            event = "ops_log_download",
            %client_ip,
            outcome = "ok",
            since_secs = query.since_secs,
            lines_per_source = query.lines_per_source,
            raw_bytes = total_raw_bytes,
            compressed_bytes = gz_bytes.len(),
            bundle_truncated,
            elapsed_ms = started.elapsed().as_millis() as u64,
            "completed controlled diagnostic log export"
        );

        OpsLogHttpResponse::GzipArchive {
            filename,
            bytes: gz_bytes,
            permit,
        }
    }
}

pub(super) fn write_ops_http_response(
    stream: &mut TcpStream,
    response: OpsLogHttpResponse,
) -> Result<(), String> {
    match response {
        OpsLogHttpResponse::Json {
            status,
            retry_after_secs,
            allow_get_only,
            body,
        } => {
            let payload = serde_json::to_vec(&body)
                .map_err(|err| format!("serialize ops JSON response failed: {err}"))?;
            let status_text = match status {
                200 => "OK",
                400 => "Bad Request",
                401 => "Unauthorized",
                404 => "Not Found",
                405 => "Method Not Allowed",
                429 => "Too Many Requests",
                _ => "Internal Server Error",
            };
            let mut extra = String::from(
                "Cache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nContent-Security-Policy: default-src 'none'; frame-ancestors 'none'\r\n",
            );
            if let Some(retry) = retry_after_secs {
                extra.push_str(&format!("Retry-After: {retry}\r\n"));
            }
            if allow_get_only {
                extra.push_str("Allow: GET\r\n");
            }
            let headers = format!(
                "HTTP/1.1 {status} {status_text}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\n{extra}Connection: close\r\n\r\n",
                payload.len()
            );
            let _ = stream.set_write_timeout(Some(HTTP_EXPORT_CHUNK_WRITE_TIMEOUT));
            stream
                .write_all(headers.as_bytes())
                .and_then(|()| stream.write_all(&payload))
                .and_then(|()| stream.flush())
                .map_err(|err| format!("write ops JSON response failed: {err}"))
        }
        OpsLogHttpResponse::GzipArchive {
            filename,
            bytes,
            permit,
        } => {
            let _ = stream.set_write_timeout(Some(HTTP_EXPORT_CHUNK_WRITE_TIMEOUT));
            let deadline = Instant::now() + HTTP_EXPORT_WRITE_DEADLINE;
            let headers = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/gzip\r\nContent-Disposition: attachment; filename=\"{filename}\"\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
                bytes.len()
            );
            stream
                .write_all(headers.as_bytes())
                .map_err(|err| format!("write ops archive headers failed: {err}"))?;
            for chunk in bytes.chunks(HTTP_WRITE_CHUNK_BYTES) {
                if Instant::now() >= deadline {
                    return Err("ops log archive response exceeded 20s write deadline".to_string());
                }
                stream
                    .write_all(chunk)
                    .map_err(|err| format!("write ops archive chunk failed: {err}"))?;
            }
            let res = stream
                .flush()
                .map_err(|err| format!("flush ops archive stream failed: {err}"));
            drop(permit);
            res
        }
    }
}
