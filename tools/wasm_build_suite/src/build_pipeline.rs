use oasis7_wasm_build::BuildManifest;
use sha2::{Digest, Sha256};
use std::env;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;
use wasm_encoder::{Module, RawSection};
use wasmparser::Parser;

use super::build_util::{canonical_or_original, normalize_artifact_name};
use super::{BuildError, BuildStdConfig, CargoMetadata, CargoPackage, WASM_ENV_PREFIX};

pub(super) fn read_cargo_metadata(manifest_path: &Path) -> Result<CargoMetadata, BuildError> {
    let args = vec![
        "metadata".to_string(),
        "--manifest-path".to_string(),
        manifest_path.to_string_lossy().to_string(),
        "--locked".to_string(),
        "--format-version".to_string(),
        "1".to_string(),
        "--no-deps".to_string(),
    ];
    let output = run_command_capture("cargo", args.as_slice())?;
    serde_json::from_slice(&output.stdout).map_err(|source| BuildError::Json {
        source,
        context: "parse cargo metadata output".to_string(),
    })
}

pub(super) fn find_package_for_manifest<'a>(
    metadata: &'a CargoMetadata,
    manifest_path: &Path,
) -> Result<&'a CargoPackage, BuildError> {
    let canonical_manifest = canonical_or_original(manifest_path);
    metadata
        .packages
        .iter()
        .find(|package| {
            canonical_or_original(Path::new(package.manifest_path.as_str())) == canonical_manifest
        })
        .or_else(|| metadata.packages.first())
        .ok_or_else(|| {
            BuildError::MetadataInvalid("no package found in cargo metadata output".to_string())
        })
}

pub(super) fn find_wasm_target_name(package: &CargoPackage) -> Result<String, BuildError> {
    let cdylib = package
        .targets
        .iter()
        .find(|target| target.kind.iter().any(|kind| kind == "cdylib"));
    if let Some(target) = cdylib {
        return Ok(normalize_artifact_name(target.name.as_str()));
    }

    let lib = package
        .targets
        .iter()
        .find(|target| target.kind.iter().any(|kind| kind == "lib"));
    if let Some(target) = lib {
        return Ok(normalize_artifact_name(target.name.as_str()));
    }

    Err(BuildError::MetadataInvalid(
        "no lib/cdylib target found in package; ensure the crate exports a library target"
            .to_string(),
    ))
}

pub(super) fn resolve_artifact_path(
    metadata: &CargoMetadata,
    target: &str,
    profile: &str,
    target_name: &str,
) -> PathBuf {
    let profile_dir = match profile {
        "release" => "release",
        "dev" => "debug",
        other => other,
    };
    PathBuf::from(metadata.target_directory.as_str())
        .join(target)
        .join(profile_dir)
        .join(format!("{target_name}.wasm"))
}

pub(super) fn wasm_env_key(suffix: &str) -> String {
    format!("{WASM_ENV_PREFIX}{suffix}")
}

pub(super) fn wasm_env_value(suffix: &str) -> Option<String> {
    env::var(wasm_env_key(suffix)).ok()
}

pub(super) fn wasm_env_value_or_default(suffix: &str, default: &str) -> String {
    wasm_env_value(suffix)
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| default.to_string())
}

#[expect(
    clippy::too_many_arguments,
    reason = "The explicit canonical build receipt fields preserve the existing hash schema"
)]
pub(super) fn compute_build_manifest_hash_with_candidate(
    profile: &str,
    target: &str,
    wasm_toolchain: &str,
    wasm_build_std: &str,
    wasm_build_std_components: &str,
    wasm_build_std_features: &str,
    wasm_deterministic_guard: &str,
    canonicalizer_version: &str,
    container_platform: &str,
    builder_image_ref: &str,
    builder_image_digest: &str,
    candidate: Option<&oasis7_wasm_build::CandidateBuilderEvidence>,
) -> Result<String, BuildError> {
    let payload = BuildManifest {
        source_input_rule_version: oasis7_wasm_build::SOURCE_INPUT_RULE_VERSION,
        profile: profile.to_string(),
        target: target.to_string(),
        wasm_toolchain: wasm_toolchain.to_string(),
        wasm_build_std: wasm_build_std.to_string(),
        wasm_build_std_components: wasm_build_std_components.to_string(),
        wasm_build_std_features: wasm_build_std_features.to_string(),
        wasm_deterministic_guard: wasm_deterministic_guard.to_string(),
        canonicalizer_version: canonicalizer_version.to_string(),
        container_platform: container_platform.to_string(),
        builder_image_ref: candidate.is_none().then(|| builder_image_ref.to_string()),
        builder_image_digest: candidate
            .is_none()
            .then(|| builder_image_digest.to_string()),
        build_suite_version: env!("CARGO_PKG_VERSION").to_string(),
        build_manifest_schema_version: candidate.map(|value| value.build_manifest_schema_version),
        builder_recipe: candidate.map(|value| value.builder_recipe.clone()),
    };
    oasis7_wasm_build::compute_build_manifest_hash(&payload)
        .map_err(|error| BuildError::MetadataInvalid(format!("build manifest failed: {error}")))
}

