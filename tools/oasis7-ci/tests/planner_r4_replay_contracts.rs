use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use oasis7_ci::planner_cache_dedup::{
    CacheFamilySpec, CacheRole, CompileUnitEvidence, ExecutionPlane, LanePlacement,
    Phase3bRolloutFlags, PlannedInvocationCheck, deduplicate_invocations, execute_plan,
    parse_cache_policy, parse_plan_request, resolve_cache_identity,
    verify_lane_placement_invariants,
};
use oasis7_ci::r1_audit::run_r1_audit;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(prefix: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "oasis7-ci-p3b-r4-{prefix}-{}-{nanos}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        Self { path: dir }
    }

    fn write(&self, rel: &str, content: &str) -> PathBuf {
        let target = self.path.join(rel);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).expect("create parent dirs");
        }
        fs::write(&target, content).expect("write temp file");
        target
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn oasis7_ci_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_oasis7-ci"))
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("worktree root")
        .to_path_buf()
}

const FP_ALPHA: &str = "a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1";
const LINUX_CTX: &str = "host:x86_64-unknown-linux-gnu";

#[test]
fn plan_scope_reverse_closure_cold_cache_smoke_and_host_docker_lane_ratchet() {
    let base_workspace = r#"
[routing]
enforce_ring_hierarchy = true

[[packages]]
name = "pkg_core"
path_prefix = "packages/pkg_core"
ring = "L0"
groups = ["rust_required"]

[[packages]]
name = "pkg_gateway"
path_prefix = "packages/pkg_gateway"
ring = "L2"
deps = ["pkg_core"]
groups = ["rust_required"]
isolated_feature_sets = [["tls_strict"]]

[[packages]]
name = "pkg_docker_worker"
path_prefix = "packages/pkg_docker_worker"
ring = "L2"
needs_host_docker = true
host_docker_targets = ["test:docker_daemon_smoke"]
host_docker_wasm_fixtures = ["preview_fixture_wasm"]
groups = ["rust_required"]
"#;

    let docs_req = parse_plan_request(&format!(
        "changed_files = [\"doc/architecture.md\"]\n{base_workspace}"
    ))
    .unwrap();
    let docs_plan = execute_plan(&docs_req, None).unwrap();
    assert_eq!(docs_plan.scope, "targeted");
    assert_eq!(docs_plan.selected_groups, vec!["baseline", "docs"]);
    assert!(docs_plan.selected_packages.is_empty() && docs_plan.cold_cache_safe);

    let unk_req = parse_plan_request(&format!(
        "changed_files = [\"mystery/unregistered.dat\"]\n{base_workspace}"
    ))
    .unwrap();
    let unk_plan = execute_plan(&unk_req, None).unwrap();
    assert_eq!(unk_plan.scope, "full");
    assert_eq!(
        unk_plan.full_reason.as_deref(),
        Some("unknown_or_unregistered_path:mystery/unregistered.dat")
    );

    let core_req = parse_plan_request(&format!(
        "changed_files = [\"packages/pkg_core/src/lib.rs\"]\n{base_workspace}"
    ))
    .unwrap();
    let core_plan = execute_plan(
        &core_req,
        Some(Phase3bRolloutFlags {
            enable_inline_container_cache: true,
            ..Phase3bRolloutFlags::default()
        }),
    )
    .unwrap();
    assert_eq!(core_plan.scope, "targeted");
    assert_eq!(core_plan.selected_packages, vec!["pkg_core", "pkg_gateway"]);
    assert!(core_plan.candidate_container_eligible);
    assert!(core_plan.lane_placements.iter().all(|p| {
        p.container_mode == "prebuilt-container"
            && p.container_user.as_deref() == Some("1001:1001")
            && !p.docker_socket_allowed
    }));
    assert!(
        core_plan
            .lane_placements
            .iter()
            .any(|p| p.lane == "isolated-feature-supplement"
                && p.isolated_features == vec!["tls_strict"])
    );

    let hd_req = parse_plan_request(&format!(
        "changed_files = [\"packages/pkg_docker_worker/tests/smoke.rs\"]\n{base_workspace}"
    ))
    .unwrap();
    let hd_plan = execute_plan(
        &hd_req,
        Some(Phase3bRolloutFlags {
            enable_inline_container_cache: true,
            ..Phase3bRolloutFlags::default()
        }),
    )
    .unwrap();
    assert!(!hd_plan.candidate_container_eligible);
    assert_eq!(
        hd_plan.host_docker_targets,
        vec!["pkg_docker_worker:test:docker_daemon_smoke"]
    );
    assert_eq!(
        hd_plan.required_host_docker_wasm_fixtures,
        vec!["preview_fixture_wasm"]
    );
    assert_eq!(hd_plan.lane_placements[0].lane, "host-docker");
    assert_eq!(hd_plan.lane_placements[0].container_mode, "host");
    assert!(
        hd_plan.lane_placements[0].container_user.is_none()
            && hd_plan.lane_placements[0].docker_socket_allowed
    );

    let bad_placement = vec![LanePlacement {
        package_name: "pkg_docker_worker".to_string(),
        target_kind: "test".to_string(),
        target_name: "docker_daemon_smoke".to_string(),
        lane: "host-docker".to_string(),
        execution_plane: "container".to_string(),
        container_mode: "prebuilt-container".to_string(),
        container_user: Some("1001:1001".to_string()),
        docker_socket_allowed: true,
        needs_linux_gui_libs: false,
        isolated_features: Vec::new(),
        reason: "invalid".to_string(),
    }];
    assert!(verify_lane_placement_invariants(&bad_placement).is_err());
}

