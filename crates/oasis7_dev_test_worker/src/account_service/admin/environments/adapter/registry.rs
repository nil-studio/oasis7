//! Internal gateway transaction boundary. No public route forwards these requests.
use super::super::{
    Catalog,
    lifecycle::{
        self as model, Checkpoint, Command, Policy, Principal, Record, Registry, Submission,
        projection::Directories,
    },
};
use super::{
    Env, Fence, Gateway, INVALID, NOT_FOUND, Outcome, Output, UNAVAILABLE, now, open,
    parse_bounded_json, secret, service_key, sign,
};
use crate::account_service::managed::control::{ANSWER, Answer, COMMAND, Kind, Message};
use serde::Deserialize;
use wasm_bindgen::prelude::*;

pub(super) mod platform;

#[wasm_bindgen(module = "/platform/account_registry.mjs")]
extern "C" {
    #[wasm_bindgen(catch,js_name=readRegistry)]
    fn read_registry(
        state: &JsValue,
        env: &JsValue,
        revision: &str,
        digest: &str,
        enabled: bool,
    ) -> Result<String, JsValue>;
    #[wasm_bindgen(catch,js_name=saveRegistry)]
    fn save_registry(
        state: &JsValue,
        env: &JsValue,
        revision: &str,
        digest: &str,
        previous: &str,
        head: &str,
        image: &str,
        lease: &str,
    ) -> Result<(), JsValue>;
    #[wasm_bindgen(catch,js_name=checkControlBinding)]
    fn check_binding(env: &JsValue, binding: &str, opening: bool) -> Result<(), JsValue>;
    #[wasm_bindgen(catch,js_name=siteControl)]
    async fn site_control(env: &JsValue, binding: &str, wire: &str) -> Result<String, JsValue>;
}

pub(super) struct Config {
    pub inventory: String,
    pub directories: String,
}

impl Config {
    pub(super) fn read(env: &Env) -> Outcome<Option<Self>> {
        let field = |name: &str| js_sys::Reflect::get(env, &name.into()).map_err(|_| INVALID);
        let inventory = field("ACCOUNT_REGISTRY_INVENTORY")?;
        let directories = field("ACCOUNT_REGISTRY_DIRECTORIES")?;
        if inventory.is_undefined() && directories.is_undefined() {
            return if field("ACCOUNT_REGISTRY_BOOTSTRAP")?.is_undefined() {
                Ok(None)
            } else {
                Err(INVALID)
            };
        }
        Ok(Some(Self {
            inventory: inventory.as_string().ok_or(INVALID)?,
            directories: directories.as_string().ok_or(INVALID)?,
        }))
    }
}

pub(super) struct Store {
    pub(super) state: Registry,
    previous: String,
    dirs: Directories,
}

impl Store {
    pub(super) fn shares_key(&self, env: &Env, key: &str) -> bool {
        self.state.bindings().any(|binding| {
            ["_KEY", "_CONTROL_KEY"]
                .iter()
                .any(|suffix| secret(env, &format!("{binding}{suffix}")).as_deref() == Some(key))
        })
    }

    pub(super) fn load(
        raw: &JsValue,
        env: &Env,
        fence: &Fence,
        catalog: &mut Catalog,
        config: Option<Config>,
    ) -> Outcome<Option<Self>> {
        let previous = read_registry(
            raw,
            env,
            &fence.revision.to_string(),
            &fence.digest,
            config.is_some(),
        )
        .map_err(|_| UNAVAILABLE)?;
        let Some(config) = config else {
            return Ok(None);
        };
        let mut policy = Policy::load(catalog, config.inventory.as_bytes()).map_err(|_| INVALID)?;
        policy.set_approval(secret(env, model::replacement::APPROVAL));
        let dirs = Directories::load(&config.directories, &policy, catalog).map_err(|_| INVALID)?;
        let state = if previous.is_empty() {
            // This provisional value has no authority to dispatch. Its first
            // reservation and the unused-actor proof commit in one transaction.
            Registry::provision(policy)
        } else {
            let (digest, image) = previous.split_once('\n').ok_or(UNAVAILABLE)?;
            let head = blake3::Hash::from_hex(digest).map_err(|_| UNAVAILABLE)?;
            Registry::load(
                policy,
                image.as_bytes(),
                &Checkpoint(*head.as_bytes()),
                now(),
            )
            .map_err(|_| UNAVAILABLE)?
        };
        state.project(catalog, &dirs).map_err(|_| UNAVAILABLE)?;
        let mut store = Self {
            state,
            previous,
            dirs,
        };
        if !store.previous.is_empty() {
            store.commit(raw, env, fence)?;
        }
        Ok(Some(store))
    }

