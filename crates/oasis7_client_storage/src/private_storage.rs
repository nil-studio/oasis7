//! Local encrypted record primitives; callers own payload and authorization semantics.
use std::path::Path;
use zeroize::Zeroizing;

const MAX_PRIVATE_GOAL_FILE_BYTES: usize = 32 * 1024;

#[cfg(unix)]
#[path = "private_storage_unix.rs"]
mod platform;
#[cfg(windows)]
#[path = "private_storage_windows.rs"]
mod platform;
#[cfg(unix)]
pub type Directory = cap_std::fs::Dir;
#[cfg(windows)]
pub type Directory = oasis7_private_fs::windows::PrivateDirectory;
#[cfg(unix)]
pub type RecordLock = std::fs::File;
#[cfg(windows)]
pub type RecordLock = oasis7_private_fs::windows::PrivateFile;
use Directory as Dir;
use chacha20poly1305::{
    XChaCha20Poly1305, XNonce,
    aead::{Aead, KeyInit, Payload},
};
#[cfg(windows)]
use platform::finish_publication;
#[cfg(windows)]
pub(crate) use platform::read_private_key;
#[cfg(all(test, target_os = "linux"))]
use platform::sync;
#[cfg(unix)]
use platform::sync as finish_publication;
pub use platform::{
    lock_record, open_root, private_directory, publish_immutable, read_private,
    replace_bounded_record,
};

#[cfg(test)]
pub(crate) use platform::tests::{RecordBlocker, symlink};

#[cfg(test)]
mod platform_contract_tests {
    #[test]
    fn real_secret_acl_rejects_foreign_read_and_missing_owner_rights_without_healing() {
        super::platform::tests::secret_policy();
    }
    #[test]
    fn real_marker_links_aliases_and_missing_state_never_create_a_new_namespace() {
        super::platform::tests::namespace();
    }
}
use std::path::Component;

fn validate_record_name(name: &str) -> Result<(), String> {
    let mut components = Path::new(name).components();
    if !matches!(components.next(), Some(Component::Normal(_))) || components.next().is_some() {
        return Err("invalid private record name".into());
    }
    Ok(())
}
fn io_error(_: std::io::Error) -> String {
    "private goal filesystem operation failed".into()
}

fn random<const N: usize>() -> Result<[u8; N], String> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|_| "private goal randomness unavailable")?;
    Ok(bytes)
}
const KEY_MARKER: &str = ".key-verifier-v1";
const KEY_MAGIC: &[u8; 8] = b"O7KEY001";
const KEY_AAD: &[u8] = b"oasis7/private-goal-key-verifier/v1";
const KEY_BODY: &[u8] = b"oasis7 private goal namespace key v1";

pub fn verify_key(dir: &Dir, key: &[u8; 32]) -> Result<(), String> {
    let bytes = read_private(dir, KEY_MARKER, 256)?;
    if bytes.len() < 48 || &bytes[..8] != KEY_MAGIC {
        return Err("invalid private goal key verifier".into());
    }
    let plaintext = XChaCha20Poly1305::new(key.into())
        .decrypt(
            &XNonce::try_from(&bytes[8..32]).map_err(|_| "invalid private goal nonce")?,
            Payload {
                msg: &bytes[32..],
                aad: KEY_AAD,
            },
        )
        .map_err(|_| "private goal namespace key mismatch or corruption")?;
    if plaintext.len() != KEY_BODY.len() + 32 || !plaintext.starts_with(KEY_BODY) {
        return Err("invalid private goal key verifier body".into());
    }
    Ok(())
}

fn verify_key_durable(dir: &Dir, key: &[u8; 32]) -> Result<(), String> {
    verify_key(dir, key)?;
    // Finish the platform's publication confirmation for a racing initializer:
    // directory fsync on Unix, retained ProcessCrash namespace on Windows.
    finish_publication(dir)
}

