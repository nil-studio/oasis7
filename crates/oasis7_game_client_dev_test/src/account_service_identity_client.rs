use super::*;
use std::io::IsTerminal;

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
                    429 => map_service_code("call_limit_exhausted"),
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
                429 => map_service_code("call_limit_exhausted"),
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
