use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use oasis7_ci::planner_cache_dedup::{
    CacheRole, CompileUnitEvidence, ExecutionPlane, Phase3bRolloutFlags, PlannedInvocationCheck,
    deduplicate_invocations, execute_plan, parse_cache_policy, parse_plan_request,
    resolve_cache_identity,
};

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
            "oasis7-ci-p3b-{prefix}-{}-{nanos}-{seq}",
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

const FP_ALPHA: &str = "a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1";
const FP_BETA: &str = "b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2";
const LINUX_CTX: &str = "host:x86_64-unknown-linux-gnu";
const WASM_CTX: &str = "target:wasm32-unknown-unknown";

fn sample_cache_policy_toml(rust_build_digest: &str) -> String {
    format!(
        r#"jobs = [
  {{ job_id = "cache-maintenance", execution_plane = "container", container_image_role = "ci_rust_build" }},
  {{ job_id = "compile-and-artifact-build", execution_plane = "container", container_image_role = "ci_rust_build" }},
  {{ job_id = "inline-fast-lane", execution_plane = "inline-container-gated", container_image_role = "ci_rust_build" }},
  {{ job_id = "runtime-preflight", execution_plane = "container", container_image_role = "ci_runtime" }},
  {{ job_id = "host-docker-runner", execution_plane = "host-docker" }}
]

[images]
ci_runtime = "ghcr.io/example/ci-runtime@sha256:159486c1ab45ed380edc10703af0dd480df377be88d1420aa859cb141677dac6"
ci_rust_build = "ghcr.io/example/ci-rust-build@sha256:{rust_build_digest}"

[[cache_families]]
family_name = "ordinary-workspace-v1"
version_epoch = 1
writer_job = "cache-maintenance"
allowed_reader_jobs = ["compile-and-artifact-build", "inline-fast-lane", "runtime-preflight", "host-docker-runner"]
execution_plane = "container"
container_image_role = "ci_rust_build"
abi_env_keys = ["CARGO_PROFILE", "RUSTC_ABI"]

[[cache_families]]
family_name = "ci-shared-native-trusted-v4"
version_epoch = 4
writer_job = "cache-maintenance"
allowed_reader_jobs = ["compile-and-artifact-build"]
execution_plane = "container"
container_image_role = "ci_rust_build"
abi_env_keys = ["RUSTC_ABI"]
retired = true
"#
    )
}

#[allow(clippy::too_many_arguments)]
fn ev(
    pkg: &str,
    kind: &str,
    target: &str,
    ctx: &str,
    mode: &str,
    profile: &str,
    default_features: bool,
    features: &[&str],
    fp: &str,
) -> CompileUnitEvidence {
    CompileUnitEvidence {
        package_name: pkg.to_string(),
        target_kind: kind.to_string(),
        target_name: target.to_string(),
        compile_context: ctx.to_string(),
        execution_mode: mode.to_string(),
        profile: profile.to_string(),
        default_features,
        active_features: features.iter().map(|s| (*s).to_string()).collect(),
        dep_closure_fingerprint: fp.to_string(),
    }
}

fn lib_ev(mode: &str, profile: &str, feats: &[&str], fp: &str) -> CompileUnitEvidence {
    ev(
        "pkg_core", "lib", "pkg_core", LINUX_CTX, mode, profile, true, feats, fp,
    )
}

fn chk(
    id: &str,
    job: &str,
    is_test: bool,
    satisfies: &[&str],
    evidence: Option<CompileUnitEvidence>,
) -> PlannedInvocationCheck {
    PlannedInvocationCheck {
        check_id: id.to_string(),
        job_id: job.to_string(),
        command: format!("run {id}"),
        is_test_execution: is_test,
        satisfies_modes: satisfies.iter().map(|s| (*s).to_string()).collect(),
        evidence,
        satisfied_by: None,
        identity_sha256: None,
    }
}

