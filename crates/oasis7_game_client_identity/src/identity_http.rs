use super::*;

pub(super) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
pub(super) fn validate_config(config: &IdentityClientConfig) -> Result<(), String> {
    let url = reqwest::Url::parse(&config.endpoint).map_err(|_| "invalid identity endpoint")?;
    #[cfg(not(any(test, feature = "test-support")))]
    let loopback = false;
    #[cfg(any(test, feature = "test-support"))]
    let loopback = config.test_loopback
        && url
            .host_str()
            .is_some_and(|v| v.parse::<std::net::IpAddr>().is_ok_and(|v| v.is_loopback()))
        && url.scheme() == "http";
    if (!loopback && url.scheme() != "https")
        || url.origin().ascii_serialization() != config.endpoint
        || url.query().is_some()
        || url.fragment().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("identity endpoint must be an exact trusted HTTPS origin".into());
    }
    let audience =
        reqwest::Url::parse(&config.audience).map_err(|_| "invalid identity audience")?;
    if audience.scheme() != "https"
        || audience.origin().ascii_serialization() != config.audience
        || config.identity_service_id.is_empty()
        || config.identity_service_id.len() > 4096
        || config.environment_id.is_empty()
        || config.environment_id.len() > 4096
    {
        return Err("identity trust configuration invalid".into());
    }
    Ok(())
}
const MAX_RETRY_AFTER_SECS: u64 = 300;
pub const DEFAULT_COOLDOWN_SECS: u64 = 1;

#[derive(Debug, Clone)]
pub enum IdentityHttpError {
    HttpStatus {
        status: u16,
        error_code: String,
        retry_after: Option<Duration>,
        message: String,
    },
    Transport(String),
    Other(String),
}

impl IdentityHttpError {
    pub fn into_message(self) -> String {
        match self {
            Self::HttpStatus { message, .. } | Self::Transport(message) | Self::Other(message) => {
                message
            }
        }
    }
}

pub(crate) fn parse_retry_after(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    let raw = headers.get(reqwest::header::RETRY_AFTER)?.to_str().ok()?;
    let secs = raw.trim().parse::<u64>().ok()?;
    Some(Duration::from_secs(secs.clamp(1, MAX_RETRY_AFTER_SECS)))
}

pub fn discovery_status_error(prefix: &str, response: &reqwest::blocking::Response) -> String {
    if response.status() == reqwest::StatusCode::TOO_MANY_REQUESTS {
        if let Some(retry_after) = parse_retry_after(response.headers()) {
            return format!(
                "{prefix} rate limited (HTTP 429); wait {}s and retry",
                retry_after.as_secs()
            );
        }
        return format!("{prefix} rate limited (HTTP 429); wait briefly and retry");
    }
    format!("{prefix} unavailable")
}

impl IdentityClient {
    pub(super) fn call(
        &self,
        method: &str,
        path: &str,
        original: Option<&OriginalRequest>,
    ) -> Result<(Value, Option<String>), String> {
        self.call_detailed(method, path, original)
            .map_err(IdentityHttpError::into_message)
    }

