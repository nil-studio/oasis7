use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

pub(super) struct Root(pub(super) PathBuf);
impl Root {
    pub(super) fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        Self(std::env::temp_dir().join(format!(
            "o7-namespace-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        )))
    }
}
impl Drop for Root {
    fn drop(&mut self) {
        if self.0.exists() {
            fs::remove_dir_all(&self.0).unwrap();
        }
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
