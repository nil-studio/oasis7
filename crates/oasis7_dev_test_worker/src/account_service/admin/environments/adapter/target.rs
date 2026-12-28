//! One authority and replay fence for private directory reads and administration.
use super::{
    DirectorySnapshot, Fence, INVALID, OP_REPLY, Outcome, REPLY, REQUEST, Read, Reply, TARGET,
    UNAVAILABLE, bounded, now, open, open_operation, parse_bounded_json, required, service_key,
    sign,
};
use crate::{
    account_service::{
        admin::environments::write::target::Target,
        config::{Config, https_origin},
        managed::{self, Managed},
        state::State,
    },
    store,
};
use serde::Deserialize;
use wasm_bindgen::JsValue;
use worker::{Env, Request};

#[path = "operations.rs"]
pub(super) mod operations;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reader {
    gateway: String,
    issuer: String,
    revision: u64,
    environment: String,
    service_id: String,
    service_key_sha256: String,
    lifecycle_version: u64,
    subjects: Vec<String>,
    // Existing read-only sites do not implicitly acquire additional capabilities.
    #[serde(default)]
    maintainers: Vec<String>,
    #[serde(default)]
    exporters: Vec<String>,
    enabled: bool,
}

pub(in crate::account_service) async fn verify_directory(
    raw: &JsValue,
    env: &Env,
    service: &str,
    environment: &str,
    next_version: u64,
) -> Outcome<String> {
    let settings = required(env, "ACCOUNT_DIRECTORY_READER")?;
    let reader: Reader = parse_bounded_json(settings.as_bytes(), 8192).map_err(|_| INVALID)?;
    if !reader.enabled
        || reader.service_id != service
        || (!reader.environment.is_empty() && reader.environment != environment)
        || !https_origin(&reader.issuer)
        || !https_origin(&reader.gateway)
        || reader.revision == 0
        || reader.lifecycle_version == 0
        || reader.lifecycle_version > next_version
        || reader.subjects.is_empty()
        || reader.subjects.len() > 16
        || reader
            .subjects
            .iter()
            .any(|s| !bounded(s, 128) || s.trim() != s)
    {
        return Err(INVALID);
    }
    Fence::new(TARGET, reader.revision, &[&settings])?.guard(raw, env, None)?;
    let material = service_key(env, "ACCOUNT_DIRECTORY_KEY", &reader.service_key_sha256).await?;
    managed::control::separate_directory_key(env, &reader.service_key_sha256, &material)?;
    Ok(material)
}

impl Reader {
    fn allows(&self, command: &Read, ts: u64) -> bool {
        let s = &command.scope;
        self.enabled
            && self.gateway == command.gateway
            && self.issuer == s.issuer
            && https_origin(&self.gateway)
            && https_origin(&self.issuer)
            && self.revision == s.revision
            && self.revision > 0
            && self.environment == s.environment
            && self.service_id == s.service_id
            && self.lifecycle_version > 0
            && self.lifecycle_version == s.lifecycle_version
            && self.subjects.len() <= 16
            && self.subjects.contains(&s.subject)
            && bounded(&s.subject, 128)
            && s.subject.trim() == s.subject
            && s.request_id != [0; 16]
            && ts < s.expires_at_unix
            && s.expires_at_unix <= ts.saturating_add(30)
    }

    fn target<'a>(&'a self, config: &'a Config) -> Target<'a> {
        Target {
            config,
            environment: &self.environment,
            revision: self.revision,
            lifecycle_version: self.lifecycle_version,
            issuer: &self.issuer,
            maintainers: &self.maintainers,
            enabled: self.enabled,
        }
    }
}

struct Site<'a> {
    raw: &'a JsValue,
    env: &'a Env,
    reader: Reader,
    settings: String,
    fence: Fence,
    policy: String,
    config: Config,
    request: Read,
}

impl Site<'_> {
    /// Re-read local authority after async work. Do not reserve a second nonce
    /// for the same command. The ledger CAS is checked again inside the transaction.
    fn recheck(&self, ledger: &Ledger) -> Outcome<()> {
        self.fence.guard(self.raw, self.env, None)?;
        let (policy, environment) = managed::control::inputs(self.raw, self.env)?;
        if !self.reader.allows(&self.request, now())
            || required(self.env, "ACCOUNT_DIRECTORY_READER")? != self.settings
            || policy != self.policy
            || environment.as_ref() != Some(&self.reader.environment)
        {
            return Err(UNAVAILABLE);
        }
        match &ledger.managed {
            Some(m) => {
                m.recheck(self.raw, self.env)?;
                if m.view()?.1 != self.request.scope.lifecycle_version {
                    return Err(UNAVAILABLE);
                }
            }
            None if initialized_ledger(self.raw)? != ledger.baseline => return Err(UNAVAILABLE),
            None => {}
        }
        Ok(())
    }
}

// The legacy site can bootstrap its own store. A private caller must never
// repair an incomplete ledger by causing commitRecord to recreate the marker.
fn initialized_ledger(raw: &JsValue) -> Outcome<String> {
    managed::legacy_guard(raw)?;
    if store::load(raw, "__policy_initialized").map_err(|_| UNAVAILABLE)? != "1" {
        return Err(UNAVAILABLE);
    }
    let baseline = store::load(raw, "policy-meta").map_err(|_| UNAVAILABLE)?;
    if baseline.is_empty() {
        return Err(UNAVAILABLE);
    }
    Ok(baseline)
}

