//! Online administrator HTTP, WebCrypto Access JWS, DO-bound CSRF, and sealed vault adapter.
use super::{
    admin::{self, AdminHttpContext, VerifiedAdmin},
    admin_view::{AdminBanner, AdminPageModel, render_admin_page},
    config::{AdminRole, Config},
    dynamic::{
        AdminCommand, AdminMutationOutcome, AdminMutationRequest, CredentialSource, ReceiptLookup,
    },
    metadata::DirectoryLocale,
    platform::{js_admin, kek_hex, now, secret},
    state::State,
};
use crate::store;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use wasm_bindgen::JsValue;
use worker::{Env, Headers, Method, Request, Response, Url};

pub(super) fn hdr(req: &Request, name: &str) -> Result<Option<String>, &'static str> {
    req.headers().get(name).map_err(|_| "request_denied")
}

pub(super) fn sec_resp(resp: Response, status: u16, html: bool) -> Result<Response, &'static str> {
    let h = Headers::new();
    let csp = if html {
        "default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; frame-ancestors 'none'; form-action 'self'"
    } else {
        "default-src 'none'; frame-ancestors 'none'"
    };
    let ct = if html {
        "text/html; charset=utf-8"
    } else {
        "application/json"
    };
    for (k, v) in [
        ("Cache-Control", "no-store"),
        ("X-Content-Type-Options", "nosniff"),
        // no-referrer makes same-origin browser form POSTs send Origin: null.
        (
            "Referrer-Policy",
            if html { "same-origin" } else { "no-referrer" },
        ),
        ("Content-Security-Policy", csp),
        ("Content-Type", ct),
    ] {
        h.set(k, v).map_err(|_| "response_unavailable")?;
    }
    Ok(resp.with_headers(h).with_status(status))
}

pub(super) async fn verified_signature(
    trust: Option<&super::config::AdminTrust>,
    jwt: Option<&str>,
    auth: Option<&str>,
) -> Option<(String, Vec<u8>, Vec<u8>)> {
    let mut pre = None;
    if let (Some(trust), Some(tok)) = (trust, jwt)
        && auth.is_none_or(|v| v.trim().is_empty())
        && tok.len() <= 8192
        && let [p0, p1, p2] = tok.split('.').collect::<Vec<_>>().as_slice()
        && let (Ok(hb), Ok(sig)) = (
            admin::decode_base64url_nopad(p0),
            admin::decode_base64url_nopad(p2),
        )
        && let Ok(hv) = oasis7_agent_api::game::parse_bounded_json::<Value>(&hb, 1024)
        && let Some(jwk) = trust
            .public_jwks
            .iter()
            .find(|k| Some(k.kid()) == hv["kid"].as_str() && Some(k.alg()) == hv["alg"].as_str())
        && let Ok(jwk_json) = serde_json::to_string(jwk)
    {
        let inp = &tok.as_bytes()[..p0.len() + 1 + p1.len()];
        if js_admin::verify_jws(&jwk_json, inp, &sig).await.as_bool() == Some(true) {
            pre = Some((jwk.kid().to_owned(), inp.to_vec(), sig));
        }
    }
    pre
}

struct AdminCtx<'a> {
    config: &'a Config,
    worker_env: Option<String>,
    admin: VerifiedAdmin,
    baseline: String,
    state: State,
    init: bool,
    csrf_key: String,
}

