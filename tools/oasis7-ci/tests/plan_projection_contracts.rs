//! Integration contracts for `oasis7-ci plan` downstream scheduling projection (`selection.json`
//! and `selection-outputs.txt`) using 100% synthetic domain-neutral package names (`R1`).

use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use oasis7_ci::json_lite::parse_json_strict;
use oasis7_ci::plan_projection::{
    build_selection_projection, compute_artifact_partitions, supports_universal_v2,
};
use oasis7_ci::plan_schema::parse_plan_request;
use oasis7_ci::planner_cache_dedup::execute_plan;
use oasis7_ci::run_cli;

fn unique_temp_dir(prefix: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("{prefix}-{}-{nanos}", std::process::id()));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

const SYNTHETIC_PROJECTION_TOML: &str = r#"
schema_version = 1
sample_id = "proj-targeted-compact"
profile = "pr-fast"
changed_files = ["modules/alpha_core/src/lib.rs"]
policy_violations = []
test_policy_changed = false

[phase3b_flags]
enable_inline_container_cache = true
enable_rust_planner = true
enable_evidence_compile_dedup = true

[routing]
baseline_groups = ["baseline"]
rust_selected_groups = ["rust_baseline"]
docs_globs = ["doc/**/*.md", "*.md"]
docs_groups = ["baseline", "docs"]
global_full_trigger_globs = ["Cargo.toml", "Cargo.lock", "rust-toolchain.toml"]
all_full_groups = ["baseline", "rust_baseline", "oasis7_required", "workspace_support", "fleet_health", "formal_process", "command_center", "distfs"]
enforce_ring_hierarchy = true

[[packages]]
name = "alpha_core"
path_prefix = "modules/alpha_core"
ring = "L1"
deps = []
ordinary_package = true
groups = ["oasis7_required", "formal_process"]
required_wasm = false

[[packages]]
name = "beta_engine"
path_prefix = "modules/beta_engine"
ring = "L2"
deps = ["alpha_core"]
ordinary_package = true
groups = ["oasis7_required", "distfs"]
host_docker_wasm_fixtures = ["builtin_test_modules", "preview_wasm_bundle"]

[[packages]]
name = "gamma_support"
path_prefix = "modules/gamma_support"
ring = "L2"
deps = []
ordinary_package = false
groups = ["workspace_support", "fleet_health"]
support_profile = "gamma_support"
support_requires_host = false
required_wasm = true

[[packages]]
name = "delta_heavy"
path_prefix = "modules/delta_heavy"
ring = "L3"
deps = []
ordinary_package = true
groups = ["oasis7_required"]

[projection]
base_sha = "1111111111111111111111111111111111111111"
source_sha = "2222222222222222222222222222222222222222"
tested_sha = "3333333333333333333333333333333333333333"
policy_sha = "1111111111111111111111111111111111111111"
configured_groups = ["baseline", "rust_baseline", "oasis7_required", "formal_process", "workspace_support", "fleet_health", "command_center", "distfs"]
policy_stays_in_required_tier = true
ordinary_required_tier_lock_version = 1
ordinary_artifact_partition_version = 2
ordinary_artifact_delivery_version = 2
ordinary_dynamic_partition_version = 1
ordinary_controls_in_rust_baseline_version = 1
ordinary_universal_sharding_version = 1
ordinary_main_fast_cache_writer_version = 1
contract_job_consolidation_version = 6
command_center_offline_version = 1
native_domain_consolidation_version = 1
workspace_support_profile_version = 1
workspace_support_partition_version = 1
workspace_support_direct_gate_version = 3
fleet_health_subcontracts_version = 1
python_control_contract_version = 1
formal_full_profiles_only_version = 1
full_fast_test_inventory_version = 1
ordinary_case_prefix_contract_version = 1
architecture_build_policy = "ordinary-targets"
architecture_build_policy_version = 2
builtin_wasm_fixture_name = "builtin_test_modules"
preview_wasm_fixture_name = "preview_wasm_bundle"
signer_image_profile_sets = [["gamma_support"]]

