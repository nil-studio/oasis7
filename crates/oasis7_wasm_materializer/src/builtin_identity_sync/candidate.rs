//! Engineering expectations only. This module never selects a Runtime/release identity.
use super::*;

#[path = "candidate_partial.rs"]
mod partial;

pub(super) const ARTIFACTS: &str = "crates/oasis7_runtime/src/world/artifacts";
const MODULE_SETS: [&str; 3] = ["m1", "m4", "m5"];
const DESCRIPTOR: &str = "builtin_wasm_candidate_baseline.v1.json";
const PURPOSE: &str = "candidate-build";
// Freeze the current release bytes accepted on trusted main 4b9675d6607569d80a3f7b85bf945d50cd93b781.
// Historical release versions remain in Git; candidate generation never rewrites these files.
const LEGACY: [(&str, &str); 6] = [
    (
        "m1_builtin_modules.identity.json",
        "fd34f0684882ed87a3225884b80424bb2d0655e76c37fbc412ef50c1a42acd2a",
    ),
    (
        "m1_builtin_modules.sha256",
        "b03632047d393747cf11339245eaa744a85531fa60903e3e5ba92eb1b0c68afc",
    ),
    (
        "m4_builtin_modules.identity.json",
        "95383883451273ca851094bbdd5b2357b55ab08484920c97367a5205755aca08",
    ),
    (
        "m4_builtin_modules.sha256",
        "ceb30356b66a2a78a79effe1a7d092ccb1f51e9920a845200b0f0d2846e654c2",
    ),
    (
        "m5_builtin_modules.identity.json",
        "d9a1d9edf22105d100ecde22e5da1a41114f2c4d198c1c73589ab324dadf99aa",
    ),
    (
        "m5_builtin_modules.sha256",
        "e271c3168fdde0e3c836dd9339c4cb19acc52d8fa02f145f43cc9e328261f97e",
    ),
];

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CandidateSet {
    identity_file: String,
    identity_sha256: String,
    hash_file: String,
    hash_sha256: String,
    module_count: usize,
    build_manifest_hash: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Descriptor {
    descriptor_schema_version: u32,
    purpose: String,
    source_input_rule_version: u32,
    receipt_schema_version: u32,
    identity_schema_version: u32,
    target: String,
    profile: String,
    build_recipe: BuildRecipe,
    #[serde(deserialize_with = "unique_map")]
    generation_executions: BTreeMap<String, oasis7_wasm_build::BuilderExecution>,
    #[serde(deserialize_with = "unique_map")]
    frozen_release_sha256: BTreeMap<String, String>,
    #[serde(deserialize_with = "unique_map")]
    module_sets: BTreeMap<String, CandidateSet>,
}

fn unique_map<'de, D, T>(deserializer: D) -> Result<BTreeMap<String, T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    struct Unique<T>(std::marker::PhantomData<T>);
    impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for Unique<T> {
        type Value = BTreeMap<String, T>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("unique object keys")
        }
        fn visit_map<A: serde::de::MapAccess<'de>>(
            self,
            mut map: A,
        ) -> Result<Self::Value, A::Error> {
            let mut result = BTreeMap::new();
            while let Some((key, value)) = map.next_entry::<String, T>()? {
                if result.insert(key.clone(), value).is_some() {
                    return Err(serde::de::Error::custom(format!(
                        "duplicate candidate key {key}"
                    )));
                }
            }
            Ok(result)
        }
    }
    deserializer.deserialize_map(Unique(std::marker::PhantomData))
}

fn legacy_map() -> BTreeMap<String, String> {
    LEGACY
        .into_iter()
        .map(|(a, b)| (a.into(), b.into()))
        .collect()
}

fn bytes(dir: &Path, name: &str) -> Result<Vec<u8>, String> {
    let mut components = Path::new(name).components();
    if name.is_empty()
        || name.contains(['/', '\\', '\0'])
        || !matches!(components.next(), Some(std::path::Component::Normal(_)))
        || components.next().is_some()
    {
        return Err("candidate baseline path must be an exact filename".into());
    }
    // Check every component before reading, including the directory itself.
    let path = dir.join(name);
    for ancestor in path.ancestors() {
        if fs::symlink_metadata(ancestor)
            .map_err(|e| e.to_string())?
            .file_type()
            .is_symlink()
        {
            return Err("candidate baseline symlink is unsupported".into());
        }
    }
    fs::read(path).map_err(|e| e.to_string())
}

