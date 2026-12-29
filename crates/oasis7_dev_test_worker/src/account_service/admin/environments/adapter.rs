//! Internal DO adapter. Public ingress never forwards the private prefix.
//! Service credentials are deployment secrets and are never part of the wire format.
use super::{
    AdminHttpContext, AdminTrust, Catalog, DirectoryLocale, DirectorySnapshot, INVALID, NOT_FOUND,
    Page, ReadScope, UNAUTHORIZED, UNAVAILABLE, bounded, parse_bounded_json,
};
use crate::account_service::{
    admin_http::{hdr, sec_resp, verified_signature},
    config::key,
    platform::{now, secret},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use wasm_bindgen::prelude::*;
use worker::{Env, Method, Request, Response};

mod manage;
mod registry;
pub(in crate::account_service) mod target;

const REQUEST: &str = "oasis7.accounts.directory.read.v1";
const REPLY: &str = "oasis7.accounts.directory.result.v1";
const GATEWAY: &str = "account-gateway-v1";
const TARGET: &str = "account-service-v1";
const RPC_URL: &str = "https://directory.invalid/_private/account-directory";
const OP_URL: &str = "https://directory.invalid/_private/account-operation";
const OP_REPLY: &str = "oasis7.accounts.operation.result.v1";
type Outcome<T> = Result<T, &'static str>;

#[wasm_bindgen(module = "/platform/environment_rpc.mjs")]
extern "C" {
    #[wasm_bindgen(catch, js_name = sealOperation)]
    async fn seal_operation(secret: &str, payload: &str) -> Result<String, JsValue>;
    #[wasm_bindgen(catch, js_name = openOperation)]
    async fn open_operation(secret: &str, wire: &str) -> Result<String, JsValue>;
    #[wasm_bindgen(catch, js_name = directoryKeyFingerprint)]
    async fn fingerprint(secret: &str) -> Result<String, JsValue>;
    #[wasm_bindgen(catch, js_name = signDirectory)]
    pub(in crate::account_service) async fn sign(
        secret: &str,
        domain: &str,
        body: &str,
    ) -> Result<String, JsValue>;
    #[wasm_bindgen(catch, js_name = openDirectory)]
    pub(in crate::account_service) async fn open(
        secret: &str,
        domain: &str,
        wire: &str,
    ) -> Result<String, JsValue>;
    #[wasm_bindgen(catch, js_name = readDirectory)]
    async fn rpc(
        env: &JsValue,
        binding: &str,
        wire: &str,
        operation: bool,
    ) -> Result<String, JsValue>;
    #[wasm_bindgen(catch, js_name = checkDirectoryFence)]
    fn check_fence(
        state: &JsValue,
        actor: &str,
        env: &JsValue,
        revision: &str,
        digest: &str,
        nonce: &str,
        expires: f64,
        now: f64,
    ) -> Result<(), JsValue>;
}

// With a fixed action and no user payload, authenticate the entire typed command.
// Scope names the Access issuer, original subject, receiving environment and service.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Read {
    gateway: String,
    scope: ReadScope,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    request: Read,
    directory: DirectorySnapshot,
}

fn required(env: &Env, name: &str) -> Outcome<String> {
    secret(env, name).filter(|s| !s.is_empty()).ok_or(INVALID)
}

pub(in crate::account_service) async fn service_key(
    env: &Env,
    name: &str,
    pin: &str,
) -> Outcome<String> {
    let material = required(env, name)?;
    if !key(&material)
        || material.bytes().all(|b| b == b'0')
        || fingerprint(&material).await.map_err(|_| INVALID)? != pin
    {
        return Err(INVALID);
    }
    Ok(material)
}

struct Fence {
    actor: &'static str,
    revision: u64,
    digest: String,
}

impl Fence {
    fn new(actor: &'static str, revision: u64, fields: &[&str]) -> Outcome<Self> {
        if revision == 0 {
            return Err(INVALID);
        }
        let mut hash = blake3::Hasher::new();
        for field in fields {
            hash.update(&(field.len() as u64).to_le_bytes());
            hash.update(field.as_bytes());
        }
        Ok(Self {
            actor,
            revision,
            digest: hash.finalize().to_hex().to_string(),
        })
    }

    fn guard(&self, raw: &JsValue, env: &Env, read: Option<&ReadScope>) -> Outcome<()> {
        let (nonce, expires) = match read {
            Some(scope) => (
                u128::from_be_bytes(scope.request_id).to_string(),
                scope.expires_at_unix,
            ),
            None => (String::new(), 0),
        };
        check_fence(
            raw,
            self.actor,
            env,
            &self.revision.to_string(),
            &self.digest,
            &nonce,
            expires as f64,
            now() as f64,
        )
        .map_err(|_| UNAVAILABLE)
    }
}

struct Gateway {
    catalog: Catalog,
    trust: AdminTrust,
    fence: Fence,
    registry: Option<registry::Store>,
}