#[test]
fn phase3b_rollout_switches_default_false_and_cutover_independently() {
    let raw_req = format!(
        r#"changed_files = ["packages/pkg_core/src/lib.rs"]
packages = [{{ name = "pkg_core", path_prefix = "packages/pkg_core", ring = "L0", groups = ["rust_required"] }}]

[[invocation_checks]]
check_id = "primary-check"
job_id = "compile-and-artifact-build"
evidence = {{ package_name = "pkg_core", target_kind = "lib", target_name = "pkg_core", compile_context = "{LINUX_CTX}", execution_mode = "cargo-check", profile = "test", default_features = true, active_features = ["std"], dep_closure_fingerprint = "{FP_ALPHA}" }}

[[invocation_checks]]
check_id = "redundant-arch-check"
job_id = "rust-architecture"
evidence = {{ package_name = "pkg_core", target_kind = "lib", target_name = "pkg_core", compile_context = "{LINUX_CTX}", execution_mode = "cargo-check", profile = "test", default_features = true, active_features = ["std"], dep_closure_fingerprint = "{FP_ALPHA}" }}
"#
    );

    let req = parse_plan_request(&raw_req).expect("parse request without [phase3b_flags]");
    assert_eq!(req.flags, Phase3bRolloutFlags::default());
    assert!(!req.flags.enable_inline_container_cache);
    assert!(!req.flags.enable_rust_planner);
    assert!(!req.flags.enable_evidence_compile_dedup);

    let base_res = execute_plan(&req, None).expect("baseline dark plan");
    assert_eq!(base_res.ordinary_execution, "baseline-inline");
    assert_eq!(base_res.authority_mode, "shadow-advisory");
    assert!(!base_res.active_cutover);
    assert_eq!(base_res.dedup.deduped_count, 0);
    assert_eq!(base_res.dedup.retained_count, 2);
    assert_eq!(base_res.lane_placements[0].container_mode, "baseline");

    let container_only = execute_plan(
        &req,
        Some(Phase3bRolloutFlags {
            enable_inline_container_cache: true,
            ..Phase3bRolloutFlags::default()
        }),
    )
    .expect("container-only cutover");
    assert_eq!(container_only.ordinary_execution, "prebuilt-container");
    assert_eq!(
        container_only.lane_placements[0].container_mode,
        "prebuilt-container"
    );
    assert_eq!(
        container_only.lane_placements[0].container_user.as_deref(),
        Some("1001:1001")
    );
    assert!(!container_only.active_cutover && container_only.dedup.deduped_count == 0);

    let planner_only = execute_plan(
        &req,
        Some(Phase3bRolloutFlags {
            enable_rust_planner: true,
            ..Phase3bRolloutFlags::default()
        }),
    )
    .expect("planner-only cutover");
    assert!(planner_only.active_cutover);
    assert_eq!(planner_only.authority_mode, "rust-authoritative");
    assert_eq!(planner_only.ordinary_execution, "baseline-inline");
    assert_eq!(planner_only.dedup.deduped_count, 0);

    let dedup_only = execute_plan(
        &req,
        Some(Phase3bRolloutFlags {
            enable_evidence_compile_dedup: true,
            ..Phase3bRolloutFlags::default()
        }),
    )
    .expect("dedup-only cutover");
    assert_eq!(dedup_only.dedup.deduped_count, 1);
    assert_eq!(dedup_only.dedup.retained_count, 1);
    assert_eq!(dedup_only.ordinary_execution, "baseline-inline");
    assert!(!dedup_only.active_cutover);
}

