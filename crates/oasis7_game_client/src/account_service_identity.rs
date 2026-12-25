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
    io::{IsTerminal, Read, Write},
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
        "call_limit_exhausted" => (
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

impl AccountServiceClient {
    pub fn new(config: AccountServiceClientConfig) -> Result<Self, AccountServiceAdapterError> {
        validate_service_origin(&config)?;
        let bearer_token =
            read_private_hex_secret(&config.bearer_token_file, "private_bearer_token_required")?;
        let http =
            hosted_http_client(&config.endpoint, config.connect_proxy.as_deref()).map_err(|e| {
                AccountServiceAdapterError::new(
                    AccountServiceErrorKind::InvalidConfiguration,
                    "http_client_unavailable",
                    e,
                )
            })?;
        Ok(Self {
            endpoint: config.endpoint,
            bearer_token,
            http,
        })
    }

    fn call_tool(&self, arguments: Value) -> Result<WireEnvelope, AccountServiceAdapterError> {
        let payload = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": ACCOUNT_SERVICE_TOOL_NAME,
                "arguments": arguments,
            }
        });
        let url = format!("{}{ACCOUNT_SERVICE_MCP_PATH}", self.endpoint);
        let auth_header = Zeroizing::new(format!("Bearer {}", self.bearer_token.as_str()));
        let resp = self
            .http
            .post(&url)
            .header("Content-Type", "application/json")
            .header("Origin", &self.endpoint)
            .header("Authorization", auth_header.as_str())
            .body(serde_json::to_vec(&payload).map_err(|_| {
                AccountServiceAdapterError::new(
                    AccountServiceErrorKind::InvalidConfiguration,
                    "request_encoding_failed",
                    "failed to encode MCP tool payload",
                )
            })?)
            .send()
            .map_err(|_| {
                AccountServiceAdapterError::new(
                    AccountServiceErrorKind::ServiceUnavailable,
                    "account_service_transport_unavailable",
                    "account-service-v1 HTTPS request failed",
                )
            })?;
        let status = resp.status().as_u16();
        let mut bytes = Vec::new();
        resp.take((MAX_MCP_RESPONSE_BYTES + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|_| {
                AccountServiceAdapterError::new(
                    AccountServiceErrorKind::ServiceUnavailable,
                    "account_service_response_unreadable",
                    "failed to read bounded account-service-v1 response",
                )
            })?;
        if bytes.len() > MAX_MCP_RESPONSE_BYTES {
            return Err(AccountServiceAdapterError::new(
                AccountServiceErrorKind::ServiceUnavailable,
                "account_service_response_too_large",
                "account-service-v1 response exceeded 64 KiB safety limit",
            ));
        }
        let body: Value =
            oasis7_agent_api::game::parse_bounded_json(&bytes, MAX_MCP_RESPONSE_BYTES).map_err(
                |_| match status {
                    401 => map_service_code("unauthorized"),
                    403 => map_service_code("origin_denied"),
                    400 => map_service_code("request_denied"),
                    _ => AccountServiceAdapterError::new(
                        AccountServiceErrorKind::ServiceUnavailable,
                        "account_service_malformed_json",
                        "account-service-v1 returned non-JSON or malformed response",
                    ),
                },
            )?;
        if status != 200 {
            if let Some(code) = body.get("code").and_then(Value::as_str) {
                return Err(map_service_code(code));
            }
            return Err(match status {
                401 => map_service_code("unauthorized"),
                403 => map_service_code("origin_denied"),
                400 => map_service_code("request_denied"),
                _ => map_service_code("account_service_unavailable"),
            });
        }
        if body.get("id") != Some(&json!(1)) || body.get("error").is_some() {
            return Err(AccountServiceAdapterError::new(
                AccountServiceErrorKind::InvalidConfiguration,
                "mcp_protocol_rejected",
                "account-service-v1 returned JSON-RPC protocol error",
            ));
        }
        let structured = body
            .get("result")
            .and_then(|r| r.get("structuredContent"))
            .ok_or_else(|| {
                AccountServiceAdapterError::new(
                    AccountServiceErrorKind::ServiceUnavailable,
                    "mcp_structured_content_missing",
                    "account-service-v1 reply missing structuredContent",
                )
            })?;
        match structured.get("status").and_then(Value::as_str) {
            Some("ok") => {
                serde_json::from_value(structured.get("value").cloned().unwrap_or(Value::Null))
                    .map_err(|_| {
                        AccountServiceAdapterError::new(
                            AccountServiceErrorKind::ServiceUnavailable,
                            "mcp_value_schema_mismatch",
                            "account-service-v1 business payload failed strict schema check",
                        )
                    })
            }
            Some("unavailable") => {
                let code = structured
                    .get("code")
                    .and_then(Value::as_str)
                    .unwrap_or("account_service_unavailable");
                Err(map_service_code(code))
            }
            _ => Err(AccountServiceAdapterError::new(
                AccountServiceErrorKind::ServiceUnavailable,
                "mcp_unknown_status",
                "account-service-v1 returned unknown structured status",
            )),
        }
    }

    pub fn list_accounts(&self) -> Result<AccountServiceListOutcome, AccountServiceAdapterError> {
        let env = self.call_tool(json!({ "method": "accounts" }))?;
        let parsed: WireAccountsResult = serde_json::from_value(env.result).map_err(|_| {
            AccountServiceAdapterError::new(
                AccountServiceErrorKind::ServiceUnavailable,
                "mcp_accounts_schema_mismatch",
                "invalid accounts list payload",
            )
        })?;
        Ok(AccountServiceListOutcome {
            policy_generation: env.policy_generation,
            accounts: parsed.accounts,
            usage: env.usage,
        })
    }

    pub fn open_session_for_ttl(
        &self,
        grant_ref: &str,
        ttl_secs: u64,
    ) -> Result<AccountServiceOpenedSession, AccountServiceAdapterError> {
        if ttl_secs == 0 || ttl_secs > MAX_SHORT_SESSION_TTL_SECS {
            return Err(AccountServiceAdapterError::new(
                AccountServiceErrorKind::InvalidExpiry,
                "invalid_expiry",
                "short-lived account-service session TTL must be within 1..=3600 seconds",
            ));
        }
        let now = now_unix();
        let expires = now.checked_add(ttl_secs).ok_or_else(|| {
            AccountServiceAdapterError::new(
                AccountServiceErrorKind::InvalidExpiry,
                "invalid_expiry",
                "session expiry timestamp overflow",
            )
        })?;
        self.open_session_at(grant_ref, expires, now)
    }

    pub fn open_session_until(
        &self,
        grant_ref: &str,
        expires_at_unix: u64,
    ) -> Result<AccountServiceOpenedSession, AccountServiceAdapterError> {
        self.open_session_at(grant_ref, expires_at_unix, now_unix())
    }

    fn open_session_at(
        &self,
        grant_ref: &str,
        expires_at_unix: u64,
        now: u64,
    ) -> Result<AccountServiceOpenedSession, AccountServiceAdapterError> {
        if !bounded_token(grant_ref, 128) {
            return Err(AccountServiceAdapterError::new(
                AccountServiceErrorKind::InvalidConfiguration,
                "invalid_grant_ref",
                "grant_ref must be 1..=128 non-control characters",
            ));
        }
        if expires_at_unix <= now || expires_at_unix - now > MAX_SHORT_SESSION_TTL_SECS {
            return Err(AccountServiceAdapterError::new(
                AccountServiceErrorKind::InvalidExpiry,
                "invalid_expiry",
                "short-lived account-service session expiry must be within 1..=3600 seconds from now",
            ));
        }
        let env = self.call_tool(json!({
            "method": "open",
            "grant_ref": grant_ref,
            "expires_at_unix": expires_at_unix,
        }))?;
        let mut parsed: WireOpenResult = serde_json::from_value(env.result).map_err(|_| {
            AccountServiceAdapterError::new(
                AccountServiceErrorKind::ServiceUnavailable,
                "mcp_open_schema_mismatch",
                "invalid open session payload",
            )
        })?;
        let session_ref = Zeroizing::new(std::mem::take(&mut parsed.session_ref));
        if !is_hex_64(&session_ref) {
            return Err(AccountServiceAdapterError::new(
                AccountServiceErrorKind::ServiceUnavailable,
                "mcp_invalid_session_ref",
                "account-service-v1 returned malformed session reference",
            ));
        }
        Ok(AccountServiceOpenedSession {
            policy_generation: env.policy_generation,
            session_ref,
            account: parsed.account,
            expires_at_unix: parsed.expires_at_unix,
            usage: env.usage,
        })
    }

    pub fn describe_session(
        &self,
        session_ref: &str,
    ) -> Result<AccountServiceDescribeOutcome, AccountServiceAdapterError> {
        if !is_hex_64(session_ref) {
            return Err(AccountServiceAdapterError::new(
                AccountServiceErrorKind::SessionUnavailable,
                "session_unavailable",
                "session_ref must be a 64-character lowercase hex identifier",
            ));
        }
        let env = self.call_tool(json!({
            "method": "describe",
            "session_ref": session_ref,
        }))?;
        let account: AccountServiceDirectoryAccount =
            serde_json::from_value(env.result).map_err(|_| {
                AccountServiceAdapterError::new(
                    AccountServiceErrorKind::ServiceUnavailable,
                    "mcp_describe_schema_mismatch",
                    "invalid describe session payload",
                )
            })?;
        Ok(AccountServiceDescribeOutcome {
            policy_generation: env.policy_generation,
            account,
            usage: env.usage,
        })
    }

    pub fn close_session(
        &self,
        session_ref: &str,
    ) -> Result<AccountServiceCloseOutcome, AccountServiceAdapterError> {
        if !is_hex_64(session_ref) {
            return Err(AccountServiceAdapterError::new(
                AccountServiceErrorKind::SessionUnavailable,
                "session_unavailable",
                "session_ref must be a 64-character lowercase hex identifier",
            ));
        }
        let env = self.call_tool(json!({
            "method": "close",
            "session_ref": session_ref,
        }))?;
        let parsed: WireCloseResult = serde_json::from_value(env.result).map_err(|_| {
            AccountServiceAdapterError::new(
                AccountServiceErrorKind::ServiceUnavailable,
                "mcp_close_schema_mismatch",
                "invalid close session payload",
            )
        })?;
        Ok(AccountServiceCloseOutcome {
            policy_generation: env.policy_generation,
            closed: parsed.closed,
            usage: env.usage,
        })
    }
}

