use oasis7_wasm_build::DEFAULT_WASM_TARGET;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug)]
struct Options {
    candidate: bool,
    module_ids_path: PathBuf,
    module_manifest_map_path: PathBuf,
    hash_manifest_path: PathBuf,
    identity_manifest_path: PathBuf,
    metadata_dir: PathBuf,
    workspace_root: PathBuf,
    profile: String,
    canonical_platforms_csv: String,
    check_only: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct BuildRecipe {
    profile: String,
    wasm_toolchain: String,
    wasm_target: String,
    wasm_build_std: String,
    wasm_build_std_components: String,
    wasm_build_std_features: String,
    wasm_deterministic_guard: String,
    canonicalizer_version: String,
    container_platform: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    builder_image_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    builder_image_digest: Option<String>,
    build_suite_version: String,
    canonical_platforms: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    build_manifest_schema_version: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    builder_recipe: Option<oasis7_wasm_build::BuilderRecipe>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ModuleIdentityEntry {
    module_id: String,
    hash_tokens: Vec<String>,
    #[serde(default)]
    source_input_rule_version: Option<u32>,
    #[serde(default)]
    source_inputs: Option<Vec<oasis7_wasm_build::SourceInputRecord>>,
    source_hash: String,
    build_manifest_hash: String,
    identity_hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct IdentityManifest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    purpose: Option<String>,
    schema_version: u32,
    module_set: String,
    build_recipe: BuildRecipe,
    modules: Vec<ModuleIdentityEntry>,
}

#[derive(Debug, PartialEq, Eq, Deserialize)]
struct BuildReceipt {
    #[serde(default)]
    purpose: Option<String>,
    #[serde(default)]
    build_manifest_schema_version: Option<u32>,
    #[serde(default)]
    builder_recipe: Option<oasis7_wasm_build::BuilderRecipe>,
    #[serde(default)]
    builder_execution: Option<oasis7_wasm_build::BuilderExecution>,
    #[serde(default)]
    schema_version: Option<u32>,
    module_id: String,
    target: String,
    profile: String,
    wasm_toolchain: String,
    wasm_build_std: String,
    wasm_build_std_components: String,
    wasm_build_std_features: String,
    wasm_deterministic_guard: String,
    #[serde(default)]
    build_suite_version: String,
    #[serde(default)]
    source_input_rule_version: Option<u32>,
    #[serde(default)]
    source_inputs: Option<Vec<oasis7_wasm_build::SourceInputRecord>>,
    source_hash: String,
    build_manifest_hash: String,
    canonicalizer_version: String,
    container_platform: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    builder_image_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    builder_image_digest: Option<String>,
    wasm_hash_sha256: String,
}

pub fn usage() -> &'static str {
    "Usage: cargo run -p oasis7_wasm_materializer --bin oasis7_wasm_identity_sync -- \\
  --module-ids-path <path> \\
  --module-manifest-map-path <path> \\
  --hash-manifest-path <path> \\
  --identity-manifest-path <path> \\
  --metadata-dir <dir> \\
  --workspace-root <dir> \\
  --profile <name> \\
  --canonical-platforms <csv> \\
  [--check]"
}

fn next_flag_value(args: &mut impl Iterator<Item = String>, flag: &str) -> Result<String, String> {
    args.next()
        .ok_or_else(|| format!("missing value for {flag}"))
}

fn next_flag_path(args: &mut impl Iterator<Item = String>, flag: &str) -> Result<PathBuf, String> {
    next_flag_value(args, flag).map(PathBuf::from)
}

fn require_flag<T>(value: Option<T>, flag: &str) -> Result<T, String> {
    value.ok_or_else(|| format!("{flag} is required"))
}

fn parse_args(raw_args: &[String]) -> Result<Options, String> {
    let mut module_ids_path = None;
    let mut module_manifest_map_path = None;
    let mut hash_manifest_path = None;
    let mut identity_manifest_path = None;
    let mut metadata_dir = None;
    let mut workspace_root = None;
    let mut profile = None;
    let mut canonical_platforms_csv = None;
    let mut check_only = false;

    let mut args = raw_args.iter().cloned();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            flag @ "--module-ids-path" => module_ids_path = Some(next_flag_path(&mut args, flag)?),
            flag @ "--module-manifest-map-path" => {
                module_manifest_map_path = Some(next_flag_path(&mut args, flag)?);
            }
            flag @ "--hash-manifest-path" => {
                hash_manifest_path = Some(next_flag_path(&mut args, flag)?);
            }
            flag @ "--identity-manifest-path" => {
                identity_manifest_path = Some(next_flag_path(&mut args, flag)?);
            }
            flag @ "--metadata-dir" => metadata_dir = Some(next_flag_path(&mut args, flag)?),
            flag @ "--workspace-root" => workspace_root = Some(next_flag_path(&mut args, flag)?),
            flag @ "--profile" => profile = Some(next_flag_value(&mut args, flag)?),
            flag @ "--canonical-platforms" => {
                canonical_platforms_csv = Some(next_flag_value(&mut args, flag)?);
            }
            "--check" => check_only = true,
            "-h" | "--help" => return Err(usage().to_string()),
            other => return Err(format!("unknown argument: {other}")),
        }
    }

    Ok(Options {
        candidate: false,
        module_ids_path: require_flag(module_ids_path, "--module-ids-path")?,
        module_manifest_map_path: require_flag(
            module_manifest_map_path,
            "--module-manifest-map-path",
        )?,
        hash_manifest_path: require_flag(hash_manifest_path, "--hash-manifest-path")?,
        identity_manifest_path: require_flag(identity_manifest_path, "--identity-manifest-path")?,
        metadata_dir: require_flag(metadata_dir, "--metadata-dir")?,
        workspace_root: require_flag(workspace_root, "--workspace-root")?,
        profile: require_flag(profile, "--profile")?,
        canonical_platforms_csv: require_flag(canonical_platforms_csv, "--canonical-platforms")?,
        check_only,
    })
}