fn frozen(root: &Path) -> Result<(), String> {
    for (name, expected) in LEGACY {
        if sha256_hex(&bytes(&root.join(ARTIFACTS), name)?) != expected {
            return Err(format!("frozen release bytes changed: {name}"));
        }
    }
    Ok(())
}

fn names(set: &str) -> (String, String) {
    (
        format!("{set}_builtin_modules.source-rule2-candidate.identity.json"),
        format!("{set}_builtin_modules.source-rule2-candidate.sha256"),
    )
}

fn options(root: &Path, metadata: &Path, set: &str, dir: &Path) -> Options {
    let (identity, hash) = names(set);
    Options {
        candidate: true,
        module_ids_path: root
            .join(ARTIFACTS)
            .join(format!("{set}_builtin_module_ids.txt")),
        module_manifest_map_path: root.join(ARTIFACTS).join("builtin_module_manifest_map.txt"),
        hash_manifest_path: dir.join(hash),
        identity_manifest_path: dir.join(identity),
        metadata_dir: metadata.into(),
        workspace_root: root.into(),
        profile: "release".into(),
        canonical_platforms_csv: "linux-x86_64".into(),
        check_only: true,
    }
}

fn membership(root: &Path, set: &str, manifest: &IdentityManifest) -> Result<(), String> {
    let count = match set {
        "m1" => 10,
        "m4" => 22,
        "m5" => 5,
        _ => return Err("unknown candidate module set".into()),
    };
    let released: IdentityManifest = read_dir_json(
        &root.join(ARTIFACTS),
        &format!("{set}_builtin_modules.identity.json"),
    )?;
    let ids = |m: &IdentityManifest| {
        m.modules
            .iter()
            .map(|v| v.module_id.clone())
            .collect::<BTreeSet<_>>()
    };
    if manifest.modules.len() != count
        || ids(manifest).len() != count
        || ids(manifest) != ids(&released)
    {
        return Err("candidate module membership mismatch".into());
    }
    Ok(())
}

fn actual_wasm(metadata: &Path, manifest: &IdentityManifest) -> Result<(), String> {
    for entry in &manifest.modules {
        let receipt: BuildReceipt =
            read_dir_json(metadata, &format!("{}.build-receipt.json", entry.module_id))?;
        let metadata_raw = bytes(metadata, &format!("{}.metadata.json", entry.module_id))?;
        validate_builder_field_presence(&metadata_raw, true)?;
        let mut recorded: BuildReceipt = decode_json(&metadata_raw)?;
        // Metadata omits these two receipt-only fields. Every shared field,
        // including actual execution provenance, must match the raw typed receipt.
        if recorded.schema_version.is_some() || !recorded.build_suite_version.is_empty() {
            return Err("unexpected receipt-only fields in candidate metadata".into());
        }
        recorded.schema_version = receipt.schema_version;
        recorded
            .build_suite_version
            .clone_from(&receipt.build_suite_version);
        if recorded != receipt {
            return Err("candidate metadata/receipt evidence mismatch".into());
        }
        let actual = sha256_hex(&bytes(metadata, &format!("{}.wasm", entry.module_id))?);
        if entry.hash_tokens != [format!("linux-x86_64={actual}")] {
            return Err(format!(
                "candidate packaged WASM mismatch: {}",
                entry.module_id
            ));
        }
    }
    Ok(())
}

