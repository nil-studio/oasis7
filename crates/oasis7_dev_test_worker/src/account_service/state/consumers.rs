//! Private site-local retirement history. No bearer, lookup value or token
//! fingerprint is ever part of a platform receipt or a directory export.
//! The adapter owns the transaction: bind the checked site, account state and
//! history to one current checkpoint, and commit them together or not at all.
use super::{Config, CredentialSource, Request, State, key, legacy};
use crate::account_service::{
    admin::environments::lifecycle::{
        Action, Checkpoint, Outcome,
        site::{Effect, Proposal, Site},
    },
    config::Credential,
    dynamic::{AdminCommand, AdminMutationOutcome, AdminMutationRequest},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use subtle::ConstantTimeEq;

#[cfg(test)]
mod tests;

const UNKNOWN: &str = "account_state_unknown";
const DENIED: &str = "unauthorized";
const CAPACITY: &str = "state_capacity_exhausted";
const MAX_HISTORY: usize = 131072;
// Leave room for a replacement stop record at the maximum ledger sizes:
// 128 escaped 128-byte grant IDs, 64 session keys, 128 fixed usage keys,
// their counters and format overhead. Never make stop compete with issue.
const STOP_RESERVE: usize = 56 * 1024;
type Result<T> = std::result::Result<T, &'static str>;

/// Supplied only by the trusted deployment. The credential's independent
/// bearer version is never inferred from a grant, an account or a client.
pub(in crate::account_service) struct Deployment<'a> {
    pub policy: &'a str,
    pub versions: &'a BTreeMap<String, u64>,
    pub secret: &'a dyn Fn(&str) -> Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Issue {
    caller: String,
    version: u64,
    fingerprint: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Batch {
    lifecycle: u64,
    issued: Vec<Issue>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct History {
    format: u32,
    batches: Vec<Batch>,
    retirement: Option<Retirement>,
    // Only the last committed metadata is needed to reconstruct a bound
    // policy. Uncommitted deployment changes must never obstruct restore.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    publication: Option<Publication>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::account_service) struct Publication {
    pub issuer_key_sha256: String,
    pub generation: u64,
    pub credentials: Vec<Credential>,
    pub versions: BTreeMap<String, u64>,
}

/// The account ledger retains all grant high-water marks and sessions.
/// Capture their identities at the last stop. A subsequent issue must not
/// turn a pre-stop account component into a valid new checkpoint.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Retirement {
    lifecycle: u64,
    grants: BTreeMap<String, u64>,
    sessions: BTreeSet<String>,
    usage_floor: BTreeMap<String, u64>,
    max_calls: u64,
    expires: u64,
}

impl Retirement {
    fn capture(lifecycle: u64, state: &State) -> Self {
        Self {
            lifecycle,
            grants: state
                .grants
                .iter()
                .map(|(id, h)| (id.clone(), h.version))
                .collect(),
            sessions: state.sessions.keys().cloned().collect(),
            usage_floor: state.usage.clone(),
            max_calls: state.max_calls,
            expires: state.expires,
        }
    }

    fn check(&self, version: u64, state: &State) -> Result<()> {
        if self.lifecycle != version - version % 2
            || state.max_calls > self.max_calls
            || state.expires > self.expires
            || self.grants.iter().any(|(id, v)| {
                !state
                    .grants
                    .get(id)
                    .is_some_and(|h| !h.active && h.version == *v)
            })
            || self
                .sessions
                .iter()
                .any(|id| !state.sessions.get(id).is_some_and(|s| s.closed))
            || self
                .usage_floor
                .iter()
                .any(|(id, used)| *used == 0 || state.usage.get(id).is_none_or(|n| n < used))
        {
            return Err(UNKNOWN);
        }
        Ok(())
    }
}

/// Only one issue batch per enabled lifecycle. Earlier batches are permanently
/// retired by advancing the site version. Never evict a retired fingerprint.
#[derive(Clone)]
pub(in crate::account_service) struct Book {
    site_head: Checkpoint,
    history: History,
    state: State,
}

pub(in crate::account_service) struct Call<'a> {
    pub token: &'a str,
    pub request: &'a Request,
    pub now: u64,
    pub nonce: &'a str,
}

pub(in crate::account_service) struct Snapshot {
    pub history: Vec<u8>,
    pub accounts: String,
    pub head: Checkpoint,
}

