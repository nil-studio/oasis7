use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use oasis7_ci::policy::{default_canonical_policy_toml, parse_and_validate_policy};
use oasis7_ci::r1_audit::run_r1_audit;
use oasis7_ci::sha256::sha256_hex;
use oasis7_ci::workflow_compiler::{compile_workflows, compile_workflows_with_root};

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
            "oasis7-ci-sec-{prefix}-{}-{nanos}-{seq}",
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

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("worktree root")
        .to_path_buf()
}

fn assert_step_b_passes(rust_yml: &str, rust_full_yml: &str) {
    let tmp = TempDir::new("step-b");
    let r_path = tmp.write("rust.yml", rust_yml);
    let rf_path = tmp.write("rust-full.yml", rust_full_yml);
    let admission_dir = repo_root().join("scripts/governance/ci_admission");
    let py_code = "import pathlib, sys; sys.path.insert(0, sys.argv[1]); \
                   import release_admission as ra; \
                   errs = ra.verify_step_b(pathlib.Path(sys.argv[2]).read_text(), pathlib.Path(sys.argv[3]).read_text()); \
                   assert errs == [], errs";
    let out = Command::new("python3")
        .args(["-c", py_code])
        .arg(&admission_dir)
        .arg(&r_path)
        .arg(&rf_path)
        .output()
        .expect("run python3 verify_step_b");
    assert!(
        out.status.success(),
        "verify_step_b failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn p1_1_rejects_unicode_line_breaks_bad_checkout_expr_cron_and_renders_block_scalar() {
    let base = default_canonical_policy_toml();

    // 1. Unicode line breaks (\u{2028}, \u{0085}) rejected across policy strings
    let ls_cmd = base.replace(
        "command = \"oasis7-ci verify-workflows --check\"",
        "command = \"oasis7-ci verify-workflows\\u2028permissions: write-all\"",
    );
    assert!(parse_and_validate_policy(&ls_cmd).is_err());

    let nel_routing = base.replace(
        "docs_only_fast_exit = true",
        "docs_only_fast_exit = true\nlabel = \"fast\\u0085injected\"",
    );
    assert!(parse_and_validate_policy(&nel_routing).is_err());

    // 2. Non-actions/checkout checkout_action rejected
    let wrong_checkout = base.replace(
        "actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1",
        "evil-org/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1",
    );
    let err_co = parse_and_validate_policy(&wrong_checkout).expect_err("wrong checkout repo");
    assert!(err_co.contains("actions/checkout"), "{err_co}");

    // 3. ${{ expression interpolation inside lane command rejected
    let expr_cmd = base.replace(
        "command = \"oasis7-ci verify-workflows --check\"",
        "command = \"echo ${{ github.event.pull_request.title }}\"",
    );
    let err_expr = parse_and_validate_policy(&expr_cmd).expect_err("GHA expr in command");
    assert!(err_expr.contains("${{"), "{err_expr}");

    // 4. Invalid cron characters / wrong field count rejected
    for bad_cron in [
        "17 */4 * *",
        "17 */4 * * * *",
        "17 */4 * * MON",
        "17  */4 * * *",
    ] {
        let mutated = base.replace("17 */4 * * *", bad_cron);
        assert!(
            parse_and_validate_policy(&mutated).is_err(),
            "expected bad cron '{bad_cron}' to fail"
        );
    }

    // 5. Lane command with ': ' and '#' renders cleanly as a YAML literal block scalar and passes Step B
    let colon_hash_policy = base.replace(
        "command = \"oasis7-ci verify-workflows --check\"",
        "command = \"oasis7-ci verify-workflows --check --note 'key: value' # inline-note\"",
    );
    let parsed = parse_and_validate_policy(&colon_hash_policy).expect("valid colon/hash command");
    let compiled = compile_workflows(
        &parsed.static_topology_projection,
        &parsed.images,
        &parsed.ci_version,
    )
    .expect("compile workflows");
    assert!(compiled.rust_yml.contains("        run: |\n          oasis7-ci verify-workflows --check --note 'key: value' # inline-note\n"));
    assert_step_b_passes(&compiled.rust_yml, &compiled.rust_full_yml);
}

#[test]
fn p1_2_select_anchors_pr_merge_group_push_and_guards_untrusted_periodic_full_dispatch() {
    let parsed = parse_and_validate_policy(default_canonical_policy_toml()).expect("valid policy");
    let compiled = compile_workflows(
        &parsed.static_topology_projection,
        &parsed.images,
        &parsed.ci_version,
    )
    .expect("compile workflows");

    // Both workflows use fetch-depth: 0 in select checkout
    assert!(
        compiled
            .rust_yml
            .contains("          persist-credentials: false\n          fetch-depth: 0\n")
    );
    assert!(
        compiled
            .rust_full_yml
            .contains("          persist-credentials: false\n          fetch-depth: 0\n")
    );

    // PrFast covers pull_request, merge_group, and push while verifying BASE_SHA commit exists
    assert!(compiled.rust_yml.contains(
        "BASE_SHA: ${{ github.event.pull_request.base.sha || github.event.merge_group.base_sha || github.event.before }}"
    ));
    assert!(
        compiled
            .rust_yml
            .contains("git cat-file -e \"${BASE_SHA}^{commit}\"")
    );

    // PeriodicFull branches on refs/heads/main vs fetched origin/main so untrusted branch dispatch never trusts WORKFLOW_SHA
    let expected_branch = concat!(
        "          if [[ \"${GITHUB_REF:-}\" == \"refs/heads/main\" ]]; then\n",
        "            policy_sha=\"$(git rev-parse --verify \"${WORKFLOW_SHA}^{commit}\")\"\n",
        "            printf 'trusted_source=true\\n' >> \"${GITHUB_OUTPUT}\"\n",
        "          else\n",
        "            git fetch --no-tags origin '+refs/heads/main:refs/remotes/origin/main'\n",
        "            policy_sha=\"$(git rev-parse --verify 'refs/remotes/origin/main^{commit}')\"\n",
        "            printf 'trusted_source=false\\n' >> \"${GITHUB_OUTPUT}\"\n",
        "          fi\n",
    );
    assert!(
        compiled.rust_full_yml.contains(expected_branch),
        "unexpected PeriodicFull select body:\n{}",
        compiled.rust_full_yml
    );

    assert_step_b_passes(&compiled.rust_yml, &compiled.rust_full_yml);
}

#[test]
fn p2_3_r1_audit_catches_non_crates_members_mixed_separators_folded_continuations_and_text_files() {
    let tmp = TempDir::new("r1-p2-3");
    let biz_crate = format!("{}/{}", "crates", "synth_world_svc");
    let tool_member = format!("{}/{}", "tools", "synth_seed_helper");

    tmp.write(
        "Cargo.toml",
        &format!(
            "[workspace]\nmembers = [\"{biz_crate}\", \"{tool_member}\"]\nexclude = [\"tools/oasis7-ci\"]\nresolver = \"2\"\n"
        ),
    );
    tmp.write(
        &format!("{biz_crate}/Cargo.toml"),
        "[package]\nname = \"synth_world_svc\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    );
    tmp.write(&format!("{biz_crate}/src/lib.rs"), "pub fn svc() {}\n");
    tmp.write(
        &format!("{tool_member}/Cargo.toml"),
        "[package]\nname = \"synth_seed_helper\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    );
    tmp.write(&format!("{tool_member}/src/main.rs"), "fn main() {}\n");

    tmp.write(
        "tools/oasis7-ci/Cargo.toml",
        "[workspace]\n\n[package]\nname = \"oasis7-ci\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[dependencies]\n",
    );
    tmp.write(
        "tools/oasis7-ci/Cargo.lock",
        "version = 4\n\n[[package]]\nname = \"oasis7-ci\"\nversion = \"0.1.0\"\n",
    );

    // (a) Non-crates/ root workspace member + (b) mixed -/_ separator + (c) backslash-newline continuation
    tmp.write(
        "tools/oasis7-ci/src/main.rs",
        "fn main() {\n    let _tool = \"synth_seed_helper\";\n    let _mixed = \"synth-world_svc\";\n    let _folded = \"synth_world_\\\n        svc\";\n}\n",
    );
    // (d) Non-.rs text file under tools/oasis7-ci/src/ (e.g. include_str! payload)
    tmp.write(
        "tools/oasis7-ci/src/embedded.txt",
        "referenced: synth-seed_helper\n",
    );

    let report = run_r1_audit(&tmp.path).expect("run hardened r1-audit");
    assert!(!report.passed);

    // Verify all 4 distinct leaks were caught with exact file & line numbers
    for (expected_file, expected_line) in [
        ("tools/oasis7-ci/src/main.rs", 2usize),
        ("tools/oasis7-ci/src/main.rs", 3usize),
        ("tools/oasis7-ci/src/main.rs", 4usize),
        ("tools/oasis7-ci/src/embedded.txt", 1usize),
    ] {
        assert!(
            report
                .violations
                .iter()
                .any(|v| v.file == expected_file && v.line == expected_line),
            "expected violation at {expected_file}:{expected_line}, got: {:?}",
            report.violations
        );
    }
}

#[test]
fn p2_4_workflow_templates_reject_partial_escape_symlink_sha_mismatch_and_unknown_placeholders() {
    let base = default_canonical_policy_toml();
    let dummy_sha = "a".repeat(64);

    // 1. Partial template keys rejected fail-closed
    let partial = base.replace(
        "full_schedule_cron = \"17 */4 * * *\"\n",
        &format!(
            "full_schedule_cron = \"17 */4 * * *\"\nrust_template_path = \"ci/workflows/rust.yml.tmpl\"\nrust_template_sha256 = \"{dummy_sha}\"\n"
        ),
    );
    assert!(parse_and_validate_policy(&partial).is_err());

    // 2. Path outside locked ci/workflows/*.yml.tmpl or with '..' rejected
    for bad_path in [
        "/etc/passwd.yml.tmpl",
        "ci/workflows/../rust.yml.tmpl",
        "docs/rust.yml.tmpl",
        "ci/workflows/rust.yml",
    ] {
        let escaped = base.replace(
            "full_schedule_cron = \"17 */4 * * *\"\n",
            &format!(
                "full_schedule_cron = \"17 */4 * * *\"\n\
                 rust_template_path = \"{bad_path}\"\n\
                 rust_template_sha256 = \"{dummy_sha}\"\n\
                 rust_full_template_path = \"ci/workflows/rust-full.yml.tmpl\"\n\
                 rust_full_template_sha256 = \"{dummy_sha}\"\n"
            ),
        );
        assert!(
            parse_and_validate_policy(&escaped).is_err(),
            "expected bad template path '{bad_path}' to fail"
        );
    }

    // 3. SHA-256 mismatch, symlink traversal, and unknown/unclosed @@OASIS7_CI:...@@ fail closed
    let tmp = TempDir::new("tmpl-sec");
    let good_rust = "name: Rust\nimage: @@OASIS7_CI:IMAGE:ci_runtime@@\ndigest: @@OASIS7_CI:IMAGE_DIGEST_HEX:ci_runtime@@\n";
    let good_full = "name: Rust Full\ncron: \"@@OASIS7_CI:FULL_SCHEDULE_CRON@@\"\n";
    let good_rust_sha = sha256_hex(good_rust.as_bytes());
    let good_full_sha = sha256_hex(good_full.as_bytes());

    tmp.write("ci/workflows/rust.yml.tmpl", "tampered content\n");
    tmp.write("ci/workflows/rust-full.yml.tmpl", good_full);

    let make_policy = |r_sha: &str, f_sha: &str| {
        parse_and_validate_policy(&base.replace(
            "full_schedule_cron = \"17 */4 * * *\"\n",
            &format!(
                "full_schedule_cron = \"17 */4 * * *\"\n\
                 rust_template_path = \"ci/workflows/rust.yml.tmpl\"\n\
                 rust_template_sha256 = \"{r_sha}\"\n\
                 rust_full_template_path = \"ci/workflows/rust-full.yml.tmpl\"\n\
                 rust_full_template_sha256 = \"{f_sha}\"\n"
            ),
        ))
        .expect("policy syntax valid")
    };

    let pol_mismatch = make_policy(&good_rust_sha, &good_full_sha);
    let err_sha = compile_workflows_with_root(
        &pol_mismatch.static_topology_projection,
        &pol_mismatch.images,
        &pol_mismatch.ci_version,
        Some(&tmp.path),
    )
    .expect_err("SHA-256 mismatch must fail");
    assert!(err_sha.contains("SHA-256 mismatch"), "{err_sha}");

    // Unknown placeholder fails closed even when SHA-256 matches
    let bad_tok = "name: Rust\nbad: @@OASIS7_CI:UNKNOWN_SECRET@@\n";
    let bad_tok_sha = sha256_hex(bad_tok.as_bytes());
    tmp.write("ci/workflows/rust.yml.tmpl", bad_tok);
    let pol_bad_tok = make_policy(&bad_tok_sha, &good_full_sha);
    let err_tok = compile_workflows_with_root(
        &pol_bad_tok.static_topology_projection,
        &pol_bad_tok.images,
        &pol_bad_tok.ci_version,
        Some(&tmp.path),
    )
    .expect_err("unknown placeholder must fail");
    assert!(err_tok.contains("unknown placeholder"), "{err_tok}");

    // Unclosed placeholder fails closed
    let unclosed_tok = "name: Rust\nbad: @@OASIS7_CI:CI_VERSION\n";
    let unclosed_sha = sha256_hex(unclosed_tok.as_bytes());
    tmp.write("ci/workflows/rust.yml.tmpl", unclosed_tok);
    let pol_unclosed = make_policy(&unclosed_sha, &good_full_sha);
    let err_unclosed = compile_workflows_with_root(
        &pol_unclosed.static_topology_projection,
        &pol_unclosed.images,
        &pol_unclosed.ci_version,
        Some(&tmp.path),
    )
    .expect_err("unclosed placeholder must fail");
    assert!(err_unclosed.contains("unclosed"), "{err_unclosed}");

    // Symlink template file fails closed even when target SHA-256 matches
    #[cfg(unix)]
    {
        let outside = tmp.write("outside_real.tmpl", good_rust);
        let sym_target = tmp.path.join("ci/workflows/rust.yml.tmpl");
        let _ = fs::remove_file(&sym_target);
        std::os::unix::fs::symlink(&outside, &sym_target).expect("create template symlink");
        let pol_sym = make_policy(&good_rust_sha, &good_full_sha);
        let err_sym = compile_workflows_with_root(
            &pol_sym.static_topology_projection,
            &pol_sym.images,
            &pol_sym.ci_version,
            Some(&tmp.path),
        )
        .expect_err("symlink template must fail");
        assert!(err_sym.contains("symlink"), "{err_sym}");
    }
}