fn read_module_ids(path: &Path) -> Result<Vec<String>, String> {
    let content = fs::read_to_string(path)
        .map_err(|error| format!("failed to read module ids {}: {error}", path.display()))?;
    let ids: Vec<String> = content
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(ToString::to_string)
        .collect();
    if ids.is_empty() {
        return Err(format!("module ids is empty: {}", path.display()));
    }
    Ok(ids)
}

fn read_module_manifest_map(path: &Path) -> Result<BTreeMap<String, String>, String> {
    let content = fs::read_to_string(path).map_err(|error| {
        format!(
            "failed to read module manifest map {}: {error}",
            path.display()
        )
    })?;

    let mut map = BTreeMap::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(module_id) = parts.next() else {
            continue;
        };
        let Some(manifest_path) = parts.next() else {
            return Err(format!("invalid module manifest map line: {line}"));
        };
        map.insert(module_id.to_string(), manifest_path.to_string());
    }

    Ok(map)
}

fn read_hash_manifest(path: &Path) -> Result<BTreeMap<String, Vec<String>>, String> {
    let content = fs::read_to_string(path)
        .map_err(|error| format!("failed to read hash manifest {}: {error}", path.display()))?;

    let mut map = BTreeMap::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(module_id) = parts.next() else {
            continue;
        };
        let tokens: Vec<String> = parts.map(ToString::to_string).collect();
        if tokens.is_empty() {
            return Err(format!(
                "hash manifest line has no tokens for module_id={module_id}"
            ));
        }
        map.insert(module_id.to_string(), tokens);
    }

    Ok(map)
}

fn parse_hash_value(token: &str) -> &str {
    token.split_once('=').map(|(_, hash)| hash).unwrap_or(token)
}

use crate::builtin_rule_release::is_canonical_lower_hex32 as is_lowercase_sha256_hex;
use crate::sha256_hex;

fn parse_canonical_platforms(raw_csv: &str) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut items = Vec::new();
    for raw in raw_csv.split(',') {
        let candidate = raw.trim();
        if candidate.is_empty() {
            continue;
        }
        if seen.insert(candidate.to_string()) {
            items.push(candidate.to_string());
        }
    }
    items
}

#[cfg(test)]
fn compute_source_hash(module_manifest_path: &Path) -> Result<String, String> {
    oasis7_wasm_build::compute_source_hash(module_manifest_path, DEFAULT_WASM_TARGET)
        .map_err(|error| format!("source hash closure failed: {error}"))
}

fn module_set_from_ids(module_ids: &[String]) -> String {
    let mut set = BTreeSet::new();
    for module_id in module_ids {
        let prefix = module_id.split('.').next().unwrap_or(module_id.as_str());
        set.insert(prefix.to_string());
    }

    if set.len() == 1 {
        set.into_iter()
            .next()
            .unwrap_or_else(|| "builtin".to_string())
    } else {
        "mixed".to_string()
    }
}