impl Gateway {
    fn load(raw: &JsValue, env: &Env) -> Outcome<Self> {
        let catalog_raw = required(env, "ACCOUNT_GATEWAY_CATALOG")?;
        let trust_raw = required(env, "ACCOUNT_GATEWAY_TRUST")?;
        let version = required(env, "ACCOUNT_GATEWAY_REVISION")?
            .parse::<u64>()
            .map_err(|_| INVALID)?;
        let mut catalog = Catalog::load(catalog_raw.as_bytes(), version)?;
        let trust: AdminTrust =
            parse_bounded_json(trust_raw.as_bytes(), 16384).map_err(|_| INVALID)?;
        let mut kids = BTreeSet::new();
        if trust.credential_kek_secret.is_some()
            || trust.principals.is_empty()
            || trust.principals.len() > 16
            || trust.public_jwks.is_empty()
            || trust.public_jwks.len() > 8
            || trust
                .public_jwks
                .iter()
                .any(|j| !j.valid() || !kids.insert(j.kid()))
            || trust.principals.iter().any(|p| {
                p.email
                    .as_ref()
                    .is_some_and(|s| !bounded(s, 128) || !s.contains('@'))
            })
        {
            return Err(INVALID);
        }
        // Pin the complete authorization revision even when one target is offline.
        // The catalog carries unique service fingerprints, never their secret values.
        let config = registry::Config::read(env)?;
        let mut fields = vec![catalog_raw.as_str(), trust_raw.as_str()];
        if let Some(c) = &config {
            fields.extend([c.inventory.as_str(), c.directories.as_str()]);
        }
        let fence = Fence::new(GATEWAY, version, &fields)?;
        fence.guard(raw, env, None)?;
        let registry = registry::Store::load(raw, env, &fence, &mut catalog, config)?;
        Ok(Self {
            catalog,
            trust,
            fence,
            registry,
        })
    }
}

fn random_id() -> Outcome<[u8; 16]> {
    let nonce = crate::native::nonce()?;
    let id =
        u128::from_str_radix(nonce.get(..32).ok_or(UNAVAILABLE)?, 16).map_err(|_| UNAVAILABLE)?;
    Ok(id.to_be_bytes())
}

async fn site_key(
    env: &Env,
    gateway: &Gateway,
    pending: &super::PendingRead<'_>,
) -> Outcome<String> {
    let (binding, _) = pending.destination();
    let material = service_key(
        env,
        &format!("{binding}_KEY"),
        &pending.selection.env.service_key_sha256,
    )
    .await?;
    if gateway.catalog.0.environments.iter().any(|other| {
        other.binding != binding
            && secret(env, &format!("{}_KEY", other.binding)).as_ref() == Some(&material)
    }) {
        return Err(INVALID);
    }
    Ok(material)
}

struct Output {
    status: u16,
    body: String,
    html: bool,
}
impl Output {
    fn html(body: String) -> Self {
        Self {
            status: 200,
            body,
            html: true,
        }
    }
}

