//! Shared structural bounds, domain-separated preimage encoding, and canonical CBOR
//! decoding helpers for regular and bootstrap finality-key rotation materials.
use super::GovernanceAuthorizationV1;
use serde::{Serialize, de::DeserializeOwned};

pub(super) fn lower_hex(value: &str, length: usize) -> bool {
    value.len() == length
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(super) fn validate_rotation_identities(ids: &[&str]) -> Result<(), String> {
    for id in ids {
        if id.is_empty() || id.len() > 256 || id.trim() != *id {
            return Err("rotation identity bounds".into());
        }
    }
    Ok(())
}

pub(super) fn validate_rotation_key_material(
    old_public_key_hex: &str,
    new_public_key_hex: &str,
    additional_hex64: &[&str],
) -> Result<(), String> {
    if additional_hex64
        .iter()
        .any(|hex_val| !lower_hex(hex_val, 64))
        || !lower_hex(old_public_key_hex, 64)
        || !lower_hex(new_public_key_hex, 64)
        || old_public_key_hex == new_public_key_hex
    {
        return Err("rotation key encoding or unchanged key".into());
    }
    Ok(())
}

pub(super) fn validate_rotation_boundary_and_context(
    schema_version: u16,
    authorization: &GovernanceAuthorizationV1,
    expected_generation: u64,
    decision_height: u64,
    activation_height: u64,
    target_epoch: u64,
) -> Result<(), String> {
    authorization.validate()?;
    if schema_version != 1 || !authorization.signatures.is_empty() {
        return Err("rotation body version or signed controller context".into());
    }
    if expected_generation.checked_add(1).is_none()
        || authorization.parent_position.checked_add(1) != Some(decision_height)
        || decision_height.checked_add(2) != Some(activation_height)
        || target_epoch == 0
        || decision_height < authorization.valid_from_position
        || decision_height > authorization.valid_through_position
    {
        return Err("rotation generation or exact decision/activation boundary".into());
    }
    Ok(())
}

pub(super) fn checked_next_generation(expected_generation: u64) -> Result<u64, String> {
    expected_generation
        .checked_add(1)
        .ok_or_else(|| "rotation generation overflow".into())
}

pub(super) fn validate_outer_controller_context(
    inner: &GovernanceAuthorizationV1,
    outer: &GovernanceAuthorizationV1,
) -> Result<(), String> {
    outer.validate()?;
    if !outer.same_unsigned_context(inner) {
        return Err("rotation body differs from outer controller context".into());
    }
    Ok(())
}

pub(super) fn encode_domain_separated_signing_bytes<T: Serialize>(
    body: &T,
    domain_str: &str,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    let encoded = serde_cbor::to_vec(body).map_err(|_| "rotation body encoding")?;
    let domain = domain_str.as_bytes();
    let size = 16usize
        .checked_add(domain.len())
        .and_then(|v| v.checked_add(encoded.len()))
        .ok_or("rotation preimage size overflow")?;
    if size > max_bytes {
        return Err("rotation preimage byte capacity".into());
    }
    let mut output = Vec::with_capacity(size);
    output.extend_from_slice(&(domain.len() as u64).to_be_bytes());
    output.extend_from_slice(domain);
    output.extend_from_slice(&(encoded.len() as u64).to_be_bytes());
    output.extend_from_slice(&encoded);
    Ok(output)
}

pub(super) fn decode_canonical_bounded<T>(
    bytes: &[u8],
    max_bytes: usize,
    validate: fn(&T) -> Result<(), String>,
) -> Result<T, String>
where
    T: Serialize + DeserializeOwned,
{
    if bytes.len() > max_bytes {
        return Err("rotation body byte capacity".into());
    }
    let body: T = serde_cbor::from_slice(bytes).map_err(|_| "rotation body decoding")?;
    validate(&body)?;
    if serde_cbor::to_vec(&body).map_err(|_| "rotation body encoding")? != bytes {
        return Err("noncanonical rotation body".into());
    }
    Ok(body)
}

pub(super) fn validate_proof_shape<Role: PartialEq>(
    schema_version: u16,
    actual_role: Role,
    expected_role: Role,
    signature_hex: &str,
) -> Result<(), String> {
    if schema_version != 1 || actual_role != expected_role || !lower_hex(signature_hex, 128) {
        return Err("rotation proof role/version/signature encoding".into());
    }
    Ok(())
}