fn validate_builder_field_presence(raw: &[u8], candidate: bool) -> Result<(), String> {
    let value: serde_json::Value = serde_json::from_slice(raw).map_err(|e| e.to_string())?;
    let old = ["builder_image_ref", "builder_image_digest"];
    let new = [
        "purpose",
        "build_manifest_schema_version",
        "builder_recipe",
        "builder_execution",
    ];
    if (candidate
        && (old.iter().any(|key| value.get(key).is_some())
            || new.iter().any(|key| value.get(key).is_none())))
        || (!candidate && new.iter().any(|key| value.get(key).is_some()))
    {
        return Err("mixed candidate/release builder fields, including null fields".into());
    }
    Ok(())
}

fn receipt_build_manifest_hash(receipt: &BuildReceipt) -> Result<String, String> {
    let manifest = oasis7_wasm_build::BuildManifest {
        source_input_rule_version: receipt.source_input_rule_version.unwrap_or_default(),
        profile: receipt.profile.clone(),
        target: receipt.target.clone(),
        wasm_toolchain: receipt.wasm_toolchain.clone(),
        wasm_build_std: receipt.wasm_build_std.clone(),
        wasm_build_std_components: receipt.wasm_build_std_components.clone(),
        wasm_build_std_features: receipt.wasm_build_std_features.clone(),
        wasm_deterministic_guard: receipt.wasm_deterministic_guard.clone(),
        canonicalizer_version: receipt.canonicalizer_version.clone(),
        container_platform: receipt.container_platform.clone(),
        builder_image_ref: receipt.builder_image_ref.clone(),
        builder_image_digest: receipt.builder_image_digest.clone(),
        build_suite_version: receipt.build_suite_version.clone(),
        build_manifest_schema_version: receipt.build_manifest_schema_version,
        builder_recipe: receipt.builder_recipe.clone(),
    };
    oasis7_wasm_build::compute_build_manifest_hash(&manifest).map_err(|error| error.to_string())
}

fn validate_receipt_source(
    receipt: &BuildReceipt,
    expected: &oasis7_wasm_build::SourceInputs,
) -> Result<(), String> {
    if receipt.build_suite_version.is_empty() {
        return Err("build receipt is missing its producer Suite version".into());
    }
    oasis7_wasm_build::validate_source_evidence(
        receipt.source_input_rule_version,
        receipt.source_inputs.as_deref(),
        &receipt.source_hash,
        expected,
    )
    .map_err(|e| e.to_string())?;
    let candidate = receipt.purpose.as_deref() == Some("candidate-build");
    if candidate {
        if receipt.schema_version != Some(4)
            || receipt.build_manifest_schema_version != Some(3)
            || receipt.builder_image_ref.is_some()
            || receipt.builder_image_digest.is_some()
        {
            return Err("mixed/unknown candidate receipt version".into());
        }
        let recipe = receipt
            .builder_recipe
            .as_ref()
            .ok_or("candidate receipt missing producer recipe")?;
        receipt
            .builder_execution
            .as_ref()
            .ok_or("candidate receipt missing actual execution identity")?
            .validate(recipe)
            .map_err(|e| e.to_string())?;
    } else if receipt.purpose.is_some()
        || receipt.builder_recipe.is_some()
        || receipt.builder_execution.is_some()
        || receipt.build_manifest_schema_version.is_some()
        || receipt.schema_version != Some(3)
    {
        return Err("legacy/unknown build receipt schema; canonical rebuild required".into());
    }
    let expected_build_hash = receipt_build_manifest_hash(receipt)?;
    if receipt.build_manifest_hash != expected_build_hash {
        return Err(format!(
            "build manifest hash does not bind current rule/tooling expected={expected_build_hash} actual={}",
            receipt.build_manifest_hash
        ));
    }
    if receipt.target != DEFAULT_WASM_TARGET {
        return Err("build receipt target mismatch".into());
    }
    Ok(())
}

