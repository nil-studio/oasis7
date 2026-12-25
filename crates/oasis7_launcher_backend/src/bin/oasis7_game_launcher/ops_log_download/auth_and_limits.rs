use sha2::{Digest, Sha256};
use std::collections::{HashMap, VecDeque};
use std::net::IpAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

pub(super) const MAX_TRACKED_IPS: usize = 1024;
pub(super) const PRE_AUTH_RATE_WINDOW: Duration = Duration::from_secs(60);
pub(super) const PRE_AUTH_MAX_REQUESTS_PER_MIN: usize = 10;
pub(super) const PRE_AUTH_FAIL_WINDOW: Duration = Duration::from_secs(5 * 60);
pub(super) const PRE_AUTH_MAX_FAILURES: usize = 5;
pub(super) const PRE_AUTH_LOCKOUT_DURATION: Duration = Duration::from_secs(15 * 60);

pub(super) const POST_AUTH_WINDOW: Duration = Duration::from_secs(10 * 60);
pub(super) const POST_AUTH_COOLDOWN: Duration = Duration::from_secs(5);
pub(super) const MAX_RAW_BYTES_PER_10M: u64 = 128 * 1024 * 1024;

const EMPTY_STRING_SHA256_HEX: &str =
    "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

const FORBIDDEN_QUERY_KEYS: &[&str] = &[
    "token",
    "access_token",
    "auth",
    "auth_token",
    "authorization",
    "bearer",
    "key",
    "api_key",
    "secret",
    "password",
    "approval_code",
    "release_token",
];

pub(super) fn parse_token_sha256_hex(raw: &str) -> Result<[u8; 32], String> {
    let trimmed = raw.trim();
    if trimmed.len() != 64 || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(
            "OASIS7_LOG_DOWNLOAD_TOKEN_SHA256 must be a 64-character hexadecimal SHA-256 digest"
                .to_string(),
        );
    }
    if trimmed.eq_ignore_ascii_case(EMPTY_STRING_SHA256_HEX) {
        return Err(
            "OASIS7_LOG_DOWNLOAD_TOKEN_SHA256 must not be the SHA-256 digest of an empty string"
                .to_string(),
        );
    }
    let decoded = hex::decode(trimmed)
        .map_err(|_| "OASIS7_LOG_DOWNLOAD_TOKEN_SHA256 contains invalid hex".to_string())?;
    let mut out = [0u8; 32];
    out.copy_from_slice(&decoded);
    if out.iter().all(|&b| b == 0) || out.iter().all(|&b| b == 0xff) {
        return Err(
            "OASIS7_LOG_DOWNLOAD_TOKEN_SHA256 must not be an all-zero or all-ff placeholder digest"
                .to_string(),
        );
    }
    Ok(out)
}

pub(super) fn constant_time_eq_32(lhs: &[u8; 32], rhs: &[u8; 32]) -> bool {
    let mut acc = 0u8;
    for idx in 0..32 {
        acc |= std::hint::black_box(lhs[idx] ^ rhs[idx]);
    }
    std::hint::black_box(acc) == 0
}

pub(super) fn normalize_ip(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6
            .to_ipv4_mapped()
            .map(IpAddr::V4)
            .unwrap_or(IpAddr::V6(v6)),
        IpAddr::V4(v4) => IpAddr::V4(v4),
    }
}

pub(super) fn resolve_client_ip(peer: IpAddr, raw_request: &str) -> IpAddr {
    let peer = normalize_ip(peer);
    if !peer.is_loopback() {
        return peer;
    }
    let mut found: Option<IpAddr> = None;
    for line in raw_request.lines().skip(1) {
        let trimmed = line.trim_end_matches('\r');
        if trimmed.is_empty() {
            break;
        }
        let Some((name, value)) = trimmed.split_once(':') else {
            continue;
        };
        if name.trim().eq_ignore_ascii_case("x-real-ip") {
            let candidate = value.trim();
            if found.is_some() || candidate.contains(',') {
                return peer;
            }
            let Ok(parsed) = candidate.parse::<IpAddr>() else {
                return peer;
            };
            found = Some(normalize_ip(parsed));
        }
    }
    found.unwrap_or(peer)
}

