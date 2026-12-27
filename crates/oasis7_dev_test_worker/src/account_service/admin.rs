//! Administrator Cloudflare Access JWT, Origin/Fetch-Metadata, and DO-bound CSRF checks.
//! Never trusts consumer Bearer tokens or unverified identity headers.
use super::config::{AdminJwk, AdminRole, AdminTrust, bounded, key};
use serde::Deserialize;
use subtle::ConstantTimeEq;

// dark: #11149 Read-only gateway contract, not routed by the single-site administrator.
#[allow(dead_code)]
pub(super) mod environments;

const MAX_JWT_BYTES: usize = 8192;
const CLOCK_SKEW_SECS: u64 = 30;
const MAX_TOKEN_LIFETIME_SECS: u64 = 7 * 86400;
const CSRF_WINDOW_SECS: u64 = 900;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct VerifiedAdmin {
    pub principal_id: String,
    pub role: AdminRole,
}

pub(super) struct AdminHttpContext<'a> {
    pub is_write: bool,
    pub url_origin: &'a str,
    pub origin_header: Option<&'a str>,
    pub sec_fetch_site: Option<&'a str>,
    pub access_jwt: Option<&'a str>,
    pub unverified_email_header: Option<&'a str>,
    pub authorization_header: Option<&'a str>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct JwsHeader {
    alg: String,
    kid: String,
    #[serde(default)]
    typ: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum AudienceClaim {
    One(String),
    Many(Vec<String>),
}

impl AudienceClaim {
    fn contains(&self, expected: &str) -> bool {
        match self {
            Self::One(v) => v == expected,
            Self::Many(list) => {
                !list.is_empty() && list.len() <= 8 && list.iter().any(|v| v == expected)
            }
        }
    }
}

#[derive(Deserialize)]
struct AccessClaims {
    iss: String,
    aud: AudienceClaim,
    exp: u64,
    iat: u64,
    #[serde(default)]
    nbf: Option<u64>,
    #[serde(default)]
    sub: Option<String>,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    common_name: Option<String>,
}

pub(super) fn decode_base64url_nopad(input: &str) -> Result<Vec<u8>, &'static str> {
    if input.is_empty() || input.len() % 4 == 1 {
        return Err("admin_unauthorized");
    }
    let map = |b: u8| -> Result<u8, &'static str> {
        match b {
            b'A'..=b'Z' => Ok(b - b'A'),
            b'a'..=b'z' => Ok(b - b'a' + 26),
            b'0'..=b'9' => Ok(b - b'0' + 52),
            b'-' => Ok(62),
            b'_' => Ok(63),
            _ => Err("admin_unauthorized"),
        }
    };
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity((bytes.len() * 3) / 4);
    let mut chunks = bytes.chunks_exact(4);
    for chunk in &mut chunks {
        let a = map(chunk[0])?;
        let b = map(chunk[1])?;
        let c = map(chunk[2])?;
        let d = map(chunk[3])?;
        out.push((a << 2) | (b >> 4));
        out.push((b << 4) | (c >> 2));
        out.push((c << 6) | d);
    }
    let rem = chunks.remainder();
    match rem.len() {
        0 => {}
        2 => {
            let a = map(rem[0])?;
            let b = map(rem[1])?;
            if (b & 0x0f) != 0 {
                return Err("admin_unauthorized");
            }
            out.push((a << 2) | (b >> 4));
        }
        3 => {
            let a = map(rem[0])?;
            let b = map(rem[1])?;
            let c = map(rem[2])?;
            if (c & 0x03) != 0 {
                return Err("admin_unauthorized");
            }
            out.push((a << 2) | (b >> 4));
            out.push((b << 4) | (c >> 2));
        }
        _ => return Err("admin_unauthorized"),
    }
    Ok(out)
}