fn site_head(site: &Site) -> Result<Checkpoint> {
    site.snapshot().map(|(_, head)| head).map_err(|_| UNKNOWN)
}

fn confirmed(site: &Site) -> Result<(u64, u64, bool)> {
    match site.latest().outcome {
        Outcome::Confirmed {
            version,
            at_unix,
            enabled,
        } => Ok((version, at_unix, enabled)),
        _ => Err(UNKNOWN),
    }
}

fn fingerprint(secret: &str) -> Result<String> {
    if !key(secret) {
        return Err(DENIED);
    }
    // Fixed domain across callers, secret names, key rotations and epochs.
    // Only random 256-bit bearer material is accepted by the account service.
    let mut hash = blake3::Hasher::new_derive_key("oasis7 account consumer bearer v1");
    hash.update(secret.as_bytes());
    Ok(hash.finalize().to_hex().to_string())
}

impl History {
    fn current(&self, version: u64) -> Option<&Batch> {
        self.batches
            .last()
            .filter(|batch| batch.lifecycle == version)
    }

    fn check(&self, version: u64) -> Result<()> {
        let mut prior = 0;
        let mut latest = BTreeMap::new();
        let mut seen = BTreeSet::new();
        if self.format != 1 {
            return Err(UNKNOWN);
        }
        for batch in &self.batches {
            if batch.lifecycle <= prior
                || batch.lifecycle > version
                || batch.lifecycle % 2 == 0
                || !(1..=16).contains(&batch.issued.len())
            {
                return Err(UNKNOWN);
            }
            let mut callers = BTreeSet::new();
            for i in &batch.issued {
                let previous = latest.insert(&i.caller, i.version);
                if !super::bounded(&i.caller, 128)
                    || !callers.insert(&i.caller)
                    || !key(&i.fingerprint)
                    || !seen.insert(&i.fingerprint)
                    || i.version <= previous.unwrap_or_default()
                    // A renamed caller would also create a new budget key.
                    || (prior != 0 && previous.is_none())
                {
                    return Err(UNKNOWN);
                }
            }
            prior = batch.lifecycle;
        }
        Ok(())
    }
}

impl Book {
    /// Only for the empty account component of the first binding transaction.
    /// Existing sites require a separate, verified migration and cannot use this.
    pub(in crate::account_service) fn initialize(p: &Proposal, policy: &str) -> Result<Self> {
        let Effect::Initialize(init) = &p.effect else {
            return Err(UNKNOWN);
        };
        let config = Config::site_policy(policy)?;
        let intent = &p.next.first().intent;
        if p.baseline.is_some()
            || confirmed(&p.next)?.0 != 1
            || init.initialization_receipt.record != *p.next.first()
            || config.generation != init.platform_generation
            || config.environment.as_ref() != Some(&intent.command.environment)
            || config.origin != intent.slot.origin
            || config.service_id != intent.service_id
            || config.expires_at_unix <= confirmed(&p.next)?.1
        {
            return Err(UNKNOWN);
        }
        let state = State {
            version: 3,
            generation: init.directory.policy_generation(),
            service_id: config.service_id,
            max_calls: config.max_calls,
            expires: config.expires_at_unix,
            policy_digest: blake3::hash(policy.as_bytes()).to_hex().to_string(),
            dynamic: Some(super::DynamicDirectory {
                platform_generation: init.platform_generation,
                migration_receipt: None,
                initialization_receipt: Some(init.initialization_receipt.clone()),
                next_audit_seq: init.next_audit_seq,
                accounts: BTreeMap::new(),
                grants: Vec::new(),
                audit: Vec::new(),
            }),
            ..State::default()
        };
        let book = Self {
            site_head: site_head(&p.next)?,
            history: History {
                format: 1,
                batches: vec![],
                retirement: None,
                publication: None,
            },
            state,
        };
        book.snapshot(&p.next)?;
        Ok(book)
    }