pub fn canonical_identity_environment_tuple(
    identity_service_id: &str,
    environment_id: &str,
) -> Result<String, AccountServiceAdapterError> {
    serde_json::to_string(&(identity_service_id, environment_id)).map_err(|_| {
        AccountServiceAdapterError::new(
            AccountServiceErrorKind::InvalidConfiguration,
            "invalid_identity_environment",
            "failed to encode canonical identity environment tuple",
        )
    })
}

/// Revalidates an isolated OASIS7 official test identity against live `/session` and returns
/// strictly non-secret metadata suitable for administrator directory registration.
pub fn prepare_oasis7_enrollment_descriptor(
    identity: &IdentityClient,
    login_operation: &str,
) -> Result<Oasis7DirectoryEnrollmentDescriptor, AccountServiceAdapterError> {
    let account_id = identity.current_account(login_operation).map_err(|e| {
        AccountServiceAdapterError::new(
            AccountServiceErrorKind::OfficialIdentityUnavailable,
            "official_identity_session_unavailable",
            e,
        )
    })?;
    let tuple = canonical_identity_environment_tuple(
        identity.identity_service_id(),
        identity.environment_id(),
    )?;
    Ok(Oasis7DirectoryEnrollmentDescriptor {
        provider: OASIS7_PROVIDER_ID,
        account_id,
        environment: identity.environment_id().to_owned(),
        identity_service_id: identity.identity_service_id().to_owned(),
        canonical_environment_tuple: tuple,
        public_key: identity.public_key(),
        stages: Oasis7IdentityStageBoundaries {
            directory_registered: false,
            official_identity_authenticated: true,
            account_service_session_active: false,
            world_admission_verified: false,
            world_execution_authorized: false,
        },
        next_action: "enroll_non_secret_metadata_in_account_service_directory",
    })
}