fn decode_hex_32(hex_key: &str) -> Result<[u8; 32], &'static str> {
    if !key(hex_key) {
        return Err("account_state_unknown");
    }
    let nibble = |b: u8| match b {
        b'0'..=b'9' => b - b'0',
        b'a'..=b'f' => b - b'a' + 10,
        _ => 0,
    };
    let mut out = [0u8; 32];
    for (idx, pair) in hex_key.as_bytes().chunks_exact(2).enumerate() {
        out[idx] = (nibble(pair[0]) << 4) | nibble(pair[1]);
    }
    Ok(out)
}

pub(super) fn verify_admin_http(
    trust: Option<&AdminTrust>,
    expected_origin: &str,
    ctx: &AdminHttpContext<'_>,
    now: u64,
    verify_signature: impl FnOnce(&AdminJwk, &[u8], &[u8]) -> bool,
) -> Result<VerifiedAdmin, &'static str> {
    let trust = trust.ok_or("admin_unconfigured")?;
    if ctx.url_origin != expected_origin {
        return Err("request_denied");
    }
    if ctx.is_write {
        if ctx.origin_header != Some(expected_origin)
            || ctx.sec_fetch_site.is_some_and(|site| site != "same-origin")
        {
            return Err("origin_denied");
        }
    } else if ctx
        .origin_header
        .is_some_and(|origin| origin != expected_origin)
        || ctx
            .sec_fetch_site
            .is_some_and(|site| !matches!(site, "same-origin" | "none"))
    {
        return Err("origin_denied");
    }
    // Consumer Bearer tokens never grant administrator capabilities; reject ambiguous dual-auth.
    if ctx
        .authorization_header
        .is_some_and(|value| !value.trim().is_empty())
    {
        return Err("admin_unauthorized");
    }
    let token = ctx
        .access_jwt
        .filter(|jwt| !jwt.is_empty() && jwt.len() <= MAX_JWT_BYTES)
        .ok_or("admin_unauthorized")?;
    verify_access_jwt(
        trust,
        token,
        ctx.unverified_email_header,
        now,
        verify_signature,
    )
}

