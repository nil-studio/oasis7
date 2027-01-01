use super::{
    config::{Config, key as hex_key},
    dynamic::CredentialSource,
    managed::{self, Managed},
    state::consumers::Call,
    state::{Request as AccountRequest, State},
};
use crate::{protocol, store};
use serde_json::{Value, json};
use wasm_bindgen::prelude::*;
use worker::{Env, Method, Request, Response};

pub(super) mod js_admin {
    use wasm_bindgen::prelude::*;
    #[wasm_bindgen(module = "/platform/account_admin.mjs")]
    extern "C" {
        #[wasm_bindgen(js_name = verifyAccessJws)]
        pub async fn verify_jws(jwk_json: &str, input: &[u8], sig: &[u8]) -> JsValue;
        #[wasm_bindgen(catch, js_name = sealAccountCredential)]
        pub async fn seal_cred(kek: &str, aad: &str, raw: &str) -> Result<String, JsValue>;
        #[wasm_bindgen(js_name = verifyAccountCredential)]
        pub async fn verify_cred(state: &JsValue, kek: &str, key: &str, aad: &str) -> JsValue;
        #[wasm_bindgen(js_name = unsealAccountCredential)]
        pub async fn unseal_cred(state: &JsValue, kek: &str, key: &str, aad: &str) -> JsValue;
    }
}

pub(super) fn now() -> u64 {
    (js_sys::Date::now() / 1000.0) as u64
}
pub(super) fn secret(env: &Env, name: &str) -> Option<String> {
    env.secret(name).ok().map(|v| v.to_string())
}
pub(super) fn kek_hex(env: &Env, config: &Config) -> Option<String> {
    secret(
        env,
        config.admin.as_ref()?.credential_kek_secret.as_deref()?,
    )
    .filter(|k| hex_key(k))
}