fn known_receipts(root: &Path, metadata: &Path, complete: bool) -> Result<(), String> {
    for ancestor in metadata.ancestors() {
        let info = fs::symlink_metadata(ancestor).map_err(|e| e.to_string())?;
        if info.file_type().is_symlink() || !info.is_dir() {
            return Err("candidate metadata ancestor must be a real directory".into());
        }
    }
    let expected: BTreeSet<String> = all_set_module_ids(root)?
        .into_iter()
        .map(|id| format!("{id}.build-receipt.json"))
        .collect();
    let mut actual = BTreeSet::new();
    for entry in fs::read_dir(metadata).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| "non UTF8 metadata filename")?;
        if name.ends_with(".build-receipt.json") {
            actual.insert(name);
        } else if let Some(id) = name
            .strip_suffix(".metadata.json")
            .or_else(|| name.strip_suffix(".wasm"))
            && !expected.contains(&format!("{id}.build-receipt.json"))
        {
            return Err("unknown candidate module output membership".into());
        }
    }
    if !actual.is_subset(&expected) || (complete && actual != expected) {
        return Err("missing/unknown candidate receipt membership".into());
    }
    Ok(())
}

fn descriptor(dir: &Path) -> Result<Descriptor, String> {
    let raw = bytes(dir, DESCRIPTOR)?;
    let shape: serde_json::Value = decode_json(&raw)?;
    if ["builder_image_ref", "builder_image_digest"]
        .iter()
        .any(|key| shape["build_recipe"].get(key).is_some())
    {
        return Err("candidate descriptor contains legacy image fields".into());
    }
    let value: Descriptor = decode_json(&raw)?;
    if value.descriptor_schema_version != 1
        || value.purpose != PURPOSE
        || value.source_input_rule_version != 2
        || value.receipt_schema_version != 4
        || value.identity_schema_version != 2
        || value.target != DEFAULT_WASM_TARGET
        || value.profile != "release"
        || value.frozen_release_sha256 != legacy_map()
        || value.generation_executions.len() != 37
        || value
            .module_sets
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>()
            != ["m1", "m4", "m5"]
    {
        return Err("unknown/mixed candidate baseline contract".into());
    }
    let recipe = &value.build_recipe;
    if recipe.profile != value.profile
        || recipe.wasm_target != value.target
        || recipe.wasm_toolchain != "nightly-2025-12-11"
        || recipe.wasm_build_std != "1"
        || recipe.wasm_build_std_components != "std,panic_abort"
        || !recipe.wasm_build_std_features.is_empty()
        || recipe.wasm_deterministic_guard != "1"
        || recipe.canonicalizer_version != "strip-custom-sections-v1"
        || recipe.container_platform != "linux-x86_64"
        || recipe.canonical_platforms != ["linux-x86_64"]
        || recipe.build_manifest_schema_version != Some(3)
        || recipe.builder_image_ref.is_some()
        || recipe.builder_image_digest.is_some()
    {
        return Err("mixed candidate descriptor recipe/profile/target".into());
    }
    recipe
        .builder_recipe
        .as_ref()
        .ok_or("missing candidate producer recipe")?
        .validate()
        .map_err(|e| e.to_string())?;
    for execution in value.generation_executions.values() {
        execution
            .validate(recipe.builder_recipe.as_ref().unwrap())
            .map_err(|e| e.to_string())?;
    }
    for (set, record) in &value.module_sets {
        let (identity, hash) = names(set);
        if record.identity_file != identity
            || record.hash_file != hash
            || sha256_hex(&bytes(dir, &identity)?) != record.identity_sha256
            || sha256_hex(&bytes(dir, &hash)?) != record.hash_sha256
        {
            return Err("candidate baseline path/digest mismatch".into());
        }
    }
    Ok(value)
}