/// Verifies that an active short-lived `account-service-v1` session refers to an `oasis7` account
/// in the expected environment AND matches the live short-lived official OASIS7 `/session` of the
/// unlocked local `IdentityClient`. Never falls back on failure and never grants world admission.
pub fn verify_oasis7_account_session(
    service: &AccountServiceClient,
    session_ref: &str,
    identity: &IdentityClient,
    login_operation: &str,
    expected_environment: Option<&str>,
) -> Result<VerifiedOasis7AccountSession, AccountServiceAdapterError> {
    if let Some(exp_env) = expected_environment
        && identity.environment_id() != exp_env
    {
        return Err(AccountServiceAdapterError::new(
            AccountServiceErrorKind::EnvironmentMismatch,
            "environment_mismatch",
            "local IdentityClient environment does not match expected environment",
        ));
    }
    let described = service.describe_session(session_ref)?;
    let entry = described.account;
    if entry.provider != OASIS7_PROVIDER_ID {
        return Err(AccountServiceAdapterError::new(
            AccountServiceErrorKind::ProviderMismatch,
            "provider_mismatch",
            "account-service directory entry does not declare provider 'oasis7'",
        ));
    }
    let tuple = canonical_identity_environment_tuple(
        identity.identity_service_id(),
        identity.environment_id(),
    )?;
    if entry.environment != identity.environment_id() && entry.environment != tuple {
        return Err(AccountServiceAdapterError::new(
            AccountServiceErrorKind::EnvironmentMismatch,
            "environment_mismatch",
            "account-service directory entry environment does not match official identity environment",
        ));
    }
    if let Some(exp_env) = expected_environment
        && entry.environment != exp_env
        && entry.environment != tuple
    {
        return Err(AccountServiceAdapterError::new(
            AccountServiceErrorKind::EnvironmentMismatch,
            "environment_mismatch",
            "account-service directory entry does not match requested environment",
        ));
    }
    let live_account_id = identity.current_account(login_operation).map_err(|e| {
        AccountServiceAdapterError::new(
            AccountServiceErrorKind::OfficialIdentityUnavailable,
            "official_identity_session_unavailable",
            e,
        )
    })?;
    if live_account_id != entry.account_id {
        return Err(AccountServiceAdapterError::new(
            AccountServiceErrorKind::AccountMismatch,
            "account_mismatch",
            "live OASIS7 official identity account_id does not match authorized account-service session",
        ));
    }
    Ok(VerifiedOasis7AccountSession {
        policy_generation: described.policy_generation,
        grant_ref: entry.grant_ref,
        directory_account_ref: entry.account_ref,
        account_id: entry.account_id,
        alias: entry.alias,
        provider: entry.provider,
        environment: entry.environment,
        identity_service_id: identity.identity_service_id().to_owned(),
        public_key: identity.public_key(),
        credential_version: entry.credential_version,
        usage: described.usage,
        stages: Oasis7IdentityStageBoundaries {
            directory_registered: true,
            official_identity_authenticated: true,
            account_service_session_active: true,
            world_admission_verified: false,
            world_execution_authorized: false,
        },
        next_action: "verify_world_admission_separately_via_official_world_client",
    })
}