pub async fn handle(raw: &JsValue, env: &Env, request: Request) -> Result<Response, &'static str> {
    let (policy, control_env) = managed::control::inputs(raw, env)?;
    let settings = managed::configured(env)?;
    let config = managed::policy(&policy, settings.is_some())?;
    let url = request.url().map_err(|_| "request_denied")?;
    if url.path().starts_with("/accounts/admin") {
        // Bound sites have exactly one management transport. Never forward a
        // direct form, export, receipt or browser credential to the gateway.
        if settings.is_some() {
            return Err("admin_forbidden");
        }
        managed::legacy_guard(raw)?;
        return super::admin_http::handle(raw, env, &policy, &config, &url, request).await;
    }
    if url.path().starts_with("/accounts/tester/") {
        return super::tester_http::handle(
            raw,
            env,
            &policy,
            &config,
            settings,
            control_env,
            &url,
            request,
        )
        .await;
    }
    if url.origin().ascii_serialization() != config.origin
        || url.path() != "/accounts/mcp"
        || url.query().is_some()
        || request.method() != Method::Post
    {
        return Err("request_denied");
    }
    if request
        .headers()
        .get("Origin")
        .map_err(|_| "request_denied")?
        .is_some_and(|v| v != config.origin)
    {
        return Err("origin_denied");
    }
    if request
        .headers()
        .get("Content-Type")
        .map_err(|_| "request_denied")?
        .is_none_or(|v| v.split(';').next() != Some("application/json"))
    {
        return Err("request_denied");
    }
    let auth = request
        .headers()
        .get("Authorization")
        .map_err(|_| "unauthorized")?
        .ok_or("unauthorized")?;
    let token = auth.strip_prefix("Bearer ").ok_or("unauthorized")?;
    let mut bound = settings
        .map(|data| Managed::load(raw, env, data, &policy))
        .transpose()?;
    let (mut state, baseline) = if let Some(m) = &mut bound {
        m.consumer(env, |book, site, d| book.authorize(site, d, token, now()))?;
        (m.view()?.0.clone(), String::new())
    } else {
        managed::legacy_guard(raw)?;
        // Adopt trusted legacy policy even when every caller has been revoked.
        let previous = store::load(raw, "policy-meta").map_err(|_| "account_state_unknown")?;
        let mut state = State::load(&previous)?;
        state.reconcile(&config, blake3::hash(policy.as_bytes()).to_hex().as_ref())?;
        let baseline = state.encode()?;
        if baseline != previous {
            store::commit(raw, "policy-meta", &previous, &baseline)
                .map_err(|_| "account_state_unknown")?;
        }
        config.authenticate(token, now(), |n| secret(env, n))?;
        (state, baseline)
    };
    let deadline = js_sys::Date::now() + 5000.0;
    let text = crate::platform::bounded(request.inner(), 16384, deadline)
        .await
        .map_err(|_| "request_bound_or_deadline")?
        .as_string()
        .ok_or("request_denied")?;
    let caller = if let Some(m) = &mut bound {
        m.recheck(raw, env)?;
        m.consumer(env, |book, site, d| book.authorize(site, d, token, now()))?
            .1
    } else {
        config
            .authenticate(token, now(), |n| secret(env, n))?
            .to_owned()
    };
    if js_sys::Date::now() >= deadline {
        return Err("request_bound_or_deadline");
    }
    let mut envelope: Value = oasis7_agent_api::game::parse_bounded_json(text.as_bytes(), 16384)
        .map_err(|_| "request_denied")?;
    if envelope["method"] == "tools/call" {
        if envelope["params"]["name"] != "account_service_call" {
            return Err("request_denied");
        }
        if envelope["params"]["arguments"]
            .as_object()
            .is_none_or(|args| {
                args.keys().any(|k| {
                    !["method", "grant_ref", "session_ref", "expires_at_unix"].contains(&k.as_str())
                })
            })
        {
            return Err("request_denied");
        }
        envelope["params"]["name"] = json!("dev_test_accounts_call");
    }
    let parsed = protocol::parse(&serde_json::to_string(&envelope).map_err(|_| "request_denied")?);
    let response = match parsed {
        protocol::Request::Metadata(Some(mut value)) => {
            if envelope["method"] == "initialize" && value.get("result").is_some() {
                value["result"]["serverInfo"] = json!({"name":"account-service","version":"1"});
            }
            if envelope["method"] == "tools/list" && value.get("result").is_some() {
                value["result"]["tools"] = json!([{"name":"account_service_call","description":"Select authorized accounts without exposing credentials.","inputSchema":{"type":"object","additionalProperties":false,"required":["method"],"properties":{"method":{"enum":["accounts","open","describe","close"]},"grant_ref":{"type":"string"},"session_ref":{"type":"string"},"expires_at_unix":{"type":"integer","minimum":0}}}}]);
            }
            Response::from_json(&value).map_err(|_| "response_unavailable")?
        }
        protocol::Request::Metadata(None) => Response::empty()
            .map_err(|_| "response_unavailable")?
            .with_status(202),
        protocol::Request::Business { id, body } => {
            let req = AccountRequest {
                method: body.method,
                grant_ref: body.grant_ref,
                session_ref: body.session_ref,
                expires_at_unix: body.expires_at_unix,
            };
            let (ts, mut ok_sealed) = (now(), None);
            if body.operation.is_none()
                && req.method == "open"
                && let Some(gref) = req.grant_ref.as_deref()
                && let Some((CredentialSource::SealedVault { record_id }, ver, acct)) =
                    state.open_credential_target(&config, &caller, gref, ts)
                && let Some(kek) = kek_hex(env, &config)
            {
                let rk = CredentialSource::sealed_record_key(&record_id);
                let sid = state.service_id_for(&config);
                let aad = CredentialSource::sealed_aad(sid, &acct, ver, &record_id);
                if js_admin::verify_cred(raw, &kek, &rk, &aad).await.as_bool() == Some(true) {
                    ok_sealed = Some((record_id, ver, acct));
                }
            }
            let result = if body.operation.is_some() {
                Err("invalid_arguments")
            } else {
                let nonce = crate::native::nonce()?;
                let material = |c: &CredentialSource, v: u64, a: &str| match c {
                    CredentialSource::WorkerSecret { secret_name } => {
                        secret(env, secret_name).is_some_and(|s| !s.is_empty() && s.len() <= 5120)
                    }
                    CredentialSource::SealedVault { record_id } => ok_sealed
                        .as_ref()
                        .is_some_and(|(id, pv, pa)| id == record_id && *pv == v && pa == a),
                };
                if let Some(m) = &mut bound {
                    m.recheck(raw, env)?;
                    m.consumer(env, |book, site, d| {
                        book.dispatch(
                            site,
                            d,
                            Call {
                                token,
                                request: &req,
                                now: now(),
                                nonce: &nonce,
                            },
                            material,
                        )
                    })
                } else {
                    state.dispatch_with_credential(&config, &caller, &req, ts, &nonce, material)
                }
            };
            let value = match result {
                Ok(v) => json!({"status":"ok","value":v}),
                Err(code) => json!({"status":"unavailable","code":code}),
            };
            Response::from_json(&protocol::business_reply(id, value))
                .map_err(|_| "response_unavailable")?
        }
    };
    if let Some(m) = &mut bound {
        m.commit(raw, env, None)?;
        return Ok(response);
    }
    let next = state.encode()?;
    if next != baseline {
        store::commit(raw, "policy-meta", &baseline, &next).map_err(|_| "account_state_unknown")?;
    }
    Ok(response)
}
