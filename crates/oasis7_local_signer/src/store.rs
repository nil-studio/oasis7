#[cfg(test)]
use std::cell::Cell;
use std::fs;
use std::path::{Path, PathBuf};

use ed25519_dalek::{Signer, SigningKey, Verifier, VerifyingKey};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::authorization::{AuthorizedSign, authorize_sign};
use crate::control::{MAINTENANCE_FILE, MAINTENANCE_SCHEMA, MaintenanceRecord};
use crate::error::SignerError;
use crate::identity::{canonical_json, sha256_hex};
use crate::installation::{current_euid, load_fixed_installation_config, trusted_sudo_caller};
use crate::local_fs::{
    CustodyLock, create_private_dir, reject_symlink_components, sync_dir, write_private_new,
};
use crate::protocol::{
    DoctorResponse, ExplicitNull, InspectResponse, IpcRequest, IpcResponse, validate_id,
};
use crate::types::{BatchGrant, InstallationConfig, Policy};

pub(crate) const POLICY_FILE: &str = "control/policy.json";
pub(crate) const GRANTS_DIR: &str = "control/grants";
pub(crate) const REVOKED_GRANTS_DIR: &str = "control/revoked-grants";
pub(crate) const RECORDS_DIR: &str = "state/records";
pub(crate) const LOCK_FILE: &str = "state/custody.lock";
mod validation;

#[cfg(test)]
use validation::MAX_RESULT_FILE_BYTES;
use validation::{
    has_result_staging, make_sign_result, path_exists, read_committed_result, read_json,
    unix_time_ms, verify_response_signature,
};
pub(crate) use validation::{
    read_control, read_control_bytes, read_owned_key_file, validate_owned_directory,
    validate_snapshot_record, validate_store_layout,
};

#[cfg(test)]
use crate::protocol::SignResult;
#[cfg(test)]
use ed25519_dalek::Signature;

const MAX_RECORDS_TO_SCAN: usize = 100_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StoreFaultPoint {
    AfterReservationSync,
    AfterResultStagingSync,
    BeforeResultRename,
    AfterResultRename,
    BeforeReplayParentSync,
}

