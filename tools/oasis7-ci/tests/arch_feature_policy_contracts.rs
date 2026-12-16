use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use oasis7_ci::arch_feature_policy::{
    compare_feature_inventories, evaluate_feature_policy, inspect_feature_inventory,
};
use oasis7_ci::json_lite::parse_json_strict;
use oasis7_ci::rust_lexer::{
    evaluate_source_rule_json, extract_top_level_functions, tokenize_rust_source,
};

use super::{TempDir, oasis7_ci_bin, repo_root};

#[test]
fn strict_json_parser_rejects_duplicate_keys_surrogates_and_roundtrips() {
    let ok =
        parse_json_strict(r#"{"a": 1, "b": [true, false, null, "x\u0041\uD83D\uDE00", 1.25]}"#)
            .expect("valid RFC-8259 JSON");
    let compact = ok.to_compact_json();
    assert_eq!(parse_json_strict(&compact).expect("reparse"), ok);

    assert!(
        parse_json_strict(r#"{"dup": 1, "dup": 2}"#)
            .unwrap_err()
            .contains("duplicate JSON object key")
    );
    assert!(parse_json_strict(r#"{"lead": 01}"#).is_err());
    assert!(parse_json_strict(r#"{"trail": 1,}"#).is_err());
    assert!(parse_json_strict(r#"{"bad_surrogate": "\uD800"}"#).is_err());
    assert!(parse_json_strict(r#"{"signed_hex": "\u+041"}"#).is_err());
    let big = format!("\"{}\"", "a".repeat(400_000));
    assert_eq!(
        parse_json_strict(&big).unwrap().as_str().map(str::len),
        Some(400_000)
    );
    assert!(parse_json_strict(r#"{"extra": 1} 2"#).is_err());
}

#[test]
fn rust_lexer_handles_escaped_char_quotes_nested_comments_and_source_rules() {
    let src = r#"
        /* outer /* inner "ignored" */ still comment */
        const ESC_QUOTE: char = '\'';
        const DBL_QUOTE: char = '"';
        pub fn classify_alpha(input: &str) -> bool {
            let _ = (ESC_QUOTE, DBL_QUOTE);
            input.to_string().is_empty()
        }
        #[cfg(test)]
        fn classify_test_only(input: &str) -> bool {
            std::fs::read_to_string(input).is_ok()
        }
    "#;
    let (tokens, closing) = tokenize_rust_source(src).expect("tokenize");
    let fns = extract_top_level_functions(&tokens, &closing).expect("extract top-level fns");
    assert_eq!(fns.len(), 1);
    assert_eq!(fns[0].name, "classify_alpha");

    let tmp = TempDir::new("source-rule-eval");
    tmp.write("doc/contracts.md", "# Module Error Boundary\n");
    tmp.write("pkg/src/classify.rs", src);

    let rule_doc = parse_json_strict(
        r#"{
            "key": "demo-source-boundary",
            "upstream": "doc/contracts.md#module-error-boundary",
            "owner": "platform",
            "level": "error",
            "file": "pkg/src/classify.rs",
            "function_prefixes": ["classify_"],
            "forbidden_methods": ["to_string"],
            "forbidden_paths": [["std", "fs"]],
            "allowed_macros": []
        }"#,
    )
    .expect("rule JSON");
    let results =
        evaluate_source_rule_json(&tmp.path, rule_doc.as_object().unwrap()).expect("eval rule");
    assert_eq!(results.len(), 1);
    let r0 = results[0].as_object().unwrap();
    assert_eq!(r0.get("status").and_then(|v| v.as_str()), Some("violation"));
    assert_eq!(
        r0.get("construct").and_then(|v| v.as_str()),
        Some(".to_string()")
    );
}

#[test]
fn feature_inventory_and_two_step_feature_policy_gate_contracts() {
    let real_inv = inspect_feature_inventory(&repo_root()).expect("real repo feature inventory");
    let inv_obj = real_inv.as_object().unwrap();
    assert_eq!(inv_obj.get("revision").and_then(|v| v.as_int()), Some(1));
    assert!(
        inv_obj
            .get("facts")
            .and_then(|v| v.as_array())
            .is_some_and(|a| !a.is_empty())
    );
    let (self_delta, has_added) =
        compare_feature_inventories(&real_inv, &real_inv).expect("self compare");
    assert!(!has_added);
    assert_eq!(
        self_delta.as_object().unwrap()["added"]
            .as_array()
            .unwrap()
            .len(),
        0
    );

    let tmp = TempDir::new("feature-policy-git");
    let root: PathBuf = tmp.path.clone();
    let run_git = |args: &[&str], cwd: &Path| -> String {
        let out = Command::new("git")
            .args(args)
            .current_dir(cwd)
            .output()
            .expect("git command");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };

    tmp.write(
        "Cargo.toml",
        "[workspace]\nmembers = [\"members/core_a\", \"members/app_b\"]\nresolver = \"2\"\n",
    );
    tmp.write(
        "members/core_a/Cargo.toml",
        "[package]\nname = \"core_a\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[features]\nbase = []\n",
    );
    tmp.write("members/core_a/src/lib.rs", "pub fn a() {}\n");
    tmp.write(
        "members/app_b/Cargo.toml",
        "[package]\nname = \"app_b\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[dependencies]\ncore_a = { path = \"../core_a\", default-features = false, features = [\"base\"] }\n",
    );
    tmp.write("members/app_b/src/lib.rs", "pub fn b() { core_a::a(); }\n");

    let lock = Command::new("cargo")
        .args(["generate-lockfile", "--offline"])
        .current_dir(&root)
        .output()
        .expect("generate lockfile");
    assert!(lock.status.success());

    let base_inv = inspect_feature_inventory(&root).expect("synthetic inventory");
    let facts_arr = base_inv.as_object().unwrap()["facts"].as_array().unwrap();
    let mut entries_json = Vec::new();
    for f in facts_arr {
        entries_json.push(format!(
            "{{\"fact\":{},\"state\":\"active\",\"reason\":\"seed\",\"owner_role\":\"ci\",\"issue\":1,\"exit_condition\":\"permanent\"}}",
            f.to_compact_json()
        ));
    }
    tmp.write("ci/rules.json", "{}\n");

    run_git(&["init", "-q"], &root);
    run_git(&["config", "user.email", "ci@example.invalid"], &root);
    run_git(&["config", "user.name", "CI"], &root);
    run_git(&["add", "."], &root);
    run_git(&["commit", "-q", "-m", "pre-bootstrap"], &root);
    let pre_sha = run_git(&["rev-parse", "HEAD"], &root);

    tmp.write(
        "ci/rules.json",
        &format!(
            "{{\"feature_policy\":{{\"revision\":1,\"entries\":[{}]}}}}",
            entries_json.join(",")
        ),
    );
    run_git(&["add", "ci/rules.json"], &root);
    run_git(&["commit", "-q", "-m", "bootstrap-policy"], &root);
    let boot_sha = run_git(&["rev-parse", "HEAD"], &root);

    let plan_boot = TempDir::new("feature-policy-plans");
    let pb = plan_boot.write(
        "plan_boot.json",
        &format!("{{\"policy_sha\":\"{pre_sha}\",\"tested_sha\":\"{boot_sha}\"}}"),
    );
    let cli_boot = Command::new(oasis7_ci_bin())
        .args([
            "check-graph",
            "--repo-root",
            root.to_str().unwrap(),
            "--check-feature-policy",
            "--architecture-rules",
            "ci/rules.json",
            "--plan-file",
            pb.to_str().unwrap(),
        ])
        .env("POLICY_SHA", &pre_sha)
        .env("TESTED_SHA", &boot_sha)
        .output()
        .expect("run bootstrap gate");
    assert!(
        cli_boot.status.success(),
        "{}",
        String::from_utf8_lossy(&cli_boot.stdout)
    );
    let boot_doc = parse_json_strict(&String::from_utf8_lossy(&cli_boot.stdout)).unwrap();
    assert_eq!(
        boot_doc.as_object().unwrap()["bootstrap"].as_bool(),
        Some(true)
    );

    let pending_entry = r#"{"fact":["feature","core_a","members/core_a/Cargo.toml","extra"],"state":"pending","reason":"rollout","owner_role":"ci","issue":9824,"exit_condition":"wave2"}"#;
    let mut with_pending = entries_json.clone();
    with_pending.push(pending_entry.to_string());
    tmp.write(
        "ci/rules.json",
        &format!(
            "{{\"feature_policy\":{{\"revision\":1,\"entries\":[{}]}}}}",
            with_pending.join(",")
        ),
    );
    run_git(&["add", "ci/rules.json"], &root);
    run_git(&["commit", "-q", "-m", "register-pending"], &root);
    let pending_sha = run_git(&["rev-parse", "HEAD"], &root);

    tmp.write(
        "members/core_a/Cargo.toml",
        "[package]\nname = \"core_a\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[features]\nbase = []\nextra = []\n",
    );
    let active_entry = pending_entry.replace("\"pending\"", "\"active\"");
    let mut with_active = entries_json;
    with_active.push(active_entry);
    tmp.write(
        "ci/rules.json",
        &format!(
            "{{\"feature_policy\":{{\"revision\":1,\"entries\":[{}]}}}}",
            with_active.join(",")
        ),
    );
    run_git(&["add", "."], &root);
    run_git(&["commit", "-q", "-m", "consume-pending"], &root);
    let active_sha = run_git(&["rev-parse", "HEAD"], &root);

    let pu = plan_boot.write(
        "plan_unauth.json",
        &format!("{{\"policy_sha\":\"{boot_sha}\",\"tested_sha\":\"{active_sha}\"}}"),
    );
    let cli_unauth = Command::new(oasis7_ci_bin())
        .args([
            "check-graph",
            "--repo-root",
            root.to_str().unwrap(),
            "--check-feature-policy",
            "--architecture-rules",
            "ci/rules.json",
            "--plan-file",
            pu.to_str().unwrap(),
        ])
        .env("POLICY_SHA", &boot_sha)
        .env("TESTED_SHA", &active_sha)
        .output()
        .expect("run unauthorized check");
    assert!(!cli_unauth.status.success());

    let pc = plan_boot.write(
        "plan_consume.json",
        &format!("{{\"policy_sha\":\"{pending_sha}\",\"tested_sha\":\"{active_sha}\"}}"),
    );
    let cli_consume = Command::new(oasis7_ci_bin())
        .args([
            "check-graph",
            "--repo-root",
            root.to_str().unwrap(),
            "--check-feature-policy",
            "--architecture-rules",
            root.join("ci/rules.json").to_str().unwrap(),
            "--plan-file",
            pc.to_str().unwrap(),
        ])
        .env("POLICY_SHA", &pending_sha)
        .env("TESTED_SHA", &active_sha)
        .output()
        .expect("run consume pending check");
    assert!(
        cli_consume.status.success(),
        "{}",
        String::from_utf8_lossy(&cli_consume.stdout)
    );
    let _ = (evaluate_feature_policy, fs::metadata(&root));
}