pub(super) fn reject_query_credentials(target: &str) -> Result<(), &'static str> {
    let Some((_, query)) = target.split_once('?') else {
        return Ok(());
    };
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let raw_key = pair.split_once('=').map(|(k, _)| k).unwrap_or(pair);
        let decoded_key = percent_decode_ascii_lossy(raw_key);
        let lowered = decoded_key.trim().to_ascii_lowercase();
        if FORBIDDEN_QUERY_KEYS.contains(&lowered.as_str()) {
            return Err("credentials must not be supplied in URL query parameters");
        }
    }
    Ok(())
}

fn percent_decode_ascii_lossy(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut idx = 0;
    while idx < bytes.len() {
        if bytes[idx] == b'%'
            && idx + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_nibble(bytes[idx + 1]), hex_nibble(bytes[idx + 2]))
        {
            out.push((hi << 4) | lo);
            idx += 3;
            continue;
        }
        if bytes[idx] == b'+' {
            out.push(b' ');
        } else {
            out.push(bytes[idx]);
        }
        idx += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

pub(super) fn verify_bearer_token(
    raw_request: &str,
    expected_sha256: &[u8; 32],
) -> Result<(), &'static str> {
    let mut bearer_value: Option<&str> = None;
    for line in raw_request.lines().skip(1) {
        let trimmed = line.trim_end_matches('\r');
        if trimmed.is_empty() {
            break;
        }
        let Some((name, value)) = trimmed.split_once(':') else {
            continue;
        };
        if name.trim().eq_ignore_ascii_case("authorization") {
            if bearer_value.is_some() {
                return Err("multiple_authorization_headers");
            }
            bearer_value = Some(value.trim());
        }
    }
    let Some(header_val) = bearer_value else {
        return Err("missing_authorization_header");
    };
    let Some((scheme, rest)) = header_val.split_once(char::is_whitespace) else {
        return Err("invalid_authorization_scheme");
    };
    if !scheme.eq_ignore_ascii_case("bearer") {
        return Err("invalid_authorization_scheme");
    }
    let token = rest.trim();
    if !(32..=256).contains(&token.len())
        || !token
            .bytes()
            .all(|b| b.is_ascii_graphic() && !b.is_ascii_whitespace())
    {
        return Err("invalid_bearer_token_format");
    }
    let digest = Sha256::digest(token.as_bytes());
    let mut actual = [0u8; 32];
    actual.copy_from_slice(&digest);
    if constant_time_eq_32(&actual, expected_sha256) {
        Ok(())
    } else {
        Err("invalid_bearer_token")
    }
}

#[derive(Debug)]
struct IpEntry {
    requests: VecDeque<Instant>,
    failures: VecDeque<Instant>,
    blocked_until: Option<Instant>,
    last_seen: Instant,
}

impl IpEntry {
    fn new(now: Instant) -> Self {
        Self {
            requests: VecDeque::new(),
            failures: VecDeque::new(),
            blocked_until: None,
            last_seen: now,
        }
    }

    fn prune(&mut self, now: Instant) {
        while let Some(&front) = self.requests.front() {
            if now.saturating_duration_since(front) >= PRE_AUTH_RATE_WINDOW {
                self.requests.pop_front();
            } else {
                break;
            }
        }
        while let Some(&front) = self.failures.front() {
            if now.saturating_duration_since(front) >= PRE_AUTH_FAIL_WINDOW {
                self.failures.pop_front();
            } else {
                break;
            }
        }
        if let Some(until) = self.blocked_until
            && now >= until
        {
            self.blocked_until = None;
        }
    }

    fn is_idle(&self) -> bool {
        self.requests.is_empty() && self.failures.is_empty() && self.blocked_until.is_none()
    }
}

#[derive(Debug, Default)]
pub(super) struct PreAuthIpLimiter {
    entries: HashMap<IpAddr, IpEntry>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PreAuthBlockReason {
    IpLockedOut { retry_after_secs: u64 },
    IpRateExceeded { retry_after_secs: u64 },
}

impl PreAuthIpLimiter {
    pub(super) fn new() -> Self {
        Self {
            entries: HashMap::new(),
        }
    }

