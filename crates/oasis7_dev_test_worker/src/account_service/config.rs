use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use subtle::ConstantTimeEq;
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub version: u32,
    pub generation: u64,
    pub service_id: String,
    pub origin: String,
    #[serde(default)]
    pub environment: Option<String>,
    pub expires_at_unix: u64,
    pub max_calls: u64,
    pub credentials: Vec<Credential>,
    pub accounts: BTreeMap<String, Account>,
    pub grants: Vec<Grant>,
    #[serde(default)]
    pub admin: Option<AdminTrust>,
}
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Credential {
    pub caller_id: String,
    pub token_secret: String,
    pub expires_at_unix: u64,
    pub revoked: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Account {
    pub alias: String,
    pub account_id: String,
    pub provider: String,
    pub environment: String,
    pub credential_secret: String,
    pub credential_version: u64,
    pub disabled: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    pub grant_ref: String,
    pub caller_id: String,
    pub account_ref: String,
    pub authorization_version: u64,
    pub expires_at_unix: u64,
    pub enabled: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AdminRole {
    Admin,
}
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AdminPrincipal {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    pub role: AdminRole,
}
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "kty", deny_unknown_fields)]
pub enum AdminJwk {
    #[serde(rename = "EC")]
    Ec {
        kid: String,
        alg: String,
        crv: String,
        x: String,
        y: String,
        #[serde(rename = "use", default, skip_serializing_if = "Option::is_none")]
        key_use: Option<String>,
    },
    #[serde(rename = "RSA")]
    Rsa {
        kid: String,
        alg: String,
        n: String,
        e: String,
        #[serde(rename = "use", default, skip_serializing_if = "Option::is_none")]
        key_use: Option<String>,
    },
}
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AdminTrust {
    pub access_issuer: String,
    pub access_audience: String,
    pub principals: Vec<AdminPrincipal>,
    pub public_jwks: Vec<AdminJwk>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential_kek_secret: Option<String>,
}
pub fn bounded(s: &str, max: usize) -> bool {
    !s.is_empty() && s.len() <= max && !s.chars().any(char::is_control)
}
pub fn key(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}
pub(super) fn base64url_token(s: &str, min: usize, max: usize) -> bool {
    (min..=max).contains(&s.len())
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}
pub(super) fn https_origin(raw: &str) -> bool {
    worker::Url::parse(raw).is_ok_and(|url| {
        url.scheme() == "https"
            && url.host_str().is_some()
            && url.origin().ascii_serialization() == raw
            && url.username().is_empty()
            && url.password().is_none()
    })
}
pub(super) fn secret_name(s: &str) -> bool {
    // The environment is public on the HTML and Markdown instructions.
    !matches!(s, "ACCOUNT_SERVICE_POLICY" | "ACCOUNT_SERVICE_ENVIRONMENT")
        && s.starts_with("ACCOUNT_SERVICE_")
        && s.len() <= 128
        && s.bytes()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_')
}
impl AdminJwk {
    pub fn kid(&self) -> &str {
        match self {
            Self::Ec { kid, .. } | Self::Rsa { kid, .. } => kid,
        }
    }
    pub fn alg(&self) -> &str {
        match self {
            Self::Ec { alg, .. } | Self::Rsa { alg, .. } => alg,
        }
    }
    pub(super) fn valid(&self) -> bool {
        match self {
            Self::Ec {
                kid,
                alg,
                crv,
                x,
                y,
                key_use,
            } => {
                bounded(kid, 128)
                    && alg == "ES256"
                    && crv == "P-256"
                    && base64url_token(x, 42, 44)
                    && base64url_token(y, 42, 44)
                    && key_use.as_deref().is_none_or(|u| u == "sig")
            }
            Self::Rsa {
                kid,
                alg,
                n,
                e,
                key_use,
            } => {
                bounded(kid, 128)
                    && alg == "RS256"
                    && base64url_token(n, 340, 700)
                    && base64url_token(e, 2, 16)
                    && key_use.as_deref().is_none_or(|u| u == "sig")
            }
        }
    }
}
impl Config {
    pub fn parse(raw: &str) -> Result<Self, &'static str> {
        Self::decode(raw, false)
    }

    // Empty slots use an operator-supplied ceiling and trust template.
    // The environment and actual limits come only from the committed intent.
    pub(super) fn bind_template(
        raw: &str,
        environment: &str,
        max: u64,
        expiry: u64,
    ) -> Result<String, &'static str> {
        let mut c = Self::slot_template(raw)?;
        if max > c.max_calls || expiry > c.expires_at_unix {
            return Err("account_configuration_unavailable");
        }
        c.environment = Some(environment.to_owned());
        c.max_calls = max;
        c.expires_at_unix = expiry;
        serde_json::to_string(&c).map_err(|_| "account_configuration_unavailable")
    }

    pub(super) fn slot_template(raw: &str) -> Result<Self, &'static str> {
        let c = Self::decode(raw, true)?;
        if c.environment.is_some()
            || c.generation != 1
            || !c.accounts.is_empty()
            || !c.grants.is_empty()
            || !c.credentials.is_empty()
        {
            return Err("account_configuration_unavailable");
        }
        Ok(c)
    }

    pub(super) fn site_policy(raw: &str) -> Result<Self, &'static str> {
        let c = Self::decode(raw, true)?;
        if !c.accounts.is_empty() || !c.grants.is_empty() || c.environment.is_none() {
            return Err("account_configuration_unavailable");
        }
        Ok(c)
    }

    fn decode(raw: &str, managed: bool) -> Result<Self, &'static str> {
        let c: Self = oasis7_agent_api::game::parse_bounded_json(raw.as_bytes(), 5120)
            .map_err(|_| "account_configuration_unavailable")?;
        if c.version != 1
            || c.generation == 0
            || !bounded(&c.service_id, 128)
            || c.environment.as_deref().is_some_and(|e| !bounded(e, 64))
            || c.expires_at_unix == 0
            || c.max_calls == 0
            || c.max_calls > 10000
            || !https_origin(&c.origin)
            || (!managed && c.credentials.is_empty())
            || c.credentials.len() > 16
            || c.accounts.len() > 32
            || c.grants.len() > 64
        {
            return Err("account_configuration_unavailable");
        }
        let mut callers = BTreeSet::new();
        let mut tokens = BTreeSet::new();
        for x in &c.credentials {
            if !bounded(&x.caller_id, 128)
                || !secret_name(&x.token_secret)
                || x.expires_at_unix == 0
                || x.expires_at_unix > c.expires_at_unix
                || !callers.insert(&x.caller_id)
                || !tokens.insert(&x.token_secret)
            {
                return Err("account_configuration_unavailable");
            }
        }
        let mut account_secrets = BTreeSet::new();
        for (reference, a) in &c.accounts {
            if !bounded(reference, 128)
                || !bounded(&a.alias, 128)
                || !bounded(&a.account_id, 128)
                || !bounded(&a.provider, 128)
                || !bounded(&a.environment, 128)
                || c.environment
                    .as_deref()
                    .is_some_and(|env| a.environment != env)
                || !secret_name(&a.credential_secret)
                || tokens.contains(&a.credential_secret)
                || a.credential_version == 0
            {
                return Err("account_configuration_unavailable");
            }
            account_secrets.insert(&a.credential_secret);
        }
        let mut refs = BTreeSet::new();
        for g in &c.grants {
            if !bounded(&g.grant_ref, 128)
                || !callers.contains(&g.caller_id)
                || !c.accounts.contains_key(&g.account_ref)
                || !refs.insert(&g.grant_ref)
                || g.authorization_version == 0
                || g.expires_at_unix == 0
                || g.expires_at_unix > c.expires_at_unix
            {
                return Err("account_configuration_unavailable");
            }
        }
        if let Some(admin) = &c.admin {
            if !https_origin(&admin.access_issuer)
                || !bounded(&admin.access_audience, 128)
                || admin.principals.is_empty()
                || admin.principals.len() > 16
                || admin.public_jwks.is_empty()
                || admin.public_jwks.len() > 8
            {
                return Err("account_configuration_unavailable");
            }
            if let Some(kek) = &admin.credential_kek_secret
                && (!secret_name(kek) || tokens.contains(kek) || account_secrets.contains(kek))
            {
                return Err("account_configuration_unavailable");
            }
            let mut seen_principals = BTreeSet::new();
            for p in &admin.principals {
                if p.subject.is_none() && p.email.is_none() {
                    return Err("account_configuration_unavailable");
                }
                if p.subject.as_deref().is_some_and(|s| !bounded(s, 128))
                    || p.email
                        .as_deref()
                        .is_some_and(|e| !bounded(e, 128) || !e.contains('@'))
                {
                    return Err("account_configuration_unavailable");
                }
                let norm_email = p.email.as_deref().map(str::to_ascii_lowercase);
                if !seen_principals.insert((p.subject.as_deref(), norm_email)) {
                    return Err("account_configuration_unavailable");
                }
            }
            let mut kids = BTreeSet::new();
            for jwk in &admin.public_jwks {
                if !jwk.valid() || !kids.insert(jwk.kid()) {
                    return Err("account_configuration_unavailable");
                }
            }
        }
        Ok(c)
    }
    pub fn authenticate<'a>(
        &'a self,
        token: &str,
        now: u64,
        secret: impl Fn(&str) -> Option<String>,
    ) -> Result<&'a str, &'static str> {
        if now >= self.expires_at_unix || !key(token) {
            return Err("unauthorized");
        }
        self.credentials
            .iter()
            .find(|c| {
                !c.revoked
                    && now < c.expires_at_unix
                    && secret(&c.token_secret)
                        .filter(|s| key(s))
                        .is_some_and(|s| bool::from(s.as_bytes().ct_eq(token.as_bytes())))
            })
            .map(|c| c.caller_id.as_str())
            .ok_or("unauthorized")
    }
    pub fn contract(&self, g: &Grant) -> Result<String, &'static str> {
        let a = &self.accounts[&g.account_ref];
        self.contract_for(
            g,
            (
                &a.account_id,
                &a.provider,
                &a.environment,
                &a.credential_secret,
                a.credential_version,
                a.disabled,
            ),
        )
    }
    pub(super) fn contract_for(
        &self,
        g: &Grant,
        account: (&str, &str, &str, &str, u64, bool),
    ) -> Result<String, &'static str> {
        let c = self
            .credentials
            .iter()
            .find(|c| c.caller_id == g.caller_id)
            .ok_or("account_configuration_unavailable")?;
        let raw = serde_json::to_vec(&(g, c, account))
            .map_err(|_| "account_configuration_unavailable")?;
        Ok(blake3::hash(&raw).to_hex().to_string())
    }
}