    fn check(&self, site: &Site) -> Result<()> {
        let (version, _, enabled) = confirmed(site)?;
        let (max, expiry) = site.original_limits().map_err(|_| UNKNOWN)?;
        let s = &self.state;
        let dir = s.dynamic.as_ref().ok_or(UNKNOWN)?;
        let intent = &site.latest().intent;
        if site_head(site)? != self.site_head
            || s.version != 3
            || dir
                .initialization_receipt
                .as_ref()
                .is_none_or(|r| &r.record != site.first())
            || s.service_id != intent.service_id
            || s.retired.contains(&s.service_id)
            || s.max_calls > max
            || s.expires > expiry
            || dir
                .accounts
                .values()
                .any(|a| a.environment != intent.command.environment)
        {
            return Err(UNKNOWN);
        }
        self.history.check(version)?;
        legacy::verify_usage(s)?;
        match (&self.history.retirement, version) {
            (None, 1) => {}
            (Some(stop), 2..) => stop.check(version, s)?,
            _ => return Err(UNKNOWN),
        }
        let meters: BTreeSet<_> = self
            .history
            .batches
            .first()
            .into_iter()
            .flat_map(|first| &first.issued)
            .map(|i| State::usage_key_for(&s.service_id, &i.caller))
            .collect();
        if s.usage.keys().any(|k| !meters.contains(k)) {
            return Err(UNKNOWN);
        }
        let batch = self.history.current(version);
        if (!enabled || batch.is_none())
            && (batch.is_some()
                || s.grants.values().any(|h| h.active)
                || dir.grants.iter().any(|g| g.enabled)
                || s.sessions.values().any(|session| !session.closed))
        {
            return Err(UNKNOWN);
        }
        if self.history.batches.is_empty() && (!s.usage.is_empty() || !s.grants.is_empty()) {
            return Err(UNKNOWN);
        }
        Ok(())
    }

    /// Trusted head must come from outside the candidate snapshot. The fixed
    /// size hashes bind all three components without ambiguous concatenation.
    pub(in crate::account_service) fn load(
        site: &Site,
        history: &[u8],
        accounts: &str,
        trusted: &Checkpoint,
    ) -> Result<Self> {
        if history.len() > MAX_HISTORY || accounts.is_empty() || accounts.len() > 65536 {
            return Err(UNKNOWN);
        }
        let book = Self {
            site_head: site_head(site)?,
            history: oasis7_agent_api::game::parse_bounded_json(history, MAX_HISTORY)
                .map_err(|_| UNKNOWN)?,
            state: State::decode(accounts, true)?,
        };
        let actual = book.snapshot(site)?;
        if actual.head != *trusted || history != actual.history || accounts != actual.accounts {
            return Err(UNKNOWN);
        }
        Ok(book)
    }

    pub(in crate::account_service) fn snapshot(&self, site: &Site) -> Result<Snapshot> {
        self.check(site)?;
        let history = serde_json::to_vec(&self.history).map_err(|_| UNKNOWN)?;
        let accounts = self.state.encode_checked(CAPACITY)?;
        // "false" is one byte longer than "true" for each enabled grant
        // and its high-water mark. Leave room for stop even at capacity.
        let active = self.state.grants.values().filter(|h| h.active).count();
        if history.len() > MAX_HISTORY
            || serde_json::to_vec(&self.history.batches)
                .map_err(|_| UNKNOWN)?
                .len()
                + serde_json::to_vec(&self.history.publication)
                    .map_err(|_| UNKNOWN)?
                    .len()
                > MAX_HISTORY - STOP_RESERVE
            || accounts.len() + 2 * active > 65536
        {
            return Err(CAPACITY);
        }
        let mut hash = blake3::Hasher::new_derive_key("oasis7 site account checkpoint v1");
        hash.update(&self.site_head.0);
        hash.update(blake3::hash(&history).as_bytes());
        hash.update(blake3::hash(accounts.as_bytes()).as_bytes());
        let head = Checkpoint(*hash.finalize().as_bytes());
        Ok(Snapshot {
            history,
            accounts,
            head,
        })
    }

