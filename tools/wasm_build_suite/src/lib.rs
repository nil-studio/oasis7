#[cfg(test)]
mod artifact_pipeline_contract_tests;

#[cfg(test)]
mod builder_context_tests;

mod build_pipeline;
mod build_timing;
mod build_util;
pub mod cli;
#[cfg(test)]
mod env_prefix_tests;
#[cfg(test)]
mod tests;

pub use build_timing::BuildTimingSnapshot;

use build_pipeline::{
    canonicalize_wasm_bytes, compute_build_manifest_hash_with_candidate, find_package_for_manifest,
    find_wasm_target_name, parse_truthy, read_cargo_metadata, resolve_artifact_path,
    run_cargo_build, sha256_hex, validate_workspace_compile_time_determinism, wasm_env_value,
    wasm_env_value_or_default,
};
#[cfg(test)]
use build_pipeline::{compute_source_hash, wasm_env_key};
use build_util::{canonical_or_original, elapsed_ms, now_unix_ms};
use serde::{Deserialize, Serialize};
use std::env;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

pub const DEFAULT_TARGET: &str = "wasm32-unknown-unknown";
pub const DEFAULT_PROFILE: &str = "release";
pub const DEFAULT_OUT_DIR: &str = ".tmp/wasm-build-suite";
pub const DEFAULT_CANONICALIZER_VERSION: &str = "strip-custom-sections-v1";
pub const DEFAULT_CONTAINER_PLATFORM: &str = "linux-x86_64";
const WASM_ENV_PREFIX: &str = "OASIS7_WASM_";
const BUILD_RECEIPT_SCHEMA_VERSION: u32 = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildRequest {
    pub module_id: String,
    pub manifest_path: PathBuf,
    pub out_dir: PathBuf,
    pub target: String,
    pub profile: String,
    pub dry_run: bool,
}

