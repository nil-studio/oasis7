use super::*;
use oasis7_test_support::TestTempDir;

fn write_file(path: &Path, contents: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent dirs");
    }
    fs::write(path, contents).expect("write file");
}

#[test]
fn sync_source_hash_tracks_local_path_dependency_changes() {
    let root = TestTempDir::new("oasis7-distfs-source-hash");
    write_file(
        &root.join("Cargo.toml"),
        "[workspace]\nmembers = [\"module\", \"shared\"]\nresolver = \"2\"\n",
    );
    write_file(
        &root.join("module/Cargo.toml"),
        "[package]\nname = \"fixture_module\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[lib]\ncrate-type = [\"cdylib\"]\n\n[dependencies]\nfixture_shared = { path = \"../shared\" }\n",
    );
    write_file(
        &root.join("module/src/lib.rs"),
        "pub fn call() -> u32 { fixture_shared::value() }\n",
    );
    write_file(
        &root.join("shared/Cargo.toml"),
        "[package]\nname = \"fixture_shared\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    );
    write_file(
        &root.join("shared/src/lib.rs"),
        "pub fn value() -> u32 { 1 }\n",
    );

    let manifest_path = root.join("module/Cargo.toml");
    let initial = compute_source_hash(&manifest_path).expect("initial source hash");
    write_file(
        &root.join("shared/src/lib.rs"),
        "pub fn value() -> u32 { 2 }\n",
    );
    let changed = compute_source_hash(&manifest_path).expect("changed source hash");
    assert_ne!(initial, changed);
}

#[test]
fn identity_consumer_rejects_legacy_version_patches_and_stale_inputs() {
    let root = TestTempDir::new("identity-source-rule-v2");
    write_file(
        &root.join("Cargo.toml"),
        "[workspace]\nmembers=[\"module\"]\nresolver=\"2\"\n",
    );
    write_file(
        &root.join("module/Cargo.toml"),
        "[package]\nname=\"fixture\"\nversion=\"0.1.0\"\nedition=\"2024\"\n",
    );
    write_file(&root.join("module/src/lib.rs"), "pub fn value(){}\n");
    let evidence = oasis7_wasm_build::compute_source_inputs(
        &root.join("module/Cargo.toml"),
        DEFAULT_WASM_TARGET,
    )
    .unwrap();
    write_file(&root.join("ids"), "fixture.module\n");
    write_file(&root.join("map"), "fixture.module module/Cargo.toml\n");
    write_file(
        &root.join("hashes"),
        "fixture.module linux-x86_64=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n",
    );
    let options = Options {
        candidate: false,
        module_ids_path: root.join("ids"),
        module_manifest_map_path: root.join("map"),
        hash_manifest_path: root.join("hashes"),
        identity_manifest_path: root.join("identity.json"),
        metadata_dir: root.join("metadata"),
        workspace_root: root.path().to_path_buf(),
        profile: "release".into(),
        canonical_platforms_csv: "linux-x86_64".into(),
        check_only: true,
    };
    let mut receipt = serde_json::json!({"schema_version":3,"module_id":"fixture.module","target":DEFAULT_WASM_TARGET,"profile":"release","wasm_toolchain":"fixture","wasm_build_std":"0","wasm_build_std_components":"","wasm_build_std_features":"","wasm_deterministic_guard":"1","build_suite_version":"fixture","source_input_rule_version":2,"source_inputs":evidence.source_inputs,"source_hash":evidence.source_hash,"build_manifest_hash":"build-hash","canonicalizer_version":"fixture","container_platform":"linux-x86_64","builder_image_ref":"fixture","builder_image_digest":"fixture","wasm_hash_sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"});
    let decoded: BuildReceipt = serde_json::from_value(receipt.clone()).unwrap();
    receipt["build_manifest_hash"] = receipt_build_manifest_hash(&decoded).unwrap().into();
    let path = root.join("metadata/fixture.module.build-receipt.json");
    let set = |value: &serde_json::Value| write_file(&path, &value.to_string());
    set(&receipt);
    let identity = expected_manifest(&options).unwrap();
    assert_eq!(identity.schema_version, 2);
    assert_eq!(identity.modules[0].source_input_rule_version, Some(2));
    assert_eq!(
        identity.modules[0].source_inputs.as_ref(),
        Some(&evidence.source_inputs)
    );
    let mut legacy = receipt.clone();
    legacy
        .as_object_mut()
        .unwrap()
        .remove("source_input_rule_version");
    legacy.as_object_mut().unwrap().remove("source_inputs");
    legacy["schema_version"] = 2.into();
    set(&legacy);
    assert!(expected_manifest(&options).unwrap_err().contains("legacy"));
    legacy["source_input_rule_version"] = 2.into();
    set(&legacy);
    assert!(
        expected_manifest(&options)
            .unwrap_err()
            .contains("details mismatch")
    );
    let mut unknown = receipt.clone();
    unknown["source_input_rule_version"] = 99.into();
    set(&unknown);
    assert!(
        expected_manifest(&options)
            .unwrap_err()
            .contains("unknown/mismatched")
    );
    let mut schema = receipt.clone();
    schema["schema_version"] = 99.into();
    set(&schema);
    assert!(
        expected_manifest(&options)
            .unwrap_err()
            .contains("unknown build receipt schema")
    );
    let mut wasm = receipt.clone();
    wasm["wasm_hash_sha256"] = "other-wasm".into();
    set(&wasm);
    assert!(
        expected_manifest(&options)
            .unwrap_err()
            .contains("hash missing from hash manifest")
    );
    set(&receipt);
    write_file(
        &root.join("module/src/lib.rs"),
        "pub fn value(){let _=1;}\n",
    );
    assert!(
        expected_manifest(&options)
            .unwrap_err()
            .contains("source input details mismatch")
    );
    write_file(&root.join("module/src/lib.rs"), "pub fn value(){}\n");
    let keys = [
        "profile",
        "target",
        "wasm_toolchain",
        "wasm_build_std",
        "wasm_build_std_components",
        "wasm_build_std_features",
        "wasm_deterministic_guard",
        "canonicalizer_version",
        "container_platform",
        "builder_image_ref",
        "builder_image_digest",
        "build_suite_version",
    ];
    let old_payload = format!(
        "{{{}}}",
        keys.iter()
            .map(|key| format!("{}:{}", serde_json::to_string(key).unwrap(), receipt[*key]))
            .collect::<Vec<_>>()
            .join(",")
    );
    let mut old_build = receipt.clone();
    old_build["build_manifest_hash"] = sha256_hex(old_payload.as_bytes()).into();
    set(&old_build);
    assert!(
        expected_manifest(&options)
            .unwrap_err()
            .contains("build manifest hash"),
        "v2 source fields must not accept an unchanged legacy build-manifest hash"
    );
    let mut mixed = receipt.clone();
    mixed["builder_recipe"] = serde_json::Value::Null;
    set(&mixed);
    assert!(
        expected_manifest(&options)
            .unwrap_err()
            .contains("mixed candidate/release builder fields")
    );
}