// Prepared operations use their own envelope/domain, while sharing exactly
// the same permission, key-verifier and durable publication boundary.
pub fn publish_record(
    dir: &Dir,
    key: &[u8; 32],
    name: &str,
    magic: &[u8; 8],
    aad: &[u8],
    plaintext: &[u8],
) -> Result<bool, String> {
    publish_bounded_record(
        dir,
        key,
        name,
        magic,
        aad,
        plaintext,
        MAX_PRIVATE_GOAL_FILE_BYTES,
    )
}
pub fn publish_bounded_record(
    dir: &Dir,
    key: &[u8; 32],
    name: &str,
    magic: &[u8; 8],
    aad: &[u8],
    plaintext: &[u8],
    maximum: usize,
) -> Result<bool, String> {
    validate_record_name(name)?;
    private_directory(dir)?;
    verify_key(dir, key)?;
    let bytes = encode_record(key, magic, aad, plaintext, maximum)?;
    publish_immutable(dir, name, &bytes)
}

fn encode_record(
    key: &[u8; 32],
    magic: &[u8; 8],
    aad: &[u8],
    plaintext: &[u8],
    maximum: usize,
) -> Result<Vec<u8>, String> {
    let nonce = random::<24>()?;
    let ciphertext = XChaCha20Poly1305::new(key.into())
        .encrypt(
            &XNonce::from(nonce),
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .map_err(|_| "private prepared goal encryption failed")?;
    let mut bytes = Vec::with_capacity(32 + ciphertext.len());
    bytes.extend_from_slice(magic);
    bytes.extend_from_slice(&nonce);
    bytes.extend_from_slice(&ciphertext);
    if bytes.len() > maximum {
        return Err("private prepared record file exceeds limit".into());
    }
    Ok(bytes)
}

pub fn read_record(
    dir: &Dir,
    key: &[u8; 32],
    name: &str,
    magic: &[u8; 8],
    aad: &[u8],
) -> Result<Option<Zeroizing<Vec<u8>>>, String> {
    read_bounded_record(dir, key, name, magic, aad, MAX_PRIVATE_GOAL_FILE_BYTES)
}
pub fn read_bounded_record(
    dir: &Dir,
    key: &[u8; 32],
    name: &str,
    magic: &[u8; 8],
    aad: &[u8],
    maximum: usize,
) -> Result<Option<Zeroizing<Vec<u8>>>, String> {
    validate_record_name(name)?;
    private_directory(dir)?;
    verify_key(dir, key)?;
    match dir.symlink_metadata(Path::new(name)) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(io_error(error)),
        Ok(_) => (),
    }
    let bytes = read_private(dir, name, maximum)?;
    if bytes.len() < 48 || &bytes[..8] != magic {
        return Err("invalid private prepared goal envelope".into());
    }
    let plaintext = XChaCha20Poly1305::new(key.into())
        .decrypt(
            &XNonce::try_from(&bytes[8..32]).map_err(|_| "invalid private goal nonce")?,
            Payload {
                msg: &bytes[32..],
                aad,
            },
        )
        .map(Zeroizing::new)
        .map_err(|_| "private prepared goal authentication failed")?;
    // Unix readers finish a racing publisher's directory fsync. Windows
    // revalidates its explicitly narrower ProcessCrash namespace profile.
    finish_publication(dir)?;
    Ok(Some(plaintext))
}

