//! Local `0700/0600` no-symlink CSPRNG machine-seal storage profile for
//! self-owned autonomous agent vaults (dark: #9439).
//!
//! Never rotates or regenerates a missing/corrupt seal inside an already
//! initialized state directory. Local filesystem permissions do not isolate a
//! compromised same-UID process.
// dark: #9439

use crate::private_storage as storage;
use cap_std::fs::Dir;
use std::path::Path;
use zeroize::Zeroizing;

/// Filename of the `0600` CSPRNG machine-seal secret inside the `0700` state directory.
// dark: #9439
pub const SEAL_FILE_NAME: &str = ".machine-seal-v1";

const SEAL_RAW_BYTES: usize = 32;
const SEAL_HEX_BYTES: usize = SEAL_RAW_BYTES * 2;

/// Zeroizing CSPRNG machine-seal secret (64 lowercase ASCII hex bytes, within
/// the `12..=1024` byte vault unlock bound).
// dark: #9439
pub struct MachineSeal {
    secret: Zeroizing<Vec<u8>>,
}

impl std::fmt::Debug for MachineSeal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MachineSeal(<redacted>)")
    }
}

impl MachineSeal {
    /// Raw unlock bytes suitable for `IdentityStore`, `OwnerControlStore`, and
    /// `ExecutorControlStore`.
    // dark: #9439
    pub fn as_bytes(&self) -> &[u8] {
        &self.secret
    }
}

/// Loads an existing machine seal or initializes a fresh `0700` state directory
/// and `0600` CSPRNG seal secret.
///
/// Fails closed if `state_dir` already contains any initialized artifacts or
/// vaults while the seal file is missing or corrupt. Never silently rotates or
/// recreates a lost seal key.
// dark: #9439
pub fn load_or_create(state_dir: &Path) -> Result<MachineSeal, String> {
    let dir = storage::open_root(state_dir)?;
    match dir.symlink_metadata(Path::new(SEAL_FILE_NAME)) {
        Ok(_) => return read_and_validate(&dir),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
        Err(_) => return Err("machine seal filesystem operation failed".into()),
    }
    if dir
        .entries()
        .map_err(|_| "machine seal directory inspection failed")?
        .next()
        .is_some()
    {
        // A concurrent initializer may have just published the seal file.
        // Adopt and validate it if present; otherwise fail closed so an
        // initialized state directory never silently receives a replacement key.
        if dir.symlink_metadata(Path::new(SEAL_FILE_NAME)).is_ok() {
            return read_and_validate(&dir);
        }
        return Err(
            "action_required: machine seal missing in initialized state directory; never regenerate replacement key"
                .into(),
        );
    }
    let mut raw = Zeroizing::new([0u8; SEAL_RAW_BYTES]);
    getrandom::fill(&mut *raw).map_err(|_| "machine seal randomness unavailable")?;
    let encoded = Zeroizing::new(hex::encode(*raw).into_bytes());
    storage::publish_immutable(&dir, SEAL_FILE_NAME, &encoded)?;
    read_and_validate(&dir)
}

/// Loads an existing machine seal without creating `state_dir` or generating a
/// new key. Fails closed on missing directory, missing seal, symlink, wrong
/// permissions, or corrupt content.
// dark: #9439
pub fn load_existing(state_dir: &Path) -> Result<MachineSeal, String> {
    let meta =
        std::fs::symlink_metadata(state_dir).map_err(|_| "machine seal state directory missing")?;
    if !meta.is_dir() {
        return Err("machine seal state directory invalid".into());
    }
    let dir = storage::open_root(state_dir)?;
    read_and_validate(&dir)
}