impl BuildRequest {
    pub fn with_defaults(module_id: impl Into<String>, manifest_path: impl Into<PathBuf>) -> Self {
        Self {
            module_id: module_id.into(),
            manifest_path: manifest_path.into(),
            out_dir: PathBuf::from(DEFAULT_OUT_DIR),
            target: DEFAULT_TARGET.to_string(),
            profile: DEFAULT_PROFILE.to_string(),
            dry_run: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildMetadata {
    pub recorded_at_unix_ms: i64,
    pub module_id: String,
    pub target: String,
    pub profile: String,
    pub wasm_toolchain: String,
    pub wasm_build_std: String,
    pub wasm_build_std_components: String,
    pub wasm_build_std_features: String,
    pub wasm_deterministic_guard: String,
    pub source_manifest_path: String,
    pub source_artifact_path: String,
    pub packaged_wasm_path: String,
    pub build_receipt_path: String,
    #[serde(default)]
    pub source_input_rule_version: Option<u32>,
    #[serde(default)]
    pub source_inputs: Option<Vec<oasis7_wasm_build::SourceInputRecord>>,
    pub source_hash: String,
    pub build_manifest_hash: String,
    pub canonicalizer_version: String,
    pub container_platform: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub builder_image_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub builder_image_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purpose: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build_manifest_schema_version: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub builder_recipe: Option<oasis7_wasm_build::BuilderRecipe>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub builder_execution: Option<oasis7_wasm_build::BuilderExecution>,
    pub build_timing: BuildTimingSnapshot,
    pub wasm_hash_sha256: String,
    pub wasm_size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildReceipt {
    pub schema_version: u32,
    pub recorded_at_unix_ms: i64,
    pub module_id: String,
    pub target: String,
    pub profile: String,
    pub wasm_toolchain: String,
    pub wasm_build_std: String,
    pub wasm_build_std_components: String,
    pub wasm_build_std_features: String,
    pub wasm_deterministic_guard: String,
    pub build_suite_version: String,
    pub source_manifest_path: String,
    pub source_artifact_path: String,
    pub packaged_wasm_path: String,
    #[serde(default)]
    pub source_input_rule_version: Option<u32>,
    #[serde(default)]
    pub source_inputs: Option<Vec<oasis7_wasm_build::SourceInputRecord>>,
    pub source_hash: String,
    pub build_manifest_hash: String,
    pub canonicalizer_version: String,
    pub container_platform: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub builder_image_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub builder_image_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purpose: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build_manifest_schema_version: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub builder_recipe: Option<oasis7_wasm_build::BuilderRecipe>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub builder_execution: Option<oasis7_wasm_build::BuilderExecution>,
    pub build_timing: BuildTimingSnapshot,
    pub wasm_hash_sha256: String,
    pub wasm_size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildOutput {
    pub module_id: String,
    pub source_artifact_path: PathBuf,
    pub packaged_wasm_path: PathBuf,
    pub metadata_path: PathBuf,
    pub receipt_path: PathBuf,
    pub wasm_hash_sha256: Option<String>,
    pub source_input_rule_version: Option<u32>,
    pub source_inputs: Option<Vec<oasis7_wasm_build::SourceInputRecord>>,
    pub source_hash: Option<String>,
    pub build_manifest_hash: Option<String>,
    pub build_timing: Option<BuildTimingSnapshot>,
    pub wasm_size_bytes: Option<u64>,
    pub dry_run: bool,
}

#[derive(Debug)]
pub enum BuildError {
    InvalidArgument(String),
    CommandFailed {
        program: String,
        args: Vec<String>,
        status_code: Option<i32>,
        stderr: String,
    },
    Io {
        path: Option<PathBuf>,
        source: std::io::Error,
    },
    Json {
        source: serde_json::Error,
        context: String,
    },
    ManifestNotFound(PathBuf),
    MetadataInvalid(String),
    ArtifactNotFound(PathBuf),
    WasmTransform {
        context: String,
        source: wasmparser::BinaryReaderError,
    },
}

impl fmt::Display for BuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BuildError::InvalidArgument(msg) => write!(f, "invalid argument: {msg}"),
            BuildError::CommandFailed {
                program,
                args,
                status_code,
                stderr,
            } => {
                write!(
                    f,
                    "command failed: {} {} (status={:?}){}",
                    program,
                    args.join(" "),
                    status_code,
                    if stderr.is_empty() {
                        String::new()
                    } else {
                        format!(", stderr={stderr}")
                    }
                )
            }
            BuildError::Io { path, source } => {
                if let Some(path) = path {
                    write!(f, "io error at {}: {}", path.display(), source)
                } else {
                    write!(f, "io error: {source}")
                }
            }
            BuildError::Json { source, context } => {
                write!(f, "json error ({context}): {source}")
            }
            BuildError::ManifestNotFound(path) => {
                write!(f, "manifest not found: {}", path.display())
            }
            BuildError::MetadataInvalid(msg) => write!(f, "cargo metadata invalid: {msg}"),
            BuildError::ArtifactNotFound(path) => {
                write!(f, "wasm artifact not found: {}", path.display())
            }
            BuildError::WasmTransform { context, source } => {
                write!(f, "wasm transform error ({context}): {source}")
            }
        }
    }
}

impl std::error::Error for BuildError {}

#[derive(Debug, Deserialize)]
struct CargoMetadata {
    #[serde(default)]
    workspace_root: String,
    packages: Vec<CargoPackage>,
    target_directory: String,
}

#[derive(Debug, Deserialize)]
struct CargoPackage {
    #[serde(default)]
    name: String,
    #[serde(default)]
    source: Option<String>,
    manifest_path: String,
    targets: Vec<CargoTarget>,
}

#[derive(Debug, Deserialize)]
struct CargoTarget {
    name: String,
    kind: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct BuildStdConfig {
    enabled: bool,
    components: String,
    features: String,
}

impl BuildStdConfig {
    fn from_env() -> Self {
        let enabled = wasm_env_value("BUILD_STD")
            .map(|value| parse_truthy(value.as_str()))
            .unwrap_or(false);
        let components = wasm_env_value_or_default("BUILD_STD_COMPONENTS", "std,panic_abort");
        let features = wasm_env_value_or_default("BUILD_STD_FEATURES", "");
        Self {
            enabled,
            components,
            features,
        }
    }

    fn cargo_unstable_args(&self) -> Vec<String> {
        if !self.enabled {
            return Vec::new();
        }

        let mut args = Vec::new();
        if !self.components.trim().is_empty() {
            args.push("-Z".to_string());
            args.push(format!("build-std={}", self.components.trim()));
        }
        if !self.features.trim().is_empty() {
            args.push("-Z".to_string());
            args.push(format!("build-std-features={}", self.features.trim()));
        }
        args
    }
}

fn read_candidate_builder(
    request: &BuildRequest,
) -> Result<Option<oasis7_wasm_build::CandidateBuilderEvidence>, BuildError> {
    let Some(path) = std::env::var_os("OASIS7_WASM_CANDIDATE_BUILDER_EVIDENCE") else {
        return Ok(None);
    };
    let invalid = |value: String| BuildError::MetadataInvalid(value);
    if std::env::var("CARGO_BUILD_JOBS").as_deref() != Ok("2") {
        return Err(invalid(
            "candidate recipe requires actual guest CARGO_BUILD_JOBS=2".into(),
        ));
    }
    if std::env::var("CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER").as_deref()
        != Ok("/opt/oasis7-mold/3.0.0-v1/bin/oasis7-mold-gcc")
    {
        return Err(invalid(
            "candidate recipe requires the pinned Linux host mold linker".into(),
        ));
    }
    if std::env::var_os("CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_LINKER").is_some() {
        return Err(invalid(
            "candidate recipe forbids a WASM target linker override".into(),
        ));
    }
    if request.profile != "release"
        || request.target != DEFAULT_TARGET
        || std::env::var_os("OASIS7_WASM_BUILDER_IMAGE_REF").is_some()
        || std::env::var_os("OASIS7_WASM_BUILDER_IMAGE_DIGEST").is_some()
    {
        return Err(invalid("mixed candidate/release builder identity".into()));
    }
    let bytes = fs::read(&path).map_err(|error| invalid(error.to_string()))?;
    let evidence: oasis7_wasm_build::CandidateBuilderEvidence =
        serde_json::from_slice(&bytes).map_err(|error| invalid(error.to_string()))?;
    evidence
        .validate()
        .map_err(|error| invalid(error.to_string()))?;
    oasis7_wasm_build::verify_image_producer_recipe(
        Path::new("/opt/oasis7"),
        &evidence.builder_recipe,
    )
    .map_err(|error| invalid(error.to_string()))?;
    Ok(Some(evidence))
}

pub fn run_build(request: &BuildRequest) -> Result<BuildOutput, BuildError> {
    let candidate = read_candidate_builder(request)?;
    validate_request(request)?;
    let total_started = Instant::now();
    let manifest_path = canonical_or_original(&request.manifest_path);
    if !manifest_path.exists() {
        return Err(BuildError::ManifestNotFound(manifest_path));
    }

    let metadata = read_cargo_metadata(&manifest_path)?;
    validate_workspace_compile_time_determinism(&metadata, &manifest_path)?;
    let package = find_package_for_manifest(&metadata, &manifest_path)?;
    let target_name = find_wasm_target_name(package)?;
    let artifact_path = resolve_artifact_path(
        &metadata,
        request.target.as_str(),
        request.profile.as_str(),
        target_name.as_str(),
    );

    let packaged_wasm_path = request
        .out_dir
        .join(format!("{}.wasm", request.module_id.as_str()));
    let metadata_path = request
        .out_dir
        .join(format!("{}.metadata.json", request.module_id.as_str()));
    let receipt_path = request
        .out_dir
        .join(format!("{}.build-receipt.json", request.module_id.as_str()));

    if request.dry_run {
        return Ok(BuildOutput {
            module_id: request.module_id.clone(),
            source_artifact_path: artifact_path,
            packaged_wasm_path,
            metadata_path,
            receipt_path,
            wasm_hash_sha256: None,
            source_input_rule_version: None,
            source_inputs: None,
            source_hash: None,
            build_manifest_hash: None,
            build_timing: None,
            wasm_size_bytes: None,
            dry_run: true,
        });
    }

    let source_evidence =
        oasis7_wasm_build::compute_source_inputs(&request.manifest_path, &request.target).map_err(
            |e| BuildError::MetadataInvalid(format!("source input closure failed: {e}")),
        )?;
    let cargo_started = Instant::now();
    run_cargo_build(
        manifest_path.as_path(),
        request.target.as_str(),
        request.profile.as_str(),
    )?;
    let cargo_build_ms = elapsed_ms(cargo_started);

    if !artifact_path.exists() {
        return Err(BuildError::ArtifactNotFound(artifact_path));
    }
    let wasm_bytes = fs::read(&artifact_path).map_err(|source| BuildError::Io {
        path: Some(artifact_path.clone()),
        source,
    })?;
    let canonicalize_started = Instant::now();
    let canonical_wasm_bytes = canonicalize_wasm_bytes(&wasm_bytes)?;
    let canonicalize_ms = elapsed_ms(canonicalize_started);
    let hash_started = Instant::now();
    let wasm_size_bytes = u64::try_from(canonical_wasm_bytes.len()).map_err(|_| {
        BuildError::MetadataInvalid("wasm size overflow while converting usize to u64".to_string())
    })?;
    let wasm_hash_sha256 = sha256_hex(&canonical_wasm_bytes);
    let source_manifest_path = manifest_path.to_string_lossy().to_string();
    let after_build = oasis7_wasm_build::compute_source_inputs(&manifest_path, &request.target)
        .map_err(|e| BuildError::MetadataInvalid(format!("source input closure failed: {e}")))?;
    if source_evidence != after_build {
        return Err(BuildError::MetadataInvalid(
            "source inputs changed during build; rebuild required".into(),
        ));
    }
    let source_hash = source_evidence.source_hash.clone();
    let wasm_toolchain = wasm_env_value_or_default("TOOLCHAIN", "");
    let wasm_build_std = wasm_env_value_or_default("BUILD_STD", "0");
    let wasm_build_std_components =
        wasm_env_value_or_default("BUILD_STD_COMPONENTS", "std,panic_abort");
    let wasm_build_std_features = wasm_env_value_or_default("BUILD_STD_FEATURES", "");
    let wasm_deterministic_guard = wasm_env_value_or_default("DETERMINISTIC_GUARD", "1");
    let canonicalizer_version =
        wasm_env_value_or_default("CANONICALIZER_VERSION", DEFAULT_CANONICALIZER_VERSION);
    let container_platform =
        wasm_env_value_or_default("CANONICAL_CONTAINER_PLATFORM", DEFAULT_CONTAINER_PLATFORM);
    let builder_image_ref = wasm_env_value_or_default("BUILDER_IMAGE_REF", "");
    let builder_image_digest = wasm_env_value_or_default("BUILDER_IMAGE_DIGEST", "");
    let build_manifest_hash = compute_build_manifest_hash_with_candidate(
        request.profile.as_str(),
        request.target.as_str(),
        wasm_toolchain.as_str(),
        wasm_build_std.as_str(),
        wasm_build_std_components.as_str(),
        wasm_build_std_features.as_str(),
        wasm_deterministic_guard.as_str(),
        canonicalizer_version.as_str(),
        container_platform.as_str(),
        builder_image_ref.as_str(),
        builder_image_digest.as_str(),
        candidate.as_ref(),
    )?;
    let hash_ms = elapsed_ms(hash_started);

    if let Some(parent) = packaged_wasm_path.parent() {
        fs::create_dir_all(parent).map_err(|source| BuildError::Io {
            path: Some(parent.to_path_buf()),
            source,
        })?;
    }

    fs::write(&packaged_wasm_path, &canonical_wasm_bytes).map_err(|source| BuildError::Io {
        path: Some(packaged_wasm_path.clone()),
        source,
    })?;

    let recorded_at_unix_ms = now_unix_ms();
    let build_timing = BuildTimingSnapshot {
        total_build_wall_ms: 0,
        cargo_build_ms,
        canonicalize_ms,
        hash_ms,
        receipt_write_ms: 0,
        metadata_write_ms: 0,
    };

    let receipt_started = Instant::now();
    let receipt_payload = BuildReceipt {
        schema_version: if candidate.is_some() {
            4
        } else {
            BUILD_RECEIPT_SCHEMA_VERSION
        },
        recorded_at_unix_ms,
        module_id: request.module_id.clone(),
        target: request.target.clone(),
        profile: request.profile.clone(),
        wasm_toolchain: wasm_toolchain.clone(),
        wasm_build_std: wasm_build_std.clone(),
        wasm_build_std_components: wasm_build_std_components.clone(),
        wasm_build_std_features: wasm_build_std_features.clone(),
        wasm_deterministic_guard: wasm_deterministic_guard.clone(),
        build_suite_version: env!("CARGO_PKG_VERSION").to_string(),
        source_manifest_path: source_manifest_path.clone(),
        source_artifact_path: artifact_path.to_string_lossy().to_string(),
        packaged_wasm_path: packaged_wasm_path.to_string_lossy().to_string(),
        source_input_rule_version: Some(source_evidence.source_input_rule_version),
        source_inputs: Some(source_evidence.source_inputs.clone()),
        source_hash: source_hash.clone(),
        build_manifest_hash: build_manifest_hash.clone(),
        canonicalizer_version: canonicalizer_version.clone(),
        container_platform: container_platform.clone(),
        builder_image_ref: candidate.is_none().then(|| builder_image_ref.clone()),
        builder_image_digest: candidate.is_none().then(|| builder_image_digest.clone()),
        purpose: candidate.as_ref().map(|value| value.purpose.clone()),
        build_manifest_schema_version: candidate
            .as_ref()
            .map(|value| value.build_manifest_schema_version),
        builder_recipe: candidate.as_ref().map(|value| value.builder_recipe.clone()),
        builder_execution: candidate
            .as_ref()
            .map(|value| value.builder_execution.clone()),
        build_timing: build_timing.clone(),
        wasm_hash_sha256: wasm_hash_sha256.clone(),
        wasm_size_bytes,
    };
    let receipt_json =
        serde_json::to_vec_pretty(&receipt_payload).map_err(|source| BuildError::Json {
            source,
            context: "serialize build receipt".to_string(),
        })?;
    fs::write(&receipt_path, receipt_json).map_err(|source| BuildError::Io {
        path: Some(receipt_path.clone()),
        source,
    })?;
    let receipt_write_ms = elapsed_ms(receipt_started);

    let metadata_started = Instant::now();
    let metadata_payload = BuildMetadata {
        recorded_at_unix_ms,
        module_id: request.module_id.clone(),
        target: request.target.clone(),
        profile: request.profile.clone(),
        wasm_toolchain,
        wasm_build_std,
        wasm_build_std_components,
        wasm_build_std_features,
        wasm_deterministic_guard,
        source_manifest_path,
        source_artifact_path: artifact_path.to_string_lossy().to_string(),
        packaged_wasm_path: packaged_wasm_path.to_string_lossy().to_string(),
        build_receipt_path: receipt_path.to_string_lossy().to_string(),
        source_input_rule_version: Some(source_evidence.source_input_rule_version),
        source_inputs: Some(source_evidence.source_inputs.clone()),
        source_hash: source_hash.clone(),
        build_manifest_hash: build_manifest_hash.clone(),
        canonicalizer_version,
        container_platform,
        builder_image_ref: candidate.is_none().then_some(builder_image_ref),
        builder_image_digest: candidate.is_none().then_some(builder_image_digest),
        purpose: candidate.as_ref().map(|value| value.purpose.clone()),
        build_manifest_schema_version: candidate
            .as_ref()
            .map(|value| value.build_manifest_schema_version),
        builder_recipe: candidate.as_ref().map(|value| value.builder_recipe.clone()),
        builder_execution: candidate
            .as_ref()
            .map(|value| value.builder_execution.clone()),
        build_timing: BuildTimingSnapshot {
            total_build_wall_ms: 0,
            cargo_build_ms,
            canonicalize_ms,
            hash_ms,
            receipt_write_ms,
            metadata_write_ms: 0,
        },
        wasm_hash_sha256: wasm_hash_sha256.clone(),
        wasm_size_bytes,
    };

    let metadata_json =
        serde_json::to_vec_pretty(&metadata_payload).map_err(|source| BuildError::Json {
            source,
            context: "serialize build metadata".to_string(),
        })?;
    fs::write(&metadata_path, metadata_json).map_err(|source| BuildError::Io {
        path: Some(metadata_path.clone()),
        source,
    })?;
    let metadata_write_ms = elapsed_ms(metadata_started);
    // Persisted timing must include the final rewrite pass as well. We budget
    // that pass using the first measured write durations, then return the
    // exact end-to-end timing in BuildOutput after the rewrites complete.
    let persisted_build_timing = BuildTimingSnapshot {
        total_build_wall_ms: elapsed_ms(total_started)
            .saturating_add(receipt_write_ms)
            .saturating_add(metadata_write_ms),
        cargo_build_ms,
        canonicalize_ms,
        hash_ms,
        receipt_write_ms: receipt_write_ms.saturating_mul(2),
        metadata_write_ms: metadata_write_ms.saturating_mul(2),
    };
    let final_receipt_payload = BuildReceipt {
        build_timing: persisted_build_timing.clone(),
        ..receipt_payload
    };
    let final_receipt_started = Instant::now();
    let final_receipt_json =
        serde_json::to_vec_pretty(&final_receipt_payload).map_err(|source| BuildError::Json {
            source,
            context: "serialize final build receipt".to_string(),
        })?;
    fs::write(&receipt_path, final_receipt_json).map_err(|source| BuildError::Io {
        path: Some(receipt_path.clone()),
        source,
    })?;
    let final_receipt_write_ms = elapsed_ms(final_receipt_started);
    let final_metadata_payload = BuildMetadata {
        build_timing: persisted_build_timing.clone(),
        ..metadata_payload
    };
    let final_metadata_started = Instant::now();
    let final_metadata_json =
        serde_json::to_vec_pretty(&final_metadata_payload).map_err(|source| BuildError::Json {
            source,
            context: "serialize final build metadata".to_string(),
        })?;
    fs::write(&metadata_path, final_metadata_json).map_err(|source| BuildError::Io {
        path: Some(metadata_path.clone()),
        source,
    })?;
    let final_metadata_write_ms = elapsed_ms(final_metadata_started);
    let build_timing = BuildTimingSnapshot {
        total_build_wall_ms: elapsed_ms(total_started),
        cargo_build_ms,
        canonicalize_ms,
        hash_ms,
        receipt_write_ms: receipt_write_ms.saturating_add(final_receipt_write_ms),
        metadata_write_ms: metadata_write_ms.saturating_add(final_metadata_write_ms),
    };

    Ok(BuildOutput {
        module_id: request.module_id.clone(),
        source_artifact_path: artifact_path,
        packaged_wasm_path,
        metadata_path,
        receipt_path,
        wasm_hash_sha256: Some(wasm_hash_sha256),
        source_input_rule_version: Some(source_evidence.source_input_rule_version),
        source_inputs: Some(source_evidence.source_inputs),
        source_hash: Some(source_hash),
        build_manifest_hash: Some(build_manifest_hash),
        build_timing: Some(build_timing),
        wasm_size_bytes: Some(wasm_size_bytes),
        dry_run: false,
    })
}

fn validate_request(request: &BuildRequest) -> Result<(), BuildError> {
    if request.module_id.trim().is_empty() {
        return Err(BuildError::InvalidArgument(
            "module_id is empty".to_string(),
        ));
    }
    if !is_path_safe_module_id(&request.module_id) {
        return Err(BuildError::InvalidArgument(format!(
            "module_id must be path-safe, got {}",
            request.module_id
        )));
    }
    if request.target.trim().is_empty() {
        return Err(BuildError::InvalidArgument("target is empty".to_string()));
    }
    if request.profile != "release" && request.profile != "dev" {
        return Err(BuildError::InvalidArgument(format!(
            "profile must be release or dev, got {}",
            request.profile
        )));
    }
    if request.manifest_path.as_os_str().is_empty() {
        return Err(BuildError::InvalidArgument(
            "manifest_path is empty".to_string(),
        ));
    }
    Ok(())
}

fn is_path_safe_module_id(value: &str) -> bool {
    let trimmed = value.trim();
    !trimmed.is_empty()
        && trimmed == value
        && trimmed != "."
        && trimmed != ".."
        && trimmed
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}
