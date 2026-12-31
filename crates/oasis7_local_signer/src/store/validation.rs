use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine;
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use serde::{Deserialize, Serialize};

use super::{AuditRecord, RECORDS_DIR, Reservation, ResultManifest};
use crate::authorization::AuthorizedSign;
use crate::error::SignerError;
use crate::identity::{canonical_json, sha256_hex};
use crate::local_fs::{read_regular, reject_symlink_components};
use crate::protocol::{ExplicitNull, RESULT_SCHEMA, SignResult, validate_id};
use crate::types::{BatchGrant, InstallationConfig};

const MAX_CONTROL_BYTES: usize = 1024 * 1024;
pub(super) const MAX_RESULT_FILE_BYTES: usize = 1024 * 1024;

pub(super) fn parse_canonical_json<T: for<'de> Deserialize<'de> + Serialize>(
    bytes: &[u8],
) -> Result<T, SignerError> {
    let value: T = serde_json::from_slice(bytes).map_err(|_| SignerError::RecoveryRequired)?;
    if canonical_json(&value)? != bytes {
        return Err(SignerError::RecoveryRequired);
    }
    Ok(value)
}

pub(super) fn make_sign_result(
    authorized: &AuthorizedSign,
    public_key: &[u8; 32],
    signature: &[u8; 64],
    audit_digest: Option<String>,
) -> SignResult {
    SignResult {
        schema_version: RESULT_SCHEMA.to_owned(),
        request_id: authorized.request_id.clone(),
        operation_key: ExplicitNull(Some(authorized.operation_key.clone())),
        status: "committed".to_owned(),
        public_key_base64: ExplicitNull(Some(
            base64::engine::general_purpose::STANDARD.encode(public_key),
        )),
        signature_base64: ExplicitNull(Some(
            base64::engine::general_purpose::STANDARD.encode(signature),
        )),
        provider_attestation: ExplicitNull(None),
        audit_digest: ExplicitNull(audit_digest),
        error_code: ExplicitNull(None),
    }
}

pub(super) fn verify_response_signature(
    response: &SignResult,
    expected_public_key_sha256: &str,
    payload: &[u8],
) -> Result<(), SignerError> {
    if response.status != "committed" || response.error_code.0.is_some() {
        return Err(SignerError::RecoveryRequired);
    }
    let public_bytes = response
        .public_key_base64
        .0
        .as_deref()
        .ok_or(SignerError::RecoveryRequired)?;
    let signature_bytes = response
        .signature_base64
        .0
        .as_deref()
        .ok_or(SignerError::RecoveryRequired)?;
    let public_raw = base64::engine::general_purpose::STANDARD
        .decode(public_bytes)
        .map_err(|_| SignerError::RecoveryRequired)?;
    let signature_raw = base64::engine::general_purpose::STANDARD
        .decode(signature_bytes)
        .map_err(|_| SignerError::RecoveryRequired)?;
    let public: [u8; 32] = public_raw
        .as_slice()
        .try_into()
        .map_err(|_| SignerError::RecoveryRequired)?;
    if sha256_hex(&public) != expected_public_key_sha256 {
        return Err(SignerError::RecoveryRequired);
    }
    let signature =
        Signature::from_slice(&signature_raw).map_err(|_| SignerError::RecoveryRequired)?;
    let verifying = VerifyingKey::from_bytes(&public).map_err(|_| SignerError::RecoveryRequired)?;
    if verifying.is_weak() {
        return Err(SignerError::RecoveryRequired);
    }
    verifying
        .verify(payload, &signature)
        .map_err(|_| SignerError::RecoveryRequired)
}

pub(super) fn read_committed_result(
    record_dir: &Path,
    reservation: &Reservation,
) -> Result<(SignResult, String, String), SignerError> {
    let result_dir = record_dir.join("result");
    reject_symlink_components(&result_dir)?;
    let response_bytes = read_regular(&result_dir.join("response.json"), MAX_RESULT_FILE_BYTES)?;
    let audit_bytes = read_regular(&result_dir.join("audit.json"), MAX_RESULT_FILE_BYTES)?;
    let manifest_bytes = read_regular(&result_dir.join("manifest.json"), MAX_RESULT_FILE_BYTES)?;
    validate_committed_bytes(reservation, &response_bytes, &audit_bytes, &manifest_bytes)
}

