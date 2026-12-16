//! Bounded, private self-owned metadata reads and atomic updates.

use super::MAX_SELF_METADATA_BYTES;
use cap_fs_ext::{FollowSymlinks, OpenOptionsFollowExt};
use cap_std::fs::{Dir, OpenOptions, OpenOptionsExt};
use oasis7_client_storage::private_storage;
use serde::Serialize;
use std::io::Write;
use zeroize::Zeroizing;

pub(super) fn read_private_json<T: serde::de::DeserializeOwned>(
    dir: &Dir,
    name: &str,
) -> Result<T, String> {
    let bytes = Zeroizing::new(private_storage::read_private(
        dir,
        name,
        MAX_SELF_METADATA_BYTES,
    )?);
    oasis7_agent_api::game::parse_request(&bytes)
        .map_err(|_| format!("invalid self-owned metadata file: {name}"))
}

pub(super) fn atomic_replace_private_json<T: Serialize>(
    dir: &Dir,
    name: &str,
    value: &T,
) -> Result<(), String> {
    private_storage::private_directory(dir)?;
    let bytes =
        serde_json::to_vec_pretty(value).map_err(|_| "self-owned metadata encode failed")?;
    if bytes.len() > MAX_SELF_METADATA_BYTES {
        return Err("self-owned metadata exceeds size bound".into());
    }
    let mut nonce = [0u8; 16];
    getrandom::fill(&mut nonce).map_err(|_| "self-owned metadata randomness unavailable")?;
    let temp = format!(".{name}.{}.tmp", hex::encode(nonce));
    let mut options = OpenOptions::new();
    options
        .write(true)
        .create_new(true)
        .mode(0o600)
        .follow(FollowSymlinks::No);
    let mut file = dir
        .open_with(&temp, &options)
        .map_err(|_| "self-owned metadata temporary creation failed")?;
    let result = (|| -> Result<(), String> {
        file.write_all(&bytes)
            .map_err(|_| "self-owned metadata write failed")?;
        file.sync_all()
            .map_err(|_| "self-owned metadata sync failed")?;
        dir.rename(&temp, dir, name)
            .map_err(|_| "self-owned metadata atomic rename failed")?;
        sync_directory(dir)
    })();
    if result.is_err() {
        let _ = dir.remove_file(&temp);
    }
    result
}

pub(super) fn sync_directory(dir: &Dir) -> Result<(), String> {
    let mut options = OpenOptions::new();
    options
        .read(true)
        .follow(FollowSymlinks::No)
        .custom_flags(libc::O_DIRECTORY);
    dir.open_with(".", &options)
        .map_err(|_| "self-owned directory sync open failed")?
        .sync_all()
        .map_err(|_| "self-owned directory sync failed".into())
}