async fn gateway(raw: &JsValue, env: &Env, req: &Request) -> Outcome<Output> {
    let url = req.url().map_err(|_| NOT_FOUND)?;
    if url.query().is_some() || url.fragment().is_some() {
        return Err(NOT_FOUND);
    }
    let path = url
        .path()
        .strip_prefix("/_private/gateway")
        .ok_or(NOT_FOUND)?;
    // The dedicated stub selects management only on configured gateways.
    let manage = path.strip_prefix("/manage/");
    let write = req.method() == Method::Post;
    let platform = path.strip_prefix("/platform/");
    let registry = write && path == "/registry";
    if req.method() != Method::Get
        && (!write || (manage.is_none() && platform.is_none() && !registry))
    {
        return Err(NOT_FOUND);
    }
    let gateway = Gateway::load(raw, env)?;
    let body = if write {
        crate::platform::bounded(req.inner(), 16384, js_sys::Date::now() + 5000.0)
            .await
            .map_err(|_| "invalid_arguments")?
            .as_string()
            .ok_or("invalid_arguments")?
    } else {
        String::new()
    };
    let content_type = hdr(req, "Content-Type")?.unwrap_or_default();
    let origin = hdr(req, "Origin")?;
    let site = hdr(req, "Sec-Fetch-Site")?;
    let token = hdr(req, "Cf-Access-Jwt-Assertion")?;
    let email = hdr(req, "Cf-Access-Authenticated-User-Email")?;
    let auth = hdr(req, "Authorization")?;
    let locale = if hdr(req, "Accept-Language")?
        .is_some_and(|lang| lang.to_ascii_lowercase().starts_with("zh"))
    {
        DirectoryLocale::Chinese
    } else {
        DirectoryLocale::English
    };
    let ctx = AdminHttpContext {
        is_write: write,
        url_origin: &url.origin().ascii_serialization(),
        origin_header: origin.as_deref(),
        sec_fetch_site: site.as_deref(),
        access_jwt: token.as_deref(),
        unverified_email_header: email.as_deref(),
        authorization_header: auth.as_deref(),
    };
    let (kid, input, sig) = verified_signature(
        Some(&gateway.trust),
        ctx.access_jwt,
        ctx.authorization_header,
    )
    .await
    .ok_or(UNAUTHORIZED)?;
    let gateway = Gateway::load(raw, env)?;
    let verify = |j: &super::AdminJwk, i: &[u8], s: &[u8]| j.kid() == kid && i == input && s == sig;
    if let Some(path) = platform {
        let post = super::write::Post {
            context: &ctx,
            path_and_query: &format!("/{path}"),
            content_type: &content_type,
            body: &body,
        };
        let (subject, expires_at_unix) =
            gateway
                .catalog
                .identity(&gateway.trust, &ctx, now(), verify)?;
        let actor = super::lifecycle::Principal {
            subject,
            issuer: gateway.catalog.0.issuer.clone(),
            revision: gateway.fence.revision,
            expires_at_unix,
        };
        return registry::platform::dispatch(raw, env, gateway, actor, post, locale).await;
    }
    if registry {
        if content_type != "application/json" || ctx.sec_fetch_site != Some("same-origin") {
            return Err("request_denied");
        }
        let (subject, expires_at_unix) =
            gateway
                .catalog
                .identity(&gateway.trust, &ctx, now(), verify)?;
        return registry::dispatch(raw, env, gateway, subject, expires_at_unix, &body).await;
    }
    if let Some(path) = manage {
        let post = super::write::Post {
            context: &ctx,
            path_and_query: &format!("/{path}"),
            content_type: &content_type,
            body: &body,
        };
        return manage::dispatch(raw, env, &gateway, post, locale, verify).await;
    }
    let page = gateway
        .catalog
        .get(&gateway.trust, &ctx, path, now(), verify)?;
    let selection = match page {
        Page::Index(list) => return Ok(Output::html(list.render(locale))),
        Page::Detail(selection) => selection,
    };
    let pending = selection.begin(random_id()?, now())?;
    let (binding, scope) = pending.destination();
    let material = site_key(env, &gateway, &pending).await?;
    let request = Read {
        gateway: gateway.catalog.0.origin.clone(),
        scope: scope.clone(),
    };
    let body = serde_json::to_string(&request).map_err(|_| UNAVAILABLE)?;
    let wire = sign(&material, REQUEST, &body)
        .await
        .map_err(|_| UNAVAILABLE)?;
    let current = Gateway::load(raw, env)?;
    pending.validate(&current.catalog, &current.trust, scope, now())?;
    if now() >= scope.expires_at_unix {
        return Err(UNAVAILABLE);
    }
    let result = rpc(env, binding, &wire, false)
        .await
        .map_err(|_| UNAVAILABLE)?;
    if result.len() > 131072 {
        return Err(UNAVAILABLE);
    }
    let payload = open(&material, REPLY, &result)
        .await
        .map_err(|_| UNAVAILABLE)?;
    let reply: Reply = parse_bounded_json(payload.as_bytes(), 131072).map_err(|_| UNAVAILABLE)?;
    if reply.request.gateway != request.gateway || !reply.directory.valid_projection() {
        return Err(UNAVAILABLE);
    }
    let current = Gateway::load(raw, env)?;
    pending
        .finish(
            &current.catalog,
            &current.trust,
            &reply.request.scope,
            &reply.directory,
            now(),
            locale,
        )
        .map(Output::html)
}

/// Only the isolated gateway stub or the named directory service can reach these DO paths.
pub(crate) async fn private(raw: &JsValue, env: &Env, req: Request) -> worker::Result<Response> {
    let url = req.url()?;
    if url.as_str() == "https://directory.invalid/_private/account-issuance"
        && req.method() == Method::Post
    {
        return match crate::account_service::managed::control::issuance::handle(raw, env, &req)
            .await
        {
            Ok(wire) => Response::ok(wire),
            Err(_) => Response::error("unavailable", 503),
        };
    }
    if url.as_str() == "https://directory.invalid/_private/account-control"
        && req.method() == Method::Post
    {
        return match crate::account_service::managed::control::handle(raw, env, &req).await {
            Ok(wire) => Response::ok(wire),
            Err(_) => Response::error("unavailable", 503),
        };
    }
    if matches!(url.as_str(), RPC_URL | OP_URL) && req.method() == Method::Post {
        return match target::handle(raw, env, &req, url.as_str() == OP_URL).await {
            Ok(wire) => Response::ok(wire),
            Err(_) => Response::error("unavailable", 503),
        };
    }
    let (status, body): (u16, String) = match gateway(raw, env, &req).await {
        Ok(out) => {
            return sec_resp(Response::ok(out.body)?, out.status, out.html)
                .map_err(|_| worker::Error::RustError("unavailable".into()));
        }
        Err(
            "invalid_arguments"
            | "request_denied"
            | "environment_mismatch"
            | "confirmation_required",
        ) => (400, "invalid form".into()),
        Err(UNAUTHORIZED) => (401, "unauthorized".into()),
        Err("admin_forbidden" | "origin_denied" | "csrf_denied") => (403, "forbidden".into()),
        Err(NOT_FOUND) => (404, "not found".into()),
        Err(_) => (503, "unavailable".into()),
    };
    sec_resp(Response::ok(body)?, status, true)
        .map_err(|_| worker::Error::RustError("unavailable".into()))
}