    pub(super) fn check_and_record_request(
        &mut self,
        ip: IpAddr,
        now: Instant,
    ) -> Result<(), PreAuthBlockReason> {
        let ip = normalize_ip(ip);
        if !self.entries.contains_key(&ip) && self.entries.len() >= MAX_TRACKED_IPS {
            self.evict_one(now);
        }
        let entry = self.entries.entry(ip).or_insert_with(|| IpEntry::new(now));
        entry.prune(now);
        entry.last_seen = now;
        if let Some(until) = entry.blocked_until
            && until > now
        {
            let secs = until.saturating_duration_since(now).as_secs().max(1);
            return Err(PreAuthBlockReason::IpLockedOut {
                retry_after_secs: secs,
            });
        }
        if entry.requests.len() >= PRE_AUTH_MAX_REQUESTS_PER_MIN {
            let retry_after_secs = entry
                .requests
                .front()
                .map(|&oldest| {
                    PRE_AUTH_RATE_WINDOW
                        .saturating_sub(now.saturating_duration_since(oldest))
                        .as_secs()
                        .max(1)
                })
                .unwrap_or(10);
            return Err(PreAuthBlockReason::IpRateExceeded { retry_after_secs });
        }
        entry.requests.push_back(now);
        Ok(())
    }

    pub(super) fn record_auth_failure(&mut self, ip: IpAddr, now: Instant) -> Option<u64> {
        let ip = normalize_ip(ip);
        if !self.entries.contains_key(&ip) && self.entries.len() >= MAX_TRACKED_IPS {
            self.evict_one(now);
        }
        let entry = self.entries.entry(ip).or_insert_with(|| IpEntry::new(now));
        entry.prune(now);
        entry.last_seen = now;
        entry.failures.push_back(now);
        if entry.failures.len() >= PRE_AUTH_MAX_FAILURES {
            let until = now + PRE_AUTH_LOCKOUT_DURATION;
            entry.blocked_until = Some(until);
            entry.failures.clear();
            return Some(PRE_AUTH_LOCKOUT_DURATION.as_secs());
        }
        None
    }

    pub(super) fn tracked_ip_count(&self) -> usize {
        self.entries.len()
    }

