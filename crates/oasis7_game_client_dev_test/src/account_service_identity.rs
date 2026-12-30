//! Optional OASIS7 official identity adapter for standalone `account-service-v1`.
//!
//! Keeps `account-service-v1` (`/accounts/mcp`) completely independent of game/world runtime
//! and OASIS7 identity availability while allowing supported native clients to cross-verify an
//! authorized short-lived `oasis7` directory session against a live official `IdentityClient`
//! `/api/public/hosted-account/v2/session` check. Never exports long-lived credentials, cookies,
//! signing keys, bearer tokens, or session references to stdout/logs, and never claims world
//! admission or world execution authority.

use crate::identity_client::{IdentityClient, IdentityClientConfig, hosted_http_client};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fmt,
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use zeroize::Zeroizing;

#[cfg(test)]
#[path = "account_service_identity_tests.rs"]
mod tests;

pub const ACCOUNT_SERVICE_MCP_PATH: &str = "/accounts/mcp";
pub const ACCOUNT_SERVICE_TOOL_NAME: &str = "account_service_call";
pub const OASIS7_PROVIDER_ID: &str = "oasis7";
pub const MAX_SHORT_SESSION_TTL_SECS: u64 = 3600;
const MAX_MCP_RESPONSE_BYTES: usize = 65536;

pub const HELP: &str = "oasis7_game_client account-service-accounts --service-config <service.json>\n\
  oasis7_game_client account-service-open --service-config <service.json> --grant-ref <grant-ref> --ttl-secs <1..3600> --out-session-file <new-0600-path>\n\
  oasis7_game_client account-service-describe --service-config <service.json> --session-file <0600-path>\n\
  oasis7_game_client account-service-close --service-config <service.json> --session-file <0600-path>\n\
  oasis7_game_client account-service-oasis7-enrollment --identity-config <identity.json> --operation <login-op-id>\n\
  oasis7_game_client account-service-oasis7-verify --service-config <service.json> --session-file <0600-path> --identity-config <identity.json> --operation <login-op-id> [--expected-environment <env>]\n\
Bearer token and session reference files must be absolute owner-only 0600 files; identity vault unlock bytes must arrive via non-terminal private stdin.";

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AccountServiceClientConfig {
    pub endpoint: String,
    pub bearer_token_file: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connect_proxy: Option<String>,
    #[cfg(test)]
    #[serde(skip)]
    pub(crate) test_loopback: bool,
}

impl fmt::Debug for AccountServiceClientConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AccountServiceClientConfig")
            .field("endpoint", &self.endpoint)
            .field("bearer_token_file", &"<private-0600-path>")
            .finish()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountServiceErrorKind {
    InvalidConfiguration,
    Unauthorized,
    OriginOrAccessDenied,
    GrantUnavailable,
    SessionUnavailable,
    SessionScopeDenied,
    InvalidExpiry,
    CredentialUnavailable,
    CallLimitExhausted,
    ProviderMismatch,
    AccountMismatch,
    EnvironmentMismatch,
    OfficialIdentityUnavailable,
    ServiceUnavailable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountServiceAdapterError {
    pub kind: AccountServiceErrorKind,
    pub code: &'static str,
    pub detail: String,
}

impl AccountServiceAdapterError {
    fn new(kind: AccountServiceErrorKind, code: &'static str, detail: impl Into<String>) -> Self {
        Self {
            kind,
            code,
            detail: detail.into(),
        }
    }
}

impl fmt::Display for AccountServiceAdapterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.detail)
    }
}