    fn commit(&mut self, raw: &JsValue, env: &Env, fence: &Fence) -> Outcome<()> {
        let (bytes, checkpoint) = self.state.snapshot().map_err(|_| UNAVAILABLE)?;
        let head = blake3::Hash::from_bytes(checkpoint.0).to_hex();
        let image = String::from_utf8(bytes).map_err(|_| UNAVAILABLE)?;
        let next = format!("{head}\n{image}");
        if next != self.previous {
            let lease = if self.previous.is_empty() {
                super::required(env, "ACCOUNT_REGISTRY_BOOTSTRAP")?
            } else {
                String::new()
            };
            save_registry(
                raw,
                env,
                &fence.revision.to_string(),
                &fence.digest,
                &self.previous,
                &head,
                &image,
                &lease,
            )
            .map_err(|_| UNAVAILABLE)?;
            self.previous = next;
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    // Only the separately confirmed operator form constructs this variant.
    #[serde(skip)]
    Initialize {
        command: Command,
    },
    Submit {
        revision: u64,
        command: Command,
    },
    Lookup {
        revision: u64,
        environment: String,
        operation_id: String,
    },
}

fn reject(e: model::Error) -> &'static str {
    match e {
        model::Error::Denied => "admin_forbidden",
        model::Error::Configuration | model::Error::History => UNAVAILABLE,
        _ => "request_denied",
    }
}

fn lookup<'a>(state: &'a Registry, actor: &Principal, c: &Command) -> Outcome<&'a Record> {
    state
        .lookup(actor, &c.environment, &c.operation_id, now())
        .map_err(reject)
}

struct Delivery {
    binding: String,
    key: String,
    message: Message,
    wire: String,
}

struct Exchange<'a> {
    raw: &'a JsValue,
    env: &'a Env,
    actor: &'a Principal,
    record: &'a Record,
}