    pub(super) fn call_detailed(
        &self,
        method: &str,
        path: &str,
        original: Option<&OriginalRequest>,
    ) -> Result<(Value, Option<String>), IdentityHttpError> {
        // Never follow response-provided endpoints or attach credentials elsewhere.
        if ![
            "/capabilities",
            "/session",
            "/machine-registration/options",
            "/machine-registration/complete",
            "/native-key/options",
            "/native-key/complete",
            "/participant/authorize",
            "/participant/submit",
            "/participant/lookup",
            "/participant/owner-view",
            "/participant/starter-eligibility",
            "/entry-owner/control",
            "/entry-executor/control",
        ]
        .contains(&path)
        {
            return Err(IdentityHttpError::Other(
                "identity route not allowed".into(),
            ));
        }
        let url = format!("{}{IDENTITY_PREFIX}{path}", self.config.endpoint);
        let mut request = match method {
            "GET" => self.http.get(url),
            "POST" => self.http.post(url),
            _ => {
                return Err(IdentityHttpError::Other(
                    "identity method not allowed".into(),
                ));
            }
        };
        if let Some(original) = original {
            if original.path != path
                || original.cookie.contains(['\r', '\n'])
                || original.csrf.contains(['\r', '\n'])
            {
                return Err(IdentityHttpError::Other(
                    "identity original malformed".into(),
                ));
            }
            request = request.header("Cookie", &original.cookie);
            if method == "POST" {
                request = request
                    .header("Origin", &self.config.audience)
                    .header("X-Oasis7-Csrf", &original.csrf)
                    .header("Content-Type", "application/json")
                    .body(original.body.clone());
            }
        }
        let request = crate::request_deadline::bound(request, Duration::from_secs(10))
            .map_err(|err| IdentityHttpError::Transport(err.into()))?;
        let _timing_http = crate::fresh_submit_timing::http(method, path);
        let response = request.send().map_err(|_| {
            IdentityHttpError::Transport(
                "identity response unknown; retain original operation".into(),
            )
        })?;
        let status = response.status();
        let retry_after = parse_retry_after(response.headers());
        let mut cookie = None;
        for h in response.headers().get_all(reqwest::header::SET_COOKIE) {
            let text = h
                .to_str()
                .map_err(|_| IdentityHttpError::Other("identity cookie malformed".into()))?;
            let first = text
                .split(';')
                .next()
                .ok_or_else(|| IdentityHttpError::Other("identity cookie malformed".into()))?;
            let Some((name, value)) = first.split_once('=') else {
                return Err(IdentityHttpError::Other("identity cookie malformed".into()));
            };
            if !["__Host-oasis7_pre", "__Host-oasis7_sid"].contains(&name) {
                continue;
            }
            if !URL_SAFE_NO_PAD
                .decode(value)
                .is_ok_and(|v| v.len() == 32 && URL_SAFE_NO_PAD.encode(v) == value)
                || !text
                    .split(';')
                    .any(|p| p.trim().eq_ignore_ascii_case("secure"))
                || !text
                    .split(';')
                    .any(|p| p.trim().eq_ignore_ascii_case("httponly"))
                || cookie.is_some()
            {
                return Err(IdentityHttpError::Other("identity cookie malformed".into()));
            }
            cookie = Some(first.into());
        }
        let mut bytes = Vec::new();
        let maximum = if path == "/entry-executor/control" {
            4 * 1024 * 1024
        } else if path == "/participant/owner-view"
            && original.is_some_and(|req| req.body.contains("\"owner_industry_v1\""))
        {
            262144
        } else {
            65536
        };
        response
            .take(maximum as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| {
                IdentityHttpError::Transport(
                    "identity response unknown; retain original operation".into(),
                )
            })?;
        if bytes.len() > maximum {
            return Err(IdentityHttpError::Other(
                "identity response exceeds bound; retain original operation".into(),
            ));
        }
        let result: Value = match oasis7_agent_api::game::parse_bounded_json(&bytes, maximum) {
            Ok(value) => value,
            Err(_) => {
                let message = "identity response malformed; retain original operation".to_string();
                if status.as_u16() != 200 {
                    let error_code = if status.as_u16() == 429 {
                        "rate_limited"
                    } else {
                        "identity_outcome_unknown"
                    };
                    return Err(IdentityHttpError::HttpStatus {
                        status: status.as_u16(),
                        error_code: error_code.into(),
                        retry_after,
                        message,
                    });
                }
                return Err(IdentityHttpError::Other(message));
            }
        };
        if status.as_u16() != 200 || result["api_version"] != 2 || result["ok"] != true {
            let raw_code = result["error_code"]
                .as_str()
                .or_else(|| result["error"].as_str());
            let code = match raw_code {
                Some("registration_closed") => "registration_closed",
                Some("rate_limited") => "rate_limited",
                Some("authentication_failed" | "session_expired") => "authentication_failed",
                Some("ceremony_expired") => "ceremony_expired",
                Some("already_authenticated") => "already_authenticated",
                Some("csrf_failed" | "csrf_denied") => "csrf_failed",
                Some("origin_rejected" | "origin_denied") => "origin_rejected",
                Some("idempotency_conflict" | "credential_conflict") => "identity_conflict",
                Some("upstream_invalid_request") => "upstream_invalid_request",
                Some("upstream_forbidden") => "upstream_forbidden",
                Some("upstream_conflict") => "upstream_conflict",
                Some("upstream_unavailable") => "upstream_unavailable",
                None if status.as_u16() == 401 => "authentication_failed",
                None if status.as_u16() == 429 => "rate_limited",
                _ => "identity_outcome_unknown",
            };
            let guidance = match code {
                "authentication_failed" | "ceremony_expired" => {
                    "explicit fresh authentication required"
                }
                "csrf_failed" => "refresh capabilities or start fresh authentication",
                "origin_rejected" | "registration_closed" | "already_authenticated" => {
                    "check session or service policy before retrying"
                }
                _ => "retain original operation",
            };
            return Err(IdentityHttpError::HttpStatus {
                status: status.as_u16(),
                error_code: code.into(),
                retry_after,
                message: format!("{code}; {guidance}"),
            });
        }
        Ok((result, cookie))
    }
}