impl std::error::Error for AccountServiceAdapterError {}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AccountServiceUsage {
    pub used: u64,
    pub limit: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AccountServiceDirectoryAccount {
    pub grant_ref: String,
    pub account_ref: String,
    pub account_id: String,
    pub alias: String,
    pub provider: String,
    pub environment: String,
    pub credential_version: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AccountServiceListOutcome {
    pub policy_generation: u64,
    pub accounts: Vec<AccountServiceDirectoryAccount>,
    pub usage: AccountServiceUsage,
}

pub struct AccountServiceOpenedSession {
    pub policy_generation: u64,
    session_ref: Zeroizing<String>,
    pub account: AccountServiceDirectoryAccount,
    pub expires_at_unix: u64,
    pub usage: AccountServiceUsage,
}

impl AccountServiceOpenedSession {
    pub fn session_ref(&self) -> &str {
        self.session_ref.as_str()
    }

    pub fn public_summary(&self) -> Value {
        json!({
            "policy_generation": self.policy_generation,
            "account": self.account,
            "expires_at_unix": self.expires_at_unix,
            "usage": self.usage,
            "session_material_persisted_privately": true,
        })
    }
}

impl fmt::Debug for AccountServiceOpenedSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AccountServiceOpenedSession")
            .field("policy_generation", &self.policy_generation)
            .field("session_ref", &"<redacted>")
            .field("account", &self.account)
            .field("expires_at_unix", &self.expires_at_unix)
            .field("usage", &self.usage)
            .finish()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AccountServiceDescribeOutcome {
    pub policy_generation: u64,
    pub account: AccountServiceDirectoryAccount,
    pub usage: AccountServiceUsage,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AccountServiceCloseOutcome {
    pub policy_generation: u64,
    pub closed: bool,
    pub usage: AccountServiceUsage,
}

/// Explicit boundary flags separating directory registration, official OASIS7 authentication,
/// short-lived account-service session validity, and world admission / world execution.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Oasis7IdentityStageBoundaries {
    pub directory_registered: bool,
    pub official_identity_authenticated: bool,
    pub account_service_session_active: bool,
    pub world_admission_verified: bool,
    pub world_execution_authorized: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Oasis7DirectoryEnrollmentDescriptor {
    pub provider: &'static str,
    pub account_id: String,
    pub environment: String,
    pub identity_service_id: String,
    pub canonical_environment_tuple: String,
    pub public_key: String,
    pub stages: Oasis7IdentityStageBoundaries,
    pub next_action: &'static str,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct VerifiedOasis7AccountSession {
    pub policy_generation: u64,
    pub grant_ref: String,
    pub directory_account_ref: String,
    pub account_id: String,
    pub alias: String,
    pub provider: String,
    pub environment: String,
    pub identity_service_id: String,
    pub public_key: String,
    pub credential_version: u64,
    pub usage: AccountServiceUsage,
    pub stages: Oasis7IdentityStageBoundaries,
    pub next_action: &'static str,
}

pub struct AccountServiceClient {
    endpoint: String,
    bearer_token: Zeroizing<String>,
    http: reqwest::blocking::Client,
}

impl fmt::Debug for AccountServiceClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AccountServiceClient")
            .field("endpoint", &self.endpoint)
            .finish()
    }
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn bounded_token(s: &str, max: usize) -> bool {
    !s.is_empty() && s.len() <= max && !s.chars().any(char::is_control)
}

fn is_hex_64(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn validate_service_origin(
    config: &AccountServiceClientConfig,
) -> Result<(), AccountServiceAdapterError> {
    let url = reqwest::Url::parse(&config.endpoint).map_err(|_| {
        AccountServiceAdapterError::new(
            AccountServiceErrorKind::InvalidConfiguration,
            "invalid_service_endpoint",
            "account service endpoint is not a valid URL",
        )
    })?;
    #[cfg(not(test))]
    let loopback = false;
    #[cfg(test)]
    let loopback = config.test_loopback
        && url.scheme() == "http"
        && url.host_str().is_some_and(|h| {
            h.parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
        });
    if (!loopback && url.scheme() != "https")
        || url.origin().ascii_serialization() != config.endpoint
        || url.query().is_some()
        || url.fragment().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(AccountServiceAdapterError::new(
            AccountServiceErrorKind::InvalidConfiguration,
            "invalid_service_endpoint",
            "account service endpoint must be an exact HTTPS origin without path, query, or userinfo",
        ));
    }
    Ok(())
}

fn read_private_hex_secret(
    path: &Path,
    err_code: &'static str,
) -> Result<Zeroizing<String>, AccountServiceAdapterError> {
    let raw = Zeroizing::new(
        crate::dev_test_private_config::read_private_config(path).map_err(|e| {
            AccountServiceAdapterError::new(
                AccountServiceErrorKind::InvalidConfiguration,
                err_code,
                e,
            )
        })?,
    );
    let text = std::str::from_utf8(&raw).map_err(|_| {
        AccountServiceAdapterError::new(
            AccountServiceErrorKind::InvalidConfiguration,
            err_code,
            "private token file must be valid UTF-8",
        )
    })?;
    let trimmed = Zeroizing::new(text.trim_matches(['\r', '\n']).to_owned());
    if !is_hex_64(&trimmed) {
        return Err(AccountServiceAdapterError::new(
            AccountServiceErrorKind::InvalidConfiguration,
            err_code,
            "expected a 64-character lowercase hex secret in private mode-0600 file",
        ));
    }
    Ok(trimmed)
}

fn write_exclusive_private_secret(
    path: &Path,
    secret_hex: &str,
) -> Result<(), AccountServiceAdapterError> {
    if !path.is_absolute() {
        return Err(AccountServiceAdapterError::new(
            AccountServiceErrorKind::InvalidConfiguration,
            "private_session_output_invalid",
            "session output file must be an absolute path",
        ));
    }
    crate::runtime_broker::trusted_ancestors(path).map_err(|e| {
        AccountServiceAdapterError::new(
            AccountServiceErrorKind::InvalidConfiguration,
            "private_session_output_untrusted",
            e,
        )
    })?;
    let parent = path.parent().ok_or_else(|| {
        AccountServiceAdapterError::new(
            AccountServiceErrorKind::InvalidConfiguration,
            "private_session_output_invalid",
            "session output parent directory missing",
        )
    })?;
    let dir_meta = std::fs::symlink_metadata(parent).map_err(|_| {
        AccountServiceAdapterError::new(
            AccountServiceErrorKind::InvalidConfiguration,
            "private_session_output_untrusted",
            "session output parent directory unavailable",
        )
    })?;
    let uid = unsafe { libc::geteuid() };
    if !dir_meta.is_dir() || dir_meta.uid() != uid || dir_meta.mode() & 0o077 != 0 {
        return Err(AccountServiceAdapterError::new(
            AccountServiceErrorKind::InvalidConfiguration,
            "private_session_output_untrusted",
            "session output parent directory must be owner-only (0700)",
        ));
    }
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .map_err(|_| {
            AccountServiceAdapterError::new(
                AccountServiceErrorKind::InvalidConfiguration,
                "private_session_output_exists_or_denied",
                "refusing to overwrite or follow symlink for private session output file",
            )
        })?;
    file.write_all(secret_hex.as_bytes())
        .and_then(|_| file.sync_all())
        .map_err(|_| {
            AccountServiceAdapterError::new(
                AccountServiceErrorKind::ServiceUnavailable,
                "private_session_output_write_failed",
                "failed to persist private session reference file",
            )
        })
}

fn map_service_code(code: &str) -> AccountServiceAdapterError {
    let (kind, static_code) = match code {
        "unauthorized" => (AccountServiceErrorKind::Unauthorized, "unauthorized"),
        "origin_denied" => (
            AccountServiceErrorKind::OriginOrAccessDenied,
            "origin_denied",
        ),
        "grant_unavailable" => (
            AccountServiceErrorKind::GrantUnavailable,
            "grant_unavailable",
        ),
        "session_unavailable" => (
            AccountServiceErrorKind::SessionUnavailable,
            "session_unavailable",
        ),
        "session_scope_denied" => (
            AccountServiceErrorKind::SessionScopeDenied,
            "session_scope_denied",
        ),
        "invalid_expiry" => (AccountServiceErrorKind::InvalidExpiry, "invalid_expiry"),
        "credential_unavailable" => (
            AccountServiceErrorKind::CredentialUnavailable,
            "credential_unavailable",
        ),
        "call_limit_exhausted" | "rate_limited" => (
            AccountServiceErrorKind::CallLimitExhausted,
            "call_limit_exhausted",
        ),
        "invalid_arguments" | "request_denied" => (
            AccountServiceErrorKind::InvalidConfiguration,
            "request_denied",
        ),
        _ => (
            AccountServiceErrorKind::ServiceUnavailable,
            "account_service_unavailable",
        ),
    };
    AccountServiceAdapterError::new(kind, static_code, "account-service-v1 rejected request")
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireEnvelope {
    policy_generation: u64,
    result: Value,
    usage: AccountServiceUsage,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireAccountsResult {
    accounts: Vec<AccountServiceDirectoryAccount>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireOpenResult {
    session_ref: String,
    account: AccountServiceDirectoryAccount,
    expires_at_unix: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireCloseResult {
    closed: bool,
}

#[path = "account_service_identity_client.rs"]
mod client;
pub(crate) use client::run_cli;
#[cfg(feature = "hosted-custody")]
pub use client::verify_oasis7_account_session_with_catalog;
pub use client::{
    canonical_identity_environment_tuple, prepare_oasis7_enrollment_descriptor,
    verify_oasis7_account_session,
};
