//! Protected-signer formal durability endpoint (Schema 2 only).
#[path = "oasis7_durability_endpoint/formal.rs"]
mod formal_service;
use oasis7_distfs::controlled_authority::replicated_protocol::EndpointRole;
use serde::Deserialize;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn read(path: &Path, limit: u64) -> Result<Vec<u8>, String> {
    let metadata = std::fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if !metadata.is_file() || metadata.len() > limit {
        return Err("endpoint input must be a bounded regular file".into());
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .map_err(|e| e.to_string())?
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > limit {
        return Err("endpoint input size limit".into());
    }
    Ok(bytes)
}
#[cfg(unix)]
fn key(path: &Path) -> Result<ed25519_dalek::SigningKey, String> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let metadata = std::fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    // SAFETY: geteuid reads the current process identity and has no arguments.
    let owner = unsafe { libc::geteuid() };
    if !metadata.is_file() || metadata.permissions().mode() & 0o077 != 0 || metadata.uid() != owner
    {
        return Err("endpoint key must be owned and private".into());
    }
    let bytes = read(path, 128)?;
    let secret: [u8; 32] = hex::decode(
        std::str::from_utf8(&bytes)
            .map_err(|_| "key encoding")?
            .trim(),
    )
    .map_err(|_| "key encoding")?
    .try_into()
    .map_err(|_| "key length")?;
    Ok(ed25519_dalek::SigningKey::from_bytes(&secret))
}
#[cfg(unix)]
fn private_data_dir(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    // SAFETY: geteuid reads the process identity only.
    let owner = unsafe { libc::geteuid() };
    let metadata = std::fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if !metadata.is_dir()
        || metadata.file_type().is_symlink()
        || metadata.uid() != owner
        || metadata.permissions().mode() & 0o077 != 0
    {
        return Err("endpoint data directory must be owned and private".into());
    }
    Ok(())
}
#[cfg(not(unix))]
fn private_data_dir(_: &Path) -> Result<(), String> {
    Err("endpoint requires Unix durability".into())
}
#[cfg(not(unix))]
fn key(_: &Path) -> Result<ed25519_dalek::SigningKey, String> {
    Err("endpoint requires Unix durability".into())
}

fn run(arguments: &[String]) -> Result<(), String> {
    if arguments == ["--help".to_string()] {
        println!(
            "Usage: oasis7_durability_endpoint --config <file>\nSchema 2: formal endpoint with externally pinned initial authorization and protected monotonic oracle; no local receipt/writer keys. Loopback only; cross-host use requires an authenticated encrypted tunnel."
        );
        return Ok(());
    }
    if arguments.len() != 2 || arguments[0] != "--config" || arguments[1].starts_with("--") {
        return Err("Usage: oasis7_durability_endpoint --config <file>".into());
    }
    let path = Path::new(&arguments[1]);
    let config_bytes = read(path, 4 * 1024 * 1024)?;
    let schema: serde_json::Value =
        serde_json::from_slice(&config_bytes).map_err(|e| e.to_string())?;
    if schema
        .get("schema_version")
        .and_then(serde_json::Value::as_u64)
        != Some(2)
    {
        return Err(
            "unsupported endpoint schema_version; formal schema_version 2 is required".into(),
        );
    }
    formal_service::run(&config_bytes, path.parent().unwrap_or(Path::new(".")))
}
fn main() {
    if let Err(error) = run(&std::env::args().skip(1).collect::<Vec<_>>()) {
        eprintln!("{error}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn help_bad_arguments_and_retired_schema_v1_do_not_open_endpoint_storage() {
        assert!(run(&["--help".into()]).is_ok());
        assert!(run(&[]).is_err());
        assert!(run(&["--config".into(), "--help".into()]).is_err());
        let cfg = std::env::temp_dir().join(format!(
            "oasis7-endpoint-schema-v1-test-{}.json",
            std::process::id()
        ));
        std::fs::write(&cfg, br#"{"schema_version":1}"#).unwrap();
        let err = run(&["--config".into(), cfg.display().to_string()]).unwrap_err();
        std::fs::remove_file(&cfg).unwrap();
        assert!(err.contains("schema_version 2 is required"), "{err}");
    }
    #[test]
    #[cfg(unix)]
    fn signer_requires_private_regular_file_and_data_dir() {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let directory =
            std::env::temp_dir().join(format!("oasis7-endpoint-key-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir(&directory).unwrap();
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700)).unwrap();
        let path = directory.join("key");
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .unwrap();
        file.write_all(hex::encode([2u8; 32]).as_bytes()).unwrap();
        drop(file);
        assert!(key(&path).is_ok());
        assert!(private_data_dir(&directory).is_ok());
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(key(&path).is_err());
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(private_data_dir(&directory).is_err());
        let link = directory.join("link");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert!(key(&link).is_err());
        std::fs::remove_dir_all(directory).unwrap();
    }
}