    fn evict_one(&mut self, now: Instant) {
        self.entries.retain(|_, entry| {
            entry.prune(now);
            !entry.is_idle()
        });
        if self.entries.len() < MAX_TRACKED_IPS {
            return;
        }
        // Prefer evicting the oldest non-locked entry first so active lockouts remain enforced.
        let candidate = self
            .entries
            .iter()
            .filter(|(_, entry)| entry.blocked_until.is_none())
            .min_by_key(|(_, entry)| entry.last_seen)
            .or_else(|| self.entries.iter().min_by_key(|(_, entry)| entry.last_seen))
            .map(|(&ip, _)| ip);
        if let Some(victim) = candidate {
            self.entries.remove(&victim);
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct LogDownloadBulkhead(Arc<AtomicUsize>);

#[derive(Debug)]
pub(super) struct BulkheadPermit(Arc<AtomicUsize>);

impl LogDownloadBulkhead {
    pub(super) fn new() -> Self {
        Self(Arc::new(AtomicUsize::new(0)))
    }

    pub(super) fn try_acquire(&self) -> Option<BulkheadPermit> {
        self.0
            .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| BulkheadPermit(Arc::clone(&self.0)))
    }

    pub(super) fn in_flight(&self) -> usize {
        self.0.load(Ordering::Acquire)
    }
}

impl Drop for BulkheadPermit {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

#[derive(Debug)]
pub(super) struct PostAuthQuota {
    max_exports_per_10m: u32,
    max_raw_bytes_per_10m: u64,
    history: VecDeque<(Instant, u64)>,
    last_export_at: Option<Instant>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum QuotaRejectReason {
    Cooldown { retry_after_secs: u64 },
    CountExceeded { retry_after_secs: u64 },
    BytesExceeded { retry_after_secs: u64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct QuotaSnapshot {
    pub(super) max_exports_per_10m: u32,
    pub(super) used_exports_in_window: u32,
    pub(super) remaining_exports_in_window: u32,
    pub(super) max_raw_bytes_per_10m: u64,
    pub(super) used_raw_bytes_in_window: u64,
    pub(super) remaining_raw_bytes_in_window: u64,
    pub(super) cooldown_remaining_secs: u64,
}

impl PostAuthQuota {
    pub(super) fn new(max_exports_per_10m: u32) -> Self {
        Self::with_byte_cap(max_exports_per_10m, MAX_RAW_BYTES_PER_10M)
    }

    pub(super) fn with_byte_cap(max_exports_per_10m: u32, max_raw_bytes_per_10m: u64) -> Self {
        Self {
            max_exports_per_10m,
            max_raw_bytes_per_10m,
            history: VecDeque::new(),
            last_export_at: None,
        }
    }

    fn prune(&mut self, now: Instant) {
        while let Some(&(ts, _)) = self.history.front() {
            if now.saturating_duration_since(ts) >= POST_AUTH_WINDOW {
                self.history.pop_front();
            } else {
                break;
            }
        }
    }

    pub(super) fn check_admission(&mut self, now: Instant) -> Result<(), QuotaRejectReason> {
        self.prune(now);
        if let Some(last) = self.last_export_at {
            let elapsed = now.saturating_duration_since(last);
            if elapsed < POST_AUTH_COOLDOWN {
                let rem = POST_AUTH_COOLDOWN.saturating_sub(elapsed).as_secs().max(1);
                return Err(QuotaRejectReason::Cooldown {
                    retry_after_secs: rem,
                });
            }
        }
        if self.history.len() >= self.max_exports_per_10m as usize {
            let retry_after_secs = self
                .history
                .front()
                .map(|&(oldest, _)| {
                    POST_AUTH_WINDOW
                        .saturating_sub(now.saturating_duration_since(oldest))
                        .as_secs()
                        .max(1)
                })
                .unwrap_or(10);
            return Err(QuotaRejectReason::CountExceeded { retry_after_secs });
        }
        let used_bytes: u64 = self.history.iter().map(|&(_, b)| b).sum();
        if used_bytes >= self.max_raw_bytes_per_10m {
            let retry_after_secs = self
                .history
                .front()
                .map(|&(oldest, _)| {
                    POST_AUTH_WINDOW
                        .saturating_sub(now.saturating_duration_since(oldest))
                        .as_secs()
                        .max(1)
                })
                .unwrap_or(30);
            return Err(QuotaRejectReason::BytesExceeded { retry_after_secs });
        }
        Ok(())
    }

    pub(super) fn record_completed(&mut self, now: Instant, raw_bytes: u64) {
        self.prune(now);
        self.history.push_back((now, raw_bytes));
        self.last_export_at = Some(now);
    }

    pub(super) fn snapshot(&mut self, now: Instant) -> QuotaSnapshot {
        self.prune(now);
        let used_exports = self.history.len() as u32;
        let used_bytes: u64 = self.history.iter().map(|&(_, b)| b).sum();
        let cooldown_remaining_secs = self
            .last_export_at
            .and_then(|last| {
                let elapsed = now.saturating_duration_since(last);
                (elapsed < POST_AUTH_COOLDOWN)
                    .then(|| POST_AUTH_COOLDOWN.saturating_sub(elapsed).as_secs().max(1))
            })
            .unwrap_or(0);
        QuotaSnapshot {
            max_exports_per_10m: self.max_exports_per_10m,
            used_exports_in_window: used_exports,
            remaining_exports_in_window: self.max_exports_per_10m.saturating_sub(used_exports),
            max_raw_bytes_per_10m: self.max_raw_bytes_per_10m,
            used_raw_bytes_in_window: used_bytes,
            remaining_raw_bytes_in_window: self.max_raw_bytes_per_10m.saturating_sub(used_bytes),
            cooldown_remaining_secs,
        }
    }
}
