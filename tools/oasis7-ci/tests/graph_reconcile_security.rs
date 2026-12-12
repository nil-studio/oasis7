use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use oasis7_ci::graph_reconcile::{
    ViolationKind, reconcile_against_baseline, verify_workspace_graph,
};
use oasis7_ci::graph_reconcile_model::{normalize_workspace_packages, parse_baseline_graph_toml};

static SEC_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(prefix: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = SEC_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "oasis7-ci-graph-sec-{prefix}-{}-{nanos}-{seq}",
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

    fn write_pkg(
        &self,
        loc: (&str, &str),
        ring_deps: (&str, &str),
        ci_csv: (&str, &str, &str),
        split_from: Option<&str>,
    ) -> PathBuf {
        let (sub, name) = loc;
        let (ring, extra_sections) = ring_deps;
        let (caps_csv, forbidden_csv, lanes_csv) = ci_csv;
        let to_arr = |csv: &str| {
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
             {extra_sections}\n\
             [package.metadata.ci]\nschema_version = 1\nring = \"{ring}\"\n\
             capabilities = [{}]\nforbidden_transitive_capabilities = [{}]\n\
             required_lanes = [{}]\n{split_line}",
            to_arr(caps_csv),
            to_arr(forbidden_csv),
            to_arr(lanes_csv),
        );
        self.write(&format!("{sub}/packages/{name}/Cargo.toml"), &body)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[test]
fn p1_1_workspace_true_with_package_override_resolves_edge_and_catches_ring_bypass() {
    let tmp = TempDir::new("p1-1");
    let ws = tmp.write(
        "ws/Cargo.toml",
        "[workspace]\n\
         members = [\"packages/pkg_l0_pure\", \"packages/pkg_l2_gw\"]\n\
         resolver = \"2\"\n\n\
         [workspace.dependencies]\n\
         serde = \"1.0\"\n\
         gw_ws = { path = \"packages/pkg_l2_gw\", package = \"pkg_l2_gw\" }\n",
    );
    // Member uses alias `serde = { workspace = true, package = "gw_ws" }` trying to mask L0 -> L2 edge!
    tmp.write_pkg(
        ("ws", "pkg_l0_pure"),
        (
            "L0",
            "[dependencies]\nserde = { workspace = true, package = \"gw_ws\" }\n",
        ),
        ("pure-core", "network-io", "unit-tests"),
        None,
    );
    tmp.write_pkg(
        ("ws", "pkg_l2_gw"),
        ("L2", "[dependencies]\n"),
        ("network-io", "", "unit-tests"),
        None,
    );

    let graph = normalize_workspace_packages(&ws, None).expect("normalize ws=true+package");
    assert!(
        graph.packages["pkg_l0_pure"]
            .normal_build_deps
            .contains("pkg_l2_gw"),
        "expected lookup key 'gw_ws' to resolve dependency edge to pkg_l2_gw"
    );
    let rep = verify_workspace_graph(&graph);
    assert!(!rep.passed);
    assert!(
        rep.violations
            .iter()
            .any(|v| v.kind == ViolationKind::RingInversion)
    );
    assert!(
        rep.violations
            .iter()
            .any(|v| v.kind == ViolationKind::ForbiddenTransitiveCapability)
    );

    // Invalid combo: workspace = true + local path override must fail closed
    tmp.write_pkg(
        ("ws", "pkg_l0_pure"),
        (
            "L0",
            "[dependencies]\ngw_ws = { workspace = true, path = \"../pkg_l2_gw\" }\n",
        ),
        ("pure-core", "", "unit-tests"),
        None,
    );
    let err = normalize_workspace_packages(&ws, None)
        .expect_err("workspace = true with path must fail closed");
    assert!(err.contains("must not specify a local 'path'"), "{err}");
}

#[test]
fn p1_2_rejects_unilateral_capabilities_tag_erasure_unless_trusted_baseline_permits() {
    let tmp = TempDir::new("p1-2");
    let ws = tmp.write(
        "ws/Cargo.toml",
        "[workspace]\nmembers = [\"packages/pkg_l0_pure\", \"packages/pkg_l1_net_adapter\"]\n",
    );
    tmp.write_pkg(
        ("ws", "pkg_l0_pure"),
        ("L0", "[dependencies]\n"),
        ("pure-core", "network-io", "unit-tests,arch-seam"),
        None,
    );
    tmp.write_pkg(
        ("ws", "pkg_l1_net_adapter"),
        ("L1", "[dependencies]\n"),
        ("network-io,adapter", "", "unit-tests"),
        None,
    );

    let base_graph = normalize_workspace_packages(&ws, None).unwrap();
    let baseline = parse_baseline_graph_toml(&base_graph.to_baseline_toml(), "base").unwrap();

    // Candidate strips "network-io" from pkg_l1_net_adapter capabilities to smuggle it into L0
    let cand_ws = tmp.write(
        "cand/Cargo.toml",
        "[workspace]\nmembers = [\"packages/pkg_l0_pure\", \"packages/pkg_l1_net_adapter\"]\n",
    );
    tmp.write_pkg(
        ("cand", "pkg_l0_pure"),
        (
            "L0",
            "[dependencies]\npkg_l1_net_adapter = { path = \"../pkg_l1_net_adapter\" }\n",
        ),
        ("pure-core", "network-io", "unit-tests,arch-seam"),
        None,
    );
    tmp.write_pkg(
        ("cand", "pkg_l1_net_adapter"),
        ("L0", "[dependencies]\n"),
        ("adapter", "", "unit-tests"),
        None,
    );

    let cand_graph = normalize_workspace_packages(&cand_ws, None).unwrap();
    let rep = reconcile_against_baseline(&baseline, &cand_graph);
    assert!(!rep.passed);
    assert!(
        rep.violations.iter().any(|v| {
            v.kind == ViolationKind::SelfDowngradeCapability
                && v.package == "pkg_l1_net_adapter"
                && v.detail.contains("network-io")
        }),
        "expected SelfDowngradeCapability on erased 'network-io', got: {:?}",
        rep.violations
    );

    // Trusted policy_sha downgrade permit explicitly authorizing capability drop succeeds
    let cand_no_edge_ws = tmp.write(
        "cand_ok/Cargo.toml",
        "[workspace]\nmembers = [\"packages/pkg_l0_pure\", \"packages/pkg_l1_net_adapter\"]\n",
    );
    tmp.write_pkg(
        ("cand_ok", "pkg_l0_pure"),
        ("L0", "[dependencies]\n"),
        ("pure-core", "network-io", "unit-tests,arch-seam"),
        None,
    );
    tmp.write_pkg(
        ("cand_ok", "pkg_l1_net_adapter"),
        ("L1", "[dependencies]\n"),
        ("adapter", "", "unit-tests"),
        None,
    );
    let permitted_toml = format!(
        "{}\n[downgrade_permits.pkg_l1_net_adapter]\nallowed_dropped_capabilities = [\"network-io\"]\n",
        base_graph.to_baseline_toml()
    );
    let permitted_base = parse_baseline_graph_toml(&permitted_toml, "permitted").unwrap();
    let cand_ok_graph = normalize_workspace_packages(&cand_no_edge_ws, None).unwrap();
    assert!(reconcile_against_baseline(&permitted_base, &cand_ok_graph).passed);
}

#[test]
fn p1_3_target_cfg_deps_underscore_tables_member_vendor_spoofed_path_and_patch_smuggling() {
    let tmp = TempDir::new("p1-3");

    // 1. [target.'cfg(unix)'.dependencies] ring inversion & forbidden capability caught
    let ws_t = tmp.write(
        "tcfg/Cargo.toml",
        "[workspace]\nmembers = [\"packages/pkg_l0_a\", \"packages/pkg_l2_b\"]\n",
    );
    tmp.write_pkg(
        ("tcfg", "pkg_l0_a"),
        (
            "L0",
            "[target.'cfg(unix)'.dependencies]\npkg_l2_b = { path = \"../pkg_l2_b\" }\n",
        ),
        ("pure-core", "host-docker", "unit-tests"),
        None,
    );
    tmp.write_pkg(
        ("tcfg", "pkg_l2_b"),
        ("L2", "[dependencies]\n"),
        ("host-docker", "", "unit-tests"),
        None,
    );
    let rep_t = verify_workspace_graph(&normalize_workspace_packages(&ws_t, None).unwrap());
    assert!(!rep_t.passed);
    assert!(
        rep_t
            .violations
            .iter()
            .any(|v| v.kind == ViolationKind::RingInversion)
    );
    assert!(
        rep_t
            .violations
            .iter()
            .any(|v| v.kind == ViolationKind::ForbiddenTransitiveCapability)
    );

    // 2. Deprecated [build_dependencies], [dev_dependencies], [replace], and member [patch] rejected
    for (sub, bad_section) in [
        ("u_bdep", "[build_dependencies]\nx = \"1.0\""),
        ("u_ddep", "[dev_dependencies]\nx = \"1.0\""),
        (
            "u_tdep",
            "[target.'cfg(unix)'.build_dependencies]\nx = \"1.0\"",
        ),
        ("u_rep", "[replace]\n\"x:1.0.0\" = { path = \"vendor/x\" }"),
        (
            "u_mpatch",
            "[patch.crates-io]\nx = { path = \"../../vendor/x\" }",
        ),
    ] {
        let m = tmp.write(
            &format!("{sub}/Cargo.toml"),
            "[workspace]\nmembers = [\"packages/pkg_one\"]\nexclude = [\"vendor/x\"]\n",
        );
        tmp.write_pkg(
            (sub, "pkg_one"),
            ("L0", bad_section),
            ("pure-core", "", "unit-tests"),
            None,
        );
        assert!(
            normalize_workspace_packages(&m, None).is_err(),
            "expected '{bad_section}' in {sub} to fail closed"
        );
    }

    // 3. Member-relative `path = "vendor/evil"` smuggling rejected (resolves to packages/pkg_a/vendor/evil)
    let ws_mv = tmp.write(
        "mv/Cargo.toml",
        "[workspace]\nmembers = [\"packages/pkg_a\"]\nexclude = [\"vendor/evil\"]\n",
    );
    tmp.write_pkg(
        ("mv", "pkg_a"),
        ("L0", "[dependencies]\nevil = { path = \"vendor/evil\" }\n"),
        ("pure-core", "", "unit-tests"),
        None,
    );
    let err_mv = normalize_workspace_packages(&ws_mv, None).unwrap_err();
    assert!(
        err_mv.contains("packages/pkg_a/vendor/evil"),
        "expected member-relative vendor path rejection, got: {err_mv}"
    );

    // 4. Spoofed local_path on a registered workspace package name rejected
    let ws_sp = tmp.write(
        "spoof/Cargo.toml",
        "[workspace]\nmembers = [\"packages/pkg_a\", \"packages/pkg_b\"]\n",
    );
    tmp.write_pkg(
        ("spoof", "pkg_a"),
        (
            "L1",
            "[dependencies]\nspoof_b = { package = \"pkg_b\", path = \"../shadow_unregistered_b\" }\n",
        ),
        ("", "", "unit-tests"),
        None,
    );
    tmp.write_pkg(
        ("spoof", "pkg_b"),
        ("L0", "[dependencies]\n"),
        ("pure-core", "", "unit-tests"),
        None,
    );
    let err_sp = normalize_workspace_packages(&ws_sp, None).unwrap_err();
    assert!(
        err_sp.contains("mismatching registered [workspace].members path"),
        "{err_sp}"
    );

    // 5. Root [patch.crates-io] smuggling without [workspace].exclude rejected; with exclude passes!
    let ws_p_bad = tmp.write(
        "p_bad/Cargo.toml",
        "[workspace]\nmembers = [\"packages/pkg_a\"]\n\n\
         [patch.crates-io]\next_dep = { path = \"vendor/ext_dep\" }\n",
    );
    tmp.write_pkg(
        ("p_bad", "pkg_a"),
        ("L0", "[dependencies]\next_dep = \"0.1\"\n"),
        ("pure-core", "", "unit-tests"),
        None,
    );
    let err_pb = normalize_workspace_packages(&ws_p_bad, None).unwrap_err();
    assert!(err_pb.contains("[workspace].exclude"), "{err_pb}");

    let ws_p_ok = tmp.write(
        "p_ok/Cargo.toml",
        "[workspace]\nmembers = [\"packages/pkg_a\"]\nexclude = [\"vendor/ext_dep\"]\n\n\
         [patch.crates-io]\next_dep = { path = \"vendor/ext_dep\" }\n",
    );
    tmp.write_pkg(
        ("p_ok", "pkg_a"),
        (
            "L0",
            "[dependencies]\next_dep = { path = \"../../vendor/ext_dep\" }\n",
        ),
        ("pure-core", "", "unit-tests"),
        None,
    );
    assert!(normalize_workspace_packages(&ws_p_ok, None).is_ok());
}

#[test]
fn p1_4_rejects_intermediate_directory_symlinks_and_bracket_or_brace_globs() {
    let tmp = TempDir::new("p1-4");

    // 1. Bracket [a] and brace {a,b} globs in [workspace].members rejected
    for bad_glob in ["packages/pkg_[a]", "packages/{pkg_a,pkg_b}"] {
        let ws_g = tmp.write(
            "glob/Cargo.toml",
            &format!("[workspace]\nmembers = [\"{bad_glob}\"]\n"),
        );
        let err = normalize_workspace_packages(&ws_g, None).unwrap_err();
        assert!(err.contains("without globs"), "{err}");
    }

    // 2. Intermediate directory symlink under workspace root rejected before reading Cargo.toml
    let outside_real = tmp.path.join("outside_real_pkg");
    fs::create_dir_all(&outside_real).unwrap();
    fs::write(
        outside_real.join("Cargo.toml"),
        "[package]\nname = \"pkg_sym\"\nversion = \"0.1.0\"\n\n\
         [package.metadata.ci]\nring = \"L0\"\nrequired_lanes = [\"unit-tests\"]\n",
    )
    .unwrap();

    let ws_sym = tmp.write(
        "sym_ws/Cargo.toml",
        "[workspace]\nmembers = [\"packages/pkg_sym\"]\n",
    );
    fs::create_dir_all(tmp.path.join("sym_ws/packages")).unwrap();
    symlink(&outside_real, tmp.path.join("sym_ws/packages/pkg_sym")).expect("create dir symlink");

    let err_sym = normalize_workspace_packages(&ws_sym, None)
        .expect_err("intermediate directory symlink must fail closed");
    assert!(
        err_sym.contains("regular non-symlink directory"),
        "{err_sym}"
    );
}

#[test]
fn p2_1_and_p2_2_split_lifecycle_unlabeled_shedding_bogus_lane_and_strict_tombstones() {
    let tmp = TempDir::new("p2-1-2");

    // 1. Strict legacy tombstone rejects shadow ring / required_lanes keys
    let ws_t = tmp.write(
        "tomb/Cargo.toml",
        "[workspace]\nmembers = [\"packages/pkg_a\"]\n",
    );
    tmp.write_pkg(
        ("tomb", "pkg_a"),
        ("L0", "[dependencies]\n"),
        ("pure-core", "", "unit-tests"),
        None,
    );
    let dirty_tomb = tmp.write(
        "tomb/legacy.toml",
        "schema_version = 1\n\n[package_capabilities.pkg_a]\n\
         migrated_to_package_metadata = true\nring = \"L3\"\n",
    );
    let err_tomb = normalize_workspace_packages(&ws_t, Some(&dirty_tomb))
        .expect_err("tombstone with shadow ring key must fail closed");
    assert!(err_tomb.contains("unknown key 'ring'"), "{err_tomb}");

    // 2. InvalidSplitParent when brand-new package references nonexistent baseline parent
    let ws_base = tmp.write(
        "base/Cargo.toml",
        "[workspace]\nmembers = [\"packages/pkg_parent\", \"packages/pkg_prev_split\"]\n",
    );
    tmp.write_pkg(
        ("base", "pkg_parent"),
        ("L1", "[dependencies]\n"),
        ("store", "network-io", "unit-tests,arch-seam"),
        None,
    );
    tmp.write_pkg(
        ("base", "pkg_prev_split"),
        ("L1", "[dependencies]\n"),
        ("store", "network-io", "unit-tests,arch-seam"),
        Some("pkg_parent"),
    );
    let base_graph = normalize_workspace_packages(&ws_base, None).unwrap();
    let baseline = parse_baseline_graph_toml(&base_graph.to_baseline_toml(), "base").unwrap();

    let ws_bad_parent = tmp.write(
        "bad_p/Cargo.toml",
        "[workspace]\nmembers = [\"packages/pkg_parent\", \"packages/pkg_prev_split\", \"packages/pkg_orphan\"]\n",
    );
    tmp.write_pkg(
        ("bad_p", "pkg_parent"),
        ("L1", "[dependencies]\n"),
        ("store", "network-io", "unit-tests,arch-seam"),
        None,
    );
    tmp.write_pkg(
        ("bad_p", "pkg_prev_split"),
        ("L1", "[dependencies]\n"),
        ("store", "network-io", "unit-tests,arch-seam"),
        Some("pkg_parent"),
    );
    tmp.write_pkg(
        ("bad_p", "pkg_orphan"),
        ("L0", "[dependencies]\n"),
        ("store", "network-io", "unit-tests,arch-seam"),
        Some("pkg_nonexistent"),
    );
    let rep_bp = reconcile_against_baseline(
        &baseline,
        &normalize_workspace_packages(&ws_bad_parent, None).unwrap(),
    );
    assert!(!rep_bp.passed);
    assert!(
        rep_bp
            .violations
            .iter()
            .any(|v| v.kind == ViolationKind::InvalidSplitParent && v.package == "pkg_orphan")
    );

    // 3. Post-merge parent retirement: retiring & removing pkg_parent from baseline in a later PR
    // does NOT break already-baselined pkg_prev_split still carrying split_from = "pkg_parent",
    // and split_packages only lists newly introduced split packages (empty here)!
    let post_retire_base_toml = "schema_version = 1\nretired_packages = [\"pkg_parent\"]\n\n\
        [package_capabilities.pkg_prev_split]\nring = \"L1\"\ncapabilities = [\"store\"]\n\
        forbidden_transitive_capabilities = [\"network-io\"]\n\
        required_lanes = [\"unit-tests\", \"arch-seam\"]\nsplit_from = \"pkg_parent\"\n";
    let post_retire_base =
        parse_baseline_graph_toml(post_retire_base_toml, "post-retire-base").unwrap();
    let ws_after_retire = tmp.write(
        "after_ret/Cargo.toml",
        "[workspace]\nmembers = [\"packages/pkg_prev_split\"]\n",
    );
    tmp.write_pkg(
        ("after_ret", "pkg_prev_split"),
        ("L1", "[dependencies]\n"),
        ("store", "network-io", "unit-tests,arch-seam"),
        Some("pkg_parent"),
    );
    let rep_after = reconcile_against_baseline(
        &post_retire_base,
        &normalize_workspace_packages(&ws_after_retire, None).unwrap(),
    );
    assert!(rep_after.passed, "{:?}", rep_after.violations);
    assert!(rep_after.split_packages.is_empty());

    // Mutating split_from on an already-baselined package is rejected
    tmp.write_pkg(
        ("after_ret", "pkg_prev_split"),
        ("L1", "[dependencies]\n"),
        ("store", "network-io", "unit-tests,arch-seam"),
        Some("pkg_other"),
    );
    let rep_mut = reconcile_against_baseline(
        &post_retire_base,
        &normalize_workspace_packages(&ws_after_retire, None).unwrap(),
    );
    assert!(
        rep_mut
            .violations
            .iter()
            .any(|v| v.kind == ViolationKind::BaselineSplitFromMutated)
    );

    // 4. Unlabeled split-child obligation shedding (pkg_parent -> pkg_new_unlabeled omitting arch-seam & network-io)
    // AND bogus unrecognized lane ("noop-bogus") on brand-new package rejected!
    let ws_shed = tmp.write(
        "shed/Cargo.toml",
        "[workspace]\nmembers = [\"packages/pkg_parent\", \"packages/pkg_prev_split\", \"packages/pkg_unlabeled\", \"packages/pkg_bogus\"]\n",
    );
    tmp.write_pkg(
        ("shed", "pkg_parent"),
        (
            "L1",
            "[dependencies]\npkg_unlabeled = { path = \"../pkg_unlabeled\" }\n",
        ),
        ("store", "network-io", "unit-tests,arch-seam"),
        None,
    );
    tmp.write_pkg(
        ("shed", "pkg_prev_split"),
        ("L1", "[dependencies]\n"),
        ("store", "network-io", "unit-tests,arch-seam"),
        Some("pkg_parent"),
    );
    tmp.write_pkg(
        ("shed", "pkg_unlabeled"),
        ("L1", "[dependencies]\n"),
        ("store", "", "unit-tests"),
        None,
    );
    tmp.write_pkg(
        ("shed", "pkg_bogus"),
        ("L0", "[dependencies]\n"),
        ("pure", "", "noop-bogus"),
        None,
    );
    let rep_shed = reconcile_against_baseline(
        &baseline,
        &normalize_workspace_packages(&ws_shed, None).unwrap(),
    );
    assert!(!rep_shed.passed);
    assert!(rep_shed.violations.iter().any(|v| {
        v.kind == ViolationKind::UnlabeledSplitObligationShedding && v.package == "pkg_unlabeled"
    }));
    assert!(rep_shed.violations.iter().any(|v| {
        v.kind == ViolationKind::UnrecognizedNewPackageLane
            && v.package == "pkg_bogus"
            && v.detail.contains("noop-bogus")
    }));
}
