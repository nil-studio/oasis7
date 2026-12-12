use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use oasis7_ci::graph_reconcile::{
    ViolationKind, reconcile_against_baseline, verify_workspace_graph,
};
use oasis7_ci::graph_reconcile_model::{
    ArchRing, CapabilitySource, normalize_workspace_packages, parse_baseline_graph_toml,
};
use oasis7_ci::policy::default_canonical_policy_toml;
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
            "oasis7-ci-graph-{prefix}-{}-{nanos}-{seq}",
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

    fn write_ci_pkg(
        &self,
        loc: (&str, &str),
        ring_deps: (&str, &str),
        ci_csv: (&str, &str, &str),
        split_from: Option<&str>,
    ) -> PathBuf {
        let (sub, name) = loc;
        let (ring, deps) = ring_deps;
        let (caps_csv, forbidden_csv, lanes_csv) = ci_csv;
        let csv_to_toml = |csv: &str| {
            csv.split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| format!("\"{s}\""))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let split_line = split_from
            .map(|p| format!("split_from = \"{p}\"\n"))
            .unwrap_or_default();
        let body = format!(
            "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n\
             [dependencies]\n{deps}\n\
             [package.metadata.ci]\nschema_version = 1\nring = \"{ring}\"\n\
             capabilities = [{}]\nforbidden_transitive_capabilities = [{}]\n\
             required_lanes = [{}]\n{split_line}",
            csv_to_toml(caps_csv),
            csv_to_toml(forbidden_csv),
            csv_to_toml(lanes_csv),
        );
        self.write(&format!("{sub}/packages/{name}/Cargo.toml"), &body)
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

fn ws_manifest_for(members: &[&str]) -> String {
    let items = members
        .iter()
        .map(|m| format!("\"packages/{m}\""))
        .collect::<Vec<_>>()
        .join(", ");
    let ws_deps = if members.contains(&"pkg_l0_kernel") {
        "\n[workspace.dependencies]\nl0_alias = { path = \"packages/pkg_l0_kernel\", package = \"pkg_l0_kernel\" }\n"
    } else {
        ""
    };
    format!("[workspace]\nmembers = [{items}]\nresolver = \"2\"\n{ws_deps}")
}

fn seed_four_ring_workspace(tmp: &TempDir, sub: &str) -> PathBuf {
    let ws = tmp.write(
        &format!("{sub}/Cargo.toml"),
        &ws_manifest_for(&[
            "pkg_l0_kernel",
            "pkg_l1_store",
            "pkg_l2_service",
            "pkg_l3_gateway",
        ]),
    );
    tmp.write_ci_pkg(
        (sub, "pkg_l0_kernel"),
        ("L0", ""),
        (
            "pure-core",
            "network-io,host-docker",
            "unit-tests,clippy-strict,arch-seam",
        ),
        None,
    );
    tmp.write_ci_pkg(
        (sub, "pkg_l1_store"),
        ("L1", "l0_alias = { workspace = true }\n"),
        (
            "disk-storage",
            "network-io,host-docker",
            "unit-tests,clippy-strict,arch-seam",
        ),
        None,
    );
    tmp.write_ci_pkg(
        (sub, "pkg_l2_service"),
        ("L2", "pkg_l1_store = { path = \"../pkg_l1_store\" }\n"),
        ("network-io", "host-docker", "unit-tests,clippy-strict"),
        None,
    );
    tmp.write_ci_pkg(
        (sub, "pkg_l3_gateway"),
        ("L3", "pkg_l2_service = { path = \"../pkg_l2_service\" }\n"),
        ("network-io,edge-http", "", "unit-tests,integration-smoke"),
        None,
    );
    ws
}

#[test]
fn valid_four_ring_chain_and_cli_check_graph_json_contract() {
    assert!(
        ArchRing::L0 < ArchRing::L1 && ArchRing::L1 < ArchRing::L2 && ArchRing::L2 < ArchRing::L3
    );

    let tmp = TempDir::new("valid-4ring");
    let ws_manifest = seed_four_ring_workspace(&tmp, "ws");

    let graph = normalize_workspace_packages(&ws_manifest, None).expect("normalize 4-ring graph");
    assert_eq!(
        (
            graph.packages.len(),
            graph.migrated_count,
            graph.legacy_count
        ),
        (4, 4, 0)
    );
    assert!(
        graph.packages["pkg_l1_store"]
            .normal_build_deps
            .contains("pkg_l0_kernel")
    );

    let report = verify_workspace_graph(&graph);
    assert!(report.passed, "{:?}", report.violations);

    let out = Command::new(oasis7_ci_bin())
        .args(["check-graph", "--workspace-manifest"])
        .arg(&ws_manifest)
        .arg("--json")
        .output()
        .expect("run check-graph --json");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("\"passed\": true") && stdout.contains(&graph.graph_sha256));

    // CLI argument error contract (missing required flag -> exit code 2)
    let bad_cli = Command::new(oasis7_ci_bin())
        .arg("check-graph")
        .output()
        .expect("run check-graph without required flag");
    assert_eq!(bad_cli.status.code(), Some(2));
}