impl<'a> AdminCtx<'a> {
    async fn load(
        raw: &JsValue,
        env: &Env,
        policy: &str,
        config: &'a Config,
        url: &Url,
        req: &Request,
        is_write: bool,
    ) -> Result<Self, &'static str> {
        let worker_env =
            match js_sys::Reflect::get(env, &JsValue::from_str("ACCOUNT_SERVICE_ENVIRONMENT")) {
                Ok(v) if v.is_undefined() => None,
                Ok(v) => Some(v.as_string().ok_or("account_configuration_unavailable")?),
                Err(_) => return Err("account_configuration_unavailable"),
            };
        let (u_orig, origin, sfs, jwt, email, auth) = (
            url.origin().ascii_serialization(),
            hdr(req, "Origin")?,
            hdr(req, "Sec-Fetch-Site")?,
            hdr(req, "Cf-Access-Jwt-Assertion")?,
            hdr(req, "Cf-Access-Authenticated-User-Email")?,
            hdr(req, "Authorization")?,
        );
        let pre = verified_signature(config.admin.as_ref(), jwt.as_deref(), auth.as_deref()).await;
        let http_ctx = AdminHttpContext {
            is_write,
            url_origin: &u_orig,
            origin_header: origin.as_deref(),
            sec_fetch_site: sfs.as_deref(),
            access_jwt: jwt.as_deref(),
            unverified_email_header: email.as_deref(),
            authorization_header: auth.as_deref(),
        };
        let verified = admin::verify_admin_http(
            config.admin.as_ref(),
            &config.origin,
            &http_ctx,
            now(),
            |jwk, inp, sig| {
                pre.as_ref()
                    .is_some_and(|(kid, i, s)| jwk.kid() == kid && i == inp && s == sig)
            },
        )?;
        let AdminRole::Admin = verified.role;
        if now() >= config.expires_at_unix {
            return Err("admin_unauthorized");
        }
        State::resolve_environment(config, worker_env.as_deref())?;
        let previous = store::load(raw, "policy-meta").map_err(|_| "account_state_unknown")?;
        if previous.is_empty() {
            let p_hash = blake3::hash(policy.as_bytes()).to_hex();
            let csrf_key = blake3::hash(format!("uninit:{p_hash}").as_bytes())
                .to_hex()
                .to_string();
            return Ok(Self {
                config,
                worker_env,
                admin: verified,
                baseline: previous,
                state: State::load("")?,
                init: false,
                csrf_key,
            });
        }
        let mut state = State::load(&previous)?;
        state.reconcile(config, blake3::hash(policy.as_bytes()).to_hex().as_ref())?;
        let csrf_key = state.ensure_csrf_key(&crate::native::nonce()?)?.to_owned();
        let baseline = state.encode()?;
        if baseline != previous {
            store::commit(raw, "policy-meta", &previous, &baseline)
                .map_err(|_| "account_state_unknown")?;
        }
        Ok(Self {
            config,
            worker_env,
            admin: verified,
            baseline,
            state,
            init: true,
            csrf_key,
        })
    }

    fn render(
        &self,
        state: &State,
        locale: DirectoryLocale,
        banner: Option<AdminBanner>,
    ) -> Result<String, &'static str> {
        let env_label = State::resolve_environment(self.config, self.worker_env.as_deref())?
            .unwrap_or("unspecified");
        let (ts, sid) = (now(), state.service_id_for(self.config));
        let csrf = admin::issue_csrf_token(&self.csrf_key, sid, &self.admin, ts)?;
        let directory = state.directory_snapshot(self.config);
        let grants = state.non_secret_grants(self.config);
        let audit = state.public_audit_receipts();
        let callers: Vec<String> = self
            .config
            .credentials
            .iter()
            .filter(|c| !c.revoked && ts < c.expires_at_unix)
            .map(|c| c.caller_id.clone())
            .collect();
        let (expires_at_unix, max_calls) = state.limits_for(self.config);
        let sealed_ok = self
            .config
            .admin
            .as_ref()
            .and_then(|a| a.credential_kek_secret.as_ref())
            .is_some();
        Ok(render_admin_page(&AdminPageModel {
            locale,
            environment: env_label,
            service_id: sid,
            admin_principal: &self.admin.principal_id,
            dynamic_active: state.is_dynamic(),
            state_initialized: self.init,
            policy_generation: directory.policy_generation(),
            platform_generation: if self.init {
                state.platform_generation()
            } else {
                self.config.generation
            },
            expires_at_unix,
            max_calls,
            sealed_vault_configured: sealed_ok,
            csrf_token: &csrf,
            suggested_operation_id: &crate::native::nonce()?[..12],
            directory: &directory,
            callers: &callers,
            grants: &grants,
            audit: &audit,
            banner,
        }))
    }

    fn reject(
        &self,
        is_json: bool,
        locale: DirectoryLocale,
        code: &'static str,
    ) -> Result<Response, &'static str> {
        if code == "unauthorized" {
            return Err("admin_unauthorized");
        }
        let status = if matches!(
            code,
            "version_conflict"
                | "operation_conflict"
                | "duplicate_account"
                | "migration_already_completed"
                | "migration_source_state_missing"
                | "migration_required"
                | "account_grant_retired"
                | "account_policy_retired"
                | "unchanged"
        ) {
            409
        } else {
            400
        };
        if is_json {
            let pgen = self
                .state
                .directory_snapshot(self.config)
                .policy_generation();
            let body = json!({"status":"rejected","code":code,"policy_generation":pgen});
            return sec_resp(
                Response::from_json(&body).map_err(|_| "response_unavailable")?,
                status,
                false,
            );
        }
        let html = self.render(&self.state, locale, Some(AdminBanner::Rejected { code }))?;
        sec_resp(
            Response::from_html(html).map_err(|_| "response_unavailable")?,
            status,
            true,
        )
    }
}