/// A marker-less nonempty namespace is never repaired or re-keyed. This includes
/// interrupted initialization temporaries: operator inspection is required.
pub fn initialize_key(dir: &Dir, key: &[u8; 32]) -> Result<(), String> {
    match dir.symlink_metadata(Path::new(KEY_MARKER)) {
        Ok(_) => return verify_key_durable(dir, key),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
        Err(e) => return Err(io_error(e)),
    }
    if dir.entries().map_err(io_error)?.next().is_some() {
        // A concurrent initializer may have published while we inspected.
        // Verify it if present; never adopt any other nonempty namespace.
        return verify_key_durable(dir, key);
    }
    let nonce = random::<24>()?;
    let mut challenge = KEY_BODY.to_vec();
    challenge.extend_from_slice(&random::<32>()?);
    let encrypted = XChaCha20Poly1305::new(key.into())
        .encrypt(
            &XNonce::from(nonce),
            Payload {
                msg: &challenge,
                aad: KEY_AAD,
            },
        )
        .map_err(|_| "private goal key initialization failed")?;
    let mut bytes = Vec::new();
    bytes.extend_from_slice(KEY_MAGIC);
    bytes.extend_from_slice(&nonce);
    bytes.extend_from_slice(&encrypted);
    publish_immutable(dir, KEY_MARKER, &bytes)?;
    // The collision winner is authoritative, including its fsynced key marker.
    verify_key_durable(dir, key)
}

#[cfg(all(test, target_os = "linux"))]
mod linux_tests {
    use super::{random, sync};
    use cap_std::fs::Dir;

    #[test]
    fn private_goal_directory_sync_uses_held_directory_after_rename() {
        let root = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "oasis7-private-goal-sync-{}",
            hex::encode(random::<16>().unwrap())
        ));
        let moved = root.with_extension("moved");
        std::fs::create_dir(&root).unwrap();
        let directory = Dir::open_ambient_dir(&root, cap_std::ambient_authority()).unwrap();
        directory.write("marker", b"held-inode").unwrap();
        std::fs::rename(&root, &moved).unwrap();
        assert!(!root.exists());
        assert!(moved.is_dir());
        // Linux cap-std opened an O_PATH handle. The old into_std_file +
        // sync_all implementation fails EBADF here; capability-relative reopen
        // must sync the same directory even after its ambient path moved.
        sync(&directory).expect("fsync held Linux directory through a readable descriptor");
        assert_eq!(directory.read("marker").unwrap(), b"held-inode");
        assert_eq!(std::fs::read(moved.join("marker")).unwrap(), b"held-inode");
        std::fs::remove_dir_all(&moved).unwrap();
    }
}

#[cfg(test)]
mod name_tests {
    use super::validate_record_name;

    #[test]
    fn records_are_single_relative_names() {
        for name in ["", ".", "..", "../record", "record/child", "/record"] {
            assert!(validate_record_name(name).is_err(), "{name:?}");
        }
        assert!(validate_record_name(".key-verifier-v1").is_ok());
        assert!(validate_record_name("0123456789abcdef").is_ok());
    }
}

#[cfg(test)]
mod record_tests {
    use super::*;

    #[test]
    fn encrypted_records_preserve_namespace_key_and_authenticated_context() {
        let root = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "oasis7-sdk-private-{}",
            hex::encode(random::<16>().unwrap())
        ));
        let directory = open_root(&root).unwrap();
        let key = [7; 32];
        initialize_key(&directory, &key).unwrap();
        assert!(initialize_key(&directory, &[8; 32]).is_err());
        let magic = b"O7TEST01";
        assert!(
            publish_bounded_record(
                &directory, &key, "record", magic, b"context", b"secret", 128
            )
            .unwrap()
        );
        assert!(
            !publish_bounded_record(&directory, &key, "record", magic, b"context", b"other", 128)
                .unwrap()
        );
        let body = read_bounded_record(&directory, &key, "record", magic, b"context", 128)
            .unwrap()
            .unwrap();
        assert_eq!(&*body, b"secret");
        assert!(read_bounded_record(&directory, &key, "record", magic, b"foreign", 128).is_err());
        assert!(
            publish_bounded_record(
                &directory,
                &key,
                "../escape",
                magic,
                b"context",
                b"secret",
                128
            )
            .is_err()
        );
        drop(directory);
        std::fs::remove_dir_all(root).unwrap();
    }
}