fn expected_manifest(options: &Options) -> Result<IdentityManifest, String> {
    let module_ids = read_module_ids(&options.module_ids_path)?;
    let module_manifest_map = read_module_manifest_map(&options.module_manifest_map_path)?;
    let hash_manifest = read_hash_manifest(&options.hash_manifest_path)?;

    let canonical_platforms = parse_canonical_platforms(&options.canonical_platforms_csv);
    if canonical_platforms.is_empty() {
        return Err("canonical platforms list is empty".to_string());
    }

    let mut modules = Vec::new();
    let mut expected_build_recipe: Option<BuildRecipe> = None;
    let mut expected_build_manifest_hash: Option<String> = None;

    for module_id in &module_ids {
        let source_manifest_rel = module_manifest_map
            .get(module_id)
            .ok_or_else(|| format!("module manifest map missing module_id={module_id}"))?;

        let module_manifest_path = if Path::new(source_manifest_rel).is_absolute() {
            PathBuf::from(source_manifest_rel)
        } else {
            options.workspace_root.join(source_manifest_rel)
        };

        if !module_manifest_path.exists() {
            return Err(format!(
                "module manifest path not found module_id={} path={}",
                module_id,
                module_manifest_path.display()
            ));
        }

        let hash_tokens = hash_manifest
            .get(module_id)
            .cloned()
            .ok_or_else(|| format!("hash manifest missing module_id={module_id}"))?;

        for token in &hash_tokens {
            let hash_value = parse_hash_value(token);
            if !is_lowercase_sha256_hex(hash_value) {
                return Err(format!(
                    "invalid hash token module_id={} token={}",
                    module_id, token
                ));
            }
        }

        let receipt_path = options
            .metadata_dir
            .join(format!("{module_id}.build-receipt.json"));
        let receipt_content = fs::read(&receipt_path).map_err(|error| {
            format!(
                "failed to read build receipt module_id={} path={} err={error}",
                module_id,
                receipt_path.display()
            )
        })?;

        validate_builder_field_presence(&receipt_content, options.candidate)?;
        let receipt: BuildReceipt = serde_json::from_slice(&receipt_content).map_err(|error| {
            format!(
                "failed to parse build receipt module_id={} path={} err={error}",
                module_id,
                receipt_path.display()
            )
        })?;

        if options.candidate != (receipt.purpose.as_deref() == Some("candidate-build")) {
            return Err(
                "receipt purpose does not match explicitly selected baseline purpose".into(),
            );
        }
        if options.candidate {
            let current = oasis7_wasm_build::compute_builder_recipe(&options.workspace_root)
                .map_err(|e| e.to_string())?;
            if receipt.builder_recipe.as_ref() != Some(&current) {
                return Err(
                    "candidate receipt producer recipe is not current workspace recipe".into(),
                );
            }
        }
        if receipt.module_id != *module_id {
            return Err(format!(
                "build receipt module id mismatch expected={} actual={} path={}",
                module_id,
                receipt.module_id,
                receipt_path.display()
            ));
        }
        if receipt.profile != options.profile {
            return Err(format!(
                "build receipt profile mismatch module_id={} expected={} actual={} path={}",
                module_id,
                options.profile,
                receipt.profile,
                receipt_path.display()
            ));
        }

        if !hash_tokens
            .iter()
            .map(|token| parse_hash_value(token))
            .any(|value| value == receipt.wasm_hash_sha256)
        {
            return Err(format!(
                "build receipt hash missing from hash manifest module_id={} built_hash={} hash_tokens=[{}]",
                module_id,
                receipt.wasm_hash_sha256,
                hash_tokens.join(",")
            ));
        }

        let source_evidence =
            oasis7_wasm_build::compute_source_inputs(&module_manifest_path, DEFAULT_WASM_TARGET)
                .map_err(|e| e.to_string())?;
        validate_receipt_source(&receipt, &source_evidence)
            .map_err(|e| format!("build receipt module_id={module_id}: {e}"))?;
        let source_hash = source_evidence.source_hash;
        if source_hash != receipt.source_hash {
            return Err(format!(
                "build receipt source_hash mismatch module_id={} expected={} actual={} path={}",
                module_id,
                source_hash,
                receipt.source_hash,
                receipt_path.display()
            ));
        }
        if !canonical_platforms
            .iter()
            .any(|platform| platform == &receipt.container_platform)
        {
            return Err(format!(
                "build receipt container platform is not canonical module_id={} platform={} canonical_platforms=[{}]",
                module_id,
                receipt.container_platform,
                canonical_platforms.join(",")
            ));
        }

        let current_build_recipe = BuildRecipe {
            profile: receipt.profile.clone(),
            wasm_toolchain: receipt.wasm_toolchain.clone(),
            wasm_target: receipt.target.clone(),
            wasm_build_std: receipt.wasm_build_std.clone(),
            wasm_build_std_components: receipt.wasm_build_std_components.clone(),
            wasm_build_std_features: receipt.wasm_build_std_features.clone(),
            wasm_deterministic_guard: receipt.wasm_deterministic_guard.clone(),
            canonicalizer_version: receipt.canonicalizer_version.clone(),
            container_platform: receipt.container_platform.clone(),
            builder_image_ref: receipt.builder_image_ref.clone(),
            builder_image_digest: receipt.builder_image_digest.clone(),
            build_suite_version: receipt.build_suite_version.clone(),
            canonical_platforms: canonical_platforms.clone(),
            build_manifest_schema_version: receipt.build_manifest_schema_version,
            builder_recipe: receipt.builder_recipe.clone(),
        };

        match &expected_build_recipe {
            Some(existing) if existing != &current_build_recipe => {
                return Err(format!(
                    "build recipe mismatch across modules baseline_module={} current_module={}",
                    modules
                        .first()
                        .map(|entry: &ModuleIdentityEntry| entry.module_id.as_str())
                        .unwrap_or("unknown"),
                    module_id
                ));
            }
            None => expected_build_recipe = Some(current_build_recipe),
            _ => {}
        }

        match &expected_build_manifest_hash {
            Some(existing) if existing != &receipt.build_manifest_hash => {
                return Err(format!(
                    "build_manifest_hash mismatch across modules baseline={} current={} module_id={}",
                    existing, receipt.build_manifest_hash, module_id
                ));
            }
            None => expected_build_manifest_hash = Some(receipt.build_manifest_hash.clone()),
            _ => {}
        }

        let identity_hash =
            compute_identity_hash(module_id, &source_hash, &receipt.build_manifest_hash);

        modules.push(ModuleIdentityEntry {
            module_id: module_id.clone(),
            hash_tokens,
            source_input_rule_version: Some(source_evidence.source_input_rule_version),
            source_inputs: Some(source_evidence.source_inputs),
            source_hash,
            build_manifest_hash: receipt.build_manifest_hash,
            identity_hash,
        });
    }

    let build_recipe = expected_build_recipe
        .ok_or_else(|| "failed to derive build recipe from receipts".to_string())?;

    Ok(IdentityManifest {
        purpose: options.candidate.then(|| "candidate-build".into()),
        schema_version: 2,
        module_set: module_set_from_ids(&module_ids),
        build_recipe,
        modules,
    })
}