pub(super) fn verify_access_jwt(
    trust: &AdminTrust,
    token: &str,
    unverified_email_header: Option<&str>,
    now: u64,
    verify_signature: impl FnOnce(&AdminJwk, &[u8], &[u8]) -> bool,
) -> Result<VerifiedAdmin, &'static str> {
    let mut parts = token.split('.');
    let header_b64 = parts.next().ok_or("admin_unauthorized")?;
    let payload_b64 = parts.next().ok_or("admin_unauthorized")?;
    let sig_b64 = parts.next().ok_or("admin_unauthorized")?;
    if parts.next().is_some() {
        return Err("admin_unauthorized");
    }
    let header_bytes = decode_base64url_nopad(header_b64)?;
    let header: JwsHeader = oasis7_agent_api::game::parse_bounded_json(&header_bytes, 1024)
        .map_err(|_| "admin_unauthorized")?;
    if !matches!(header.alg.as_str(), "ES256" | "RS256")
        || !bounded(&header.kid, 128)
        || header
            .typ
            .as_deref()
            .is_some_and(|t| !t.eq_ignore_ascii_case("JWT"))
    {
        return Err("admin_unauthorized");
    }
    let jwk = trust
        .public_jwks
        .iter()
        .find(|k| k.kid() == header.kid && k.alg() == header.alg)
        .ok_or("admin_unauthorized")?;
    let signature = decode_base64url_nopad(sig_b64)?;
    if signature.is_empty() || signature.len() > 1024 {
        return Err("admin_unauthorized");
    }
    let signing_input_len = header_b64.len() + 1 + payload_b64.len();
    let signing_input = &token.as_bytes()[..signing_input_len];
    if !verify_signature(jwk, signing_input, &signature) {
        return Err("admin_unauthorized");
    }
    let payload_bytes = decode_base64url_nopad(payload_b64)?;
    let claims: AccessClaims = oasis7_agent_api::game::parse_bounded_json(&payload_bytes, 4096)
        .map_err(|_| "admin_unauthorized")?;
    if claims.iss != trust.access_issuer
        || !claims.aud.contains(&trust.access_audience)
        || now >= claims.exp
        || claims.exp <= claims.iat
        || claims.exp - claims.iat > MAX_TOKEN_LIFETIME_SECS
        || claims.iat > now.saturating_add(CLOCK_SKEW_SECS)
        || claims
            .nbf
            .is_some_and(|nbf| nbf > now.saturating_add(CLOCK_SKEW_SECS))
    {
        return Err("admin_unauthorized");
    }
    let claim_email = claims
        .email
        .as_deref()
        .filter(|e| bounded(e, 128))
        .map(str::to_ascii_lowercase);
    if let Some(header_email) = unverified_email_header {
        let Some(ref verified_email) = claim_email else {
            return Err("admin_unauthorized");
        };
        if !header_email.eq_ignore_ascii_case(verified_email) {
            return Err("admin_unauthorized");
        }
    }
    let claim_sub = claims
        .sub
        .as_deref()
        .filter(|s| !s.is_empty())
        .or_else(|| claims.common_name.as_deref().filter(|s| !s.is_empty()))
        .filter(|s| bounded(s, 128));
    for allowed in &trust.principals {
        let sub_ok = match &allowed.subject {
            Some(expected) => claim_sub == Some(expected.as_str()),
            None => true,
        };
        let email_ok = match &allowed.email {
            Some(expected) => claim_email.as_deref() == Some(&expected.to_ascii_lowercase()),
            None => true,
        };
        if sub_ok && email_ok {
            let principal_id = if let Some(email) = &claim_email {
                format!("email:{email}")
            } else if let Some(sub) = claim_sub {
                format!("sub:{sub}")
            } else {
                return Err("admin_forbidden");
            };
            if !bounded(&principal_id, 136) {
                return Err("admin_forbidden");
            }
            return Ok(VerifiedAdmin {
                principal_id,
                role: allowed.role,
            });
        }
    }
    Err("admin_forbidden")
}

fn csrf_digest(
    csrf_key_hex: &str,
    service_id: &str,
    principal_id: &str,
    window: u64,
) -> Result<String, &'static str> {
    let key_bytes = decode_hex_32(csrf_key_hex)?;
    let payload = format!(
        "oasis7-account-admin-csrf-v1:{}:{}:{}:{}:{window}",
        service_id.len(),
        service_id,
        principal_id.len(),
        principal_id
    );
    Ok(blake3::keyed_hash(&key_bytes, payload.as_bytes())
        .to_hex()
        .to_string())
}

pub(super) fn issue_csrf_token(
    csrf_key_hex: &str,
    service_id: &str,
    admin: &VerifiedAdmin,
    now: u64,
) -> Result<String, &'static str> {
    csrf_digest(
        csrf_key_hex,
        service_id,
        &admin.principal_id,
        now / CSRF_WINDOW_SECS,
    )
}

pub(super) fn verify_csrf_token(
    csrf_key_hex: &str,
    service_id: &str,
    admin: &VerifiedAdmin,
    now: u64,
    provided: &str,
) -> Result<(), &'static str> {
    if !key(provided) {
        return Err("csrf_denied");
    }
    let current_window = now / CSRF_WINDOW_SECS;
    let current = csrf_digest(
        csrf_key_hex,
        service_id,
        &admin.principal_id,
        current_window,
    )?;
    let mut matched = bool::from(current.as_bytes().ct_eq(provided.as_bytes()));
    if let Some(prev_window) = current_window.checked_sub(1) {
        let prev = csrf_digest(csrf_key_hex, service_id, &admin.principal_id, prev_window)?;
        matched |= bool::from(prev.as_bytes().ct_eq(provided.as_bytes()));
    }
    if matched { Ok(()) } else { Err("csrf_denied") }
}