fn check(root: &Path, metadata: &Path, set: &str) -> Result<(), String> {
    frozen(root)?;
    known_receipts(root, metadata, false)?;
    let dir = root.join(ARTIFACTS);
    let baseline = descriptor(&dir)?;
    let generation_ids: BTreeSet<String> = all_set_module_ids(root)?.into_iter().collect();
    if generation_ids != baseline.generation_executions.keys().cloned().collect() {
        return Err("candidate generation execution membership mismatch".into());
    }
    let record = baseline
        .module_sets
        .get(set)
        .ok_or("unknown candidate module set")?;
    let expected = sort_manifest(expected_manifest(&options(root, metadata, set, &dir))?);
    let actual: IdentityManifest = read_dir_json(&dir, &record.identity_file)?;
    membership(root, set, &expected)?;
    actual_wasm(metadata, &expected)?;
    let actual_sorted = sort_manifest(actual);
    if expected != actual_sorted
        || expected.build_recipe != baseline.build_recipe
        || expected.modules.len() != record.module_count
        || expected
            .modules
            .iter()
            .any(|entry| entry.build_manifest_hash != record.build_manifest_hash)
    {
        let detail = if expected.build_recipe != baseline.build_recipe {
            "build_recipe"
        } else if expected.modules.len() != record.module_count {
            "module_count"
        } else if expected
            .modules
            .iter()
            .any(|entry| entry.build_manifest_hash != record.build_manifest_hash)
        {
            "build_manifest_hash"
        } else {
            "identity_manifest"
        };
        return Err(format!(
            "candidate source/build/identity freshness mismatch ({set}: {detail})"
        ));
    }
    println!("candidate baseline check ok: {set}");
    Ok(())
}

fn ci_active(value: Option<&str>) -> bool {
    value.is_some_and(|value| {
        !matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "" | "0" | "false" | "no" | "off"
        )
    })
}

fn read_dir_json<T: serde::de::DeserializeOwned>(dir: &Path, name: &str) -> Result<T, String> {
    decode_json(&bytes(dir, name)?)
}

fn all_set_module_ids(root: &Path) -> Result<Vec<String>, String> {
    let mut ids = Vec::new();
    for set in MODULE_SETS {
        ids.extend(read_module_ids(
            &root
                .join(ARTIFACTS)
                .join(format!("{set}_builtin_module_ids.txt")),
        )?);
    }
    Ok(ids)
}

fn has_parent_dir(path: &Path) -> bool {
    path.components()
        .any(|part| matches!(part, std::path::Component::ParentDir))
}

fn require_local_dev_opt_in(label: &str) -> Result<(), String> {
    if ci_active(env::var("CI").ok().as_deref())
        || ci_active(env::var("GITHUB_ACTIONS").ok().as_deref())
        || env::var("OASIS7_WASM_SYNC_WRITE_ALLOW").as_deref() != Ok("local-dev")
    {
        return Err(format!(
            "{label} requires explicit local-dev opt-in outside CI"
        ));
    }
    Ok(())
}

fn run_staged_prepare(
    output: &Path,
    build: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<(), String> {
    let stage = output.with_extension(format!("prepare-{}", std::process::id()));
    validate_staging_output(output)?;
    validate_staging_output(&stage)?;
    fs::create_dir(&stage).map_err(|e| e.to_string())?;
    let result = (|| {
        build(&stage)?;
        fs::rename(&stage, output).map_err(|e| e.to_string())
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&stage);
    }
    result
}

#[cfg(test)]
fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

fn validate_staging_output(output: &Path) -> Result<(), String> {
    let absolute = std::path::absolute(output).map_err(|e| e.to_string())?;
    if has_parent_dir(&absolute) {
        return Err("candidate staging path must not escape through parent traversal".into());
    }
    for ancestor in absolute.ancestors() {
        match fs::symlink_metadata(ancestor) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err("candidate staging ancestor is a symlink".into());
            }
            Ok(metadata) if ancestor != absolute && !metadata.is_dir() => {
                return Err("candidate staging ancestor is not a directory".into());
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.to_string()),
        }
    }
    if fs::symlink_metadata(&absolute).is_ok() {
        return Err("candidate staging output already exists".into());
    }
    Ok(())
}

fn build_candidate_set_record(
    set: &str,
    identity_file: String,
    identity_bytes: &[u8],
    hash_file: String,
    hashes: &str,
    manifest: &IdentityManifest,
) -> Result<CandidateSet, String> {
    let first = manifest
        .modules
        .first()
        .ok_or_else(|| format!("candidate module set {set} is empty"))?;
    Ok(CandidateSet {
        identity_file,
        identity_sha256: sha256_hex(identity_bytes),
        hash_file,
        hash_sha256: sha256_hex(hashes.as_bytes()),
        module_count: manifest.modules.len(),
        build_manifest_hash: first.build_manifest_hash.clone(),
    })
}

