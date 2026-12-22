#![allow(unused_imports, dead_code)]
use super::*;

#[test]
fn same_request_id_cannot_change_signer_even_with_another_exact_grant_item() {
    let (_scratch, store, mut request, payload, request_key, _evidence) = fixture();
    let now = unix_time_ms().expect("clock");
    store
        .handle_request_at(request.clone(), now)
        .expect("initial sign");
    let mut policy: Policy = read_control(
        &store.root.join(POLICY_FILE),
        store.control_owner_uid,
        store.control_group_gid,
    )
    .expect("policy");
    let mut second_key = policy.key_bindings[0].clone();
    second_key.signer_id = "signer-02".to_owned();
    policy.key_bindings.push(second_key);
    fs::write(
        store.root.join(POLICY_FILE),
        canonical_json(&policy).expect("policy bytes"),
    )
    .expect("update policy fixture");

    let mut grant: BatchGrant = read_control(
        &store.root.join(GRANTS_DIR).join("grant-01.json"),
        store.control_owner_uid,
        store.control_group_gid,
    )
    .expect("grant");
    let mut second_item = grant.items[0].clone();
    second_item.signer_id = "signer-02".to_owned();
    second_item.operation_key = operation_key(
        &store.installation.installation_id,
        &store.installation.deployment_id,
        "network-01",
        "rollback_strict_audit_v1",
        "signer-02",
        &crate::identity::sha256(&payload),
    )
    .expect("second operation key");
    grant.items.push(second_item);
    fs::write(
        store.root.join(GRANTS_DIR).join("grant-01.json"),
        canonical_json(&grant).expect("grant bytes"),
    )
    .expect("update grant fixture");

    if let IpcRequest::Sign { signer_id, .. } = &mut request {
        *signer_id = "signer-02".to_owned();
    }
    let Err(error) = store.handle_request_at(request, now) else {
        panic!("changed signer reused a request ID");
    };
    assert_eq!(error.code(), "ID_CONFLICT", "unexpected error: {error:?}");
    assert!(store.root.join(RECORDS_DIR).join(request_key).is_dir());
}

#[test]
fn reservation_without_result_recovers_same_request_but_staging_requires_recovery() {
    let (_scratch, store, request, _payload, request_key, _evidence) = fixture();
    let now = unix_time_ms().expect("clock");
    let authorized = store.authorize(&request, now).expect("authorization");
    let record_dir = store.root.join(RECORDS_DIR).join(&request_key);
    create_private_dir(&record_dir).expect("reservation directory");
    sync_dir(&store.root.join(RECORDS_DIR)).expect("records sync");
    let reservation = store.make_reservation(&authorized);
    write_private_new(
        &record_dir.join("reservation.json"),
        &canonical_json(&reservation).expect("reservation bytes"),
    )
    .expect("persist reservation");
    sync_dir(&record_dir).expect("reservation sync");

    let recovered = store
        .handle_request_at(request.clone(), now + 1)
        .expect("recover reservation");
    assert!(
        matches!(recovered, IpcResponse::Sign(SignResult { status, .. }) if status == "committed")
    );

    let second = fixture();
    let (_scratch, interrupted_store, interrupted_request, _payload, interrupted_key, _evidence) =
        second;
    let interrupted_dir = interrupted_store
        .root
        .join(RECORDS_DIR)
        .join(interrupted_key);
    create_private_dir(&interrupted_dir).expect("interrupted reservation directory");
    let authorized = interrupted_store
        .authorize(&interrupted_request, now)
        .expect("interrupted authorization");
    write_private_new(
        &interrupted_dir.join("reservation.json"),
        &canonical_json(&interrupted_store.make_reservation(&authorized))
            .expect("interrupted reservation bytes"),
    )
    .expect("interrupted reservation");
    create_private_dir(&interrupted_dir.join(".result-staging-crash")).expect("staging residue");
    assert!(matches!(
        interrupted_store.handle_request_at(interrupted_request, now + 1),
        Err(SignerError::RecoveryRequired)
    ));
}

#[test]
fn reservation_sync_fault_keeps_exact_request_recoverable() {
    let (_scratch, store, request, _payload, request_key, _evidence) = fixture();
    let now = unix_time_ms().expect("clock");
    store
        .test_fault
        .set(Some(StoreFaultPoint::AfterReservationSync));

    assert!(matches!(
        store.handle_request_at(request.clone(), now),
        Err(SignerError::PersistenceFailed(_))
    ));
    let record_dir = store.root.join(RECORDS_DIR).join(request_key);
    assert!(record_dir.join("reservation.json").is_file());
    assert!(!record_dir.join("result").exists());

    let recovered = store
        .handle_request_at(request, now + 1)
        .expect("same durable reservation can resume");
    assert!(matches!(
        recovered,
        IpcResponse::Sign(SignResult { status, .. }) if status == "committed"
    ));
}