#[test]
fn rejects_dual_source_conflict_unknown_keys_undeclared_pkg_and_unregistered_path_dep() {
    let tmp = TempDir::new("schema-negatives");

    // 1. Dual-source conflict: [package.metadata.ci] + active [package_capabilities.<pkg>]
    let ws_dual = seed_four_ring_workspace(&tmp, "dual");
    let legacy_dual = tmp.write(
        "dual/legacy_caps.toml",
        "schema_version = 1\n\n[package_capabilities.pkg_l0_kernel]\n\
         ring = \"L0\"\ncapabilities = [\"pure-core\"]\n\
         forbidden_transitive_capabilities = [\"network-io\"]\nrequired_lanes = [\"unit-tests\"]\n",
    );
    let err_dual = normalize_workspace_packages(&ws_dual, Some(&legacy_dual))
        .expect_err("dual-source declaration must fail closed");
    assert!(err_dual.contains("dual-source conflict"), "{err_dual}");

    let dual_cli = Command::new(oasis7_ci_bin())
        .args(["check-graph", "--workspace-manifest"])
        .arg(&ws_dual)
        .arg("--legacy-capabilities")
        .arg(&legacy_dual)
        .arg("--json")
        .output()
        .expect("run check-graph dual-source");
    assert_eq!(dual_cli.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&dual_cli.stdout).contains("\"passed\": false"));

    // 2. Unknown key inside [package.metadata.ci] rejected fail-closed
    let ws_unknown = tmp.write(
        "unknown/Cargo.toml",
        "[workspace]\nmembers = [\"packages/pkg_alpha\"]\n",
    );
    tmp.write(
        "unknown/packages/pkg_alpha/Cargo.toml",
        "[package]\nname = \"pkg_alpha\"\nversion = \"0.1.0\"\n\n\
         [package.metadata.ci]\nring = \"L0\"\nrequired_lanes = [\"unit-tests\"]\nself_exempt = true\n",
    );
    let err_unknown = normalize_workspace_packages(&ws_unknown, None).expect_err("unknown key");
    assert!(
        err_unknown.contains("unknown key 'self_exempt'"),
        "{err_unknown}"
    );

    // 3. Undeclared workspace package missing from both sources rejected fail-closed
    let ws_undec = tmp.write(
        "undec/Cargo.toml",
        "[workspace]\nmembers = [\"packages/pkg_silent\"]\n",
    );
    tmp.write(
        "undec/packages/pkg_silent/Cargo.toml",
        "[package]\nname = \"pkg_silent\"\nversion = \"0.1.0\"\n",
    );
    let err_undec = normalize_workspace_packages(&ws_undec, None).expect_err("undeclared package");
    assert!(
        err_undec.contains("undeclared workspace package 'pkg_silent'"),
        "{err_undec}"
    );

    // 4. Empty required_lanes = [] rejected fail-closed
    let ws_empty = tmp.write(
        "empty/Cargo.toml",
        "[workspace]\nmembers = [\"packages/pkg_zero\"]\n",
    );
    tmp.write(
        "empty/packages/pkg_zero/Cargo.toml",
        "[package]\nname = \"pkg_zero\"\nversion = \"0.1.0\"\n\n\
         [package.metadata.ci]\nring = \"L1\"\nrequired_lanes = []\n",
    );
    assert!(
        normalize_workspace_packages(&ws_empty, None)
            .unwrap_err()
            .contains("non-empty")
    );

    // 5. Unregistered local path dependency outside [workspace].members rejected fail-closed
    let ws_smuggle = tmp.write(
        "smuggle/Cargo.toml",
        "[workspace]\nmembers = [\"packages/pkg_front\"]\n",
    );
    tmp.write(
        "smuggle/packages/pkg_front/Cargo.toml",
        "[package]\nname = \"pkg_front\"\nversion = \"0.1.0\"\n\n\
         [dependencies]\nhidden_local = { path = \"../hidden_local\" }\n\n\
         [package.metadata.ci]\nring = \"L0\"\nrequired_lanes = [\"unit-tests\"]\n",
    );
    assert!(
        normalize_workspace_packages(&ws_smuggle, None)
            .unwrap_err()
            .contains("outside registered [workspace].members")
    );
}

