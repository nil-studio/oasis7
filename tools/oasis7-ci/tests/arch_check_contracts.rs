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

fn init_synthetic_workspace(root: &Path, core_calls_banned: bool, core_declares_banned: bool) {
    write_file(
        root,
        "Cargo.toml",
        "[workspace]\nresolver = \"2\"\nmembers = [\"pkgs/alpha\", \"pkgs/beta\", \"pkgs/gamma\"]\n",
    );
    let extra_dep = if core_declares_banned {
        "beta = { path = \"../beta\" }\n"
    } else {
        ""
    };
    write_file(
        root,
        "pkgs/alpha/Cargo.toml",
        &format!(
            "[package]\nname = \"alpha\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[features]\ndefault = []\nextra = []\n\n[dependencies]\n{extra_dep}"
        ),
    );
    let body = if core_calls_banned {
        "pub fn compute_fact() -> u32 { std::process::id() }\n"
    } else {
        "pub fn compute_fact() -> u32 { 42 }\n"
    };
    write_file(
        root,
        "pkgs/alpha/src/lib.rs",
        &format!("pub const SEED_ANCHOR: u32 = 7;\n{body}"),
    );
    write_file(
        root,
        "pkgs/beta/Cargo.toml",
        "[package]\nname = \"beta\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    write_file(
        root,
        "pkgs/beta/src/lib.rs",
        "pub fn call_seed() -> u32 { 7 }\n",
    );
    write_file(
        root,
        "pkgs/gamma/Cargo.toml",
        "[package]\nname = \"gamma\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[dependencies]\nalpha = { path = \"../alpha\" }\n",
    );
    write_file(
        root,
        "pkgs/gamma/src/lib.rs",
        "pub fn use_alpha() -> u32 { alpha::compute_fact() }\n",
    );
    write_file(
        root,
        "docs/arch.md",
        "# Architecture Rules\n\n## Boundary Alpha\nAlpha cannot depend on Beta.\n",
    );

    assert!(
        Command::new("cargo")
            .args(["generate-lockfile", "--offline"])
            .current_dir(root)
            .status()
            .expect("cargo generate-lockfile")
            .success()
    );
    assert!(
        Command::new("git")
            .args(["init", "-q"])
            .current_dir(root)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("git")
            .args(["config", "user.email", "ci@example.invalid"])
            .current_dir(root)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("git")
            .args(["config", "user.name", "CI"])
            .current_dir(root)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("git")
            .args(["add", "."])
            .current_dir(root)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("git")
            .args(["commit", "-q", "-m", "init"])
            .current_dir(root)
            .status()
            .unwrap()
            .success()
    );
}

fn rules_json() -> &'static str {
    r#"{
  "revision": 1,
  "rules": [
    {
      "key": "alpha-no-beta",
      "upstream": "docs/arch.md#boundary-alpha",
      "roots": [{"name": "alpha", "source": null}],
      "forbidden": [{"name": "beta", "source": null}],
      "allows": ["pure computation"],
      "exceptions": [],
      "declaration_kinds": ["normal", "build", "dev"],
      "kinds": ["normal", "build"],
      "empty_default": true,
      "forbidden_feature_tokens": ["banned_feat"],
      "required_profiles": ["alpha-prod"],
      "profiles": [
        {
          "id": "alpha-prod",
          "target": "host",
          "mode": "production",
          "default_features": true,
          "features": []
        }
      ]
    }
  ],
  "source_rules": [
    {
      "key": "alpha-pure-facts",
      "level": "error",
      "owner": "arch",
      "upstream": "docs/arch.md#boundary-alpha",
      "file": "pkgs/alpha/src/lib.rs",
      "functions": ["compute_fact"],
      "forbidden_paths": [["std", "process", "id"]]
    }
  ]
}"#
}

