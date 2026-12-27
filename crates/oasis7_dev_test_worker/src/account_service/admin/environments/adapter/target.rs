//! The site validates the signed read against its own ceiling and authoritative ledger.
use super::{
    Fence, INVALID, Outcome, REPLY, REQUEST, Read, Reply, TARGET, UNAVAILABLE, bounded, now, open,
    parse_bounded_json, required, service_key, sign,
};
use crate::{
    account_service::{
        config::{Config, https_origin},
        state::State,
    },
    store,
};
use serde::Deserialize;
use wasm_bindgen::JsValue;
use worker::{Env, Request};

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
    enabled: bool,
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
            && s.request_id != [0; 16]
            && ts < s.expires_at_unix
            && s.expires_at_unix <= ts.saturating_add(30)
    }
}

pub(super) async fn read(raw: &JsValue, env: &Env, req: &Request) -> Outcome<String> {
    let settings = required(env, "ACCOUNT_DIRECTORY_READER")?;
    let reader: Reader = parse_bounded_json(settings.as_bytes(), 8192).map_err(|_| INVALID)?;
    let fence = Fence::new(TARGET, reader.revision, &[&settings])?;
    fence.guard(raw, env, None)?;
    let material = service_key(env, "ACCOUNT_DIRECTORY_KEY", &reader.service_key_sha256).await?;
    let wire = crate::platform::bounded(req.inner(), 4096, js_sys::Date::now() + 5000.0)
        .await
        .map_err(|_| UNAVAILABLE)?
        .as_string()
        .ok_or(UNAVAILABLE)?;
    let body = open(&material, REQUEST, &wire)
        .await
        .map_err(|_| UNAVAILABLE)?;
    let request: Read = parse_bounded_json(body.as_bytes(), 4096).map_err(|_| UNAVAILABLE)?;
    if !reader.allows(&request, now()) {
        return Err(UNAVAILABLE);
    }
    let policy = required(env, "ACCOUNT_SERVICE_POLICY")?;
    let config = Config::parse(&policy)?;
    let site = required(env, "ACCOUNT_SERVICE_ENVIRONMENT")?;
    if State::resolve_environment(&config, Some(&site))? != Some(reader.environment.as_str())
        || config.service_id != reader.service_id
        || config.expires_at_unix < request.scope.expires_at_unix
    {
        return Err(UNAVAILABLE);
    }

    // Never initialize, migrate or advance the account ledger as a side effect of a read.
    let previous = store::load(raw, "policy-meta").map_err(|_| UNAVAILABLE)?;
    let mut state = State::load(&previous)?;
    if state.platform_generation() != config.generation {
        return Err(UNAVAILABLE);
    }
    state.reconcile(&config, blake3::hash(policy.as_bytes()).to_hex().as_ref())?;
    let directory = state.directory_snapshot(&config);
    if !directory.belongs_to(&site) || !directory.valid_projection() {
        return Err(UNAVAILABLE);
    }
    fence.guard(raw, env, Some(&request.scope))?;
    let expires = request.scope.expires_at_unix;
    let result = serde_json::to_string(&Reply { request, directory }).map_err(|_| UNAVAILABLE)?;
    if result.len() > 131072 - 65 {
        return Err(UNAVAILABLE);
    }
    let wire = sign(&material, REPLY, &result)
        .await
        .map_err(|_| UNAVAILABLE)?;
    fence.guard(raw, env, None)?;
    if now() >= expires || store::load(raw, "policy-meta").map_err(|_| UNAVAILABLE)? != previous {
        return Err(UNAVAILABLE);
    }
    Ok(wire)
}
