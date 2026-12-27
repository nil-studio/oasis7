//! Runtime error translation and shared manifest helpers for the host-side artifact materializer.
use std::path::{Path, PathBuf};

use super::WorldError;
use oasis7_wasm_materializer::MaterializeError;

pub fn builtin_wasm_distfs_root() -> PathBuf {
    oasis7_wasm_materializer::builtin_wasm_distfs_root(&resource_root())
}

pub fn load_builtin_wasm_with_fetch_fallback(
    module_id: &str,
    expected_hashes: &[&str],
    distfs_root: &Path,
) -> Result<Vec<u8>, WorldError> {
    #[cfg(oasis7_ecs_packaged)]
    for key in ["FETCHER", "COMPILER"] {
        if oasis7_wasm_materializer::builtin_wasm_env_non_empty(key)
            .is_some_and(|value| !Path::new(&value).is_absolute())
        {
            return Err(WorldError::Io(format!(
                "OASIS7_BUILTIN_WASM_{key} must be an absolute path"
            )));
        }
    }
    oasis7_wasm_materializer::load_builtin_wasm_with_fetch_fallback(
        module_id,
        expected_hashes,
        distfs_root,
        &resource_root(),
    )
    .map_err(materialize_world_error)
}

pub fn parse_builtin_module_ids_manifest(manifest: &'static str) -> Vec<&'static str> {
    manifest
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect()
}

fn hash_value_from_manifest_token(token: &'static str) -> Option<&'static str> {
    let value = token
        .split_once('=')
        .map(|(_, hash)| hash)
        .unwrap_or(token)
        .trim();
    if value.is_empty() { None } else { Some(value) }
}

pub fn hash_manifest_for_module(
    hash_manifest: &'static str,
    module_id: &str,
) -> Option<Vec<&'static str>> {
    for line in hash_manifest.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(id) = parts.next() else {
            continue;
        };
        if id == module_id {
            let hashes: Vec<&'static str> =
                parts.filter_map(hash_value_from_manifest_token).collect();
            if !hashes.is_empty() {
                return Some(hashes);
            }
        }
    }
    None
}

#[doc(hidden)]
pub fn builtin_manifest_hash_tokens(
    hash_manifest: &'static str,
    module_id: &str,
) -> Option<Vec<String>> {
    hash_manifest_for_module(hash_manifest, module_id)
        .map(|tokens| tokens.into_iter().map(str::to_string).collect())
}

pub fn builtin_wasm_module_artifact_bytes_from_manifest(
    hash_manifest: &'static str,
    module_id: &str,
) -> Result<Vec<u8>, WorldError> {
    let expected_hashes = hash_manifest_for_module(hash_manifest, module_id).ok_or_else(|| {
        WorldError::ModuleChangeInvalid {
            reason: format!("missing builtin wasm hash manifest entry for module_id={module_id}"),
        }
    })?;
    let distfs_root = builtin_wasm_distfs_root();
    load_builtin_wasm_with_fetch_fallback(module_id, &expected_hashes, &distfs_root).map_err(
        |error| WorldError::ModuleChangeInvalid {
            reason: format!(
                "failed to materialize builtin wasm artifact module_id={module_id}, hashes=[{}], distfs_root={}, err={error:?}",
                expected_hashes.join(","),
                distfs_root.display()
            ),
        },
    )
}

fn materialize_world_error(error: MaterializeError) -> WorldError {
    match error {
        MaterializeError::ModuleChangeInvalid { reason } => {
            WorldError::ModuleChangeInvalid { reason }
        }
        MaterializeError::Io(message) => WorldError::Io(message),
        MaterializeError::Store(error) => WorldError::from(error),
    }
}

#[cfg(oasis7_ecs_packaged)]
fn resource_root() -> PathBuf {
    packaged_root(std::env::current_exe().ok().as_deref())
}

#[cfg(any(oasis7_ecs_packaged, all(test, unix)))]
fn packaged_root(executable: Option<&Path>) -> PathBuf {
    // The ECS assembler installs programs as <bundle>/bin/<program>. Never
    // search the working directory or the parent of an arbitrary executable.
    // A non-directory sentinel disables implicit scripts and temporary files
    // outside that layout, while still allowing an explicit DistFS root.
    executable
        .filter(|exe| exe.is_absolute())
        .and_then(Path::parent)
        .filter(|dir| dir.ends_with("bin"))
        .and_then(Path::parent)
        .filter(|bundle| bundle.parent().is_some())
        .unwrap_or_else(|| Path::new("/dev/null"))
        .to_path_buf()
}

#[cfg(not(oasis7_ecs_packaged))]
fn resource_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..")
}

#[cfg(test)]
mod tests {
    use super::*;

    const _: () = {
        let _ = parse_builtin_module_ids_manifest;
    };

    #[cfg(unix)]
    #[test]
    fn packaged_resources_require_a_known_installation() {
        assert_eq!(
            packaged_root(Some(Path::new("/opt/oasis7/bin/oasis7_chain_runtime"))),
            Path::new("/opt/oasis7")
        );
        for path in [
            None,
            Some("bin/launcher"),
            Some("/tmp/launcher"),
            Some("/bin/launcher"),
        ] {
            assert_eq!(packaged_root(path.map(Path::new)), Path::new("/dev/null"));
        }
    }

    #[test]
    fn adapter_failures_preserve_runtime_error_contracts() {
        assert_eq!(
            parse_builtin_module_ids_manifest(" m4.a \n\n m5.b "),
            vec!["m4.a", "m5.b"]
        );
        assert!(
            matches!(materialize_world_error(MaterializeError::ModuleChangeInvalid { reason: "invalid".into() }),
            WorldError::ModuleChangeInvalid { reason } if reason == "invalid")
        );
        assert!(
            matches!(materialize_world_error(MaterializeError::Io("io".into())),
            WorldError::Io(message) if message == "io")
        );
        assert!(matches!(materialize_world_error(MaterializeError::Store(
            oasis7_proto::world_error::WorldError::BlobHashMismatch { expected: "expected".into(), actual: "actual".into() })),
            WorldError::BlobHashMismatch { expected, actual } if expected == "expected" && actual == "actual"));
    }
}
