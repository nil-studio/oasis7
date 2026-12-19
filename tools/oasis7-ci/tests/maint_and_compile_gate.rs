use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use oasis7_ci::json_lite::{JsonValue, parse_json_strict};

static TMP_COUNTER: AtomicUsize = AtomicUsize::new(0);

fn unique_temp_dir(label: &str) -> PathBuf {
    let id = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ci_maint_metrics_test_{}_{}_{}",
        label,
        std::process::id(),
        id
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn bin_path() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_oasis7-ci"))
}

fn run_cli(args: &[&str]) -> (i32, String, String) {
    let out = Command::new(bin_path())
        .args(args)
        .output()
        .expect("run oasis7-ci binary");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn sha40(ch: char) -> String {
    std::iter::repeat_n(ch, 40).collect()
}

fn sha64(ch: char) -> String {
    std::iter::repeat_n(ch, 64).collect()
}

fn formal_v3(d: char, s: char) -> String {
    format!("formal-workspace-v3-{}-{}", sha64(d), sha40(s))
}

fn formal_v2(d: char, s: char) -> String {
    format!(
        "formal-workspace-v2-ubuntu24-X64-1.88.0-nightly-2026-01-01-{}-{}",
        sha64(d),
        sha40(s)
    )
}

#[test]
fn plan_maintenance_retention_and_summary() {
    let dir = unique_temp_dir("retention");
    let input = dir.join("input.json");
    let k1 = formal_v3('a', '1');
    let k2 = formal_v3('a', '2');
    let k3 = formal_v3('a', '3');
    let doc = format!(
        r#"{{
  "mode": "retention",
  "render_summary": true,
  "run_started_at": "2026-05-02T12:00:00Z",
  "current_keys": ["{k3}"],
  "repository": "example-org/example-repo",
  "active_runs": [
    {{
      "id": 99,
      "status": "in_progress",
      "created_at": "2026-05-02T11:30:00Z",
      "head_sha": "{head}",
      "path": ".github/workflows/ci.yml",
      "repository": {{"full_name": "example-org/example-repo"}}
    }}
  ],
  "policy": {{
    "families": {{
      "formal": {{"max_bytes": 5000, "keep_generations": 2}}
    }},
    "dependency_platforms": {{
      "ci-dep-new": [["Linux", "x64"]]
    }},
    "retired_namespaces": {{
      "ci-dep-old": "ci-dep-new"
    }},
    "strict_env_match_namespaces": {{
      "ci-dep-old": "ci-dep-new"
    }}
  }},
  "entries": [
    {{
      "id": 1,
      "key": "{k1}",
      "ref": "refs/heads/main",
      "version": "v1",
      "created_at": "2026-05-01T10:00:00Z",
      "last_accessed_at": "2026-05-01T10:00:00Z",
      "size_in_bytes": 1000
    }},
    {{
      "id": 2,
      "key": "{k2}",
      "ref": "refs/heads/main",
      "version": "v1",
      "created_at": "2026-05-02T09:00:00Z",
      "last_accessed_at": "2026-05-02T09:00:00Z",
      "size_in_bytes": 1000
    }},
    {{
      "id": 3,
      "key": "{k3}",
      "ref": "refs/heads/main",
      "version": "v1",
      "created_at": "2026-05-02T11:45:00Z",
      "last_accessed_at": "2026-05-02T11:45:00Z",
      "size_in_bytes": 1000
    }},
    {{
      "id": 10,
      "key": "v0-rust-ci-dep-old-Linux-x64-11111111-aaaaaaaa",
      "ref": "refs/heads/main",
      "version": "dv1",
      "created_at": "2026-05-01T08:00:00Z",
      "last_accessed_at": "2026-05-01T08:00:00Z",
      "size_in_bytes": 500
    }},
    {{
      "id": 11,
      "key": "v0-rust-ci-dep-new-Linux-x64-11111111-bbbbbbbb",
      "ref": "refs/heads/main",
      "version": "dv1",
      "created_at": "2026-05-01T09:00:00Z",
      "last_accessed_at": "2026-05-01T09:00:00Z",
      "size_in_bytes": 500
    }},
    {{
      "id": 12,
      "key": "v0-rust-ci-dep-old-Linux-x64-22222222-cccccccc",
      "ref": "refs/heads/main",
      "version": "dv1",
      "created_at": "2026-05-01T08:30:00Z",
      "last_accessed_at": "2026-05-01T08:30:00Z",
      "size_in_bytes": 400
    }}
  ]
}}"#,
        head = sha40('f'),
    );
    fs::write(&input, doc).expect("write input");

    let (code, stdout, stderr) = run_cli(&[
        "workspace-cache",
        "plan-maintenance",
        "--input",
        input.to_str().unwrap(),
    ]);
    assert_eq!(code, 0, "stderr={stderr}");
    let parsed = parse_json_strict(&stdout).expect("parse output json");
    let obj = parsed.as_object().unwrap();
    let plan = obj["plan"].as_object().unwrap();
    assert_eq!(
        plan["protection_started_at"].as_str(),
        Some("2026-05-02T11:30:00Z")
    );
    let del_ids: Vec<i64> = plan["delete"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e.as_object().unwrap()["id"].as_int().unwrap())
        .collect();
    assert_eq!(del_ids, vec![10, 1]);
    let ret = plan["retired_namespaces"].as_object().unwrap();
    assert_eq!(
        ret["missing_replacements"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["ci-dep-new"]
    );
    let summary = obj["summary"].as_str().unwrap();
    assert!(summary.contains("## CI cache storage"));
    assert!(summary.contains("### Before inventory"));
    assert!(summary.contains("Activity protection starts at 2026-05-02T11:30:00Z"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn plan_maintenance_bootstrap_retired_schemas_and_ambiguous_group() {
    let dir = unique_temp_dir("bootstrap");
    let input = dir.join("input.json");
    let v2_old = formal_v2('b', '1');
    let v2_new = formal_v2('b', '2');
    let doc = format!(
        r#"{{
  "mode": "bootstrap",
  "render_summary": true,
  "run_started_at": "2026-05-03T00:00:00Z",
  "policy": {{
    "dependency_platforms": {{
      "legacy-dep-v1": [["Linux", "x64"]]
    }},
    "legacy_dependency_namespaces": ["legacy-dep-v1"]
  }},
  "entries": [
    {{
      "id": 1,
      "key": "{v2_old}",
      "ref": "refs/heads/main",
      "version": "v1",
      "created_at": "2026-05-01T00:00:00Z",
      "last_accessed_at": "2026-05-01T00:00:00Z",
      "size_in_bytes": 100
    }},
    {{
      "id": 2,
      "key": "{v2_new}",
      "ref": "refs/heads/main",
      "version": "v1",
      "created_at": "2026-05-02T00:00:00Z",
      "last_accessed_at": "2026-05-02T00:00:00Z",
      "size_in_bytes": 200
    }},
    {{
      "id": 3,
      "key": "v0-rust-legacy-dep-v1-Linux-x64-12345678-aaaaaaaa",
      "ref": "refs/heads/main",
      "version": "dv1",
      "created_at": "2026-05-01T01:00:00Z",
      "last_accessed_at": "2026-05-01T01:00:00Z",
      "size_in_bytes": 300
    }},
    {{
      "id": 4,
      "key": "v0-rust-legacy-dep-v1-Linux-x64-12345678-bbbbbbbb",
      "ref": "refs/heads/main",
      "version": "dv1",
      "created_at": "2026-05-01T01:00:00Z",
      "last_accessed_at": "2026-05-01T01:00:00Z",
      "size_in_bytes": 300
    }}
  ]
}}"#
    );
    fs::write(&input, doc).expect("write input");
    let (code, stdout, stderr) = run_cli(&[
        "workspace-cache",
        "plan-maintenance",
        "--input",
        input.to_str().unwrap(),
    ]);
    assert_eq!(code, 0, "stderr={stderr}");
    let parsed = parse_json_strict(&stdout).unwrap();
    let plan = parsed.as_object().unwrap()["plan"].as_object().unwrap();
    let del_ids: Vec<i64> = plan["delete"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e.as_object().unwrap()["id"].as_int().unwrap())
        .collect();
    assert_eq!(del_ids, vec![1]);
    let deps = plan["dependencies"].as_object().unwrap();
    assert_eq!(deps["blocked_groups"].as_array().unwrap().len(), 1);
    assert_eq!(
        deps["blocked_groups"].as_array().unwrap()[0].as_object().unwrap()["reason"].as_str(),
        Some("ambiguous generation timestamps")
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn plan_maintenance_recovery_lineage_dormant_and_image_pre_eviction() {
    let dir = unique_temp_dir("recovery");
    let input = dir.join("input.json");
    let sha_a = sha40('a');
    let sha_b = sha40('b');
    let ws_old = format!("formal-workspace-v3-{}-{}", sha64('1'), sha_a);
    let ws_new = format!("formal-workspace-v3-{}-{}", sha64('2'), sha_b);
    let old_img_ns = format!("ci-img-{}", sha64('c'));
    let new_img_ns = format!("ci-img-{}", sha64('d'));
    let doc = format!(
        r#"{{
  "mode": "recovery",
  "render_summary": true,
  "run_started_at": "2026-05-05T12:00:00Z",
  "repository_limit_bytes": 10000,
  "verified_head_sha": "{sha_b}",
  "ancestry_pairs": [["{sha_a}", "{sha_b}"]],
  "policy": {{
    "families": {{
      "formal": {{"max_bytes": 3000, "keep_generations": 2}}
    }},
    "dependency_platforms": {{
      "dep-shared": [["Linux", "x64"]],
      "{new_img_ns}": [["Linux", "x64"]]
    }},
    "retired_namespaces": {{
      "{old_img_ns}": "{new_img_ns}"
    }},
    "dependency_rotation_headroom_bytes": 5000,
    "retired_image_pre_eviction_headroom_bytes": 6000,
    "dormant_dependency_env_grace_seconds": 3600
  }},
  "entries": [
    {{
      "id": 1,
      "key": "{ws_old}",
      "ref": "refs/heads/main",
      "version": "v1",
      "created_at": "2026-05-01T00:00:00Z",
      "last_accessed_at": "2026-05-01T00:00:00Z",
      "size_in_bytes": 2500
    }},
    {{
      "id": 2,
      "key": "{ws_new}",
      "ref": "refs/heads/main",
      "version": "v1",
      "created_at": "2026-05-02T00:00:00Z",
      "last_accessed_at": "2026-05-02T00:00:00Z",
      "size_in_bytes": 2500
    }},
    {{
      "id": 3,
      "key": "v0-rust-dep-shared-Linux-x64-11111111-aaaaaaaa",
      "ref": "refs/heads/main",
      "version": "dv1",
      "created_at": "2026-05-01T00:00:00Z",
      "last_accessed_at": "2026-05-01T00:00:00Z",
      "size_in_bytes": 1500
    }},
    {{
      "id": 4,
      "key": "v0-rust-dep-shared-Linux-x64-22222222-bbbbbbbb",
      "ref": "refs/heads/main",
      "version": "dv1",
      "created_at": "2026-05-02T00:00:00Z",
      "last_accessed_at": "2026-05-02T00:00:00Z",
      "size_in_bytes": 1500
    }},
    {{
      "id": 5,
      "key": "v0-rust-{old_img_ns}-Linux-x64-33333333-cccccccc",
      "ref": "refs/heads/main",
      "version": "dv1",
      "created_at": "2026-05-01T00:00:00Z",
      "last_accessed_at": "2026-05-01T00:00:00Z",
      "size_in_bytes": 2000
    }}
  ]
}}"#
    );
    fs::write(&input, doc).expect("write input");
    let (code, stdout, stderr) = run_cli(&[
        "workspace-cache",
        "plan-maintenance",
        "--input",
        input.to_str().unwrap(),
    ]);
    assert_eq!(code, 0, "stderr={stderr}");
    let parsed = parse_json_strict(&stdout).unwrap();
    let plan = parsed.as_object().unwrap()["plan"].as_object().unwrap();
    let ws = plan["workspace_recovery"].as_object().unwrap();
    assert_eq!(ws["source_lineage"].as_array().unwrap().len(), 1);
    let deps = plan["dependencies"].as_object().unwrap();
    assert_eq!(deps["environment_lineage"].as_array().unwrap().len(), 1);
    let ret = plan["retired_namespaces"].as_object().unwrap();
    assert_eq!(
        ret["pre_evicted_ids"]
            .as_array()
            .unwrap()
            .iter()
            .map(JsonValue::as_int)
            .collect::<Vec<_>>(),
        vec![Some(5)]
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn compile_metrics_gate_v2_pass_fail_skip_and_outputs() {
    let dir = unique_temp_dir("cmg_v2");
    let comp_pass = dir.join("pass.json");
    let json_out = dir.join("out.json");
    let summary_out = dir.join("summary.md");
    let oid_cur = sha40('a');
    let oid_base = sha40('b');

    let pass_doc = format!(
        r#"{{
  "schema_version": 2,
  "current_commit_oid": "{oid_cur}",
  "baseline_commit_oid": "{oid_base}",
  "baseline_ref": "{oid_base}",
  "measurement_identity": {{
    "package": "demo-app",
    "binary": null,
    "check_only": true,
    "no_default_features": false,
    "warm_check_enabled": true
  }},
  "current": {{
    "schema_version": 2,
    "commit_oid": "{oid_cur}",
    "package": "demo-app",
    "binary": null,
    "check_only": true,
    "no_default_features": false,
    "warm_check_enabled": true,
    "package_count": 100,
    "cargo_check_seconds": 10.5,
    "cargo_build_release_seconds": null,
    "release_binary_bytes": null,
    "cargo_check_warm_seconds": 1.0,
    "wasmtime_present": false,
    "wasm_executor_present": false
  }},
  "baseline": {{
    "schema_version": 2,
    "commit_oid": "{oid_base}",
    "package": "demo-app",
    "binary": null,
    "check_only": true,
    "no_default_features": false,
    "warm_check_enabled": true,
    "package_count": 100,
    "cargo_check_seconds": 10.0,
    "cargo_build_release_seconds": null,
    "release_binary_bytes": null,
    "cargo_check_warm_seconds": 1.0,
    "wasmtime_present": false,
    "wasm_executor_present": false
  }},
  "metric_rows": [
    {{"metric": "package_count", "baseline": 100, "current": 100, "delta": 0, "percent": 0.0}},
    {{"metric": "cargo_check_seconds", "baseline": 10.0, "current": 10.5, "delta": 0.5, "percent": 5.0}},
    {{"metric": "cargo_check_warm_seconds", "baseline": 1.0, "current": 1.0, "delta": 0.0, "percent": 0.0}}
  ]
}}"#
    );
    fs::write(&comp_pass, &pass_doc).unwrap();

    let (code, stdout, _) = run_cli(&[
        "compile-metrics-gate",
        "--comparison",
        comp_pass.to_str().unwrap(),
        "--skip-git-check",
        "--require-wasmtime-absent",
        "--max-package-count-regression-pct",
        "0",
        "--max-cargo-check-regression-pct",
        "10",
        "--max-cargo-check-warm-regression-pct",
        "5",
        "--json-out",
        json_out.to_str().unwrap(),
        "--summary-out",
        summary_out.to_str().unwrap(),
    ]);
    assert_eq!(code, 0, "stdout={stdout}");
    assert!(stdout.contains("gate: PASS:"));
    assert!(fs::read_to_string(&json_out).unwrap().contains("\"status\": \"PASS\""));
    assert!(fs::read_to_string(&summary_out).unwrap().contains("## Compile metrics gate"));

    // Exceed threshold
    let (code_fail, stdout_fail, _) = run_cli(&[
        "compile-metrics-gate",
        "--comparison",
        comp_pass.to_str().unwrap(),
        "--skip-git-check",
        "--max-cargo-check-regression-pct",
        "2",
    ]);
    assert_eq!(code_fail, 1);
    assert!(stdout_fail.contains("cold cargo check time regressed by +5.00% (threshold +2.00%)"));

    // Skip with no baseline
    let comp_skip = dir.join("skip.json");
    let skip_doc = format!(
        r#"{{
  "schema_version": 2,
  "current_commit_oid": "{oid_cur}",
  "baseline_commit_oid": null,
  "baseline_ref": null,
  "measurement_identity": {{
    "package": "demo-app",
    "binary": null,
    "check_only": true,
    "no_default_features": false,
    "warm_check_enabled": true
  }},
  "current": {{
    "schema_version": 2,
    "commit_oid": "{oid_cur}",
    "package": "demo-app",
    "binary": null,
    "check_only": true,
    "no_default_features": false,
    "warm_check_enabled": true,
    "package_count": 100,
    "cargo_check_seconds": 10.5,
    "cargo_build_release_seconds": null,
    "release_binary_bytes": null,
    "cargo_check_warm_seconds": 1.0,
    "wasmtime_present": false,
    "wasm_executor_present": false
  }},
  "baseline": null
}}"#
    );
    fs::write(&comp_skip, skip_doc).unwrap();
    let (code_skip, stdout_skip, _) = run_cli(&[
        "compile-metrics-gate",
        "--comparison",
        comp_skip.to_str().unwrap(),
        "--skip-git-check",
        "--max-cargo-check-warm-regression-pct",
        "5",
    ]);
    assert_eq!(code_skip, 0);
    assert!(stdout_skip.contains("gate: SKIP: no baseline metrics available; warm cargo check threshold +5.00% not evaluated"));

    // Reject negative threshold
    let (code_bad, _, stderr_bad) = run_cli(&[
        "compile-metrics-gate",
        "--comparison",
        comp_pass.to_str().unwrap(),
        "--skip-git-check",
        "--max-cargo-check-regression-pct",
        "-1",
    ]);
    assert_eq!(code_bad, 2);
    assert!(stderr_bad.contains("must be finite and non-negative"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn compile_metrics_gate_validates_real_git_repo_and_rejects_bad_rows() {
    let dir = unique_temp_dir("cmg_git");
    assert!(Command::new("git").args(["init", "-q"]).current_dir(&dir).status().unwrap().success());
    assert!(
        Command::new("git")
            .args(["config", "user.email", "ci@example.com"])
            .current_dir(&dir)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("git")
            .args(["config", "user.name", "CI"])
            .current_dir(&dir)
            .status()
            .unwrap()
            .success()
    );
    fs::write(dir.join("a.txt"), "one\n").unwrap();
    assert!(Command::new("git").args(["add", "a.txt"]).current_dir(&dir).status().unwrap().success());
    assert!(Command::new("git").args(["commit", "-q", "-m", "base"]).current_dir(&dir).status().unwrap().success());
    let base_oid = String::from_utf8(
        Command::new("git").args(["rev-parse", "HEAD"]).current_dir(&dir).output().unwrap().stdout
    ).unwrap().trim().to_string();

    fs::write(dir.join("a.txt"), "two\n").unwrap();
    assert!(Command::new("git").args(["add", "a.txt"]).current_dir(&dir).status().unwrap().success());
    assert!(Command::new("git").args(["commit", "-q", "-m", "cur"]).current_dir(&dir).status().unwrap().success());
    let cur_oid = String::from_utf8(
        Command::new("git").args(["rev-parse", "HEAD"]).current_dir(&dir).output().unwrap().stdout
    ).unwrap().trim().to_string();

    let comp = dir.join("legacy.json");
    let doc = format!(
        r#"{{
  "current_commit_oid": "{cur_oid}",
  "baseline_commit_oid": "{base_oid}",
  "baseline_ref": "{base_oid}",
  "measurement_identity": {{
    "package": "demo-app",
    "binary": "demo-bin",
    "check_only": false,
    "no_default_features": true
  }},
  "current": {{
    "commit_oid": "{cur_oid}",
    "package": "demo-app",
    "binary": "demo-bin",
    "check_only": false,
    "no_default_features": true
  }},
  "baseline": {{
    "commit_oid": "{base_oid}",
    "package": "demo-app",
    "binary": "demo-bin",
    "check_only": false,
    "no_default_features": true
  }},
  "metric_rows": [
    {{"metric": "package_count", "baseline": 10, "current": 10, "delta": 0, "percent": 0.0}},
    {{"metric": "package_count", "baseline": 10, "current": 10, "delta": 0, "percent": 0.0}}
  ]
}}"#
    );
    fs::write(&comp, doc).unwrap();
    let (code, stdout, _) = run_cli(&[
        "compile-metrics-gate",
        "--comparison",
        comp.to_str().unwrap(),
        "--repo-root",
        dir.to_str().unwrap(),
    ]);
    assert_eq!(code, 1);
    assert!(stdout.contains("duplicate metric row for package_count"));

    let _ = fs::remove_dir_all(&dir);
}
