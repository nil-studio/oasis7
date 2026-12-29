//! Optional operator binding, separate from platform control and directory writes.
//! Requests select an immutable deployment, never caller names or bearer values.
use super::*;
use crate::account_service::state::consumers::Publication;

const COMMAND: &str = "oasis7.accounts.issuance.request.v1";
const ANSWER: &str = "oasis7.accounts.issuance.result.v1";

#[wasm_bindgen(module = "/platform/environment_rpc.mjs")]
extern "C" {
    #[wasm_bindgen(catch, js_name = issuanceDigest)]
    async fn digest(settings: &str) -> std::result::Result<String, JsValue>;
}

pub(super) const CONSUMERS: &str = "ACCOUNT_SITE_CONSUMERS";

fn staged(env: &Env) -> Result<(String, Publication)> {
    let raw = required(env, CONSUMERS)?;
    let batch = parse_bounded_json(raw.as_bytes(), 8192).map_err(|_| UNKNOWN)?;
    Ok((raw, batch))
}

pub(in crate::account_service::managed) fn deployed_versions(
    env: &Env,
    active: &Publication,
) -> Result<BTreeMap<String, u64>> {
    let (_, current) = staged(env).map_err(|_| "unauthorized")?;
    if current != *active {
        return Err("unauthorized");
    }
    Ok(current.versions)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Command {
    kind: Kind,
    actor_id: String,
    environment: String,
    service_id: String,
    release: String,
    revision: u64,
    lifecycle_version: u64,
    generation: u64,
    settings_sha256: String,
    nonce: String,
    checked_at: u64,
    expires_at_unix: u64,
}

// Use the same bytes for issue, management, MCP and restore. Restoration
// needs the metadata of the previous batch, never its retired bearer values.
pub(super) fn policy(env: &Env, site: &Site, candidate: Option<&Publication>) -> Result<String> {
    let raw = template(env, site)?;
    let Some(batch) = candidate else {
        return Ok(raw);
    };
    let mut config = Config::site_policy(&raw)?;
    if batch.generation <= config.generation || batch.credentials.is_empty() {
        return Err(UNKNOWN);
    }
    config.generation = batch.generation;
    config.credentials.clone_from(&batch.credentials);
    let raw = serde_json::to_string(&config).map_err(|_| UNKNOWN)?;
    Config::site_policy(&raw)?;
    Ok(raw)
}

impl Command {
    fn authorize(&self, local: &Local, batch: &Publication, at: u64) -> Result<()> {
        let a = &local.settings.authority;
        if !a.keys_ready
            || self.actor_id != local.proof.actor_id
            || self.service_id != a.service_id
            || self.release != local.proof.release
            || self.revision != a.revision
            || self.generation != batch.generation
            || !a.environments.contains(&self.environment)
            || self.lifecycle_version % 2 != 1
            || !key(&self.nonce)
            || self.nonce.bytes().all(|b| b == b'0')
            || self.checked_at < local.proof.drained_at
            || self.checked_at > at
            || self.expires_at_unix <= at
            || self.expires_at_unix > self.checked_at.saturating_add(30)
        {
            return Err(UNKNOWN);
        }
        Ok(())
    }
}

fn deadline(config: &Config, env: &Env, issuer: &str, expires: u64) -> Result<u64> {
    let directory = required(env, "ACCOUNT_DIRECTORY_KEY")?;
    let platform = required(env, "ACCOUNT_PLATFORM_KEY")?;
    let vault = kek_hex(env, config).ok_or(UNKNOWN)?;
    let keys = [
        directory.as_str(),
        platform.as_str(),
        vault.as_str(),
        issuer,
    ];
    for (i, material) in keys.iter().enumerate() {
        if !key(material) || material.bytes().all(|b| b == b'0') || keys[..i].contains(material) {
            return Err(UNKNOWN);
        }
    }
    let mut until = expires.min(config.expires_at_unix);
    for c in &config.credentials {
        let value = required(env, &c.token_secret)?;
        if !c.token_secret.starts_with("ACCOUNT_SERVICE_CONSUMER_")
            || keys.contains(&value.as_str())
            || value.bytes().all(|b| b == b'0')
        {
            return Err(UNKNOWN);
        }
        until = until.min(c.expires_at_unix);
    }
    Ok(until)
}

pub(in crate::account_service) async fn handle(
    raw: &JsValue,
    env: &Env,
    req: &Request,
) -> Result<String> {
    let proof = control_binding(env)?.ok_or(UNKNOWN)?;
    let local = Local::read(env, &proof)?;
    if !local.settings.versions.is_empty()
        || !occupied(raw, env, &local.proof.actor_id).map_err(|_| UNKNOWN)?
    {
        return Err(UNKNOWN);
    }
    let (metadata, batch) = staged(env)?;
    let issuer = service_key(env, "ACCOUNT_ISSUANCE_KEY", &batch.issuer_key_sha256).await?;
    let wire = crate::platform::bounded(req.inner(), 4096, js_sys::Date::now() + 5000.0)
        .await
        .map_err(|_| UNKNOWN)?
        .as_string()
        .ok_or(UNKNOWN)?;
    let payload = open(&issuer, COMMAND, &wire).await.map_err(|_| UNKNOWN)?;
    let msg: Command = parse_bounded_json(payload.as_bytes(), 4000).map_err(|_| UNKNOWN)?;
    msg.authorize(&local, &batch, now())?;
    if digest(&metadata).await.map_err(|_| UNKNOWN)? != msg.settings_sha256 {
        return Err(UNKNOWN);
    }
    let authority = &local.settings.authority;
    service_key(
        env,
        "ACCOUNT_PLATFORM_KEY",
        &authority.slot.service_key_sha256,
    )
    .await?;
    verify_directory(
        raw,
        env,
        &msg.service_id,
        &msg.environment,
        msg.lifecycle_version,
    )
    .await?;

    // No awaits between the final authority check and the original four-row CAS.
    // Missing records never enter the allocation path.
    let at = now();
    msg.authorize(&local, &batch, at)?;
    let previous = Rows::read(raw)?;
    // Neither issuance nor lookup may advance the global control revision.
    let anchor = previous.anchor()?;
    check_site(
        raw,
        env,
        &msg.actor_id,
        &msg.revision.to_string(),
        &local.digest,
        &anchor.journal,
    )
    .map_err(|_| UNKNOWN)?;
    if anchor.settings
        != blake3::hash(local.raw_settings.as_bytes())
            .to_hex()
            .as_str()
    {
        return Err(UNKNOWN);
    }
    let (site, book) = local.checked(&previous, at)?;
    let (calls, expiry) = site.original_limits().map_err(|_| UNKNOWN)?;
    if calls > authority.max_calls
        || expiry > authority.expires_at_unix
        || site.first().intent.command.environment != msg.environment
        || !matches!(site.latest().outcome,
            Outcome::Confirmed {version, enabled: true, ..} if version == msg.lifecycle_version)
    {
        return Err(UNKNOWN);
    }
    let policy = policy(env, &site, Some(&batch))?;
    let config = Config::site_policy(&policy)?;
    let deadline = deadline(&config, env, &issuer, msg.expires_at_unix)?;
    let deployment = Deployment {
        policy: &policy,
        versions: &batch.versions,
        secret: &|name| secret(env, name),
    };
    let next = match msg.kind {
        Kind::Preflight => return Err(UNKNOWN),
        Kind::Apply => {
            let issued = book.publish(&site, &deployment, batch.clone(), at)?;
            Some(Rows::snapshot(&site, &issued, &local.raw_settings)?)
        }
        Kind::Lookup => {
            if book.publication() != Some(&batch) {
                return Err(UNKNOWN);
            }
            book.verify_issue(&site, &deployment, at)?;
            None
        }
    };
    let tx = Transaction {
        id: &msg.actor_id,
        revision: msg.revision.to_string(),
        digest: &local.digest,
        nonce: &msg.nonce,
        expires: msg.expires_at_unix,
        deadline,
        unused_until: 0,
        previous: Some(&previous),
        next: next.as_ref(),
    };
    let input = serde_json::to_string(&tx).map_err(|_| UNKNOWN)?;
    commit(raw, env, &input).map_err(|_| UNKNOWN)?;
    let reply = sign(&issuer, ANSWER, &payload).await.map_err(|_| UNKNOWN)?;
    if now() >= deadline {
        return Err(UNKNOWN);
    }
    Ok(reply)
}
