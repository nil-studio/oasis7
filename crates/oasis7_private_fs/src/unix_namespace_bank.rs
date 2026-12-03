use crate::namespace_tests::Root;
use std::fs;
fn contract() {
    let root = Root::new();
    if crate::supported() {
        crate::create_directory(&root.0).unwrap();
        let path = root.0.join("file");
        let mut file = crate::file_options()
            .unwrap()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        std::io::Write::write_all(&mut file, b"preserved").unwrap();
        file.sync_all().unwrap();
        crate::sync(&path).unwrap();
        assert_eq!(fs::read(path).unwrap(), b"preserved");
    } else {
        assert!(matches!(
            crate::create_directory(&root.0),
            Err(crate::Error::Unsupported)
        ));
        assert!(!root.0.exists());
    }
}
pub fn namespace() {
    contract();
}
pub fn security() {
    contract();
}
pub fn process() {
    contract();
}
pub fn child() {}