pub(super) fn parse_body(ct: &str, text: &str) -> Result<BTreeMap<String, String>, &'static str> {
    let mut out = BTreeMap::new();
    if ct == "application/json" {
        let obj: BTreeMap<String, Value> =
            oasis7_agent_api::game::parse_bounded_json(text.as_bytes(), 16384)
                .map_err(|_| "request_denied")?;
        if obj.len() > 16 {
            return Err("request_denied");
        }
        for (k, v) in obj {
            let s = match v {
                Value::String(s) => s,
                Value::Bool(b) => b.to_string(),
                Value::Number(n) if n.as_u64().is_some() => n.to_string(),
                _ => return Err("request_denied"),
            };
            out.insert(k, s);
        }
        return Ok(out);
    }
    if text.is_empty() {
        return Ok(out);
    }
    let tb = text.as_bytes();
    if tb.iter().enumerate().any(|(i, &c)| {
        c == b'%'
            && tb
                .get(i + 1..i + 3)
                .is_none_or(|h| !h[0].is_ascii_hexdigit() || !h[1].is_ascii_hexdigit())
    }) {
        return Err("request_denied");
    }
    let mut u = Url::parse("https://f.invalid").map_err(|_| "request_denied")?;
    u.set_query(Some(text));
    for (k, v) in u.query_pairs() {
        if out.len() >= 16
            || k.contains('\u{fffd}')
            || v.contains('\u{fffd}')
            || out.insert(k.into_owned(), v.into_owned()).is_some()
        {
            return Err("request_denied");
        }
    }
    Ok(out)
}

pub(super) type PendingSeal = (String, u64, String);

pub(super) fn parse_mutation(
    c: &Config,
    st: &State,
    f: &BTreeMap<String, String>,
) -> Result<(AdminMutationRequest, Option<PendingSeal>), &'static str> {
    let g = |k: &str| f.get(k).map(String::as_str).unwrap_or("");
    let b = |k: &str| match g(k) {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err("invalid_arguments"),
    };
    let (op_id, expected_generation) = (
        g("operation_id").to_owned(),
        g("expected_generation")
            .parse()
            .map_err(|_| "invalid_arguments")?,
    );
    let mut seal = None;
    let mut cred = |ver: u64| match (
        !g("sealed_material").is_empty(),
        !g("credential_secret").is_empty(),
    ) {
        (true, false) => {
            let mat = g("sealed_material");
            let src = CredentialSource::sealed_for_operation(
                st.service_id_for(c),
                &op_id,
                mat.as_bytes(),
            )?;
            if let CredentialSource::SealedVault { record_id } = &src {
                seal = Some((record_id.clone(), ver, mat.to_owned()));
            }
            Ok(src)
        }
        (false, true) => Ok(CredentialSource::WorkerSecret {
            secret_name: g("credential_secret").to_owned(),
        }),
        _ => Err("invalid_arguments"),
    };
    let command = match g("action") {
        "migrate" => AdminCommand::Migrate,
        "create_account" => AdminCommand::CreateAccount {
            account_ref: g("account_ref").into(),
            account_id: g("account_id").into(),
            alias: g("alias").into(),
            provider: g("provider").into(),
            environment: g("environment").into(),
            credential: cred(1)?,
        },
        "update_alias" => AdminCommand::UpdateAlias {
            account_ref: g("account_ref").into(),
            alias: g("alias").into(),
        },
        "set_account_disabled" => AdminCommand::SetAccountDisabled {
            account_ref: g("account_ref").into(),
            disabled: b("disabled")?,
        },
        "rotate_credential" => AdminCommand::RotateCredential {
            account_ref: g("account_ref").into(),
            credential: cred(
                st.account_credential(g("account_ref"))
                    .and_then(|(_, v)| v.checked_add(1))
                    .unwrap_or(0),
            )?,
        },
        "upsert_grant" => AdminCommand::UpsertGrant {
            grant_ref: g("grant_ref").into(),
            caller_id: g("caller_id").into(),
            account_ref: g("account_ref").into(),
            expires_at_unix: g("expires_at_unix").parse().map_err(|_| "invalid_expiry")?,
            enabled: b("enabled")?,
        },
        "set_grant_enabled" => AdminCommand::SetGrantEnabled {
            grant_ref: g("grant_ref").into(),
            enabled: b("enabled")?,
        },
        _ => return Err("invalid_arguments"),
    };
    Ok((
        AdminMutationRequest {
            operation_id: op_id,
            expected_generation,
            command,
        },
        seal,
    ))
}

