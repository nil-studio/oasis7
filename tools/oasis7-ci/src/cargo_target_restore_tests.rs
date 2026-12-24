    use super::*;
    use crate::cargo_target_fs::next_staging_nonce;
    use std::os::unix::fs::MetadataExt as _;

    fn setup_minimal_cache() -> (PathBuf, PathBuf, VerifiedUnpack) {
        let base = std::env::temp_dir().join(format!(
            "oasis7-verified-unpack-test-{}-{}",
            std::process::id(),
            next_staging_nonce()
        ));
        let root = base.join("repo");
        let cache = base.join("cache");
        let cache_file_dir = cache.join("target/debug/.fingerprint/demo-0123456789abcdef");
        fs::create_dir_all(&cache_file_dir).unwrap();
        fs::create_dir_all(root.join("src")).unwrap();

        let src_file = root.join("src/lib.rs");
        fs::write(&src_file, "pub fn ok() {}\n").unwrap();
        let out_file = cache_file_dir.join("lib-demo");
        let payload = b"demo-rlib-bytes";
        fs::write(&out_file, payload).unwrap();

        let src_meta = fs::symlink_metadata(&src_file).unwrap();
        let out_meta = fs::symlink_metadata(&out_file).unwrap();
        let dir_meta = fs::symlink_metadata(&cache_file_dir).unwrap();
        let root_c = root.canonicalize().unwrap();
        let target_c = root_c.join("target");

        let manifest = format!(
            "{{\"schema_version\":{schema},\"checkout\":\"{checkout}\",\"target\":\"{target}\",\
\"files\":{{\"debug/.fingerprint/demo-0123456789abcdef/lib-demo\":{{\"bytes\":{ob},\"mode\":{om},\"mtime_ns\":{ot},\"sha256\":\"{os}\"}}}},\
\"directories\":{{\"debug/.fingerprint/demo-0123456789abcdef\":{{\"mode\":{dm},\"mtime_ns\":{dt}}}}},\
\"inputs\":{{\"src/lib.rs\":{{\"bytes\":{sb},\"mode\":{sm},\"mtime_ns\":{st},\"sha256\":\"{ss}\"}}}}}}",
            schema = CACHE_SCHEMA,
            checkout = path_to_posix(&root_c),
            target = path_to_posix(&target_c),
            ob = out_meta.len(),
            om = out_meta.permissions().mode() & 0o777,
            ot = out_meta.mtime() * 1_000_000_000 + out_meta.mtime_nsec(),
            os = sha256_hex(payload),
            dm = dir_meta.permissions().mode() & 0o777,
            dt = dir_meta.mtime() * 1_000_000_000 + dir_meta.mtime_nsec(),
            sb = src_meta.len(),
            sm = src_meta.permissions().mode() & 0o777,
            st = src_meta.mtime() * 1_000_000_000 + src_meta.mtime_nsec(),
            ss = sha256_hex(b"pub fn ok() {}\n"),
        );
        fs::write(cache.join("manifest.json"), &manifest).unwrap();

        let mut verified_files = BTreeMap::new();
        verified_files.insert(
            "debug/.fingerprint/demo-0123456789abcdef/lib-demo".to_string(),
            VerifiedFileMeta {
                dev: out_meta.dev(),
                ino: out_meta.ino(),
                bytes: out_meta.len(),
                mode: out_meta.permissions().mode() & 0o777,
            },
        );
        let token = VerifiedUnpack {
            manifest_sha256: sha256_hex(manifest.as_bytes()),
            verified_files,
        };
        (root, cache, token)
    }

    #[test]
    fn verified_unpack_succeeds_on_exact_match_and_fails_closed_on_tamper() {
        let (root, cache, token) = setup_minimal_cache();

        let mut bad_manifest = token.clone();
        bad_manifest.manifest_sha256 = "0".repeat(64);
        let mut rep = BTreeMap::new();
        let err = restore_with_verified_unpack(
            &root,
            &cache,
            1024 * 1024,
            false,
            &[],
            &BTreeSet::new(),
            &mut rep,
            Some(&bad_manifest),
            set_mtime_ns,
        )
        .unwrap_err();
        assert_eq!(err, "verified unpack manifest digest mismatch");

        let mut bad_inode = token.clone();
        bad_inode
            .verified_files
            .get_mut("debug/.fingerprint/demo-0123456789abcdef/lib-demo")
            .unwrap()
            .ino ^= 1;
        let err = restore_with_verified_unpack(
            &root,
            &cache,
            1024 * 1024,
            false,
            &[],
            &BTreeSet::new(),
            &mut rep,
            Some(&bad_inode),
            set_mtime_ns,
        )
        .unwrap_err();
        assert!(err.starts_with("verified unpack file identity mismatch:"), "{err}");

        restore_with_verified_unpack(
            &root,
            &cache,
            1024 * 1024,
            true,
            &[],
            &BTreeSet::new(),
            &mut rep,
            Some(&token),
            set_mtime_ns,
        )
        .unwrap();
        let restored = fs::read(root.join("target/debug/.fingerprint/demo-0123456789abcdef/lib-demo")).unwrap();
        assert_eq!(restored, b"demo-rlib-bytes");

        let _ = fs::remove_dir_all(root.parent().unwrap());
    }