[projection.group_resources]
baseline = ["markdown", "python"]
rust_baseline = ["rust_toolchain", "system_deps"]
oasis7_required = ["rust_toolchain", "system_deps"]
distfs = ["postgres_17", "rust_toolchain"]
workspace_support = ["rust_toolchain"]
fleet_health = ["python"]
formal_process = ["rust_toolchain", "system_deps"]
command_center = ["node_22", "rust_toolchain"]

[[projection.package_meta]]
name = "beta_engine"
logical_harness_alias = "engine-lib-tests"
universal_v2_anchor = true
compact_non_runtime_excluded = false

[[projection.package_meta]]
name = "delta_heavy"
universal_v2_anchor = false
compact_non_runtime_excluded = true

[[projection.package_meta]]
name = "gamma_support"
support_partition = "other"
support_extra_features = ["extra_a"]
support_wasm_compile_feature_sets = [["feat_one"], ["feat_one", "feat_two"]]

[projection.harness_costs]
version = 1
fallback_ms = 15000
compact_budget_ms = 60000

[[projection.harness_costs.harnesses]]
package = "alpha_core"
target_kind = "lib"
target_name = "alpha_core"
variant = "required"
mode = "batch"
selector = ""
elapsed_ms = 12000

[[projection.harness_costs.harnesses]]
package = "beta_engine"
target_kind = "lib"
target_name = "beta_engine"
variant = "required"
mode = "batch"
selector = ""
elapsed_ms = 95000

[[projection.harness_costs.harnesses]]
package = "delta_heavy"
target_kind = "test"
target_name = "heavy_suite"
variant = "required"
mode = "batch"
selector = ""
elapsed_ms = 80000

[projection.fleet_health]
group_name = "fleet_health"
all_checks = ["fleet_script", "hosted_access", "macos_signer", "host_cleanup"]
all_oses = ["ubuntu-24.04", "windows-2022", "macos-15"]
windows_rollout_group = "windows_rollout"
windows_rollout_os = "windows-2022"

[projection.fleet_health.check_oses]
fleet_script = ["ubuntu-24.04", "windows-2022", "macos-15"]
hosted_access = ["ubuntu-24.04", "windows-2022", "macos-15"]
macos_signer = ["macos-15"]
host_cleanup = ["ubuntu-24.04", "macos-15"]

[projection.fleet_health.package_checks]
macos_signer = ["gamma_support"]

[projection.formal]
group_name = "formal_process"
all_suites = ["healthy-set", "lifecycle-cli", "runtime-protocol", "storage-recovery", "world-history"]
deferred_ordinary_cases_json = "{\"engine-lib-tests\":[\"slow_case_a\"]}"
full_fast_targets_json = "[{\"package\":\"alpha_core\",\"target_kind\":\"lib\",\"target_name\":\"alpha_core\"}]"

[projection.formal.suite_shards]
runtime-protocol = ["runtime-protocol", "world-history"]

[[projection.python_control_contracts]]
path = "scripts/example-control.py"
group = "baseline"
tests = ["scripts/tests/example-control.test.py"]

[projection.postgres_contract]
version = 1
group = "distfs"
runner = "scripts/ci-postgres.py"
server_version_num = 170004
module = "modules/beta_engine/src/pg_store.rs"
source = "modules/beta_engine/src/pg_store/tests.rs"
case = "pg_store::tests::roundtrip"
target_package = "beta_engine"
target_kind = "lib"
target_name = "beta_engine"
required = true
proof_refs = ["1111111111111111111111111111111111111111", "3333333333333333333333333333333333333333"]
"#;