pub(super) async fn handle(
    raw: &JsValue,
    env: &Env,
    policy: &str,
    config: &Config,
    url: &Url,
    req: Request,
) -> Result<Response, &'static str> {
    match (url.path(), req.method()) {
        ("/accounts/admin/export", Method::Get) if url.query().is_none() => {
            let ctx = AdminCtx::load(raw, env, policy, config, url, &req, false).await?;
            let m = ctx
                .state
                .export_non_secret_manifest(config, ctx.worker_env.as_deref())?;
            sec_resp(
                Response::from_json(&m).map_err(|_| "response_unavailable")?,
                200,
                false,
            )
        }
        ("/accounts/admin", Method::Get) => {
            let ctx = match AdminCtx::load(raw, env, policy, config, url, &req, false).await {
                // An Access login redirect may still be a cross-site navigation.
                // Keep the denial and offer a fresh, user-initiated same-origin GET.
                Err("origin_denied")
                    if hdr(&req, "Accept")?.is_some_and(|a| a.contains("text/html")) =>
                {
                    let page = Response::from_html(
                        r#"<!doctype html><meta charset="utf-8"><title>Oasis7</title>
                        <p>请从本站重新打开管理页。 / Open the admin page from this site.</p>
                        <a href="/accounts/admin">账号管理 / Account administration</a>"#,
                    )
                    .map_err(|_| "response_unavailable")?;
                    return sec_resp(page, 403, true);
                }
                result => result?,
            };
            let (mut lang, mut receipt) = (None, None);
            for (k, v) in url.query_pairs() {
                match k.as_ref() {
                    "lang" if lang.is_none() && matches!(v.as_ref(), "zh" | "en") => {
                        lang = Some(v.into_owned())
                    }
                    "receipt" if receipt.is_none() && !v.is_empty() => {
                        receipt = Some(v.into_owned())
                    }
                    _ => return Err("request_denied"),
                }
            }
            let en = lang.as_deref() == Some("en")
                || (lang.is_none()
                    && hdr(&req, "Accept-Language")?
                        .is_some_and(|a| a.trim_start().starts_with("en")));
            let locale = if en {
                DirectoryLocale::English
            } else {
                DirectoryLocale::Chinese
            };
            let mut banner = None;
            if let Some(op_id) = receipt {
                let lookup = ctx.state.lookup_receipt(&op_id)?;
                if hdr(&req, "Accept")?.is_some_and(|a| a.contains("application/json")) {
                    return sec_resp(
                        Response::from_json(&lookup).map_err(|_| "response_unavailable")?,
                        200,
                        false,
                    );
                }
                banner = Some(AdminBanner::ReceiptCheck(lookup));
            }
            sec_resp(
                Response::from_html(ctx.render(&ctx.state, locale, banner)?)
                    .map_err(|_| "response_unavailable")?,
                200,
                true,
            )
        }
        ("/accounts/admin", Method::Post) if url.query().is_none() => {
            let mut ctx = AdminCtx::load(raw, env, policy, config, url, &req, true).await?;
            let ct = hdr(&req, "Content-Type")?
                .and_then(|v| v.split(';').next().map(|s| s.trim().to_owned()))
                .ok_or("request_denied")?;
            if !matches!(
                ct.as_str(),
                "application/x-www-form-urlencoded" | "application/json"
            ) {
                return Err("request_denied");
            }
            let is_json = ct == "application/json"
                || hdr(&req, "Accept")?.is_some_and(|a| a.contains("application/json"));
            let deadline = js_sys::Date::now() + 5000.0;
            let text = crate::platform::bounded(req.inner(), 16384, deadline)
                .await
                .map_err(|_| "request_bound_or_deadline")?
                .as_string()
                .ok_or("request_denied")?;
            if js_sys::Date::now() >= deadline {
                return Err("request_bound_or_deadline");
            }
            if now() >= config.expires_at_unix {
                return Err("admin_unauthorized");
            }
            let fields = parse_body(&ct, &text)?;
            let csrf = fields.get("csrf_token").map(String::as_str).unwrap_or("");
            admin::verify_csrf_token(
                &ctx.csrf_key,
                ctx.state.service_id_for(config),
                &ctx.admin,
                now(),
                csrf,
            )?;
            let locale = if fields.get("lang").is_some_and(|l| l == "en") {
                DirectoryLocale::English
            } else {
                DirectoryLocale::Chinese
            };
            let (mut_req, pending_seal) = match parse_mutation(config, &ctx.state, &fields) {
                Ok(v) => v,
                Err(code) => return ctx.reject(is_json, locale, code),
            };
            let mut sealed_write = None;
            if let Some((rec_id, ver, mat)) = pending_seal
                && !matches!(
                    ctx.state.lookup_receipt(&mut_req.operation_id),
                    Ok(ReceiptLookup::Committed { .. })
                )
            {
                if !ctx.state.is_dynamic() {
                    return ctx.reject(is_json, locale, "migration_required");
                }
                if ver == 0 {
                    return ctx.reject(is_json, locale, "unknown_account");
                }
                let Some(kek) = kek_hex(env, config) else {
                    return ctx.reject(is_json, locale, "credential_unavailable");
                };
                let aad = CredentialSource::sealed_aad(
                    ctx.state.service_id_for(config),
                    mut_req.command.target_ref(),
                    ver,
                    &rec_id,
                );
                let Ok(wrapped) = js_admin::seal_cred(&kek, &aad, &mat).await else {
                    return ctx.reject(is_json, locale, "credential_unavailable");
                };
                sealed_write = Some((rec_id, ver, wrapped));
            }
            let mut ok_existing_sealed = None;
            if let AdminCommand::SetAccountDisabled {
                account_ref,
                disabled: false,
            } = &mut_req.command
                && let Some((CredentialSource::SealedVault { record_id }, ver)) =
                    ctx.state.account_credential(account_ref)
                && let Some(kek) = kek_hex(env, config)
            {
                let rk = CredentialSource::sealed_record_key(record_id);
                let sid = ctx.state.service_id_for(config);
                let aad = CredentialSource::sealed_aad(sid, account_ref, ver, record_id);
                if js_admin::verify_cred(raw, &kek, &rk, &aad).await.as_bool() == Some(true) {
                    ok_existing_sealed = Some((record_id.clone(), ver));
                }
            }
            let outcome = match ctx.state.apply_admin(
                config,
                ctx.worker_env.as_deref(),
                &ctx.admin.principal_id,
                &mut_req,
                now(),
                |c, v, _| match c {
                    CredentialSource::WorkerSecret { secret_name } => {
                        secret(env, secret_name).is_some_and(|s| !s.is_empty() && s.len() <= 5120)
                    }
                    CredentialSource::SealedVault { record_id } => {
                        sealed_write
                            .as_ref()
                            .is_some_and(|(id, pv, _)| id == record_id && *pv == v)
                            || ok_existing_sealed
                                .as_ref()
                                .is_some_and(|(id, pv)| id == record_id && *pv == v)
                    }
                },
            ) {
                Ok(o) => o,
                Err(code) => return ctx.reject(is_json, locale, code),
            };
            if let AdminMutationOutcome::Committed(_) = &outcome {
                if ctx.baseline.is_empty() {
                    return ctx.reject(is_json, locale, "migration_source_state_missing");
                }
                let next = ctx.state.encode()?;
                let res = match &sealed_write {
                    Some((id, _, w)) => store::commit_ledger(
                        raw,
                        &ctx.baseline,
                        &next,
                        &CredentialSource::sealed_record_key(id),
                        "",
                        w,
                    ),
                    None => store::commit(raw, "policy-meta", &ctx.baseline, &next),
                };
                if res.is_err() {
                    if is_json {
                        return Err("account_state_unknown");
                    }
                    let pre = State::load(&ctx.baseline)?;
                    let html = ctx.render(
                        &pre,
                        locale,
                        Some(AdminBanner::UnknownOutcome {
                            code: "account_state_unknown",
                        }),
                    )?;
                    return sec_resp(
                        Response::from_html(html).map_err(|_| "response_unavailable")?,
                        503,
                        true,
                    );
                }
            }
            if is_json {
                let tag = if matches!(outcome, AdminMutationOutcome::Committed(_)) {
                    "committed"
                } else {
                    "already_committed"
                };
                let body = json!({
                    "status": tag,
                    "receipt": outcome.receipt(),
                    "policy_generation": ctx.state.generation()
                });
                return sec_resp(
                    Response::from_json(&body).map_err(|_| "response_unavailable")?,
                    200,
                    false,
                );
            }
            let banner = match outcome {
                AdminMutationOutcome::Committed(r) => AdminBanner::Committed(r),
                AdminMutationOutcome::AlreadyCommitted(r) => AdminBanner::AlreadyCommitted(r),
            };
            sec_resp(
                Response::from_html(ctx.render(&ctx.state, locale, Some(banner))?)
                    .map_err(|_| "response_unavailable")?,
                200,
                true,
            )
        }
        _ => Err("request_denied"),
    }
}
