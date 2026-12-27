//! Engineering expectations only. This module never selects a Runtime/release identity.
use super::*;

#[path = "candidate_partial.rs"]
mod partial;

const ARTIFACTS: &str = "crates/oasis7_runtime/src/world/artifacts";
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
    let released: IdentityManifest = serde_json::from_slice(&bytes(
        &root.join(ARTIFACTS),
        &format!("{set}_builtin_modules.identity.json"),
    )?)
    .map_err(|e| e.to_string())?;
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
        let receipt: BuildReceipt = serde_json::from_slice(&bytes(
            metadata,
            &format!("{}.build-receipt.json", entry.module_id),
        )?)
        .map_err(|e| e.to_string())?;
        let metadata_raw = bytes(metadata, &format!("{}.metadata.json", entry.module_id))?;
        validate_builder_field_presence(&metadata_raw, true)?;
        let mut recorded: BuildReceipt =
            serde_json::from_slice(&metadata_raw).map_err(|e| e.to_string())?;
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
    let mut expected = BTreeSet::new();
    for set in ["m1", "m4", "m5"] {
        for id in read_module_ids(
            &root
                .join(ARTIFACTS)
                .join(format!("{set}_builtin_module_ids.txt")),
        )? {
            expected.insert(format!("{id}.build-receipt.json"));
        }
    }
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
    let shape: serde_json::Value = serde_json::from_slice(&raw).map_err(|e| e.to_string())?;
    if ["builder_image_ref", "builder_image_digest"]
        .iter()
        .any(|key| shape["build_recipe"].get(key).is_some())
    {
        return Err("candidate descriptor contains legacy image fields".into());
    }
    let value: Descriptor = serde_json::from_slice(&raw).map_err(|e| e.to_string())?;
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
    let mut generation_ids = BTreeSet::new();
    for module_set in ["m1", "m4", "m5"] {
        generation_ids.extend(read_module_ids(
            &root
                .join(ARTIFACTS)
                .join(format!("{module_set}_builtin_module_ids.txt")),
        )?);
    }
    if generation_ids != baseline.generation_executions.keys().cloned().collect() {
        return Err("candidate generation execution membership mismatch".into());
    }
    let record = baseline
        .module_sets
        .get(set)
        .ok_or("unknown candidate module set")?;
    let expected = sort_manifest(expected_manifest(&options(root, metadata, set, &dir))?);
    let actual: IdentityManifest =
        serde_json::from_slice(&bytes(&dir, &record.identity_file)?).map_err(|e| e.to_string())?;
    membership(root, set, &expected)?;
    actual_wasm(metadata, &expected)?;
    if expected != sort_manifest(actual)
        || expected.build_recipe != baseline.build_recipe
        || expected.modules.len() != record.module_count
        || expected
            .modules
            .iter()
            .any(|entry| entry.build_manifest_hash != record.build_manifest_hash)
    {
        return Err("candidate source/build/identity freshness mismatch".into());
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

fn validate_staging_output(output: &Path) -> Result<(), String> {
    let absolute = std::path::absolute(output).map_err(|e| e.to_string())?;
    if absolute
        .components()
        .any(|part| matches!(part, std::path::Component::ParentDir))
    {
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
    if ci_active(env::var("CI").ok().as_deref())
        || ci_active(env::var("GITHUB_ACTIONS").ok().as_deref())
        || env::var("OASIS7_WASM_SYNC_WRITE_ALLOW").as_deref() != Ok("local-dev")
    {
        return Err("candidate prepare requires explicit local-dev opt-in outside CI".into());
    }
    frozen(root)?;
    known_receipts(root, metadata, true)?;
    let stage = output.with_extension(format!("prepare-{}", std::process::id()));
    validate_staging_output(output)?;
    validate_staging_output(&stage)?;
    fs::create_dir(&stage).map_err(|e| e.to_string())?;
    let result = (|| {
        let mut sets = BTreeMap::new();
        let mut recipe = None;
        let mut generation_executions = BTreeMap::new();
        for set in ["m1", "m4", "m5"] {
            let options = options(root, metadata, set, &stage);
            let ids = read_module_ids(&options.module_ids_path)?;
            let mut hashes = String::new();
            for id in &ids {
                let receipt: BuildReceipt =
                    serde_json::from_slice(&bytes(metadata, &format!("{id}.build-receipt.json"))?)
                        .map_err(|e| e.to_string())?;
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
            let mut identity = serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?;
            identity.push(b'\n');
            fs::write(stage.join(&identity_file), &identity).map_err(|e| e.to_string())?;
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
        let mut encoded = serde_json::to_vec_pretty(&baseline).map_err(|e| e.to_string())?;
        encoded.push(b'\n');
        fs::write(stage.join(DESCRIPTOR), encoded).map_err(|e| e.to_string())?;
        descriptor(&stage)?;
        fs::rename(&stage, output).map_err(|e| e.to_string())?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&stage);
    }
    result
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
    for path in [&args[1], &args[2]] {
        if Path::new(path)
            .components()
            .any(|part| matches!(part, std::path::Component::ParentDir))
        {
            return Err("candidate input path must not contain parent traversal".into());
        }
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
mod tests {
    use super::*;

    fn fixture() -> (PathBuf, Descriptor) {
        let dir = env::temp_dir().join(format!(
            "candidate-baseline-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        let dir = dir.canonicalize().unwrap();
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut released: IdentityManifest = serde_json::from_slice(
            &fs::read(
                root.join(ARTIFACTS)
                    .join("m1_builtin_modules.identity.json"),
            )
            .unwrap(),
        )
        .unwrap();
        released.build_recipe.builder_image_ref = None;
        released.build_recipe.builder_image_digest = None;
        released.build_recipe.build_manifest_schema_version = Some(3);
        released.build_recipe.builder_recipe =
            Some(oasis7_wasm_build::compute_builder_recipe(&root.canonicalize().unwrap()).unwrap());
        let mut module_sets = BTreeMap::new();
        for (set, count) in [("m1", 10), ("m4", 22), ("m5", 5)] {
            let (identity_file, hash_file) = names(set);
            fs::write(dir.join(&identity_file), b"identity").unwrap();
            fs::write(dir.join(&hash_file), b"hash").unwrap();
            module_sets.insert(
                set.into(),
                CandidateSet {
                    identity_file,
                    hash_file,
                    identity_sha256: sha256_hex(b"identity"),
                    hash_sha256: sha256_hex(b"hash"),
                    module_count: count,
                    build_manifest_hash: "0".repeat(64),
                },
            );
        }
        let mut generation_executions = BTreeMap::new();
        let producer_recipe = released.build_recipe.builder_recipe.as_ref().unwrap();
        for set in ["m1", "m4", "m5"] {
            for id in read_module_ids(
                &root
                    .join(ARTIFACTS)
                    .join(format!("{set}_builtin_module_ids.txt")),
            )
            .unwrap()
            {
                generation_executions.insert(
                    id,
                    oasis7_wasm_build::BuilderExecution {
                        execution_schema_version: 1,
                        kind: "local-docker-build".into(),
                        image_ref: format!(
                            "oasis7/wasm-builder:candidate-{}",
                            producer_recipe.producer_recipe_hash
                        ),
                        image_id: format!("sha256:{}", "a".repeat(64)),
                        docker_platform: "linux/amd64".into(),
                    },
                );
            }
        }
        let descriptor = Descriptor {
            descriptor_schema_version: 1,
            purpose: PURPOSE.into(),
            source_input_rule_version: 2,
            receipt_schema_version: 4,
            identity_schema_version: 2,
            target: DEFAULT_WASM_TARGET.into(),
            profile: "release".into(),
            build_recipe: released.build_recipe,
            generation_executions,
            frozen_release_sha256: legacy_map(),
            module_sets,
        };
        (dir, descriptor)
    }

    #[test]
    fn ci_truthy_markers_and_staging_ancestors_fail_before_writes() {
        for value in ["true", "1", "YES", "on", "unknown"] {
            assert!(ci_active(Some(value)));
        }
        for value in ["false", "0", "off", ""] {
            assert!(!ci_active(Some(value)));
        }
        assert!(!ci_active(None));
        let (dir, _) = fixture();
        let outside = dir.join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("marker"), b"unchanged").unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, dir.join("link")).unwrap();
            assert!(validate_staging_output(&dir.join("link/new-output")).is_err());
            assert!(!outside.join("new-output").exists());
        }
        assert!(validate_staging_output(&dir.join("outside/../escaped")).is_err());
        assert_eq!(fs::read(outside.join("marker")).unwrap(), b"unchanged");
        assert!(validate_staging_output(&dir.join("safe-new-output")).is_ok());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn strict_descriptor_rejects_versions_paths_digests_and_duplicate_keys() {
        let (dir, baseline) = fixture();
        let original = serde_json::to_value(&baseline).unwrap();
        fs::write(dir.join(DESCRIPTOR), original.to_string()).unwrap();
        descriptor(&dir).unwrap();
        for (field, value) in [
            ("descriptor_schema_version", serde_json::json!(99)),
            ("purpose", serde_json::json!("release-build")),
            ("source_input_rule_version", serde_json::json!(1)),
            ("receipt_schema_version", serde_json::json!(2)),
            ("identity_schema_version", serde_json::json!(1)),
            ("profile", serde_json::json!("dev")),
            ("unknown", serde_json::json!(true)),
        ] {
            let mut invalid = original.clone();
            invalid[field] = value;
            fs::write(dir.join(DESCRIPTOR), invalid.to_string()).unwrap();
            assert!(descriptor(&dir).is_err(), "{field}");
        }
        for (field, value) in [
            ("unknown", serde_json::json!(true)),
            ("profile", serde_json::json!("dev")),
            ("build_manifest_schema_version", serde_json::json!(99)),
        ] {
            let mut invalid = original.clone();
            invalid["build_recipe"][field] = value;
            fs::write(dir.join(DESCRIPTOR), invalid.to_string()).unwrap();
            assert!(descriptor(&dir).is_err(), "nested recipe {field}");
        }
        let mut invalid = original.clone();
        invalid["build_recipe"]["builder_recipe"]["unknown"] = true.into();
        fs::write(dir.join(DESCRIPTOR), invalid.to_string()).unwrap();
        assert!(
            descriptor(&dir).is_err(),
            "unknown nested producer recipe field"
        );
        for field in [
            "identity_file",
            "hash_file",
            "identity_sha256",
            "hash_sha256",
        ] {
            let mut invalid = original.clone();
            invalid["module_sets"]["m1"][field] = serde_json::json!("../escape");
            fs::write(dir.join(DESCRIPTOR), invalid.to_string()).unwrap();
            assert!(descriptor(&dir).is_err(), "{field}");
        }
        for field in ["purpose", "module_sets", "m1"] {
            let value = if field == "m1" {
                &original["module_sets"][field]
            } else {
                &original[field]
            };
            let token = format!("\"{field}\":{value}");
            let raw = original
                .to_string()
                .replacen(&token, &format!("{token},{token}"), 1);
            fs::write(dir.join(DESCRIPTOR), raw).unwrap();
            assert!(descriptor(&dir).is_err(), "duplicate {field}");
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn frozen_release_and_staging_failure_cannot_rewrite_or_promote() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .unwrap();
        frozen(&root).unwrap();
        let (dir, _) = fixture();
        let output = dir.join("must-not-promote");
        // No receipts: failure occurs before a staging directory or baseline is published.
        assert!(prepare(&root, &dir, &output).is_err());
        assert!(!output.exists());
        assert!(fs::read_dir(&dir).unwrap().all(|entry| {
            !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .contains("prepare-")
        }));
        fs::write(dir.join("unknown.module.build-receipt.json"), b"{}").unwrap();
        assert!(known_receipts(&root, &dir, false).is_err());
        // Frozen release checks cannot accept a freshly rehashed changed release file.
        let fake = dir.join("fake-root");
        fs::create_dir_all(fake.join(ARTIFACTS)).unwrap();
        for (name, _) in LEGACY {
            fs::copy(
                root.join(ARTIFACTS).join(name),
                fake.join(ARTIFACTS).join(name),
            )
            .unwrap();
        }
        frozen(&fake).unwrap();
        fs::write(fake.join(ARTIFACTS).join(LEGACY[0].0), b"changed").unwrap();
        assert!(frozen(&fake).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn prepare_entrypoint_rejects_ci_and_cleans_partial_staging() {
        const CHILD: &str = "OASIS7_TEST_CANDIDATE_PREPARE_DIR";
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .unwrap();
        if let Some(directory) = env::var_os(CHILD) {
            let directory = PathBuf::from(directory);
            let error = prepare(&root, &directory, &directory.join("prepared")).unwrap_err();
            println!("prepare rejected: {error}");
            return;
        }
        let (dir, _) = fixture();
        for set in ["m1", "m4", "m5"] {
            for id in read_module_ids(
                &root
                    .join(ARTIFACTS)
                    .join(format!("{set}_builtin_module_ids.txt")),
            )
            .unwrap()
            {
                fs::write(dir.join(format!("{id}.build-receipt.json")), b"{}").unwrap();
            }
        }
        for ci in ["1", "false"] {
            let result = std::process::Command::new(env::current_exe().unwrap())
                .args([
                    "--exact",
                    "builtin_identity_sync::candidate::tests::prepare_entrypoint_rejects_ci_and_cleans_partial_staging",
                    "--nocapture",
                ])
                .env(CHILD, &dir)
                .env("CI", ci)
                .env("GITHUB_ACTIONS", "false")
                .env("OASIS7_WASM_SYNC_WRITE_ALLOW", "local-dev")
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
            let output = String::from_utf8_lossy(&result.stdout);
            assert!(
                output.contains(if ci == "1" {
                    "outside CI"
                } else {
                    "missing field"
                }),
                "{output}"
            );
            assert!(!dir.join("prepared").exists());
            assert!(!fs::read_dir(&dir).unwrap().any(|entry| {
                entry
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .contains("prepare-")
            }));
        }
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn packaged_bytes_and_metadata_bind_the_same_receipt_execution() {
        let (dir, baseline) = fixture();
        let id = "fixture.module";
        let wasm = b"fixture canonical bytes";
        let hash = sha256_hex(wasm);
        let recipe = &baseline.build_recipe;
        let execution = baseline.generation_executions.values().next().unwrap();
        let receipt = serde_json::json!({
            "schema_version":4,"module_id":id,"target":DEFAULT_WASM_TARGET,"profile":"release",
            "wasm_toolchain":recipe.wasm_toolchain,"wasm_build_std":recipe.wasm_build_std,
            "wasm_build_std_components":recipe.wasm_build_std_components,"wasm_build_std_features":recipe.wasm_build_std_features,
            "wasm_deterministic_guard":recipe.wasm_deterministic_guard,"build_suite_version":recipe.build_suite_version,
            "source_input_rule_version":2,"source_inputs":[{"kind":"source-file","path":"module/src/lib.rs","sha256":"0".repeat(64)}],
            "source_hash":"source","build_manifest_hash":"build","canonicalizer_version":recipe.canonicalizer_version,
            "container_platform":"linux-x86_64","purpose":PURPOSE,"build_manifest_schema_version":3,
            "builder_recipe":recipe.builder_recipe,"builder_execution":execution,"wasm_hash_sha256":hash,
        });
        let manifest = IdentityManifest {
            purpose: Some(PURPOSE.into()),
            schema_version: 2,
            module_set: "fixture".into(),
            build_recipe: recipe.clone(),
            modules: vec![ModuleIdentityEntry {
                module_id: id.into(),
                hash_tokens: vec![format!("linux-x86_64={hash}")],
                source_input_rule_version: Some(2),
                source_inputs: None,
                source_hash: "source".into(),
                build_manifest_hash: "build".into(),
                identity_hash: "identity".into(),
            }],
        };
        fs::write(dir.join(format!("{id}.wasm")), wasm).unwrap();
        fs::write(
            dir.join(format!("{id}.build-receipt.json")),
            receipt.to_string(),
        )
        .unwrap();
        let mut metadata = receipt.clone();
        metadata.as_object_mut().unwrap().remove("schema_version");
        metadata
            .as_object_mut()
            .unwrap()
            .remove("build_suite_version");
        let metadata_path = dir.join(format!("{id}.metadata.json"));
        fs::write(&metadata_path, metadata.to_string()).unwrap();
        actual_wasm(&dir, &manifest).unwrap();
        let mut changed = metadata.clone();
        changed["builder_execution"]["image_id"] = format!("sha256:{}", "b".repeat(64)).into();
        fs::write(&metadata_path, changed.to_string()).unwrap();
        assert!(actual_wasm(&dir, &manifest).is_err());
        changed = metadata.clone();
        changed["builder_image_digest"] = serde_json::Value::Null;
        fs::write(&metadata_path, changed.to_string()).unwrap();
        assert!(actual_wasm(&dir, &manifest).is_err());
        fs::write(&metadata_path, metadata.to_string()).unwrap();
        fs::write(dir.join(format!("{id}.wasm")), b"changed").unwrap();
        assert!(actual_wasm(&dir, &manifest).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn candidate_bytes_rejects_dot_parent_empty_nul_and_separators() {
        let temp = ScopedCandidateTempDir::new("oasis7-candidate-bytes");
        let dir = &temp.0;
        fs::write(dir.join("valid.json"), b"{}").unwrap();
        assert_eq!(bytes(dir, "valid.json").unwrap(), b"{}");
        for bad in ["", ".", "..", "a/b", "a\\b", "a\0b"] {
            assert_eq!(
                bytes(dir, bad).unwrap_err(),
                "candidate baseline path must be an exact filename",
                "expected {bad:?} to be rejected"
            );
        }
    }

    #[test]
    fn empty_candidate_module_set_and_dangling_output_return_errors_without_panicking() {
        let (_, baseline) = fixture();
        let empty_manifest = IdentityManifest {
            purpose: Some(PURPOSE.into()),
            schema_version: 2,
            module_set: "m1".into(),
            build_recipe: baseline.build_recipe.clone(),
            modules: Vec::new(),
        };
        let err = build_candidate_set_record(
            "m1",
            "m1.identity.json".into(),
            b"{}\n",
            "m1.sha256".into(),
            "",
            &empty_manifest,
        )
        .expect_err("empty module set must return an error rather than panicking");
        assert_eq!(err, "candidate module set m1 is empty");

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let temp = ScopedCandidateTempDir::new("oasis7-candidate-dangling");
            let dir = &temp.0;
            let dangling = dir.join("prepared");
            symlink(dir.join("missing-target"), &dangling).unwrap();
            assert_eq!(
                validate_staging_output(&dangling).unwrap_err(),
                "candidate staging ancestor is a symlink"
            );
            assert!(!fs::read_dir(dir).unwrap().any(|entry| {
                entry
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .contains("prepare-")
            }));
        }
    }

    struct ScopedCandidateTempDir(PathBuf);

    impl ScopedCandidateTempDir {
        fn new(prefix: &str) -> Self {
            static NEXT_NONCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
            let nonce = NEXT_NONCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let path = std::env::temp_dir()
                .canonicalize()
                .unwrap()
                .join(format!("{prefix}-{}-{nonce}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for ScopedCandidateTempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}
