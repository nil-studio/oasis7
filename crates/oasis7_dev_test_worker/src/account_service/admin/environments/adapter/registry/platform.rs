//! Only the dedicated gateway forwards lifecycle forms. Directory roles
//! never authorize these handlers.
use super::super::{manage::csrf_key, random_id};
use super::{
    Command, Env, Gateway, JsValue, NOT_FOUND, Outcome, Output, Principal, Receipt, Request,
    UNAVAILABLE, execute, now,
};
use crate::account_service::{
    admin::{
        VerifiedAdmin,
        environments::{
            DETAIL, DirectoryLocale, INDEX,
            lifecycle::{
                Action, Outcome as ResultState, Phase,
                platform::{IntentKind, Scope},
            },
            view,
            write::{self, Post},
        },
        issue_csrf_token, verify_csrf_token,
    },
    admin_http::parse_body,
    admin_view::push_escaped,
    config::AdminRole,
};
mod page;

const COLLECTION: &str = "/accounts/admin/environments";
const FORM: &str = "application/x-www-form-urlencoded";
const INVALID: &str = "invalid_arguments";

impl IntentKind {
    fn verb(self) -> &'static str {
        match self {
            Self::Create => "create",
            Self::Initialize => "initialize",
            Self::Stop => "stop",
            Self::Restore => "restore",
            Self::Reconcile => "reconcile",
        }
    }

    fn path(self, id: &str) -> String {
        match self {
            Self::Create | Self::Initialize => COLLECTION.into(),
            _ => format!("{DETAIL}{id}/{}", self.verb()),
        }
    }
}

struct Session<'a> {
    gateway: &'a Gateway,
    actor: &'a Principal,
    key: String,
    time: u64,
}

struct Ticket {
    kind: IntentKind,
    version: u64,
    operation: String,
    admin: VerifiedAdmin,
    context: String,
}

impl Session<'_> {
    fn scopes(&self) -> Outcome<Vec<Scope<'_>>> {
        self.gateway
            .registry
            .as_ref()
            .ok_or(NOT_FOUND)?
            .state
            .scopes(self.actor, self.time)
            .map_err(|_| NOT_FOUND)
    }

    fn ticket(&self, scope: &Scope<'_>, operation: String) -> Outcome<Ticket> {
        let (kind, version) = scope.next(self.time).ok_or(INVALID)?;
        if !write::valid_operation(&operation) {
            return Err(INVALID);
        }
        if kind == IntentKind::Initialize
            && scope
                .opening
                .as_ref()
                .is_none_or(|c| c.operation_id != operation)
        {
            return Err(INVALID);
        }
        if kind == IntentKind::Reconcile
            && scope
                .history
                .last()
                .is_none_or(|r| r.intent.command.operation_id != operation)
        {
            return Err(INVALID);
        }
        let context = serde_json::to_string(&(
            "account-platform-form-v1",
            &self.gateway.fence.digest,
            self.actor.revision,
            self.actor.expires_at_unix,
            scope.source,
            scope.id,
            kind.verb(),
            version,
            &operation,
        ))
        .map_err(|_| UNAVAILABLE)?;
        let admin = VerifiedAdmin {
            principal_id: write::actor(
                &self.actor.issuer,
                &self.actor.subject,
                scope.id,
                scope.source,
            )?,
            role: AdminRole::Admin,
        };
        Ok(Ticket {
            kind,
            version,
            operation,
            context,
            admin,
        })
    }

    fn authorize(&self, post: Post<'_>) -> Outcome<Request> {
        if post.context.sec_fetch_site != Some("same-origin")
            || post.context.origin_header != Some(self.gateway.catalog.0.origin.as_str())
        {
            return Err("origin_denied");
        }
        if post.content_type != FORM
            || post.body.len() > 16384
            || post.body.chars().any(char::is_control)
        {
            return Err(INVALID);
        }
        let mut fields = parse_body(FORM, post.body)?;
        let mut take = |k: &str| fields.remove(k).ok_or(INVALID);
        let environment = take("environment")?;
        let scopes = self.scopes()?;
        let scope = scopes
            .iter()
            .find(|s| s.id == environment)
            .ok_or(NOT_FOUND)?;
        let ticket = self.ticket(scope, take("operation_id")?)?;
        if post.path_and_query != ticket.kind.path(scope.id)
            || take("action")? != ticket.kind.verb()
            || take("expected_version")? != ticket.version.to_string()
        {
            return Err(INVALID);
        }
        verify_csrf_token(
            &self.key,
            &ticket.context,
            &ticket.admin,
            self.time,
            &take("csrf_token")?,
        )?;
        let operation_id = ticket.operation;
        let revision = self.actor.revision;
        let request = match ticket.kind {
            IntentKind::Initialize => {
                if take("confirm_environment")? != environment {
                    return Err("confirmation_required");
                }
                Request::Initialize {
                    command: scope.opening.clone().ok_or(INVALID)?,
                }
            }
            IntentKind::Reconcile => Request::Lookup {
                revision,
                environment,
                operation_id,
            },
            kind => {
                let action = match kind {
                    IntentKind::Create => {
                        let name = take("name")?;
                        let max_calls = write::positive(&take("max_calls")?)?;
                        let expires_at_unix = write::positive(&take("expires_at_unix")?)?;
                        if max_calls > scope.max_calls
                            || expires_at_unix > scope.expires
                            || expires_at_unix <= self.time
                        {
                            return Err(INVALID);
                        }
                        Action::Create {
                            name,
                            max_calls,
                            expires_at_unix,
                        }
                    }
                    IntentKind::Stop | IntentKind::Restore => {
                        if take("confirm_environment")? != environment {
                            return Err("confirmation_required");
                        }
                        if kind == IntentKind::Stop {
                            Action::Stop {}
                        } else {
                            Action::Restore {}
                        }
                    }
                    IntentKind::Initialize | IntentKind::Reconcile => unreachable!(),
                };
                Request::Submit {
                    revision,
                    command: Command {
                        environment,
                        operation_id,
                        expected_version: ticket.version,
                        source: scope.source.into(),
                        action,
                    },
                }
            }
        };
        if !fields.is_empty() {
            return Err(INVALID);
        }
        Ok(request)
    }
}

pub(in crate::account_service::admin::environments::adapter) async fn dispatch(
    raw: &JsValue,
    env: &Env,
    gateway: Gateway,
    actor: Principal,
    post: Post<'_>,
    locale: DirectoryLocale,
) -> Outcome<Output> {
    let zh = matches!(locale, DirectoryLocale::Chinese);
    let key = csrf_key(env, &gateway)?;
    write::validate_key(&key)?;
    let session = Session {
        gateway: &gateway,
        actor: &actor,
        key,
        time: now(),
    };
    if !post.context.is_write {
        let scopes = session.scopes()?;
        if post.path_and_query == COLLECTION {
            return Ok(Output::html(page::list(&scopes, zh, session.time)));
        }
        let id = post
            .path_and_query
            .strip_prefix(DETAIL)
            .and_then(|tail| tail.strip_suffix("/lifecycle"))
            .ok_or(NOT_FOUND)?;
        return session.detail(id, zh, None);
    }
    let request = session.authorize(post)?;
    let receipt = execute(raw, env, gateway, actor.clone(), request).await?;
    let current = Gateway::load(raw, env)?;
    let key = csrf_key(env, &current)?;
    write::validate_key(&key)?;
    Session {
        gateway: &current,
        actor: &actor,
        key,
        time: now(),
    }
    .detail(&receipt.environment, zh, Some(&receipt))
}