/// Cross-verifies an active `account-service-v1` session against both the live official OASIS7
/// `IdentityClient` session and a local operator `dev_test_catalog` registration entry.
#[cfg(feature = "hosted-custody")]
pub fn verify_oasis7_account_session_with_catalog(
    service: &AccountServiceClient,
    session_ref: &str,
    identity: &IdentityClient,
    login_operation: &str,
    catalog_directory: &Path,
    catalog_account_ref: &str,
) -> Result<VerifiedOasis7AccountSession, AccountServiceAdapterError> {
    let catalog_entry = crate::dev_test_catalog::lookup(catalog_directory, catalog_account_ref)
        .map_err(|e| {
            AccountServiceAdapterError::new(
                AccountServiceErrorKind::OfficialIdentityUnavailable,
                "catalog_account_unavailable",
                e,
            )
        })?;
    if catalog_entry.disabled {
        return Err(AccountServiceAdapterError::new(
            AccountServiceErrorKind::GrantUnavailable,
            "catalog_account_disabled",
            "local operator catalog entry is disabled",
        ));
    }
    let tuple = canonical_identity_environment_tuple(
        identity.identity_service_id(),
        identity.environment_id(),
    )?;
    if catalog_entry.environment != tuple {
        return Err(AccountServiceAdapterError::new(
            AccountServiceErrorKind::EnvironmentMismatch,
            "environment_mismatch",
            "local operator catalog environment does not match official identity client",
        ));
    }
    let verified = verify_oasis7_account_session(
        service,
        session_ref,
        identity,
        login_operation,
        Some(identity.environment_id()),
    )?;
    if catalog_entry.account_id != verified.account_id
        || catalog_entry.public_key != verified.public_key
    {
        return Err(AccountServiceAdapterError::new(
            AccountServiceErrorKind::AccountMismatch,
            "account_mismatch",
            "local operator catalog identity does not match verified OASIS7 session",
        ));
    }
    Ok(verified)
}