#[cfg(test)]
pub(super) fn compute_source_hash(
    manifest_path: &Path,
    target: &str,
) -> Result<String, BuildError> {
    oasis7_wasm_build::compute_source_hash(manifest_path, target).map_err(|error| {
        BuildError::MetadataInvalid(format!("source hash closure failed: {error}"))
    })
}

pub(super) fn run_cargo_build(
    manifest_path: &Path,
    target: &str,
    profile: &str,
) -> Result<(), BuildError> {
    let mut args = vec![
        "build".to_string(),
        "--manifest-path".to_string(),
        manifest_path.to_string_lossy().to_string(),
        "--locked".to_string(),
        "--target".to_string(),
        target.to_string(),
        "--profile".to_string(),
        profile.to_string(),
    ];
    let build_std = BuildStdConfig::from_env();
    args.extend(build_std.cargo_unstable_args());
    run_command_capture("cargo", args.as_slice())?;
    Ok(())
}

pub(super) fn validate_workspace_compile_time_determinism(
    metadata: &CargoMetadata,
    manifest_path: &Path,
) -> Result<(), BuildError> {
    let enabled = wasm_env_value("VALIDATE_WORKSPACE_COMPILETIME")
        .map(|raw| parse_truthy(raw.as_str()))
        .unwrap_or(true);
    if !enabled {
        return Ok(());
    }

    let workspace_root = if metadata.workspace_root.trim().is_empty() {
        manifest_path
            .parent()
            .map(canonical_or_original)
            .unwrap_or_else(|| canonical_or_original(manifest_path))
    } else {
        canonical_or_original(Path::new(metadata.workspace_root.as_str()))
    };

    let mut offenders = Vec::new();
    for package in &metadata.packages {
        if package.source.is_some() {
            continue;
        }
        let package_manifest = canonical_or_original(Path::new(package.manifest_path.as_str()));
        if !package_manifest.starts_with(&workspace_root) {
            continue;
        }
        let has_build_script = package
            .targets
            .iter()
            .any(|target| target.kind.iter().any(|kind| kind == "custom-build"));
        let has_proc_macro = package
            .targets
            .iter()
            .any(|target| target.kind.iter().any(|kind| kind == "proc-macro"));
        if !has_build_script && !has_proc_macro {
            continue;
        }

        let mut reasons = Vec::new();
        if has_build_script {
            reasons.push("build.rs");
        }
        if has_proc_macro {
            reasons.push("proc-macro");
        }
        offenders.push(format!(
            "{} ({}) uses disallowed {}",
            package.name,
            package_manifest.display(),
            reasons.join("+")
        ));
    }

    if offenders.is_empty() {
        return Ok(());
    }

    Err(BuildError::MetadataInvalid(format!(
        "workspace compile-time nondeterminism guard blocked packages: {}",
        offenders.join("; ")
    )))
}

pub(super) fn parse_truthy(value: &str) -> bool {
    matches!(
        value,
        "1" | "true" | "TRUE" | "True" | "yes" | "YES" | "Yes" | "on" | "ON" | "On"
    )
}

fn run_command_capture(program: &str, args: &[String]) -> Result<std::process::Output, BuildError> {
    let mut command = Command::new(program);
    command.env_remove("RUSTC_WRAPPER");
    for arg in args {
        command.arg(OsStr::new(arg));
    }
    let output = command
        .output()
        .map_err(|source| BuildError::Io { path: None, source })?;

    if !output.status.success() {
        return Err(BuildError::CommandFailed {
            program: program.to_string(),
            args: args.to_vec(),
            status_code: output.status.code(),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
        });
    }
    Ok(output)
}

// Strip custom sections (debug/producers/name/path metadata) so hash checks track
// executable Wasm semantics instead of host/toolchain metadata drift.
pub(super) fn canonicalize_wasm_bytes(wasm_bytes: &[u8]) -> Result<Vec<u8>, BuildError> {
    let mut module = Module::new();
    for payload in Parser::new(0).parse_all(wasm_bytes) {
        let payload = payload.map_err(|source| BuildError::WasmTransform {
            context: "parse wasm payload".to_string(),
            source,
        })?;
        let Some((section_id, section_range)) = payload.as_section() else {
            continue;
        };

        if section_id == 0 {
            continue;
        }

        let section_bytes = usize::try_from(section_range.start)
            .ok()
            .zip(usize::try_from(section_range.end).ok())
            .and_then(|(start, end)| wasm_bytes.get(start..end))
            .ok_or_else(|| {
                BuildError::MetadataInvalid(format!(
                    "invalid wasm section range start={} end={} len={}",
                    section_range.start,
                    section_range.end,
                    wasm_bytes.len()
                ))
            })?;
        module.section(&RawSection {
            id: section_id,
            data: section_bytes,
        });
    }
    Ok(module.finish())
}

pub(super) fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}
