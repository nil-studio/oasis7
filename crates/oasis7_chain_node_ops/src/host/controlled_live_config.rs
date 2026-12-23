use std::path::Path;

pub fn read_existing_signing_key(path: &Path) -> Result<ed25519_dalek::SigningKey, String> {
    require_private_owned(path, false)?;
    let bytes = super::controlled_history_cli::read_bounded(path, 128)?;
    let encoded =
        std::str::from_utf8(&bytes).map_err(|_| "invalid existing guarded signing key encoding")?;
    let decoded =
        hex::decode(encoded.trim()).map_err(|_| "invalid existing guarded signing key encoding")?;
    let secret: [u8; 32] = decoded
        .try_into()
        .map_err(|_| "invalid existing guarded signing key length")?;
    Ok(ed25519_dalek::SigningKey::from_bytes(&secret))
}

#[cfg(unix)]
pub fn require_private_owned(path: &Path, directory: bool) -> Result<(), String> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    for component in path.ancestors() {
        let metadata = std::fs::symlink_metadata(component).map_err(|e| e.to_string())?;
        if metadata.file_type().is_symlink() {
            return Err("guarded private input symlink component refused".into());
        }
    }
    let metadata = std::fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    // SAFETY: geteuid takes no arguments and reads the process identity only.
    let current_uid = unsafe { libc::geteuid() };
    let expected_mode = if directory { 0o700 } else { 0o600 };
    if metadata.file_type().is_symlink()
        || metadata.uid() != current_uid
        || metadata.permissions().mode() & 0o777 != expected_mode
        || (directory && !metadata.is_dir())
        || (!directory && !metadata.is_file())
    {
        return Err("guarded storage/key input requires an owned private regular path".into());
    }
    Ok(())
}
#[cfg(not(unix))]
pub fn require_private_owned(_: &Path, _: bool) -> Result<(), String> {
    Err("guarded private key/storage ownership requires Unix".into())
}