#[test]
fn r4_python_replay_contract_and_curated_corpus_obligation_auditor_pass() {
    let tmp = TempDir::new("r4-py-audit");
    let req_path = tmp.write(
        "req.toml",
        &format!(
            r#"sample_id = "synth_r4_sample"
changed_files = ["packages/pkg_alpha/src/lib.rs"]
phase3b_flags = {{ enable_inline_container_cache = true, enable_evidence_compile_dedup = true }}
packages = [{{ name = "pkg_alpha", path_prefix = "packages/pkg_alpha", groups = ["rust_required"] }}]

[[invocation_checks]]
check_id = "primary-test-run"
job_id = "targeted-sharded-execution"
is_test_execution = true
satisfies_modes = ["cargo-check"]
evidence = {{ package_name = "pkg_alpha", target_kind = "lib", target_name = "pkg_alpha", compile_context = "{LINUX_CTX}", execution_mode = "cargo-test-run", profile = "test", default_features = true, active_features = ["std"], dep_closure_fingerprint = "{FP_ALPHA}" }}

[[invocation_checks]]
check_id = "dup-arch-check"
job_id = "rust-architecture"
evidence = {{ package_name = "pkg_alpha", target_kind = "lib", target_name = "pkg_alpha", compile_context = "{LINUX_CTX}", execution_mode = "cargo-check", profile = "test", default_features = true, active_features = ["std"], dep_closure_fingerprint = "{FP_ALPHA}" }}
"#
        ),
    );

    let strict_out = Command::new(oasis7_ci_bin())
        .args(["plan", "--input"])
        .arg(&req_path)
        .arg("--strict-replay-v1")
        .output()
        .expect("run plan --strict-replay-v1");
    assert!(strict_out.status.success());
    let strict_json_path = tmp.write(
        "strict_out.json",
        &String::from_utf8_lossy(&strict_out.stdout),
    );

    let root = repo_root();
    let gov_dir = root.join("scripts/governance");
    let py_validate = Command::new("python3")
        .args([
            "-c",
            "import json, pathlib, sys; sys.path.insert(0, sys.argv[1]); \
             from ci_baseline.replay_contract import validate_replay_output; \
             obj = json.loads(pathlib.Path(sys.argv[2]).read_text()); \
             norm = validate_replay_output(obj); \
             assert norm['carrier_kind'] == 'rust-cli-v1' and len(norm['compile_unit_evidence']) == 2; \
             assert any(e['satisfied_by'] == 'primary-test-run' for e in norm['compile_unit_evidence'])",
        ])
        .arg(&gov_dir)
        .arg(&strict_json_path)
        .output()
        .expect("run replay_contract.py validation");
    assert!(
        py_validate.status.success(),
        "{}",
        String::from_utf8_lossy(&py_validate.stderr)
    );

    let adapter_py = tmp.write(
        "replay_adapter.py",
        r##"import json, pathlib, subprocess, sys, tempfile, tomllib

mode = sys.argv[1]
payload = json.load(sys.stdin)
pm = payload.get("preserved_materials") or {}
if mode == "baseline":
    json.dump(pm["preserved_v0_output"], sys.stdout)
    sys.exit(0)

oasis7_bin = sys.argv[2]
synth = pm.get("synthetic_repo") or {}
base_files = synth.get("base_files") or {}
head_files = synth.get("head_files") or {}
cfg = base_files.get("scripts/ci-required-scope.json") or {}

ignore_marker = "#" + "[ignore]"
violations = [
    f"unregistered ignore marker added in {rel}"
    for rel, htxt in head_files.items()
    if isinstance(htxt, str) and ignore_marker in htxt and ignore_marker not in str(base_files.get(rel, ""))
]

root_cargo = tomllib.loads(base_files.get("Cargo.toml", "[workspace]\nmembers = []\n"))
members = root_cargo.get("workspace", {}).get("members", [])
patches = root_cargo.get("patch", {}).get("crates-io", {})
pkg_caps = cfg.get("package_capabilities") or {}
pkg_groups = cfg.get("package_groups") or {}
hd_rows = cfg.get("ordinary_host_docker_targets") or []
req_pkgs_by_group = {}
for k, v in cfg.items():
    if k.endswith("_required_packages") and isinstance(v, list):
        req_pkgs_by_group[k[:-len("_packages")]] = list(v)

lines = [
    f'sample_id = {json.dumps(payload["sample_id"])}',
    f'profile = {json.dumps(payload["profile"])}',
    f'changed_files = {json.dumps(payload["changed_paths"])}',
    f'policy_violations = {json.dumps(violations)}',
    "[phase3b_flags]",
    "enable_inline_container_cache = true",
    "enable_evidence_compile_dedup = true",
]

for m_dir in members:
    m_toml = tomllib.loads(base_files.get(f"{m_dir}/Cargo.toml", ""))
    name = m_toml["package"]["name"]
    deps = list((m_toml.get("dependencies") or {}).keys())
    cap = pkg_caps.get(name) or {}
    groups = pkg_groups.get(name) or []
    sup = (cap.get("support_profile") or {}).get("profile_id")
    hd_t = [f'{r["target_kind"]}:{r["target_name"]}' for r in hd_rows if r.get("package") == name]
    needs_hd = bool(cap.get("full_tier_requires_host_docker")) or bool(hd_t)
    fixtures = cap.get("host_docker_wasm_fixtures") or []
    lines.extend([
        "[[packages]]",
        f'name = {json.dumps(name)}',
        f'path_prefix = {json.dumps(m_dir)}',
        f'deps = {json.dumps(deps)}',
        f'ordinary_package = {"true" if cap.get("ordinary_package", True) else "false"}',
        f'groups = {json.dumps(groups)}',
        f'needs_host_docker = {"true" if needs_hd else "false"}',
        f'host_docker_targets = {json.dumps(hd_t)}',
        f'host_docker_wasm_fixtures = {json.dumps(fixtures)}',
    ])
    if sup:
        lines.append(f'support_profile = {json.dumps(sup)}')

dep_edges = (pm.get("dependency_graph_fixture") or {}).get("edges") or []
for crate_name, spec in patches.items():
    if isinstance(spec, dict) and "path" in spec:
        consumers = [e[1] for e in dep_edges if isinstance(e, list) and len(e) >= 2 and e[0] == crate_name]
        lines.extend([
            "[[vendor_patches]]",
            f'path_prefix = {json.dumps(spec["path"])}',
            f'crate_name = {json.dumps(crate_name)}',
            f'direct_consumers = {json.dumps(consumers)}',
        ])

for rule in cfg.get("rules") or []:
    r_groups = list(rule.get("groups") or [])
    r_pkgs = [p for g in r_groups for p in req_pkgs_by_group.get(g, [])]
    lines.extend(["[[route_rules]]", f'globs = {json.dumps(rule.get("match") or [])}', f'groups = {json.dumps(r_groups)}', f'packages = {json.dumps(r_pkgs)}'])

for idx, ev in enumerate(pm.get("compile_unit_evidence_fixture") or []):
    prov_id = ev.get("satisfied_by") or f"provider-{idx}"
    for cid, jid in [(prov_id, "compile-and-artifact-build"), (f"redundant-{idx}", "rust-architecture")]:
        lines.extend([
            "[[invocation_checks]]", f'check_id = {json.dumps(cid)}', f'job_id = {json.dumps(jid)}',
            "[invocation_checks.evidence]",
            f'package_name = {json.dumps(ev["package"])}', f'target_kind = {json.dumps(ev["target_kind"])}',
            f'target_name = {json.dumps(ev["target_name"])}', f'compile_context = {json.dumps(ev["compile_context"])}',
            f'execution_mode = {json.dumps(ev["execution_mode"])}', f'profile = {json.dumps(ev["profile"])}',
            f'default_features = {"true" if ev["default_features"] else "false"}',
            f'active_features = {json.dumps(ev["features"])}', f'dep_closure_fingerprint = {json.dumps(ev["input_fingerprint"])}',
        ])

with tempfile.NamedTemporaryFile("w", suffix=".toml", delete=False) as tf:
    tf.write("\n".join(lines) + "\n")
    req_file = tf.name
proc = subprocess.run([oasis7_bin, "plan", "--input", req_file, "--json"], capture_output=True, text=True)
pathlib.Path(req_file).unlink(missing_ok=True)
sys.stdout.write(proc.stdout)
"##,
    );

    let curated_path = root.join("scripts/governance/ci_replay/curated_corpus.json");
    let replay_runner = root.join("scripts/governance/ci_replay/replay_runner.py");
    let complete_corpus_path = tmp.path.join("complete_curated.json");
    let filter_out = Command::new("python3")
        .args([
            "-c",
            "import json, pathlib, sys; \
             c = json.loads(pathlib.Path(sys.argv[1]).read_text()); \
             c['samples'] = [s for s in c['samples'] if s.get('preserved_material_complete') is True]; \
             pathlib.Path(sys.argv[2]).write_text(json.dumps(c))",
        ])
        .arg(&curated_path)
        .arg(&complete_corpus_path)
        .output()
        .expect("prepare complete corpus");
    assert!(filter_out.status.success());

    let base_cmd = format!("python3 '{}' baseline", adapter_py.display());
    let cand_cmd = format!(
        "python3 '{}' candidate '{}'",
        adapter_py.display(),
        oasis7_ci_bin().display()
    );
    let report_path = tmp.path.join("audit_report.json");
    let cmp_out = Command::new("python3")
        .arg(&replay_runner)
        .args([
            "compare",
            "--baseline-cmd",
            &base_cmd,
            "--candidate-cmd",
            &cand_cmd,
            "--corpus",
        ])
        .arg(&complete_corpus_path)
        .arg("--output")
        .arg(&report_path)
        .output()
        .expect("run replay_runner.py compare");
    let report_json = fs::read_to_string(&report_path).unwrap_or_default();
    assert!(
        cmp_out.status.success(),
        "replay_runner compare failed:\nreport: {report_json}\nstderr: {}",
        String::from_utf8_lossy(&cmp_out.stderr)
    );
    assert!(
        report_json.contains("\"gate_passed\": true"),
        "{report_json}"
    );
    assert!(
        report_json.contains("\"coverage_regressions\": 0"),
        "{report_json}"
    );
    assert!(
        report_json.contains("\"lane_placement_regressions\": 0"),
        "{report_json}"
    );
    assert!(
        report_json.contains("\"unproven_dedup_regressions\": 0"),
        "{report_json}"
    );
}

