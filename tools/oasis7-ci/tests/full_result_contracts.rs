use std::fs;
use std::path::Path;
use std::process::Command;

use oasis7_ci::json_lite::parse_json_strict;

fn write_file(root: &Path, rel: &str, content: &str) {
    let p = root.join(rel);
    if let Some(parent) = p.parent() {
        fs::create_dir_all(parent).expect("mkdir");
    }
    fs::write(p, content).expect("write");
}

#[test]
fn full_result_produce_verify_receipt_and_periodic_decision_contracts() {
    let bin = env!("CARGO_BIN_EXE_oasis7-ci");
    let tmp = std::env::temp_dir().join(format!(
        "oasis7-ci-full-result-contracts-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));

    let repo = tmp.join("repo");
    write_file(&repo, ".github/workflows/ci.yml", "name: CI\n");
    write_file(&repo, ".github/workflows/ci-full.yml", "name: CI Full\n");
    write_file(
        &repo,
        "scripts/scope.json",
        r#"{
  "groups": ["baseline", "core_suite"],
  "workflow_governance_python_tests": ["scripts/tests/gov.test.py"],
  "python_control_contract_version": 1,
  "python_control_contracts": {
    "scripts/gate.py": {"group": "baseline", "tests": ["scripts/tests/gate.test.py"]}
  }
}"#,
    );
    write_file(&repo, "scripts/gate.py", "# gate\n");
    write_file(&repo, "scripts/tests/gov.test.py", "# gov test\n");
    write_file(&repo, "scripts/tests/gate.test.py", "# gate test\n");
    write_file(&repo, "scripts/engine/mod_a.py", "# engine a\n");
    write_file(&repo, "Cargo.lock", "version = 3\n");

    assert!(
        Command::new("git")
            .args(["init", "-q"])
            .current_dir(&repo)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("git")
            .args(["config", "user.email", "ci@example.invalid"])
            .current_dir(&repo)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("git")
            .args(["config", "user.name", "CI"])
            .current_dir(&repo)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("git")
            .args(["add", "."])
            .current_dir(&repo)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("git")
            .args(["commit", "-q", "-m", "base"])
            .current_dir(&repo)
            .status()
            .unwrap()
            .success()
    );
    let base_sha = String::from_utf8(
        Command::new("git")
            .args(["rev-parse", "HEAD"])
            .current_dir(&repo)
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap()
    .trim()
    .to_string();

    let def_policy = tmp.join("def_policy.json");
    fs::write(
        &def_policy,
        r#"{
  "schema_version": 1,
  "receipt_schema": "test.full-result/v1",
  "periodic_admission_schema": "test.periodic-admission/v1",
  "main_fast_admission_schema": "test.main-fast-admission/v1",
  "explicit_full_gate_job": "explicit-full-gate",
  "scope_config_path": "scripts/scope.json",
  "command_center_group": "cmd_center",
  "command_center_target_job": "baseline",
  "policy_files": [".github/workflows/ci.yml", "scripts/scope.json", "scripts/gate.py"],
  "custody_platform_file": "scripts/platform.py",
  "custody_compile_proof_file": "scripts/proof.sh",
  "allowed_governance_test_prefixes": ["scripts/"],
  "worker_build_contract_key": "scripts/worker_build.py",
  "custody_capture_contract_key": "scripts/capture.py",
  "custody_capture_files": ["scripts/capture.py"],
  "trailing_optional_files_before_tree": [],
  "trailing_optional_trees": ["scripts/engine"],
  "trailing_optional_files_after_tree": [".github/workflows/ci-full.yml"],
  "main_fast_cache_rotation_files": ["Cargo.lock"],
  "main_fast_cache_rotation_prefixes": [".cargo/"]
}"#,
    )
    .unwrap();

    let gate_policy = tmp.join("gate_policy.json");
    fs::write(
        &gate_policy,
        r#"{
  "schema_version": 1,
  "baseline_group": "baseline",
  "select_job": "select",
  "command_center_group": "cmd_center",
  "command_center_target_job": "baseline",
  "legacy_doc_checker_job": "doc-checker",
  "legacy_v1_v4_doc_checker_groups": [],
  "legacy_v3_v4_doc_checker_groups": [],
  "legacy_consolidation_tiers": {"1": [], "2": [], "3": [], "4": [], "5": []},
  "workspace_support_group": "ws_support",
  "workspace_support_legacy_job": "ws-support",
  "workspace_support_other_job": "ws-other",
  "workspace_support_other_partition": "other",
  "workspace_support_custody_partition": "custody",
  "custody_node_job": "custody-node",
  "direct_custody_jobs": ["custody-node"],
  "native_consolidated_groups": [],
  "native_consolidated_required_groups": [],
  "native_consolidated_target_job": "core-suite",
  "full_legacy_build_job": "legacy-build",
  "full_candidate_build_job": "cand-build",
  "full_trusted_build_job": "trusted-build",
  "full_trusted_regression_job": "full-regression",
  "full_candidate_regression_job": "cand-regression"
}"#,
    )
    .unwrap();

    // 1. definition-digest
    let dig_out = Command::new(bin)
        .args([
            "full-result",
            "definition-digest",
            "--repo-root",
            repo.to_str().unwrap(),
            "--revision",
            &base_sha,
            "--definition-policy",
            def_policy.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        dig_out.status.success(),
        "{}",
        String::from_utf8_lossy(&dig_out.stderr)
    );
    let digest = String::from_utf8(dig_out.stdout)
        .unwrap()
        .trim()
        .to_string();
    assert_eq!(digest.len(), 64);

    // 2. produce & verify-receipt
    let plan_path = tmp.join("plan.json");
    fs::write(
        &plan_path,
        format!(
            r#"{{
  "scope": "explicit-full",
  "execution_profile": "periodic-full",
  "check_inventory_version": 1,
  "source_sha": "{base_sha}",
  "tested_sha": "{base_sha}",
  "policy_sha": "{base_sha}",
  "groups": ["baseline", "core_suite"]
}}"#
        ),
    )
    .unwrap();
    let needs_path = tmp.join("needs.json");
    fs::write(
        &needs_path,
        r#"{
  "select": {"result": "success"},
  "baseline": {"result": "success"},
  "core-suite": {"result": "success"},
  "cand-build": {"result": "skipped"},
  "trusted-build": {"result": "success"},
  "full-regression": {"result": "success"},
  "cand-regression": {"result": "skipped"}
}"#,
    )
    .unwrap();
    let ctx_path = tmp.join("context.json");
    fs::write(
        &ctx_path,
        format!(
            r#"{{
  "repository": "acme/demo",
  "event_name": "schedule",
  "ref": "refs/heads/main",
  "workflow_sha": "{base_sha}",
  "workflow_ref": "acme/demo/.github/workflows/ci-full.yml@refs/heads/main",
  "source_sha": "{base_sha}",
  "run_id": 42,
  "run_attempt": 1
}}"#
        ),
    )
    .unwrap();
    let receipt_path = tmp.join("receipt.json");
    let prod_out = Command::new(bin)
        .args([
            "full-result",
            "produce",
            "--repo-root",
            repo.to_str().unwrap(),
            "--plan-file",
            plan_path.to_str().unwrap(),
            "--needs-file",
            needs_path.to_str().unwrap(),
            "--context-file",
            ctx_path.to_str().unwrap(),
            "--config",
            repo.join("scripts/scope.json").to_str().unwrap(),
            "--gate-policy",
            gate_policy.to_str().unwrap(),
            "--definition-policy",
            def_policy.to_str().unwrap(),
            "--output",
            receipt_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        prod_out.status.success(),
        "{}",
        String::from_utf8_lossy(&prod_out.stderr)
    );

    let run_path = tmp.join("run.json");
    fs::write(
        &run_path,
        format!(
            r#"{{
  "id": 42,
  "run_attempt": 1,
  "workflow_id": 777,
  "path": ".github/workflows/ci-full.yml",
  "head_branch": "main",
  "head_sha": "{base_sha}",
  "event": "schedule",
  "status": "completed",
  "conclusion": "success",
  "created_at": "2026-12-17T00:00:00Z",
  "updated_at": "2026-12-17T00:30:00Z"
}}"#
        ),
    )
    .unwrap();
    let jobs_path = tmp.join("jobs.json");
    fs::write(
        &jobs_path,
        r#"[{"name": "explicit-full-gate", "status": "completed", "conclusion": "success", "run_attempt": 1}]"#,
    )
    .unwrap();
    let wfs_path = tmp.join("workflows.json");
    fs::write(&wfs_path, r#"{".github/workflows/ci-full.yml": 777}"#).unwrap();

    let ver_out = Command::new(bin)
        .args([
            "full-result",
            "verify-receipt",
            "--repo-root",
            repo.to_str().unwrap(),
            "--receipt-file",
            receipt_path.to_str().unwrap(),
            "--run-file",
            run_path.to_str().unwrap(),
            "--jobs-file",
            jobs_path.to_str().unwrap(),
            "--workflows-file",
            wfs_path.to_str().unwrap(),
            "--config",
            repo.join("scripts/scope.json").to_str().unwrap(),
            "--gate-policy",
            gate_policy.to_str().unwrap(),
            "--definition-policy",
            def_policy.to_str().unwrap(),
            "--source",
            &base_sha,
            "--repository",
            "acme/demo",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        ver_out.status.success(),
        "{}",
        String::from_utf8_lossy(&ver_out.stderr)
    );

    // Tampered digest must fail verification
    let bad_ver = Command::new(bin)
        .args([
            "full-result",
            "verify-receipt",
            "--receipt-file",
            receipt_path.to_str().unwrap(),
            "--run-file",
            run_path.to_str().unwrap(),
            "--jobs-file",
            jobs_path.to_str().unwrap(),
            "--workflows-file",
            wfs_path.to_str().unwrap(),
            "--config",
            repo.join("scripts/scope.json").to_str().unwrap(),
            "--gate-policy",
            gate_policy.to_str().unwrap(),
            "--definition-policy",
            def_policy.to_str().unwrap(),
            "--source",
            &base_sha,
            "--repository",
            "acme/demo",
            "--digest",
            &"0".repeat(64),
        ])
        .output()
        .unwrap();
    assert!(!bad_ver.status.success());

    // 3. periodic-decision (same_sha_verified)
    let hist_path = tmp.join("history.json");
    let receipt_raw = fs::read_to_string(&receipt_path).unwrap();
    let run_raw = fs::read_to_string(&run_path).unwrap();
    fs::write(
        &hist_path,
        format!(
            r#"[{{"kind":"full","successful":true,"full_started_at":"2026-12-17T00:05:00Z","reserved_at":"2026-12-17T00:00:00Z","run":{run_raw},"receipt":{receipt_raw}}}]"#
        ),
    )
    .unwrap();
    let dec_out = Command::new(bin)
        .args([
            "full-result",
            "periodic-decision",
            "--history-file",
            hist_path.to_str().unwrap(),
            "--context-file",
            ctx_path.to_str().unwrap(),
            "--definition-policy",
            def_policy.to_str().unwrap(),
            "--now",
            "2026-12-17T05:00:00Z",
            "--digest",
            &digest,
            "--workflow-id",
            "777",
        ])
        .output()
        .unwrap();
    assert!(
        dec_out.status.success(),
        "{}",
        String::from_utf8_lossy(&dec_out.stderr)
    );
    let dec_json = parse_json_strict(&String::from_utf8_lossy(&dec_out.stdout)).unwrap();
    assert_eq!(
        dec_json
            .as_object()
            .unwrap()
            .get("run_full")
            .and_then(|v| v.as_bool()),
        Some(false)
    );
    assert_eq!(
        dec_json
            .as_object()
            .unwrap()
            .get("reason")
            .and_then(|v| v.as_str()),
        Some("same_sha_verified")
    );

    // 4. main-fast-rotation
    write_file(&repo, "Cargo.lock", "version = 4\n");
    write_file(&repo, "README.md", "docs\n");
    assert!(
        Command::new("git")
            .args(["add", "."])
            .current_dir(&repo)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("git")
            .args(["commit", "-q", "-m", "rotate lock"])
            .current_dir(&repo)
            .status()
            .unwrap()
            .success()
    );
    let head_sha = String::from_utf8(
        Command::new("git")
            .args(["rev-parse", "HEAD"])
            .current_dir(&repo)
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap()
    .trim()
    .to_string();
    let rot_out = Command::new(bin)
        .args([
            "full-result",
            "main-fast-rotation",
            "--repo-root",
            repo.to_str().unwrap(),
            "--base",
            &base_sha,
            "--head",
            &head_sha,
            "--definition-policy",
            def_policy.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(rot_out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&rot_out.stdout).trim(),
        r#"["Cargo.lock"]"#
    );

    // 5. periodic-health rejects stalled reserved run (_full_started_at: null) exceeding execution budget
    let health_input = tmp.join("health_reserved_overdue.json");
    fs::write(
        &health_input,
        r#"{
  "now": "2026-12-17T12:00:00Z",
  "runs": [
    {
      "id": 201,
      "head_branch": "main",
      "event": "schedule",
      "head_sha": "1111111111111111111111111111111111111111",
      "created_at": "2026-12-17T08:00:00Z",
      "updated_at": "2026-12-17T08:45:00Z",
      "_full_started_at": "2026-12-17T08:00:00Z",
      "_full_success": true,
      "status": "completed",
      "conclusion": "success"
    },
    {
      "id": 202,
      "head_branch": "main",
      "event": "schedule",
      "head_sha": "2222222222222222222222222222222222222222",
      "created_at": "2026-12-17T05:30:00Z",
      "updated_at": "2026-12-17T05:35:00Z",
      "_full_started_at": null,
      "_reserved_at": "2026-12-17T06:00:00Z",
      "status": "in_progress",
      "conclusion": null
    }
  ]
}"#,
    )
    .unwrap();
    let health_out = Command::new(bin)
        .args([
            "full-result",
            "periodic-health",
            "--input",
            health_input.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        !health_out.status.success(),
        "stalled reserved run must fail health"
    );
    let stderr_str = String::from_utf8_lossy(&health_out.stderr);
    assert!(
        stderr_str.contains("scheduled full exceeded its execution budget")
            && stderr_str.contains(""overdue_run_ids":[202]"),
        "unexpected health error: {stderr_str}"
    );

    let _ = fs::remove_dir_all(&tmp);
}