#[derive(Debug)]
pub struct SignerStore {
    pub(crate) installation: InstallationConfig,
    pub(crate) root: PathBuf,
    pub(crate) caller_uid: u32,
    pub(crate) signer_uid: u32,
    pub(crate) control_owner_uid: u32,
    pub(crate) control_group_gid: u32,
    #[cfg(test)]
    test_fault: Cell<Option<StoreFaultPoint>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Reservation {
    pub(super) schema_version: String,
    pub(super) installation_id: String,
    pub(super) deployment_id: String,
    pub(super) release_id: String,
    pub(super) worker_sha256: String,
    pub(super) policy_revision: String,
    pub(super) caller_uid: u32,
    pub(super) signer_uid: u32,
    pub(super) grant_id: String,
    pub(super) operation_key: String,
    pub(super) request_key: String,
    pub(super) request_id: String,
    pub(super) fingerprint: String,
    pub(super) purpose: String,
    pub(super) signer_id: String,
    pub(super) provider_id: ExplicitNull<String>,
    public_key_sha256: String,
    pub(super) payload_sha256: String,
    pub(super) context: crate::protocol::SignContext,
    pub(super) not_before_ms: u64,
    pub(super) expires_at_ms: u64,
    pub(super) status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct AuditRecord {
    pub(super) schema_version: String,
    pub(super) recorded_at: u64,
    pub(super) caller_uid: u32,
    pub(super) signer_uid: u32,
    pub(super) installation_id: String,
    pub(super) deployment_id: String,
    pub(super) release_id: String,
    pub(super) worker_sha256: String,
    pub(super) policy_revision: String,
    pub(super) grant_id: String,
    pub(super) operation_key: String,
    pub(super) request_key: String,
    pub(super) request_id: String,
    pub(super) purpose: String,
    pub(super) signer_id: String,
    public_key_sha256: String,
    pub(super) payload_sha256: String,
    pub(super) response_sha256: String,
    pub(super) status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ResultManifest {
    pub(super) schema_version: String,
    pub(super) request_key: String,
    pub(super) fingerprint: String,
    pub(super) response_sha256: String,
    pub(super) audit_sha256: String,
}
impl SignerStore {
    pub fn open_worker() -> Result<Self, SignerError> {
        let installation = load_fixed_installation_config()?;
        let caller_uid = trusted_sudo_caller(&installation)?;
        let signer_uid = current_euid();
        let executable = std::env::current_exe().map_err(SignerError::PersistenceFailed)?;
        if executable != Path::new(&installation.worker_executable) {
            return Err(SignerError::InstallationDrift);
        }
        let root = PathBuf::from(&installation.store_dir);
        validate_store_layout(&root, installation.signer_uid, installation.signer_gid)?;
        let control_group_gid = installation.signer_gid;
        Ok(Self {
            installation,
            root,
            caller_uid,
            signer_uid,
            control_owner_uid: 0,
            control_group_gid,
            #[cfg(test)]
            test_fault: Cell::new(None),
        })
    }

    pub fn handle_request(&self, request: IpcRequest) -> Result<IpcResponse, SignerError> {
        self.handle_request_at(request, unix_time_ms()?)
    }

    fn handle_request_at(
        &self,
        request: IpcRequest,
        now_ms: u64,
    ) -> Result<IpcResponse, SignerError> {
        request.validate()?;
        let installation_id = match &request {
            IpcRequest::Doctor {
                installation_id, ..
            }
            | IpcRequest::Inspect {
                installation_id, ..
            }
            | IpcRequest::Sign {
                installation_id, ..
            } => installation_id,
        };
        if installation_id != &self.installation.installation_id
            || self.installation.caller(self.caller_uid).is_none()
        {
            return Err(SignerError::AuthorizationDenied);
        }
        match request {
            IpcRequest::Doctor { .. } => self.doctor(),
            IpcRequest::Inspect {
                request_id,
                purpose,
                provider_id,
                ..
            } => self.inspect(&request_id, &purpose, provider_id.0.as_deref(), now_ms),
            request @ IpcRequest::Sign { .. } => self.sign(request, now_ms),
        }
    }

    fn doctor(&self) -> Result<IpcResponse, SignerError> {
        let policy_path = self.root.join(POLICY_FILE);
        let (ready, status_code) = match self.check_maintenance() {
            Err(error) => (false, error.code()),
            Ok(()) => match read_control::<Policy>(
                &policy_path,
                self.control_owner_uid,
                self.control_group_gid,
            ) {
                Ok(policy) if policy.validate(&self.installation).is_ok() => {
                    if policy.enabled_purposes.is_empty() {
                        (false, "DISABLED")
                    } else {
                        match self.check_ready_key_lifecycle(&policy) {
                            Ok(()) => (true, "READY"),
                            Err(error) => (false, error.code()),
                        }
                    }
                }
                Ok(_) => (false, "INSTALLATION_DRIFT"),
                Err(error) => (false, error.code()),
            },
        };
        Ok(IpcResponse::Doctor(DoctorResponse {
            schema_version: "oasis7.local_signer_doctor.v1".to_owned(),
            installation_id: self.installation.installation_id.clone(),
            ready,
            status_code: status_code.to_owned(),
        }))
    }

    // Enabled policy is insufficient when any bound key is administratively
    // inactive, archived or deleted. Disabled purposes do not affect readiness.
    fn check_ready_key_lifecycle(&self, policy: &Policy) -> Result<(), SignerError> {
        for purpose in &policy.enabled_purposes {
            let bindings: Vec<_> = policy
                .key_bindings
                .iter()
                .filter(|binding| &binding.purpose == purpose)
                .collect();
            if bindings.is_empty() {
                return Err(SignerError::KeyOrAuthorityUnavailable);
            }
            for binding in bindings {
                crate::key_management::require_active_key(
                    &self.root,
                    self.control_owner_uid,
                    self.control_group_gid,
                    &self.installation.installation_id,
                    &binding.signer_id,
                    purpose,
                )?;
            }
        }
        Ok(())
    }

    fn inspect(
        &self,
        request_id: &str,
        purpose: &str,
        provider_id: Option<&str>,
        now_ms: u64,
    ) -> Result<IpcResponse, SignerError> {
        validate_id(request_id).map_err(|error| SignerError::InvalidInput(error.to_string()))?;
        validate_id(purpose).map_err(|error| SignerError::InvalidInput(error.to_string()))?;
        let _lock = self.acquire_lock()?;
        self.check_maintenance()?;
        let request_key = crate::identity::request_key(
            &self.installation.installation_id,
            purpose,
            self.caller_uid,
            provider_id,
            request_id,
        )?;
        let record_dir = Path::new(RECORDS_DIR);
        let record_path = self.root.join(record_dir).join(&request_key);
        if !path_exists(&record_path)? {
            return Ok(IpcResponse::Inspect(InspectResponse {
                schema_version: "oasis7.local_signer_inspect.v1".to_owned(),
                request_id: request_id.to_owned(),
                operation_key: ExplicitNull(None),
                status: "missing".to_owned(),
                payload_sha256: ExplicitNull(None),
                audit_digest: ExplicitNull(None),
                error_code: ExplicitNull(None),
            }));
        }
        let reservation: Reservation = read_json(&record_path.join("reservation.json"))?;
        if reservation.caller_uid != self.caller_uid
            || reservation.request_id != request_id
            || reservation.purpose != purpose
            || reservation.request_key != request_key
        {
            return Err(SignerError::IdConflict);
        }
        self.recheck_reservation_authorization(&reservation, now_ms)?;
        let result_dir = record_path.join("result");
        let (status, audit_digest) = if path_exists(&result_dir)? {
            let (_, audit, _) = read_committed_result(&record_path, &reservation)?;
            ("committed", Some(audit))
        } else {
            ("reserved", None)
        };
        Ok(IpcResponse::Inspect(InspectResponse {
            schema_version: "oasis7.local_signer_inspect.v1".to_owned(),
            request_id: request_id.to_owned(),
            operation_key: ExplicitNull(Some(reservation.operation_key)),
            status: status.to_owned(),
            payload_sha256: ExplicitNull(Some(reservation.payload_sha256)),
            audit_digest: ExplicitNull(audit_digest),
            error_code: ExplicitNull(None),
        }))
    }

    fn sign(&self, request: IpcRequest, now_ms: u64) -> Result<IpcResponse, SignerError> {
        self.check_maintenance()?;
        let _lock = self.acquire_lock()?;
        self.check_maintenance()?;
        let authorized = self.authorize(&request, now_ms)?;
        let record_dir = self.root.join(RECORDS_DIR).join(&authorized.request_key);
        let reservation = if path_exists(&record_dir)? {
            if !record_dir.is_dir() {
                return Err(SignerError::RecoveryRequired);
            }
            if has_result_staging(&record_dir)? {
                return Err(SignerError::RecoveryRequired);
            }
            let existing: Reservation = read_json(&record_dir.join("reservation.json"))?;
            if existing.fingerprint != authorized.fingerprint
                || existing.request_key != authorized.request_key
                || existing.operation_key != authorized.operation_key
                || existing.grant_id != authorized.grant_id
            {
                return Err(SignerError::IdConflict);
            }
            if path_exists(&record_dir.join("result"))? {
                let (response, _, _) = read_committed_result(&record_dir, &existing)?;
                verify_response_signature(
                    &response,
                    &authorized.public_key_sha256,
                    &authorized.payload,
                )?;
                self.maybe_inject_fault(StoreFaultPoint::BeforeReplayParentSync)?;
                sync_dir(&record_dir)?;
                return Ok(IpcResponse::Sign(response));
            }
            existing
        } else {
            self.check_budget(&authorized)?;
            create_private_dir(&record_dir)?;
            sync_dir(&self.root.join(RECORDS_DIR))?;
            let reservation = self.make_reservation(&authorized);
            let bytes = canonical_json(&reservation)?;
            write_private_new(&record_dir.join("reservation.json"), &bytes)?;
            sync_dir(&record_dir)?;
            self.maybe_inject_fault(StoreFaultPoint::AfterReservationSync)?;
            reservation
        };

        if reservation.status != "reserved" {
            return Err(SignerError::RecoveryRequired);
        }
        let (signing_key, public_key) = self.read_signing_key(&authorized)?;
        let signature = signing_key.sign(&authorized.payload);
        public_key
            .verify(&authorized.payload, &signature)
            .map_err(|_| SignerError::CryptoOrBindingInvalid)?;

        let response_without_audit = make_sign_result(
            &authorized,
            &public_key.to_bytes(),
            &signature.to_bytes(),
            None,
        );
        let response_sha256 = sha256_hex(&canonical_json(&response_without_audit)?);
        let audit = self.make_audit(&authorized, response_sha256, unix_time_ms()?);
        let audit_bytes = canonical_json(&audit)?;
        let audit_digest = sha256_hex(&audit_bytes);
        let response = make_sign_result(
            &authorized,
            &public_key.to_bytes(),
            &signature.to_bytes(),
            Some(audit_digest.clone()),
        );
        let response_bytes = canonical_json(&response)?;
        let manifest = ResultManifest {
            schema_version: "oasis7.local_signer_result_manifest.v1".to_owned(),
            request_key: authorized.request_key.clone(),
            fingerprint: authorized.fingerprint.clone(),
            response_sha256: sha256_hex(&response_bytes),
            audit_sha256: audit_digest,
        };
        self.recheck_authorization_before_commit(&request, now_ms)?;
        self.commit_result(&record_dir, &response_bytes, &audit_bytes, &manifest)?;
        let committed = read_committed_result(&record_dir, &reservation)?.0;
        verify_response_signature(
            &committed,
            &authorized.public_key_sha256,
            &authorized.payload,
        )?;
        Ok(IpcResponse::Sign(committed))
    }

    fn authorize(&self, request: &IpcRequest, now_ms: u64) -> Result<AuthorizedSign, SignerError> {
        let IpcRequest::Sign {
            grant_id,
            signer_id,
            ..
        } = request
        else {
            return Err(SignerError::InvalidInput(
                "expected sign command".to_owned(),
            ));
        };
        let grant_id = grant_id
            .0
            .as_deref()
            .ok_or(SignerError::AuthorizationDenied)?;
        validate_id(grant_id).map_err(|_| SignerError::AuthorizationDenied)?;
        if path_exists(
            &self
                .root
                .join(REVOKED_GRANTS_DIR)
                .join(format!("{grant_id}.json")),
        )? {
            return Err(SignerError::AuthorizationDenied);
        }
        let policy: Policy = read_control(
            &self.root.join(POLICY_FILE),
            self.control_owner_uid,
            self.control_group_gid,
        )?;
        let grant: BatchGrant = read_control(
            &self.root.join(GRANTS_DIR).join(format!("{grant_id}.json")),
            self.control_owner_uid,
            self.control_group_gid,
        )?;
        let authorized = authorize_sign(
            &self.installation,
            &policy,
            &grant,
            self.caller_uid,
            request,
            now_ms,
        )?;
        if authorized.signer_id != *signer_id {
            return Err(SignerError::AuthorizationDenied);
        }
        crate::key_management::require_active_key(
            &self.root,
            self.control_owner_uid,
            self.control_group_gid,
            &self.installation.installation_id,
            &authorized.signer_id,
            &authorized.purpose,
        )?;
        Ok(authorized)
    }

    fn recheck_reservation_authorization(
        &self,
        reservation: &Reservation,
        now_ms: u64,
    ) -> Result<(), SignerError> {
        crate::key_management::require_active_key(
            &self.root,
            self.control_owner_uid,
            self.control_group_gid,
            &self.installation.installation_id,
            &reservation.signer_id,
            &reservation.purpose,
        )?;
        let grant_id = &reservation.grant_id;
        if path_exists(
            &self
                .root
                .join(REVOKED_GRANTS_DIR)
                .join(format!("{grant_id}.json")),
        )? {
            return Err(SignerError::AuthorizationDenied);
        }
        let policy: Policy = read_control(
            &self.root.join(POLICY_FILE),
            self.control_owner_uid,
            self.control_group_gid,
        )?;
        let grant: BatchGrant = read_control(
            &self.root.join(GRANTS_DIR).join(format!("{grant_id}.json")),
            self.control_owner_uid,
            self.control_group_gid,
        )?;
        policy
            .validate(&self.installation)
            .map_err(|_| SignerError::AuthorizationDenied)?;
        grant
            .validate(&self.installation, &policy)
            .map_err(|_| SignerError::AuthorizationDenied)?;
        let key = policy
            .key_binding(&reservation.purpose, &reservation.signer_id)
            .ok_or(SignerError::AuthorizationDenied)?;
        let mut items = grant.items.iter().filter(|item| {
            item.operation_key == reservation.operation_key
                && item.payload_sha256 == reservation.payload_sha256
                && item.public_key_sha256 == reservation.public_key_sha256
                && item.protocol_bindings == reservation.context.protocol_context
        });
        let item = items.next().ok_or(SignerError::AuthorizationDenied)?;
        if items.next().is_some()
            || grant.grant_id != reservation.grant_id
            || grant.caller_uid != self.caller_uid
            || grant.policy_revision != policy.policy_revision
            || reservation.policy_revision != policy.policy_revision
            || !policy
                .enabled_purposes
                .iter()
                .any(|value| value == &reservation.purpose)
            || !key
                .protocol_authorities
                .contains(&reservation.context.protocol_context.authority_id)
            || !key.deployment_ids.contains(&reservation.deployment_id)
            || !key.network_ids.contains(&reservation.context.network_id)
            || now_ms < grant.not_before.max(reservation.not_before_ms)
            || now_ms >= grant.expires_at.min(reservation.expires_at_ms)
            || grant.task_uid != reservation.context.task_uid
            || grant.source_head_oid != reservation.context.source_head_oid
            || grant.network_id != reservation.context.network_id
        {
            return Err(SignerError::AuthorizationDenied);
        }
        if item.signer_id != reservation.signer_id || item.purpose != reservation.purpose {
            return Err(SignerError::AuthorizationDenied);
        }
        if item.provider_id != reservation.provider_id || reservation.provider_id.0.is_some() {
            return Err(SignerError::AuthorizationDenied);
        }
        Ok(())
    }

    fn recheck_authorization_before_commit(
        &self,
        request: &IpcRequest,
        initial_now_ms: u64,
    ) -> Result<(), SignerError> {
        let now_ms = unix_time_ms()?.max(initial_now_ms);
        self.authorize(request, now_ms).map(|_| ())
    }

    fn check_budget(&self, authorized: &AuthorizedSign) -> Result<(), SignerError> {
        self.check_budget_with_scan_limit(authorized, MAX_RECORDS_TO_SCAN)
    }

    fn check_budget_with_scan_limit(
        &self,
        authorized: &AuthorizedSign,
        max_records_to_scan: usize,
    ) -> Result<(), SignerError> {
        let records_path = self.root.join(RECORDS_DIR);
        let mut scanned = 0_usize;
        let mut count = 0_u32;
        for entry in fs::read_dir(&records_path)? {
            let entry = entry?;
            if scanned >= max_records_to_scan {
                return Err(SignerError::RecoveryRequired);
            }
            scanned = scanned.saturating_add(1);
            let path = entry.path();
            let metadata = fs::symlink_metadata(&path)?;
            if metadata.file_type().is_symlink() || !metadata.is_dir() {
                return Err(SignerError::RecoveryRequired);
            }
            let reservation: Reservation = read_json(&path.join("reservation.json"))?;
            if reservation.operation_key == authorized.operation_key {
                count = count.saturating_add(1);
            }
        }
        if count >= authorized.max_distinct_requests {
            return Err(SignerError::BudgetExhausted);
        }
        Ok(())
    }

    fn make_reservation(&self, authorized: &AuthorizedSign) -> Reservation {
        Reservation {
            schema_version: "oasis7.local_signer_reservation.v1".to_owned(),
            installation_id: authorized.installation_id.clone(),
            deployment_id: authorized.deployment_id.clone(),
            release_id: self.installation.release_id.clone(),
            worker_sha256: self.installation.worker_sha256.clone(),
            policy_revision: authorized.policy_revision.clone(),
            caller_uid: authorized.caller_uid,
            signer_uid: self.signer_uid,
            grant_id: authorized.grant_id.clone(),
            operation_key: authorized.operation_key.clone(),
            request_key: authorized.request_key.clone(),
            request_id: authorized.request_id.clone(),
            fingerprint: authorized.fingerprint.clone(),
            purpose: authorized.purpose.clone(),
            signer_id: authorized.signer_id.clone(),
            provider_id: ExplicitNull(None),
            public_key_sha256: authorized.public_key_sha256.clone(),
            payload_sha256: authorized.payload_sha256.clone(),
            context: authorized.context.clone(),
            not_before_ms: authorized.not_before_ms,
            expires_at_ms: authorized.expires_at_ms,
            status: "reserved".to_owned(),
        }
    }

    fn make_audit(
        &self,
        authorized: &AuthorizedSign,
        response_sha256: String,
        recorded_at: u64,
    ) -> AuditRecord {
        AuditRecord {
            schema_version: "oasis7.local_signer_audit.v1".to_owned(),
            recorded_at,
            caller_uid: authorized.caller_uid,
            signer_uid: self.signer_uid,
            installation_id: authorized.installation_id.clone(),
            deployment_id: authorized.deployment_id.clone(),
            release_id: self.installation.release_id.clone(),
            worker_sha256: self.installation.worker_sha256.clone(),
            policy_revision: authorized.policy_revision.clone(),
            grant_id: authorized.grant_id.clone(),
            operation_key: authorized.operation_key.clone(),
            request_key: authorized.request_key.clone(),
            request_id: authorized.request_id.clone(),
            purpose: authorized.purpose.clone(),
            signer_id: authorized.signer_id.clone(),
            public_key_sha256: authorized.public_key_sha256.clone(),
            payload_sha256: authorized.payload_sha256.clone(),
            response_sha256,
            status: "committed".to_owned(),
        }
    }

    fn read_signing_key(
        &self,
        authorized: &AuthorizedSign,
    ) -> Result<(SigningKey, VerifyingKey), SignerError> {
        crate::key_management::require_active_key(
            &self.root,
            self.control_owner_uid,
            self.control_group_gid,
            &self.installation.installation_id,
            &authorized.signer_id,
            &authorized.purpose,
        )?;
        let key_dir = self.root.join("keys").join(&authorized.signer_id);
        reject_symlink_components(&key_dir)?;
        validate_owned_directory(
            &key_dir,
            self.signer_uid,
            self.installation.signer_gid,
            0o700,
        )
        .map_err(|_| SignerError::KeyOrAuthorityUnavailable)?;
        let seed_bytes = Zeroizing::new(read_owned_key_file(
            &key_dir.join("seed.bin"),
            self.signer_uid,
            self.installation.signer_gid,
        )?);
        let seed: Zeroizing<[u8; 32]> = Zeroizing::new(
            seed_bytes
                .as_slice()
                .try_into()
                .map_err(|_| SignerError::KeyOrAuthorityUnavailable)?,
        );
        let public_bytes = read_owned_key_file(
            &key_dir.join("public.bin"),
            self.signer_uid,
            self.installation.signer_gid,
        )?;
        let public_raw: [u8; 32] = public_bytes
            .as_slice()
            .try_into()
            .map_err(|_| SignerError::KeyOrAuthorityUnavailable)?;
        if sha256_hex(&public_raw) != authorized.public_key_sha256 {
            return Err(SignerError::CryptoOrBindingInvalid);
        }
        let signing_key = SigningKey::from_bytes(&seed);
        let verifying_key = signing_key.verifying_key();
        if verifying_key.to_bytes() != public_raw {
            return Err(SignerError::CryptoOrBindingInvalid);
        }
        Ok((signing_key, verifying_key))
    }

    fn commit_result(
        &self,
        record_dir: &Path,
        response_bytes: &[u8],
        audit_bytes: &[u8],
        manifest: &ResultManifest,
    ) -> Result<(), SignerError> {
        let staging = record_dir.join(format!(
            ".result-staging-{}-{}",
            std::process::id(),
            sha256_hex(response_bytes)[..12].to_owned()
        ));
        create_private_dir(&staging)?;
        write_private_new(&staging.join("response.json"), response_bytes)?;
        write_private_new(&staging.join("audit.json"), audit_bytes)?;
        let manifest_bytes = canonical_json(manifest)?;
        write_private_new(&staging.join("manifest.json"), &manifest_bytes)?;
        sync_dir(&staging)?;
        self.maybe_inject_fault(StoreFaultPoint::AfterResultStagingSync)?;
        let result = record_dir.join("result");
        if path_exists(&result)? {
            return Err(SignerError::RecoveryRequired);
        }
        self.maybe_inject_fault(StoreFaultPoint::BeforeResultRename)?;
        fs::rename(&staging, &result)?;
        self.maybe_inject_fault(StoreFaultPoint::AfterResultRename)?;
        sync_dir(record_dir)
    }

    fn maybe_inject_fault(&self, point: StoreFaultPoint) -> Result<(), SignerError> {
        #[cfg(test)]
        if self.test_fault.get() == Some(point) {
            self.test_fault.set(None);
            return Err(SignerError::PersistenceFailed(std::io::Error::other(
                "injected persistence fault",
            )));
        }

        #[cfg(not(test))]
        let _ = point;

        Ok(())
    }

    fn acquire_lock(&self) -> Result<CustodyLock, SignerError> {
        CustodyLock::acquire(
            &self.root.join(LOCK_FILE),
            self.signer_uid,
            self.installation.signer_gid,
        )
    }

    fn check_maintenance(&self) -> Result<(), SignerError> {
        let path = self.root.join(MAINTENANCE_FILE);
        if !path_exists(&path)? {
            return Ok(());
        }
        let record: MaintenanceRecord =
            read_control(&path, self.control_owner_uid, self.control_group_gid)?;
        if record.schema_version != MAINTENANCE_SCHEMA
            || record.installation_id != self.installation.installation_id
            || record.phase != "committed"
            || crate::identity::parse_sha256_hex(&record.operation_key).is_err()
            || crate::identity::parse_sha256_hex(&record.target_sha256).is_err()
            || record
                .base_sha256
                .as_ref()
                .is_some_and(|digest| crate::identity::parse_sha256_hex(digest).is_err())
            || validate_id(&record.transaction_id).is_err()
        {
            return Err(SignerError::RecoveryRequired);
        }
        let target = self
            .maintenance_target_path(&record.target_path)
            .ok_or(SignerError::RecoveryRequired)?;
        if record.target_path.starts_with("keys/") {
            let signer_id = Path::new(&record.target_path)
                .file_name()
                .and_then(|value| value.to_str())
                .ok_or(SignerError::RecoveryRequired)?;
            validate_id(signer_id).map_err(|_| SignerError::RecoveryRequired)?;
            validate_owned_directory(
                &target,
                self.signer_uid,
                self.installation.signer_gid,
                0o700,
            )
            .map_err(|_| SignerError::RecoveryRequired)?;
            let public_key = read_owned_key_file(
                &target.join("public.bin"),
                self.signer_uid,
                self.installation.signer_gid,
            )
            .map_err(|_| SignerError::RecoveryRequired)?;
            if sha256_hex(&public_key) != record.target_sha256 {
                return Err(SignerError::RecoveryRequired);
            }
        } else {
            let bytes = read_control_bytes(&target, self.control_owner_uid, self.control_group_gid)
                .map_err(|_| SignerError::RecoveryRequired)?;
            if sha256_hex(&bytes) != record.target_sha256 {
                return Err(SignerError::RecoveryRequired);
            }
        }
        Ok(())
    }

    fn maintenance_target_path(&self, relative: &str) -> Option<PathBuf> {
        let path = Path::new(relative);
        if path.is_absolute()
            || path
                .components()
                .any(|component| !matches!(component, std::path::Component::Normal(_)))
        {
            return None;
        }
        let components: Vec<_> = path
            .components()
            .filter_map(|component| match component {
                std::path::Component::Normal(value) => value.to_str(),
                _ => None,
            })
            .collect();
        let permitted = match components.as_slice() {
            [
                "control",
                "policy.json" | "key-catalog.json" | "restore.json",
            ] => true,
            ["control", "grants" | "revoked-grants", file] => file
                .strip_suffix(".json")
                .is_some_and(|id| validate_id(id).is_ok()),
            ["keys", signer_id] => validate_id(signer_id).is_ok(),
            _ => false,
        };
        permitted.then(|| self.root.join(path))
    }
}

#[cfg(test)]
mod budget_tests;
#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;
