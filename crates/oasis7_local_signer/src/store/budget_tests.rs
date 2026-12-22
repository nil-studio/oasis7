use std::cell::Cell;
use std::fs;
use std::path::{Path, PathBuf};

use super::*;
use crate::installation::{current_egid, current_uid};
use crate::local_fs::{create_private_dir, write_private_new};
use crate::protocol::{RollbackProtocolContext, SignContext};
use crate::types::{CallerBinding, INSTALLATION_SCHEMA, InstallationConfig};

struct BudgetScratch(PathBuf);

impl BudgetScratch {
    fn new() -> Self {
        let mut random = [0_u8; 8];
        getrandom::fill(&mut random).expect("random scratch suffix");
        let root = std::env::current_dir()
            .expect("working directory")
            .join(format!(
                ".oasis7-local-signer-budget-test-{}-{}",
                std::process::id(),
                hex::encode(random)
            ));
        fs::create_dir(&root).expect("create budget scratch root");
        Self(root)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for BudgetScratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn minimal_budget_store(root: &Path) -> (SignerStore, AuthorizedSign) {
    create_private_dir(root).expect("store root");
    create_private_dir(&root.join("state")).expect("state dir");
    create_private_dir(&root.join(RECORDS_DIR)).expect("records dir");

    let uid = current_uid();
    let caller_uid = uid.checked_add(1).expect("caller uid");
    let gid = current_egid();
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
    let installation = InstallationConfig {
        schema_version: INSTALLATION_SCHEMA.to_owned(),
        installation_id: "install-01".to_owned(),
        deployment_id: "deployment-01".to_owned(),
        store_dir: root.to_string_lossy().into_owned(),
        store_device_id: 1,
        store_inode: 2,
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
    let store = SignerStore {
        installation,
        root: root.to_path_buf(),
        caller_uid,
        signer_uid: uid,
        control_owner_uid: uid,
        control_group_gid: gid,
        test_fault: Cell::new(None),
    };
    let authorized = AuthorizedSign {
        installation_id: "install-01".to_owned(),
        deployment_id: "deployment-01".to_owned(),
        network_id: "network-01".to_owned(),
        policy_revision: "policy-01".to_owned(),
        caller_uid,
        grant_id: "grant-01".to_owned(),
        operation_key: "11".repeat(32),
        request_key: "22".repeat(32),
        request_id: "request-target".to_owned(),
        fingerprint: "33".repeat(32),
        purpose: "rollback_strict_audit_v1".to_owned(),
        signer_id: "signer-01".to_owned(),
        public_key_sha256: "44".repeat(32),
        payload_sha256: "55".repeat(32),
        payload: b"payload".to_vec(),
        context,
        not_before_ms: 1_000,
        expires_at_ms: 2_000,
        max_distinct_requests: 2,
        rollback: None,
    };
    (store, authorized)
}

fn seed_reservation_record(store: &SignerStore, base: &AuthorizedSign, idx: u8, op_byte: u8) {
    let mut seeded = base.clone();
    seeded.operation_key = format!("{op_byte:02x}").repeat(32);
    seeded.request_key = format!("{idx:02x}").repeat(32);
    seeded.request_id = format!("request-{idx:02x}");
    let record_dir = store.root.join(RECORDS_DIR).join(&seeded.request_key);
    create_private_dir(&record_dir).expect("record dir");
    let reservation = store.make_reservation(&seeded);
    let bytes = canonical_json(&reservation).expect("canonical reservation");
    write_private_new(&record_dir.join("reservation.json"), &bytes).expect("write reservation");
}

#[test]
fn check_budget_fails_closed_when_foreign_operations_exceed_scan_limit() {
    let scratch = BudgetScratch::new();
    let (store, authorized) = minimal_budget_store(&scratch.path().join("store"));
    seed_reservation_record(&store, &authorized, 0xa1, 0xf1);
    seed_reservation_record(&store, &authorized, 0xa2, 0xf2);
    seed_reservation_record(&store, &authorized, 0xa3, 0xf3);

    store
        .check_budget_with_scan_limit(&authorized, 3)
        .expect("three foreign records fit within a scan limit of 3");
    let err = store
        .check_budget_with_scan_limit(&authorized, 2)
        .expect_err("third foreign record must trip scan cap instead of unbounded scan");
    assert!(
        matches!(err, SignerError::RecoveryRequired),
        "expected RecoveryRequired on scan limit overflow, got {err:?}"
    );
}

#[test]
fn check_budget_enforces_per_operation_cap_within_scan_limit() {
    let scratch = BudgetScratch::new();
    let (store, authorized) = minimal_budget_store(&scratch.path().join("store"));
    seed_reservation_record(&store, &authorized, 0xb1, 0xf1);
    seed_reservation_record(&store, &authorized, 0xb2, 0x11);
    seed_reservation_record(&store, &authorized, 0xb3, 0x11);

    let err = store
        .check_budget_with_scan_limit(&authorized, 3)
        .expect_err("two matching reservations must exhaust max_distinct_requests=2");
    assert!(
        matches!(err, SignerError::BudgetExhausted),
        "expected BudgetExhausted when per-operation cap reached within scan limit, got {err:?}"
    );
}