fn load_service_client(path: &Path) -> Result<AccountServiceClient, String> {
    let bytes = crate::dev_test_private_config::read_private_config(path)?;
    if bytes.len() > 65536 {
        return Err("account service configuration exceeds 64 KiB".into());
    }
    let cfg: AccountServiceClientConfig = oasis7_agent_api::game::parse_bounded_json(&bytes, 65536)
        .map_err(|_| "invalid account service configuration")?;
    AccountServiceClient::new(cfg).map_err(|e| e.to_string())
}

fn load_unlocked_identity(path: &Path) -> Result<IdentityClient, String> {
    let bytes = crate::dev_test_private_config::read_private_config(path)?;
    if bytes.len() > 65536 {
        return Err("identity configuration exceeds 64 KiB".into());
    }
    let cfg: IdentityClientConfig = oasis7_agent_api::game::parse_bounded_json(&bytes, 65536)
        .map_err(|_| "invalid identity configuration")?;
    if std::io::stdin().is_terminal() {
        return Err(
            "action_required: unlock through trusted local private stdin; do not put secrets in model context"
                .into(),
        );
    }
    let mut unlock = Zeroizing::new(Vec::new());
    std::io::stdin()
        .take(1025)
        .read_to_end(&mut unlock)
        .map_err(|_| "identity unlock input unavailable")?;
    if !(12..=1024).contains(&unlock.len()) {
        return Err("identity unlock requires 12 to 1024 private bytes".into());
    }
    IdentityClient::new(cfg, &unlock)
}

fn parse_cli_flags<'a>(
    args: &'a [String],
    required: &[&str],
    optional: &[&str],
) -> Result<BTreeMap<&'a str, &'a str>, String> {
    if !args.len().is_multiple_of(2) {
        return Err(HELP.into());
    }
    let mut map = BTreeMap::new();
    for pair in args.chunks_exact(2) {
        let key = pair[0].as_str();
        if (!required.contains(&key) && !optional.contains(&key))
            || map.insert(key, pair[1].as_str()).is_some()
        {
            return Err("unsupported or duplicate account-service option".into());
        }
    }
    if required.iter().any(|k| !map.contains_key(k)) {
        return Err(HELP.into());
    }
    Ok(map)
}