#[test]
fn r2_cache_identity_pairing_noise_immunity_rotation_and_negative_guards() {
    let digest_a = "259486c1ab45ed380edc10703af0dd480df377be88d1420aa859cb141677dac6";
    let digest_b = "999486c1ab45ed380edc10703af0dd480df377be88d1420aa859cb141677dac6";
    let tmp = TempDir::new("r2-cache");
    let pol_a_path = tmp.write("policy_a.toml", &sample_cache_policy_toml(digest_a));
    let pol_b_path = tmp.write("policy_b.toml", &sample_cache_policy_toml(digest_b));

    let writer_out = Command::new(oasis7_ci_bin())
        .arg("cache-identity")
        .arg("--policy")
        .arg(&pol_a_path)
        .args([
            "--family",
            "ordinary-workspace-v1",
            "--role",
            "writer",
            "--job",
            "cache-maintenance",
            "--abi-env",
            "RUSTC_ABI=1.86.0-linux-gnu",
            "--abi-env",
            "CARGO_PROFILE=test",
            "--abi-env",
            "NON_ABI_SCRIPT_SHA=aaa111",
            "--json",
        ])
        .output()
        .expect("run writer cache-identity");
    assert!(writer_out.status.success());

    let reader_out = Command::new(oasis7_ci_bin())
        .arg("cache-identity")
        .arg("--policy")
        .arg(&pol_a_path)
        .args([
            "--family",
            "ordinary-workspace-v1",
            "--role",
            "reader",
            "--job",
            "compile-and-artifact-build",
            "--abi-env",
            "CARGO_PROFILE=test",
            "--abi-env",
            "RUSTC_ABI=1.86.0-linux-gnu",
            "--abi-env",
            "NON_ABI_SCRIPT_SHA=zzz999",
            "--abi-env",
            "PKG_CONFIG_PATH=/host/pkgconfig",
            "--abi-env",
            "DOC_EDIT_COMMENT=changed",
            "--json",
        ])
        .output()
        .expect("run reader cache-identity");
    assert!(reader_out.status.success());

    let pol_a = parse_cache_policy(&sample_cache_policy_toml(digest_a)).expect("parse policy a");
    let pol_b = parse_cache_policy(&sample_cache_policy_toml(digest_b)).expect("parse policy b");
    let mut env_w = BTreeMap::from([
        ("RUSTC_ABI".to_string(), "1.86.0-linux-gnu".to_string()),
        ("CARGO_PROFILE".to_string(), "test".to_string()),
        ("WORKFLOW_COMMENT".to_string(), "v1".to_string()),
    ]);
    let env_r = BTreeMap::from([
        ("RUSTC_ABI".to_string(), "1.86.0-linux-gnu".to_string()),
        ("CARGO_PROFILE".to_string(), "test".to_string()),
        ("WORKFLOW_COMMENT".to_string(), "v2-different".to_string()),
        ("SCRIPT_HELPER_HASH".to_string(), "noise".to_string()),
    ]);
    let fam = "ordinary-workspace-v1";
    let w_id = resolve_cache_identity(
        &pol_a,
        fam,
        CacheRole::Writer,
        "cache-maintenance",
        None,
        None,
        &env_w,
        None,
    )
    .expect("writer id");
    let r_id = resolve_cache_identity(
        &pol_a,
        fam,
        CacheRole::Reader,
        "compile-and-artifact-build",
        None,
        None,
        &env_r,
        None,
    )
    .expect("reader id");
    assert_eq!(w_id.cache_key, r_id.cache_key);
    assert_eq!(w_id.restore_prefix, r_id.restore_prefix);
    assert!(w_id.save_allowed && !r_id.save_allowed);
    assert!(w_id.cold_cache_safe && r_id.cold_cache_safe);
    assert!(String::from_utf8_lossy(&writer_out.stdout).contains(&w_id.cache_key));
    assert!(String::from_utf8_lossy(&reader_out.stdout).contains(&r_id.cache_key));

    // ABI env change rotates key; image @sha256 change rotates both restore_prefix and key.
    env_w.insert("RUSTC_ABI".to_string(), "1.87.0-linux-gnu".to_string());
    let rotated_abi = resolve_cache_identity(
        &pol_a,
        fam,
        CacheRole::Writer,
        "cache-maintenance",
        None,
        None,
        &env_w,
        None,
    )
    .expect("rotated abi");
    assert_ne!(w_id.cache_key, rotated_abi.cache_key);

    let rotated_img_cli = Command::new(oasis7_ci_bin())
        .arg("cache-identity")
        .arg("--policy")
        .arg(&pol_b_path)
        .args([
            "--family",
            fam,
            "--role",
            "writer",
            "--job",
            "cache-maintenance",
            "--abi-env",
            "RUSTC_ABI=1.86.0-linux-gnu",
            "--abi-env",
            "CARGO_PROFILE=test",
        ])
        .output()
        .expect("rotated image cli");
    assert!(rotated_img_cli.status.success());
    let rotated_img = resolve_cache_identity(
        &pol_b,
        fam,
        CacheRole::Writer,
        "cache-maintenance",
        None,
        None,
        &env_r,
        None,
    )
    .expect("rotated img");
    assert_ne!(w_id.restore_prefix, rotated_img.restore_prefix);
    assert_ne!(w_id.cache_key, rotated_img.cache_key);

    // Negative guards: cross-plane host-docker, gated inline while false, unauthorized writer/reader,
    // image-role mismatch, and retired zombie v4 cache family.
    let err_plane = resolve_cache_identity(
        &pol_a,
        fam,
        CacheRole::Reader,
        "host-docker-runner",
        None,
        None,
        &env_r,
        None,
    )
    .expect_err("host-docker reading container family must fail");
    assert!(err_plane.contains("cross-plane"), "{err_plane}");

    assert!(
        resolve_cache_identity(
            &pol_a,
            fam,
            CacheRole::Reader,
            "inline-fast-lane",
            None,
            None,
            &env_r,
            None,
        )
        .is_err()
    );
    let inline_paired = resolve_cache_identity(
        &pol_a,
        fam,
        CacheRole::Reader,
        "inline-fast-lane",
        None,
        None,
        &env_r,
        Some(Phase3bRolloutFlags {
            enable_inline_container_cache: true,
            ..Phase3bRolloutFlags::default()
        }),
    )
    .expect("inline job pairs once inline container flag is enabled");
    assert_eq!(inline_paired.cache_key, w_id.cache_key);

    let err_writer = resolve_cache_identity(
        &pol_a,
        fam,
        CacheRole::Writer,
        "compile-and-artifact-build",
        None,
        None,
        &env_r,
        None,
    )
    .expect_err("unauthorized writer");
    assert!(
        err_writer.contains("not the authorized writer"),
        "{err_writer}"
    );

    let err_reader = resolve_cache_identity(
        &pol_a,
        fam,
        CacheRole::Reader,
        "cache-maintenance",
        None,
        None,
        &env_r,
        None,
    )
    .expect_err("unauthorized reader");
    assert!(err_reader.contains("allowed_reader_jobs"), "{err_reader}");

    let err_img = resolve_cache_identity(
        &pol_a,
        fam,
        CacheRole::Reader,
        "runtime-preflight",
        None,
        None,
        &env_r,
        None,
    )
    .expect_err("mismatched image role");
    assert!(err_img.contains("image-role mismatch"), "{err_img}");

    let err_retired = resolve_cache_identity(
        &pol_a,
        "ci-shared-native-trusted-v4",
        CacheRole::Reader,
        "compile-and-artifact-build",
        Some(ExecutionPlane::Container),
        Some("ci_rust_build"),
        &env_r,
        None,
    )
    .expect_err("retired v4 cache");
    assert!(err_retired.contains("retired"), "{err_retired}");
}