#[test]
fn targeted_fast_plan_emits_compact_partitions_and_defers_formal_suites() {
    let req = parse_plan_request(SYNTHETIC_PROJECTION_TOML).expect("parse projection request");
    let res = execute_plan(&req, None).expect("execute plan");
    assert_eq!(res.scope, "targeted");
    assert!(!res.selected_groups.contains(&"formal_process".to_string()));

    let proj = build_selection_projection(&req, &res).expect("build projection");
    assert_eq!(proj.scope, "targeted");
    assert_eq!(proj.ordinary_partitions, vec!["native-0", "native-1"]);
    assert!(proj.formal_suites.is_empty());
    assert!(proj.formal_shards.is_empty());
    assert!(proj.run_rust_architecture);
    assert!(!proj.command_center_package);

    assert!(
        proj.selection_json
            .contains("\"ordinary_dynamic_partition_version\":1")
    );
    assert!(
        proj.selection_json
            .contains("\"ordinary_artifact_partition_version\":2")
    );
    assert!(
        proj.selection_json
            .contains("\"ordinary_partitions\":[\"native-0\",\"native-1\"]")
    );
    assert!(
        proj.selection_json
            .contains("\"logical_harness_aliases\":{\"beta_engine\":\"engine-lib-tests\"}")
    );
    assert!(
        !proj
            .selection_json
            .contains("\"build_policy\":\"ordinary-targets\""),
        "extra group distfs selected via beta_engine must withhold ordinary-targets v2"
    );
    let non_anchor_toml = SYNTHETIC_PROJECTION_TOML.replace(
        "changed_files = [\"modules/alpha_core/src/lib.rs\"]",
        "changed_files = [\"modules/delta_heavy/src/lib.rs\"]",
    );
    let req_na = parse_plan_request(&non_anchor_toml).expect("parse non-anchor ordinary");
    let res_na = execute_plan(&req_na, None).expect("exec non-anchor ordinary");
    let proj_na = build_selection_projection(&req_na, &res_na).expect("proj non-anchor ordinary");
    assert_eq!(proj_na.ordinary_partitions, Vec::<String>::new());
    assert!(
        proj_na
            .github_outputs_txt
            .contains("ordinary_partitions=[\"all\"]\n")
    );

    let pure_ord_toml = non_anchor_toml.replace(
        "name = \"delta_heavy\"\nuniversal_v2_anchor = false",
        "name = \"delta_heavy\"\nuniversal_v2_anchor = true",
    );
    let req_ord = parse_plan_request(&pure_ord_toml).expect("parse pure ordinary");
    let res_ord = execute_plan(&req_ord, None).expect("exec pure ordinary");
    let proj_ord = build_selection_projection(&req_ord, &res_ord).expect("proj pure ordinary");
    assert!(
        proj_ord
            .selection_json
            .contains("\"build_policy\":\"ordinary-targets\"")
    );
    assert!(
        proj.selection_json
            .contains("\"formal_full_profiles_only_version\":1")
    );

    assert!(proj.github_outputs_txt.contains("run_baseline=true\n"));
    assert!(
        proj.github_outputs_txt
            .contains("run_oasis7_required=true\n")
    );
    assert!(
        proj.github_outputs_txt
            .contains("run_formal_process=false\n")
    );
    assert!(
        proj.github_outputs_txt
            .contains("run_rust_architecture=true\n")
    );
    assert!(
        proj.github_outputs_txt
            .contains("ordinary_partitions=[\"native-0\",\"native-1\"]\n")
    );
}