#[test]
fn check_graph_rejects_ring_inversion_dependency_cycle_and_transitive_forbidden_capability() {
    let tmp = TempDir::new("graph-violations");

    // 1. Ring inversion: L1 -> L2
    let ws_inv = tmp.write(
        "inv/Cargo.toml",
        &ws_manifest_for(&["pkg_l1_store", "pkg_l2_service"]),
    );
    tmp.write_ci_pkg(
        ("inv", "pkg_l1_store"),
        ("L1", "pkg_l2_service = { path = \"../pkg_l2_service\" }\n"),
        ("disk-storage", "", "unit-tests"),
        None,
    );
    tmp.write_ci_pkg(
        ("inv", "pkg_l2_service"),
        ("L2", ""),
        ("service-api", "", "unit-tests"),
        None,
    );
    let rep_inv = verify_workspace_graph(&normalize_workspace_packages(&ws_inv, None).unwrap());
    assert!(!rep_inv.passed);
    assert!(rep_inv.violations.iter().any(|v| {
        v.kind == ViolationKind::RingInversion
            && v.detail.contains("pkg_l1_store(L1) -> pkg_l2_service(L2)")
    }));

    // 2. Dependency cycle: pkg_a -> pkg_b -> pkg_a
    let ws_cyc = tmp.write("cyc/Cargo.toml", &ws_manifest_for(&["pkg_a", "pkg_b"]));
    tmp.write_ci_pkg(
        ("cyc", "pkg_a"),
        ("L1", "pkg_b = { path = \"../pkg_b\" }\n"),
        ("", "", "unit-tests"),
        None,
    );
    tmp.write_ci_pkg(
        ("cyc", "pkg_b"),
        ("L1", "pkg_a = { path = \"../pkg_a\" }\n"),
        ("", "", "unit-tests"),
        None,
    );
    let rep_cyc = verify_workspace_graph(&normalize_workspace_packages(&ws_cyc, None).unwrap());
    assert!(!rep_cyc.passed);
    assert!(rep_cyc.violations.iter().any(|v| {
        v.kind == ViolationKind::DependencyCycle
            && v.witness_chain == vec!["pkg_a", "pkg_b", "pkg_a"]
            && v.detail.contains("pkg_a -> pkg_b -> pkg_a")
    }));

    // 3. Transitive forbidden capability: pkg_l0_core -> pkg_l0_helper -> pkg_net_shim ("network-io")
    let ws_cap = tmp.write(
        "cap/Cargo.toml",
        &ws_manifest_for(&["pkg_l0_core", "pkg_l0_helper", "pkg_net_shim"]),
    );
    tmp.write_ci_pkg(
        ("cap", "pkg_l0_core"),
        ("L0", "pkg_l0_helper = { path = \"../pkg_l0_helper\" }\n"),
        ("pure-core", "network-io,host-docker", "unit-tests"),
        None,
    );
    tmp.write_ci_pkg(
        ("cap", "pkg_l0_helper"),
        ("L0", "pkg_net_shim = { path = \"../pkg_net_shim\" }\n"),
        ("codec-helper", "", "unit-tests"),
        None,
    );
    tmp.write_ci_pkg(
        ("cap", "pkg_net_shim"),
        ("L0", ""),
        ("network-io", "", "unit-tests"),
        None,
    );
    let rep_cap = verify_workspace_graph(&normalize_workspace_packages(&ws_cap, None).unwrap());
    assert!(!rep_cap.passed);
    assert!(rep_cap.violations.iter().any(|v| {
        v.kind == ViolationKind::ForbiddenTransitiveCapability
            && v.witness_chain == vec!["pkg_l0_core", "pkg_l0_helper", "pkg_net_shim"]
            && v.detail.contains("network-io")
            && v.detail
                .contains("pkg_l0_core -> pkg_l0_helper -> pkg_net_shim")
    }));
}

