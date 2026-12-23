use super::build_util::normalize_artifact_name;
use super::*;
use oasis7_wasm_build::DEFAULT_WASM_TARGET;
use std::borrow::Cow;
use wasm_encoder::CustomSection;
use wasm_encoder::Module;
use wasmparser::Parser;
use wasmparser::Payload;

fn sample_request() -> BuildRequest {
    BuildRequest {
        module_id: "test.module".to_string(),
        manifest_path: PathBuf::from("/tmp/module/Cargo.toml"),
        out_dir: PathBuf::from("/tmp/out"),
        target: DEFAULT_TARGET.to_string(),
        profile: DEFAULT_PROFILE.to_string(),
        dry_run: false,
    }
}

#[test]
fn validate_request_rejects_empty_module_id() {
    let mut request = sample_request();
    request.module_id = "  ".to_string();
    let error = validate_request(&request).expect_err("expected empty module id to fail");
    assert!(matches!(error, BuildError::InvalidArgument(_)));
}

#[test]
fn validate_request_rejects_invalid_profile() {
    let mut request = sample_request();
    request.profile = "staging".to_string();
    let error = validate_request(&request).expect_err("expected invalid profile to fail");
    assert!(matches!(error, BuildError::InvalidArgument(_)));
}

#[test]
fn validate_request_rejects_empty_manifest_path() {
    let mut request = sample_request();
    request.manifest_path = PathBuf::new();
    let error = validate_request(&request).expect_err("expected empty manifest path to fail");
    assert!(matches!(error, BuildError::InvalidArgument(_)));
}

#[test]
fn resolve_artifact_path_maps_profile_directory() {
    let metadata = CargoMetadata {
        workspace_root: "/tmp".to_string(),
        packages: Vec::new(),
        target_directory: "/tmp/target".to_string(),
    };
    let release = resolve_artifact_path(&metadata, DEFAULT_TARGET, "release", "demo_module");
    let dev = resolve_artifact_path(&metadata, DEFAULT_TARGET, "dev", "demo_module");

    assert_eq!(
        release,
        std::path::Path::new("/tmp/target")
            .join(DEFAULT_TARGET)
            .join("release")
            .join("demo_module.wasm")
    );
    assert_eq!(
        dev,
        std::path::Path::new("/tmp/target")
            .join(DEFAULT_TARGET)
            .join("debug")
            .join("demo_module.wasm")
    );
}

#[test]
fn find_wasm_target_prefers_cdylib_and_normalizes_name() {
    let package = CargoPackage {
        name: "demo".to_string(),
        source: None,
        manifest_path: "/tmp/module/Cargo.toml".to_string(),
        targets: vec![
            CargoTarget {
                name: "demo-lib".to_string(),
                kind: vec!["lib".to_string()],
            },
            CargoTarget {
                name: "demo-cdylib".to_string(),
                kind: vec!["cdylib".to_string()],
            },
        ],
    };

    let target_name =
        find_wasm_target_name(&package).expect("expected cdylib target to be selected");
    assert_eq!(target_name, "demo_cdylib");
}

#[test]
fn normalize_artifact_name_replaces_hyphen() {
    assert_eq!(normalize_artifact_name("alpha-beta"), "alpha_beta");
}

#[test]
fn canonicalize_wasm_bytes_drops_all_custom_sections() {
    let mut module = Module::new();
    module.section(&CustomSection {
        name: Cow::Borrowed("name"),
        data: Cow::Borrowed(b"debug-name-bytes"),
    });
    module.section(&CustomSection {
        name: Cow::Borrowed("producers"),
        data: Cow::Borrowed(b"debug-producers-bytes"),
    });
    let input = module.finish();

    let canonical = canonicalize_wasm_bytes(&input).expect("canonicalize wasm");
    let has_custom = Parser::new(0)
        .parse_all(&canonical)
        .filter_map(Result::ok)
        .any(|payload| matches!(payload, Payload::CustomSection(_)));
    assert!(
        !has_custom,
        "canonicalized wasm should not keep custom sections"
    );
}

#[test]
fn build_std_config_disabled_emits_no_unstable_args() {
    let config = BuildStdConfig {
        enabled: false,
        components: "std,panic_abort".to_string(),
        features: "panic_immediate_abort".to_string(),
    };
    assert!(config.cargo_unstable_args().is_empty());
}

#[test]
fn build_std_config_enabled_emits_expected_unstable_args() {
    let config = BuildStdConfig {
        enabled: true,
        components: "core,std".to_string(),
        features: "panic_immediate_abort".to_string(),
    };
    assert_eq!(
        config.cargo_unstable_args(),
        vec![
            "-Z".to_string(),
            "build-std=core,std".to_string(),
            "-Z".to_string(),
            "build-std-features=panic_immediate_abort".to_string(),
        ]
    );
}

#[test]
fn parse_truthy_accepts_expected_values() {
    for value in ["1", "true", "TRUE", "yes", "On"] {
        assert!(parse_truthy(value), "value should be truthy: {value}");
    }
    for value in ["0", "false", "off", "", "random"] {
        assert!(!parse_truthy(value), "value should be falsey: {value}");
    }
}

#[test]
fn source_hash_tracks_local_path_dependency_changes() {
    let root = std::env::temp_dir().join(format!(
        "wasm-build-suite-source-hash-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("module/src")).expect("create module dir");
    fs::create_dir_all(root.join("shared/src")).expect("create shared dir");
    fs::write(
        root.join("Cargo.toml"),
        "[workspace]\nmembers = [\"module\", \"shared\"]\nresolver = \"2\"\n",
    )
    .expect("write workspace manifest");
    fs::write(
        root.join("module/Cargo.toml"),
        "[package]\nname = \"fixture_module\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[lib]\ncrate-type = [\"cdylib\"]\n\n[dependencies]\nfixture_shared = { path = \"../shared\" }\n",
    )
    .expect("write module manifest");
    fs::write(
        root.join("module/src/lib.rs"),
        "pub fn call() -> u32 { fixture_shared::value() }\n",
    )
    .expect("write module source");
    fs::write(
        root.join("shared/Cargo.toml"),
        "[package]\nname = \"fixture_shared\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .expect("write shared manifest");
    fs::write(
        root.join("shared/src/lib.rs"),
        "pub fn value() -> u32 { 1 }\n",
    )
    .expect("write shared source");

    let manifest_path = root.join("module/Cargo.toml");
    let initial =
        compute_source_hash(&manifest_path, DEFAULT_WASM_TARGET).expect("initial source hash");
    fs::write(
        root.join("shared/src/lib.rs"),
        "pub fn value() -> u32 { 2 }\n",
    )
    .expect("rewrite shared source");
    let changed =
        compute_source_hash(&manifest_path, DEFAULT_WASM_TARGET).expect("changed source hash");
    assert_ne!(initial, changed);
    let _ = fs::remove_dir_all(root);
}
