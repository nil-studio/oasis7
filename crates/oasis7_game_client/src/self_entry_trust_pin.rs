//! HTTPS TOFU `/entry/discovery` trust-pin persistence and cold-entry plan verification.
use super::*;

/// Discovers `/entry/discovery` and persists or verifies the immutable TOFU
/// trust pin in `state_dir/trust-pin.v1.json`.
pub fn pin_or_verify_trust(
    state_dir: &Path,
    endpoint: &str,
    explicit_pin: Option<&TrustPinV1>,
) -> Result<TrustPinV1, String> {
    pin_or_verify_trust_inner(state_dir, endpoint, explicit_pin, None, None, None, false)
}

#[cfg(test)]
pub(crate) fn pin_or_verify_trust_with_test_loopback(
    state_dir: &Path,
    endpoint: &str,
    explicit_pin: Option<&TrustPinV1>,
    audience_override: Option<&str>,
    test_loopback: bool,
) -> Result<TrustPinV1, String> {
    pin_or_verify_trust_inner(
        state_dir,
        endpoint,
        explicit_pin,
        None,
        None,
        audience_override,
        test_loopback,
    )
}

pub(super) fn pin_or_verify_trust_inner(
    state_dir: &Path,
    endpoint: &str,
    explicit_pin: Option<&TrustPinV1>,
    expected_service_public_key: Option<&str>,
    connect_proxy: Option<&str>,
    audience_override: Option<&str>,
    test_loopback: bool,
) -> Result<TrustPinV1, String> {
    let dir = private_storage::open_root(state_dir)?;
    match dir.symlink_metadata(Path::new(TRUST_PIN_FILE)) {
        Ok(_) => {
            let pinned: TrustPinV1 = read_private_json(&dir, TRUST_PIN_FILE)?;
            pinned.validate(test_loopback)?;
            if pinned.endpoint != endpoint {
                return Err("action_required: endpoint differs from immutable trust pin".into());
            }
            if let Some(expected_key) = expected_service_public_key
                && pinned.world_service_public_key != expected_key
            {
                return Err(
                    "action_required: service public key differs from immutable TOFU pin".into(),
                );
            }
            if let Some(explicit) = explicit_pin
                && explicit != &pinned
            {
                return Err(
                    "action_required: explicit trust pin differs from immutable TOFU pin".into(),
                );
            }
            let live = discover_trust_pin(
                &pinned.endpoint,
                Some(&pinned.audience),
                connect_proxy,
                test_loopback,
            )?;
            if live != pinned {
                return Err(
                    "action_required: entry discovery drifted from immutable trust pin".into(),
                );
            }
            Ok(pinned)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            // Never silently create a TOFU pin inside an already-initialized
            // directory (only the machine seal itself may pre-exist).
            for entry in dir
                .entries()
                .map_err(|_| "self-entry state directory unreadable")?
            {
                let entry = entry.map_err(|_| "self-entry state directory unreadable")?;
                if entry.file_name().to_str() != Some(machine_seal::SEAL_FILE_NAME) {
                    return Err(
                        "action_required: trust pin missing in initialized self-entry directory"
                            .into(),
                    );
                }
            }
            let discovered =
                discover_trust_pin(endpoint, audience_override, connect_proxy, test_loopback)?;
            if let Some(expected_key) = expected_service_public_key
                && discovered.world_service_public_key != expected_key
            {
                return Err(
                    "action_required: entry discovery service public key differs from explicit pin"
                        .into(),
                );
            }
            if let Some(explicit) = explicit_pin {
                explicit.validate(test_loopback)?;
                if explicit != &discovered {
                    return Err(
                        "action_required: entry discovery differs from explicit trust pin".into(),
                    );
                }
            }
            let bytes =
                serde_json::to_vec_pretty(&discovered).map_err(|_| "trust pin encoding failed")?;
            if bytes.len() > MAX_SELF_METADATA_BYTES {
                return Err("trust pin exceeds size bound".into());
            }
            private_storage::publish_immutable(&dir, TRUST_PIN_FILE, &bytes)?;
            let winner: TrustPinV1 = read_private_json(&dir, TRUST_PIN_FILE)?;
            if winner != discovered {
                return Err("action_required: concurrent trust pin mismatch".into());
            }
            Ok(winner)
        }
        Err(_) => Err("trust pin filesystem operation failed".into()),
    }
}