fn supplement_json() -> &'static str {
    r#"{
  "schema_version": 1,
  "anchor_reference_rules": [
    {
      "key": "seed-anchor-wired",
      "level": "error",
      "upstream": "docs/arch.md#boundary-alpha",
      "restricted_identifiers": ["SEED_ANCHOR"],
      "allowed_references": [
        {
          "file": "pkgs/alpha/src/lib.rs",
          "function": null,
          "fragment": "pub const SEED_ANCHOR: u32 = 7;"
        }
      ]
    }
  ],
  "feature_unification_rules": [
    {
      "key": "l0-unification-floor",
      "upstream": "docs/arch.md#boundary-alpha",
      "anchor_package": "alpha",
      "min_normal_crates": 1,
      "min_build_crates": 0,
      "required_members": ["alpha", "beta"],
      "representative_roots": [
        {"label": "alpha-root", "cargo_args": ["-p", "alpha"]},
        {"label": "gamma-consumer", "cargo_args": ["-p", "gamma"]}
      ],
      "wasm_forbidden_crates": ["forbidden_native_sys"]
    }
  ]
}"#
}

#[test]
fn check_graph_architecture_rules_and_supplement_pass_and_detect_violations() {
    let bin = env!("CARGO_BIN_EXE_oasis7-ci");
    let tmp = std::env::temp_dir().join(format!(
        "oasis7-ci-arch-contracts-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let clean_ws = tmp.join("clean");
    init_synthetic_workspace(&clean_ws, false, false);
    write_file(&clean_ws, "rules.json", rules_json());
    write_file(&clean_ws, "supplement.json", supplement_json());

    let out = Command::new(bin)
        .args([
            "check-graph",
            "--repo-root",
            clean_ws.to_str().unwrap(),
            "--architecture-rules",
            clean_ws.join("rules.json").to_str().unwrap(),
            "--architecture-supplement",
            clean_ws.join("supplement.json").to_str().unwrap(),
            "--json",
        ])
        .output()
        .expect("run oasis7-ci check-graph");
    assert!(
        out.status.success(),
        "expected clean workspace to pass, stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let parsed = parse_json_strict(&String::from_utf8_lossy(&out.stdout)).expect("valid json");
    let results = parsed
        .as_object()
        .and_then(|o| o.get("results"))
        .and_then(|v| v.as_array())
        .expect("results array");
    assert!(results.iter().any(|r| {
        let o = r.as_object().unwrap();
        o.get("rule").and_then(|v| v.as_str()) == Some("seed-anchor-wired")
            && o.get("status").and_then(|v| v.as_str()) == Some("pass")
    }));
    assert!(results.iter().any(|r| {
        let o = r.as_object().unwrap();
        o.get("rule").and_then(|v| v.as_str()) == Some("l0-unification-floor")
            && o.get("status").and_then(|v| v.as_str()) == Some("pass")
    }));

    // Negative workspace: declaration + closure + source_rule violation
    let bad_ws = tmp.join("bad");
    init_synthetic_workspace(&bad_ws, true, true);
    write_file(&bad_ws, "rules.json", rules_json());
    let bad_out = Command::new(bin)
        .args([
            "check-graph",
            "--repo-root",
            bad_ws.to_str().unwrap(),
            "--architecture-rules",
            bad_ws.join("rules.json").to_str().unwrap(),
            "--graphs-only",
            "--json",
        ])
        .output()
        .expect("run negative check-graph");
    assert!(!bad_out.status.success(), "expected violation exit code 1");
    let bad_parsed = parse_json_strict(&String::from_utf8_lossy(&bad_out.stdout)).expect("json");
    let bad_res = bad_parsed
        .as_object()
        .and_then(|o| o.get("results"))
        .and_then(|v| v.as_array())
        .expect("results");
    assert!(bad_res.iter().any(|r| {
        let o = r.as_object().unwrap();
        o.get("view").and_then(|v| v.as_str()) == Some("declaration")
            && o.get("status").and_then(|v| v.as_str()) == Some("violation")
    }));
    assert!(bad_res.iter().any(|r| {
        let o = r.as_object().unwrap();
        o.get("view").and_then(|v| v.as_str()) == Some("source_rule")
            && o.get("status").and_then(|v| v.as_str()) == Some("violation")
    }));

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn proc_macro_production_root_checks_library_target_and_catches_compile_error() {
    let bin = env!("CARGO_BIN_EXE_oasis7-ci");
    let tmp = std::env::temp_dir().join(format!(
        "oasis7-ci-arch-procmacro-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    write_file(
        &tmp,
        "Cargo.toml",
        "[workspace]\nresolver = \"2\"\nmembers = [\"pkgs/pm_root\", \"pkgs/banned\"]\n",
    );
    write_file(
        &tmp,
        "pkgs/pm_root/Cargo.toml",
        "[package]\nname = \"pm_root\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[lib]\nproc-macro = true\n",
    );
    write_file(
        &tmp,
        "pkgs/pm_root/src/lib.rs",
        "compile_error!(\"proc-macro library must be checked\");\n",
    );
    write_file(
        &tmp,
        "pkgs/banned/Cargo.toml",
        "[package]\nname = \"banned\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    write_file(&tmp, "pkgs/banned/src/lib.rs", "pub fn x() {}\n");
    write_file(
        &tmp,
        "docs/arch.md",
        "# Architecture\n\n## Macro Boundary\nMacro rules.\n",
    );
    write_file(
        &tmp,
        "rules.json",
        r#"{
  "revision": 1,
  "rules": [
    {
      "key": "pm-no-banned",
      "upstream": "docs/arch.md#macro-boundary",
      "roots": [{"name": "pm_root", "source": null}],
      "forbidden": [{"name": "banned", "source": null}],
      "allows": [],
      "exceptions": [],
      "declaration_kinds": ["normal", "build", "dev"],
      "kinds": ["normal", "build"],
      "required_profiles": ["pm-prod"],
      "profiles": [
        {"id": "pm-prod", "target": "host", "mode": "production", "default_features": true, "features": []}
      ]
    }
  ]
}"#,
    );
    assert!(
        Command::new("cargo")
            .args(["generate-lockfile", "--offline"])
            .current_dir(&tmp)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("git")
            .args(["init", "-q"])
            .current_dir(&tmp)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("git")
            .args(["config", "user.email", "ci@example.invalid"])
            .current_dir(&tmp)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("git")
            .args(["config", "user.name", "CI"])
            .current_dir(&tmp)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("git")
            .args(["add", "."])
            .current_dir(&tmp)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("git")
            .args(["commit", "-q", "-m", "init"])
            .current_dir(&tmp)
            .status()
            .unwrap()
            .success()
    );

    let out = Command::new(bin)
        .args([
            "check-graph",
            "--repo-root",
            tmp.to_str().unwrap(),
            "--architecture-rules",
            tmp.join("rules.json").to_str().unwrap(),
            "--json",
        ])
        .output()
        .expect("run check-graph on proc-macro workspace");
    assert!(
        !out.status.success(),
        "proc-macro compile_error! must fail production build, stdout={}",
        String::from_utf8_lossy(&out.stdout)
    );
    let parsed = parse_json_strict(&String::from_utf8_lossy(&out.stdout)).expect("valid json");
    let results = parsed
        .as_object()
        .and_then(|o| o.get("results"))
        .and_then(|v| v.as_array())
        .expect("results");
    assert!(results.iter().any(|r| {
        let o = r.as_object().unwrap();
        o.get("status").and_then(|v| v.as_str()) == Some("inspection_error")
            && o.get("reason")
                .and_then(|v| v.as_str())
                .is_some_and(|s| s.contains("proc-macro library must be checked"))
            && o.get("command")
                .and_then(|v| v.as_array())
                .is_some_and(|a| a.last().and_then(|x| x.as_str()) == Some("--lib"))
    }));
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn ordinary_targets_rejects_incomplete_plans_and_defers_only_when_coverage_is_proven() {
    let bin = env!("CARGO_BIN_EXE_oasis7-ci");
    let tmp = std::env::temp_dir().join(format!(
        "oasis7-ci-arch-ordinary-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    init_synthetic_workspace(&tmp, false, false);
    // Inject compile_error! into alpha so an unverified deferral would falsely pass.
    write_file(
        &tmp,
        "pkgs/alpha/src/lib.rs",
        "pub const SEED_ANCHOR: u32 = 7;\ncompile_error!(\"must not defer without valid target coverage\");\n",
    );
    write_file(&tmp, "rules.json", rules_json());
    assert!(
        Command::new("git")
            .args(["add", "."])
            .current_dir(&tmp)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("git")
            .args(["commit", "-q", "-m", "broken alpha"])
            .current_dir(&tmp)
            .status()
            .unwrap()
            .success()
    );
    let head = String::from_utf8(
        Command::new("git")
            .args(["rev-parse", "HEAD"])
            .current_dir(&tmp)
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap()
    .trim()
    .to_string();

    // 1. Incomplete v1 plan missing fast_execution_version / ordinary_execution / ordinary_fast_targets MUST fail.
    let incomplete_v1 = format!(
        r#"{{"fast_plan_version":1,"scope":"targeted","execution_profile":"pr-fast","test_policy_changed":false,"fast_plan_exceptions":[],"formal_suites":[],"oasis7_required_wasm_packages":[],"groups":["baseline","rust_baseline","oasis7_required"],"source_sha":"{head}","tested_sha":"{head}","policy_sha":"{head}","oasis7_required_packages":["alpha"],"architecture":{{"version":1,"mode":"targeted","packages":["alpha"],"base":"{head}","source":"{head}","tested":"{head}","build_policy":"ordinary-targets","build_policy_version":1}}}}"#
    );
    let out_bad_v1 = Command::new(bin)
        .args([
            "check-graph",
            "--repo-root",
            tmp.to_str().unwrap(),
            "--architecture-rules",
            tmp.join("rules.json").to_str().unwrap(),
            "--plan",
            &incomplete_v1,
            "--json",
        ])
        .env("SOURCE_SHA", &head)
        .output()
        .unwrap();
    assert!(
        !out_bad_v1.status.success(),
        "incomplete v1 ordinary-targets plan must be rejected, stdout={}",
        String::from_utf8_lossy(&out_bad_v1.stdout)
    );

    // 2. Incomplete v2 plan missing artifact execution contract / trusted policy MUST fail.
    let incomplete_v2 =
        incomplete_v1.replace("\"build_policy_version\":1", "\"build_policy_version\":2");
    let out_bad_v2 = Command::new(bin)
        .args([
            "check-graph",
            "--repo-root",
            tmp.to_str().unwrap(),
            "--architecture-rules",
            tmp.join("rules.json").to_str().unwrap(),
            "--plan",
            &incomplete_v2,
            "--json",
        ])
        .env("SOURCE_SHA", &head)
        .output()
        .unwrap();
    assert!(
        !out_bad_v2.status.success(),
        "incomplete v2 ordinary-targets plan must be rejected, stdout={}",
        String::from_utf8_lossy(&out_bad_v2.stdout)
    );

    // 3. Complete v1 inline plan with valid ordinary_fast_targets covering alpha defers build to full.
    write_file(
        &tmp,
        "pkgs/alpha/src/lib.rs",
        "pub const SEED_ANCHOR: u32 = 7;\npub fn compute_fact() -> u32 { 42 }\n",
    );
    write_file(
        &tmp,
        "pkgs/gamma/src/lib.rs",
        "compile_error!(\"upper consumer deferred in valid ordinary-targets v1\");\n",
    );
    assert!(
        Command::new("git")
            .args(["add", "."])
            .current_dir(&tmp)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("git")
            .args(["commit", "-q", "-m", "clean alpha"])
            .current_dir(&tmp)
            .status()
            .unwrap()
            .success()
    );
    let head2 = String::from_utf8(
        Command::new("git")
            .args(["rev-parse", "HEAD"])
            .current_dir(&tmp)
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap()
    .trim()
    .to_string();

    let complete_v1 = format!(
        r#"{{"fast_plan_version":1,"fast_execution_version":1,"ordinary_execution":"inline","fast_test_inventory_version":1,"scope":"targeted","execution_profile":"pr-fast","test_policy_changed":false,"fast_plan_exceptions":[],"formal_suites":[],"oasis7_required_wasm_packages":[],"groups":["baseline","rust_baseline","oasis7_required"],"source_sha":"{head2}","tested_sha":"{head2}","policy_sha":"{head2}","oasis7_required_packages":["alpha"],"ordinary_fast_targets":[{{"package":"alpha","target_kind":"lib","target_name":"alpha","default_features":true,"features":[],"cases":["unit_case"]}}],"architecture":{{"version":1,"mode":"targeted","packages":["alpha"],"base":"{head2}","source":"{head2}","tested":"{head2}","build_policy":"ordinary-targets","build_policy_version":1}}}}"#
    );
    let out_ok_v1 = Command::new(bin)
        .args([
            "check-graph",
            "--repo-root",
            tmp.to_str().unwrap(),
            "--architecture-rules",
            tmp.join("rules.json").to_str().unwrap(),
            "--plan",
            &complete_v1,
            "--json",
        ])
        .env("SOURCE_SHA", &head2)
        .output()
        .unwrap();
    assert!(
        out_ok_v1.status.success(),
        "complete v1 plan must pass and defer build, stdout={}",
        String::from_utf8_lossy(&out_ok_v1.stdout)
    );
    let ok_doc = parse_json_strict(&String::from_utf8_lossy(&out_ok_v1.stdout)).unwrap();
    assert_eq!(
        ok_doc
            .as_object()
            .and_then(|o| o.get("timings"))
            .and_then(|t| t.as_object())
            .and_then(|t| t.get("deferred_build_profiles"))
            .and_then(|v| v.as_int()),
        Some(1)
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn unsupported_scope_capabilities_fallback_to_full_matrix_and_do_not_suppress_builds() {
    let bin = env!("CARGO_BIN_EXE_oasis7-ci");
    let tmp = std::env::temp_dir().join(format!(
        "oasis7-ci-arch-scope-cap-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    init_synthetic_workspace(&tmp, false, false);
    write_file(
        &tmp,
        "pkgs/alpha/src/lib.rs",
        "pub const SEED_ANCHOR: u32 = 7;\ncompile_error!(\"alpha must be compiled when scope capability is unsupported\");\n",
    );
    write_file(&tmp, "rules.json", rules_json());
    assert!(
        Command::new("git")
            .args(["add", "."])
            .current_dir(&tmp)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("git")
            .args(["commit", "-q", "-m", "broken alpha"])
            .current_dir(&tmp)
            .status()
            .unwrap()
            .success()
    );
    let head = String::from_utf8(
        Command::new("git")
            .args(["rev-parse", "HEAD"])
            .current_dir(&tmp)
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap()
    .trim()
    .to_string();

    for cap_field in [
        "feature_policy_scope_version",
        "registry_retirement_version",
    ] {
        let bad_scope_plan = format!(
            r#"{{"scope":"targeted","execution_profile":"pr-fast","groups":["rust_baseline","cargo_tooling_contracts"],"source_sha":"{head}","tested_sha":"{head}","policy_sha":"{head}","architecture":{{"version":1,"mode":"targeted","packages":["beta"],"base":"{head}","source":"{head}","tested":"{head}","{cap_field}":999}}}}"#
        );
        let out = Command::new(bin)
            .args([
                "check-graph",
                "--repo-root",
                tmp.to_str().unwrap(),
                "--architecture-rules",
                tmp.join("rules.json").to_str().unwrap(),
                "--plan",
                &bad_scope_plan,
                "--json",
            ])
            .env("SOURCE_SHA", &head)
            .output()
            .unwrap();
        assert!(
            !out.status.success(),
            "unsupported {cap_field} must fall back to full matrix and catch alpha compile_error!, stdout={}",
            String::from_utf8_lossy(&out.stdout)
        );
        let doc = parse_json_strict(&String::from_utf8_lossy(&out.stdout)).unwrap();
        let mode = doc
            .as_object()
            .and_then(|o| o.get("evidence"))
            .and_then(|e| e.as_object())
            .and_then(|e| e.get("selection"))
            .and_then(|s| s.as_object())
            .and_then(|s| s.get("mode"))
            .and_then(|v| v.as_str());
        assert_eq!(mode, Some("full"));
    }
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn supplement_rejects_malformed_or_duplicate_labels_and_honors_anchor_warning_level() {
    let bin = env!("CARGO_BIN_EXE_oasis7-ci");
    let tmp = std::env::temp_dir().join(format!(
        "oasis7-ci-arch-sup-val-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    init_synthetic_workspace(&tmp, false, false);
    write_file(
        &tmp,
        "pkgs/beta/src/lib.rs",
        "pub fn call_seed() -> u32 { let SEED_ANCHOR: u32 = 9; SEED_ANCHOR }\n",
    );
    write_file(&tmp, "rules.json", rules_json());
    assert!(
        Command::new("git")
            .args(["add", "."])
            .current_dir(&tmp)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("git")
            .args(["commit", "-q", "-m", "unreviewed ref"])
            .current_dir(&tmp)
            .status()
            .unwrap()
            .success()
    );

    let single_root_sup = r#"{
  "schema_version": 1,
  "feature_unification_rules": [
    {
      "key": "single-root-invalid",
      "upstream": "docs/arch.md#boundary-alpha",
      "anchor_package": "alpha",
      "required_members": ["alpha", "gamma"],
      "representative_roots": [
        {"label": "only-root", "cargo_args": ["-p", "alpha"]}
      ],
      "wasm_forbidden_crates": []
    }
  ]
}"#;

    let dup_label_sup = r#"{
  "schema_version": 1,
  "feature_unification_rules": [
    {
      "key": "dup-root-labels",
      "upstream": "docs/arch.md#boundary-alpha",
      "anchor_package": "alpha",
      "required_members": ["alpha", "gamma"],
      "representative_roots": [
        {"label": "same-label", "cargo_args": ["-p", "alpha"]},
        {"label": "same-label", "cargo_args": ["-p", "gamma"]}
      ],
      "wasm_forbidden_crates": []
    }
  ]
}"#;

    for (idx, bad_sup) in [
        "[]",
        r#"{"schema_version": 1, "anchor_reference_rules": {}}"#,
        r#"{"schema_version": 1, "anchor_reference_rules": [null]}"#,
        r#"{"schema_version": 1, "feature_unification_rules": [123]}"#,
        r#"{"schema_version": 2, "anchor_reference_rules": []}"#,
        dup_label_sup,
        single_root_sup,
    ]
    .iter()
    .enumerate()
    {
        let sp = tmp.join(format!("bad_sup_{idx}.json"));
        fs::write(&sp, bad_sup).unwrap();
        let out = Command::new(bin)
            .args([
                "check-graph",
                "--repo-root",
                tmp.to_str().unwrap(),
                "--architecture-rules",
                tmp.join("rules.json").to_str().unwrap(),
                "--architecture-supplement",
                sp.to_str().unwrap(),
                "--graphs-only",
                "--json",
            ])
            .output()
            .unwrap();
        assert!(
            !out.status.success(),
            "malformed or duplicate-label supplement #{idx} must fail closed, stdout={}",
            String::from_utf8_lossy(&out.stdout)
        );
    }

    let warn_sup = tmp.join("warn_sup.json");
    fs::write(
        &warn_sup,
        r#"{
  "schema_version": 1,
  "anchor_reference_rules": [
    {
      "key": "seed-anchor-advisory",
      "level": "warning",
      "upstream": "docs/arch.md#boundary-alpha",
      "restricted_identifiers": ["SEED_ANCHOR"],
      "allowed_references": [
        {
          "file": "pkgs/alpha/src/lib.rs",
          "function": null,
          "fragment": "pub const SEED_ANCHOR: u32 = 7;"
        }
      ]
    }
  ]
}"#,
    )
    .unwrap();
    let warn_out = Command::new(bin)
        .args([
            "check-graph",
            "--repo-root",
            tmp.to_str().unwrap(),
            "--architecture-rules",
            tmp.join("rules.json").to_str().unwrap(),
            "--architecture-supplement",
            warn_sup.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        warn_out.status.success(),
        "warning-level anchor rule must exit 0, stdout={}",
        String::from_utf8_lossy(&warn_out.stdout)
    );
    let warn_doc = parse_json_strict(&String::from_utf8_lossy(&warn_out.stdout)).unwrap();
    let warn_res = warn_doc
        .as_object()
        .and_then(|o| o.get("results"))
        .and_then(|v| v.as_array())
        .unwrap();
    assert!(warn_res.iter().any(|r| {
        let o = r.as_object().unwrap();
        o.get("rule").and_then(|v| v.as_str()) == Some("seed-anchor-advisory")
            && o.get("status").and_then(|v| v.as_str()) == Some("warning")
    }));
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn no_default_feature_deduplicates_only_when_default_key_is_absent() {
    let bin = env!("CARGO_BIN_EXE_oasis7-ci");
    let run_fixture = |label: &str, cargo_features_block: &str| {
        let tmp = std::env::temp_dir().join(format!(
            "oasis7-ci-arch-no-default-dedup-{label}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let root_toml = "[workspace]\nmembers = [\"pkgs/alpha\"]\nresolver = \"2\"\n";
        fs::write(tmp.join("Cargo.toml"), root_toml).unwrap();
        fs::create_dir_all(tmp.join("pkgs/alpha/src")).unwrap();
        fs::write(
            tmp.join("pkgs/alpha/Cargo.toml"),
            format!(
                r#"[package]
name = "alpha"
version = "0.1.0"
edition = "2021"
{cargo_features_block}
"#
            ),
        )
        .unwrap();
        fs::write(tmp.join("pkgs/alpha/src/lib.rs"), "pub fn v() -> u32 { 1 }\n").unwrap();
        fs::create_dir_all(tmp.join("docs")).unwrap();
        fs::write(tmp.join("docs/arch.md"), "<a id=\"alpha\"></a>\n# alpha\n").unwrap();
        fs::write(
            tmp.join("rules.json"),
            r#"{
  "revision": 1,
  "rules": [
    {
      "key": "alpha-boundary",
      "upstream": "docs/arch.md#alpha",
      "roots": [{"name": "alpha"}],
      "allows": [],
      "forbidden": [{"name": "never_present"}],
      "kinds": ["normal", "build"],
      "declaration_kinds": ["normal", "build"],
      "exceptions": [],
      "required_profiles": ["default", "lightweight"],
      "profiles": [
        {"id": "default", "target": "host", "default_features": true, "features": [], "mode": "production"},
        {"id": "lightweight", "target": "host", "default_features": false, "features": [], "mode": "production"}
      ]
    }
  ]
}"#,
        )
        .unwrap();
        assert!(Command::new("cargo")
            .args(["generate-lockfile"])
            .current_dir(&tmp)
            .status()
            .unwrap()
            .success());
        for args in [
            vec!["init", "-b", "main"],
            vec!["config", "user.email", "t@example.com"],
            vec!["config", "user.name", "T"],
            vec!["add", "."],
            vec!["commit", "-m", "init"],
        ] {
            assert!(Command::new("git")
                .args(args)
                .current_dir(&tmp)
                .status()
                .unwrap()
                .success());
        }
        let out = Command::new(bin)
            .args([
                "check-graph",
                "--repo-root",
                tmp.to_str().unwrap(),
                "--architecture-rules",
                tmp.join("rules.json").to_str().unwrap(),
                "--json",
            ])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "check-graph failed: {}",
            String::from_utf8_lossy(&out.stdout)
        );
        let doc = parse_json_strict(&String::from_utf8_lossy(&out.stdout)).unwrap();
        let timings = doc
            .as_object()
            .and_then(|o| o.get("timings"))
            .and_then(|v| v.as_object())
            .unwrap()
            .clone();
        let _ = fs::remove_dir_all(&tmp);
        (
            timings.get("build_profiles").and_then(|v| v.as_int()).unwrap(),
            timings
                .get("deduplicated_build_profiles")
                .and_then(|v| v.as_int())
                .unwrap(),
        )
    };

    // Absent `default` feature key => deduplicates lightweight against default.
    assert_eq!(run_fixture("absent", ""), (1, 1));
    // Explicit `default = []` key => must NOT deduplicate (preserves cfg(feature = "default")).
    assert_eq!(run_fixture("explicit", "[features]\ndefault = []\n"), (2, 0));
}
