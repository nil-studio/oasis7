#![cfg(test)]

fn unsupported() {
    let root = crate::namespace_tests::Root::new();
    assert!(matches!(
        crate::create_directory(&root.0),
        Err(crate::Error::Unsupported)
    ));
    assert!(!root.0.exists());
}
pub fn namespace() {
    unsupported();
}
pub fn security() {
    unsupported();
}
pub fn process() {
    unsupported();
}
pub fn child() {}