pub(super) fn discover_trust_pin(
    endpoint: &str,
    audience_override: Option<&str>,
    connect_proxy: Option<&str>,
    test_loopback: bool,
) -> Result<TrustPinV1, String> {
    validate_endpoint(endpoint, test_loopback)?;
    let client = crate::identity_client::hosted_http_client(endpoint, connect_proxy)?;
    let pending = client.get(format!("{endpoint}{IDENTITY_PREFIX}/entry/discovery"));
    let response = crate::request_deadline::bound(pending, Duration::from_secs(10))?
        .send()
        .map_err(|_| "entry discovery unavailable")?;
    if response.status() != reqwest::StatusCode::OK {
        return Err(crate::identity_client::discovery_status_error(
            "entry discovery",
            &response,
        ));
    }
    let mut bytes = Vec::new();
    response
        .take(MAX_SELF_METADATA_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "entry discovery unavailable")?;
    if bytes.len() > MAX_SELF_METADATA_BYTES {
        return Err("entry discovery exceeds bound".into());
    }
    let value: Value =
        oasis7_agent_api::game::parse_request(&bytes).map_err(|_| "invalid entry discovery")?;
    if value["api_version"] != 2
        || value["ok"] != true
        || value["schema_revision"] != 1
        || !value["phase_capabilities"].is_object()
        || !value["runtime_profiles"].is_array()
    {
        return Err("entry discovery schema mismatch".into());
    }
    for phase in [
        "machine_registration",
        "participant_registration",
        "owner_control",
        "executor_control",
    ] {
        if value["phase_capabilities"][phase] != true {
            return Err("unsupported: entry discovery missing required phase capability".into());
        }
    }
    let identity_service_id = value["identity"]["service_id"]
        .as_str()
        .ok_or("entry discovery missing identity service_id")?
        .to_owned();
    let environment_id = value["identity"]["environment_id"]
        .as_str()
        .ok_or("entry discovery missing identity environment_id")?
        .to_owned();
    let epoch_str = value["identity"]["instance_epoch"]
        .as_str()
        .ok_or("entry discovery missing identity instance_epoch")?;
    let epoch: u64 = epoch_str
        .parse()
        .map_err(|_| "entry discovery invalid identity instance_epoch")?;
    let world: WorldIdentity = serde_json::from_value(value["world"].clone())
        .map_err(|_| "entry discovery invalid world identity")?;
    let world_service_public_key = value["world_service_public_key"]
        .as_str()
        .ok_or("entry discovery missing world_service_public_key")?
        .to_owned();

    let audience = match audience_override {
        Some(a) => a.to_owned(),
        None => endpoint.to_owned(),
    };
    let pin = TrustPinV1 {
        endpoint: endpoint.to_owned(),
        audience,
        identity_service_id,
        environment_id,
        identity_instance_epoch: DecimalU64(epoch),
        world,
        world_service_public_key,
    };
    pin.validate(test_loopback)?;
    Ok(pin)
}

pub(super) fn verify_plan_matches_pin(
    plan: &ColdEntryPlan,
    pin: &TrustPinV1,
) -> Result<(), String> {
    if plan.entry.identity.endpoint != pin.endpoint
        || plan.entry.identity.audience != pin.audience
        || plan.entry.identity.identity_service_id != pin.identity_service_id
        || plan.entry.identity.environment_id != pin.environment_id
        || plan.entry.identity_instance_epoch != pin.identity_instance_epoch
        || plan.entry.world != pin.world
        || plan.entry.trusted_world_service_key != pin.world_service_public_key
    {
        return Err(
            "action_required: stored cold-entry plan differs from immutable trust pin".into(),
        );
    }
    Ok(())
}

pub(super) fn validate_endpoint(endpoint: &str, test_loopback: bool) -> Result<(), String> {
    let url = reqwest::Url::parse(endpoint).map_err(|_| "invalid self-entry endpoint")?;
    let loopback = cfg!(test)
        && test_loopback
        && url.scheme() == "http"
        && url.host_str().is_some_and(|h| {
            h.parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
        });
    if (!loopback && url.scheme() != "https")
        || url.origin().ascii_serialization() != endpoint
        || url.query().is_some()
        || url.fragment().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("self-entry endpoint must be an exact trusted HTTPS origin".into());
    }
    Ok(())
}

pub(super) fn validate_ed25519_public_key(hex_key: &str) -> Result<(), String> {
    if hex_key.len() != 64
        || !hex_key
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err("noncanonical world service public key".into());
    }
    let bytes: [u8; 32] = hex::decode(hex_key)
        .map_err(|_| "invalid world service public key")?
        .try_into()
        .map_err(|_| "invalid world service public key")?;
    let vk = ed25519_dalek::VerifyingKey::from_bytes(&bytes)
        .map_err(|_| "invalid world service public key")?;
    if vk.is_weak() {
        return Err("weak world service public key rejected".into());
    }
    Ok(())
}
