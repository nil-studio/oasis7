//! Explicit offline repair; source authority remains the trusted caller's duty.
use super::*;

impl LocalCasStore {
    /// Restore only a corrupt existing member from independently authorized bytes.
    /// Returns the preserved disk evidence path; None means it was already valid.
    /// Stop users of this store first. This does not authorize world rollback.
    pub fn restore_verified_blob(
        &self,
        content_hash: &str,
        bytes: &[u8],
    ) -> Result<Option<PathBuf>, WorldError> {
        let path = self.blob_path(content_hash)?;
        let actual = self.hash_hex(bytes);
        if actual != content_hash {
            return Err(WorldError::BlobHashMismatch {
                expected: content_hash.into(),
                actual,
            });
        }
        let _retention = self.lock_retention()?;
        let metadata = fs::symlink_metadata(&path)?;
        if !metadata.file_type().is_file() {
            return Err(WorldError::DistributedValidationFailed {
                reason: "restore requires an existing regular CAS member".into(),
            });
        }
        match self.get_verified(content_hash) {
            Ok(_) => return Ok(None),
            Err(
                WorldError::BlobHashMismatch { .. }
                | WorldError::DistributedValidationFailed { .. },
            ) => {}
            Err(error) => return Err(error),
        }
        // Preserve exact disk bytes (possibly compressed), without moving the
        // source until the evidence copy has been synced successfully.
        let damaged = fs::read(&path)?;
        let quarantine = self.root.join("quarantine");
        let directory = fs::DirBuilder::new();
        #[cfg(unix)]
        let mut directory = directory;
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            directory.mode(0o700);
        }
        match directory.create(&quarantine) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
        if !fs::symlink_metadata(&quarantine)?.file_type().is_dir() {
            return Err(WorldError::DistributedValidationFailed {
                reason: "quarantine must be a regular directory".into(),
            });
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let metadata = fs::symlink_metadata(&quarantine)?;
            if metadata.mode() & 0o077 != 0 || metadata.uid() != fs::metadata(&self.root)?.uid() {
                return Err(WorldError::DistributedValidationFailed {
                    reason: "quarantine must be private and owned by the CAS owner".into(),
                });
            }
        }
        let evidence = unique_atomic_temp_path(&quarantine.join(content_hash));
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&evidence)?;
        file.write_all(&damaged)?;
        file.sync_all()?;
        drop(file);
        #[cfg(unix)]
        {
            fs::File::open(&quarantine)?.sync_all()?;
            fs::File::open(&self.root)?.sync_all()?;
        }
        self.write_blob_atomic(&path, content_hash, bytes)?;
        self.get_verified(content_hash)?;
        Ok(Some(evidence))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_restore_requires_exact_bytes_and_preserves_damage() {
        let root = crate::tests::temp_dir("restore-exact");
        let store = LocalCasStore::new(&root);
        let bytes = b"original committed payload";
        let hash = store.put_bytes(bytes).unwrap();
        let path = store.blob_path(&hash).unwrap();
        fs::write(&path, b"").unwrap();
        let mismatch_res = store.restore_verified_blob(&hash, b"replacement intent");
        assert!(
            matches!(
                mismatch_res,
                Err(WorldError::BlobHashMismatch { ref expected, .. }) if expected == &hash
            ),
            "expected BlobHashMismatch, got {mismatch_res:?}"
        );
        assert_eq!(fs::read(&path).unwrap(), b"");
        let evidence = store.restore_verified_blob(&hash, bytes).unwrap().unwrap();
        assert_eq!(fs::read(&evidence).unwrap(), b"");
        assert_eq!(store.get_verified(&hash).unwrap(), bytes);
        assert!(store.restore_verified_blob(&hash, bytes).unwrap().is_none());
        assert_eq!(fs::read_dir(root.join("quarantine")).unwrap().count(), 1);
        fs::remove_file(&path).unwrap();
        let missing_res = store.restore_verified_blob(&hash, bytes);
        assert!(
            matches!(missing_res, Err(WorldError::Io(_))),
            "expected Io error on missing member, got {missing_res:?}"
        );
        assert!(!path.exists());
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn restore_preserves_compression_and_configured_hash_algorithm() {
        for algorithm in [HashAlgorithm::Blake3, HashAlgorithm::Sha256] {
            let root = crate::tests::temp_dir("restore-compressed");
            let store = LocalCasStore::new_with_hash_algorithm(&root, algorithm);
            let bytes = vec![11; 16384];
            let hash = store.put_bytes(&bytes).unwrap();
            let path = store.blob_path(&hash).unwrap();
            fs::write(&path, b"damaged").unwrap();
            let evidence = store.restore_verified_blob(&hash, &bytes).unwrap().unwrap();
            assert_eq!(fs::read(evidence).unwrap(), b"damaged");
            assert_eq!(store.get_verified(&hash).unwrap(), bytes);
            assert!(fs::metadata(path).unwrap().len() < bytes.len() as u64);
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[cfg(unix)]
    #[test]
    fn restore_rejects_symlink_without_touching_target() {
        let root = crate::tests::temp_dir("restore-symlink");
        let store = LocalCasStore::new(&root);
        let bytes = b"original";
        let hash = store.put_bytes(bytes).unwrap();
        let path = store.blob_path(&hash).unwrap();
        let external = root.join("external");
        fs::write(&external, b"preserve").unwrap();
        fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(&external, &path).unwrap();
        let symlink_member = store.restore_verified_blob(&hash, bytes);
        assert!(
            matches!(
                symlink_member,
                Err(WorldError::DistributedValidationFailed { ref reason })
                    if reason == "restore requires an existing regular CAS member"
            ),
            "unexpected symlink member error: {symlink_member:?}"
        );
        assert_eq!(fs::read(&external).unwrap(), b"preserve");
        assert!(!root.join("quarantine").exists());
        fs::remove_file(&path).unwrap();
        fs::write(&path, b"damaged").unwrap();
        let external_dir = root.join("external-dir");
        fs::create_dir(&external_dir).unwrap();
        std::os::unix::fs::symlink(&external_dir, root.join("quarantine")).unwrap();
        let symlink_quarantine = store.restore_verified_blob(&hash, bytes);
        assert!(
            matches!(
                symlink_quarantine,
                Err(WorldError::DistributedValidationFailed { ref reason })
                    if reason == "quarantine must be a regular directory"
            ),
            "unexpected symlink quarantine error: {symlink_quarantine:?}"
        );
        assert_eq!(fs::read(&path).unwrap(), b"damaged");
        assert_eq!(fs::read_dir(&external_dir).unwrap().count(), 0);
        fs::remove_file(root.join("quarantine")).unwrap();
        fs::create_dir(root.join("quarantine")).unwrap();
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(root.join("quarantine"), fs::Permissions::from_mode(0o777)).unwrap();
        let mode_quarantine = store.restore_verified_blob(&hash, bytes);
        assert!(
            matches!(
                mode_quarantine,
                Err(WorldError::DistributedValidationFailed { ref reason })
                    if reason == "quarantine must be private and owned by the CAS owner"
            ),
            "unexpected mode quarantine error: {mode_quarantine:?}"
        );
        assert_eq!(fs::read(&path).unwrap(), b"damaged");
        assert_eq!(fs::read_dir(root.join("quarantine")).unwrap().count(), 0);
        assert_eq!(
            fs::metadata(root.join("quarantine"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o777
        );
        fs::remove_dir_all(root).unwrap();
    }
}
