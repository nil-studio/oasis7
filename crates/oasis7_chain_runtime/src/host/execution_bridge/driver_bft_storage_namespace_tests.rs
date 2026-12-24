use super::*;

struct Root(PathBuf);
impl Root {
    fn new() -> Self {
        let mut random = [0u8; 16];
        getrandom::fill(&mut random).unwrap();
        let path = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "oasis7-header-prefix-guard-{}",
            hex::encode(random)
        ));
        super::super::super::super::controlled_live::private_directory(&path).unwrap();
        Self(path)
    }
}
impl Drop for Root {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn header_prefix_namespace_or_fence_never_heals_missing_or_empty_carrier() {
    for evidence in ["directory", "marker", "fence"] {
        let root = Root::new();
        drop(lock_format(&root.0).unwrap());
        let carrier = root.0.join("bft-format.lock");
        let original = fs::read(&carrier).unwrap();
        match evidence {
            "directory" => fs::create_dir(root.0.join(FORMAL_HEADER_PREFIX_DIRECTORY)).unwrap(),
            "marker" => {
                let mut marker = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(root.0.join(FORMAL_HEADER_PREFIX_MARKER))
                    .unwrap();
                std::io::Write::write_all(&mut marker, b"damaged marker").unwrap();
            }
            "fence" => {
                let mut marker = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(root.0.join("formal-bft-read-required-v1"))
                    .unwrap();
                std::io::Write::write_all(&mut marker, FORMAL_HEADER_PREFIX_DOWNGRADE_FENCE)
                    .unwrap();
            }
            _ => unreachable!(),
        }
        assert!(has_formal_header_prefix_material(&root.0).unwrap());
        // This is the shared formal-material check used by both existing
        // engineering open paths, even if the header marker/origin is lost.
        assert!(super::super::v2::has_formal_bft_material(&root.0).unwrap());
        fs::write(&carrier, []).unwrap();
        assert!(
            lock_format(&root.0).is_err(),
            "upgraded empty carrier with {evidence}"
        );
        assert!(fs::read(&carrier).unwrap().is_empty());
        fs::remove_file(&carrier).unwrap();
        assert!(
            lock_format(&root.0).is_err(),
            "recreated missing carrier with {evidence}"
        );
        assert!(!carrier.exists());
        let mut restored = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&carrier)
            .unwrap();
        std::io::Write::write_all(&mut restored, &original).unwrap();
        drop(restored);
        drop(lock_format(&root.0).unwrap());
        assert!(super::super::v2::has_formal_bft_material(&root.0).unwrap());
        for old in [
            "bft-execution-v1",
            "bft-execution-v2",
            "formal-bft-read-v1",
            "formal-bft-prefix-v1",
        ] {
            assert!(!root.0.join(old).exists());
        }
    }
}