impl Exchange<'_> {
    // No borrow or transaction across an await serves as a lock. Re-read
    // authorization, journal and deployment immediately before every send
    // and again after authenticating the response.
    fn current(&self) -> Outcome<Gateway> {
        let gateway = Gateway::load(self.raw, self.env)?;
        let state = &gateway.registry.as_ref().ok_or(UNAVAILABLE)?.state;
        let current = lookup(state, self.actor, &self.record.intent.command)?;
        if current.intent != self.record.intent {
            return Err(UNAVAILABLE);
        }
        Ok(gateway)
    }

    async fn prepare(&self, gateway: &Gateway, kind: Kind) -> Outcome<Delivery> {
        let store = gateway.registry.as_ref().ok_or(UNAVAILABLE)?;
        let state = &store.state;
        let slot = state.destination(self.record).map_err(reject)?;
        let binding = &slot.binding;
        let opening = kind != Kind::Lookup
            && !matches!(self.record.intent.command.action, model::Action::Stop {});
        check_binding(self.env, binding, opening).map_err(|_| INVALID)?;
        if opening {
            service_key(
                self.env,
                &format!("{binding}_KEY"),
                store.dirs.pin(binding).map_err(reject)?,
            )
            .await?;
        }
        let key = service_key(
            self.env,
            &format!("{binding}_CONTROL_KEY"),
            &slot.service_key_sha256,
        )
        .await?;
        if secret(self.env, "ACCOUNT_GATEWAY_CSRF_KEY").as_ref() == Some(&key)
            || state.bindings().any(|b| {
                b != binding && secret(self.env, &format!("{b}_CONTROL_KEY")).as_ref() == Some(&key)
            })
            || state
                .bindings()
                .chain(
                    gateway
                        .catalog
                        .0
                        .environments
                        .iter()
                        .map(|e| e.binding.as_str()),
                )
                .any(|b| secret(self.env, &format!("{b}_KEY")).as_ref() == Some(&key))
        {
            return Err(INVALID);
        }
        let checked_at = now();
        let message = Message {
            kind,
            gateway: gateway.catalog.0.origin.clone(),
            nonce: crate::native::nonce()?,
            actor: self.actor.clone(),
            record: self.record.clone(),
            checked_at,
            expires_at_unix: self
                .actor
                .expires_at_unix
                .min(checked_at.saturating_add(30)),
        };
        let body = serde_json::to_string(&message).map_err(|_| UNAVAILABLE)?;
        let wire = sign(&key, COMMAND, &body).await.map_err(|_| UNAVAILABLE)?;
        if wire.len() > 16384 {
            return Err(INVALID);
        }
        Ok(Delivery {
            binding: binding.clone(),
            key,
            message,
            wire,
        })
    }

    // An attestation mismatch must not strand a reservation. Only a signed
    // readiness response can pass this check. It never confirms a commit.
    async fn preflight(&self, gateway: &Gateway) -> Outcome<()> {
        let d = self.prepare(gateway, Kind::Preflight).await?;
        let response = site_control(self.env, &d.binding, &d.wire)
            .await
            .map_err(|_| UNAVAILABLE)?;
        let body = open(&d.key, ANSWER, &response)
            .await
            .map_err(|_| UNAVAILABLE)?;
        let answer: Answer = parse_bounded_json(body.as_bytes(), 32768).map_err(|_| UNAVAILABLE)?;
        if answer.message != d.message
            || answer.outcome.is_some()
            || now() >= d.message.expires_at_unix
        {
            return Err(UNAVAILABLE);
        }
        Ok(())
    }

    async fn send(&self, delivery: Delivery) -> Outcome<()> {
        let Delivery {
            binding,
            key,
            message,
            wire,
        } = delivery;
        let response = site_control(self.env, &binding, &wire)
            .await
            .map_err(|_| UNAVAILABLE)?;
        let body = open(&key, ANSWER, &response)
            .await
            .map_err(|_| UNAVAILABLE)?;
        let answer: Answer = parse_bounded_json(body.as_bytes(), 32768).map_err(|_| UNAVAILABLE)?;
        let mut current = self.current()?;
        if answer.message != message || now() >= message.expires_at_unix {
            return Err(UNAVAILABLE);
        }
        let Some(outcome @ model::Outcome::Confirmed { .. }) = answer.outcome else {
            return Err(UNAVAILABLE);
        };
        let store = current.registry.as_mut().ok_or(UNAVAILABLE)?;
        store
            .state
            .reconcile(
                self.actor,
                model::Reply {
                    intent: message.record.intent,
                    outcome,
                },
                now(),
            )
            .map_err(reject)?;
        store.commit(self.raw, self.env, &current.fence)
    }
}

pub(super) async fn dispatch(
    raw: &JsValue,
    env: &Env,
    gateway: Gateway,
    subject: String,
    expires_at_unix: u64,
    body: &str,
) -> Outcome<Output> {
    let request: Request =
        parse_bounded_json(body.as_bytes(), 16384).map_err(|_| "invalid_arguments")?;
    let revision = match &request {
        Request::Initialize { .. } => return Err(INVALID),
        Request::Submit { revision, .. } | Request::Lookup { revision, .. } => *revision,
    };
    let actor = Principal {
        subject,
        issuer: gateway.catalog.0.issuer.clone(),
        revision,
        expires_at_unix,
    };
    let receipt = execute(raw, env, gateway, actor, request).await?;
    Ok(Output {
        status: receipt.status(),
        body: serde_json::to_string(&receipt).map_err(|_| UNAVAILABLE)?,
        html: false,
    })
}

