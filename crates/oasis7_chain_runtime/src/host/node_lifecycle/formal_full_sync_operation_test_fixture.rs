#![cfg_attr(not(feature = "test_tier_full"), allow(dead_code, unused_imports))]
use super::*;

pub(super) struct TestDir(std::path::PathBuf);
impl TestDir {
    pub(super) fn new() -> Self {
        let path = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "oasis7-operation-test-{}",
            local_io::random_id().unwrap()
        ));
        local_io::private_dir(&path).unwrap();
        Self(path)
    }
    pub(super) fn path(&self) -> &std::path::Path {
        &self.0
    }
}
impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub(super) fn policy() -> Policy {
    Policy {
        api_version: "oasis7.formal-full-sync-transfer-policy/v1".into(),
        attempt_timeout_ms: 10_000,
        max_attempts: 2,
        max_encoded_io_bytes: 1024,
        max_exchanges: 4,
        max_proof_pages: 2,
        max_proof_bytes: 1024,
        max_inflight_requests: 1,
        reopen_timeout_ms: 10_000,
    }
}
pub(super) fn identity(policy: &Policy) -> Identity {
    Identity {
        operation_id: local_io::random_id().unwrap(),
        request_digest: "11".repeat(32),
        policy_digest: local_io::digest(policy).unwrap(),
        binding_digest: "22".repeat(32),
    }
}

#[track_caller]
pub(super) fn assert_err_contains<T, E: std::fmt::Debug>(
    result: std::result::Result<T, E>,
    expected: &str,
) {
    let Some(err) = result.err() else {
        panic!("expected error");
    };
    let rendered = format!("{err:?}");
    assert!(
        rendered.contains(expected),
        "expected error containing {expected:?}, got {rendered}"
    );
}

#[track_caller]
pub(super) fn assert_err_any<T, E: std::fmt::Debug>(
    result: std::result::Result<T, E>,
    expected: &[&str],
) {
    let Some(err) = result.err() else {
        panic!("expected error");
    };
    let rendered = format!("{err:?}");
    assert!(
        expected.iter().any(|needle| rendered.contains(needle)),
        "expected error containing one of {expected:?}, got {rendered}"
    );
}
