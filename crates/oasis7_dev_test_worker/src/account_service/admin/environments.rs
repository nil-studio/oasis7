//! Scoped environment selection. No browser-provided origin, binding or active-site cookie.
use super::{AccessClaims, AdminHttpContext, decode_base64url_nopad, verify_admin_http};
use crate::account_service::{
    config::{AdminJwk, AdminTrust, bounded, https_origin},
    metadata::{DirectoryLocale, DirectorySnapshot},
};
use oasis7_agent_api::game::parse_bounded_json;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub(in crate::account_service) mod adapter;
pub(in crate::account_service) mod lifecycle;
#[cfg(test)]
mod tests;
mod view;
pub(in crate::account_service) mod write;

const INDEX: &str = "/accounts/admin";
const DETAIL: &str = "/accounts/admin/environments/";
const INVALID: &str = "environment_configuration_unavailable";
const NOT_FOUND: &str = "environment_not_found";
const UNAVAILABLE: &str = "environment_unavailable";
const UNAUTHORIZED: &str = "admin_unauthorized";

#[derive(Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Role {
    Reader,
    Maintainer,
}

#[derive(Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Status {
    Preparing,
    Active,
    Stopping,
    Disabled,
    Failed,
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Environment {
    id: String,
    name: String,
    binding: String,
    service_id: String,
    service_key_sha256: String,
    lifecycle_version: u64,
    expires_at_unix: u64,
    status: Status,
    // Only directory scopes. Platform operation rights never imply directory access.
    members: BTreeMap<String, Role>,
    #[serde(default)]
    exporters: Vec<String>,
}

impl Environment {
    fn available(&self, now: u64) -> bool {
        self.status == Status::Active && self.expires_at_unix > now
    }
}

// Loaded only from the trusted registry. Neither browser nor target can supply this list.
#[derive(Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Registry {
    issuer: String,
    audience: String,
    origin: String,
    revision: u64,
    environments: Vec<Environment>,
}

pub(in crate::account_service) struct Catalog(Registry);

pub(crate) fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id != "b1" // Display shorthand only. The existing site is technical-preview-b1.
        && id.len() <= 64
        && !id.starts_with('-')
        && !id.ends_with('-')
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn valid_binding(binding: &str) -> bool {
    binding.strip_prefix("ACCOUNT_ENV_").is_some_and(|suffix| {
        !suffix.is_empty()
            && suffix.len() <= 48
            && suffix
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
    })
}

impl Catalog {
    /// The caller must read the current authoritative revision, never a client hint.
    pub(in crate::account_service) fn load(
        raw: &[u8],
        current_revision: u64,
    ) -> Result<Self, &'static str> {
        let registry: Registry = parse_bounded_json(raw, 65536).map_err(|_| INVALID)?;
        if registry.revision == 0
            || registry.revision != current_revision
            || !https_origin(&registry.origin)
            || !https_origin(&registry.issuer)
            || !bounded(&registry.audience, 128)
            || registry.environments.len() > 64
        {
            return Err(INVALID);
        }
        let result = Self(registry);
        result.validate_entries()?;
        Ok(result)
    }

    fn validate_entries(&self) -> Result<(), &'static str> {
        let registry = &self.0;
        if registry.environments.len() > 64 {
            return Err(INVALID);
        }
        let mut ids = BTreeSet::new();
        let mut names = BTreeSet::new();
        let mut bindings = BTreeSet::new();
        let mut identities = BTreeSet::new();
        for env in &registry.environments {
            if !valid_id(&env.id)
                || !bounded(&env.name, 128)
                || env.name.trim() != env.name
                || !valid_binding(&env.binding)
                || env.lifecycle_version == 0
                || env.expires_at_unix == 0
                || !bounded(&env.service_id, 128)
                || !crate::account_service::config::key(&env.service_key_sha256)
                || !identities.insert(&env.service_key_sha256)
                || env.members.len() > 16
                || env.exporters.len() > env.members.len()
                || env
                    .exporters
                    .iter()
                    .any(|sub| !env.members.contains_key(sub))
                || env.exporters.iter().collect::<BTreeSet<_>>().len() != env.exporters.len()
                || env
                    .members
                    .keys()
                    .any(|sub| !bounded(sub, 128) || sub.trim() != sub)
                || !ids.insert(&env.id)
                || !names.insert(env.name.to_lowercase())
                || !bindings.insert(&env.binding)
            {
                return Err(INVALID);
            }
        }
        Ok(())
    }

    fn identity(
        &self,
        trust: &AdminTrust,
        ctx: &AdminHttpContext<'_>,
        now: u64,
        verify_signature: impl FnOnce(&AdminJwk, &[u8], &[u8]) -> bool,
    ) -> Result<(String, u64), &'static str> {
        if trust.access_issuer != self.0.issuer || trust.access_audience != self.0.audience {
            return Err(UNAUTHORIZED);
        }
        // Keep the established signature, lifetime, Origin and ambiguous-auth checks.
        // A legacy email-only or common_name principal must never authorize the new gateway.
        let mut subjects = BTreeSet::new();
        for principal in &trust.principals {
            let sub = principal.subject.as_deref().ok_or(INVALID)?;
            if !bounded(sub, 128) || sub.trim() != sub || !subjects.insert(sub) {
                return Err(INVALID);
            }
        }
        verify_admin_http(Some(trust), &self.0.origin, ctx, now, verify_signature)?;
        // Read the signed subject from the exact verified payload. The legacy return value
        // deliberately prefers email; it is not a stable key for environment permissions.
        let payload = ctx
            .access_jwt
            .and_then(|v| v.split('.').nth(1))
            .ok_or(UNAUTHORIZED)?;
        let claims: AccessClaims = parse_bounded_json(&decode_base64url_nopad(payload)?, 4096)
            .map_err(|_| UNAUTHORIZED)?;
        let subject = claims
            .sub
            .filter(|s| subjects.contains(s.as_str()))
            .ok_or(UNAUTHORIZED)?;
        Ok((subject, claims.exp))
    }

    /// `trust` comes from the validated gateway deployment, not a site's legacy Access app.
    /// Call for every GET. The HTTP adapter passes the unmodified path and query.
    pub(in crate::account_service) fn get<'a>(
        &'a self,
        trust: &AdminTrust,
        ctx: &AdminHttpContext<'_>,
        path_and_query: &str,
        now: u64,
        verify_signature: impl FnOnce(&AdminJwk, &[u8], &[u8]) -> bool,
    ) -> Result<Page<'a>, &'static str> {
        if ctx.is_write {
            return Err(UNAUTHORIZED);
        }
        let (subject, access_expires) = self.identity(trust, ctx, now, verify_signature)?;
        let mut visible = self
            .0
            .environments
            .iter()
            .filter_map(|env| env.members.get(&subject).map(|role| (env, *role)));
        if path_and_query == INDEX {
            return Ok(Page::Index(Index {
                entries: visible.collect(),
                actor: lifecycle::Principal {
                    issuer: self.0.issuer.clone(),
                    subject,
                    revision: self.0.revision,
                    expires_at_unix: access_expires,
                },
                now,
            }));
        }
        let id = path_and_query
            .strip_prefix(DETAIL)
            .filter(|id| valid_id(id))
            .ok_or(NOT_FOUND)?;
        let (env, role) = visible.find(|(env, _)| env.id == id).ok_or(NOT_FOUND)?;
        if !env.available(now) {
            return Err(UNAVAILABLE);
        }
        Ok(Page::Detail(Selection {
            env,
            role,
            subject,
            registry: &self.0,
            trust: trust.clone(),
            access_expires,
        }))
    }
}