pub(super) fn validate_committed_bytes(
    reservation: &Reservation,
    response_bytes: &[u8],
    audit_bytes: &[u8],
    manifest_bytes: &[u8],
) -> Result<(SignResult, String, String), SignerError> {
    let response: SignResult = parse_canonical_json(response_bytes)?;
    let audit: AuditRecord = parse_canonical_json(audit_bytes)?;
    let manifest: ResultManifest = parse_canonical_json(manifest_bytes)?;
    let response_sha = sha256_hex(response_bytes);
    let audit_sha = sha256_hex(audit_bytes);
    if manifest.schema_version != "oasis7.local_signer_result_manifest.v1"
        || manifest.request_key != reservation.request_key
        || manifest.fingerprint != reservation.fingerprint
        || manifest.response_sha256 != response_sha
        || manifest.audit_sha256 != audit_sha
        || audit.schema_version != "oasis7.local_signer_audit.v1"
        || audit.recorded_at == 0
        || audit.status != "committed"
        || audit.caller_uid != reservation.caller_uid
        || audit.signer_uid != reservation.signer_uid
        || audit.installation_id != reservation.installation_id
        || audit.deployment_id != reservation.deployment_id
        || audit.release_id != reservation.release_id
        || audit.worker_sha256 != reservation.worker_sha256
        || audit.policy_revision != reservation.policy_revision
        || audit.grant_id != reservation.grant_id
        || audit.request_key != reservation.request_key
        || audit.request_id != reservation.request_id
        || audit.operation_key != reservation.operation_key
        || audit.purpose != reservation.purpose
        || audit.signer_id != reservation.signer_id
        || audit.public_key_sha256 != reservation.public_key_sha256
        || audit.payload_sha256 != reservation.payload_sha256
        || audit.response_sha256 != audit_response_hash(&response)?
        || response.schema_version != RESULT_SCHEMA
        || response.request_id != reservation.request_id
        || response.operation_key.0.as_deref() != Some(reservation.operation_key.as_str())
        || response.audit_digest.0.as_deref() != Some(audit_sha.as_str())
        || response.status != "committed"
    {
        return Err(SignerError::RecoveryRequired);
    }
    Ok((response, audit_sha, response_sha))
}