pub(crate) fn run_cli(args: &[String]) -> Result<(), String> {
    let Some(cmd) = args.first().map(String::as_str) else {
        return Err(HELP.into());
    };
    let tail = &args[1..];
    match cmd {
        "account-service-accounts" => {
            let opts = parse_cli_flags(tail, &["--service-config"], &[])?;
            let client = load_service_client(Path::new(opts["--service-config"]))?;
            crate::device_client::print(&client.list_accounts().map_err(|e| e.to_string())?)
        }
        "account-service-open" => {
            let opts = parse_cli_flags(
                tail,
                &[
                    "--service-config",
                    "--grant-ref",
                    "--ttl-secs",
                    "--out-session-file",
                ],
                &[],
            )?;
            let ttl: u64 = opts["--ttl-secs"]
                .parse()
                .map_err(|_| "invalid --ttl-secs")?;
            let out_path = Path::new(opts["--out-session-file"]);
            if !out_path.is_absolute() || std::fs::symlink_metadata(out_path).is_ok() {
                return Err("private_session_output_exists_or_invalid".into());
            }
            let client = load_service_client(Path::new(opts["--service-config"]))?;
            let opened = client
                .open_session_for_ttl(opts["--grant-ref"], ttl)
                .map_err(|e| e.to_string())?;
            if let Err(err) = write_exclusive_private_secret(out_path, opened.session_ref()) {
                let _ = client.close_session(opened.session_ref());
                return Err(err.to_string());
            }
            crate::device_client::print(&opened.public_summary())
        }
        "account-service-describe" => {
            let opts = parse_cli_flags(tail, &["--service-config", "--session-file"], &[])?;
            let client = load_service_client(Path::new(opts["--service-config"]))?;
            let sref = read_private_hex_secret(
                Path::new(opts["--session-file"]),
                "private_session_file_required",
            )
            .map_err(|e| e.to_string())?;
            crate::device_client::print(
                &client
                    .describe_session(sref.as_str())
                    .map_err(|e| e.to_string())?,
            )
        }
        "account-service-close" => {
            let opts = parse_cli_flags(tail, &["--service-config", "--session-file"], &[])?;
            let client = load_service_client(Path::new(opts["--service-config"]))?;
            let sref = read_private_hex_secret(
                Path::new(opts["--session-file"]),
                "private_session_file_required",
            )
            .map_err(|e| e.to_string())?;
            crate::device_client::print(
                &client
                    .close_session(sref.as_str())
                    .map_err(|e| e.to_string())?,
            )
        }
        "account-service-oasis7-enrollment" => {
            let opts = parse_cli_flags(tail, &["--identity-config", "--operation"], &[])?;
            let identity = load_unlocked_identity(Path::new(opts["--identity-config"]))?;
            let desc = prepare_oasis7_enrollment_descriptor(&identity, opts["--operation"])
                .map_err(|e| e.to_string())?;
            crate::device_client::print(&desc)
        }
        "account-service-oasis7-verify" => {
            let opts = parse_cli_flags(
                tail,
                &[
                    "--service-config",
                    "--session-file",
                    "--identity-config",
                    "--operation",
                ],
                &["--expected-environment"],
            )?;
            let client = load_service_client(Path::new(opts["--service-config"]))?;
            let sref = read_private_hex_secret(
                Path::new(opts["--session-file"]),
                "private_session_file_required",
            )
            .map_err(|e| e.to_string())?;
            let identity = load_unlocked_identity(Path::new(opts["--identity-config"]))?;
            let verified = verify_oasis7_account_session(
                &client,
                sref.as_str(),
                &identity,
                opts["--operation"],
                opts.get("--expected-environment").copied(),
            )
            .map_err(|e| e.to_string())?;
            crate::device_client::print(&verified)
        }
        _ => Err(HELP.into()),
    }
}
