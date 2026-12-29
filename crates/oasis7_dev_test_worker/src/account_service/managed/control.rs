//! Platform-only target endpoint. The binding and the trusted deployment
//! inventory are distinct from browser Access and directory credentials.
use super::*;
use crate::account_service::{
    admin::environments::{
        adapter::{open, service_key, sign, target::verify_directory},
        lifecycle::{
            Action, Outcome, Principal, Record, Slot,
            replacement::{APPROVAL, Approval},
            site::{Decision, Fresh, Reservation},
        },
    },
    config::{https_origin, key},
    platform::kek_hex,
};
use worker::Request;

pub(in crate::account_service) mod issuance;

pub(in crate::account_service) const COMMAND: &str = "oasis7.accounts.control.request.v1";
pub(in crate::account_service) const ANSWER: &str = "oasis7.accounts.control.result.v1";
const CONTROL: &str = "ACCOUNT_SITE_CONTROL";

#[wasm_bindgen(module = "/platform/site_control.mjs")]
extern "C" {
    #[wasm_bindgen(catch,js_name=controlOccupied)]
    fn occupied(raw: &JsValue, env: &JsValue, id: &str) -> std::result::Result<bool, JsValue>;
    #[wasm_bindgen(catch,js_name=checkControlSite)]
    fn check_site(
        raw: &JsValue,
        env: &JsValue,
        id: &str,
        revision: &str,
        digest: &str,
        journal: &str,
    ) -> std::result::Result<(), JsValue>;
    #[wasm_bindgen(catch,js_name=commitControlSite)]
    fn commit(raw: &JsValue, env: &JsValue, transaction: &str) -> std::result::Result<(), JsValue>;
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(in crate::account_service) enum Kind {
    Preflight,
    Apply,
    Lookup,
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(in crate::account_service) struct Message {
    pub kind: Kind,
    pub gateway: String,
    pub nonce: String,
    pub actor: Principal,
    pub record: Record,
    pub checked_at: u64,
    pub expires_at_unix: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::account_service) struct Answer {
    pub message: Message,
    pub outcome: Option<Outcome>,
}

// Trusted out-of-band release attestation, never part of the RPC. The
// operator must have drained older writers for this exact deployment and
// namespace before provision. The runtime verifies identity, not Cloudflare
// deployment history. A new allocation additionally needs a live unused lease.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Attestation {
    gateway: String,
    release: String,
    slot: Slot,
    actor_id: String,
    revision: u64,
    drained_at: u64,
    unused_until: Option<u64>,
}

struct Local {
    proof: Attestation,
    settings: Settings,
    raw_settings: String,
    digest: String,
}

fn required(env: &Env, name: &str) -> Result<String> {
    secret(env, name).filter(|s| !s.is_empty()).ok_or(UNKNOWN)
}

fn control_binding(env: &Env) -> Result<Option<String>> {
    let value = js_sys::Reflect::get(env, &JsValue::from_str(CONTROL)).map_err(|_| UNKNOWN)?;
    if value.is_undefined() {
        return Ok(None);
    }
    value
        .as_string()
        .filter(|s| !s.is_empty() && s.len() <= 8192)
        .map(Some)
        .ok_or(UNKNOWN)
}

impl Local {
    fn read(env: &Env, raw_proof: &str) -> Result<Self> {
        let raw_settings = configured(env)?.ok_or(UNKNOWN)?;
        let settings: Settings =
            parse_bounded_json(raw_settings.as_bytes(), 32768).map_err(|_| UNKNOWN)?;
        let proof: Attestation =
            parse_bounded_json(raw_proof.as_bytes(), 8192).map_err(|_| UNKNOWN)?;
        let authority = &settings.authority;
        if !https_origin(&proof.gateway)
            || proof.release != required(env, "ACCOUNT_SITE_RELEASE")?
            || proof.slot != authority.slot
            || !key(&proof.actor_id)
            || proof.revision != authority.revision
            || proof.drained_at == 0
            || proof.drained_at > now()
            || settings.minimum_version == 0
            || settings.versions.len() > 16
        {
            return Err(UNKNOWN);
        }
        let bytes = serde_json::to_vec(&(raw_proof, &raw_settings)).map_err(|_| UNKNOWN)?;
        Ok(Self {
            proof,
            settings,
            raw_settings,
            digest: blake3::hash(&bytes).to_hex().to_string(),
        })
    }

    fn authorize(&self, message: &Message, at: u64) -> Result<()> {
        let local = &self.settings.authority;
        local.authorize(&message.actor, at).map_err(|_| UNKNOWN)?;
        let intent = &message.record.intent;
        local.identity(intent, at).map_err(|_| UNKNOWN)?;
        if message.gateway != self.proof.gateway
            || !key(&message.nonce)
            || message.nonce.bytes().all(|c| c == b'0')
            || message.checked_at < intent.accepted_at
            || message.checked_at > at
            || message.expires_at_unix <= at
            || message.expires_at_unix > message.checked_at.saturating_add(30)
            || message.expires_at_unix > message.actor.expires_at_unix
            || (message.kind != Kind::Lookup
                && (message.actor.subject != intent.subject
                    || intent.revision != local.revision
                    || matches!(message.record.outcome, Outcome::Confirmed { .. })))
        {
            return Err(UNKNOWN);
        }
        Ok(())
    }

    fn checked(&self, rows: &Rows, at: u64) -> Result<(Site, Book)> {
        let anchor = rows.anchor()?;
        let (site, book) = rows.load(&self.settings.authority, &anchor, at)?;
        let Outcome::Confirmed { version, .. } = site.latest().outcome else {
            return Err(UNKNOWN);
        };
        if version < self.settings.minimum_version {
            return Err(UNKNOWN);
        }
        Ok((site, book))
    }
}

pub(in crate::account_service) fn separate_directory_key(
    env: &Env,
    pin: &str,
    material: &str,
) -> Result<()> {
    if let Some(proof) = control_binding(env)? {
        let local = Local::read(env, &proof)?;
        let config = Config::slot_template(&required(env, "ACCOUNT_SERVICE_POLICY")?)?;
        if pin == local.settings.authority.slot.service_key_sha256
            || required(env, "ACCOUNT_PLATFORM_KEY")? == material
            || kek_hex(env, &config).ok_or(UNKNOWN)? == material
        {
            return Err(UNKNOWN);
        }
    }
    Ok(())
}

fn template(env: &Env, site: &Site) -> Result<String> {
    let (calls, expiry) = site.original_limits().map_err(|_| UNKNOWN)?;
    let environment = &site.first().intent.command.environment;
    if secret(env, "ACCOUNT_SERVICE_ENVIRONMENT").is_some_and(|v| v != *environment) {
        return Err(UNKNOWN);
    }
    Config::bind_template(
        &required(env, "ACCOUNT_SERVICE_POLICY")?,
        environment,
        calls,
        expiry,
    )
}

// Every ordinary entry point resolves the same durable binding. Legacy and
// pre-bound deployments keep their exact policy bytes and explicit environment.
pub(in crate::account_service) fn inputs(
    raw: &JsValue,
    env: &Env,
) -> Result<(String, Option<String>)> {
    let Some(proof) = control_binding(env)? else {
        check_site(raw, env, "", "", "", "").map_err(|_| UNKNOWN)?;
        return Ok((
            required(env, "ACCOUNT_SERVICE_POLICY")?,
            secret(env, "ACCOUNT_SERVICE_ENVIRONMENT"),
        ));
    };
    let local = Local::read(env, &proof)?;
    let rows = Rows::read(raw)?;
    let anchor = rows.anchor()?;
    check_site(
        raw,
        env,
        &local.proof.actor_id,
        &local.proof.revision.to_string(),
        &local.digest,
        &anchor.journal,
    )
    .map_err(|_| UNKNOWN)?;
    let (site, book) = local.checked(&rows, now())?;
    Ok((
        issuance::policy(env, &site, book.publication())?,
        Some(site.first().intent.command.environment.clone()),
    ))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Transaction<'a> {
    id: &'a str,
    revision: String,
    digest: &'a str,
    nonce: &'a str,
    expires: u64,
    deadline: u64,
    unused_until: u64,
    previous: Option<&'a Rows>,
    next: Option<&'a Rows>,
}

struct Change {
    next: Option<Rows>,
    result: Option<Outcome>,
    deadline: u64,
}

fn prepare(
    local: &Local,
    env: &Env,
    msg: &Message,
    previous: Option<&Rows>,
    at: u64,
) -> Result<Change> {
    let authority = &local.settings.authority;
    let intent = &msg.record.intent;
    let proof = Reservation {
        record: &msg.record,
        checked_at: msg.checked_at,
        expires_at_unix: msg.expires_at_unix,
    };
    let mut deadline = msg.expires_at_unix;
    let (proposal, book) = if let Some(rows) = previous {
        let (site, b) = local.checked(rows, at)?;
        if msg.kind == Kind::Lookup {
            let result = site
                .lookup(authority, &msg.actor, intent, at)
                .map_err(|_| UNKNOWN)?
                .map(|r| r.outcome);
            return Ok(Change {
                next: None,
                result,
                deadline,
            });
        }
        match site
            .prepare(authority, &msg.actor, intent, &proof, at)
            .map_err(|_| UNKNOWN)?
        {
            Decision::Replay(record) => {
                return Ok(Change {
                    next: None,
                    result: Some(record.outcome),
                    deadline,
                });
            }
            Decision::Commit(proposal) => {
                let next = b.transition(&site, &proposal)?;
                if matches!(intent.command.action, Action::Restore {}) {
                    let policy = issuance::policy(env, &proposal.next, next.publication())?;
                    next.view(&proposal.next, &policy, at)?;
                    deadline =
                        deadline.min(proposal.next.original_limits().map_err(|_| UNKNOWN)?.1);
                }
                (*proposal, next)
            }
        }
    } else {
        if msg.kind == Kind::Lookup
            || local.settings.minimum_version != 1
            || secret(env, issuance::CONSUMERS).is_some()
            || !local.settings.versions.is_empty()
        {
            return Err(UNKNOWN);
        }
        let approval = Approval::read(secret(env, APPROVAL));
        if authority.replacement.is_some() {
            let until = approval.as_ref().ok_or(UNKNOWN)?.until;
            deadline = deadline
                .min(until)
                .min(local.proof.unused_until.ok_or(UNKNOWN)?);
            if msg.kind == Kind::Preflight
                && until.min(local.proof.unused_until.ok_or(UNKNOWN)?) <= at.saturating_add(30)
            {
                return Err(UNKNOWN);
            }
        }
        let fresh = Fresh {
            approval,
            unused_slot: &local.proof.slot,
            attested_revision: local.proof.revision,
            expires_at_unix: local.proof.unused_until.ok_or(UNKNOWN)?,
            existing_rows: 0,
            previous_checkpoint: None,
        };
        let p = authority
            .first_bind(&msg.actor, intent, &proof, fresh, at)
            .map_err(|_| UNKNOWN)?;
        let policy = template(env, &p.next)?;
        let book = Book::initialize(&p, &policy)?;
        deadline = deadline.min(p.next.original_limits().map_err(|_| UNKNOWN)?.1);
        (p, book)
    };
    let next = Rows::snapshot(&proposal.next, &book, &local.raw_settings)?;
    let result = Some(proposal.next.latest().outcome);
    Ok(Change {
        next: Some(next),
        result,
        deadline,
    })
}

pub(in crate::account_service) async fn handle(
    raw: &JsValue,
    env: &Env,
    req: &Request,
) -> Result<String> {
    let proof = control_binding(env)?.ok_or(UNKNOWN)?;
    let local = Local::read(env, &proof)?;
    let a = &local.settings.authority;
    let material = service_key(env, "ACCOUNT_PLATFORM_KEY", &a.slot.service_key_sha256).await?;
    if secret(env, "ACCOUNT_DIRECTORY_KEY").as_ref() == Some(&material) {
        return Err(UNKNOWN);
    }
    let wire = crate::platform::bounded(req.inner(), 16384, js_sys::Date::now() + 5000.0)
        .await
        .map_err(|_| UNKNOWN)?
        .as_string()
        .ok_or(UNKNOWN)?;
    let payload = open(&material, COMMAND, &wire).await.map_err(|_| UNKNOWN)?;
    let message: Message = parse_bounded_json(payload.as_bytes(), 15000).map_err(|_| UNKNOWN)?;
    local.authorize(&message, now())?;
    let intent = &message.record.intent;
    if message.kind != Kind::Lookup && !matches!(intent.command.action, Action::Stop {}) {
        let directory = verify_directory(
            raw,
            env,
            &a.service_id,
            &intent.command.environment,
            intent
                .command
                .expected_version
                .checked_add(1)
                .ok_or(UNKNOWN)?,
        )
        .await?;
        let raw_policy = required(env, "ACCOUNT_SERVICE_POLICY")?;
        let config = Config::slot_template(&raw_policy)?;
        let kek = kek_hex(env, &config).ok_or(UNKNOWN)?;
        if kek == directory || kek == material || kek.bytes().all(|v| v == b'0') {
            return Err(UNKNOWN);
        }
    }
    // All awaits precede final authorization and atomic SQL. The same actor
    // lock serializes directory changes, MCP usage and control operations.
    let at = now();
    local.authorize(&message, at)?;
    let previous = if occupied(raw, env, &local.proof.actor_id).map_err(|_| UNKNOWN)? {
        Some(Rows::read(raw)?)
    } else {
        None
    };
    if message.kind == Kind::Preflight && (previous.is_some() || a.replacement.is_none()) {
        return Err(UNKNOWN);
    }
    let change = prepare(&local, env, &message, previous.as_ref(), at)?;
    if message.kind == Kind::Preflight {
        let reply = serde_json::to_string(&Answer {
            message,
            outcome: None,
        })
        .map_err(|_| UNKNOWN)?;
        return sign(&material, ANSWER, &reply).await.map_err(|_| UNKNOWN);
    }
    let tx = Transaction {
        id: &local.proof.actor_id,
        revision: local.proof.revision.to_string(),
        digest: &local.digest,
        nonce: &message.nonce,
        expires: message.expires_at_unix,
        deadline: change.deadline,
        unused_until: local.proof.unused_until.unwrap_or_default(),
        previous: previous.as_ref(),
        next: change.next.as_ref(),
    };
    let input = serde_json::to_string(&tx).map_err(|_| UNKNOWN)?;
    commit(raw, env, &input).map_err(|_| UNKNOWN)?;
    let answer = Answer {
        message,
        outcome: change.result,
    };
    let reply = serde_json::to_string(&answer).map_err(|_| UNKNOWN)?;
    let wire = sign(&material, ANSWER, &reply).await.map_err(|_| UNKNOWN)?;
    local.authorize(&answer.message, now())?;
    Ok(wire)
}
