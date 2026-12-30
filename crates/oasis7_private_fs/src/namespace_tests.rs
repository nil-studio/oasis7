use oasis7_test_support::TestTempDir;
use std::path::PathBuf;

pub(super) struct Root(pub(super) PathBuf, #[allow(dead_code)] TestTempDir);
impl Root {
    pub(super) fn new() -> Self {
        let guard = TestTempDir::new("o7-namespace");
        Self(guard.join("namespace"), guard)
    }
}

#[test]
fn private_namespace_identity_publication_and_resource_bounds() {
    crate::namespace_bank::namespace();
}
#[test]
fn private_namespace_security_facts_and_acl_damage_fail_closed() {
    crate::namespace_bank::security();
}
#[test]
fn private_namespace_process_crash_restart_and_no_inheritance() {
    crate::namespace_bank::process();
}
#[test]
fn private_namespace_child() {
    crate::namespace_bank::child();
}