    /// Requires no consumer secrets, unexpired credential or remaining calls.
    /// Restore advances the site only. No old batch is current in that epoch.
    pub(in crate::account_service) fn transition(&self, site: &Site, p: &Proposal) -> Result<Self> {
        self.check(site)?;
        if p.baseline.as_ref() != Some(&self.site_head) || !p.next.extends(site) {
            return Err(UNKNOWN);
        }
        let mut next = self.clone();
        next.site_head = site_head(&p.next)?;
        let (version, at, _) = confirmed(&p.next)?;
        match (&p.effect, &p.next.latest().intent.command.action) {
            (Effect::RetireConsumers, Action::Stop {}) => {
                let s = &mut next.state;
                next.history.retirement = Some(Retirement::capture(version, s));
                for h in s.grants.values_mut() {
                    h.active = false;
                }
                for g in &mut s.dynamic.as_mut().ok_or(UNKNOWN)?.grants {
                    g.enabled = false;
                }
                for session in s.sessions.values_mut() {
                    session.closed = true;
                }
            }
            (Effect::RestoreManagement, Action::Restore {}) if at < next.state.expires => {}
            _ => return Err(DENIED),
        }
        next.snapshot(&p.next)?;
        Ok(next)
    }

    fn active(&self, site: &Site, now: u64) -> Result<u64> {
        self.check(site)?;
        let (version, at, enabled) = confirmed(site)?;
        if !enabled || now < at || now >= self.state.expires {
            return Err(DENIED);
        }
        Ok(version)
    }

    fn policy(&self, site: &Site, raw: &str) -> Result<Config> {
        let config = Config::site_policy(raw)?;
        let intent = &site.latest().intent;
        if config.service_id != self.state.service_id
            || config.environment.as_ref() != Some(&intent.command.environment)
            || config.origin != intent.slot.origin
            || !config.grants.is_empty()
            || !config.accounts.is_empty()
            || config.max_calls > self.state.max_calls
            || config.expires_at_unix > self.state.expires
        {
            return Err(DENIED);
        }
        Ok(config)
    }

    pub(in crate::account_service) fn publication(&self) -> Option<&Publication> {
        self.history.publication.as_ref()
    }

    pub(in crate::account_service) fn publish(
        &self,
        site: &Site,
        deployment: &Deployment<'_>,
        publication: Publication,
        now: u64,
    ) -> Result<Self> {
        let config = self.policy(site, deployment.policy)?;
        if publication.generation <= self.state.platform_generation()
            || publication.generation != config.generation
            || publication.credentials != config.credentials
            || &publication.versions != deployment.versions
        {
            return Err(DENIED);
        }
        let mut next = self.issue(site, deployment, now)?;
        next.history.publication = Some(publication);
        next.snapshot(site)?;
        Ok(next)
    }

    /// Explicit operator action, never automatic enrollment on a data-plane call.
    /// A new batch may cover a subset of the original callers. It may not
    /// introduce a fresh metering identity or reuse any earlier bearer.
    fn batch(deployment: &Deployment<'_>, config: &Config, now: u64) -> Result<Vec<Issue>> {
        if config.credentials.is_empty()
            || config.credentials.len() != deployment.versions.len()
            || now >= config.expires_at_unix
        {
            return Err(DENIED);
        }
        let mut issued = vec![];
        for c in &config.credentials {
            if c.revoked || now >= c.expires_at_unix {
                return Err(DENIED);
            }
            let value = (deployment.secret)(&c.token_secret).ok_or(DENIED)?;
            issued.push(Issue {
                caller: c.caller_id.clone(),
                version: *deployment.versions.get(&c.caller_id).ok_or(DENIED)?,
                fingerprint: fingerprint(&value)?,
            });
        }
        Ok(issued)
    }

    // Verify the deployed values as well as caller/version metadata. A lookup
    // does not issue a batch, authenticate a consumer, or consume its budget.
    pub(in crate::account_service) fn verify_issue(
        &self,
        site: &Site,
        deployment: &Deployment<'_>,
        now: u64,
    ) -> Result<()> {
        let version = self.active(site, now)?;
        let current = self.history.current(version).ok_or(DENIED)?;
        let config = self.current_policy(site, deployment.policy)?;
        let expected = Self::batch(deployment, &config, now)?;
        if current.issued.len() != expected.len()
            || current.issued.iter().zip(expected).any(|(a, b)| {
                a.caller != b.caller
                    || a.version != b.version
                    || !bool::from(a.fingerprint.as_bytes().ct_eq(b.fingerprint.as_bytes()))
            })
        {
            return Err(DENIED);
        }
        Ok(())
    }

