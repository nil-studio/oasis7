use super::super::crypto::is_lower_hex_32;
use super::*;

pub(super) fn ensure_checkpoint(
    state: &BftSignerStateV3,
    expected_revision: u64,
    expected_state_digest: &str,
    msg: &'static str,
) -> Result<(), BftSignerErrorV3> {
    if state.revision != expected_revision || state.state_digest != expected_state_digest {
        return Err(invalid(msg));
    }
    Ok(())
}

pub(super) fn ensure_revision(
    state: &BftSignerStateV3,
    expected_revision: u64,
    msg: &'static str,
) -> Result<(), BftSignerErrorV3> {
    if state.revision != expected_revision {
        return Err(invalid(msg));
    }
    Ok(())
}

pub(super) fn validate_snapshot_shape(
    snapshot: &BftSignerBackendSnapshotV3,
    credential: Option<&BftSignerLeaseCredentialV3>,
    expected_token_digest: Option<&str>,
) -> Result<(), BftSignerErrorV3> {
    if snapshot.lease_generation == 0 || snapshot.protected_time_floor_ms < 0 {
        return Err(invalid("BFT V3 backend snapshot generation or time floor"));
    }
    if !snapshot.lease_token_digest.is_empty() && !is_lower_hex_32(&snapshot.lease_token_digest) {
        return Err(invalid("BFT V3 backend lease token digest is noncanonical"));
    }
    if let Some(expected) = expected_token_digest
        && snapshot.lease_token_digest != expected
    {
        return Err(invalid("BFT V3 backend snapshot lease token mismatch"));
    }
    if let Some(credential) = credential
        && credential.generation != snapshot.lease_generation
    {
        return Err(invalid(
            "BFT V3 backend snapshot generation differs from lease",
        ));
    }
    Ok(())
}

pub(super) fn require_session_lease<'a>(
    session: &'a BftSignerSessionV3,
    request_lease: &'a Option<BftSignerLeaseCredentialV3>,
) -> Result<&'a BftSignerLeaseCredentialV3, BftSignerErrorV3> {
    let lease = request_lease
        .as_ref()
        .ok_or_else(|| invalid("BFT V3 command requires an active lease"))?;
    if session.lease.as_ref() != Some(lease) {
        return Err(invalid("BFT V3 lease is not bound to this TCP session"));
    }
    Ok(lease)
}

pub(super) fn lease_digest(token: &str) -> Result<String, BftSignerErrorV3> {
    super::super::crypto::validate_lease_token(token)?;
    digest_hex(BFT_SIGNER_LEASE_DOMAIN_V3, &token)
}

pub(super) fn rejected_reply(runtime: &BftSignerServiceRuntimeV3, message: String) -> ReplyDataV3 {
    let (revision, state_digest) = runtime
        .verified
        .as_ref()
        .map(|verified| (verified.state.revision, verified.state.state_digest.clone()))
        .unwrap_or_default();
    ReplyDataV3 {
        result: BftSignerReplyKindV3::Rejected {
            message: bounded_message(message),
        },
        checkpoint: None,
        lease_token: None,
        generation: runtime.observed_generation,
        revision,
        state_digest,
    }
}

pub(super) fn bounded_message(message: String) -> String {
    const MAX_ERROR_BYTES: usize = 512;
    if message.len() <= MAX_ERROR_BYTES {
        message
    } else {
        let mut end = MAX_ERROR_BYTES;
        while !message.is_char_boundary(end) {
            end -= 1;
        }
        message[..end].to_string()
    }
}

pub(super) fn random_nonce() -> Result<String, BftSignerErrorV3> {
    super::super::crypto::random_nonce_hex(
        "BFT V3 CSPRNG unavailable",
        "BFT V3 provider currently requires a Unix CSPRNG implementation",
    )
}
