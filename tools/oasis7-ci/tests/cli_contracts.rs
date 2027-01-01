mod arch_check_contracts;
#[path = "arch_feature_policy_contracts.rs"]
mod arch_feature_policy_contracts;
mod cache_archive_contracts;
mod cargo_target_cache_cli;
mod execute_lane_contracts;
mod full_result_contracts;
#[path = "graph_reconcile_contracts.rs"]
mod graph_reconcile_contracts;
#[path = "graph_reconcile_security.rs"]
mod graph_reconcile_security;
mod maint_and_compile_gate;
mod phase4_atomic_multicore;
#[path = "plan_projection_contracts.rs"]
mod plan_projection_contracts;
#[path = "planner_cache_dedup_contracts.rs"]
mod planner_cache_dedup_contracts;
#[path = "planner_r4_replay_contracts.rs"]
mod planner_r4_replay_contracts;
#[path = "security_regressions.rs"]
mod security_regressions;
mod test_bundle_contracts;
mod test_bundle_security_and_gate_contracts;
#[path = "tier2_health_contracts.rs"]
mod tier2_health_contracts;
mod verify_gate_contracts;
mod workspace_cache_contracts;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use oasis7_ci::policy::{default_canonical_policy_toml, parse_and_validate_policy};
use oasis7_ci::r1_audit::run_r1_audit;
use oasis7_ci::sha256::sha256_hex;
use oasis7_ci::toml_lite::{TomlValue, parse_toml};

#[test]
fn toml_lite_subset_parser_contracts() {
    let doc = "# Top comment\nci_version = \"0.1.0\"\nenabled = true\nretries = 3\n\
               [images]\nci_runtime = 'ghcr.io/nil-studio/oasis7/ci-runtime@sha256:159486c1ab45ed380edc10703af0dd480df377be88d1420aa859cb141677dac6'\n\
               [patch.\"https://example.invalid/repo\"]\ndep = { path = \"vendor/dep-1\", features = [\"a\", \"b\"] }\n\
               [[transition_flags]]\nflag = \"alpha_v1\"\nintroduced_pr = 8985\n";
    let parsed = parse_toml(doc).expect("valid TOML should parse");
    assert_eq!(parsed["ci_version"].as_str(), Some("0.1.0"));
    assert_eq!(parsed["enabled"].as_bool(), Some(true));
    assert_eq!(parsed["retries"].as_int(), Some(3));
    assert!(parsed["images"].as_table().is_some());
    assert_eq!(
        parsed["transition_flags"]
            .as_array()
            .map(<[TomlValue]>::len),
        Some(1)
    );
    assert_eq!(parse_toml("a = 1\na = 2\n").unwrap_err().line, 2);
    assert_eq!(parse_toml("a = 1 garbage\n").unwrap_err().line, 1);
}

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(1);

pub(crate) struct TempDir {
    pub(crate) path: PathBuf,
}

impl TempDir {
    pub(crate) fn new(prefix: &str) -> Self {
        let pid = std::process::id();
        for _ in 0..64 {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos());
            let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            // keep(raw_temp_dir): standalone oasis7-ci test guard stays decoupled from workspace crates and uses PID plus atomic counter
            let dir = std::env::temp_dir()
                .join(format!("oasis7-ci-test-{prefix}-p{pid}-s{seq}-t{nanos}"));
            match fs::create_dir(&dir) {
                Ok(()) => return Self { path: dir },
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(err) => panic!("create temp dir {dir:?} failed: {err}"),
            }
        }
        panic!("exhausted 64 attempts creating exclusive TempDir for {prefix}");
    }

    pub(crate) fn write(&self, rel: &str, content: &str) -> PathBuf {
        let target = self.path.join(rel);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).expect("create parent dirs");
        }
        fs::write(&target, content).expect("write temp file");
        target
    }
}

