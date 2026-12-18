use super::{
    ModuleArtifactIdentity, WorldError,
    builtin_wasm_materializer::builtin_wasm_module_artifact_bytes_from_manifest,
};

const M5_BUILTIN_HASH_MANIFEST: &str = include_str!("world/artifacts/m5_builtin_modules.sha256");
const M5_BUILTIN_IDENTITY_MANIFEST: &str =
    include_str!("world/artifacts/m5_builtin_modules.identity.json");

#[cfg(all(test, feature = "wasmtime", feature = "test_tier_full"))]
pub(crate) fn m5_builtin_module_ids_manifest() -> Vec<&'static str> {
    super::builtin_wasm_materializer::parse_builtin_module_ids_manifest(include_str!(
        "world/artifacts/m5_builtin_module_ids.txt"
    ))
}

#[cfg(test)]
pub(crate) fn m5_builtin_manifest_hash_tokens(module_id: &str) -> Option<Vec<String>> {
    super::builtin_wasm_materializer::builtin_manifest_hash_tokens(
        M5_BUILTIN_HASH_MANIFEST,
        module_id,
    )
}

pub(crate) fn m5_builtin_wasm_module_artifact_bytes(
    module_id: &str,
) -> Result<Vec<u8>, WorldError> {
    builtin_wasm_module_artifact_bytes_from_manifest(M5_BUILTIN_HASH_MANIFEST, module_id)
}

pub(crate) fn m5_builtin_module_artifact_identity(
    module_id: &str,
    wasm_hash: &str,
) -> Result<ModuleArtifactIdentity, WorldError> {
    super::builtin_wasm_identity_manifest::module_artifact_identity_from_manifest(
        M5_BUILTIN_IDENTITY_MANIFEST,
        "m5_builtin_modules.identity.json",
        module_id,
        wasm_hash,
    )
}