#[test]
fn reconcile_positive_single_pr_split_independent_dual_evolution_and_zero_yaml_drift() {
    let tmp = TempDir::new("reconcile-pos");
    let base_ws = seed_four_ring_workspace(&tmp, "base");
    let base_graph = normalize_workspace_packages(&base_ws, None).expect("base graph");
    let baseline_toml = base_graph.to_baseline_toml();
    let baseline_path = tmp.write("trusted_policy_sha/baseline_graph.toml", &baseline_toml);

    // Positive 1: Single-PR compliant package split (pkg_l1_store -> pkg_l1_store + pkg_l1_btree)
    let split_ws = seed_four_ring_workspace(&tmp, "cand_split");
    tmp.write(
        "cand_split/Cargo.toml",
        &ws_manifest_for(&[
            "pkg_l0_kernel",
            "pkg_l1_btree",
            "pkg_l1_store",
            "pkg_l2_service",
            "pkg_l3_gateway",
        ]),
    );
    tmp.write_ci_pkg(
        ("cand_split", "pkg_l1_btree"),
        ("L1", "l0_alias = { workspace = true }\n"),
        (
            "disk-storage,btree-index",
            "network-io,host-docker",
            "unit-tests,clippy-strict,arch-seam,integration-smoke",
        ),
        Some("pkg_l1_store"),
    );
    tmp.write_ci_pkg(
        ("cand_split", "pkg_l1_store"),
        (
            "L1",
            "l0_alias = { workspace = true }\npkg_l1_btree = { path = \"../pkg_l1_btree\" }\n",
        ),
        (
            "disk-storage",
            "network-io,host-docker",
            "unit-tests,clippy-strict,arch-seam",
        ),
        None,
    );

    let split_cli = Command::new(oasis7_ci_bin())
        .args(["reconcile", "--baseline-graph"])
        .arg(&baseline_path)
        .arg("--candidate-workspace")
        .arg(&split_ws)
        .arg("--json")
        .output()
        .expect("run reconcile on 1-PR compliant split");
    assert!(
        split_cli.status.success(),
        "{}",
        String::from_utf8_lossy(&split_cli.stderr)
    );
    let split_json = String::from_utf8_lossy(&split_cli.stdout);
    assert!(
        split_json.contains("\"passed\": true")
            && split_json.contains("\"package_count\": 5")
            && split_json.contains("\"split_packages\": [\"pkg_l1_btree\"]"),
        "{split_json}"
    );

    // Positive 2: Two independent packages evolve [package.metadata.ci] with 0 central edits & 0 YAML drift
    let policy_path = tmp.write("ci/policy.toml", default_canonical_policy_toml());
    let wf_dir = tmp.path.join(".github/workflows");
    let render_ok = Command::new(oasis7_ci_bin())
        .args(["render-workflows", "--policy"])
        .arg(&policy_path)
        .arg("--out-dir")
        .arg(&wf_dir)
        .output()
        .expect("render baseline workflows");
    assert!(render_ok.status.success());

    let dual_ws = seed_four_ring_workspace(&tmp, "cand_dual");
    tmp.write_ci_pkg(
        ("cand_dual", "pkg_l1_store"),
        ("L1", "l0_alias = { workspace = true }\n"),
        (
            "disk-storage,wal-compaction",
            "network-io,host-docker,wasm-guest",
            "unit-tests,clippy-strict,arch-seam,crash-recovery",
        ),
        None,
    );
    tmp.write_ci_pkg(
        ("cand_dual", "pkg_l3_gateway"),
        ("L3", "pkg_l2_service = { path = \"../pkg_l2_service\" }\n"),
        (
            "network-io,edge-http,rate-limiter",
            "host-docker",
            "unit-tests,integration-smoke,clippy-strict",
        ),
        None,
    );

    let baseline_snap = parse_baseline_graph_toml(&baseline_toml, "baseline").unwrap();
    let dual_rep = reconcile_against_baseline(
        &baseline_snap,
        &normalize_workspace_packages(&dual_ws, None).unwrap(),
    );
    assert!(dual_rep.passed, "{:?}", dual_rep.violations);

    let wf_verify = Command::new(oasis7_ci_bin())
        .args(["verify-workflows", "--check", "--policy"])
        .arg(&policy_path)
        .arg("--workflows-dir")
        .arg(&wf_dir)
        .output()
        .expect("verify-workflows after package metadata evolution");
    assert!(wf_verify.status.success());
}