fn read_and_validate(dir: &Dir) -> Result<MachineSeal, String> {
    storage::private_directory(dir)?;
    let bytes = Zeroizing::new(storage::read_private(dir, SEAL_FILE_NAME, SEAL_HEX_BYTES)?);
    if bytes.len() != SEAL_HEX_BYTES
        || !bytes
            .iter()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b))
        || bytes.iter().all(|&b| b == b'0')
    {
        return Err("action_required: machine seal corrupt or invalid".into());
    }
    Ok(MachineSeal { secret: bytes })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity_store::{ExecutorControlStore, IdentityStore, OwnerControlStore};
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::path::PathBuf;

    struct TempRoot(PathBuf);
    impl Drop for TempRoot {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn temp_dir(tag: &str) -> TempRoot {
        let mut nonce = [0u8; 16];
        getrandom::fill(&mut nonce).unwrap();
        TempRoot(
            std::env::temp_dir()
                .canonicalize()
                .unwrap()
                .join(format!("o7-machine-seal-{tag}-{}", hex::encode(nonce))),
        )
    }

    #[test]
    fn machine_seal_creates_0700_dir_and_0600_secret_and_reloads_stably() {
        let root = temp_dir("create");
        let first = load_or_create(&root.0).unwrap();
        assert_eq!(first.as_bytes().len(), SEAL_HEX_BYTES);
        assert!((12..=1024).contains(&first.as_bytes().len()));
        assert_eq!(format!("{first:?}"), "MachineSeal(<redacted>)");

        let dir_mode = std::fs::symlink_metadata(&root.0)
            .unwrap()
            .permissions()
            .mode()
            & 0o7777;
        assert_eq!(dir_mode, 0o700);

        let seal_path = root.0.join(SEAL_FILE_NAME);
        let file_mode = std::fs::symlink_metadata(&seal_path)
            .unwrap()
            .permissions()
            .mode()
            & 0o7777;
        assert_eq!(file_mode, 0o600);

        let second = load_or_create(&root.0).unwrap();
        assert_eq!(first.as_bytes(), second.as_bytes());
        let existing = load_existing(&root.0).unwrap();
        assert_eq!(first.as_bytes(), existing.as_bytes());
    }

    #[test]
    fn machine_seal_fails_closed_when_missing_in_initialized_directory() {
        let root = temp_dir("missing-seal");
        let seal = load_or_create(&root.0).unwrap();
        IdentityStore::create(&root.0.join("identity"), seal.as_bytes()).unwrap();
        let seal_path = root.0.join(SEAL_FILE_NAME);
        std::fs::remove_file(&seal_path).unwrap();

        let err = load_or_create(&root.0).unwrap_err();
        assert!(
            err.contains("machine seal missing"),
            "unexpected error: {err}"
        );
        assert!(
            !seal_path.exists(),
            "must never silently regenerate a lost machine seal"
        );
        assert!(load_existing(&root.0).is_err());
    }

    #[test]
    fn machine_seal_fails_closed_on_corrupt_wrong_length_or_wrong_mode_seal() {
        let root = temp_dir("corrupt");
        let _ = load_or_create(&root.0).unwrap();
        let seal_path = root.0.join(SEAL_FILE_NAME);

        // Wrong length
        std::fs::write(&seal_path, b"deadbeef").unwrap();
        assert!(load_or_create(&root.0).is_err());
        assert!(load_existing(&root.0).is_err());

        // Non-hex content of exact length
        std::fs::write(&seal_path, vec![b'z'; SEAL_HEX_BYTES]).unwrap();
        assert!(load_existing(&root.0).is_err());

        // All-zero content
        std::fs::write(&seal_path, vec![b'0'; SEAL_HEX_BYTES]).unwrap();
        assert!(load_existing(&root.0).is_err());

        // Uppercase hex rejected
        std::fs::write(&seal_path, vec![b'A'; SEAL_HEX_BYTES]).unwrap();
        assert!(load_existing(&root.0).is_err());

        // Valid content with wrong permissions (0644)
        std::fs::write(&seal_path, vec![b'a'; SEAL_HEX_BYTES]).unwrap();
        std::fs::set_permissions(&seal_path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(load_existing(&root.0).is_err());

        // Restore 0600 and add hardlink (nlink > 1)
        std::fs::set_permissions(&seal_path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let alias = root.0.join("seal-hardlink");
        std::fs::hard_link(&seal_path, &alias).unwrap();
        assert!(load_existing(&root.0).is_err());
        std::fs::remove_file(&alias).unwrap();
        assert!(load_existing(&root.0).is_ok());
    }

    #[test]
    fn machine_seal_rejects_symlink_state_dir_and_symlink_seal_file() {
        let root = temp_dir("symlink");
        std::fs::create_dir(&root.0).unwrap();
        let real_dir = root.0.join("real");
        let _ = load_or_create(&real_dir).unwrap();

        // Symlinked state_dir must be rejected
        let link_dir = root.0.join("link-dir");
        symlink(&real_dir, &link_dir).unwrap();
        assert!(load_or_create(&link_dir).is_err());
        assert!(load_existing(&link_dir).is_err());

        // Symlinked seal file inside a 0700 directory must be rejected
        let target_file = root.0.join("external-seal");
        std::fs::write(&target_file, vec![b'b'; SEAL_HEX_BYTES]).unwrap();
        std::fs::set_permissions(&target_file, std::fs::Permissions::from_mode(0o600)).unwrap();
        let linked_state = root.0.join("linked-seal-state");
        let dir = storage::open_root(&linked_state).unwrap();
        drop(dir);
        symlink(&target_file, linked_state.join(SEAL_FILE_NAME)).unwrap();
        assert!(load_or_create(&linked_state).is_err());
        assert!(load_existing(&linked_state).is_err());
    }

    #[test]
    fn machine_seal_load_existing_never_creates_missing_directory() {
        let root = temp_dir("no-create");
        assert!(!root.0.exists());
        assert!(load_existing(&root.0).is_err());
        assert!(!root.0.exists());
    }

    #[test]
    fn machine_seal_unlocks_independent_role_vaults() {
        let root = temp_dir("vaults");
        let seal = load_or_create(&root.0).unwrap();
        let id = IdentityStore::create(&root.0.join("identity"), seal.as_bytes()).unwrap();
        let owner = OwnerControlStore::create(&root.0.join("owner"), seal.as_bytes()).unwrap();
        let exec = ExecutorControlStore::create(&root.0.join("executor"), seal.as_bytes()).unwrap();
        assert_ne!(id.login_seed(), owner.owner_seed());
        assert_ne!(owner.owner_seed(), exec.executor_seed());

        let reloaded = load_existing(&root.0).unwrap();
        let id2 = IdentityStore::open(&root.0.join("identity"), reloaded.as_bytes()).unwrap();
        let owner2 = OwnerControlStore::open(&root.0.join("owner"), reloaded.as_bytes()).unwrap();
        let exec2 =
            ExecutorControlStore::open(&root.0.join("executor"), reloaded.as_bytes()).unwrap();
        assert_eq!(id.login_seed(), id2.login_seed());
        assert_eq!(owner.owner_seed(), owner2.owner_seed());
        assert_eq!(exec.executor_seed(), exec2.executor_seed());
    }
}