#[test]
fn staging_sync_and_pre_rename_faults_fail_closed_for_recovery() {
    for point in [
        StoreFaultPoint::AfterResultStagingSync,
        StoreFaultPoint::BeforeResultRename,
    ] {
        let (_scratch, store, request, _payload, request_key, _evidence) = fixture();
        let now = unix_time_ms().expect("clock");
        store.test_fault.set(Some(point));

        assert!(matches!(
            store.handle_request_at(request.clone(), now),
            Err(SignerError::PersistenceFailed(_))
        ));
        let record_dir = store.root.join(RECORDS_DIR).join(request_key);
        assert!(has_result_staging(&record_dir).expect("inspect staging"));
        assert!(!record_dir.join("result").exists());
        assert!(matches!(
            store.handle_request_at(request, now + 1),
            Err(SignerError::RecoveryRequired)
        ));
    }
}

#[test]
fn post_rename_sync_fault_requires_durable_parent_sync_before_replay() {
    let (_scratch, store, request, _payload, request_key, _evidence) = fixture();
    let now = unix_time_ms().expect("clock");
    store
        .test_fault
        .set(Some(StoreFaultPoint::AfterResultRename));

    assert!(matches!(
        store.handle_request_at(request.clone(), now),
        Err(SignerError::PersistenceFailed(_))
    ));
    let record_dir = store.root.join(RECORDS_DIR).join(request_key);
    assert!(record_dir.join("result").is_dir());

    store
        .test_fault
        .set(Some(StoreFaultPoint::BeforeReplayParentSync));
    assert!(matches!(
        store.handle_request_at(request.clone(), now + 1),
        Err(SignerError::PersistenceFailed(_))
    ));

    let replay = store
        .handle_request_at(request, now + 1)
        .expect("visible committed result replays");
    assert!(matches!(
        replay,
        IpcResponse::Sign(SignResult { status, .. }) if status == "committed"
    ));
}

#[test]
fn admin_key_create_returns_public_key_only_and_persists_signer_owned_files() {
    let (_scratch, store, _request, _payload, _request_key, _evidence) = fixture();
    let admin = crate::admin::AdminStore::from_signer_fixture(&store);
    let public_key = admin
        .create_key("signer-02", "rollback_strict_audit_v1")
        .expect("create fixture key");
    assert_eq!(
        admin.key_public("signer-02").expect("read public"),
        public_key
    );

    let key_dir = store.root.join("keys/signer-02");
    let seed_path = key_dir.join("seed.bin");
    let seed_metadata = fs::metadata(&seed_path).expect("seed metadata");
    assert_eq!(seed_metadata.uid(), store.signer_uid);
    assert_eq!(seed_metadata.gid(), store.installation.signer_gid);
    assert_eq!(seed_metadata.permissions().mode() & 0o7777, 0o600);
    let seed: [u8; 32] = fs::read(seed_path)
        .expect("test-only seed inspection")
        .try_into()
        .expect("32-byte seed");
    assert_eq!(
        SigningKey::from_bytes(&seed).verifying_key().to_bytes(),
        public_key
    );
}

#[test]
fn admin_policy_install_requires_exact_digest_disabled_state_and_immutable_revision() {
    let (_scratch, store, _request, _payload, _request_key, _evidence) = fixture();
    let admin = crate::admin::AdminStore::from_signer_fixture(&store);
    let mut policy: Policy = read_control(
        &store.root.join(POLICY_FILE),
        store.control_owner_uid,
        store.control_group_gid,
    )
    .expect("fixture policy");
    policy.enabled_purposes.clear();
    policy.policy_revision = "policy-02".to_owned();
    let bytes = canonical_json(&policy).expect("candidate bytes");
    let digest = sha256_hex(&bytes);

    admin
        .install_policy_candidate(&bytes, &digest)
        .expect("install disabled candidate");
    admin
        .install_policy_candidate(&bytes, &digest)
        .expect("same exact candidate is idempotent");

    let mut changed = policy;
    changed.limits.max_payload_bytes -= 1;
    let changed_bytes = canonical_json(&changed).expect("changed candidate");
    assert!(matches!(
        admin.install_policy_candidate(&changed_bytes, &sha256_hex(&changed_bytes)),
        Err(SignerError::IdConflict)
    ));
    assert!(matches!(
        admin.install_policy_candidate(&bytes, &"00".repeat(32)),
        Err(SignerError::AuthorizationDenied)
    ));
}

