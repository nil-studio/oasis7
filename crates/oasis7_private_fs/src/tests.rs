use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Root(std::path::PathBuf);
impl Root {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        Self(std::env::temp_dir().join(format!(
            "o7-private-fs-{}-{}",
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
fn platform_admission_precedes_any_directory_creation() {
    let root = Root::new();
    let result = create_directory(&root.0);
    if supported() {
        result.unwrap();
        directory(&root.0).unwrap();
    } else {
        assert!(matches!(result, Err(Error::Unsupported)));
        assert!(!root.0.exists());
        assert!(matches!(file_options(), Err(Error::Unsupported)));
        assert!(matches!(open_regular(&root.0), Err(Error::Unsupported)));
        assert!(matches!(sync(&root.0), Err(Error::Unsupported)));
        assert!(!root.0.exists());
    }
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::{io::Write, os::unix::fs::PermissionsExt};

    #[test]
    fn current_permissions_nofollow_and_multi_link_semantics_are_preserved() {
        let root = Root::new();
        create_directory(&root.0).unwrap();
        assert_eq!(
            fs::metadata(&root.0).unwrap().permissions().mode() & 0o777,
            0o700
        );
        let path = root.0.join("original");
        let mut file = file_options()
            .unwrap()
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        file.write_all(b"physical bytes").unwrap();
        file.sync_all().unwrap();
        assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        open_regular(&path).unwrap();
        let alias = root.0.join("alias");
        std::os::unix::fs::symlink(&path, &alias).unwrap();
        assert!(matches!(
            open_regular(&alias),
            Err(Error::Invalid(Invalid::Type))
        ));
        assert!(sync(&alias).is_err());
        fs::hard_link(&path, root.0.join("pack-alias")).unwrap();
        open_regular(&path).unwrap(); // Physical packs legitimately have many aliases.
        fs::set_permissions(&path, fs::Permissions::from_mode(0o622)).unwrap();
        assert!(matches!(
            open_regular(&path),
            Err(Error::Invalid(Invalid::OwnerOrWriteMode))
        ));
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        fs::set_permissions(&root.0, fs::Permissions::from_mode(0o722)).unwrap();
        assert!(matches!(
            directory(&root.0),
            Err(Error::Invalid(Invalid::OwnerOrWriteMode))
        ));
        sync(&root.0).unwrap(); // System ancestor barriers do not require private permissions.
        fs::set_permissions(&root.0, fs::Permissions::from_mode(0o700)).unwrap();
    }

    #[test]
    fn empty_lease_validation_keeps_the_original_handle_and_single_link_rules() {
        let root = Root::new();
        create_directory(&root.0).unwrap();
        let path = root.0.join("lease");
        let mut held = file_options()
            .unwrap()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        held.try_lock_shared().unwrap();
        validate_empty_file(&path, &held).unwrap();
        let contender = open_regular(&path).unwrap();
        assert!(contender.try_lock().is_err());
        let extra = root.0.join("extra");
        fs::hard_link(&path, &extra).unwrap();
        assert!(matches!(
            validate_empty_file(&path, &held),
            Err(Error::Invalid(Invalid::EmptyIdentity))
        ));
        fs::remove_file(extra).unwrap();
        held.write_all(b"x").unwrap();
        assert!(matches!(
            validate_empty_file(&path, &held),
            Err(Error::Invalid(Invalid::EmptyLength))
        ));
        held.set_len(0).unwrap();
        fs::rename(&path, root.0.join("old-lease")).unwrap();
        file_options()
            .unwrap()
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        assert!(matches!(
            validate_empty_file(&path, &held),
            Err(Error::Invalid(Invalid::EmptyIdentity))
        ));
        held.unlock().unwrap();
    }
}
