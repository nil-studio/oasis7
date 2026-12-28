use super::{
    config::IdentityConfig,
    digest,
    model::*,
    now_ms, random_token, reject,
    store::{IdentityStore, IdentityTransaction, StoreError},
    webauthn::WebAuthnAdapter,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::{Value, json};

mod ceremony;
mod operations;
pub(super) use ceremony::{
    active_keys, audit, authorized_action, check_ceremony, consume_quota, create_session,
    revoke_superseded_session, valid_session,
};

pub(crate) struct IdentityReply {
    pub status: u16,
    pub body: Value,
    pub cookies: Vec<String>,
}
pub(crate) struct IdentityService {
    #[cfg(feature = "hosted-custody")]
    pub(super) custody: Option<super::custody::CustodyConfig>,
    #[cfg(not(feature = "hosted-custody"))]
    pub(super) custody: Option<()>,
    pub(super) custody_management_enabled: bool,
    pub(super) local_registration_enabled: bool,
    pub config: IdentityConfig,
    pub store: IdentityStore,
    pub webauthn: WebAuthnAdapter,
    pub(super) email: super::email::EmailAdapter,
    pub(super) clock: super::ClockGuard,
    pub(super) participant_entry: Option<super::participant_entry::ParticipantEntry>,
}
pub(super) const PREFIX: &str = "/api/public/hosted-account/v2";
const SID: &str = "__Host-oasis7_sid";
const PREAUTH: &str = "__Host-oasis7_pre";
const RECOVERY: &str = "__Host-oasis7_recovery";
const DAY: u64 = 86_400_000;
const LOCAL_REGISTRATION_ENV: &str = "OASIS7_HOSTED_LOCAL_IDENTITY_REGISTRATION_ENABLED";

pub(super) fn local_registration_flag(
    value: Result<String, std::env::VarError>,
) -> Result<bool, String> {
    match value {
        Err(std::env::VarError::NotPresent) => Ok(false),
        Ok(v) if v == "0" => Ok(false),
        Ok(v) if v == "1" => Ok(true),
        _ => Err(format!("{LOCAL_REGISTRATION_ENV} must be 0 or 1")),
    }
}

// Do not treat malformed or duplicated account cookies as an anonymous browser.
fn cookie_present(headers: &str, target: &str) -> bool {
    headers
        .lines()
        .skip(1)
        .take_while(|line| !line.is_empty())
        .filter_map(|line| line.split_once(':'))
        .filter(|(k, _)| k.eq_ignore_ascii_case("cookie"))
        .flat_map(|(_, v)| v.split(';'))
        .any(|item| {
            item.trim()
                .split_once('=')
                .is_some_and(|(k, _)| k == target)
        })
}

fn sid_present(headers: &str) -> bool {
    cookie_present(headers, SID)
}

// Keep native and browser challenge status queryable beyond proof expiry. This only controls
// storage cleanup; check_ceremony still enforces the original 120-second expiry.
pub(super) fn ceremony_storage_expiry(ceremony: &CeremonyRecord) -> u64 {
    if ceremony.kind.starts_with("native_")
        || matches!(
            ceremony.kind.as_str(),
            "local_enroll" | "local_resume" | "local_first_bind" | "register_first_bind"
        )
    {
        ceremony.expires_at.saturating_add(600_000)
    } else {
        ceremony.expires_at
    }
}

fn ceremony_storage_deadline(ceremony: &CeremonyRecord) -> Option<u64> {
    if ceremony.kind == "machine_register" {
        None // Permanent original operation binding, including failed/cancelled attempts.
    } else {
        Some(ceremony_storage_expiry(ceremony))
    }
}

impl IdentityReply {
    pub fn ok(body: Value) -> Self {
        Self {
            status: 200,
            body,
            cookies: vec![],
        }
    }
    pub fn error(error: StoreError) -> Self {
        let (status, code) = match error {
            StoreError::Rejected(code) => (
                match code.as_str() {
                    "invalid_request" | "upstream_invalid_request" => 400,
                    "registration_closed"
                    | "csrf_failed"
                    | "origin_rejected"
                    | "passkey_management_session_required"
                    | "reauth_required"
                    | "upstream_forbidden" => 403,
                    "custody_disabled" => 404,
                    "rate_limited" => 429,
                    "ceremony_expired" | "approval_expired" | "intent_expired" => 410,
                    "authentication_failed" | "session_expired" | "service_auth_failed" => 401,
                    "upstream_unavailable"
                    | "participant_read_timeout"
                    | "participant_read_transport" => 503,
                    _ => 409,
                },
                code,
            ),
            StoreError::Conflict => (409, "state_changed".into()),
            StoreError::OutcomeUnknown => (202, "operation_pending".into()),
            _ => (503, "identity_store_unavailable".into()),
        };
        Self {
            status,
            body: json!({"api_version":2,"ok":false,"error_code":code,"diagnostic_id":random_token(),"next_action":"refresh_state"}),
            cookies: vec![],
        }
    }
}
pub(super) fn cookie_value<'a>(headers: &'a str, name: &str) -> Option<&'a str> {
    let mut result = None;
    for line in headers.lines().skip(1) {
        if line.is_empty() {
            break;
        }
        if let Some((key, value)) = line.split_once(':')
            && key.eq_ignore_ascii_case("cookie")
        {
            for item in value.split(';') {
                if let Some((k, v)) = item.trim().split_once('=')
                    && k == name
                {
                    if result.is_some() {
                        return None;
                    }
                    result = Some(v);
                }
            }
        }
    }
    result.filter(|v| {
        v.len() == 43
            && v.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    })
}
pub(crate) fn header<'a>(headers: &'a str, name: &str) -> Option<&'a str> {
    let mut result = None;
    for line in headers.lines().skip(1) {
        if line.is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':')
            && k.eq_ignore_ascii_case(name)
        {
            if result.is_some() {
                return None;
            }
            result = Some(v.trim());
        }
    }
    result
}
fn set_cookie(name: &str, token: &str, max_age: u64) -> String {
    format!("{name}={token}; Secure; HttpOnly; Path=/; SameSite=Lax; Max-Age={max_age}")
}
fn account_key(id: &str) -> String {
    format!("account:{id}")
}
pub(super) fn session_key(secret: &[u8; 32], token: &str) -> String {
    format!("session:{}", digest(secret, "session", token))
}
pub(super) fn credential_key(id: &str) -> String {
    format!("credential:{id}")
}