pub(in crate::account_service) enum Page<'a> {
    Index(Index<'a>),
    Detail(Selection<'a>),
}

pub(in crate::account_service) struct Index<'a> {
    actor: lifecycle::Principal,
    entries: Vec<(&'a Environment, Role)>,
    now: u64,
}

pub(in crate::account_service) struct Selection<'a> {
    env: &'a Environment,
    role: Role,
    subject: String,
    registry: &'a Registry,
    trust: AdminTrust,
    access_expires: u64,
}

/// The private adapter authenticates this correlation data together with the snapshot.
/// This type on its own is not a signed request or an authorization credential.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::account_service) struct ReadScope {
    pub issuer: String,
    pub subject: String,
    pub environment: String,
    pub service_id: String,
    pub lifecycle_version: u64,
    pub revision: u64,
    pub request_id: [u8; 16],
    pub expires_at_unix: u64,
}

pub(in crate::account_service) struct PendingRead<'a> {
    selection: Selection<'a>,
    scope: ReadScope,
}

impl<'a> Selection<'a> {
    // The deployment fence pins static policy. A different site's dynamic
    // transition must not discard this site's in-flight receipt.
    fn still_authorized(&self, current: &Catalog, trust: &AdminTrust, now: u64) -> bool {
        let catalog = &current.0;
        self.registry.revision == catalog.revision
            && self.registry.issuer == catalog.issuer
            && self.registry.audience == catalog.audience
            && self.registry.origin == catalog.origin
            && trust == &self.trust
            && self.env.available(now)
            && now < self.access_expires
            && catalog.environments.contains(self.env)
    }

    /// Supply a fresh, server-generated request ID. No target is inferred from the browser.
    pub(in crate::account_service) fn begin(
        self,
        request_id: [u8; 16],
        now: u64,
    ) -> Result<PendingRead<'a>, &'static str> {
        let expires_at_unix = self
            .access_expires
            .min(self.env.expires_at_unix)
            .min(now.saturating_add(30));
        if expires_at_unix <= now || request_id == [0; 16] {
            return Err(UNAVAILABLE);
        }
        let scope = ReadScope {
            issuer: self.registry.issuer.clone(),
            subject: self.subject.clone(),
            environment: self.env.id.clone(),
            service_id: self.env.service_id.clone(),
            lifecycle_version: self.env.lifecycle_version,
            revision: self.registry.revision,
            request_id,
            expires_at_unix,
        };
        Ok(PendingRead {
            selection: self,
            scope,
        })
    }
}

impl PendingRead<'_> {
    pub(in crate::account_service) fn destination(&self) -> (&str, &ReadScope) {
        (&self.selection.env.binding, &self.scope)
    }

    /// Consume once after authenticating the service and reloading both registry and trust.
    /// An empty snapshot must also match the signed envelope.
    pub(in crate::account_service) fn finish(
        self,
        current: &Catalog,
        current_trust: &AdminTrust,
        reply: &ReadScope,
        snapshot: &DirectorySnapshot,
        now: u64,
        locale: DirectoryLocale,
    ) -> Result<String, &'static str> {
        self.validate(current, current_trust, reply, now)?;
        let read = &self.selection;
        if snapshot.policy_generation() == 0 || !snapshot.belongs_to(&read.env.id) {
            return Err(UNAVAILABLE);
        }
        Ok(view::detail(read.env, read.role, snapshot, locale))
    }

    fn validate(
        &self,
        current: &Catalog,
        current_trust: &AdminTrust,
        reply: &ReadScope,
        now: u64,
    ) -> Result<(), &'static str> {
        if self.scope != *reply
            || now >= self.scope.expires_at_unix
            || !self.selection.still_authorized(current, current_trust, now)
        {
            return Err(UNAVAILABLE);
        }
        Ok(())
    }
}