pub(crate) fn validate_snapshot_record(
    request_key: &str,
    reservation_bytes: &[u8],
    result: Option<(&[u8], &[u8], &[u8])>,
    installation: &InstallationConfig,
    grants: &std::collections::BTreeMap<String, BatchGrant>,
) -> Result<(), SignerError> {
    let r: Reservation = parse_canonical_json(reservation_bytes)?;
    if r.schema_version != "oasis7.local_signer_reservation.v1"
        || r.installation_id != installation.installation_id
        || r.deployment_id != installation.deployment_id
        || r.signer_uid != installation.signer_uid
        || installation.caller(r.caller_uid).is_none()
        || r.request_key != request_key
        || r.status != "reserved"
        || r.not_before_ms >= r.expires_at_ms
        || !crate::key_management::supported_purpose(&r.purpose)
    {
        return Err(SignerError::RecoveryRequired);
    }
    for id in [
        &r.release_id,
        &r.policy_revision,
        &r.grant_id,
        &r.request_id,
        &r.signer_id,
    ] {
        validate_id(id).map_err(|_| SignerError::RecoveryRequired)?;
    }
    for hash in [
        &r.worker_sha256,
        &r.operation_key,
        &r.request_key,
        &r.fingerprint,
        &r.public_key_sha256,
        &r.payload_sha256,
    ] {
        crate::types::validate_sha256(hash).map_err(|_| SignerError::RecoveryRequired)?;
    }
    if crate::identity::request_key(
        &r.installation_id,
        &r.purpose,
        r.caller_uid,
        r.provider_id.0.as_deref(),
        &r.request_id,
    )? != r.request_key
    {
        return Err(SignerError::RecoveryRequired);
    }
    let g = grants
        .get(&r.grant_id)
        .ok_or(SignerError::RecoveryRequired)?;
    if g.caller_uid != r.caller_uid
        || g.policy_revision != r.policy_revision
        || g.not_before > r.not_before_ms
        || g.expires_at < r.expires_at_ms
        || g.network_id != r.context.network_id
        || g.task_uid != r.context.task_uid
        || g.source_head_oid != r.context.source_head_oid
        || r.context.deployment_id != r.deployment_id
        || !g.items.iter().any(|item| {
            item.operation_key == r.operation_key
                && item.payload_sha256 == r.payload_sha256
                && item.purpose == r.purpose
                && item.signer_id == r.signer_id
                && item.public_key_sha256 == r.public_key_sha256
                && item.provider_id == r.provider_id
                && item.protocol_bindings == r.context.protocol_context
        })
    {
        return Err(SignerError::RecoveryRequired);
    }
    if let Some((response, audit, manifest)) = result {
        let (response, _, _) = validate_committed_bytes(&r, response, audit, manifest)?;
        let public = base64::engine::general_purpose::STANDARD
            .decode(
                response
                    .public_key_base64
                    .0
                    .as_deref()
                    .ok_or(SignerError::RecoveryRequired)?,
            )
            .map_err(|_| SignerError::RecoveryRequired)?;
        if public.len() != 32
            || sha256_hex(&public) != r.public_key_sha256
            || response
                .signature_base64
                .0
                .as_deref()
                .and_then(|s| base64::engine::general_purpose::STANDARD.decode(s).ok())
                .is_none_or(|b| b.len() != 64)
        {
            return Err(SignerError::RecoveryRequired);
        }
    }
    Ok(())
}

fn audit_response_hash(response: &SignResult) -> Result<String, SignerError> {
    let mut unsigned = response.clone();
    unsigned.audit_digest = ExplicitNull(None);
    Ok(sha256_hex(&canonical_json(&unsigned)?))
}

pub(crate) fn read_control<T: for<'de> Deserialize<'de> + Serialize>(
    path: &Path,
    owner_uid: u32,
    owner_gid: u32,
) -> Result<T, SignerError> {
    let bytes = read_control_bytes(path, owner_uid, owner_gid)?;
    parse_canonical_json(&bytes)
}

pub(crate) fn read_control_bytes(
    path: &Path,
    owner_uid: u32,
    owner_gid: u32,
) -> Result<Vec<u8>, SignerError> {
    let metadata = fs::symlink_metadata(path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            SignerError::AuthorizationDenied
        } else {
            SignerError::PersistenceFailed(error)
        }
    })?;
    if !metadata.is_file()
        || metadata.uid() != owner_uid
        || metadata.gid() != owner_gid
        || metadata.nlink() != 1
        || metadata.permissions().mode() & 0o7777 != 0o640
    {
        return Err(SignerError::InstallationDrift);
    }
    read_regular(path, MAX_CONTROL_BYTES).map_err(|error| match error {
        SignerError::PersistenceFailed(ref io_error)
            if io_error.kind() == std::io::ErrorKind::NotFound =>
        {
            SignerError::AuthorizationDenied
        }
        other => other,
    })
}

pub(super) fn read_json<T: for<'de> Deserialize<'de> + Serialize>(
    path: &Path,
) -> Result<T, SignerError> {
    let bytes = read_regular(path, MAX_RESULT_FILE_BYTES)?;
    parse_canonical_json(&bytes)
}

pub(super) fn path_exists(path: &Path) -> Result<bool, SignerError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => Err(SignerError::RecoveryRequired),
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(SignerError::PersistenceFailed(error)),
    }
}