impl IdentityService {
    #[cfg(feature = "hosted-custody")]
    fn custody_management_capability(
        &self,
    ) -> oasis7_custody_core::management_metadata::CustodyManagementCapabilityV1 {
        let audience = self
            .custody
            .as_ref()
            .filter(|_| self.custody_management_enabled)
            .map(|c| c.management_audience());
        oasis7_custody_core::management_metadata::CustodyManagementCapabilityV1::configured(
            audience,
            &self.config.namespace.environment_id,
        )
    }

    #[cfg(not(feature = "hosted-custody"))]
    fn custody_management_capability(&self) -> Value {
        json!({"available": false, "management_audience": Value::Null, "environment_id": self.config.namespace.environment_id})
    }

    #[cfg(not(feature = "hosted-custody"))]
    pub(super) fn managed_adapter_configuration_error(&self) -> Option<&'static str> {
        None
    }

    #[cfg(not(feature = "hosted-custody"))]
    pub(super) fn managed_login_adapter_enabled(&self) -> bool {
        false
    }

    #[cfg(not(feature = "hosted-custody"))]
    pub(crate) fn enable_managed_login_test_adapter(&mut self) {}

    pub fn new(mut config: IdentityConfig) -> Result<Self, String> {
        let local_registration_enabled =
            local_registration_flag(std::env::var(LOCAL_REGISTRATION_ENV))?;
        let webauthn = WebAuthnAdapter::new(&config.rp.rp_id, &config.rp.allowed_origins)
            .map_err(|_| "invalid WebAuthn configuration".to_string())?;
        let mut store = if let Some(table) = config.tablestore.take() {
            IdentityStore::open_tablestore(table, config.namespace.clone(), config.rp.clone())
        } else {
            IdentityStore::open(
                &config.sqlite_path,
                config.namespace.clone(),
                config.rp.clone(),
            )
        }
        .map_err(|e| e.to_string())?;
        let email = super::email::EmailAdapter::from_env(&config.session_key)?;
        email
            .verify_key_binding(&mut store)
            .map_err(|e| e.to_string())?;
        #[cfg(feature = "hosted-custody")]
        let custody = super::custody::CustodyConfig::from_env(&config.session_key)?;
        #[cfg(not(feature = "hosted-custody"))]
        let custody: Option<()> = None;
        #[cfg(feature = "hosted-custody")]
        if let Some(custody) = &custody {
            custody
                .attach_revocation(
                    &mut store,
                    config.namespace.key(),
                    config.namespace.environment_id.clone(),
                    config.rp.identity_instance_epoch,
                )
                .map_err(|e| e.to_string())?;
        }
        store
            .require_revocation_configuration_if_registered()
            .map_err(|e| e.to_string())?;
        Ok(Self {
            custody,
            local_registration_enabled,
            custody_management_enabled: cfg!(feature = "hosted-custody")
                && std::env::var("OASIS7_CUSTODY_MANAGEMENT_UI_ENABLED")
                    .ok()
                    .as_deref()
                    == Some("true"),
            participant_entry: super::participant_entry::ParticipantEntry::from_env()?,
            config,
            store,
            webauthn,
            email,
            clock: super::ClockGuard::new(),
        })
    }
    pub fn handle(
        &mut self,
        method: &str,
        path: &str,
        headers: &str,
        mut payload: Value,
        source: &str,
        issuer: &mut super::super::hosted_player_session::HostedPlayerSessionIssuer,
    ) -> IdentityReply {
        let now = now_ms();
        if !self.clock.observe(now) {
            self.email.clock_healthy = false;
            return IdentityReply::error(reject("clock_unhealthy"));
        }
        let pre = cookie_value(headers, PREAUTH)
            .map(str::to_owned)
            .unwrap_or_else(random_token);
        let sid = cookie_value(headers, SID).map(str::to_owned);
        let has_sid_cookie = sid_present(headers);
        let owner = digest(&self.config.session_key, "preauth", &pre);
        let csrf = digest(
            &self.config.session_key,
            "csrf",
            sid.as_deref().unwrap_or(&pre),
        );
        let relative = path.strip_prefix(PREFIX).unwrap_or("");
        // Dedicated service-auth route, never a browser Cookie/CSRF exemption for
        // other endpoints. It exposes only original approval source verification.
        #[cfg(feature = "hosted-custody")]
        if relative.starts_with("/custody/revocations/") {
            return match self.custody_revocation_route(method, relative, headers, &payload, now) {
                Ok(value) => IdentityReply::ok(value),
                Err(error) => IdentityReply::error(error),
            };
        }
        #[cfg(feature = "hosted-custody")]
        if relative == "/custody/approvals/verify" {
            return match self.custody_verify_route(method, headers, &payload, source, now) {
                Ok(value) => IdentityReply::ok(value),
                Err(error) => IdentityReply::error(error),
            };
        }
        let local_route = matches!(
            relative,
            "/local-identity/options" | "/local-identity/complete"
        );
        let first_bind_route = (relative == "/actions" && payload["action_type"] == "first_bind")
            || (relative == "/passkeys/registration/options" && payload["intent"] == "first_bind");
        if first_bind_route && cookie_value(headers, PREAUTH).is_none() {
            return IdentityReply::error(reject("authentication_failed"));
        }
        let recovery_route = relative == "/recovery" || relative.starts_with("/recovery/");
        if recovery_route && let Some(context) = cookie_value(headers, RECOVERY) {
            if !payload.is_object() {
                payload = json!({});
            }
            payload["context_id"] = json!(context);
        } else if payload.get("context_id").is_some() {
            return IdentityReply::error(reject("authentication_failed"));
        }
        let writing = method != "GET";
        let malformed_sid_logout = method == "POST"
            && relative == "/logout"
            && sid.is_none()
            && has_sid_cookie
            && cookie_value(headers, PREAUTH).is_none();
        if writing {
            let check = if malformed_sid_logout {
                self.validate_same_origin_json(headers)
            } else {
                self.validate_json_write(headers, &csrf)
            };
            if let Err(error) = check {
                return IdentityReply::error(error);
            }
        }
        let browser = super::local_identity::RequestContext {
            owner_digest: &owner,
            origin: header(headers, "origin").unwrap_or(""),
            source,
            sid: sid.as_deref(),
            enrollment_enabled: self.local_registration_enabled,
            now,
        };
        if local_route {
            if method != "POST" {
                return IdentityReply::error(reject("method_not_allowed"));
            }
            // A read such as /capabilities must establish the pre-auth context.
            if cookie_value(headers, PREAUTH).is_none() {
                return IdentityReply::error(reject("authentication_failed"));
            }
            // Never silently log out an existing browser. An expired SID must
            // be explicitly cleared via /logout followed by fresh capabilities.
            if has_sid_cookie && let Err(error) = self.session(sid.as_deref(), now) {
                return IdentityReply::error(error);
            }
            return if relative == "/local-identity/options" {
                match self.local_options(&browser, payload) {
                    Ok(body) => IdentityReply::ok(body),
                    Err(error) => IdentityReply::error(error),
                }
            } else {
                token_reply(self.local_complete(&browser, payload))
            };
        }
        #[cfg(feature = "hosted-custody")]
        if relative.starts_with("/custody/managed-bindings/") {
            let origin = header(headers, "origin").unwrap_or("");
            let result = match (method, relative) {
                ("POST", "/custody/managed-bindings/session-status") => {
                    self.managed_session_status(sid.as_deref(), &payload, now)
                }
                ("POST", "/custody/managed-bindings/session-lifetime") => {
                    self.managed_session_lifetime(sid.as_deref(), &payload, now)
                }
                ("POST", "/custody/managed-bindings/invalidation") => {
                    self.managed_invalidation(&owner, &payload, origin)
                }
                _ => self.managed_binding_route(method, relative, &owner, &payload, origin, now),
            };
            return match result {
                Ok(value) => IdentityReply::ok(value),
                Err(StoreError::Rejected(code))
                    if relative == "/custody/managed-bindings/lookup" && code == "not_found" =>
                {
                    let mut reply = IdentityReply::error(StoreError::Rejected(code));
                    reply.status = 404;
                    reply
                }
                Err(error) => IdentityReply::error(error),
            };
        }
        #[cfg(feature = "hosted-custody")]
        if relative.starts_with("/custody/") {
            return match self.custody_browser_route(
                method,
                relative,
                sid.as_deref(),
                &payload,
                source,
                now,
            ) {
                Ok(value) => IdentityReply::ok(value),
                Err(error) => IdentityReply::error(error),
            };
        }
        #[cfg(not(feature = "hosted-custody"))]
        if relative.starts_with("/custody/") {
            return IdentityReply::error(reject("custody_disabled"));
        }
        if relative == "/entry/discovery" {
            return match if method == "GET" {
                self.entry_discovery(source, now)
            } else {
                Err(reject("method_not_allowed"))
            } {
                Ok(v) => IdentityReply::ok(v),
                Err(e) => IdentityReply::error(e),
            };
        }
        if let Some(result) =
            self.entry_executor_route(method, relative, sid.as_deref(), &payload, now)
        {
            return match result {
                Ok(v) => IdentityReply::ok(v),
                Err(e) => IdentityReply::error(e),
            };
        }
        if let Some(result) =
            self.entry_owner_route(method, relative, sid.as_deref(), &payload, now)
        {
            return match result {
                Ok(v) => IdentityReply::ok(v),
                Err(e) => IdentityReply::error(e),
            };
        }
        if let Some(result) =
            self.participant_route(method, relative, sid.as_deref(), &payload, now)
        {
            return match result {
                Ok(v) => IdentityReply::ok(v),
                Err(e) => IdentityReply::error(e),
            };
        }
        if let Some(result) =
            self.world_route(method, relative, sid.as_deref(), &payload, issuer, now)
        {
            return match result {
                Ok(v) => IdentityReply::ok(v),
                Err(e) => {
                    let mut r = IdentityReply::error(e);
                    if r.body["error_code"] == "control_elsewhere"
                        && let Some(epoch) = self.world_control_epoch(sid.as_deref())
                    {
                        r.body["world_session_epoch"] = json!(epoch);
                    }
                    r
                }
            };
        }
        if let Some(result) = self.email_route(
            method,
            relative,
            sid.as_deref(),
            &owner,
            &payload,
            source,
            now,
        ) {
            return token_reply(result);
        }
        if let Some(result) = self.recovery_route(
            method,
            relative,
            sid.as_deref(),
            &owner,
            &payload,
            source,
            now,
        ) {
            let mut r = token_reply(result);
            if let Some(context) = r
                .body
                .get("context_id")
                .and_then(Value::as_str)
                .map(str::to_owned)
            {
                r.cookies.push(set_cookie(RECOVERY, &context, 7 * 86400));
                r.body.as_object_mut().unwrap().remove("context_id");
            } else if r.status == 200
                && cookie_present(headers, RECOVERY)
                && (r.body["phase"] == "recovery_completed"
                    || relative.ends_with("/cancel")
                    || (relative.ends_with("/complete")
                        && relative != "/recovery/candidate/complete"))
            {
                r.cookies.push(set_cookie(RECOVERY, "", 0));
            }
            return r;
        }
        if let Some(result) = self.machine_registration_route(
            method,
            relative,
            &owner,
            &payload,
            source,
            header(headers, "origin").unwrap_or(""),
            now,
        ) {
            return match result {
                Ok(value) => IdentityReply::ok(value),
                Err(error) => IdentityReply::error(error),
            };
        }
        if let Some(result) = self.native_key_route(
            method,
            relative,
            sid.as_deref(),
            &owner,
            &payload,
            source,
            header(headers, "origin").unwrap_or(""),
            now,
        ) {
            return token_reply(result);
        }
        let result: Result<Value, StoreError> = match (method, relative) {
            ("GET", "/capabilities") => Ok(
                json!({"api_version":2,"ok":true,"csrf_token":csrf,"registration_enabled":self.config.registration_enabled,"custody_management":self.custody_management_capability(),"passkey":{"available":true},"email":{"available":self.email.available()},"email_recovery":{"available":self.email.recovery_available()},"local_identity":self.local_identity_capabilities(headers),"machine_registration":{"available":self.config.registration_enabled && self.config.machine_registration_enabled,"algorithm":"Ed25519","options_path":format!("{PREFIX}/machine-registration/options"),"complete_path":format!("{PREFIX}/machine-registration/complete")},"native_key":{"available":true,"mode":"import_only","algorithm":"Ed25519","identity_service_id":self.config.namespace.identity_service_id,"environment_id":self.config.namespace.environment_id}}),
            ),
            ("GET", "/session") => self.browser_session(sid.as_deref(), now, &csrf),
            ("POST", "/actions") if payload["action_type"] == "first_bind" => {
                self.first_bind_action(&browser, &payload)
            }
            ("POST", "/passkeys/registration/options") if payload["intent"] == "first_bind" => {
                self.first_bind_registration(&browser, &payload)
            }
            ("POST", "/passkeys/registration/options") => {
                self.registration_options(&browser, has_sid_cookie, &payload)
            }
            ("POST", "/passkeys/authentication/options") => {
                self.authentication_options(&owner, &payload, source, now)
            }
            ("POST", "/passkeys/registration/complete")
            | ("POST", "/passkeys/authentication/complete") => {
                let registering = relative.contains("registration");
                match self.complete(&browser, has_sid_cookie, &payload, registering) {
                    Ok((value, token)) => {
                        let mut reply = IdentityReply::ok(value);
                        if let Some(token) = token {
                            let ttl = reply.body["session_max_age"].as_u64().unwrap_or(30 * 86400);
                            reply.cookies.push(set_cookie(SID, &token, ttl));
                        }
                        return reply;
                    }
                    Err(e) => Err(e),
                }
            }
            ("POST", "/logout") => self.logout(sid.as_deref(), now),
            ("GET", "/credentials") | ("GET", "/sessions") => {
                self.list_account_records(sid.as_deref(), relative, &payload, now)
            }
            ("POST", "/actions") => self.create_action(sid.as_deref(), &payload, now),
            ("POST", r) if r.starts_with("/ceremonies/") && r.ends_with("/cancel") => self
                .cancel_ceremony(
                    &owner,
                    r.trim_start_matches("/ceremonies/")
                        .trim_end_matches("/cancel"),
                    sid.as_deref(),
                    now,
                ),
            ("GET", r) if r.starts_with("/operations/") => self.operation_status(
                &owner,
                r.trim_start_matches("/operations/"),
                sid.as_deref(),
                now,
            ),
            _ => self.handle_credentials(method, relative, sid.as_deref(), &payload, now, &owner),
        };
        let mut reply = match result {
            Ok(body) => IdentityReply::ok(body),
            Err(e) => IdentityReply::error(e),
        };
        if !writing && cookie_value(headers, PREAUTH).is_none() {
            reply.cookies.push(set_cookie(PREAUTH, &pre, 600));
        }
        if relative == "/logout" && reply.status == 200 {
            reply.cookies.push(set_cookie(SID, "", 0));
            if cookie_present(headers, RECOVERY) {
                reply.cookies.push(set_cookie(RECOVERY, "", 0));
            }
        }
        reply
    }
    fn local_identity_capabilities(&self, headers: &str) -> Value {
        json!({
            "available": true,
            "first_bind_available": true,
            "enrollment_recovery": true,
            "enrollment_enabled": self.config.registration_enabled && self.local_registration_enabled,
            "session_cookie_present": sid_present(headers),
            "algorithm": "Ed25519",
            "protocol_version": 1,
            "namespace": super::local_identity::browser_namespace(&self.config),
            "origins": self.config.rp.allowed_origins,
            "options_path": format!("{PREFIX}/local-identity/options"),
            "complete_path": format!("{PREFIX}/local-identity/complete")
        })
    }

    fn validate_same_origin_json(&self, headers: &str) -> Result<(), StoreError> {
        if header(headers, "origin")
            .is_none_or(|v| !self.config.rp.allowed_origins.iter().any(|o| o == v))
            || header(headers, "sec-fetch-site").is_some_and(|v| v != "same-origin")
        {
            return Err(reject("origin_rejected"));
        }
        if header(headers, "content-type")
            .is_none_or(|v| v.split(';').next() != Some("application/json"))
        {
            return Err(reject("csrf_failed"));
        }
        Ok(())
    }

    pub(super) fn validate_json_write(&self, headers: &str, csrf: &str) -> Result<(), StoreError> {
        self.validate_same_origin_json(headers)?;
        if header(headers, "x-oasis7-csrf") != Some(csrf) {
            return Err(reject("csrf_failed"));
        }
        Ok(())
    }
    pub fn session(
        &mut self,
        token: Option<&str>,
        now: u64,
    ) -> Result<(AccountRecord, AccountSession), StoreError> {
        let token = token.ok_or_else(|| reject("session_expired"))?;
        let key = session_key(&self.config.session_key, token);
        let epoch = self.config.rp.identity_instance_epoch;
        self.store
            .transaction(|tx| valid_session(tx, &key, epoch, now))
    }
    pub(super) fn logout(&mut self, sid: Option<&str>, now: u64) -> Result<Value, StoreError> {
        if let Some(token) = sid {
            let key = session_key(&self.config.session_key, token);
            self.store.transaction(|tx| {
                if let Some(mut s) = tx.get::<AccountSession>(&key)? {
                    s.value.revoked_at = Some(now);
                    tx.replace(
                        &key,
                        s.row_version,
                        "session",
                        Some(&s.value.account_id),
                        Some(s.value.expires_at),
                        &s.value,
                    )?;
                }
                Ok(())
            })?;
        }
        Ok(json!({"api_version":2,"ok":true}))
    }
}
fn token_reply(result: Result<(Value, Option<String>), StoreError>) -> IdentityReply {
    match result {
        Ok((body, token)) => {
            let mut r = IdentityReply::ok(body);
            if let Some(t) = token {
                r.cookies.push(set_cookie(SID, &t, 30 * 86400));
            }
            r
        }
        Err(e) => IdentityReply::error(e),
    }
}