#[test]
fn reconcile_positive_progressive_ring_migration_from_legacy_to_package_metadata() {
    let tmp = TempDir::new("progressive-mig");

    let ws_s0 = tmp.write(
        "s0/Cargo.toml",
        &ws_manifest_for(&["pkg_l0_kernel", "pkg_l1_store"]),
    );
    tmp.write(
        "s0/packages/pkg_l0_kernel/Cargo.toml",
        "[package]\nname = \"pkg_l0_kernel\"\nversion = \"0.1.0\"\n",
    );
    tmp.write(
        "s0/packages/pkg_l1_store/Cargo.toml",
        "[package]\nname = \"pkg_l1_store\"\nversion = \"0.1.0\"\n\n\
         [dependencies]\npkg_l0_kernel = { path = \"../pkg_l0_kernel\" }\n",
    );
    let legacy_s0 = tmp.write(
        "s0/legacy.toml",
        "schema_version = 1\n\n\
         [package_capabilities.pkg_l0_kernel]\nring = \"L0\"\ncapabilities = [\"pure-core\"]\n\
         forbidden_transitive_capabilities = [\"network-io\"]\nrequired_lanes = [\"unit-tests\", \"arch-seam\"]\n\n\
         [package_capabilities.pkg_l1_store]\nring = \"L1\"\ncapabilities = [\"disk-storage\"]\n\
         forbidden_transitive_capabilities = [\"network-io\"]\nrequired_lanes = [\"unit-tests\", \"clippy-strict\"]\n",
    );

    let g_s0 = normalize_workspace_packages(&ws_s0, Some(&legacy_s0)).expect("step0 legacy");
    assert_eq!((g_s0.migrated_count, g_s0.legacy_count), (0, 2));
    assert_eq!(
        g_s0.packages["pkg_l0_kernel"].source,
        CapabilitySource::LegacyRegistry
    );
    let baseline = parse_baseline_graph_toml(&g_s0.to_baseline_toml(), "s0-base").unwrap();

    // Migrate pkg_l0_kernel to [package.metadata.ci] with legacy tombstone; pkg_l1_store stays legacy
    let ws_s1 = tmp.write(
        "s1/Cargo.toml",
        &ws_manifest_for(&["pkg_l0_kernel", "pkg_l1_store"]),
    );
    tmp.write_ci_pkg(
        ("s1", "pkg_l0_kernel"),
        ("L0", ""),
        ("pure-core", "network-io", "unit-tests,arch-seam"),
        None,
    );
    tmp.write(
        "s1/packages/pkg_l1_store/Cargo.toml",
        "[package]\nname = \"pkg_l1_store\"\nversion = \"0.1.0\"\n\n\
         [dependencies]\npkg_l0_kernel = { path = \"../pkg_l0_kernel\" }\n",
    );
    let legacy_tomb = tmp.write(
        "s1/legacy_tomb.toml",
        "schema_version = 1\n\n[package_capabilities.pkg_l0_kernel]\nmigrated_to_package_metadata = true\n\n\
         [package_capabilities.pkg_l1_store]\nring = \"L1\"\ncapabilities = [\"disk-storage\"]\n\
         forbidden_transitive_capabilities = [\"network-io\"]\nrequired_lanes = [\"unit-tests\", \"clippy-strict\"]\n",
    );
    let g_s1 =
        normalize_workspace_packages(&ws_s1, Some(&legacy_tomb)).expect("tombstone migration");
    assert_eq!((g_s1.migrated_count, g_s1.legacy_count), (1, 1));
    assert_eq!(
        g_s1.packages["pkg_l0_kernel"].source,
        CapabilitySource::PackageMetadata
    );
    assert_eq!(
        g_s1.packages["pkg_l1_store"].source,
        CapabilitySource::LegacyRegistry
    );
    assert_eq!(g_s0.graph_sha256, g_s1.graph_sha256);
    assert!(reconcile_against_baseline(&baseline, &g_s1).passed);

    // Physical removal of migrated package from legacy file also normalizes identically
    let legacy_rem = tmp.write(
        "s1/legacy_rem.toml",
        "schema_version = 1\n\n[package_capabilities.pkg_l1_store]\nring = \"L1\"\n\
         capabilities = [\"disk-storage\"]\nforbidden_transitive_capabilities = [\"network-io\"]\n\
         required_lanes = [\"unit-tests\", \"clippy-strict\"]\n",
    );
    let g_s2 = normalize_workspace_packages(&ws_s1, Some(&legacy_rem)).expect("removed migration");
    assert_eq!(g_s0.graph_sha256, g_s2.graph_sha256);
    assert!(reconcile_against_baseline(&baseline, &g_s2).passed);
}