fn prepare(root: &Path, metadata: &Path, output: &Path) -> Result<(), String> {
    require_local_dev_opt_in("candidate prepare")?;
    frozen(root)?;
    known_receipts(root, metadata, true)?;
    run_staged_prepare(output, |stage| {
        let mut sets = BTreeMap::new();
        let mut recipe = None;
        let mut generation_executions = BTreeMap::new();
        for set in MODULE_SETS {
            let options = options(root, metadata, set, stage);
            let ids = read_module_ids(&options.module_ids_path)?;
            let mut hashes = String::new();
            for id in &ids {
                let receipt: BuildReceipt =
                    read_dir_json(metadata, &format!("{id}.build-receipt.json"))?;
                generation_executions.insert(
                    id.clone(),
                    receipt
                        .builder_execution
                        .clone()
                        .ok_or("missing generation execution")?,
                );
                hashes.push_str(&format!("{id} linux-x86_64={}\n", receipt.wasm_hash_sha256));
            }
            fs::write(&options.hash_manifest_path, &hashes).map_err(|e| e.to_string())?;
            let manifest = sort_manifest(expected_manifest(&options)?);
            membership(root, set, &manifest)?;
            actual_wasm(metadata, &manifest)?;
            if recipe.as_ref().is_some_and(|r| r != &manifest.build_recipe) {
                return Err("candidate recipe differs across module sets".into());
            }
            recipe = Some(manifest.build_recipe.clone());
            let (identity_file, hash_file) = names(set);
            let identity = write_pretty_json(&stage.join(&identity_file), &manifest)?;
            sets.insert(
                set.into(),
                build_candidate_set_record(
                    set,
                    identity_file,
                    &identity,
                    hash_file,
                    &hashes,
                    &manifest,
                )?,
            );
        }
        let baseline = Descriptor {
            descriptor_schema_version: 1,
            purpose: PURPOSE.into(),
            source_input_rule_version: 2,
            receipt_schema_version: 4,
            identity_schema_version: 2,
            target: DEFAULT_WASM_TARGET.into(),
            profile: "release".into(),
            build_recipe: recipe.ok_or("missing recipe")?,
            generation_executions,
            frozen_release_sha256: legacy_map(),
            module_sets: sets,
        };
        write_pretty_json(&stage.join(DESCRIPTOR), &baseline)?;
        descriptor(stage)?;
        Ok(())
    })
}

pub(super) fn run(args: &[String]) -> Result<(), String> {
    let partial = args
        .first()
        .is_some_and(|mode| mode == "--candidate-baseline-update-module");
    if args.len() != if partial { 5 } else { 4 } {
        return Err(if partial {
            "candidate partial mode requires <workspace-root> <metadata-dir> <module-id> <new-staging-dir>".into()
        } else {
            "candidate mode requires <workspace-root> <metadata-dir> <set-or-new-staging-dir>"
                .into()
        });
    }
    if [&args[1], &args[2]]
        .iter()
        .any(|p| has_parent_dir(Path::new(p)))
    {
        return Err("candidate input path must not contain parent traversal".into());
    }
    // Absolute spelling supports relative CLI inputs without canonicalizing away
    // a symlink ancestor before the no-follow checks.
    let root = std::path::absolute(&args[1]).map_err(|e| e.to_string())?;
    let metadata = std::path::absolute(&args[2]).map_err(|e| e.to_string())?;
    match args[0].as_str() {
        "--candidate-baseline-check" => check(&root, &metadata, &args[3]),
        "--candidate-baseline-prepare" => prepare(&root, &metadata, Path::new(&args[3])),
        "--candidate-baseline-update-module" => {
            partial::prepare(&root, &metadata, &args[3], Path::new(&args[4]))
        }
        _ => Err("unknown candidate mode".into()),
    }
}

#[cfg(test)]
#[path = "candidate_tests.rs"]
mod tests;