#[test]
fn single_package_targeted_policy_keeps_one_ordinary_owner() {
    let source = SYNTHETIC_PROJECTION_TOML
        .replace(
            "changed_files = [\"modules/alpha_core/src/lib.rs\"]",
            "changed_files = [\"modules/delta_heavy/src/tests.rs\"]",
        )
        .replace("test_policy_changed = false", "test_policy_changed = true");
    let req = parse_plan_request(&source).expect("parse targeted test-policy change");
    let res = execute_plan(&req, None).expect("execute targeted test-policy plan");
    let projection = build_selection_projection(&req, &res).expect("project ordinary owner");
    let json = parse_json_strict(&projection.selection_json).expect("parse selection JSON");
    let plan = json.as_object().unwrap();
    let contract = plan["ordinary_execution_contract"].as_object().unwrap();

    assert_eq!(projection.scope, "targeted");
    assert!(
        projection
            .groups
            .iter()
            .any(|group| group == "oasis7_required")
    );
    assert_eq!(plan["test_policy_changed"].as_bool(), Some(true));
    assert_eq!(
        plan["ordinary_required_tier_lock_version"].as_int(),
        Some(1)
    );
    assert!(!plan.contains_key("ordinary_artifact_partition_version"));
    assert!(!plan.contains_key("ordinary_artifact_delivery_version"));
    assert!(!plan.contains_key("ordinary_clippy_group"));
    assert_eq!(contract["mode"].as_str(), Some("artifact-v1"));
    assert_eq!(
        contract["selected_packages"].to_compact_json(),
        r#"["delta_heavy"]"#
    );
    assert_eq!(contract["partitions"].to_compact_json(), r#"["all"]"#);
    assert_eq!(
        contract["artifact_partitions"].to_compact_json(),
        r#"["all"]"#
    );
    assert!(
        projection
            .github_outputs_txt
            .lines()
            .any(|line| line == r#"ordinary_partitions=["all"]"#)
    );
}

#[test]
fn policy_change_cli_keeps_selection_and_runner_partitions_in_sync() {
    let dir = unique_temp_dir("oasis7-ci-policy-cli");
    let input = dir.join("request.toml");
    let selection = dir.join("selection.json");
    // One non-anchor must stay on the single v1 owner. A single v2 anchor or
    // its full reverse-dependency selection must still use the v2 runners.
    for (package, selected, mode, partitions) in [
        (
            "delta_heavy",
            r#"["delta_heavy"]"#,
            "artifact-v1",
            r#"["all"]"#,
        ),
        (
            "beta_engine",
            r#"["beta_engine"]"#,
            "artifact-v2",
            r#"["native-0","native-1"]"#,
        ),
        (
            "alpha_core",
            r#"["alpha_core","beta_engine"]"#,
            "artifact-v2",
            r#"["native-0","native-1"]"#,
        ),
    ] {
        let outputs = dir.join(format!("{package}.txt"));
        let request = SYNTHETIC_PROJECTION_TOML
            .replace(
                "modules/alpha_core/src/lib.rs",
                &format!("modules/{package}/src/tests.rs"),
            )
            .replace("test_policy_changed = false", "test_policy_changed = true");
        fs::write(&input, request).unwrap();
        let result = std::process::Command::new(env!("CARGO_BIN_EXE_oasis7-ci"))
            .args(["plan", "--input"])
            .arg(&input)
            .arg("--output-selection")
            .arg(&selection)
            .arg("--github-output")
            .arg(&outputs)
            .arg("--json")
            .output()
            .unwrap();
        assert!(result.status.success(), "{package}: {result:?}");
        let json = parse_json_strict(&fs::read_to_string(&selection).unwrap()).unwrap();
        let plan = json.as_object().unwrap();
        let contract = plan["ordinary_execution_contract"].as_object().unwrap();
        assert_eq!(plan["test_policy_changed"].as_bool(), Some(true));
        assert_eq!(
            plan["ordinary_required_tier_lock_version"].as_int(),
            Some(1)
        );
        assert_eq!(plan["oasis7_required_packages"].to_compact_json(), selected);
        assert_eq!(contract["selected_packages"].to_compact_json(), selected);
        assert_eq!(contract["mode"].as_str(), Some(mode));
        assert_eq!(contract["partitions"].to_compact_json(), partitions);
        let github = fs::read_to_string(&outputs).unwrap();
        assert_eq!(
            github
                .lines()
                .filter_map(|line| line.strip_prefix("ordinary_partitions="))
                .collect::<Vec<_>>(),
            [partitions]
        );
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn periodic_full_projection_expands_all_groups_formal_shards_and_support_contracts() {
    let full_toml = SYNTHETIC_PROJECTION_TOML
        .replace("profile = \"pr-fast\"", "profile = \"periodic-full\"")
        .replace(
            "changed_files = [\"modules/alpha_core/src/lib.rs\"]",
            "changed_files = []",
        );
    let req = parse_plan_request(&full_toml).expect("parse periodic-full");
    let res = execute_plan(&req, None).expect("execute periodic-full");
    let proj = build_selection_projection(&req, &res).expect("build periodic-full projection");

    assert_eq!(proj.scope, "explicit-full");
    assert_eq!(
        proj.ordinary_partitions,
        vec!["native-0", "native-1", "native-2", "native-3"]
    );
    assert!(
        proj.selection_json
            .contains("\"ordinary_artifact_partition_version\":2")
    );
    assert!(
        proj.selection_json
            .contains("\"ordinary_artifact_delivery_version\":2")
    );
    assert_eq!(proj.formal_suites.len(), 5);
    assert_eq!(proj.formal_shards.len(), 5);
    assert_eq!(proj.workspace_support_partitions, vec!["other"]);
    assert!(!proj.workspace_support_host);
    assert!(proj.command_center_package);
    assert!(proj.selection_json.contains("\"scope\":\"explicit-full\""));
    assert!(
        proj.selection_json
            .contains("\"workspace_support_direct_gate_version\":3")
    );
    assert!(
        proj.selection_json
            .contains("\"full_fast_test_inventory_version\":1")
    );
    assert!(
        proj.selection_json
            .contains("\"python_control_paths\":[\"scripts/example-control.py\"]")
    );
    assert!(
        proj.selection_json
            .contains("\"fleet_health_oses\":[\"ubuntu-24.04\",\"windows-2022\",\"macos-15\"]")
    );
    assert!(
        !proj.selection_json.contains("\"windows_qualification\""),
        "periodic-full omits fast-only windows_qualification"
    );
}

#[test]
fn risk_targets_preserve_scale_obligations_and_exempt_only_clean_targeted_plans() {
    let scale_block = r#"
[[projection.risk_targets]]
package = "beta_engine"
target_kind = "test"
target_name = "incremental_full_scales"
default_features = true
features = ["test_tier_full"]
cases = ["scale_case_alpha", "scale_case_beta"]
"#;
    let with_risk_toml = format!(
        "{}{}",
        SYNTHETIC_PROJECTION_TOML.replace(
            "ordinary_case_prefix_contract_version = 1",
            "ordinary_case_prefix_contract_version = 1
risk_test_inventory_version = 1",
        ),
        scale_block
    );
    let req = parse_plan_request(&with_risk_toml).expect("parse risk toml");
    let res = execute_plan(&req, None).expect("exec risk toml");
    let proj = build_selection_projection(&req, &res).expect("proj risk toml");
    assert!(
        proj.selection_json
            .contains("\"risk_test_inventory_version\":1")
    );
    assert!(
        proj.selection_json
            .contains("\"target_name\":\"incremental_full_scales\"")
    );

    // Clean targeted plan with risk_targets_exempt = true omits ordinary_risk_targets.
    let exempt_toml = with_risk_toml.replace(
        "risk_test_inventory_version = 1",
        "risk_test_inventory_version = 1
risk_targets_exempt = true",
    );
    let req_ex = parse_plan_request(&exempt_toml).expect("parse exempt toml");
    let res_ex = execute_plan(&req_ex, None).expect("exec exempt toml");
    let proj_ex = build_selection_projection(&req_ex, &res_ex).expect("proj exempt toml");
    assert!(!proj_ex.selection_json.contains("\"ordinary_risk_targets\""));
    assert!(
        !proj_ex
            .selection_json
            .contains("\"risk_test_inventory_version\"")
    );

    // Scope=full NEVER exempts risk_targets even if risk_targets_exempt = true!
    let full_scope_toml = exempt_toml.replace(
        "changed_files = [\"modules/alpha_core/src/lib.rs\"]",
        "changed_files = [\"Cargo.toml\"]",
    );
    let req_fs = parse_plan_request(&full_scope_toml).expect("parse scope=full risk");
    let res_fs = execute_plan(&req_fs, None).expect("exec scope=full risk");
    let proj_fs = build_selection_projection(&req_fs, &res_fs).expect("proj scope=full risk");
    assert_eq!(proj_fs.scope, "full");
    assert!(
        proj_fs
            .selection_json
            .contains("\"risk_test_inventory_version\":1")
    );
    assert!(
        proj_fs
            .selection_json
            .contains("\"target_name\":\"incremental_full_scales\"")
    );
}

#[test]
fn cli_writes_selection_and_github_outputs_and_cleans_up_on_rejection() {
    let dir = unique_temp_dir("oasis7-ci-proj-cli");
    let req_file = dir.join("plan_request.toml");
    let sel_file = dir.join("selection.json");
    let gh_file = dir.join("selection-outputs.txt");
    fs::write(&req_file, SYNTHETIC_PROJECTION_TOML).expect("write toml");

    let code = run_cli([
        "oasis7-ci",
        "plan",
        "--input",
        req_file.to_str().unwrap(),
        "--output-selection",
        sel_file.to_str().unwrap(),
        "--github-output",
        gh_file.to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(code, 0);
    assert!(sel_file.is_file());
    assert!(gh_file.is_file());
    let sel_raw = fs::read_to_string(&sel_file).expect("read selection.json");
    assert!(sel_raw.starts_with('{') && sel_raw.ends_with("}\n"));

    let bad_toml = SYNTHETIC_PROJECTION_TOML.replace(
        "policy_violations = []",
        "policy_violations = [\"untrusted candidate workflow mutation\"]",
    );
    fs::write(&req_file, bad_toml).expect("write rejected toml");
    let bad_code = run_cli([
        "oasis7-ci",
        "plan",
        "--input",
        req_file.to_str().unwrap(),
        "--output-selection",
        sel_file.to_str().unwrap(),
        "--github-output",
        gh_file.to_str().unwrap(),
    ]);
    assert_ne!(bad_code, 0);
    assert!(
        !sel_file.exists(),
        "rejected plan must unlink stale selection.json fail-closed"
    );
    assert!(
        !gh_file.exists(),
        "rejected plan must unlink stale selection-outputs.txt fail-closed"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn member_manifest_narrows_by_default_and_escalates_only_when_configured() {
    let narrow_toml = SYNTHETIC_PROJECTION_TOML.replace(
        "changed_files = [\"modules/alpha_core/src/lib.rs\"]",
        "changed_files = [\"modules/alpha_core/Cargo.toml\"]",
    );
    let req_narrow = parse_plan_request(&narrow_toml).expect("parse narrow member Cargo.toml");
    let res_narrow = execute_plan(&req_narrow, None).expect("exec narrow");
    assert_eq!(res_narrow.scope, "targeted");
    assert!(res_narrow.test_policy_changed);
    assert_eq!(
        res_narrow.selected_packages,
        vec!["alpha_core".to_string(), "beta_engine".to_string()]
    );

    let legacy_full_toml = narrow_toml.replace(
        "enforce_ring_hierarchy = true",
        "enforce_ring_hierarchy = true\nmember_manifest_escalates_full = true",
    );
    let req_full = parse_plan_request(&legacy_full_toml).expect("parse full member Cargo.toml");
    let res_full = execute_plan(&req_full, None).expect("exec full");
    assert_eq!(res_full.scope, "full");
    assert!(res_full.test_policy_changed);

    // Direct helper coverage for compact exclusion & universal-v2
    let selected = ["delta_heavy".to_string()].into_iter().collect();
    let excluded = ["delta_heavy".to_string()].into_iter().collect();
    let anchors = ["beta_engine".to_string()].into_iter().collect();
    assert!(!supports_universal_v2(&selected, &anchors, &[], 4));
    assert_eq!(
        compute_artifact_partitions(&selected, &excluded, &anchors, &[], true, true, 60_000),
        vec!["native-0", "native-1", "native-2", "native-3"]
    );
}

#[test]
fn full_scope_pr_fast_defers_host_docker_wasm_fixtures_while_main_fast_cache_writer_stays_inline() {
    // 1. pr-fast escalated to scope=full (clean policy) emits deferred_host_docker_wasm_fixtures
    //    while keeping inline_build_eligible / candidate_container_eligible intact.
    let pr_full_toml = SYNTHETIC_PROJECTION_TOML.replace(
        "changed_files = [\"modules/alpha_core/src/lib.rs\"]",
        "changed_files = [\"rust-toolchain.toml\"]",
    );
    let req_pr = parse_plan_request(&pr_full_toml).expect("parse pr-fast full");
    let res_pr = execute_plan(&req_pr, None).expect("exec pr-fast full");
    let proj_pr = build_selection_projection(&req_pr, &res_pr).expect("proj pr-fast full");
    let json_pr = parse_json_strict(&proj_pr.selection_json).expect("json pr-fast full");
    let contract_pr = json_pr.as_object().unwrap()["ordinary_execution_contract"]
        .as_object()
        .unwrap();
    assert_eq!(proj_pr.scope, "full");
    assert_eq!(contract_pr["build_container_eligible"].as_bool(), Some(true));
    assert!(
        contract_pr["host_docker_partitions"].to_compact_json() != r#"["native-0","native-1","native-2","native-3"]"#,
        "clean-policy scope=full pr-fast must keep native-1..3 container-eligible"
    );
    assert_eq!(
        contract_pr["required_host_docker_wasm_fixtures"].to_compact_json(),
        r#"["builtin_test_modules","preview_wasm_bundle"]"#
    );
    assert_eq!(
        contract_pr["deferred_host_docker_wasm_fixtures"].to_compact_json(),
        r#"["builtin_test_modules","preview_wasm_bundle"]"#
    );

    // 2. main-fast scope=full cache writer (eff_main_fast_writer_ver == Some(1)) keeps deferred empty.
    let main_writer_toml = pr_full_toml.replace("profile = \"pr-fast\"", "profile = \"main-fast\"");
    let req_mw = parse_plan_request(&main_writer_toml).expect("parse main-fast writer");
    let res_mw = execute_plan(&req_mw, None).expect("exec main-fast writer");
    let proj_mw = build_selection_projection(&req_mw, &res_mw).expect("proj main-fast writer");
    let json_mw = parse_json_strict(&proj_mw.selection_json).expect("json main-fast writer");
    let plan_mw = json_mw.as_object().unwrap();
    let contract_mw = plan_mw["ordinary_execution_contract"].as_object().unwrap();
    assert_eq!(
        plan_mw["ordinary_main_fast_cache_writer_version"].as_int(),
        Some(1)
    );
    assert_eq!(
        contract_mw["deferred_host_docker_wasm_fixtures"].to_compact_json(),
        "[]"
    );

    // 3. main-fast scope=full with test_policy_changed=true (routed to candidate lane) defers both fixtures.
    let main_cand_toml = main_writer_toml
        .replace("test_policy_changed = false", "test_policy_changed = true")
        .replace(
            "policy_stays_in_required_tier = true",
            "policy_stays_in_required_tier = false",
        );
    let req_mc = parse_plan_request(&main_cand_toml).expect("parse main-fast candidate");
    let res_mc = execute_plan(&req_mc, None).expect("exec main-fast candidate");
    let proj_mc = build_selection_projection(&req_mc, &res_mc).expect("proj main-fast candidate");
    let json_mc = parse_json_strict(&proj_mc.selection_json).expect("json main-fast candidate");
    let plan_mc = json_mc.as_object().unwrap();
    let contract_mc = plan_mc["ordinary_execution_contract"].as_object().unwrap();
    assert!(!plan_mc.contains_key("ordinary_main_fast_cache_writer_version"));
    assert_eq!(
        contract_mc["deferred_host_docker_wasm_fixtures"].to_compact_json(),
        r#"["builtin_test_modules","preview_wasm_bundle"]"#
    );
}
