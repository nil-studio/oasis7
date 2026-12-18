use std::fs;
use std::process::Command;

fn synthetic_gate_policy() -> &'static str {
    r#"{
  "schema_version": 1,
  "baseline_group": "baseline",
  "select_job": "select",
  "command_center_group": "ui_panel",
  "command_center_target_job": "baseline",
  "legacy_doc_checker_job": "doc-contracts",
  "legacy_v1_v4_doc_checker_groups": ["metrics_group"],
  "legacy_v3_v4_doc_checker_groups": ["pkg_contracts"],
  "legacy_consolidation_tiers": {
    "1": ["metrics_group"],
    "2": ["metrics_group", "core_domain"],
    "3": ["metrics_group", "core_domain", "pkg_contracts"],
    "4": ["metrics_group", "core_domain", "pkg_contracts"],
    "5": ["metrics_group", "core_domain", "pkg_contracts", "ui_panel"]
  },
  "workspace_support_group": "support_group",
  "workspace_support_legacy_job": "support-group",
  "workspace_support_other_job": "support-other",
  "workspace_support_other_partition": "other",
  "workspace_support_custody_partition": "vault",
  "custody_node_job": "vault-main",
  "direct_custody_jobs": ["vault-a", "vault-main"],
  "native_consolidated_groups": ["core_domain"],
  "native_consolidated_required_groups": ["primary_suite", "base_suite"],
  "native_consolidated_target_job": "primary-suite",
  "full_legacy_build_job": "suite-test-build",
  "full_candidate_build_job": "suite-test-build-candidate",
  "full_trusted_build_job": "suite-test-build-trusted",
  "full_trusted_regression_job": "full-regression",
  "full_candidate_regression_job": "candidate-full-regression"
}"#
}

fn synthetic_scope_config() -> &'static str {
    r#"{
  "groups": ["baseline", "base_suite", "primary_suite", "core_domain", "support_group", "ui_panel", "metrics_group", "pkg_contracts"],
  "group_jobs": {
    "ui_panel": "baseline",
    "metrics_group": "baseline",
    "pkg_contracts": "baseline",
    "core_domain": "primary-suite"
  },
  "contract_job_consolidation_version": 6,
  "command_center_offline_version": 1,
  "workspace_support_direct_gate_version": 3,
  "native_domain_consolidation_version": 1
}"#
}

#[test]
fn verify_gate_validates_required_and_full_gates_and_rejects_failures() {
    let bin = env!("CARGO_BIN_EXE_oasis7-ci");
    let tmp = std::env::temp_dir().join(format!(
        "oasis7-ci-verify-gate-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&tmp).unwrap();
    let cfg_p = tmp.join("scope.json");
    let gp_p = tmp.join("gate_policy.json");
    fs::write(&cfg_p, synthetic_scope_config()).unwrap();
    fs::write(&gp_p, synthetic_gate_policy()).unwrap();

    let plan = r#"{"scope":"targeted","groups":["baseline","base_suite","primary_suite"],"contract_job_consolidation_version":6,"command_center_offline_version":1,"workspace_support_direct_gate_version":3,"native_domain_consolidation_version":1}"#;
    let needs_ok = r#"{"select":{"result":"success"},"baseline":{"result":"success"},"base-suite":{"result":"success"},"primary-suite":{"result":"success"},"support-other":{"result":"skipped"},"core-domain":{"result":"skipped"},"support-group":{"result":"skipped"}}"#;

    let ok_out = Command::new(bin)
        .args([
            "verify-gate",
            "--plan",
            plan,
            "--needs",
            needs_ok,
            "--config",
            cfg_p.to_str().unwrap(),
            "--gate-policy",
            gp_p.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        ok_out.status.success(),
        "expected pass: {}",
        String::from_utf8_lossy(&ok_out.stdout)
    );

    let needs_bad = r#"{"select":{"result":"success"},"baseline":{"result":"success"},"base-suite":{"result":"success"},"primary-suite":{"result":"skipped"},"support-other":{"result":"skipped"}}"#;
    let bad_out = Command::new(bin)
        .args([
            "verify-gate",
            "--plan",
            plan,
            "--needs",
            needs_bad,
            "--config",
            cfg_p.to_str().unwrap(),
            "--gate-policy",
            gp_p.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        !bad_out.status.success(),
        "expected skipped required job to fail"
    );

    let _ = fs::remove_dir_all(&tmp);
}