struct Ledger {
    state: State,
    baseline: String,
    managed: Option<Managed>,
}

impl Ledger {
    fn load(site: &Site<'_>, managed: Option<Managed>) -> Outcome<(Self, DirectorySnapshot)> {
        if let Some(m) = managed {
            let (state, version) = m.view()?;
            if version != site.request.scope.lifecycle_version {
                return Err(UNAVAILABLE);
            }
            let directory = state.directory_snapshot(&site.config);
            if !directory.belongs_to(&site.reader.environment) || !directory.valid_projection() {
                return Err(UNAVAILABLE);
            }
            return Ok((
                Self {
                    state: state.clone(),
                    baseline: String::new(),
                    managed: Some(m),
                },
                directory,
            ));
        }
        // A missing ledger or an unapplied policy is not a bootstrap request.
        let baseline = initialized_ledger(site.raw)?;
        let mut state = State::load(&baseline)?;
        if state.platform_generation() != site.config.generation
            || state.service_id_for(&site.config) != site.reader.service_id
        {
            return Err(UNAVAILABLE);
        }
        state.reconcile(
            &site.config,
            blake3::hash(site.policy.as_bytes()).to_hex().as_ref(),
        )?;
        let directory = state.directory_snapshot(&site.config);
        if !directory.belongs_to(&site.reader.environment) || !directory.valid_projection() {
            return Err(UNAVAILABLE);
        }
        Ok((
            Self {
                state,
                baseline,
                managed: None,
            },
            directory,
        ))
    }
}

pub(super) async fn handle(
    raw: &JsValue,
    env: &Env,
    req: &Request,
    operation: bool,
) -> Outcome<String> {
    let settings = required(env, "ACCOUNT_DIRECTORY_READER")?;
    let mut reader: Reader = parse_bounded_json(settings.as_bytes(), 8192).map_err(|_| INVALID)?;
    let fence = Fence::new(TARGET, reader.revision, &[&settings])?;
    // Record a trusted policy advance even if its key is not yet available.
    // Otherwise rolling back the deployment would reinstate revoked readers.
    fence.guard(raw, env, None)?;
    // The directory transport has its own pinned key and issuer. The slot
    // key belongs to the independent platform control service and cannot
    // authorize directory requests or substitute for ACCOUNT_DIRECTORY_KEY.
    let material = service_key(env, "ACCOUNT_DIRECTORY_KEY", &reader.service_key_sha256).await?;
    managed::control::separate_directory_key(env, &reader.service_key_sha256, &material)?;
    let limit = if operation { 65657 } else { 4096 };
    let wire = crate::platform::bounded(req.inner(), limit, js_sys::Date::now() + 5000.0)
        .await
        .map_err(|_| UNAVAILABLE)?
        .as_string()
        .ok_or(UNAVAILABLE)?;
    let (request, command) = if operation {
        let payload = open_operation(&material, &wire)
            .await
            .map_err(|_| UNAVAILABLE)?;
        let call: operations::Call =
            parse_bounded_json(payload.as_bytes(), 32768).map_err(|_| UNAVAILABLE)?;
        (call.request, Some(call.operation))
    } else {
        let payload = open(&material, REQUEST, &wire)
            .await
            .map_err(|_| UNAVAILABLE)?;
        let read: Read = parse_bounded_json(payload.as_bytes(), 4096).map_err(|_| UNAVAILABLE)?;
        (read, None)
    };
    let (policy, environment) = managed::control::inputs(raw, env)?;
    let environment = environment.ok_or(UNAVAILABLE)?;
    let managed = managed::configured(env)?
        .map(|data| Managed::load(raw, env, data, &policy))
        .transpose()?;
    if let Some(m) = &managed {
        let version = m.view()?.1;
        // The static ceiling can require a newer version, never reactivate
        // an old request. Signed scopes must match the durable version exactly.
        if reader.lifecycle_version == 0 || version < reader.lifecycle_version {
            return Err(UNAVAILABLE);
        }
        reader.lifecycle_version = version;
        if reader.environment.is_empty() {
            reader.environment = environment.clone();
        }
    }
    if !reader.allows(&request, now()) {
        return Err(UNAVAILABLE);
    }
    let config = managed::policy(&policy, managed.is_some())?;
    if State::resolve_environment(&config, Some(&environment))? != Some(reader.environment.as_str())
        || config.service_id != reader.service_id
        || config.expires_at_unix < request.scope.expires_at_unix
    {
        return Err(UNAVAILABLE);
    }
    let site = Site {
        raw,
        env,
        reader,
        settings,
        fence,
        policy,
        config,
        request,
    };
    let (mut ledger, directory) = Ledger::load(&site, managed)?;
    site.fence.guard(raw, env, Some(&site.request.scope))?;
    let (domain, result) = match command {
        Some(operation) => (OP_REPLY, operation.run(&site, &mut ledger).await?),
        None => (
            REPLY,
            serde_json::to_string(&Reply {
                request: site.request.clone(),
                directory,
            })
            .map_err(|_| UNAVAILABLE)?,
        ),
    };
    if result.len() > 131072 - 65 {
        return Err(UNAVAILABLE);
    }
    let wire = sign(&material, domain, &result)
        .await
        .map_err(|_| UNAVAILABLE)?;
    site.recheck(&ledger)?;
    Ok(wire)
}
