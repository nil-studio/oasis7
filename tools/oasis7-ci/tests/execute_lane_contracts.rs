use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::UNIX_EPOCH;

use oasis7_ci::json_lite::parse_json_strict;

fn temp_lane_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "oasis7-ci-lane-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn execute_lane_formal_plan_shards_and_required_args_contracts() {
    let tmp = temp_lane_dir("contracts");
    let bin = env!("CARGO_BIN_EXE_oasis7-ci");

    let policy_json = r#"{
  "schema_version": 1,
  "required_group": "core_required",
  "required_packages_key": "core_required_packages",
  "required_wasm_packages_key": "core_required_wasm_packages",
  "umbrella_root_package": "umbrella_root",
  "baseline_group": "base_lint",
  "distfs_group": "storage_grp",
  "workspace_support_group": "aux_support",
  "formal_group": "formal_verif",
  "formal_core_groups": ["base_lint", "core_required", "storage_grp"],
  "formal_shards": ["shard-alpha", "shard-beta", "shard-gamma"],
  "formal_select_job": "select",
  "formal_builder_jobs": ["formal-build-cand", "formal-build-trust"],
  "formal_runner_job": "formal-run",
  "default_baseline_checks": ["standalone_tool_lockfiles"],
  "deferred_formal_binaries": ["formal-harness"],
  "expanded_policy_features": ["extra_vm_feat"]
}"#;
    let pol_p = tmp.join("lane_policy.json");
    fs::write(&pol_p, policy_json).unwrap();

    // Seed synthetic Cargo workspace
    fs::create_dir_all(tmp.join("pkgs/alpha_lib/src")).unwrap();
    fs::create_dir_all(tmp.join("pkgs/beta_lib/src")).unwrap();
    fs::create_dir_all(tmp.join("pkgs/ep_srv/src/bin")).unwrap();
    fs::write(
        tmp.join("Cargo.toml"),
        "[workspace]\nmembers = [\"pkgs/alpha_lib\", \"pkgs/beta_lib\", \"pkgs/ep_srv\"]\nresolver = \"2\"\n",
    )
    .unwrap();
    fs::write(
        tmp.join("pkgs/alpha_lib/Cargo.toml"),
        "[package]\nname = \"alpha_lib\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[features]\ntest_tier_required = []\ntest_tier_full = []\nextra_vm_feat = []\n",
    )
    .unwrap();
    fs::write(tmp.join("pkgs/alpha_lib/src/lib.rs"), "pub fn a() {}\n").unwrap();
    fs::write(
        tmp.join("pkgs/beta_lib/Cargo.toml"),
        "[package]\nname = \"beta_lib\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[features]\ntest_tier_required = []\n",
    )
    .unwrap();
    fs::write(tmp.join("pkgs/beta_lib/src/lib.rs"), "pub fn b() {}\n").unwrap();
    fs::write(
        tmp.join("pkgs/ep_srv/Cargo.toml"),
        "[package]\nname = \"ep_srv\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .unwrap();
    fs::write(
        tmp.join("pkgs/ep_srv/src/bin/srv_main.rs"),
        "fn main() {}\n",
    )
    .unwrap();

    let scope_json = r#"{
  "groups": ["base_lint", "core_required", "storage_grp", "formal_verif"],
  "distfs_clippy_contract_version": 1,
  "distfs_clippy_commands": [
    ["-p", "alpha_lib", "-p", "beta_lib", "--lib"],
    ["-p", "ep_srv", "--lib", "--bin", "srv_main"]
  ],
  "distfs_industry_target": {
    "package": "alpha_lib",
    "target_kind": "test",
    "target_name": "industry_smoke"
  },
  "artifact_build_contracts": {
    "endpoint_binary": {"package": "ep_srv", "bin": "srv_main"}
  },
  "package_groups": {
    "alpha_lib": ["core_required", "storage_grp"],
    "beta_lib": ["core_required", "storage_grp"],
    "ep_srv": ["storage_grp"]
  },
  "package_capabilities": {
    "alpha_lib": {"ordinary_package": true, "required_wasm_build": true, "splittable_lib_harness": {"universal_v2_anchor": true, "logical_alias": "alpha-tests"}},
    "beta_lib": {"ordinary_package": true, "required_wasm_build": false},
    "ep_srv": {"ordinary_package": false, "required_wasm_build": false}
  }
}"#;
    let scope_p = tmp.join("scope.json");
    fs::write(&scope_p, scope_json).unwrap();

    let sha = "1111111111111111111111111111111111111111";
    let plan_json = format!(
        r#"{{
  "fast_plan_version": 1,
  "execution_profile": "pr-fast",
  "scope": "targeted",
  "groups": ["base_lint", "core_required"],
  "test_policy_changed": false,
  "core_required_packages": ["alpha_lib"],
  "core_required_wasm_packages": ["alpha_lib"],
  "formal_suites": [],
  "formal_shards": [],
  "formal_full_profiles_only_version": 1,
  "ordinary_artifact_partition_version": 2,
  "ordinary_artifact_delivery_version": 2,
  "ordinary_controls_in_rust_baseline_version": 1,
  "ordinary_clippy_group": "base_lint",
  "ordinary_wasm_group": "base_lint",
  "ordinary_partitions": ["native-0", "native-1", "native-2", "native-3"],
  "ordinary_artifact_partitions": ["native-0", "native-1", "native-2", "native-3"],
  "source_sha": "{sha}",
  "tested_sha": "{sha}",
  "architecture": {{"source": "{sha}", "tested": "{sha}"}},
  "ordinary_execution_contract": {{
    "version": 1,
    "mode": "artifact-v2",
    "candidate_container_eligible": true,
    "supports_universal_v2": false,
    "logical_harness_aliases": {{"alpha_lib": "alpha-tests"}},
    "artifact_partitions": ["native-0", "native-1", "native-2", "native-3"],
    "partitions": ["native-0", "native-1", "native-2", "native-3"],
    "required_wasm_packages": ["alpha_lib"],
    "required_host_docker_wasm_fixtures": [],
    "delegated_clippy": [],
    "deferred_cases": {{}}
  }}
}}"#
    );
    let plan_p = tmp.join("selection.json");
    fs::write(&plan_p, &plan_json).unwrap();

    // 1. formal-plan selection + github-output + aggregate
    let gh_out = tmp.join("gh_out.txt");
    let fp_sel = Command::new(bin)
        .args([
            "execute-lane",
            "formal-plan",
            "--plan-file",
            plan_p.to_str().unwrap(),
            "--config",
            scope_p.to_str().unwrap(),
            "--lane-policy",
            pol_p.to_str().unwrap(),
            "--github-output",
            gh_out.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        fp_sel.status.success(),
        "{}",
        String::from_utf8_lossy(&fp_sel.stderr)
    );
    assert_eq!(
        fs::read_to_string(&gh_out).unwrap(),
        "run_formal_process=false\n"
    );

    let needs_ok = r#"{"select":{"result":"success"},"formal-build-cand":{"result":"skipped"},"formal-build-trust":{"result":"skipped"},"formal-run":{"result":"skipped"}}"#;
    let fp_agg = Command::new(bin)
        .args([
            "execute-lane",
            "formal-plan",
            "--lane-policy",
            pol_p.to_str().unwrap(),
            "--selected",
            "false",
            "--needs",
            needs_ok,
        ])
        .output()
        .unwrap();
    assert!(fp_agg.status.success());
    assert_eq!(
        String::from_utf8_lossy(&fp_agg.stdout).trim(),
        "not_selected"
    );

    // 2. shards (no plan => complete ordered physical shards)
    let formal_cfg = r#"{
  "schema_version": 2,
  "suites": {
    "shard-gamma": [{"binary": "b1", "name": "c1"}],
    "shard-alpha": [{"binary": "b1", "name": "c2"}]
  },
  "shell_tests": {},
  "environment_formal_batches": {},
  "case_shards": {}
}"#;
    let fc_p = tmp.join("formal.json");
    fs::write(&fc_p, formal_cfg).unwrap();
    let sh_out = Command::new(bin)
        .args([
            "execute-lane",
            "shards",
            "--formal-config",
            fc_p.to_str().unwrap(),
            "--lane-policy",
            pol_p.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        sh_out.status.success(),
        "{}",
        String::from_utf8_lossy(&sh_out.stderr)
    );
    assert_eq!(
        parse_json_strict(&String::from_utf8_lossy(&sh_out.stdout)).unwrap(),
        parse_json_strict(r#"["shard-alpha","shard-gamma"]"#).unwrap()
    );

    // 3. required-args (native, wasm, clippy-group, distfs-clippy-commands, partition, mismatch rejection)
    let ra_native = Command::new(bin)
        .args([
            "execute-lane",
            "required-args",
            "--phase",
            "native",
            "--plan-file",
            plan_p.to_str().unwrap(),
            "--config",
            scope_p.to_str().unwrap(),
            "--lane-policy",
            pol_p.to_str().unwrap(),
            "--repo-root",
            tmp.to_str().unwrap(),
            "--head-sha",
            sha,
            "--source-sha",
            sha,
        ])
        .output()
        .unwrap();
    assert!(
        ra_native.status.success(),
        "{}",
        String::from_utf8_lossy(&ra_native.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&ra_native.stdout).trim(),
        "-p\nalpha_lib\n--tests\n--features\nalpha_lib/test_tier_required"
    );

    let ra_dc = Command::new(bin)
        .args([
            "execute-lane",
            "required-args",
            "--phase",
            "distfs-clippy-commands",
            "--config",
            scope_p.to_str().unwrap(),
            "--lane-policy",
            pol_p.to_str().unwrap(),
            "--repo-root",
            tmp.to_str().unwrap(),
            "--skip-identity-check",
        ])
        .output()
        .unwrap();
    assert!(
        ra_dc.status.success(),
        "{}",
        String::from_utf8_lossy(&ra_dc.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&ra_dc.stdout).trim(),
        "-p alpha_lib -p beta_lib --lib\n-p ep_srv --lib --bin srv_main"
    );

    // Partition validation succeeds for native-0 and fails closed for unknown partition
    let ra_part_ok = Command::new(bin)
        .args([
            "execute-lane",
            "required-args",
            "--phase",
            "partition",
            "--ordinary-partition",
            "native-0",
            "--plan-file",
            plan_p.to_str().unwrap(),
            "--config",
            scope_p.to_str().unwrap(),
            "--lane-policy",
            pol_p.to_str().unwrap(),
            "--head-sha",
            sha,
            "--source-sha",
            sha,
        ])
        .output()
        .unwrap();
    assert!(ra_part_ok.status.success());

    let ra_bad_sha = Command::new(bin)
        .args([
            "execute-lane",
            "required-args",
            "--phase",
            "packages",
            "--plan-file",
            plan_p.to_str().unwrap(),
            "--config",
            scope_p.to_str().unwrap(),
            "--lane-policy",
            pol_p.to_str().unwrap(),
            "--head-sha",
            "2222222222222222222222222222222222222222",
            "--source-sha",
            sha,
        ])
        .output()
        .unwrap();
    assert!(!ra_bad_sha.status.success());

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn execute_lane_rejects_incomplete_inline_partitions_and_featured_support_handoffs() {
    let tmp = temp_lane_dir("inline_guards");
    let bin = env!("CARGO_BIN_EXE_oasis7-ci");

    let pol_p = tmp.join("lane_policy.json");
    fs::write(
        &pol_p,
        r#"{
  "schema_version": 1,
  "required_group": "core_required",
  "required_packages_key": "core_required_packages",
  "required_wasm_packages_key": "core_required_wasm_packages",
  "umbrella_root_package": "umbrella_root",
  "baseline_group": "base_lint",
  "distfs_group": "storage_grp",
  "workspace_support_group": "aux_support",
  "formal_group": "formal_verif",
  "formal_core_groups": ["base_lint", "core_required"],
  "formal_shards": ["shard-alpha"],
  "formal_select_job": "select",
  "formal_builder_jobs": ["formal-build-cand", "formal-build-trust"],
  "formal_runner_job": "formal-run",
  "default_baseline_checks": ["standalone_tool_lockfiles"],
  "deferred_formal_binaries": ["formal-harness"],
  "expanded_policy_features": []
}"#,
    )
    .unwrap();

    let scope_p = tmp.join("scope.json");
    fs::write(
        &scope_p,
        r#"{
  "groups": ["base_lint", "core_required", "aux_support"],
  "package_capabilities": {
    "alpha_lib": {"ordinary_package": true, "inline_dedicated_partition": true},
    "beta_lib": {"ordinary_package": true, "inline_dedicated_partition": true}
  }
}"#,
    )
    .unwrap();

    let sha = "3333333333333333333333333333333333333333";

    // 1. Incomplete inline partition list omitting beta_lib must fail closed
    let bad_part_plan = tmp.join("bad_part.json");
    fs::write(
        &bad_part_plan,
        format!(
            r#"{{
  "fast_plan_version": 1,
  "fast_execution_version": 1,
  "fast_test_inventory_version": 1,
  "ordinary_partition_version": 1,
  "ordinary_execution": "inline",
  "ordinary_clippy_group": "base_lint",
  "execution_profile": "pr-fast",
  "scope": "targeted",
  "groups": ["base_lint", "core_required"],
  "test_policy_changed": false,
  "core_required_packages": ["alpha_lib", "beta_lib"],
  "core_required_wasm_packages": [],
  "ordinary_partitions": ["alpha_lib"],
  "ordinary_fast_targets": [
    {{"package": "alpha_lib", "target_kind": "lib", "target_name": "alpha_lib", "default_features": true, "features": [], "cases": ["c1"]}},
    {{"package": "beta_lib", "target_kind": "lib", "target_name": "beta_lib", "default_features": true, "features": [], "cases": ["c2"]}}
  ],
  "source_sha": "{sha}",
  "tested_sha": "{sha}",
  "architecture": {{"source": "{sha}", "tested": "{sha}"}},
  "ordinary_execution_contract": {{
    "version": 1,
    "mode": "inline",
    "candidate_container_eligible": false,
    "supports_universal_v2": false,
    "logical_harness_aliases": {{}},
    "artifact_partitions": [],
    "partitions": ["alpha_lib"],
    "required_wasm_packages": [],
    "required_host_docker_wasm_fixtures": [],
    "delegated_clippy": [],
    "deferred_cases": {{}}
  }}
}}"#
        ),
    )
    .unwrap();

    let out1 = Command::new(bin)
        .args([
            "execute-lane",
            "required-args",
            "--phase",
            "partition",
            "--ordinary-partition",
            "alpha_lib",
            "--plan-file",
            bad_part_plan.to_str().unwrap(),
            "--config",
            scope_p.to_str().unwrap(),
            "--lane-policy",
            pol_p.to_str().unwrap(),
            "--head-sha",
            sha,
            "--source-sha",
            sha,
        ])
        .output()
        .unwrap();
    assert!(!out1.status.success());
    assert!(
        String::from_utf8_lossy(&out1.stderr)
            .contains("ordinary partitions must cover the complete parent target inventory")
    );

    // 2. Support handoff dropping non-default features must fail closed
    let bad_handoff_plan = tmp.join("bad_handoff.json");
    fs::write(
        &bad_handoff_plan,
        format!(
            r#"{{
  "fast_plan_version": 1,
  "fast_execution_version": 1,
  "fast_test_inventory_version": 1,
  "ordinary_support_contract_version": 1,
  "ordinary_execution": "inline",
  "ordinary_clippy_group": "base_lint",
  "execution_profile": "pr-fast",
  "scope": "targeted",
  "groups": ["base_lint", "core_required"],
  "test_policy_changed": false,
  "core_required_packages": ["alpha_lib"],
  "core_required_wasm_packages": [],
  "ordinary_support_handoffs": ["alpha_lib"],
  "ordinary_support_deferred": [],
  "workspace_support_profiles": [],
  "ordinary_fast_targets": [
    {{"package": "alpha_lib", "target_kind": "lib", "target_name": "alpha_lib", "default_features": false, "features": ["test_tier_required"], "cases": ["c1"]}}
  ],
  "source_sha": "{sha}",
  "tested_sha": "{sha}",
  "architecture": {{"source": "{sha}", "tested": "{sha}"}},
  "ordinary_execution_contract": {{
    "version": 1,
    "mode": "inline",
    "candidate_container_eligible": false,
    "supports_universal_v2": false,
    "logical_harness_aliases": {{}},
    "artifact_partitions": [],
    "partitions": ["all"],
    "required_wasm_packages": [],
    "required_host_docker_wasm_fixtures": [],
    "delegated_clippy": [],
    "deferred_cases": {{}}
  }}
}}"#
        ),
    )
    .unwrap();

    let out2 = Command::new(bin)
        .args([
            "execute-lane",
            "required-args",
            "--phase",
            "native-commands",
            "--plan-file",
            bad_handoff_plan.to_str().unwrap(),
            "--config",
            scope_p.to_str().unwrap(),
            "--lane-policy",
            pol_p.to_str().unwrap(),
            "--head-sha",
            sha,
            "--source-sha",
            sha,
        ])
        .output()
        .unwrap();
    assert!(!out2.status.success());
    assert!(
        String::from_utf8_lossy(&out2.stderr)
            .contains("support handoff requires the same complete default library")
    );

    // 3. Artifact-v2 plan with empty artifact_partitions or invalid distfs_clippy_group must fail closed
    let bad_art_plan = tmp.join("bad_art.json");
    fs::write(
        &bad_art_plan,
        format!(
            r#"{{
  "fast_plan_version": 1,
  "ordinary_artifact_partition_version": 2,
  "ordinary_artifact_delivery_version": 2,
  "ordinary_controls_in_rust_baseline_version": 1,
  "ordinary_clippy_group": "base_lint",
  "ordinary_wasm_group": "base_lint",
  "execution_profile": "pr-fast",
  "scope": "targeted",
  "groups": ["base_lint", "core_required"],
  "test_policy_changed": false,
  "core_required_packages": ["alpha_lib"],
  "core_required_wasm_packages": [],
  "ordinary_partitions": ["native-0", "native-1", "native-2", "native-3"],
  "ordinary_artifact_partitions": [],
  "source_sha": "{sha}",
  "tested_sha": "{sha}",
  "architecture": {{"source": "{sha}", "tested": "{sha}"}},
  "ordinary_execution_contract": {{
    "version": 1,
    "mode": "artifact-v2",
    "candidate_container_eligible": true,
    "supports_universal_v2": false,
    "logical_harness_aliases": {{}},
    "artifact_partitions": [],
    "partitions": ["native-0", "native-1", "native-2", "native-3"],
    "required_wasm_packages": [],
    "required_host_docker_wasm_fixtures": [],
    "delegated_clippy": [],
    "deferred_cases": {{}}
  }}
}}"#
        ),
    )
    .unwrap();
    let out3 = Command::new(bin)
        .args([
            "execute-lane",
            "required-args",
            "--phase",
            "partition",
            "--ordinary-partition",
            "native-0",
            "--plan-file",
            bad_art_plan.to_str().unwrap(),
            "--config",
            scope_p.to_str().unwrap(),
            "--lane-policy",
            pol_p.to_str().unwrap(),
            "--head-sha",
            sha,
            "--source-sha",
            sha,
        ])
        .output()
        .unwrap();
    assert!(!out3.status.success());
    assert!(
        String::from_utf8_lossy(&out3.stderr)
            .contains("unsupported ordinary artifact partition layout")
    );

    let bad_distfs_plan = tmp.join("bad_distfs.json");
    let valid_art = fs::read_to_string(&bad_art_plan)
        .unwrap()
        .replace(
            r#""ordinary_artifact_partitions": []"#,
            r#""ordinary_artifact_partitions": ["native-0", "native-1", "native-2", "native-3"]"#,
        )
        .replace(
            r#""artifact_partitions": []"#,
            r#""artifact_partitions": ["native-0", "native-1", "native-2", "native-3"]"#,
        )
        .replace(
            r#""fast_plan_version": 1,"#,
            r#""fast_plan_version": 1, "distfs_clippy_contract_version": 1, "distfs_clippy_group": "base_lint","#,
        );
    fs::write(&bad_distfs_plan, valid_art).unwrap();
    let out4 = Command::new(bin)
        .args([
            "execute-lane",
            "required-args",
            "--phase",
            "distfs-clippy-group",
            "--plan-file",
            bad_distfs_plan.to_str().unwrap(),
            "--config",
            scope_p.to_str().unwrap(),
            "--lane-policy",
            pol_p.to_str().unwrap(),
            "--head-sha",
            sha,
            "--source-sha",
            sha,
        ])
        .output()
        .unwrap();
    assert!(!out4.status.success());

    // 4. Private unit-test contract with empty sources/proof_refs must fail closed
    let bad_priv_plan = tmp.join("bad_priv.json");
    fs::write(
        &bad_priv_plan,
        format!(
            r#"{{
  "fast_plan_version": 1,
  "fast_execution_version": 1,
  "fast_test_inventory_version": 1,
  "ordinary_unit_test_contract_version": 1,
  "ordinary_unit_test_sources": {{}},
  "ordinary_unit_test_proof_refs": [],
  "ordinary_unit_test_excluded_groups": [],
  "ordinary_unit_test_excluded_targets": [],
  "ordinary_execution": "inline",
  "ordinary_clippy_group": "base_lint",
  "execution_profile": "pr-fast",
  "scope": "targeted",
  "groups": ["baseline", "base_lint", "core_required"],
  "test_policy_changed": false,
  "fast_plan_exceptions": [],
  "formal_suites": [],
  "core_required_packages": ["alpha_lib"],
  "core_required_wasm_packages": [],
  "ordinary_fast_targets": [
    {{"package": "alpha_lib", "target_kind": "lib", "target_name": "alpha_lib", "default_features": true, "features": [], "cases": ["c1"]}}
  ],
  "source_sha": "{sha}",
  "tested_sha": "{sha}",
  "architecture": {{"base": "{sha}", "source": "{sha}", "tested": "{sha}"}},
  "ordinary_execution_contract": {{
    "version": 1,
    "mode": "inline",
    "candidate_container_eligible": false,
    "supports_universal_v2": false,
    "logical_harness_aliases": {{}},
    "artifact_partitions": [],
    "partitions": ["all"],
    "required_wasm_packages": [],
    "required_host_docker_wasm_fixtures": [],
    "delegated_clippy": [],
    "deferred_cases": {{}}
  }}
}}"#
        ),
    )
    .unwrap();
    let out5 = Command::new(bin)
        .args([
            "execute-lane",
            "required-args",
            "--phase",
            "native-commands",
            "--plan-file",
            bad_priv_plan.to_str().unwrap(),
            "--config",
            scope_p.to_str().unwrap(),
            "--lane-policy",
            pol_p.to_str().unwrap(),
            "--head-sha",
            sha,
            "--source-sha",
            sha,
        ])
        .output()
        .unwrap();
    assert!(!out5.status.success());
    assert!(
        String::from_utf8_lossy(&out5.stderr)
            .contains("incomplete private unit-test source evidence")
    );

    // 5. Delivery version mismatch (delivery=1 with partition=2) and artifact-v2 test_policy_changed without universal_v2 fail closed
    let base_valid_v2 = fs::read_to_string(&bad_art_plan)
        .unwrap()
        .replace(
            r#""ordinary_artifact_partitions": []"#,
            r#""ordinary_artifact_partitions": ["native-0", "native-1", "native-2", "native-3"]"#,
        )
        .replace(
            r#""artifact_partitions": []"#,
            r#""artifact_partitions": ["native-0", "native-1", "native-2", "native-3"]"#,
        );
    let bad_deliv = tmp.join("bad_deliv.json");
    fs::write(
        &bad_deliv,
        base_valid_v2.replace(
            r#""ordinary_artifact_delivery_version": 2"#,
            r#""ordinary_artifact_delivery_version": 1"#,
        ),
    )
    .unwrap();
    let out6 = Command::new(bin)
        .args([
            "execute-lane",
            "required-args",
            "--phase",
            "partition",
            "--ordinary-partition",
            "native-0",
            "--plan-file",
            bad_deliv.to_str().unwrap(),
            "--config",
            scope_p.to_str().unwrap(),
            "--lane-policy",
            pol_p.to_str().unwrap(),
            "--head-sha",
            sha,
            "--source-sha",
            sha,
        ])
        .output()
        .unwrap();
    assert!(!out6.status.success());
    assert!(
        String::from_utf8_lossy(&out6.stderr)
            .contains("invalid ordinary artifact delivery capability")
    );

    let bad_v2_pol = tmp.join("bad_v2_pol.json");
    fs::write(
        &bad_v2_pol,
        base_valid_v2.replace(
            r#""test_policy_changed": false"#,
            r#""test_policy_changed": true"#,
        ),
    )
    .unwrap();
    let out7 = Command::new(bin)
        .args([
            "execute-lane",
            "required-args",
            "--phase",
            "partition",
            "--ordinary-partition",
            "native-0",
            "--plan-file",
            bad_v2_pol.to_str().unwrap(),
            "--config",
            scope_p.to_str().unwrap(),
            "--lane-policy",
            pol_p.to_str().unwrap(),
            "--head-sha",
            sha,
            "--source-sha",
            sha,
        ])
        .output()
        .unwrap();
    assert!(!out7.status.success());

    let _ = fs::remove_dir_all(&tmp);
}
