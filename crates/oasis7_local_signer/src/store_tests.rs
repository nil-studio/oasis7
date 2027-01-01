use std::os::unix::fs::{MetadataExt, PermissionsExt};

use base64::Engine;
use ed25519_dalek::SigningKey;
use sha2::{Digest, Sha256};

use super::*;
use crate::identity::{operation_key, request_key};
use crate::installation::{current_egid, current_uid};
use crate::local_fs::{create_private_dir, write_private_new};
use crate::protocol::{IPC_SCHEMA, RollbackProtocolContext, SignContext};
use crate::types::{
    CallerBinding, GRANT_SCHEMA, GrantItem, INSTALLATION_SCHEMA, KeyBinding, POLICY_SCHEMA,
    PolicyLimits,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct UnsignedRollbackPayload {
    pub(crate) schema_version: u32,
    pub(crate) authority_id: String,
    pub(crate) rollback_ticket: String,
    pub(crate) receipt_id: String,
    pub(crate) canonical_intent_digest: String,
    pub(crate) recovery_snapshot_hash: String,
    pub(crate) reorg_epoch: u64,
    pub(crate) candidate_state_root: String,
    pub(crate) strict_registry_audit_passed: bool,
    pub(crate) strict_manifest_audit_passed: bool,
    pub(crate) audit_report_bytes: Vec<u8>,
    pub(crate) manifest_bytes: Vec<u8>,
    pub(crate) evidence_digest: String,
    pub(crate) issued_at_ms: u64,
    pub(crate) expires_at_ms: u64,
    pub(crate) nonce: String,
    pub(crate) signature_scheme: String,
}

pub(crate) fn canonical_signing_payload(
    unsigned: &UnsignedRollbackPayload,
) -> Result<Vec<u8>, SignerError> {
    let serialized =
        serde_json::to_vec(unsigned).map_err(|_| SignerError::CryptoOrBindingInvalid)?;
    let mut payload =
        Vec::with_capacity(b"oasis7:rollback-strict-audit-evidence:v1\0".len() + serialized.len());
    payload.extend_from_slice(b"oasis7:rollback-strict-audit-evidence:v1\0");
    payload.extend_from_slice(&serialized);
    Ok(payload)
}

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let mut random = [0_u8; 8];
        getrandom::fill(&mut random).expect("random scratch suffix");
        let root = std::env::current_dir()
            .expect("working directory")
            .join(format!(
                ".oasis7-local-signer-test-{}-{}",
                std::process::id(),
                hex::encode(random)
            ));
        fs::create_dir(&root).expect("create scratch root");
        Self(root)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn fixture() -> (
    Scratch,
    SignerStore,
    IpcRequest,
    Vec<u8>,
    String,
    UnsignedRollbackPayload,
) {
    let scratch = Scratch::new();
    let root = scratch.path().join("store");
    create_private_dir(&root).expect("store root");
    for relative in [
        "control",
        "control/grants",
        "control/revoked-grants",
        "keys",
        "keys/signer-01",
        "state",
        "state/records",
        "work",
        "backup-staging",
    ] {
        create_private_dir(&root.join(relative)).expect("private fixture directory");
    }

    let uid = current_uid();
    let caller_uid = uid.checked_add(1).expect("distinct fixture caller UID");
    let gid = current_egid();
    let signing_key = SigningKey::from_bytes(&[0x5a; 32]);
    let public_key = signing_key.verifying_key().to_bytes();
    let public_key_sha256 = sha256_hex(&public_key);
    write_private_new(&root.join("keys/signer-01/seed.bin"), &[0x5a; 32]).expect("seed file");
    write_private_new(&root.join("keys/signer-01/public.bin"), &public_key).expect("public file");

    let installation_metadata = fs::metadata(&root).expect("store metadata");
    let installation = InstallationConfig {
        schema_version: INSTALLATION_SCHEMA.to_owned(),
        installation_id: "install-01".to_owned(),
        deployment_id: "deployment-01".to_owned(),
        store_dir: root.to_string_lossy().into_owned(),
        store_device_id: installation_metadata.dev(),
        store_inode: installation_metadata.ino(),
        signer_uid: uid,
        signer_gid: gid,
        callers: vec![CallerBinding {
            uid: caller_uid,
            work_dir: format!("/caller-jobs-{caller_uid}"),
            work_device_id: 1,
            work_inode: 2,
        }],
        release_id: "release-01".to_owned(),
        worker_executable: "/usr/local/libexec/oasis7/test-worker".to_owned(),
        worker_sha256: "00".repeat(32),
        control_schema_version: "v1".to_owned(),
    };

    let context = SignContext {
        deployment_id: "deployment-01".to_owned(),
        network_id: "network-01".to_owned(),
        task_uid: "task-01".to_owned(),
        source_head_oid: "0123456789abcdef0123456789abcdef01234567".to_owned(),
        protocol_context: RollbackProtocolContext {
            authority_id: "authority-01".to_owned(),
            rollback_ticket: "ticket-01".to_owned(),
            receipt_id: "receipt-01".to_owned(),
            nonce: "nonce-01".to_owned(),
        },
    };
    let mut evidence_hash = Sha256::new();
    let report = b"strict audit report";
    let manifest = b"strict manifest";
    evidence_hash.update(b"oasis7:rollback-strict-audit-artifacts:v1\0");
    evidence_hash.update((report.len() as u64).to_be_bytes());
    evidence_hash.update(report);
    evidence_hash.update((manifest.len() as u64).to_be_bytes());
    evidence_hash.update(manifest);
    let evidence = UnsignedRollbackPayload {
        schema_version: 1,
        authority_id: context.protocol_context.authority_id.clone(),
        rollback_ticket: context.protocol_context.rollback_ticket.clone(),
        receipt_id: context.protocol_context.receipt_id.clone(),
        canonical_intent_digest: "11".repeat(32),
        recovery_snapshot_hash: "22".repeat(32),
        reorg_epoch: 4,
        candidate_state_root: "33".repeat(32),
        strict_registry_audit_passed: true,
        strict_manifest_audit_passed: true,
        audit_report_bytes: report.to_vec(),
        manifest_bytes: manifest.to_vec(),
        evidence_digest: hex::encode(evidence_hash.finalize()),
        issued_at_ms: unix_time_ms().expect("clock") - 1_000,
        expires_at_ms: unix_time_ms().expect("clock") + 600_000,
        nonce: context.protocol_context.nonce.clone(),
        signature_scheme: "ed25519".to_owned(),
    };
    let payload = canonical_signing_payload(&evidence).expect("canonical payload");
    let payload_sha256 = sha256_hex(&payload);
    let operation_key = operation_key(
        &installation.installation_id,
        &installation.deployment_id,
        &context.network_id,
        "rollback_strict_audit_v1",
        "signer-01",
        &crate::identity::sha256(&payload),
    )
    .expect("operation key");
    let policy = Policy {
        schema_version: POLICY_SCHEMA.to_owned(),
        installation_id: installation.installation_id.clone(),
        deployment_id: installation.deployment_id.clone(),
        policy_revision: "policy-01".to_owned(),
        enabled_purposes: vec!["rollback_strict_audit_v1".to_owned()],
        key_bindings: vec![KeyBinding {
            purpose: "rollback_strict_audit_v1".to_owned(),
            signer_id: "signer-01".to_owned(),
            public_key_sha256: public_key_sha256.clone(),
            protocol_authorities: vec!["authority-01".to_owned()],
            provider_ids: Vec::new(),
            deployment_ids: vec![installation.deployment_id.clone()],
            network_ids: vec![context.network_id.clone()],
        }],
        limits: PolicyLimits {
            max_batch_items: 64,
            max_distinct_requests_per_item: 16,
            max_payload_bytes: MAX_RESULT_FILE_BYTES as u64,
        },
    };
    let grant = BatchGrant {
        schema_version: GRANT_SCHEMA.to_owned(),
        grant_id: "grant-01".to_owned(),
        installation_id: installation.installation_id.clone(),
        deployment_id: installation.deployment_id.clone(),
        caller_uid,
        network_id: context.network_id.clone(),
        task_uid: context.task_uid.clone(),
        source_head_oid: context.source_head_oid.clone(),
        policy_revision: policy.policy_revision.clone(),
        not_before: unix_time_ms().expect("clock") - 1_000,
        expires_at: unix_time_ms().expect("clock") + 600_000,
        approval_record_ref: "approval-01".to_owned(),
        items: vec![GrantItem {
            purpose: "rollback_strict_audit_v1".to_owned(),
            provider_id: ExplicitNull(None),
            signer_id: "signer-01".to_owned(),
            public_key_sha256,
            operation_key: operation_key.clone(),
            payload_sha256,
            protocol_bindings: context.protocol_context.clone(),
            max_distinct_requests: 1,
        }],
    };
    let policy_bytes = canonical_json(&policy).expect("policy canonical JSON");
    write_control_fixture(&root.join(POLICY_FILE), &policy_bytes);
    let grant_bytes = canonical_json(&grant).expect("grant canonical JSON");
    write_control_fixture(&root.join(GRANTS_DIR).join("grant-01.json"), &grant_bytes);

    let store = SignerStore {
        installation,
        root,
        caller_uid,
        signer_uid: uid,
        control_owner_uid: uid,
        control_group_gid: gid,
        test_fault: Cell::new(None),
    };
    let request = IpcRequest::Sign {
        schema_version: IPC_SCHEMA.to_owned(),
        installation_id: "install-01".to_owned(),
        request_id: "request-01".to_owned(),
        purpose: "rollback_strict_audit_v1".to_owned(),
        provider_id: ExplicitNull(None),
        signer_id: "signer-01".to_owned(),
        grant_id: ExplicitNull(Some("grant-01".to_owned())),
        context,
        payload_base64: base64::engine::general_purpose::STANDARD.encode(&payload),
    };
    let request_key = request_key(
        "install-01",
        "rollback_strict_audit_v1",
        caller_uid,
        None,
        "request-01",
    )
    .expect("request key");
    (scratch, store, request, payload, request_key, evidence)
}

fn write_control_fixture(path: &Path, bytes: &[u8]) {
    write_private_new(path, bytes).expect("write fixture control file");
    fs::set_permissions(path, fs::Permissions::from_mode(0o640))
        .expect("set fixture control permissions");
}

/// Importer-only installer boundary evidence. Production has no fixture selector.
/// Ownership is deliberately projected to this nonprivileged test UID/GID;
/// the inventory checks below verify the intended privileged identities.
#[test]
#[ignore = "requires emitted installer-boundary.json fixture via OASIS7_INSTALLER_BOUNDARY_FIXTURE"]
fn emitted_installer_binding_is_v3_and_policyless_doctor_is_unready() {
    let path = std::env::var_os("OASIS7_INSTALLER_BOUNDARY_FIXTURE")
        .expect("explicit installer fixture path required");
    let report: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    let installation: InstallationConfig =
        serde_json::from_value(report["installation_config"].clone()).unwrap();
    installation.validate().expect("actual emitted v3 binding");
    assert_eq!(installation.schema_version, INSTALLATION_SCHEMA);
    assert!(report["initial_files"].as_array().unwrap().is_empty());
    let inventory = report["inventory"].as_array().unwrap();
    let expected = [
        (".", 0, 0, 0o711),
        ("control", 0, installation.signer_gid, 0o750),
        ("control/grants", 0, installation.signer_gid, 0o750),
        ("control/revoked-grants", 0, installation.signer_gid, 0o750),
        (
            "keys",
            installation.signer_uid,
            installation.signer_gid,
            0o700,
        ),
        (
            "state",
            installation.signer_uid,
            installation.signer_gid,
            0o700,
        ),
        (
            "state/records",
            installation.signer_uid,
            installation.signer_gid,
            0o700,
        ),
        ("work", 0, 0, 0o711),
        (
            "backup-staging",
            installation.signer_uid,
            installation.signer_gid,
            0o700,
        ),
    ];
    assert_eq!(inventory.len(), expected.len());
    let scratch = Scratch::new();
    for (relative, uid, gid, mode) in expected {
        let entry = inventory
            .iter()
            .find(|entry| entry["relative"] == relative)
            .expect("mandatory directory inventory");
        assert_eq!(entry["owner_uid"].as_u64(), Some(u64::from(uid)));
        assert_eq!(entry["owner_gid"].as_u64(), Some(u64::from(gid)));
        assert_eq!(entry["mode"].as_u64(), Some(mode));
        let path = scratch.path().join(relative);
        fs::create_dir_all(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(mode as u32)).unwrap();
        let metadata = fs::metadata(path).unwrap();
        assert_eq!(
            metadata.uid(),
            current_uid(),
            "honest synthetic owner projection"
        );
        assert_eq!(metadata.mode() & 0o7777, mode as u32);
    }
    assert!(!scratch.path().join(POLICY_FILE).exists());
    assert_eq!(
        fs::read_dir(scratch.path().join("keys")).unwrap().count(),
        0
    );
    assert_eq!(
        fs::read_dir(scratch.path().join(GRANTS_DIR))
            .unwrap()
            .count(),
        0
    );
    let caller_uid = installation.callers[0].uid;
    let store = SignerStore {
        installation,
        root: scratch.path().to_owned(),
        caller_uid,
        signer_uid: current_uid(),
        control_owner_uid: current_uid(),
        control_group_gid: current_egid(),
        test_fault: Cell::new(None),
    };
    let IpcResponse::Doctor(response) = store.doctor().unwrap() else {
        panic!("doctor response");
    };
    assert!(!response.ready);
    assert_eq!(response.status_code, "AUTHORIZATION_DENIED");
}

#[test]
fn signing_persists_full_context_and_replays_committed_response() {
    let (_scratch, store, request, payload, request_key, evidence) = fixture();
    let now = unix_time_ms().expect("clock");
    let first = store
        .handle_request_at(request.clone(), now)
        .expect("first sign");
    let IpcResponse::Sign(first_result) = first else {
        panic!("expected sign result");
    };
    assert_eq!(first_result.status, "committed");
    assert!(first_result.error_code.0.is_none());
    let expected_public_key = SigningKey::from_bytes(&[0x5a; 32])
        .verifying_key()
        .to_bytes();
    let public_bytes = base64::engine::general_purpose::STANDARD
        .decode(
            first_result
                .public_key_base64
                .0
                .as_deref()
                .expect("public key"),
        )
        .expect("public key base64");
    let signature_bytes = base64::engine::general_purpose::STANDARD
        .decode(
            first_result
                .signature_base64
                .0
                .as_deref()
                .expect("signature"),
        )
        .expect("signature base64");
    assert_eq!(public_bytes, expected_public_key);
    assert_eq!(signature_bytes.len(), 64);
    verify_response_signature(&first_result, &sha256_hex(&expected_public_key), &payload)
        .expect("signature verifies");
    let assembled_payload =
        canonical_signing_payload(&evidence).expect("reassemble legacy strict-audit evidence");
    assert_eq!(assembled_payload, payload);
    let signature = Signature::from_slice(&signature_bytes).expect("64-byte signature");
    VerifyingKey::from_bytes(&expected_public_key)
        .expect("public key")
        .verify_strict(&assembled_payload, &signature)
        .expect("legacy strict-audit verifier accepts assembled evidence");

    let record_dir = store.root.join(RECORDS_DIR).join(&request_key);
    let reservation: Reservation =
        read_json(&record_dir.join("reservation.json")).expect("reservation");
    if let IpcRequest::Sign { context, .. } = &request {
        assert_eq!(reservation.context, *context);
    } else {
        panic!("expected sign request");
    }

    let replay = store
        .handle_request_at(request, now + 1)
        .expect("idempotent replay");
    assert_eq!(replay, IpcResponse::Sign(first_result.clone()));
    let inspect = store
        .handle_request_at(
            IpcRequest::Inspect {
                schema_version: IPC_SCHEMA.to_owned(),
                installation_id: "install-01".to_owned(),
                request_id: "request-01".to_owned(),
                purpose: "rollback_strict_audit_v1".to_owned(),
                provider_id: ExplicitNull(None),
            },
            now + 1,
        )
        .expect("inspect committed result");
    let IpcResponse::Inspect(inspect) = inspect else {
        panic!("expected inspect result");
    };
    assert_eq!(inspect.status, "committed");
    assert_eq!(inspect.audit_digest.0, first_result.audit_digest.0);
}

#[test]
fn committed_reservation_consumes_exact_batch_request_budget() {
    let (_scratch, store, request, _payload, _request_key, _evidence) = fixture();
    let now = unix_time_ms().expect("clock");
    store
        .handle_request_at(request.clone(), now)
        .expect("first sign");
    let IpcRequest::Sign {
        schema_version,
        installation_id,
        purpose,
        provider_id,
        signer_id,
        grant_id,
        context,
        payload_base64,
        ..
    } = request
    else {
        panic!("expected sign request");
    };
    let second = IpcRequest::Sign {
        schema_version,
        installation_id,
        request_id: "request-02".to_owned(),
        purpose,
        provider_id,
        signer_id,
        grant_id,
        context,
        payload_base64,
    };
    assert!(matches!(
        store.handle_request_at(second, now + 1),
        Err(SignerError::BudgetExhausted)
    ));
}

#[test]
fn committed_response_replay_rechecks_live_grant_revocation() {
    let (_scratch, store, request, _payload, _request_key, _evidence) = fixture();
    let now = unix_time_ms().expect("clock");
    store
        .handle_request_at(request.clone(), now)
        .expect("first sign");
    write_private_new(
        &store.root.join(REVOKED_GRANTS_DIR).join("grant-01.json"),
        b"revoked\n",
    )
    .expect("revoke marker");

    assert!(matches!(
        store.handle_request_at(request, now + 1),
        Err(SignerError::AuthorizationDenied)
    ));
}

#[test]
fn signing_rejects_unbound_caller_purpose_payload_context_and_expiry() {
    let (_scratch, mut store, request, payload, _request_key, _evidence) = fixture();
    let now = unix_time_ms().expect("clock");

    store.caller_uid = store.caller_uid.saturating_add(1);
    assert!(matches!(
        store.handle_request_at(request.clone(), now),
        Err(SignerError::AuthorizationDenied)
    ));
    store.caller_uid = store.installation.callers[0].uid;

    let mut wrong_purpose = request.clone();
    if let IpcRequest::Sign { purpose, .. } = &mut wrong_purpose {
        *purpose = "identity_v2".to_owned();
    }
    assert!(matches!(
        store.handle_request_at(wrong_purpose, now),
        Err(SignerError::Protocol(_))
    ));

    let mut wrong_payload = request.clone();
    if let IpcRequest::Sign { payload_base64, .. } = &mut wrong_payload {
        *payload_base64 = base64::engine::general_purpose::STANDARD.encode(b"different");
    }
    assert!(matches!(
        store.handle_request_at(wrong_payload, now),
        Err(SignerError::CryptoOrBindingInvalid)
    ));

    let mut wrong_context = request.clone();
    if let IpcRequest::Sign { context, .. } = &mut wrong_context {
        context.protocol_context.nonce = "nonce-other".to_owned();
    }
    assert!(matches!(
        store.handle_request_at(wrong_context, now),
        Err(SignerError::CryptoOrBindingInvalid)
    ));

    let mut wrong_grant = request.clone();
    if let IpcRequest::Sign { grant_id, .. } = &mut wrong_grant {
        *grant_id = ExplicitNull(Some("grant-missing".to_owned()));
    }
    assert!(matches!(
        store.handle_request_at(wrong_grant, now),
        Err(SignerError::AuthorizationDenied)
    ));

    assert!(matches!(
        store.handle_request_at(request, now + 700_000),
        Err(SignerError::AuthorizationDenied)
    ));
    assert!(!payload.is_empty());
}

#[test]
fn verify_response_signature_rejects_weak_ed25519_public_key() {
    let mut weak_public = [0u8; 32];
    weak_public[0] = 1;
    let weak_result = SignResult {
        schema_version: IPC_SCHEMA.to_owned(),
        request_id: "req-weak".to_owned(),
        operation_key: ExplicitNull(Some("op-weak".to_owned())),
        status: "committed".to_owned(),
        public_key_base64: ExplicitNull(Some(
            base64::engine::general_purpose::STANDARD.encode(weak_public),
        )),
        signature_base64: ExplicitNull(Some(
            base64::engine::general_purpose::STANDARD.encode([0u8; 64]),
        )),
        provider_attestation: ExplicitNull(None),
        audit_digest: ExplicitNull(Some("11".repeat(32))),
        error_code: ExplicitNull(None),
    };
    assert!(matches!(
        verify_response_signature(&weak_result, &sha256_hex(&weak_public), b"payload"),
        Err(SignerError::RecoveryRequired)
    ));
}

#[test]
fn verify_response_signature_enforces_strict_ed25519_verification() {
    let signing_key = SigningKey::from_bytes(&[23u8; 32]);
    let public_bytes = signing_key.verifying_key().to_bytes();
    let payload = b"strict-local-signer-payload";
    let valid_sig = signing_key.sign(payload);
    let valid_result = SignResult {
        schema_version: IPC_SCHEMA.to_owned(),
        request_id: "req-strict".to_owned(),
        operation_key: ExplicitNull(Some("op-strict".to_owned())),
        status: "committed".to_owned(),
        public_key_base64: ExplicitNull(Some(
            base64::engine::general_purpose::STANDARD.encode(public_bytes),
        )),
        signature_base64: ExplicitNull(Some(
            base64::engine::general_purpose::STANDARD.encode(valid_sig.to_bytes()),
        )),
        provider_attestation: ExplicitNull(None),
        audit_digest: ExplicitNull(Some("22".repeat(32))),
        error_code: ExplicitNull(None),
    };
    verify_response_signature(&valid_result, &sha256_hex(&public_bytes), payload)
        .expect("canonical Ed25519 signature must pass strict response verification");

    let mut small_order_r_sig = valid_sig.to_bytes();
    small_order_r_sig[..32].fill(0);
    small_order_r_sig[0] = 1;
    let non_strict_result = SignResult {
        signature_base64: ExplicitNull(Some(
            base64::engine::general_purpose::STANDARD.encode(small_order_r_sig),
        )),
        ..valid_result
    };
    assert!(matches!(
        verify_response_signature(&non_strict_result, &sha256_hex(&public_bytes), payload),
        Err(SignerError::RecoveryRequired)
    ));
}

#[path = "store_request_recovery_and_fault_tests.rs"]
mod request_recovery_and_fault_tests;

#[path = "store_management_tests.rs"]
mod management_tests;