#[derive(serde::Serialize)]
struct Receipt {
    environment: String,
    operation_id: String,
    phase: model::Phase,
    confirmed_version: Option<u64>,
}
impl Receipt {
    fn status(&self) -> u16 {
        if self.confirmed_version.is_some() {
            200
        } else {
            202
        }
    }
}

async fn execute(
    raw: &JsValue,
    env: &Env,
    mut gateway: Gateway,
    actor: Principal,
    request: Request,
) -> Outcome<Receipt> {
    let store = gateway.registry.as_mut().ok_or(NOT_FOUND)?;
    let (record, fresh) = match request {
        Request::Initialize { command } => {
            match store
                .state
                .initialize(&actor, command, now())
                .map_err(reject)?
            {
                Submission::Reserved(r) => (r.clone(), true),
                Submission::Existing(r) => (r.clone(), false),
            }
        }
        Request::Submit { command, .. } => {
            match store.state.submit(&actor, command, now()).map_err(reject)? {
                Submission::Reserved(r) => (r.clone(), true),
                Submission::Existing(r) => (r.clone(), false),
            }
        }
        Request::Lookup {
            environment,
            operation_id,
            ..
        } => (
            store
                .state
                .lookup(&actor, &environment, &operation_id, now())
                .map_err(reject)?
                .clone(),
            false,
        ),
    };
    let exchange = Exchange {
        raw,
        env,
        actor: &actor,
        record: &record,
    };
    if !matches!(record.outcome, model::Outcome::Confirmed { .. }) {
        // Finish all fallible local preflight before reserving a slot.
        if fresh
            && model::replacement::reserved(&record.intent.command.environment)
            && matches!(record.intent.command.action, model::Action::Create { .. })
        {
            exchange.preflight(&gateway).await?;
        }
        let delivery = exchange
            .prepare(&gateway, if fresh { Kind::Apply } else { Kind::Lookup })
            .await?;
        let current = Gateway::load(raw, env)?.registry.ok_or(UNAVAILABLE)?;
        let store = gateway.registry.as_mut().ok_or(UNAVAILABLE)?;
        let c = &record.intent.command;
        if now() >= delivery.message.expires_at_unix || lookup(&store.state, &actor, c)? != &record
        {
            return Err(UNAVAILABLE);
        }
        if fresh {
            if model::replacement::reserved(&c.environment)
                && matches!(c.action, model::Action::Create { .. })
                && actor.expires_at_unix <= now().saturating_add(30)
            {
                return Err(UNAVAILABLE);
            }
            if current.previous != store.previous {
                return Err("request_denied");
            }
            store.state.check_apply_lease(c, now()).map_err(reject)?;
            store.commit(raw, env, &gateway.fence)?;
        } else if lookup(&current.state, &actor, c)? != &record {
            return Err(UNAVAILABLE);
        }
        // No await between CAS and dispatch. Transport failure is ambiguous.
        // A subsequent submission can only read back this same intent.
        let _ = exchange.send(delivery).await;
    }
    let state = exchange.current()?.registry.ok_or(UNAVAILABLE)?.state;
    let c = &record.intent.command;
    let result = lookup(&state, &actor, c)?;
    let phase = state.phase(&actor, &c.environment, now()).map_err(reject)?;
    let version = match result.outcome {
        model::Outcome::Confirmed { version, .. } => Some(version),
        _ => None,
    };
    Ok(Receipt {
        environment: c.environment.clone(),
        operation_id: c.operation_id.clone(),
        phase,
        confirmed_version: version,
    })
}