fn make_tree_writable(path: &Path) {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return;
    };
    if meta.file_type().is_symlink() {
        return;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mut perms = meta.permissions();
        let mode = perms.mode();
        let target = if meta.is_dir() {
            mode | 0o700
        } else {
            mode | 0o200
        };
        if target != mode {
            perms.set_mode(target);
            let _ = fs::set_permissions(path, perms);
        }
    }
    if meta.is_dir()
        && let Ok(entries) = fs::read_dir(path)
    {
        for entry in entries.flatten() {
            make_tree_writable(&entry.path());
        }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        if fs::remove_dir_all(&self.path).is_err() {
            make_tree_writable(&self.path);
            let _ = fs::remove_dir_all(&self.path);
        }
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

fn seed_synthetic_repo(tmp: &TempDir, include_exclude: bool) {
    let member_a = format!("{}/{}", "crates", "synth_biz_alpha");
    let member_b = format!("{}/{}", "crates", "synth_biz_beta");
    let exclude_line = if include_exclude {
        "exclude = [\"tools/oasis7-ci\"]\n"
    } else {
        "exclude = []\n"
    };
    tmp.write(
        "Cargo.toml",
        &format!(
            "[workspace]\nmembers = [\"{member_a}\", \"{member_b}\"]\n{exclude_line}resolver = \"2\"\n"
        ),
    );
    tmp.write(
        &format!("{member_a}/Cargo.toml"),
        "[package]\nname = \"synth_biz_alpha\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    );
    tmp.write(&format!("{member_a}/src/lib.rs"), "pub fn alpha() {}\n");
    tmp.write(
        &format!("{member_b}/Cargo.toml"),
        "[package]\nname = \"synth_biz_beta\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    );
    tmp.write(&format!("{member_b}/src/lib.rs"), "pub fn beta() {}\n");

    tmp.write(
        "tools/oasis7-ci/Cargo.toml",
        "[workspace]\n\n[package]\nname = \"oasis7-ci\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[dependencies]\n",
    );
    tmp.write(
        "tools/oasis7-ci/Cargo.lock",
        "version = 4\n\n[[package]]\nname = \"oasis7-ci\"\nversion = \"0.1.0\"\n",
    );
    tmp.write("tools/oasis7-ci/src/main.rs", "fn main() {}\n");
}

#[test]
fn cli_version_and_unknown_subcommand_contracts() {
    let out = Command::new(oasis7_ci_bin())
        .arg("--version")
        .output()
        .expect("run --version");
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(
        stdout.trim(),
        format!("oasis7-ci {}", env!("CARGO_PKG_VERSION"))
    );

    let bad = Command::new(oasis7_ci_bin())
        .arg("nonexistent-cmd")
        .output()
        .expect("run unknown command");
    assert_eq!(bad.status.code(), Some(2));
}

#[test]
fn real_repository_r1_audit_passes_with_58_plus_business_crates() {
    let root = repo_root();
    let report = run_r1_audit(&root).expect("real repository R1 audit must execute cleanly");
    assert!(
        report.passed,
        "expected 0 R1 violations on real repository, got: {:?}",
        report.violations
    );
    assert!(
        report.discovered_business_crates.len() >= 58,
        "expected >= 58 discovered business crates, got {}",
        report.discovered_business_crates.len()
    );
    assert!(
        report
            .scanned_files
            .contains(&"tools/oasis7-ci/Cargo.toml".to_string())
    );
    assert!(
        report
            .scanned_files
            .contains(&"tools/oasis7-ci/src/r1_audit.rs".to_string())
    );
    assert!(
        report
            .scanned_files
            .contains(&"tools/oasis7-ci/tests/cli_contracts.rs".to_string())
    );

    let cli_out = Command::new(oasis7_ci_bin())
        .args(["r1-audit", "--repo-root"])
        .arg(&root)
        .arg("--json")
        .output()
        .expect("run r1-audit CLI");
    assert!(
        cli_out.status.success(),
        "r1-audit CLI failed: {}{}",
        String::from_utf8_lossy(&cli_out.stdout),
        String::from_utf8_lossy(&cli_out.stderr)
    );
    let json_text = String::from_utf8_lossy(&cli_out.stdout);
    assert!(json_text.contains("\"passed\": true"), "{json_text}");
}

#[test]
fn negative_r1_audit_catches_missing_exclude_path_dep_and_source_literals() {
    // Baseline clean synthetic repo passes
    let clean_tmp = TempDir::new("r1-clean");
    seed_synthetic_repo(&clean_tmp, true);
    let clean_report = run_r1_audit(&clean_tmp.path).expect("clean synthetic audit");
    assert!(clean_report.passed, "{:?}", clean_report.violations);

    // (a) Missing "tools/oasis7-ci" in root [workspace].exclude
    let missing_excl_tmp = TempDir::new("r1-no-exclude");
    seed_synthetic_repo(&missing_excl_tmp, false);
    let out_a = Command::new(oasis7_ci_bin())
        .args(["r1-audit", "--repo-root"])
        .arg(&missing_excl_tmp.path)
        .output()
        .expect("run r1-audit missing exclude");
    assert!(!out_a.status.success());
    let stderr_a = String::from_utf8_lossy(&out_a.stderr);
    assert!(
        stderr_a.contains("Cargo.toml:") && stderr_a.contains("exclude"),
        "expected root Cargo.toml exclude violation, got: {stderr_a}"
    );

    // (b) Path dependency on a business crate in tools/oasis7-ci/Cargo.toml
    let path_dep_tmp = TempDir::new("r1-path-dep");
    seed_synthetic_repo(&path_dep_tmp, true);
    let rel_dep_path = format!("../../{}/{}", "crates", "synth_biz_alpha");
    path_dep_tmp.write(
        "tools/oasis7-ci/Cargo.toml",
        &format!(
            "[workspace]\n\n[package]\nname = \"oasis7-ci\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[dependencies]\nsynth_biz_alpha = {{ path = \"{rel_dep_path}\" }}\n"
        ),
    );
    let out_b = Command::new(oasis7_ci_bin())
        .args(["r1-audit", "--repo-root"])
        .arg(&path_dep_tmp.path)
        .output()
        .expect("run r1-audit path dep");
    assert!(!out_b.status.success());
    let stderr_b = String::from_utf8_lossy(&out_b.stderr);
    assert!(
        stderr_b.contains("tools/oasis7-ci/Cargo.toml:"),
        "expected Cargo.toml line diagnostic, got: {stderr_b}"
    );

    // (c) Business crate identifier, hyphenated string literal, and crates/ path in src/*.rs
    let src_lit_tmp = TempDir::new("r1-src-lit");
    seed_synthetic_repo(&src_lit_tmp, true);
    let bad_crates_ref = format!("{}/{}", "crates", "other_module");
    src_lit_tmp.write(
        "tools/oasis7-ci/src/leaked.rs",
        &format!(
            "pub fn check_ident() {{\n    let _a = synth_biz_alpha::run();\n    let _b = \"synth-biz-beta\";\n    let _c = \"{bad_crates_ref}\";\n}}\n"
        ),
    );
    let report_c = run_r1_audit(&src_lit_tmp.path).expect("audit source literal leak");
    assert!(!report_c.passed);
    assert!(
        report_c
            .violations
            .iter()
            .any(|v| v.file == "tools/oasis7-ci/src/leaked.rs" && v.line == 2),
        "missing identifier violation on line 2: {:?}",
        report_c.violations
    );
    assert!(
        report_c
            .violations
            .iter()
            .any(|v| v.file == "tools/oasis7-ci/src/leaked.rs" && v.line == 3),
        "missing hyphenated string literal violation on line 3: {:?}",
        report_c.violations
    );
    assert!(
        report_c
            .violations
            .iter()
            .any(|v| v.file == "tools/oasis7-ci/src/leaked.rs" && v.line == 4),
        "missing crates path violation on line 4: {:?}",
        report_c.violations
    );
}

#[test]
fn validate_config_positive_and_negative_contracts() {
    let tmp = TempDir::new("validate-cfg");
    let canonical = default_canonical_policy_toml();
    let valid_path = tmp.write("ci/policy.toml", canonical);

    let ok_out = Command::new(oasis7_ci_bin())
        .args(["validate-config", "--policy"])
        .arg(&valid_path)
        .arg("--json")
        .output()
        .expect("run validate-config");
    assert!(
        ok_out.status.success(),
        "{}",
        String::from_utf8_lossy(&ok_out.stderr)
    );
    assert!(String::from_utf8_lossy(&ok_out.stdout).contains("\"valid\": true"));

    // Also verify python-v0 carrier_kind is accepted during rollback window
    let py_v0 = canonical.replace(
        "carrier_kind = \"rust-cli-v1\"",
        "carrier_kind = \"python-v0\"",
    );
    assert!(parse_and_validate_policy(&py_v0).is_ok());

    // 1. Unpinned :latest image rejected
    let unpinned_img = canonical.replace(
        "ghcr.io/nil-studio/oasis7/ci-runtime@sha256:159486c1ab45ed380edc10703af0dd480df377be88d1420aa859cb141677dac6",
        "ghcr.io/nil-studio/oasis7/ci-runtime:latest",
    );
    let err_img = parse_and_validate_policy(&unpinned_img).expect_err("unpinned image must fail");
    assert!(err_img.contains("@sha256"), "{err_img}");

    // 2. timeout_full_minutes < timeout_pr_minutes rejected
    let bad_timeout = canonical.replace(
        "timeout_pr_minutes = 15\ntimeout_full_minutes = 35",
        "timeout_pr_minutes = 40\ntimeout_full_minutes = 25",
    );
    let err_to = parse_and_validate_policy(&bad_timeout).expect_err("non-monotonic timeout");
    assert!(err_to.contains("monotonicity"), "{err_to}");

    // 3. > 3 active transition flags rejected
    let mut four_flags = canonical.to_string();
    for idx in 2..=4 {
        four_flags.push_str(&format!(
            "\n[[transition_flags]]\nflag = \"extra_flag_{idx}\"\ntarget_version = \"0.2.0\"\nretire_by_version = \"0.4.0\"\nintroduced_pr = {idx}\n"
        ));
    }
    let err_ttl = parse_and_validate_policy(&four_flags).expect_err(">3 transition flags");
    assert!(err_ttl.contains("exceeds hard TTL cap of 3"), "{err_ttl}");

    // 4. Missing introduced_pr / retire_by_version rejected
    let missing_pr = canonical.replace("introduced_pr = 8985\n", "");
    let err_pr = parse_and_validate_policy(&missing_pr).expect_err("missing introduced_pr");
    assert!(err_pr.contains("introduced_pr"), "{err_pr}");

    let missing_retire = canonical.replace("retire_by_version = \"0.4.0\"\n", "");
    let err_ret =
        parse_and_validate_policy(&missing_retire).expect_err("missing retire_by_version");
    assert!(err_ret.contains("retire_by_version"), "{err_ret}");

    // 5. Invalid carrier_kind rejected
    let bad_carrier = canonical.replace(
        "carrier_kind = \"rust-cli-v1\"",
        "carrier_kind = \"bash-v9\"",
    );
    let bad_carrier_path = tmp.write("ci/bad_carrier.toml", &bad_carrier);
    let bad_out = Command::new(oasis7_ci_bin())
        .args(["validate-config", "--policy"])
        .arg(&bad_carrier_path)
        .output()
        .expect("run validate-config bad carrier");
    assert!(!bad_out.status.success());
    assert!(String::from_utf8_lossy(&bad_out.stderr).contains("carrier_kind"));
}

#[test]
fn render_verify_idempotence_step_c_defaults_and_tamper_detection() {
    let tmp = TempDir::new("render-verify");
    let policy_path = tmp.write("ci/policy.toml", default_canonical_policy_toml());
    let wf_dir_1 = tmp.path.join(".github/workflows");
    let wf_dir_2 = tmp.path.join("second-render");

    for dir in [&wf_dir_1, &wf_dir_2] {
        let render = Command::new(oasis7_ci_bin())
            .arg("render-workflows")
            .arg("--policy")
            .arg(&policy_path)
            .arg("--out-dir")
            .arg(dir)
            .output()
            .expect("run render-workflows");
        assert!(
            render.status.success(),
            "{}",
            String::from_utf8_lossy(&render.stderr)
        );
    }

    let rust_1 = fs::read_to_string(wf_dir_1.join("rust.yml")).expect("read rust.yml");
    let full_1 = fs::read_to_string(wf_dir_1.join("rust-full.yml")).expect("read rust-full.yml");
    let rust_2 = fs::read_to_string(wf_dir_2.join("rust.yml")).expect("read rust.yml 2");
    let full_2 = fs::read_to_string(wf_dir_2.join("rust-full.yml")).expect("read rust-full.yml 2");
    assert_eq!(rust_1, rust_2, "render-workflows must be deterministic");
    assert_eq!(full_1, full_2, "render-workflows must be deterministic");

    // Step C invocation contract: `[bin_path, "verify-workflows", "--check"]` with default paths in cwd
    let verify_default = Command::new(oasis7_ci_bin())
        .args(["verify-workflows", "--check"])
        .current_dir(&tmp.path)
        .output()
        .expect("run verify-workflows --check with default paths");
    assert!(
        verify_default.status.success(),
        "Step C default verify-workflows failed: {}",
        String::from_utf8_lossy(&verify_default.stderr)
    );

    // Tampering 1 byte in rust.yml fails closed
    let mut tampered_rust = rust_1.clone().into_bytes();
    let last_idx = tampered_rust.len() - 2;
    tampered_rust[last_idx] ^= 0x01;
    fs::write(wf_dir_1.join("rust.yml"), &tampered_rust).expect("write tampered rust.yml");

    let verify_tampered_1 = Command::new(oasis7_ci_bin())
        .args(["verify-workflows", "--check"])
        .current_dir(&tmp.path)
        .output()
        .expect("verify tampered rust.yml");
    assert!(!verify_tampered_1.status.success());
    assert!(String::from_utf8_lossy(&verify_tampered_1.stderr).contains("workflow drift detected"));

    // Restore rust.yml, tamper 1 byte in rust-full.yml -> fails closed
    fs::write(wf_dir_1.join("rust.yml"), &rust_1).expect("restore rust.yml");
    let mut tampered_full = full_1.clone().into_bytes();
    let full_idx = tampered_full.len() - 2;
    tampered_full[full_idx] ^= 0x01;
    fs::write(wf_dir_1.join("rust-full.yml"), &tampered_full)
        .expect("write tampered rust-full.yml");

    let verify_tampered_2 = Command::new(oasis7_ci_bin())
        .args(["verify-workflows", "--check"])
        .current_dir(&tmp.path)
        .output()
        .expect("verify tampered rust-full.yml");
    assert!(!verify_tampered_2.status.success());
    assert!(String::from_utf8_lossy(&verify_tampered_2.stderr).contains("rust-full.yml"));
}

#[test]
fn dynamic_routing_and_flags_mutation_produces_zero_byte_yaml_drift() {
    let tmp = TempDir::new("zero-drift");
    let base_policy_str = default_canonical_policy_toml();
    let base_policy_path = tmp.write("base/ci/policy.toml", base_policy_str);
    let base_wf_dir = tmp.path.join("base/.github/workflows");

    let r1 = Command::new(oasis7_ci_bin())
        .args(["render-workflows", "--policy"])
        .arg(&base_policy_path)
        .arg("--out-dir")
        .arg(&base_wf_dir)
        .output()
        .expect("render base");
    assert!(r1.status.success());

    // Replace everything from `[routing]` onward with completely different dynamic config
    let split_idx = base_policy_str
        .find("[routing]")
        .expect("canonical policy has [routing]");
    let mutated_policy_str = format!(
        "{}[routing]\ndocs_only_fast_exit = false\nmax_shard_slots = 16\ncustom_doc_globs = [\"doc/**\", \"README.md\"]\n\n\
         [feature_flags]\nshadow_reconcile = true\ncompile_unit_dedup = true\ntier2_serial_pool = true\n\n\
         [[transition_flags]]\nflag = \"migrated_flag_a\"\ntarget_version = \"0.3.0\"\nretire_by_version = \"0.5.0\"\nintroduced_pr = 9001\n\n\
         [[transition_flags]]\nflag = \"migrated_flag_b\"\ntarget_version = \"0.3.0\"\nretire_by_version = \"0.5.0\"\nintroduced_pr = 9002\n\n\
         [[transition_flags]]\nflag = \"migrated_flag_c\"\ntarget_version = \"0.4.0\"\nretire_by_version = \"0.6.0\"\nintroduced_pr = 9003\n\n\
         [package_overrides.sample_beta_pkg]\ncost_weight = 99\nserial_timing_pool = true\n\n\
         [package_overrides.sample_gamma_pkg]\ncost_weight = 7\nrequired_wasm = true\n",
        &base_policy_str[..split_idx]
    );

    let mutated_policy_path = tmp.write("mutated/ci/policy.toml", &mutated_policy_str);
    let mutated_wf_dir = tmp.path.join("mutated/.github/workflows");

    let val_mut = Command::new(oasis7_ci_bin())
        .args(["validate-config", "--policy"])
        .arg(&mutated_policy_path)
        .output()
        .expect("validate mutated");
    assert!(
        val_mut.status.success(),
        "{}",
        String::from_utf8_lossy(&val_mut.stderr)
    );

    let r2 = Command::new(oasis7_ci_bin())
        .args(["render-workflows", "--policy"])
        .arg(&mutated_policy_path)
        .arg("--out-dir")
        .arg(&mutated_wf_dir)
        .output()
        .expect("render mutated");
    assert!(r2.status.success());

    let base_rust = fs::read(base_wf_dir.join("rust.yml")).expect("base rust.yml");
    let mut_rust = fs::read(mutated_wf_dir.join("rust.yml")).expect("mutated rust.yml");
    assert_eq!(
        base_rust, mut_rust,
        "rust.yml drifted on dynamic config change"
    );

    let base_full = fs::read(base_wf_dir.join("rust-full.yml")).expect("base rust-full.yml");
    let mut_full = fs::read(mutated_wf_dir.join("rust-full.yml")).expect("mutated rust-full.yml");
    assert_eq!(
        base_full, mut_full,
        "rust-full.yml drifted on dynamic config change"
    );

    // Verify mutated policy directly passes verify-workflows --check against baseline workflows
    let cross_verify = Command::new(oasis7_ci_bin())
        .args(["verify-workflows", "--check", "--policy"])
        .arg(&mutated_policy_path)
        .arg("--workflows-dir")
        .arg(&base_wf_dir)
        .output()
        .expect("cross verify");
    assert!(cross_verify.status.success());
}

#[test]
fn pinned_production_workflow_templates_roundtrip_step_b_and_zero_dynamic_drift() {
    let tmp = TempDir::new("prod-templates");
    let root = repo_root();
    let real_rust = fs::read_to_string(root.join(".github/workflows/rust.yml"))
        .expect("read real .github/workflows/rust.yml");
    let real_full = fs::read_to_string(root.join(".github/workflows/rust-full.yml"))
        .expect("read real .github/workflows/rust-full.yml");

    // Parameterize real production workflows into @@OASIS7_CI:...@@ templates
    let strip_existing_hdr = |s: &str| -> String {
        if s.starts_with("# @generated by oasis7-ci ") {
            s.lines().skip(2).collect::<Vec<_>>().join("\n") + "\n"
        } else {
            s.to_string()
        }
    };
    let real_rust = strip_existing_hdr(&real_rust);
    let real_full = strip_existing_hdr(&real_full);

    let runtime_prefix = "ghcr.io/nil-studio/oasis7/ci-runtime@sha256:";
    let rt_idx = real_rust
        .find(runtime_prefix)
        .expect("real rust.yml contains ci-runtime@sha256:");
    let runtime_old = &real_rust[rt_idx..rt_idx + runtime_prefix.len() + 64];
    let checkout_old = "actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1";
    let cron_old = "17,37,57 * * * *";

    assert!(real_rust.contains(runtime_old));
    assert!(real_full.contains(cron_old));

    let rust_tmpl = real_rust
        .replace(runtime_old, "@@OASIS7_CI:IMAGE:ci_runtime@@")
        .replace(checkout_old, "@@OASIS7_CI:CHECKOUT_ACTION@@");
    let full_tmpl = real_full
        .replace(runtime_old, "@@OASIS7_CI:IMAGE:ci_runtime@@")
        .replace(checkout_old, "@@OASIS7_CI:CHECKOUT_ACTION@@")
        .replace(cron_old, "@@OASIS7_CI:FULL_SCHEDULE_CRON@@");

    let rust_tmpl_sha = sha256_hex(rust_tmpl.as_bytes());
    let full_tmpl_sha = sha256_hex(full_tmpl.as_bytes());

    for sub in ["base", "mutated"] {
        tmp.write(&format!("{sub}/ci/workflows/rust.yml.tmpl"), &rust_tmpl);
        tmp.write(
            &format!("{sub}/ci/workflows/rust-full.yml.tmpl"),
            &full_tmpl,
        );
    }

    let base_policy = default_canonical_policy_toml()
        .replace(
            "ghcr.io/nil-studio/oasis7/ci-runtime@sha256:159486c1ab45ed380edc10703af0dd480df377be88d1420aa859cb141677dac6",
            runtime_old,
        )
        .replace(
            "full_schedule_cron = \"17 */4 * * *\"",
            "full_schedule_cron = \"17,37,57 * * * *\"",
        )
        .replace(
            "full_schedule_cron = \"17,37,57 * * * *\"\n",
            &format!(
                "full_schedule_cron = \"17,37,57 * * * *\"\n\
                 rust_template_path = \"ci/workflows/rust.yml.tmpl\"\n\
                 rust_template_sha256 = \"{rust_tmpl_sha}\"\n\
                 rust_full_template_path = \"ci/workflows/rust-full.yml.tmpl\"\n\
                 rust_full_template_sha256 = \"{full_tmpl_sha}\"\n"
            ),
        );

    let base_policy_path = tmp.write("base/ci/policy.toml", &base_policy);
    let base_wf_dir = tmp.path.join("base/.github/workflows");

    let val_out = Command::new(oasis7_ci_bin())
        .args(["validate-config", "--policy"])
        .arg(&base_policy_path)
        .arg("--json")
        .output()
        .expect("validate-config with pinned templates");
    assert!(
        val_out.status.success(),
        "{}",
        String::from_utf8_lossy(&val_out.stderr)
    );

    let render_out = Command::new(oasis7_ci_bin())
        .args(["render-workflows", "--policy"])
        .arg(&base_policy_path)
        .arg("--out-dir")
        .arg(&base_wf_dir)
        .output()
        .expect("render-workflows with pinned templates");
    assert!(
        render_out.status.success(),
        "{}",
        String::from_utf8_lossy(&render_out.stderr)
    );

    let rendered_rust = fs::read_to_string(base_wf_dir.join("rust.yml")).expect("read rust.yml");
    let rendered_full =
        fs::read_to_string(base_wf_dir.join("rust-full.yml")).expect("read rust-full.yml");

    assert!(rendered_rust.starts_with("# @generated by oasis7-ci "));
    assert!(rendered_full.starts_with("# @generated by oasis7-ci "));

    // Stripping the 2-line @generated header yields 100% byte-for-byte identity with real production YAML!
    let strip_hdr = |s: &str| -> String { s.lines().skip(2).collect::<Vec<_>>().join("\n") + "\n" };
    assert_eq!(strip_hdr(&rendered_rust), real_rust);
    assert_eq!(strip_hdr(&rendered_full), real_full);

    // Dynamic [routing] / [feature_flags] / [package_overrides] mutations produce 0-byte YAML drift
    let split_idx = base_policy.find("[routing]").expect("has [routing]");
    let mutated_policy = format!(
        "{}[routing]\ndocs_only_fast_exit = false\nmax_shard_slots = 32\n\n\
         [feature_flags]\nshadow_reconcile = true\ncompile_unit_dedup = true\n\n\
         [package_overrides.dynamic_pkg_x]\ncost_weight = 42\n",
        &base_policy[..split_idx]
    );
    let mutated_policy_path = tmp.write("mutated/ci/policy.toml", &mutated_policy);
    let verify_mut = Command::new(oasis7_ci_bin())
        .args(["verify-workflows", "--check", "--policy"])
        .arg(&mutated_policy_path)
        .arg("--workflows-dir")
        .arg(&base_wf_dir)
        .output()
        .expect("verify mutated dynamic policy against rendered production workflows");
    assert!(
        verify_mut.status.success(),
        "{}",
        String::from_utf8_lossy(&verify_mut.stderr)
    );
}

#[test]
fn cross_verify_rendered_workflows_with_python_release_admission_step_b_and_step_c() {
    let tmp = TempDir::new("py-step-bc");
    let policy_path = tmp.write("ci/policy.toml", default_canonical_policy_toml());
    let wf_dir = tmp.path.join(".github/workflows");

    let render = Command::new(oasis7_ci_bin())
        .args(["render-workflows", "--policy"])
        .arg(&policy_path)
        .arg("--out-dir")
        .arg(&wf_dir)
        .output()
        .expect("render for python cross-verification");
    assert!(render.status.success());

    let bin_path = oasis7_ci_bin();
    let bin_bytes = fs::read(&bin_path).expect("read compiled oasis7-ci binary");
    let bin_sha = sha256_hex(&bin_bytes);

    let admission_dir = repo_root().join("scripts/governance/ci_admission");
    let py_script = r#"
import pathlib, sys
admission_dir, wf_dir_str, bin_path_str, bin_sha = sys.argv[1:5]
sys.path.insert(0, admission_dir)
import release_admission as ra

wf_dir = pathlib.Path(wf_dir_str)
rust_yml = (wf_dir / "rust.yml").read_text(encoding="utf-8")
rust_full_yml = (wf_dir / "rust-full.yml").read_text(encoding="utf-8")

errs_b = ra.verify_step_b(rust_yml, rust_full_yml)
if errs_b:
    print("STEP_B_ERRORS:", errs_b, file=sys.stderr)
    sys.exit(1)

manifest = {
    "ci_version": "0.1.0",
    "carrier_kind": "rust-cli-v1",
    "linux_x86_64_bin_sha256": bin_sha,
}
errs_c = ra.verify_step_c("rust-cli-v1", manifest, binary_path=pathlib.Path(bin_path_str))
if errs_c:
    print("STEP_C_ERRORS:", errs_c, file=sys.stderr)
    sys.exit(1)
"#;

    let py_out = Command::new("python3")
        .arg("-c")
        .arg(py_script)
        .arg(&admission_dir)
        .arg(&wf_dir)
        .arg(&bin_path)
        .arg(&bin_sha)
        .current_dir(&tmp.path)
        .output()
        .expect("invoke python3 release_admission cross-check");
    assert!(
        py_out.status.success(),
        "Python release_admission Step B/C failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&py_out.stdout),
        String::from_utf8_lossy(&py_out.stderr)
    );
}

#[test]
fn cold_locked_offline_compile_succeeds_with_empty_cargo_home_under_10s() {
    let tmp = TempDir::new("cold-offline");
    let empty_cargo_home = tmp.path.join("empty-cargo-home");
    let isolated_target = tmp.path.join("cold-target");
    fs::create_dir_all(&empty_cargo_home).expect("create empty cargo home");
    fs::create_dir_all(&isolated_target).expect("create isolated target");

    let manifest = repo_root().join("tools/oasis7-ci/Cargo.toml");
    let started = Instant::now();
    let out = Command::new("cargo")
        .env_remove("RUSTC_WRAPPER")
        .env("CARGO_HOME", &empty_cargo_home)
        .env("CARGO_TARGET_DIR", &isolated_target)
        .args(["check", "--manifest-path"])
        .arg(&manifest)
        .args(["--all-targets", "--locked", "--offline"])
        .output()
        .expect("run cold cargo check --locked --offline");
    let elapsed = started.elapsed();

    assert!(
        out.status.success(),
        "cold --locked --offline check failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        elapsed.as_secs_f64() <= 10.0,
        "cold compile budget <= 10s exceeded: {elapsed:?}"
    );
}

#[test]
fn real_libtest_serial_exclusive_over_60s_regression() {
    use oasis7_ci::json_lite::parse_json_strict;

    let tmp = TempDir::new("real-serial-over60s");
    let repo = tmp.path.join("repo");
    fs::create_dir_all(&repo).expect("create repo dir");

    let src = tmp.write(
        "real_serial.rs",
        r#"
#[test]
fn fast_before() {}

#[test]
fn real_serial_over_60s_case() {
    println!("ok");
    std::thread::sleep(std::time::Duration::from_millis(60_500));
}

#[test]
fn fast_after() {}
"#,
    );
    let exe = tmp.path.join("real_serial_bin");
    let rustc_out = Command::new("rustc")
        .args(["--test", "--edition=2024"])
        .arg(&src)
        .arg("-o")
        .arg(&exe)
        .output()
        .expect("compile real libtest binary");
    assert!(
        rustc_out.status.success(),
        "rustc --test failed: {}",
        String::from_utf8_lossy(&rustc_out.stderr)
    );

    let entries = tmp.write(
        "entries.json",
        &format!(
            r#"[{{"suite":"ordinary","name":"serial_exclusive_unit","binary":"real_serial_bin","binary_path":"{}","args":["--nocapture"],"cwd":".","expected_count":3,"exclusive":true}}]"#,
            exe.display()
        ),
    );
    let results = tmp.path.join("results.jsonl");
    let out = Command::new(oasis7_ci_bin())
        .args(["test-bundle", "run-shard", "--repo-root"])
        .arg(&repo)
        .arg("--entries-file")
        .arg(&entries)
        .arg("--results")
        .arg(&results)
        .args(["--jobs", "2", "--forbid-over-60s", "--capture-only"])
        .output()
        .expect("run-shard on real serial libtest binary");
    assert!(
        !out.status.success(),
        "expected serial >60s test to fail closed; stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    let rec = parse_json_strict(&fs::read_to_string(&results).expect("read results.jsonl"))
        .expect("parse results.jsonl");
    let obj = rec.as_object().expect("record object");
    assert_eq!(obj["exit_code"].as_int(), Some(0));
    assert_eq!(obj["count_ok"].as_bool(), Some(true));
    assert_eq!(obj["passed"].as_bool(), Some(false));
    assert_eq!(obj["over_60s_budget_ok"].as_bool(), Some(false));
    let flagged: Vec<&str> = obj["over_60s_tests"]
        .as_array()
        .expect("over_60s_tests array")
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert_eq!(flagged, vec!["real_serial_over_60s_case"]);
}