fn sort_manifest(mut manifest: IdentityManifest) -> IdentityManifest {
    manifest
        .modules
        .sort_by(|left, right| left.module_id.cmp(&right.module_id));
    manifest
}

fn diff_manifest(expected: &IdentityManifest, actual: &IdentityManifest) -> String {
    if expected.schema_version != actual.schema_version {
        return format!(
            "schema_version mismatch expected={} actual={}",
            expected.schema_version, actual.schema_version
        );
    }

    if expected.module_set != actual.module_set {
        return format!(
            "module_set mismatch expected={} actual={}",
            expected.module_set, actual.module_set
        );
    }

    if expected.build_recipe != actual.build_recipe {
        return "build_recipe mismatch".to_string();
    }

    if expected.modules.len() != actual.modules.len() {
        return format!(
            "module entry count mismatch expected={} actual={}",
            expected.modules.len(),
            actual.modules.len()
        );
    }

    for (expected_entry, actual_entry) in expected.modules.iter().zip(actual.modules.iter()) {
        if expected_entry.module_id != actual_entry.module_id {
            return format!(
                "module_id mismatch expected={} actual={}",
                expected_entry.module_id, actual_entry.module_id
            );
        }
        if expected_entry.hash_tokens != actual_entry.hash_tokens {
            return format!(
                "hash_tokens mismatch module_id={} expected=[{}] actual=[{}]",
                expected_entry.module_id,
                expected_entry.hash_tokens.join(","),
                actual_entry.hash_tokens.join(",")
            );
        }
        if expected_entry.source_input_rule_version != actual_entry.source_input_rule_version
            || expected_entry.source_inputs != actual_entry.source_inputs
        {
            return format!(
                "source input version/details mismatch module_id={}; canonical rebuild required",
                expected_entry.module_id
            );
        }
        if expected_entry.source_hash != actual_entry.source_hash {
            return format!(
                "source_hash mismatch module_id={} expected={} actual={}",
                expected_entry.module_id, expected_entry.source_hash, actual_entry.source_hash
            );
        }
        if expected_entry.build_manifest_hash != actual_entry.build_manifest_hash {
            return format!(
                "build_manifest_hash mismatch module_id={} expected={} actual={}",
                expected_entry.module_id,
                expected_entry.build_manifest_hash,
                actual_entry.build_manifest_hash
            );
        }
        if expected_entry.identity_hash != actual_entry.identity_hash {
            return format!(
                "identity_hash mismatch module_id={} expected={} actual={}",
                expected_entry.module_id, expected_entry.identity_hash, actual_entry.identity_hash
            );
        }
    }

    "unknown mismatch".to_string()
}