    pub(in crate::account_service) fn issue(
        &self,
        site: &Site,
        deployment: &Deployment<'_>,
        now: u64,
    ) -> Result<Self> {
        let version = self.active(site, now)?;
        let config = self.policy(site, deployment.policy)?;
        if self.history.current(version).is_some() {
            return Err(DENIED);
        }
        let issued = Self::batch(deployment, &config, now)?;
        let mut next = self.clone();
        next.history.batches.push(Batch {
            lifecycle: version,
            issued,
        });
        next.history.check(version).map_err(|_| DENIED)?;
        let digest = blake3::hash(deployment.policy.as_bytes()).to_hex();
        next.state.reconcile(&config, digest.as_str())?;
        legacy::verify_grants(&next.state, &config)?;
        next.snapshot(site)?;
        Ok(next)
    }

    fn current_policy(&self, site: &Site, raw: &str) -> Result<Config> {
        let config = self.policy(site, raw)?;
        if self.state.policy_digest != blake3::hash(raw.as_bytes()).to_hex().as_str()
            || config.generation != self.state.platform_generation()
            || config.max_calls != self.state.max_calls
            || config.expires_at_unix != self.state.expires
        {
            return Err(DENIED);
        }
        legacy::verify_grants(&self.state, &config)?;
        Ok(config)
    }

    /// The adapter checks administrator authority and the expected site
    /// version separately. Reuse the existing directory command authority.
    pub(in crate::account_service) fn administer(
        &mut self,
        site: &Site,
        policy: &str,
        actor: &str,
        req: &AdminMutationRequest,
        now: u64,
        ready: impl Fn(&CredentialSource, u64, &str) -> bool,
    ) -> Result<AdminMutationOutcome> {
        let version = self.active(site, now)?;
        let config = self.current_policy(site, policy)?;
        if matches!(req.command, AdminCommand::UpsertGrant { enabled: true, .. })
            && self.history.current(version).is_none()
        {
            return Err("grant_unavailable");
        }
        let mut next = self.clone();
        let result = next.state.apply_admin(
            &config,
            config.environment.as_deref(),
            actor,
            req,
            now,
            ready,
        )?;
        next.snapshot(site)?;
        *self = next;
        Ok(result)
    }

    pub(in crate::account_service) fn view(
        &self,
        site: &Site,
        policy: &str,
        now: u64,
    ) -> Result<(&State, u64)> {
        let version = self.active(site, now)?;
        self.current_policy(site, policy)?;
        Ok((&self.state, version))
    }

    pub(in crate::account_service) fn authorize(
        &self,
        site: &Site,
        deployment: &Deployment<'_>,
        token: &str,
        now: u64,
    ) -> Result<(Config, String)> {
        let version = self.active(site, now)?;
        let batch = self.history.current(version).ok_or(DENIED)?;
        let config = self.current_policy(site, deployment.policy)?;
        let caller = config.authenticate(token, now, deployment.secret)?;
        let issue = batch
            .issued
            .iter()
            .find(|i| i.caller == caller)
            .ok_or(DENIED)?;
        if deployment.versions.get(caller) != Some(&issue.version)
            || !bool::from(
                issue
                    .fingerprint
                    .as_bytes()
                    .ct_eq(fingerprint(token)?.as_bytes()),
            )
        {
            return Err(DENIED);
        }
        let dir = self.state.dynamic.as_ref().ok_or(UNKNOWN)?;
        if !dir.grants.iter().any(|g| {
            self.state
                .resolve_grant(&config, caller, &g.grant_ref, now)
                .is_ok()
        }) {
            return Err(DENIED);
        }
        let caller = caller.to_owned();
        Ok((config, caller))
    }

    /// Run again at commit after any asynchronous credential preparation.
    /// Authenticate the actual presented bearer, with no caller-ID shortcut.
    pub(in crate::account_service) fn dispatch(
        &mut self,
        site: &Site,
        deployment: &Deployment<'_>,
        call: Call<'_>,
        material: impl Fn(&CredentialSource, u64, &str) -> bool,
    ) -> Result<Value> {
        let Call {
            token,
            request: req,
            now,
            nonce,
        } = call;
        let (config, caller) = self.authorize(site, deployment, token, now)?;
        let mut next = self.clone();
        let result = next
            .state
            .dispatch_with_credential(&config, &caller, req, now, nonce, material)?;
        next.snapshot(site)?;
        *self = next;
        Ok(result)
    }
}