pub(super) fn has_result_staging(record_dir: &Path) -> Result<bool, SignerError> {
    for entry in fs::read_dir(record_dir)? {
        let entry = entry?;
        let name = entry.file_name();
        if name.to_string_lossy().starts_with(".result-staging-") {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(crate) fn validate_owned_directory(
    path: &Path,
    owner_uid: u32,
    owner_gid: u32,
    mode: u32,
) -> Result<(), SignerError> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir()
        || metadata.file_type().is_symlink()
        || metadata.uid() != owner_uid
        || metadata.gid() != owner_gid
        || metadata.permissions().mode() & 0o7777 != mode
    {
        return Err(SignerError::InstallationDrift);
    }
    Ok(())
}

pub(crate) fn read_owned_key_file(
    path: &Path,
    owner_uid: u32,
    owner_gid: u32,
) -> Result<Vec<u8>, SignerError> {
    let metadata =
        fs::symlink_metadata(path).map_err(|_| SignerError::KeyOrAuthorityUnavailable)?;
    if !metadata.is_file()
        || metadata.file_type().is_symlink()
        || metadata.uid() != owner_uid
        || metadata.gid() != owner_gid
        || metadata.nlink() != 1
        || metadata.permissions().mode() & 0o7777 != 0o600
    {
        return Err(SignerError::KeyOrAuthorityUnavailable);
    }
    read_regular(path, 32).map_err(|_| SignerError::KeyOrAuthorityUnavailable)
}

pub(crate) fn validate_store_layout(
    root: &Path,
    signer_uid: u32,
    signer_gid: u32,
) -> Result<(), SignerError> {
    reject_symlink_components(root)?;
    for (relative, owner_uid, owner_gid, mode) in [
        ("", 0, 0, 0o711),
        ("control", 0, signer_gid, 0o750),
        ("control/grants", 0, signer_gid, 0o750),
        ("control/revoked-grants", 0, signer_gid, 0o750),
        ("keys", signer_uid, signer_gid, 0o700),
        ("state", signer_uid, signer_gid, 0o700),
        (RECORDS_DIR, signer_uid, signer_gid, 0o700),
        ("work", 0, 0, 0o711),
        ("backup-staging", signer_uid, signer_gid, 0o700),
    ] {
        validate_owned_directory(&root.join(relative), owner_uid, owner_gid, mode)?;
    }
    Ok(())
}

pub(super) fn unix_time_ms() -> Result<u64, SignerError> {
    let duration = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| SignerError::CryptoOrBindingInvalid)?;
    u64::try_from(duration.as_millis()).map_err(|_| SignerError::CryptoOrBindingInvalid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_control_bytes_rejects_special_mode_bits() {
        let dir = tempfile::tempdir().expect("tempdir");
        let control_path = dir.path().join("grant.json");
        fs::write(&control_path, b"{}").expect("write control");
        let meta = fs::symlink_metadata(&control_path).expect("metadata");
        let (owner_uid, owner_gid) = (meta.uid(), meta.gid());

        fs::set_permissions(&control_path, fs::Permissions::from_mode(0o0640)).expect("chmod 0640");
        assert_eq!(
            read_control_bytes(&control_path, owner_uid, owner_gid).expect("exact 0640"),
            b"{}".to_vec()
        );

        let mut tested_special = 0usize;
        for candidate_mode in [0o1640, 0o2640, 0o4640] {
            if fs::set_permissions(&control_path, fs::Permissions::from_mode(candidate_mode))
                .is_ok()
            {
                let applied = fs::symlink_metadata(&control_path)
                    .expect("stat after chmod")
                    .permissions()
                    .mode()
                    & 0o7777;
                if applied & 0o7000 != 0 {
                    tested_special += 1;
                    assert!(
                        matches!(
                            read_control_bytes(&control_path, owner_uid, owner_gid),
                            Err(SignerError::InstallationDrift)
                        ),
                        "special mode {applied:#o} must trigger InstallationDrift"
                    );
                }
            }
        }
        assert!(
            tested_special >= 1,
            "at least one special bit mode must apply"
        );

        fs::set_permissions(&control_path, fs::Permissions::from_mode(0o0640)).expect("restore");
        assert_eq!(
            read_control_bytes(&control_path, owner_uid, owner_gid).expect("restored 0640"),
            b"{}".to_vec()
        );
    }
}
