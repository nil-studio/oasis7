use std::fs;
use std::path::PathBuf;
use std::process::Command;

use oasis7_ci::json_lite::parse_json_strict;

fn temp_test_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "oasis7-ci-wscache-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

const SAMPLE_POLICY_JSON: &str = r#"{
  "schema_version": 1,
  "main_ref": "refs/heads/main",
  "cache_schema": 2,
  "ordinary_restore_contract": 2,
  "dependency_rotation_headroom_bytes": 2684354560,
  "workflows": [".github/workflows/rust.yml", ".github/workflows/rust-full.yml"],
  "ordinary_extra_workflows": [".github/workflows/ordinary-cache.yml"],
  "dependency_reserve_workflows": [".github/workflows/rust.yml", ".github/workflows/rust-full.yml", ".github/workflows/rust-cache.yml"],
  "ordinary_retry_job": "ordinary-cache-retry",
  "writers": {
    "ordinary": "oasis7-test-build-trusted",
    "formal": "formal-test-build-trusted",
    "formal-debug": "formal-debug-build-trusted",
    "formal-endpoint": "formal-endpoint-build-trusted"
  },
  "versions": {
    "ordinary": "v2",
    "formal": "v3",
    "formal-debug": "v1",
    "formal-endpoint": "v1",
    "ecs": "v2"
  },
  "families": {
    "formal": {"max_upload_bytes": 1073741824, "staging_bytes": 8589934592, "keep_generations": 2},
    "formal-debug": {"max_upload_bytes": 805306368, "staging_bytes": 6442450944, "keep_generations": 2},
    "formal-endpoint": {"max_upload_bytes": 268435456, "staging_bytes": 2147483648, "keep_generations": 2},
    "ordinary": {"max_upload_bytes": 1342177280, "staging_bytes": 8589934592, "keep_generations": 2},
    "ecs": {"max_upload_bytes": 1610612736, "staging_bytes": 6442450944, "keep_generations": 2, "migration_generations": 4}
  },
  "pre_writer_jobs": ["periodic-admission", "main-fast-admission", "select"],
  "active_writer_pipeline_jobs": ["oasis7-test-build-trusted", "ordinary-dependency-warmup", "cache-bootstrap-maintenance", "cache-maintenance", "ordinary-cache-retry"],
  "formal_trusted_writer_jobs": ["formal-debug-build-trusted", "formal-endpoint-build-trusted"],
  "component_profile_prefixes": {
    "native": "ci-rust-build-components-",
    "net": "ci-rust-wasm-build-",
    "support": "ci-rust-package-runtime-"
  },
  "dependency_writer_prefixes": {
    "ordinary-dependency-warmup": "ci-ordinary-image-",
    "web-wasm-cache": "ci-rust-release-web-",
    "windows-qualification-cache": "ci-rust-windows-",
    "formal-debug-build-trusted": "ci-formal-debug-",
    "formal-endpoint-build-trusted": "ci-formal-endpoint-"
  }
}"#;