fn compute_identity_hash(module_id: &str, source_hash: &str, build_manifest_hash: &str) -> String {
    sha256_hex(format!("{module_id}:{source_hash}:{build_manifest_hash}").as_bytes())
}

fn decode_json<T: serde::de::DeserializeOwned>(raw: &[u8]) -> Result<T, String> {
    serde_json::from_slice(raw).map_err(|e| e.to_string())
}

fn write_pretty_json<T: Serialize>(path: &Path, value: &T) -> Result<Vec<u8>, String> {
    let mut encoded = serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?;
    encoded.push(b'\n');
    fs::write(path, &encoded).map_err(|e| e.to_string())?;
    Ok(encoded)
}

mod candidate;
mod verify_provider;

pub fn run_from_env() -> Result<(), String> {
    let args: Vec<String> = env::args().skip(1).collect();
    run_with_args(&args)
}

pub fn run_with_args(args: &[String]) -> Result<(), String> {
    if args
        .first()
        .is_some_and(|arg| arg == "--verify-builtin-test-artifact")
    {
        return verify_provider::run_builtin(args);
    }
    if args
        .first()
        .is_some_and(|arg| arg.starts_with("--candidate-baseline-"))
    {
        return candidate::run(args);
    }
    if args
        .first()
        .is_some_and(|arg| arg == "--verify-provider-artifact")
    {
        return verify_provider::run(args);
    }
    let options = parse_args(args)?;
    let expected = sort_manifest(expected_manifest(&options)?);

    if options.check_only {
        let manifest_bytes = fs::read(&options.identity_manifest_path).map_err(|error| {
            format!(
                "failed to read identity manifest {}: {error}",
                options.identity_manifest_path.display()
            )
        })?;
        let actual: IdentityManifest =
            serde_json::from_slice(&manifest_bytes).map_err(|error| {
                format!(
                    "failed to parse identity manifest {}: {error}",
                    options.identity_manifest_path.display()
                )
            })?;

        let actual = sort_manifest(actual);

        if expected != actual {
            return Err(format!(
                "identity manifest mismatch: {}",
                diff_manifest(&expected, &actual)
            ));
        }

        println!(
            "check ok: identity manifest is in sync module_count={} path={}",
            expected.modules.len(),
            options.identity_manifest_path.display()
        );
        return Ok(());
    }

    let payload = serde_json::to_vec_pretty(&expected)
        .map_err(|error| format!("failed to serialize identity manifest: {error}"))?;

    if let Some(parent) = options.identity_manifest_path.parent() {
        fs::create_dir_all(parent).map_err(|error| {
            format!(
                "failed to create identity manifest dir {}: {error}",
                parent.display()
            )
        })?;
    }

    let mut with_newline = payload;
    with_newline.push(b'\n');
    fs::write(&options.identity_manifest_path, &with_newline).map_err(|error| {
        format!(
            "failed to write identity manifest {}: {error}",
            options.identity_manifest_path.display()
        )
    })?;

    println!(
        "synced builtin wasm identity manifest module_count={} path={}",
        expected.modules.len(),
        options.identity_manifest_path.display()
    );

    Ok(())
}

pub fn format_cli_error(error: &str) -> String {
    format!("{error}\n{}", usage())
}

pub fn main_entry() {
    let args = env::args().skip(1).collect::<Vec<_>>();
    if let Err(error) = run_with_args(&args) {
        eprintln!("error: {error}");
        eprintln!("{}", usage());
        std::process::exit(2);
    }
}

#[cfg(test)]
mod tests;