#[test]
fn p1_p2_security_and_dominance_hardening_regressions() {
    let dedup_on = Phase3bRolloutFlags {
        enable_evidence_compile_dedup: true,
        enable_inline_container_cache: true,
        enable_rust_planner: false,
    };
    let mk_ev = |kind: &str, name: &str, mode: &str, feats: &[&str]| CompileUnitEvidence {
        package_name: "pkg_core".to_string(),
        target_kind: kind.to_string(),
        target_name: name.to_string(),
        compile_context: LINUX_CTX.to_string(),
        execution_mode: mode.to_string(),
        profile: "test".to_string(),
        default_features: true,
        active_features: feats.iter().map(|s| (*s).to_string()).collect(),
        dep_closure_fingerprint: FP_ALPHA.to_string(),
    };
    let mk_chk = |id: &str, satisfies: &[&str], ev: CompileUnitEvidence| PlannedInvocationCheck {
        check_id: id.to_string(),
        job_id: "compile-and-artifact-build".to_string(),
        command: id.to_string(),
        is_test_execution: false,
        satisfies_modes: satisfies.iter().map(|s| (*s).to_string()).collect(),
        evidence: Some(ev),
        satisfied_by: None,
        identity_sha256: None,
    };

    // (1) [P1-1] Authoritative mode lattice: cargo-check cannot suppress clippy-driver or
    //     cargo-test-no-run, and clippy-driver cannot suppress cargo-test-no-run.
    let spoofed = vec![
        mk_chk(
            "spoofed-check",
            &["clippy-driver", "cargo-test-no-run"],
            mk_ev("lib", "pkg_core", "cargo-check", &["std"]),
        ),
        mk_chk(
            "spoofed-clippy",
            &["cargo-test-no-run"],
            mk_ev("lib", "pkg_core", "clippy-driver", &["std"]),
        ),
        mk_chk(
            "real-test-build",
            &[],
            mk_ev("lib", "pkg_core", "cargo-test-no-run", &["std"]),
        ),
    ];
    let spoof_res = deduplicate_invocations(&spoofed, dedup_on);
    assert_eq!(spoof_res.deduped_count, 0);

    // (2) [P1-1] Plural target_kind ("tests", "bins") and bracketed tokens rejected.
    for bad_ev in [
        mk_ev("tests", "pkg_core", "cargo-check", &["std"]),
        mk_ev("bins", "pkg_core", "cargo-check", &["std"]),
        mk_ev("test", "suite[0]", "cargo-check", &["std"]),
        mk_ev("lib", "pkg_core", "cargo-check", &["feat[a]"]),
    ] {
        assert!(bad_ev.validated_identity().is_none());
        let pair = vec![mk_chk("a", &[], bad_ev.clone()), mk_chk("b", &[], bad_ev)];
        assert_eq!(deduplicate_invocations(&pair, dedup_on).deduped_count, 0);
    }

    // (3) [P1-2] & [P2-2] Forward transitive needs_host_docker + #8663 isolated_feature_sets
    //     preserved on host-docker + zero-consumer vendor_patches & doc/gen.py fail-closed to full.
    let ws = r#"
[[packages]]
name = "pkg_docker_lib"
path_prefix = "packages/pkg_docker_lib"
needs_host_docker = true
host_docker_wasm_fixtures = ["docker_rt_wasm"]
groups = ["rust_required"]

[[packages]]
name = "pkg_upper"
path_prefix = "packages/pkg_upper"
deps = ["pkg_docker_lib"]
isolated_feature_sets = [["audit_strict"]]
groups = ["rust_required"]

[[vendor_patches]]
path_prefix = "vendor/orphan-1.0"
crate_name = "orphan"
"#;
    let upper_req = parse_plan_request(&format!(
        "changed_files = [\"packages/pkg_upper/src/lib.rs\"]\n{ws}"
    ))
    .unwrap();
    let upper_plan = execute_plan(&upper_req, Some(dedup_on)).unwrap();
    assert!(!upper_plan.candidate_container_eligible);
    assert_eq!(
        upper_plan.required_host_docker_wasm_fixtures,
        vec!["docker_rt_wasm"]
    );
    assert!(upper_plan.lane_placements.iter().all(|p| {
        p.execution_plane == "host-docker" && p.container_mode == "host" && p.docker_socket_allowed
    }));
    assert!(upper_plan.lane_placements.iter().any(|p| {
        p.lane == "isolated-feature-supplement" && p.isolated_features == vec!["audit_strict"]
    }));

    let orphan_vp = parse_plan_request(&format!(
        "changed_files = [\"vendor/orphan-1.0/src/lib.rs\"]\n{ws}"
    ))
    .unwrap();
    let orphan_plan = execute_plan(&orphan_vp, Some(dedup_on)).unwrap();
    assert_eq!(orphan_plan.scope, "full");
    assert_eq!(
        orphan_plan.full_reason.as_deref(),
        Some("vendor_patch_missing_consumer_closure:vendor/orphan-1.0/src/lib.rs")
    );

    let doc_script =
        parse_plan_request(&format!("changed_files = [\"doc/gen.py\"]\n{ws}")).unwrap();
    assert_eq!(
        execute_plan(&doc_script, Some(dedup_on)).unwrap().scope,
        "full"
    );

    assert!(
        parse_plan_request(
            "changed_files = [\"site/a.js\"]\n[[route_rules]]\nglobs = [\"site/**\"]\n"
        )
        .is_err()
    );

    let rej_req = parse_plan_request(&format!(
        "changed_files = [\"packages/pkg_upper/src/lib.rs\"]\npolicy_violations = [\"downgrade\"]\n{ws}"
    ))
    .unwrap();
    let rej_plan = execute_plan(&rej_req, Some(dedup_on)).unwrap();
    assert!(
        rej_plan.rejected && rej_plan.scope == "full" && !rej_plan.candidate_container_eligible
    );

    // (4) [P1-3] & [P2-1] Undeclared job with CLI --job-plane container rejected fail-closed,
    //     -- restore_prefix delimiter, unknown top-level key rejected, and non-panicking plane check.
    let tmp = TempDir::new("p1-3-cache");
    let pol_txt = r#"jobs = [
  { job_id = "cache-maintenance", execution_plane = "container", container_image_role = "ci_rust_build" }
]
[images]
ci_rust_build = "ghcr.io/example/ci-rust-build@sha256:259486c1ab45ed380edc10703af0dd480df377be88d1420aa859cb141677dac6"
[[cache_families]]
family_name = "ordinary-workspace-v1"
version_epoch = 1
writer_job = "cache-maintenance"
allowed_reader_jobs = ["undeclared-reader-job"]
execution_plane = "container"
container_image_role = "ci_rust_build"
abi_env_keys = ["RUSTC_ABI"]
"#;
    let pol_path = tmp.write("cache_pol.toml", pol_txt);
    let undeclared_cli = Command::new(oasis7_ci_bin())
        .arg("cache-identity")
        .arg("--policy")
        .arg(&pol_path)
        .args([
            "--family",
            "ordinary-workspace-v1",
            "--role",
            "reader",
            "--job",
            "undeclared-reader-job",
            "--job-plane",
            "container",
            "--job-image-role",
            "ci_rust_build",
            "--abi-env",
            "RUSTC_ABI=1.86.0",
        ])
        .output()
        .expect("run cache-identity undeclared job");
    assert!(!undeclared_cli.status.success());

    let mut pol = parse_cache_policy(pol_txt).unwrap();
    let env_ok = BTreeMap::from([("RUSTC_ABI".to_string(), "1.86.0".to_string())]);
    let w_derived = resolve_cache_identity(
        &pol,
        "ordinary-workspace-v1",
        CacheRole::Writer,
        "cache-maintenance",
        None,
        None,
        &env_ok,
        None,
    )
    .unwrap();
    assert_eq!(
        w_derived.restore_prefix,
        "ordinary-workspace-v1--v1--container--259486c1ab45ed38--"
    );

    // Direct struct construction with InlineContainerGated returns Err instead of panicking.
    pol.families.insert(
        "bad-fam".to_string(),
        CacheFamilySpec {
            family_name: "bad-fam".to_string(),
            version_epoch: "v1".to_string(),
            writer_job: "cache-maintenance".to_string(),
            allowed_reader_jobs: BTreeSet::new(),
            execution_plane: ExecutionPlane::InlineContainerGated,
            container_image_role: Some("ci_rust_build".to_string()),
            abi_env_keys: BTreeSet::from(["RUSTC_ABI".to_string()]),
            retired: false,
        },
    );
    assert!(
        resolve_cache_identity(
            &pol,
            "bad-fam",
            CacheRole::Writer,
            "cache-maintenance",
            None,
            None,
            &env_ok,
            Some(dedup_on),
        )
        .is_err()
    );
    assert!(parse_cache_policy(&format!("typo_root_key = true\n{pol_txt}")).is_err());

    // execute_plan propagates R2 cache resolution errors instead of swallowing them.
    let bad_plan_cache = parse_plan_request(&format!(
        "changed_files = [\"packages/pkg_upper/src/lib.rs\"]\n{pol_txt}\n{ws}"
    ))
    .unwrap();
    assert!(execute_plan(&bad_plan_cache, None).is_err());
}

#[test]
fn live_repo_r1_audit_passes_with_zero_business_literals_across_phase3b_files() {
    let root = repo_root();
    let report = run_r1_audit(&root).expect("run live R1 audit");
    assert!(
        report.passed,
        "R1 zero-business-literal audit failed: {:?}",
        report.violations
    );
    for expected in [
        "tools/oasis7-ci/src/cache_identity.rs",
        "tools/oasis7-ci/src/compile_dedup.rs",
        "tools/oasis7-ci/src/plan_schema.rs",
        "tools/oasis7-ci/src/planner_cache_dedup.rs",
        "tools/oasis7-ci/tests/planner_cache_dedup_contracts.rs",
        "tools/oasis7-ci/tests/planner_r4_replay_contracts.rs",
    ] {
        assert!(
            report.scanned_files.iter().any(|f| f == expected),
            "expected R1 audit to scan {expected}"
        );
    }
}