#[test]
fn workspace_cache_identity_writer_policy_production_and_bounded_select_contracts() {
    let tmp = temp_test_dir("contracts");
    let bin = env!("CARGO_BIN_EXE_oasis7-ci");
    let policy_p = tmp.join("policy.json");
    fs::write(&policy_p, SAMPLE_POLICY_JSON).unwrap();

    // 1. Ordinary 2-tier identity & member closure
    let id_in = tmp.join("identity_in.json");
    let sha = "a".repeat(40);
    fs::write(
        &id_in,
        format!(
            r#"{{
  "scope": "ordinary",
  "source_sha": "{sha}",
  "repo_root": "/repo",
  "packages": [
    {{"name": "alpha", "manifest_path": "/repo/sub/alpha/Cargo.toml", "dependencies": [{{"name": "beta"}}]}},
    {{"name": "beta", "manifest_path": "/repo/sub/beta/Cargo.toml", "dependencies": []}},
    {{"name": "gamma", "manifest_path": "/repo/sub/gamma/Cargo.toml", "dependencies": []}}
  ],
  "variants": [
    ["default", ["cargo", "test", "-p", "alpha", "--features", "z_feat,a_feat"], ["f2", "f1"]]
  ],
  "lock_packages": [
    {{"name": "alpha", "dependencies": ["beta 0.1.0"]}}
  ],
  "configuration": {{
    "scope": "ordinary",
    "selection": "libraries",
    "cache_schema": 2,
    "member_manifests": ["sub/alpha/Cargo.toml", "sub/beta/Cargo.toml"],
    "variants": [
      ["default", ["cargo", "test", "-p", "beta", "-p", "alpha", "--features", "z_feat,a_feat"], ["f2", "f1"]]
    ],
    "root_manifest": {{"workspace": {{"resolver": "2", "dependencies": {{"unused": "1.0"}}}}}}
  }}
}}"#
        ),
    )
    .unwrap();
    let id_out = Command::new(bin)
        .args([
            "workspace-cache",
            "identity",
            "--policy",
            policy_p.to_str().unwrap(),
            "--input",
            id_in.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        id_out.status.success(),
        "{}",
        String::from_utf8_lossy(&id_out.stderr)
    );
    let id_json = parse_json_strict(&String::from_utf8_lossy(&id_out.stdout)).unwrap();
    let id_obj = id_json.as_object().unwrap();
    let ord_key = id_obj.get("key").unwrap().as_str().unwrap().to_string();
    let ord_pfx = id_obj.get("prefix").unwrap().as_str().unwrap().to_string();
    assert!(ord_key.starts_with("ordinary-workspace-v2-"));
    assert!(ord_key.ends_with(&sha));
    assert_eq!(
        id_obj
            .get("unrelated_ordinary_members")
            .unwrap()
            .to_compact_json(),
        r#"["sub/gamma/Cargo.toml"]"#
    );

    // 2. writer-policy (ordinary allowed vs formal blocked by ordinary workspace headroom)
    let entries_p = tmp.join("entries.json");
    fs::write(&entries_p, "[]").unwrap();
    let wp_out = Command::new(bin)
        .args([
            "workspace-cache",
            "writer-policy",
            "--policy",
            policy_p.to_str().unwrap(),
            "--entries-file",
            entries_p.to_str().unwrap(),
            "--key",
            &ord_key,
            "--upload-bytes",
            "100000000",
            "--limit-bytes",
            "10000000000",
        ])
        .output()
        .unwrap();
    assert!(wp_out.status.success());
    let wp_json = parse_json_strict(&String::from_utf8_lossy(&wp_out.stdout)).unwrap();
    assert_eq!(
        wp_json
            .as_object()
            .unwrap()
            .get("capacity_allowed")
            .and_then(|v| v.as_bool()),
        Some(true)
    );

    let formal_key = format!("formal-debug-workspace-v1-{}-{sha}", "b".repeat(64));
    let wp_formal = Command::new(bin)
        .args([
            "workspace-cache",
            "writer-policy",
            "--policy",
            policy_p.to_str().unwrap(),
            "--entries-file",
            entries_p.to_str().unwrap(),
            "--key",
            &formal_key,
            "--upload-bytes",
            "480000000",
            "--limit-bytes",
            "500000000",
        ])
        .output()
        .unwrap();
    assert!(wp_formal.status.success());
    let wf_json = parse_json_strict(&String::from_utf8_lossy(&wp_formal.stdout)).unwrap();
    assert_eq!(
        wf_json
            .as_object()
            .unwrap()
            .get("capacity_allowed")
            .and_then(|v| v.as_bool()),
        Some(false)
    );
    assert_eq!(
        wf_json
            .as_object()
            .unwrap()
            .get("reason")
            .and_then(|v| v.as_str()),
        Some("ordinary workspace headroom")
    );

    // 3. production-decision (active writer defers, empty runs produces)
    let runs_p = tmp.join("runs.json");
    fs::write(
        &runs_p,
        format!(
            r#"[{{"id":10,"path":".github/workflows/rust.yml","head_sha":"{sha}","head_branch":"main","event":"push","jobs":[{{"name":"select","status":"in_progress","conclusion":null}}]}}]"#
        ),
    )
    .unwrap();
    let pd_defer = Command::new(bin)
        .args([
            "workspace-cache",
            "production-decision",
            "--policy",
            policy_p.to_str().unwrap(),
            "--entries-file",
            entries_p.to_str().unwrap(),
            "--runs-file",
            runs_p.to_str().unwrap(),
            "--prefix",
            &ord_pfx,
            "--key",
            &ord_key,
            "--is-push",
        ])
        .output()
        .unwrap();
    assert!(pd_defer.status.success());
    assert_eq!(
        String::from_utf8_lossy(&pd_defer.stdout).trim(),
        r#"{"decision":"deferred"}"#
    );

    // 4. bounded-select whole-unit packing
    let target_dir = tmp.join("target");
    fs::create_dir_all(target_dir.join("debug/.fingerprint/unit_a-0123456789abcdef")).unwrap();
    fs::create_dir_all(target_dir.join("debug/.fingerprint/unit_b-fedcba9876543210")).unwrap();
    fs::create_dir_all(target_dir.join("debug/deps")).unwrap();
    fs::write(
        target_dir.join("debug/.fingerprint/unit_a-0123456789abcdef/invoked.timestamp"),
        b"ts1",
    )
    .unwrap();
    fs::write(
        target_dir.join("debug/.fingerprint/unit_b-fedcba9876543210/invoked.timestamp"),
        b"ts2",
    )
    .unwrap();
    fs::write(
        target_dir.join("debug/deps/libunit_a-0123456789abcdef.rmeta"),
        vec![b'a'; 100],
    )
    .unwrap();
    fs::write(
        target_dir.join("debug/deps/libunit_b-fedcba9876543210.rmeta"),
        vec![b'b'; 500],
    )
    .unwrap();
    let state_p = tmp.join("state.json");
    fs::write(
        &state_p,
        format!(
            r#"{{
  "schema_version": 2,
  "complete": true,
  "selection": "libraries",
  "target": "{}",
  "files": [
    "debug/deps/libunit_a-0123456789abcdef.rmeta",
    "debug/deps/libunit_b-fedcba9876543210.rmeta"
  ],
  "directories": [
    "debug/.fingerprint/unit_a-0123456789abcdef",
    "debug/.fingerprint/unit_b-fedcba9876543210"
  ],
  "ordinary_baseline_units": [
    "debug/.fingerprint/unit_a-0123456789abcdef"
  ]
}}"#,
            target_dir.display()
        ),
    )
    .unwrap();
    let bs_out = Command::new(bin)
        .args([
            "workspace-cache",
            "bounded-select",
            "--policy",
            policy_p.to_str().unwrap(),
            "--state-file",
            state_p.to_str().unwrap(),
            "--maximum-bytes",
            "300",
        ])
        .output()
        .unwrap();
    assert!(
        bs_out.status.success(),
        "{}",
        String::from_utf8_lossy(&bs_out.stderr)
    );
    let bs_json = parse_json_strict(&String::from_utf8_lossy(&bs_out.stdout)).unwrap();
    let rep = bs_json
        .as_object()
        .unwrap()
        .get("report")
        .unwrap()
        .as_object()
        .unwrap();
    assert_eq!(
        rep.get("selection_policy").and_then(|v| v.as_str()),
        Some("whole-units-ordinary-baseline-only-v3")
    );
    assert_eq!(
        rep.get("retained_unit_groups").and_then(|v| v.as_int()),
        Some(1)
    );
    assert_eq!(
        rep.get("omitted_unit_groups").and_then(|v| v.as_int()),
        Some(1)
    );

    let _ = fs::remove_dir_all(&tmp);
}