#[test]
fn admin_intent_before_target_publication_blocks_signing_until_exact_retry() {
    let (_scratch, store, request, _payload, _request_key, _evidence) = fixture();
    let admin = crate::admin::AdminStore::from_signer_fixture(&store);
    let mut policy: Policy = read_control(
        &store.root.join(POLICY_FILE),
        store.control_owner_uid,
        store.control_group_gid,
    )
    .expect("fixture policy");
    policy.enabled_purposes.clear();
    policy.policy_revision = "policy-maintenance-prepublish".to_owned();
    let bytes = canonical_json(&policy).expect("candidate bytes");
    let digest = sha256_hex(&bytes);

    admin
        .test_fault
        .set(Some(crate::admin::AdminFaultPoint::AfterIntentSync));
    assert!(matches!(
        admin.install_policy_candidate(&bytes, &digest),
        Err(SignerError::PersistenceFailed(_))
    ));
    let maintenance: MaintenanceRecord = read_control(
        &store.root.join(MAINTENANCE_FILE),
        store.control_owner_uid,
        store.control_group_gid,
    )
    .expect("durable prepared intent");
    assert_eq!(maintenance.phase, "prepared");
    assert!(matches!(
        store.handle_request_at(request.clone(), unix_time_ms().expect("clock")),
        Err(SignerError::RecoveryRequired)
    ));

    admin
        .install_policy_candidate(&bytes, &digest)
        .expect("same exact operation resumes");
    let maintenance: MaintenanceRecord = read_control(
        &store.root.join(MAINTENANCE_FILE),
        store.control_owner_uid,
        store.control_group_gid,
    )
    .expect("committed intent");
    assert_eq!(maintenance.phase, "committed");
    let result = store.handle_request_at(request, unix_time_ms().expect("clock"));
    assert!(
        matches!(&result, Err(SignerError::InvalidInput(_))),
        "unexpected result after exact retry: {result:?}"
    );
}

#[test]
fn admin_published_target_sync_ambiguity_stays_blocked_until_retry_syncs_target() {
    let (_scratch, store, request, _payload, _request_key, _evidence) = fixture();
    let admin = crate::admin::AdminStore::from_signer_fixture(&store);
    let mut policy: Policy = read_control(
        &store.root.join(POLICY_FILE),
        store.control_owner_uid,
        store.control_group_gid,
    )
    .expect("fixture policy");
    policy.enabled_purposes.clear();
    policy.policy_revision = "policy-maintenance-postpublish".to_owned();
    let bytes = canonical_json(&policy).expect("candidate bytes");
    let digest = sha256_hex(&bytes);

    admin.test_fault.set(Some(
        crate::admin::AdminFaultPoint::AfterTargetPublishBeforeParentSync,
    ));
    assert!(matches!(
        admin.install_policy_candidate(&bytes, &digest),
        Err(SignerError::PersistenceFailed(_))
    ));
    assert_eq!(
        fs::read(store.root.join(POLICY_FILE)).expect("published target"),
        bytes
    );
    assert!(matches!(
        store.handle_request_at(request.clone(), unix_time_ms().expect("clock")),
        Err(SignerError::RecoveryRequired)
    ));

    admin
        .install_policy_candidate(&bytes, &digest)
        .expect("exact retry syncs target and commits intent");
    let result = store.handle_request_at(request, unix_time_ms().expect("clock"));
    assert!(
        matches!(&result, Err(SignerError::InvalidInput(_))),
        "unexpected result after exact retry: {result:?}"
    );
}

#[test]
fn interrupted_key_create_without_complete_staging_remains_manual_recovery() {
    let (_scratch, store, request, _payload, _request_key, _evidence) = fixture();
    let admin = crate::admin::AdminStore::from_signer_fixture(&store);
    admin
        .test_fault
        .set(Some(crate::admin::AdminFaultPoint::AfterIntentSync));

    assert!(matches!(
        admin.create_key("signer-02", "rollback_strict_audit_v1"),
        Err(SignerError::PersistenceFailed(_))
    ));
    assert!(matches!(
        store.handle_request_at(request, unix_time_ms().expect("clock")),
        Err(SignerError::RecoveryRequired)
    ));
    assert!(matches!(
        admin.create_key("signer-02", "rollback_strict_audit_v1"),
        Err(SignerError::RecoveryRequired)
    ));
    assert!(!store.root.join("keys/signer-02").exists());
}