#[test]
fn r3_compile_dedup_missing_evidence_negative_isolation_and_single_pkg_budget() {
    let dedup_on = Phase3bRolloutFlags {
        enable_evidence_compile_dedup: true,
        ..Phase3bRolloutFlags::default()
    };

    // 1. Missing evidence (None), empty fingerprint, or wildcard target NEVER deduplicate.
    let incomplete_checks = vec![
        chk("no-ev-1", "job-a", false, &[], None),
        chk("no-ev-2", "job-b", false, &[], None),
        chk(
            "empty-fp",
            "job-c",
            false,
            &[],
            Some(lib_ev("cargo-check", "test", &["std"], "")),
        ),
        chk(
            "wildcard-target",
            "job-d",
            false,
            &[],
            Some(ev(
                "pkg_core",
                "lib",
                "*",
                LINUX_CTX,
                "cargo-check",
                "test",
                true,
                &["std"],
                FP_ALPHA,
            )),
        ),
        chk(
            "valid-check",
            "job-e",
            false,
            &[],
            Some(lib_ev("cargo-check", "test", &["std"], FP_ALPHA)),
        ),
    ];
    let inc_res = deduplicate_invocations(&incomplete_checks, dedup_on);
    assert_eq!(inc_res.deduped_count, 0);
    assert_eq!(inc_res.retained_count, 5);

    // 2. #8812/#8833/#8663 negative isolation matrix & test-execution protection.
    let base_ev = lib_ev("cargo-check", "test", &["std"], FP_ALPHA);
    let distinct_checks = vec![
        chk(
            "base-compile-check",
            "job-1",
            false,
            &["cargo-test-run"],
            Some(base_ev.clone()),
        ),
        chk(
            "diff-features",
            "job-2",
            false,
            &[],
            Some(lib_ev(
                "cargo-check",
                "test",
                &["std", "policy_supplement"],
                FP_ALPHA,
            )),
        ),
        chk(
            "diff-default-features",
            "job-3",
            false,
            &[],
            Some(ev(
                "pkg_core",
                "lib",
                "pkg_core",
                LINUX_CTX,
                "cargo-check",
                "test",
                false,
                &["std"],
                FP_ALPHA,
            )),
        ),
        chk(
            "diff-profile",
            "job-4",
            false,
            &[],
            Some(lib_ev("cargo-check", "dev", &["std"], FP_ALPHA)),
        ),
        chk(
            "diff-context-wasm",
            "job-5",
            false,
            &[],
            Some(ev(
                "pkg_core",
                "lib",
                "pkg_core",
                WASM_CTX,
                "cargo-check",
                "test",
                true,
                &["std"],
                FP_ALPHA,
            )),
        ),
        chk(
            "diff-target-kind",
            "job-6",
            false,
            &[],
            Some(ev(
                "pkg_core",
                "test",
                "pkg_core",
                LINUX_CTX,
                "cargo-check",
                "test",
                true,
                &["std"],
                FP_ALPHA,
            )),
        ),
        chk(
            "diff-target-name",
            "job-7",
            false,
            &[],
            Some(ev(
                "pkg_core",
                "test",
                "integ_other",
                LINUX_CTX,
                "cargo-check",
                "test",
                true,
                &["std"],
                FP_ALPHA,
            )),
        ),
        chk(
            "diff-fingerprint",
            "job-8",
            false,
            &[],
            Some(lib_ev("cargo-check", "test", &["std"], FP_BETA)),
        ),
        chk(
            "real-test-execution",
            "job-9",
            true,
            &[],
            Some(lib_ev("cargo-test-run", "test", &["std"], FP_ALPHA)),
        ),
    ];
    let iso_res = deduplicate_invocations(&distinct_checks, dedup_on);
    assert_eq!(iso_res.deduped_count, 0);
    assert!(
        iso_res
            .checks
            .iter()
            .find(|c| c.check_id == "real-test-execution")
            .unwrap()
            .satisfied_by
            .is_none()
    );

    // 3. Single-package change with complete evidence deduplicates 7 checks -> <= 4 residual checks.
    let single_pkg_7 = vec![
        chk(
            "arch-cargo-check-1",
            "rust-architecture",
            false,
            &[],
            Some(base_ev.clone()),
        ),
        chk(
            "test-build-no-run",
            "compile-and-artifact-build",
            false,
            &["cargo-check"],
            Some(lib_ev("cargo-test-no-run", "test", &["std"], FP_ALPHA)),
        ),
        chk(
            "unit-test-run",
            "targeted-sharded-execution",
            true,
            &["cargo-test-no-run", "cargo-check"],
            Some(lib_ev("cargo-test-run", "test", &["std"], FP_ALPHA)),
        ),
        chk(
            "primary-clippy-strict",
            "compile-and-artifact-build",
            false,
            &["cargo-check"],
            Some(lib_ev("clippy-driver", "test", &["std"], FP_ALPHA)),
        ),
        chk(
            "arch-clippy-dup",
            "rust-architecture",
            false,
            &[],
            Some(lib_ev("clippy-driver", "test", &["std"], FP_ALPHA)),
        ),
        chk(
            "preflight-cargo-check-dup",
            "fast-preflight",
            false,
            &[],
            Some(base_ev),
        ),
        chk(
            "isolated-policy-supplement",
            "compile-and-artifact-build",
            false,
            &[],
            Some(lib_ev(
                "cargo-check",
                "test",
                &["std", "isolated_supplement"],
                FP_BETA,
            )),
        ),
    ];
    let budget_res = deduplicate_invocations(&single_pkg_7, dedup_on);
    assert_eq!(budget_res.original_count, 7);
    assert!(budget_res.retained_count <= 4);
    assert_eq!(budget_res.retained_count, 3);
    assert_eq!(budget_res.deduped_count, 4);
    for r in &budget_res.receipts {
        assert_eq!(r.unit_equivalence_sha256.len(), 64);
        assert_eq!(r.consumer_identity_sha256.len(), 64);
        assert_eq!(r.provider_identity_sha256.len(), 64);
    }
}