#[test]
fn reconcile_negative_rejects_self_downgrade_unretired_deletion_and_non_compliant_split() {
    let tmp = TempDir::new("reconcile-neg");
    let base_ws = seed_four_ring_workspace(&tmp, "base");
    let base_graph = normalize_workspace_packages(&base_ws, None).expect("base graph");
    let baseline = parse_baseline_graph_toml(&base_graph.to_baseline_toml(), "baseline").unwrap();

    // Negative 1: Candidate drops required verification lane ("arch-seam") from pkg_l1_store
    let ws_lane = seed_four_ring_workspace(&tmp, "drop_lane");
    tmp.write_ci_pkg(
        ("drop_lane", "pkg_l1_store"),
        ("L1", "l0_alias = { workspace = true }\n"),
        (
            "disk-storage",
            "network-io,host-docker",
            "unit-tests,clippy-strict",
        ),
        None,
    );
    let rep_lane = reconcile_against_baseline(
        &baseline,
        &normalize_workspace_packages(&ws_lane, None).unwrap(),
    );
    assert!(!rep_lane.passed);
    assert!(rep_lane.violations.iter().any(|v| {
        v.kind == ViolationKind::SelfDowngradeRequiredLane
            && v.package == "pkg_l1_store"
            && v.detail.contains("arch-seam")
    }));

    // Negative 2a: Candidate drops forbidden_transitive_capabilities ("host-docker") & escalates ring (L0 -> L1)
    let ws_forbid = seed_four_ring_workspace(&tmp, "drop_forbid");
    tmp.write_ci_pkg(
        ("drop_forbid", "pkg_l0_kernel"),
        ("L1", ""),
        (
            "pure-core",
            "network-io",
            "unit-tests,clippy-strict,arch-seam",
        ),
        None,
    );
    let rep_forbid = reconcile_against_baseline(
        &baseline,
        &normalize_workspace_packages(&ws_forbid, None).unwrap(),
    );
    assert!(!rep_forbid.passed);
    assert!(rep_forbid.violations.iter().any(|v| {
        v.kind == ViolationKind::SelfDowngradeForbiddenCapability
            && v.package == "pkg_l0_kernel"
            && v.detail.contains("host-docker")
    }));
    assert!(rep_forbid.violations.iter().any(|v| {
        v.kind == ViolationKind::SelfDowngradeRingEscalation && v.package == "pkg_l0_kernel"
    }));

    // Negative 2b: Candidate deletes unretired baseline package (pkg_l3_gateway)
    let ws_del = seed_four_ring_workspace(&tmp, "del_unretired");
    tmp.write(
        "del_unretired/Cargo.toml",
        &ws_manifest_for(&["pkg_l0_kernel", "pkg_l1_store", "pkg_l2_service"]),
    );
    let g_del = normalize_workspace_packages(&ws_del, None).unwrap();
    let rep_del = reconcile_against_baseline(&baseline, &g_del);
    assert!(!rep_del.passed);
    assert!(rep_del.violations.iter().any(|v| {
        v.kind == ViolationKind::UnretiredPackageDeleted && v.package == "pkg_l3_gateway"
    }));

    // Authorized retirement in trusted policy_sha baseline passes
    let retired_toml = base_graph.to_baseline_toml().replace(
        "retired_packages = []",
        "retired_packages = [\"pkg_l3_gateway\"]",
    );
    let base_retired = parse_baseline_graph_toml(&retired_toml, "retired-base").unwrap();
    assert!(reconcile_against_baseline(&base_retired, &g_del).passed);

    // Negative 3: Split package (split_from = "pkg_l1_store") sheds parent required lane & forbidden cap
    let ws_bad_split = seed_four_ring_workspace(&tmp, "bad_split");
    tmp.write(
        "bad_split/Cargo.toml",
        &ws_manifest_for(&[
            "pkg_l0_kernel",
            "pkg_l1_leaky_sub",
            "pkg_l1_store",
            "pkg_l2_service",
            "pkg_l3_gateway",
        ]),
    );
    tmp.write_ci_pkg(
        ("bad_split", "pkg_l1_leaky_sub"),
        ("L2", ""),
        ("disk-storage", "network-io", "unit-tests"),
        Some("pkg_l1_store"),
    );
    let rep_bad_split = reconcile_against_baseline(
        &baseline,
        &normalize_workspace_packages(&ws_bad_split, None).unwrap(),
    );
    assert!(!rep_bad_split.passed);
    for expected in [
        ViolationKind::SplitLineageRingEscalation,
        ViolationKind::SplitLineageMissingForbiddenCapability,
        ViolationKind::SplitLineageMissingRequiredLane,
    ] {
        assert!(
            rep_bad_split
                .violations
                .iter()
                .any(|v| v.kind == expected && v.package == "pkg_l1_leaky_sub"),
            "missing {expected:?} in {:?}",
            rep_bad_split.violations
        );
    }
}

#[test]
fn live_repo_r1_audit_confirms_zero_business_literals_across_all_graph_reconcile_files() {
    let report = run_r1_audit(&repo_root()).expect("run live-repo R1 audit");
    assert!(report.passed, "R1 audit failed: {:?}", report.violations);
    for expected_file in [
        "tools/oasis7-ci/src/graph_reconcile.rs",
        "tools/oasis7-ci/src/graph_reconcile_cli.rs",
        "tools/oasis7-ci/src/graph_reconcile_model.rs",
        "tools/oasis7-ci/src/graph_reconcile_paths.rs",
        "tools/oasis7-ci/src/graph_reconcile_workspace.rs",
        "tools/oasis7-ci/tests/graph_reconcile_contracts.rs",
        "tools/oasis7-ci/tests/graph_reconcile_security.rs",
    ] {
        assert!(
            report.scanned_files.iter().any(|f| f == expected_file),
            "expected R1 audit to scan '{expected_file}'"
        );
    }
}
