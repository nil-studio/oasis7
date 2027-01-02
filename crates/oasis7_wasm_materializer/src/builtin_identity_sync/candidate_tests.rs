use super::*;
use oasis7_test_support::TestTempDir;
use std::ffi::OsStr;
use std::ops::Deref;

struct CanonicalTestTempDir {
    _guard: TestTempDir,
    path: PathBuf,
}

impl CanonicalTestTempDir {
    fn new(prefix: &str) -> Self {
        let guard = TestTempDir::new(prefix);
        let path = guard.path().canonicalize().unwrap();
        Self {
            _guard: guard,
            path,
        }
    }
}

impl Deref for CanonicalTestTempDir {
    type Target = Path;

    fn deref(&self) -> &Self::Target {
        &self.path
    }
}

impl AsRef<OsStr> for CanonicalTestTempDir {
    fn as_ref(&self) -> &OsStr {
        self.path.as_os_str()
    }
}

fn assert_no_prepare_staging_leftover(dir: &Path) {
    assert!(!fs::read_dir(dir).unwrap().any(|entry| {
        entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .contains("prepare-")
    }));
}

fn fixture() -> (CanonicalTestTempDir, Descriptor) {
    let dir = CanonicalTestTempDir::new("candidate-baseline");
    let root = workspace_root();
    let mut released: IdentityManifest =
        read_dir_json(&root.join(ARTIFACTS), "m1_builtin_modules.identity.json").unwrap();
    released.build_recipe.builder_image_ref = None;
    released.build_recipe.builder_image_digest = None;
    released.build_recipe.build_manifest_schema_version = Some(3);
    released.build_recipe.builder_recipe =
        Some(oasis7_wasm_build::compute_builder_recipe(&root).unwrap());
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
    for id in all_set_module_ids(&root).unwrap() {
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
}

#[test]
fn frozen_release_and_staging_failure_cannot_rewrite_or_promote() {
    let root = workspace_root();
    frozen(&root).unwrap();
    let (dir, _) = fixture();
    let output = dir.join("must-not-promote");
    // No receipts: failure occurs before a staging directory or baseline is published.
    assert!(prepare(&root, &dir, &output).is_err());
    assert!(!output.exists());
    assert_no_prepare_staging_leftover(&dir);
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
}

#[test]
fn prepare_entrypoint_rejects_ci_and_cleans_partial_staging() {
    const CHILD: &str = "OASIS7_TEST_CANDIDATE_PREPARE_DIR";
    let root = workspace_root();
    if let Some(directory) = env::var_os(CHILD) {
        let directory = PathBuf::from(directory);
        let error = prepare(&root, &directory, &directory.join("prepared")).unwrap_err();
        println!("prepare rejected: {error}");
        return;
    }
    let (dir, _) = fixture();
    for id in all_set_module_ids(&root).unwrap() {
        fs::write(dir.join(format!("{id}.build-receipt.json")), b"{}").unwrap();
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
        assert_no_prepare_staging_leftover(&dir);
    }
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
}

#[test]
fn candidate_bytes_rejects_dot_parent_empty_nul_and_separators() {
    let dir = CanonicalTestTempDir::new("oasis7-candidate-bytes");
    fs::write(dir.join("valid.json"), b"{}").unwrap();
    assert_eq!(bytes(&dir, "valid.json").unwrap(), b"{}");
    for bad in ["", ".", "..", "a/b", "a\\b", "a\0b"] {
        assert_eq!(
            bytes(&dir, bad).unwrap_err(),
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
        let dir = CanonicalTestTempDir::new("oasis7-candidate-dangling");
        let dangling = dir.join("prepared");
        symlink(dir.join("missing-target"), &dangling).unwrap();
        assert_eq!(
            validate_staging_output(&dangling).unwrap_err(),
            "candidate staging ancestor is a symlink"
        );
        assert_no_prepare_staging_leftover(&dir);
    }
}

#[test]
fn tracked_candidate_baseline_matches_current_producer_recipe_and_build_manifest() {
    let root = workspace_root();
    let dir = root.join(ARTIFACTS);
    let baseline = descriptor(&dir).expect("valid tracked candidate baseline");
    let current_recipe =
        oasis7_wasm_build::compute_builder_recipe(&root).expect("compute current builder recipe");
    assert_eq!(
        baseline.build_recipe.builder_recipe.as_ref(),
        Some(&current_recipe),
        "tracked builtin_wasm_candidate_baseline.v1.json is out of sync with current producer recipe"
    );
    let expected_build_hash =
        oasis7_wasm_build::compute_build_manifest_hash(&oasis7_wasm_build::BuildManifest {
            source_input_rule_version: baseline.source_input_rule_version,
            profile: baseline.build_recipe.profile.clone(),
            target: baseline.build_recipe.wasm_target.clone(),
            wasm_toolchain: baseline.build_recipe.wasm_toolchain.clone(),
            wasm_build_std: baseline.build_recipe.wasm_build_std.clone(),
            wasm_build_std_components: baseline.build_recipe.wasm_build_std_components.clone(),
            wasm_build_std_features: baseline.build_recipe.wasm_build_std_features.clone(),
            wasm_deterministic_guard: baseline.build_recipe.wasm_deterministic_guard.clone(),
            canonicalizer_version: baseline.build_recipe.canonicalizer_version.clone(),
            container_platform: baseline.build_recipe.container_platform.clone(),
            builder_image_ref: None,
            builder_image_digest: None,
            build_suite_version: baseline.build_recipe.build_suite_version.clone(),
            build_manifest_schema_version: baseline.build_recipe.build_manifest_schema_version,
            builder_recipe: baseline.build_recipe.builder_recipe.clone(),
        })
        .expect("compute expected build_manifest_hash");
    for (set, record) in &baseline.module_sets {
        assert_eq!(
            record.build_manifest_hash, expected_build_hash,
            "stale descriptor build_manifest_hash for {set}"
        );
        let ident: IdentityManifest = read_dir_json(&dir, &record.identity_file).unwrap();
        assert_eq!(ident.build_recipe, baseline.build_recipe);
        for entry in &ident.modules {
            assert_eq!(entry.build_manifest_hash, expected_build_hash);
            assert_eq!(
                entry.identity_hash,
                compute_identity_hash(
                    &entry.module_id,
                    &entry.source_hash,
                    &entry.build_manifest_hash
                )
            );
        }
    }
}