#[test]
fn key_create_post_rename_retry_returns_same_public_key_and_commits_intent() {
    let (_scratch, store, request, _payload, _request_key, _evidence) = fixture();
    let admin = crate::admin::AdminStore::from_signer_fixture(&store);
    admin.test_fault.set(Some(
        crate::admin::AdminFaultPoint::AfterTargetPublishBeforeParentSync,
    ));
    assert!(matches!(
        admin.create_key("signer-02", "rollback_strict_audit_v1"),
        Err(SignerError::PersistenceFailed(_))
    ));
    let public_path = store.root.join("keys/signer-02/public.bin");
    let first_public = fs::read(&public_path).expect("published public key");
    assert!(matches!(
        store.handle_request_at(request.clone(), unix_time_ms().expect("clock")),
        Err(SignerError::RecoveryRequired)
    ));

    let retried_public = admin
        .create_key("signer-02", "rollback_strict_audit_v1")
        .expect("retry validates and syncs published key");
    assert_eq!(first_public, retried_public);
    assert_eq!(
        first_public,
        fs::read(public_path).expect("same public key")
    );
    assert!(matches!(
        store.handle_request_at(request, unix_time_ms().expect("clock")),
        Ok(IpcResponse::Sign(SignResult { status, .. })) if status == "committed"
    ));
}

#[test]
fn create_only_admin_link_residue_fails_closed_and_exact_revoke_retry_recovers() {
    use std::os::unix::fs::MetadataExt;

    let (_scratch, store, request, _payload, _request_key, _evidence) = fixture();
    let admin = crate::admin::AdminStore::from_signer_fixture(&store);
    admin.test_fault.set(Some(
        crate::admin::AdminFaultPoint::AfterCreateOnlyLinkBeforeUnlink,
    ));

    assert!(matches!(
        admin.revoke_grant("grant-01"),
        Err(SignerError::PersistenceFailed(_))
    ));
    let marker_path = store.root.join(REVOKED_GRANTS_DIR).join("grant-01.json");
    assert_eq!(
        fs::symlink_metadata(&marker_path)
            .expect("linked marker")
            .nlink(),
        2
    );
    assert!(matches!(
        store.handle_request_at(request.clone(), unix_time_ms().expect("clock")),
        Err(SignerError::RecoveryRequired)
    ));

    admin
        .revoke_grant("grant-01")
        .expect("same revoke removes staging link and commits intent");
    assert_eq!(
        fs::symlink_metadata(marker_path)
            .expect("single-link marker")
            .nlink(),
        1
    );
    assert!(matches!(
        store.handle_request_at(request, unix_time_ms().expect("clock")),
        Err(SignerError::AuthorizationDenied)
    ));
}

#[test]
fn admin_grant_install_is_immutable_and_revocation_survives_replay() {
    let (_scratch, store, request, _payload, _request_key, _evidence) = fixture();
    let admin = crate::admin::AdminStore::from_signer_fixture(&store);
    let grant_path = store.root.join(GRANTS_DIR).join("grant-01.json");
    let bytes = fs::read(&grant_path).expect("grant bytes");
    let digest = sha256_hex(&bytes);
    admin
        .install_grant_candidate(&bytes, &digest)
        .expect("same grant install is idempotent");

    let mut changed: BatchGrant = serde_json::from_slice(&bytes).expect("grant");
    changed.approval_record_ref = "approval-changed".to_owned();
    let changed_bytes = canonical_json(&changed).expect("changed grant");
    assert!(matches!(
        admin.install_grant_candidate(&changed_bytes, &sha256_hex(&changed_bytes)),
        Err(SignerError::IdConflict)
    ));

    admin.revoke_grant("grant-01").expect("revoke grant");
    admin
        .revoke_grant("grant-01")
        .expect("revoke is idempotent");
    assert!(matches!(
        store.handle_request_at(request, unix_time_ms().expect("clock")),
        Err(SignerError::AuthorizationDenied)
    ));
}

#[test]
fn admin_enable_requires_valid_bound_key_and_disable_is_immediate() {
    let (_scratch, store, request, _payload, _request_key, _evidence) = fixture();
    let admin = crate::admin::AdminStore::from_signer_fixture(&store);
    admin
        .set_purpose_enabled("rollback_strict_audit_v1", false)
        .expect("disable purpose");
    assert!(matches!(
        store.handle_request_at(request.clone(), unix_time_ms().expect("clock")),
        Err(SignerError::AuthorizationDenied)
    ));

    admin
        .set_purpose_enabled("rollback_strict_audit_v1", true)
        .expect("re-enable bound key");
    assert!(matches!(
        store.handle_request_at(request, unix_time_ms().expect("clock")),
        Ok(IpcResponse::Sign(SignResult { status, .. })) if status == "committed"
    ));
}
