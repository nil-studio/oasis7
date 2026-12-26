//! End-to-end contract and security regression tests for `oasis7-ci test-bundle` (`v1.4.0`):
//! `merge`, `delivery-layout`, `pack-delivery` (gzip/zstd/tar), `unpack-delivery`,
//! `filter-entries`, and `run-shard` (`R1` domain-neutral).

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use oasis7_ci::cache_archive_tar::{
    TAR_BLOCKSIZE, write_tar_padding, write_tar_record_termination,
};
use oasis7_ci::json_lite::{JsonValue, parse_json_strict};
use oasis7_ci::sha256::{json_escape, sha256_hex};

static TB_SEQ: AtomicU64 = AtomicU64::new(1);

struct ScopedTempDir {
    path: PathBuf,
}

impl ScopedTempDir {
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let seq = TB_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "o7ci-tb-{tag}-{}-{nanos}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }
}

impl Drop for ScopedTempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn ci_bin() -> &'static str {
    env!("CARGO_BIN_EXE_oasis7-ci")
}

fn python_array_sha(cases: &[&str]) -> String {
    let inner: Vec<String> = cases
        .iter()
        .map(|c| format!("\"{}\"", json_escape(c)))
        .collect();
    sha256_hex(format!("[{}]", inner.join(", ")).as_bytes())
}

fn write_exec_libtest_stub(
    path: &Path,
    all_cases: &[&str],
    ignored_cases: &[&str],
    extra_body: &str,
) -> (String, usize) {
    if let Some(p) = path.parent() {
        fs::create_dir_all(p).unwrap();
    }
    let cases_lit = all_cases.join(" ");
    let ign_lit = ignored_cases.join(" ");
    let script = format!(
        r#"#!/usr/bin/env bash
set -euo pipefail
ALL_CASES=({cases_lit})
IGN_CASES=({ign_lit})
EXACT=0
RUN_IGNORED=0
FILTER=""
SKIPS=()
while [[ $# -gt 0 ]]; do
  case "$1" in
    --exact) EXACT=1; shift ;;
    --ignored) RUN_IGNORED=1; shift ;;
    --skip) SKIPS+=("$2"); shift 2 ;;
    --test-threads=*|--nocapture) shift ;;
    *) FILTER="$1"; shift ;;
  esac
done
{extra_body}
is_in() {{
  local needle="$1"; shift
  for x in "$@"; do [[ "$x" == "$needle" ]] && return 0; done
  return 1
}}
PASSED=0
IGNORED=0
for c in "${{ALL_CASES[@]}}"; do
  ig=0
  if [[ ${{#IGN_CASES[@]}} -gt 0 ]] && is_in "$c" "${{IGN_CASES[@]}}"; then ig=1; fi
  if [[ ${{#SKIPS[@]}} -gt 0 ]] && is_in "$c" "${{SKIPS[@]}}"; then continue; fi
  if [[ -n "$FILTER" ]]; then
    if [[ "$EXACT" -eq 1 ]]; then
      [[ "$c" == "$FILTER" ]] || continue
    else
      [[ "$c" == *"$FILTER"* ]] || continue
    fi
  fi
  if [[ "$RUN_IGNORED" -eq 1 ]]; then
    [[ "$ig" -eq 1 ]] || continue
    PASSED=$((PASSED + 1))
  else
    if [[ "$ig" -eq 1 ]]; then
      IGNORED=$((IGNORED + 1))
    else
      PASSED=$((PASSED + 1))
    fi
  fi
done
echo "running $PASSED tests"
echo "test result: ok. ${{PASSED}} passed; 0 failed; ${{IGNORED}} ignored; 0 measured; 0 filtered out"
"#
    );
    fs::write(path, script.as_bytes()).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    (sha256_hex(script.as_bytes()), script.len())
}

fn seed_component_bundle(
    root: &Path,
    scope: &str,
    plan_json: &str,
    tested_sha: &str,
    lib_bytes: &[u8],
    binaries_json: &str,
    included_json: &str,
) {
    fs::create_dir_all(root.join("bin")).unwrap();
    fs::create_dir_all(root.join("lib")).unwrap();
    let lib_p = root.join("lib/libshared_fixture.so");
    fs::write(&lib_p, lib_bytes).unwrap();
    let lib_sha = sha256_hex(lib_bytes);

    let res_bytes = b"{\"fixture_version\":1}\n";
    fs::create_dir_all(root.join("assets")).unwrap();
    fs::write(root.join("assets/meta.json"), res_bytes).unwrap();
    let res_sha = sha256_hex(res_bytes);

    let mf = format!(
        r#"{{
  "schema_version": 2,
  "scope": "{scope}",
  "formal_component_version": 1,
  "tested_sha": "{tested_sha}",
  "source_sha": "{tested_sha}",
  "producer_run_id": "9001",
  "producer_attempt": "1",
  "checkout": "/workspace/synth",
  "config_sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
  "formal_authority_sha256": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
  "rust_toolchain": "1.88.0",
  "rustc_version": "rustc 1.88.0",
  "target_triple": "x86_64-unknown-linux-gnu",
  "runner_image": "ubuntu24",
  "execution_plan": {plan_json},
  "binaries": {binaries_json},
  "included_binaries": {included_json},
  "libraries": {{"lib/libshared_fixture.so": "{lib_sha}"}},
  "resources": {{"assets/meta.json": "{res_sha}"}},
  "suites": {{}},
  "selection": null,
  "build_timings": [{{"variant": "var-{scope}", "seconds": 1.2}}]
}}"#
    );
    fs::write(root.join("manifest.json"), mf).unwrap();
}

#[test]
fn test_bundle_version_merge_delivery_filter_and_run_shard_e2e_contracts() {
    let ver_out = Command::new(ci_bin()).arg("--version").output().unwrap();
    assert!(ver_out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&ver_out.stdout).trim(),
        "oasis7-ci 1.6.0"
    );

    let tmp = ScopedTempDir::new("e2e");
    let repo_root = tmp.path.join("repo");
    fs::create_dir_all(repo_root.join("pkgs/core_engine")).unwrap();
    fs::create_dir_all(repo_root.join("pkgs/net_mesh")).unwrap();
    fs::create_dir_all(repo_root.join("pkgs/store_wal")).unwrap();

    let sha40 = "1111111111111111111111111111111111111111";
    let plan_json = format!(
        r#"{{
  "fast_plan_version": 1,
  "execution_profile": "pr-fast",
  "scope": "targeted",
  "source_sha": "{sha40}",
  "tested_sha": "{sha40}",
  "ordinary_artifact_partition_version": 2,
  "ordinary_artifact_delivery_version": 2,
  "ordinary_universal_sharding_version": 1,
  "ordinary_artifact_partitions": ["controls", "native-0", "native-1"],
  "ordinary_partitions": ["controls", "native-0", "native-1"],
  "formal_suites": ["formal_smoke"]
}}"#
    );
    let plan_p = tmp.path.join("selection.json");
    fs::write(&plan_p, &plan_json).unwrap();

    // Source A: core_engine lib (6 active + 1 ignored cases, including 1 exclusive & 1 slow)
    let src_a = tmp.path.join("src_a");
    let core_all = [
        "engine::tests::case_01",
        "engine::tests::case_02",
        "engine::tests::case_03",
        "engine::tests::case_04",
        "engine::tests::case_exclusive",
        "engine::tests::case_slow",
        "engine::tests::case_z_ignored",
    ];
    let core_ign = ["engine::tests::case_z_ignored"];
    let (core_sha, core_len) =
        write_exec_libtest_stub(&src_a.join("bin/core_engine_lib"), &core_all, &core_ign, "");
    let core_list_sha = python_array_sha(&core_all);
    let bins_a = format!(
        r#"{{
  "core_engine_lib": {{
    "path": "bin/core_engine_lib",
    "sha256": "{core_sha}",
    "bytes": {core_len},
    "package": "core_engine",
    "target": "core_engine",
    "target_kind": ["lib"],
    "variant": "required",
    "test": true,
    "ordinary": true,
    "profile": {{"test": true}},
    "cwd": "pkgs/core_engine",
    "tests": ["engine::tests::case_01", "engine::tests::case_02", "engine::tests::case_03", "engine::tests::case_04", "engine::tests::case_exclusive", "engine::tests::case_slow", "engine::tests::case_z_ignored"],
    "ignored_tests": ["engine::tests::case_z_ignored"],
    "test_list_sha256": "{core_list_sha}",
    "libraries": ["lib/libshared_fixture.so"]
  }}
}}"#
    );
    seed_component_bundle(
        &src_a,
        "comp-alpha",
        &plan_json,
        sha40,
        b"shared-so-payload-v1",
        &bins_a,
        "[\"core_engine_lib\"]",
    );

    // Source B: net_mesh integration test + companion executable + store_wal integration test
    let src_b = tmp.path.join("src_b");
    let net_cases = ["mesh::tests::ping_a", "mesh::tests::ping_b"];
    let (net_sha, net_len) =
        write_exec_libtest_stub(&src_b.join("bin/net_mesh_int"), &net_cases, &[], "");
    let net_list_sha = python_array_sha(&net_cases);

    let wal_cases = ["wal::tests::append_ok", "wal::tests::recover_ok"];
    let (wal_sha, wal_len) =
        write_exec_libtest_stub(&src_b.join("bin/store_wal_int"), &wal_cases, &[], "");
    let wal_list_sha = python_array_sha(&wal_cases);

    let (comp_sha, comp_len) = write_exec_libtest_stub(
        &src_b.join("bin/required-executable-net-helper"),
        &[],
        &[],
        "",
    );
    let bins_b = format!(
        r#"{{
  "net_mesh_int": {{
    "path": "bin/net_mesh_int",
    "sha256": "{net_sha}",
    "bytes": {net_len},
    "package": "net_mesh",
    "target": "net_mesh_int",
    "target_kind": ["test"],
    "variant": "required",
    "test": true,
    "ordinary": true,
    "profile": {{"test": true}},
    "cwd": "pkgs/net_mesh",
    "tests": ["mesh::tests::ping_a", "mesh::tests::ping_b"],
    "ignored_tests": [],
    "test_list_sha256": "{net_list_sha}",
    "cargo_bin_exe_deps": ["net_helper"],
    "libraries": ["lib/libshared_fixture.so"]
  }},
  "required-executable-net-helper": {{
    "path": "bin/required-executable-net-helper",
    "sha256": "{comp_sha}",
    "bytes": {comp_len},
    "package": "net_mesh",
    "target": "net_helper",
    "target_kind": ["bin"],
    "variant": "required",
    "test": false,
    "ordinary": false,
    "profile": {{"test": false}},
    "cwd": "pkgs/net_mesh",
    "tests": [],
    "ignored_tests": [],
    "libraries": ["lib/libshared_fixture.so"]
  }},
  "store_wal_int": {{
    "path": "bin/store_wal_int",
    "sha256": "{wal_sha}",
    "bytes": {wal_len},
    "package": "store_wal",
    "target": "store_wal_int",
    "target_kind": ["test"],
    "variant": "required",
    "test": true,
    "ordinary": true,
    "profile": {{"test": true}},
    "cwd": "pkgs/store_wal",
    "tests": ["wal::tests::append_ok", "wal::tests::recover_ok"],
    "ignored_tests": [],
    "test_list_sha256": "{wal_list_sha}",
    "libraries": ["lib/libshared_fixture.so"]
  }}
}}"#
    );
    seed_component_bundle(
        &src_b,
        "comp-beta",
        &plan_json,
        sha40,
        b"shared-so-payload-v1",
        &bins_b,
        "[\"net_mesh_int\", \"required-executable-net-helper\", \"store_wal_int\"]",
    );

    let merge_policy = r#"{
  "expected_scopes": ["comp-alpha", "comp-beta"],
  "component_version_key": "formal_component_version",
  "suites": {
    "formal_smoke": [
      {"binary": "core_engine_lib", "name": "engine::tests::case_z_ignored", "ignored": true, "shard": "formal-shard-0"}
    ]
  }
}"#;
    let merge_pol_p = tmp.path.join("merge_policy.json");
    fs::write(&merge_pol_p, merge_policy).unwrap();

    // 1. Merge source bundles -> merged ordinary bundle
    let merged_dir = tmp.path.join("merged_bundle");
    let merge_out = Command::new(ci_bin())
        .args([
            "test-bundle",
            "merge",
            "--sources",
            src_a.to_str().unwrap(),
            src_b.to_str().unwrap(),
            "--bundle",
            merged_dir.to_str().unwrap(),
            "--output-scope",
            "ordinary",
            "--plan-file",
            plan_p.to_str().unwrap(),
            "--policy-file",
            merge_pol_p.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        merge_out.status.success(),
        "{}",
        String::from_utf8_lossy(&merge_out.stderr)
    );
    let merge_rep = parse_json_strict(&String::from_utf8_lossy(&merge_out.stdout)).unwrap();
    assert_eq!(merge_rep.as_object().unwrap()["binaries"].as_int(), Some(4));
    assert_eq!(
        merge_rep.as_object().unwrap()["libraries"].as_int(),
        Some(1)
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        let src_ino = fs::metadata(src_a.join("bin/core_engine_lib"))
            .unwrap()
            .ino();
        let dst_ino = fs::metadata(merged_dir.join("bin/core_engine_lib"))
            .unwrap()
            .ino();
        assert_eq!(
            src_ino, dst_ino,
            "same-filesystem merge must hardlink verified artifacts"
        );
    }

    // 2. Delivery policy + delivery-layout
    let deliv_policy = r#"{
  "primary_runtime_target": {
    "package": "core_engine",
    "target": "core_engine",
    "target_kind": "lib",
    "variant": "required"
  },
  "splittable_packages": ["core_engine"],
  "exclusive_cases": {"core_engine": ["engine::tests::case_exclusive"]},
  "slow_cases": {"core_engine": ["engine::tests::case_slow"]},
  "slow_timeout_seconds": 1200,
  "default_timeout_seconds": 300,
  "shard_suites": {"formal-shard-0": ["formal_smoke"]}
}"#;
    let deliv_pol_p = tmp.path.join("delivery_policy.json");
    fs::write(&deliv_pol_p, deliv_policy).unwrap();

    let layout_out = Command::new(ci_bin())
        .args([
            "test-bundle",
            "delivery-layout",
            "--bundle",
            merged_dir.to_str().unwrap(),
            "--plan-file",
            plan_p.to_str().unwrap(),
            "--policy-file",
            deliv_pol_p.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        layout_out.status.success(),
        "{}",
        String::from_utf8_lossy(&layout_out.stderr)
    );
    let layout_json = parse_json_strict(&String::from_utf8_lossy(&layout_out.stdout)).unwrap();
    let l_map = layout_json.as_object().unwrap()["layout"]
        .as_object()
        .unwrap();
    // core_engine_lib is split across native-0 & native-1 so it MUST reside in "common"!
    let common_bins: Vec<&str> = l_map["common"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(JsonValue::as_str)
        .collect();
    assert_eq!(common_bins, vec!["core_engine_lib"]);
    // Single-consumer companion executable must follow net_mesh_int rather than bloating common!
    let n0_bins: Vec<&str> = l_map["native-0"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(JsonValue::as_str)
        .collect();
    let n1_bins: Vec<&str> = l_map["native-1"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(JsonValue::as_str)
        .collect();
    for (part_bins, other_bins) in [(&n0_bins, &n1_bins), (&n1_bins, &n0_bins)] {
        if part_bins.contains(&"net_mesh_int") {
            assert!(part_bins.contains(&"required-executable-net-helper"));
            assert!(!other_bins.contains(&"required-executable-net-helper"));
        }
    }

    // 3. Pack delivery with zstd AND gzip, then unpack & execute every partition via filter-entries + run-shard
    for (codec_name, ext) in [("zstd", "tar.zst"), ("gzip", "tar.gz")] {
        let archives_dir = tmp.path.join(format!("delivery_{codec_name}"));
        let pack_out = Command::new(ci_bin())
            .args([
                "test-bundle",
                "pack-delivery",
                "--bundle",
                merged_dir.to_str().unwrap(),
                "--out-dir",
                archives_dir.to_str().unwrap(),
                "--plan-file",
                plan_p.to_str().unwrap(),
                "--policy-file",
                deliv_pol_p.to_str().unwrap(),
                "--codec",
                codec_name,
            ])
            .output()
            .unwrap();
        assert!(
            pack_out.status.success(),
            "{}",
            String::from_utf8_lossy(&pack_out.stderr)
        );
        assert!(archives_dir.join("delivery.json").is_file());

        let mut total_observed_cases = 0i64;
        for part in ["native-0", "native-1"] {
            let unpacked = tmp.path.join(format!("unpacked_{codec_name}_{part}"));
            let unp_out = Command::new(ci_bin())
                .args([
                    "test-bundle",
                    "unpack-delivery",
                    "--common",
                    archives_dir.join(format!("common.{ext}")).to_str().unwrap(),
                    "--payload",
                    archives_dir.join(format!("{part}.{ext}")).to_str().unwrap(),
                    "--bundle",
                    unpacked.to_str().unwrap(),
                    "--partition",
                    part,
                    "--plan-file",
                    plan_p.to_str().unwrap(),
                    "--policy-file",
                    deliv_pol_p.to_str().unwrap(),
                ])
                .output()
                .unwrap();
            assert!(
                unp_out.status.success(),
                "{}",
                String::from_utf8_lossy(&unp_out.stderr)
            );

            let filt_out = Command::new(ci_bin())
                .args([
                    "test-bundle",
                    "filter-entries",
                    "--bundle",
                    unpacked.to_str().unwrap(),
                    "--plan-file",
                    plan_p.to_str().unwrap(),
                    "--policy-file",
                    deliv_pol_p.to_str().unwrap(),
                    "--partition",
                    part,
                ])
                .output()
                .unwrap();
            assert!(
                filt_out.status.success(),
                "{}",
                String::from_utf8_lossy(&filt_out.stderr)
            );
            let entries_path = tmp.path.join(format!("entries_{codec_name}_{part}.json"));
            fs::write(&entries_path, &filt_out.stdout).unwrap();

            let entries_val =
                parse_json_strict(&String::from_utf8_lossy(&filt_out.stdout)).unwrap();
            for item in entries_val.as_array().unwrap() {
                let obj = item.as_object().unwrap();
                if obj["name"].as_str() == Some("engine::tests::case_slow") {
                    assert_eq!(obj["timeout_seconds"].as_int(), Some(1200));
                }
                if obj["name"].as_str() == Some("engine::tests::case_exclusive") {
                    assert_eq!(obj["exclusive"].as_bool(), Some(true));
                }
            }

            let results_p = tmp.path.join(format!("results_{codec_name}_{part}.jsonl"));
            let log_dir = tmp.path.join(format!("logs_{codec_name}_{part}"));
            let run_out = Command::new(ci_bin())
                .args([
                    "test-bundle",
                    "run-shard",
                    "--entries-file",
                    entries_path.to_str().unwrap(),
                    "--bundle",
                    unpacked.to_str().unwrap(),
                    "--results",
                    results_p.to_str().unwrap(),
                    "--repo-root",
                    repo_root.to_str().unwrap(),
                    "--log-dir",
                    log_dir.to_str().unwrap(),
                    "--jobs",
                    "2",
                    "--capture-only",
                ])
                .output()
                .unwrap();
            assert!(
                run_out.status.success(),
                "{}",
                String::from_utf8_lossy(&run_out.stderr)
            );
            let summary = parse_json_strict(&String::from_utf8_lossy(&run_out.stdout)).unwrap();
            assert_eq!(summary.as_object().unwrap()["passed"].as_bool(), Some(true));

            let lines: Vec<String> = fs::read_to_string(&results_p)
                .unwrap()
                .lines()
                .map(str::to_string)
                .collect();
            assert_eq!(lines.len(), entries_val.as_array().unwrap().len());
            for line in lines {
                let rec = parse_json_strict(&line).unwrap();
                let ro = rec.as_object().unwrap();
                assert_eq!(ro["passed"].as_bool(), Some(true));
                assert_eq!(ro["count_ok"].as_bool(), Some(true));
                assert_eq!(ro["exit_code"].as_int(), Some(0));
                assert_eq!(ro["partition"].as_str(), Some(part));
                assert_eq!(ro["cleanup_result"].as_str(), Some("clean"));
                total_observed_cases += ro["observed_passed"].as_int().unwrap();
            }
        }
        // 6 non-ignored in core_engine_lib + 2 in net_mesh_int + 2 in store_wal_int = 10 cases total!
        assert_eq!(total_observed_cases, 10);
    }

    // 4. Formal shard filter-entries + direct bundle run-shard (--ignored exact test)
    let formal_res = tmp.path.join("formal_results.jsonl");
    let formal_run = Command::new(ci_bin())
        .args([
            "test-bundle",
            "run-shard",
            "--bundle",
            merged_dir.to_str().unwrap(),
            "--plan-file",
            plan_p.to_str().unwrap(),
            "--policy-file",
            deliv_pol_p.to_str().unwrap(),
            "--shard",
            "formal-shard-0",
            "--results",
            formal_res.to_str().unwrap(),
            "--repo-root",
            repo_root.to_str().unwrap(),
            "--capture-only",
        ])
        .output()
        .unwrap();
    assert!(
        formal_run.status.success(),
        "{}",
        String::from_utf8_lossy(&formal_run.stderr)
    );
    let f_rec = parse_json_strict(fs::read_to_string(&formal_res).unwrap().trim()).unwrap();
    assert_eq!(f_rec.as_object().unwrap()["passed"].as_bool(), Some(true));
    assert_eq!(
        f_rec.as_object().unwrap()["shard"].as_str(),
        Some("formal-shard-0")
    );
    assert_eq!(
        f_rec.as_object().unwrap()["observed_passed"].as_int(),
        Some(1)
    );
}

#[test]
fn test_bundle_fail_closed_security_and_runner_error_contracts() {
    let tmp = ScopedTempDir::new("sec");
    let sha40 = "2222222222222222222222222222222222222222";
    let plan_json = format!(
        r#"{{"fast_plan_version": 1, "execution_profile": "pr-fast", "scope": "targeted", "source_sha": "{sha40}", "tested_sha": "{sha40}", "ordinary_artifact_partition_version": 2, "ordinary_artifact_delivery_version": 2, "ordinary_artifact_partitions": ["native-0"]}}"#
    );

    // A. Duplicate binary conflict across merge sources -> fail closed
    let s1 = tmp.path.join("dup1");
    let s2 = tmp.path.join("dup2");
    let (b_sha, b_len) = write_exec_libtest_stub(&s1.join("bin/dup_bin"), &["t1"], &[], "");
    write_exec_libtest_stub(&s2.join("bin/dup_bin"), &["t1"], &[], "");
    let list_sha = python_array_sha(&["t1"]);
    let b_json = format!(
        r#"{{"dup_bin": {{"path": "bin/dup_bin", "sha256": "{b_sha}", "bytes": {b_len}, "test": true, "ordinary": true, "tests": ["t1"], "ignored_tests": [], "test_list_sha256": "{list_sha}", "libraries": []}}}}"#
    );
    seed_component_bundle(
        &s1,
        "role-1",
        &plan_json,
        sha40,
        b"lib1",
        &b_json,
        "[\"dup_bin\"]",
    );
    seed_component_bundle(
        &s2,
        "role-2",
        &plan_json,
        sha40,
        b"lib1",
        &b_json,
        "[\"dup_bin\"]",
    );

    let dup_out = Command::new(ci_bin())
        .args([
            "test-bundle",
            "merge",
            "--sources",
            s1.to_str().unwrap(),
            s2.to_str().unwrap(),
            "--bundle",
            tmp.path.join("out_dup").to_str().unwrap(),
            "--output-scope",
            "ordinary",
        ])
        .output()
        .unwrap();
    assert!(!dup_out.status.success());
    assert!(String::from_utf8_lossy(&dup_out.stderr).contains("duplicate binary entry"));
    assert!(!tmp.path.join("out_dup").exists());

    // B. Conflicting shared library sha256 across merge sources -> fail closed
    let s3 = tmp.path.join("lib_conflict");
    let (b3_sha, b3_len) = write_exec_libtest_stub(&s3.join("bin/other_bin"), &["t2"], &[], "");
    let l3_sha = python_array_sha(&["t2"]);
    let b3_json = format!(
        r#"{{"other_bin": {{"path": "bin/other_bin", "sha256": "{b3_sha}", "bytes": {b3_len}, "test": true, "ordinary": true, "tests": ["t2"], "ignored_tests": [], "test_list_sha256": "{l3_sha}", "libraries": []}}}}"#
    );
    seed_component_bundle(
        &s3,
        "role-3",
        &plan_json,
        sha40,
        b"DIFFERENT-LIB-BYTES",
        &b3_json,
        "[\"other_bin\"]",
    );
    let lib_conf = Command::new(ci_bin())
        .args([
            "test-bundle",
            "merge",
            "--sources",
            s1.to_str().unwrap(),
            s3.to_str().unwrap(),
            "--bundle",
            tmp.path.join("out_lib_conf").to_str().unwrap(),
            "--output-scope",
            "ordinary",
        ])
        .output()
        .unwrap();
    assert!(!lib_conf.status.success());
    assert!(String::from_utf8_lossy(&lib_conf.stderr).contains("conflicting library digest"));

    // C. Symlink inside source bundle -> fail closed
    #[cfg(unix)]
    {
        let s_sym = tmp.path.join("sym_src");
        seed_component_bundle(
            &s_sym,
            "role-sym",
            &plan_json,
            sha40,
            b"lib1",
            &b_json,
            "[\"dup_bin\"]",
        );
        let real_target = tmp.path.join("outside_exec");
        write_exec_libtest_stub(&real_target, &["t1"], &[], "");
        std::os::unix::fs::symlink(&real_target, s_sym.join("bin/dup_bin")).unwrap();
        let sym_out = Command::new(ci_bin())
            .args([
                "test-bundle",
                "merge",
                "--sources",
                s_sym.to_str().unwrap(),
                "--bundle",
                tmp.path.join("out_sym").to_str().unwrap(),
                "--output-scope",
                "ordinary",
            ])
            .output()
            .unwrap();
        assert!(!sym_out.status.success());
        assert!(String::from_utf8_lossy(&sym_out.stderr).contains("symlink forbidden"));
    }

    // D. Path traversal in manifest binary path -> fail closed
    let s_trav = tmp.path.join("trav_src");
    let trav_bins = format!(
        r#"{{"dup_bin": {{"path": "bin/../dup_bin", "sha256": "{b_sha}", "bytes": {b_len}, "test": true, "ordinary": true, "tests": ["t1"], "ignored_tests": []}}}}"#
    );
    seed_component_bundle(
        &s_trav,
        "role-trav",
        &plan_json,
        sha40,
        b"lib1",
        &trav_bins,
        "[\"dup_bin\"]",
    );
    let trav_out = Command::new(ci_bin())
        .args([
            "test-bundle",
            "merge",
            "--sources",
            s_trav.to_str().unwrap(),
            "--bundle",
            tmp.path.join("out_trav").to_str().unwrap(),
            "--output-scope",
            "ordinary",
        ])
        .output()
        .unwrap();
    assert!(!trav_out.status.success());
    assert!(String::from_utf8_lossy(&trav_out.stderr).contains("unsafe bundle relative path"));

    // E. Tampered delivery archive payload digest & symlink tar member rejection
    let good_bundle = tmp.path.join("good_bundle");
    let ok_merge = Command::new(ci_bin())
        .args([
            "test-bundle",
            "merge",
            "--sources",
            s1.to_str().unwrap(),
            "--bundle",
            good_bundle.to_str().unwrap(),
            "--output-scope",
            "ordinary",
        ])
        .output()
        .unwrap();
    assert!(ok_merge.status.success());

    let raw_tar_dir = tmp.path.join("tar_deliv");
    let pack_tar = Command::new(ci_bin())
        .args([
            "test-bundle",
            "pack-delivery",
            "--bundle",
            good_bundle.to_str().unwrap(),
            "--out-dir",
            raw_tar_dir.to_str().unwrap(),
            "--codec",
            "tar",
        ])
        .output()
        .unwrap();
    assert!(
        pack_tar.status.success(),
        "{}",
        String::from_utf8_lossy(&pack_tar.stderr)
    );

    // Corrupt a payload byte inside native-0.tar and assert unpack-delivery fails closed and removes out_dir
    let mut tar_bytes = fs::read(raw_tar_dir.join("native-0.tar")).unwrap();
    let needle = b"test result: ok.";
    let pos = tar_bytes
        .windows(needle.len())
        .position(|w| w == needle)
        .unwrap();
    tar_bytes[pos] ^= 0xff;
    let corrupt_payload = tmp.path.join("corrupt_native_0.tar");
    fs::write(&corrupt_payload, &tar_bytes).unwrap();

    let bad_unpack_dir = tmp.path.join("bad_unpacked");
    let bad_unp = Command::new(ci_bin())
        .args([
            "test-bundle",
            "unpack-delivery",
            "--common",
            raw_tar_dir.join("common.tar").to_str().unwrap(),
            "--payload",
            corrupt_payload.to_str().unwrap(),
            "--bundle",
            bad_unpack_dir.to_str().unwrap(),
            "--partition",
            "native-0",
        ])
        .output()
        .unwrap();
    assert!(!bad_unp.status.success());
    assert!(String::from_utf8_lossy(&bad_unp.stderr).contains("sha256 mismatch"));
    assert!(
        !bad_unpack_dir.exists(),
        "failed unpack must clean up partial directory"
    );

    // Craft a malicious USTAR archive with symlink typeflag '2' and assert rejection
    let mut evil_tar: Vec<u8> = Vec::new();
    let mut sym_hdr = [0u8; TAR_BLOCKSIZE];
    sym_hdr[..13].copy_from_slice(b"manifest.json");
    sym_hdr[100..107].copy_from_slice(b"0000777");
    sym_hdr[108..115].copy_from_slice(b"0000000");
    sym_hdr[116..123].copy_from_slice(b"0000000");
    sym_hdr[124..135].copy_from_slice(b"00000000000");
    sym_hdr[136..147].copy_from_slice(b"00000000000");
    sym_hdr[148..156].fill(b' ');
    sym_hdr[156] = b'2'; // SYMTYPE
    sym_hdr[157..168].copy_from_slice(b"/etc/passwd");
    sym_hdr[257..263].copy_from_slice(b"ustar\0");
    sym_hdr[263..265].copy_from_slice(b"00");
    let chk = format!("{:06o}", sym_hdr.iter().map(|&b| u64::from(b)).sum::<u64>());
    sym_hdr[148..154].copy_from_slice(chk.as_bytes());
    sym_hdr[154] = 0;
    sym_hdr[155] = b' ';
    evil_tar.extend_from_slice(&sym_hdr);
    let pad = write_tar_padding(&mut evil_tar, 0).unwrap();
    write_tar_record_termination(&mut evil_tar, (TAR_BLOCKSIZE as u64) + pad).unwrap();
    let evil_tar_p = tmp.path.join("evil_symlink.tar");
    fs::write(&evil_tar_p, &evil_tar).unwrap();

    let evil_unp = Command::new(ci_bin())
        .args([
            "test-bundle",
            "unpack-delivery",
            "--common",
            evil_tar_p.to_str().unwrap(),
            "--payload",
            raw_tar_dir.join("native-0.tar").to_str().unwrap(),
            "--bundle",
            tmp.path.join("evil_out").to_str().unwrap(),
            "--partition",
            "native-0",
        ])
        .output()
        .unwrap();
    assert!(!evil_unp.status.success());
    assert!(String::from_utf8_lossy(&evil_unp.stderr).contains("refuses symlinks"));

    // F. run-shard fail-closed on spoofed exit 0 without libtest count match, non-zero exit, and timeout
    let spoof_bin = tmp.path.join("spoof_ok.sh");
    write_exec_libtest_stub(
        &spoof_bin,
        &["t1"],
        &[],
        "echo 'no libtest summary'; exit 0",
    );
    let fail_bin = tmp.path.join("fail_bin.sh");
    write_exec_libtest_stub(&fail_bin, &["t1"], &[], "echo 'assertion failed'; exit 1");
    let hang_bin = tmp.path.join("hang_bin.sh");
    write_exec_libtest_stub(&hang_bin, &["t1"], &[], "sleep 10");

    let neg_entries = format!(
        r#"[
  {{"suite": "ordinary", "name": "spoof_case", "binary": "spoof", "binary_path": "{}", "args": [], "cwd": ".", "expected_count": 1}},
  {{"suite": "ordinary", "name": "fail_case", "binary": "fail", "binary_path": "{}", "args": [], "cwd": ".", "expected_count": 1}},
  {{"suite": "ordinary", "name": "timeout_case", "binary": "hang", "binary_path": "{}", "args": [], "cwd": ".", "expected_count": 1, "timeout_seconds": 1}}
]"#,
        spoof_bin.display(),
        fail_bin.display(),
        hang_bin.display()
    );
    let neg_entries_p = tmp.path.join("neg_entries.json");
    fs::write(&neg_entries_p, neg_entries).unwrap();
    let neg_results_p = tmp.path.join("neg_results.jsonl");

    let neg_run = Command::new(ci_bin())
        .args([
            "test-bundle",
            "run-shard",
            "--entries-file",
            neg_entries_p.to_str().unwrap(),
            "--results",
            neg_results_p.to_str().unwrap(),
            "--repo-root",
            tmp.path.to_str().unwrap(),
            "--capture-only",
        ])
        .output()
        .unwrap();
    assert!(
        !neg_run.status.success(),
        "run-shard must fail closed on spoof/fail/timeout"
    );

    let recs: Vec<JsonValue> = fs::read_to_string(&neg_results_p)
        .unwrap()
        .lines()
        .map(|l| parse_json_strict(l).unwrap())
        .collect();
    assert_eq!(recs.len(), 3);
    // 1) Spoofed exit 0 without libtest summary -> exit_code 0, count_ok false, passed false!
    assert_eq!(recs[0].as_object().unwrap()["exit_code"].as_int(), Some(0));
    assert_eq!(
        recs[0].as_object().unwrap()["count_ok"].as_bool(),
        Some(false)
    );
    assert_eq!(
        recs[0].as_object().unwrap()["passed"].as_bool(),
        Some(false)
    );
    // 2) Non-zero exit -> exit_code 1, passed false!
    assert_eq!(recs[1].as_object().unwrap()["exit_code"].as_int(), Some(1));
    assert_eq!(
        recs[1].as_object().unwrap()["passed"].as_bool(),
        Some(false)
    );
    // 3) Timeout -> timeout true, passed false, clean process cleanup!
    assert_eq!(
        recs[2].as_object().unwrap()["timeout"].as_bool(),
        Some(true)
    );
    assert_eq!(
        recs[2].as_object().unwrap()["passed"].as_bool(),
        Some(false)
    );
    let seen_names: BTreeSet<&str> = recs
        .iter()
        .filter_map(|r| r.as_object().unwrap()["test_name"].as_str())
        .collect();
    assert_eq!(
        seen_names,
        BTreeSet::from(["spoof_case", "fail_case", "timeout_case"])
    );
}

#[test]
fn test_bundle_relative_cwd_split_stdout_and_nested_resource_merge() {
    let tmp = ScopedTempDir::new("rel-split-res");
    let (s1, s2, out_b, repo_d) = (
        tmp.path.join("s1"),
        tmp.path.join("s2"),
        tmp.path.join("merged"),
        tmp.path.join("repo"),
    );
    for d in [
        s1.join("bin"),
        s2.join("bin"),
        s2.join("preview"),
        repo_d.join("sub"),
    ] {
        fs::create_dir_all(d).unwrap();
    }
    let b1 = s1.join("bin/t1");
    fs::write(&b1, "#!/bin/sh\nprintf 'test result: ok. 1 '\nprintf 'diag\\n' >&2\nprintf 'passed; 0 failed; 0 ignored;\\n'\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&b1, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let (sha2, len2) = write_exec_libtest_stub(&s2.join("bin/t2"), &["c1"], &[], "");
    fs::write(s2.join("preview/p.dat"), b"preview-payload").unwrap();
    let (sha1, len1, pv_sha) = (
        sha256_hex(&fs::read(&b1).unwrap()),
        fs::metadata(&b1).unwrap().len(),
        sha256_hex(b"preview-payload"),
    );
    fs::write(s1.join("manifest.json"), format!(r#"{{"schema_version":1,"scope":"c1","libraries":{{}},"included_binaries":["t1"],"binaries":{{"t1":{{"path":"bin/t1","sha256":"{sha1}","bytes":{len1},"test":true,"cwd":"sub","tests":["a"]}}}}}}"#)).unwrap();
    fs::write(s2.join("manifest.json"), format!(r#"{{"schema_version":1,"scope":"c2","libraries":{{}},"included_binaries":["t2"],"preview_provider":{{"files":[{{"path":"preview/p.dat","sha256":"{pv_sha}"}}]}},"binaries":{{"t2":{{"path":"bin/t2","sha256":"{sha2}","bytes":{len2},"test":true,"cwd":"sub","tests":["c1"]}}}}}}"#)).unwrap();
    let m_out = Command::new(ci_bin())
        .args([
            "test-bundle",
            "merge",
            "--sources",
            s1.to_str().unwrap(),
            s2.to_str().unwrap(),
            "--bundle",
            out_b.to_str().unwrap(),
            "--output-scope",
            "ordinary",
        ])
        .output()
        .unwrap();
    assert!(
        m_out.status.success(),
        "{}",
        String::from_utf8_lossy(&m_out.stderr)
    );
    assert!(out_b.join("preview/p.dat").is_file());
    fs::write(tmp.path.join("rel_entries.json"), r#"[{"suite":"ordinary","name":"split_rel","binary":"t1","binary_path":"bin/t1","args":[],"cwd":"sub","expected_count":1}]"#).unwrap();
    let r_out = Command::new(ci_bin())
        .current_dir(&tmp.path)
        .args([
            "test-bundle",
            "run-shard",
            "--bundle",
            "merged",
            "--repo-root",
            "repo",
            "--entries-file",
            "rel_entries.json",
            "--results",
            "rel_res.jsonl",
            "--capture-only",
        ])
        .output()
        .unwrap();
    assert!(
        r_out.status.success(),
        "{}",
        String::from_utf8_lossy(&r_out.stderr)
    );
    #[cfg(target_os = "linux")]
    if Path::new("/dev/full").exists() {
        fs::write(tmp.path.join("par_entries.json"), r#"[{"suite":"ordinary","name":"p1","binary":"t1","binary_path":"bin/t1","args":[],"cwd":"sub","expected_count":1},{"suite":"ordinary","name":"p2","binary":"t2","binary_path":"bin/t2","args":[],"cwd":"sub","expected_count":1}]"#).unwrap();
        let full_out = Command::new(ci_bin())
            .current_dir(&tmp.path)
            .args([
                "test-bundle",
                "run-shard",
                "--bundle",
                "merged",
                "--repo-root",
                "repo",
                "--entries-file",
                "par_entries.json",
                "--results",
                "/dev/full",
                "--jobs",
                "2",
                "--capture-only",
            ])
            .output()
            .unwrap();
        assert!(!full_out.status.success());
    }
}

#[test]
fn run_shard_over_60s_duration_gate_risk_exemption_and_allowlist_contracts() {
    let tmp = ScopedTempDir::new("over60s");
    let repo = tmp.path.join("repo");
    fs::create_dir_all(&repo).unwrap();
    let stub = tmp.path.join("slow_stub");
    write_exec_libtest_stub(
        &stub,
        &["slow_mod::heavy_case"],
        &[],
        r#"echo "test slow_mod::heavy_case has been running for over 60 seconds""#,
    );

    let write_entry = |file: &str, name: &str, bin: &str| -> PathBuf {
        let p = tmp.path.join(file);
        let body = format!(
            r#"[{{"suite":"ordinary","name":"{name}","binary":"{bin}","binary_path":"{}","args":[],"cwd":".","expected_count":1}}]"#,
            stub.display()
        );
        fs::write(&p, body).unwrap();
        p
    };
    let run_gate = |entries: &Path, res: &Path, extra: &[&str]| {
        let mut cmd = Command::new(ci_bin());
        cmd.args(["test-bundle", "run-shard", "--repo-root"])
            .arg(&repo)
            .arg("--entries-file")
            .arg(entries)
            .arg("--results")
            .arg(res)
            .args(["--forbid-over-60s", "--capture-only"])
            .args(extra);
        cmd.output().unwrap()
    };

    // 1. Fail-closed under --forbid-over-60s on non-risk ordinary test
    let ord_entries = write_entry("ord_entries.json", "ord_unit", "slow_bin");
    let res1 = tmp.path.join("res1.jsonl");
    assert!(!run_gate(&ord_entries, &res1, &[]).status.success());
    let rec1 = parse_json_strict(&fs::read_to_string(&res1).unwrap()).unwrap();
    let obj1 = rec1.as_object().unwrap();
    assert_eq!(obj1["passed"].as_bool(), Some(false));
    assert_eq!(obj1["over_60s_budget_ok"].as_bool(), Some(false));
    assert_eq!(
        obj1["over_60s_tests"].as_array().unwrap()[0].as_str(),
        Some("slow_mod::heavy_case")
    );

    // 2. Explicit allowlist file permits matching test
    let allow_p = tmp.path.join("allow.json");
    fs::write(&allow_p, r#"["slow_bin::slow_mod::heavy_case"]"#).unwrap();
    let res2 = tmp.path.join("res2.jsonl");
    let out2 = run_gate(
        &ord_entries,
        &res2,
        &["--over-60s-allowlist-file", allow_p.to_str().unwrap()],
    );
    assert!(
        out2.status.success(),
        "{}",
        String::from_utf8_lossy(&out2.stderr)
    );

    // 3. required-risk-* and required-full-fast-* scale harnesses are exempted from PR-fast >60s gate
    let risk_entries = write_entry("risk_entries.json", "required-risk-0-scale", "required-risk-0-scale");
    assert!(run_gate(&risk_entries, &tmp.path.join("res3.jsonl"), &[]).status.success());
    let full_entries = write_entry("full_entries.json", "required-full-fast-unit", "required-full-fast-unit");
    assert!(run_gate(&full_entries, &tmp.path.join("res4.jsonl"), &[]).status.success());

    // 4. Bundle manifest binary with features: ["test_tier_full"] is exempted even without prefix
    let (stub_sha, stub_len) = (sha256_hex(&fs::read(&stub).unwrap()), fs::metadata(&stub).unwrap().len());
    let mf_p = tmp.path.join("full_mf.json");
    fs::write(&mf_p, format!(r#"{{"scope":"ordinary","binaries":{{"slow_bin":{{"path":"bin/slow_bin","sha256":"{stub_sha}","bytes":{stub_len},"test":true,"tests":["slow_mod::heavy_case"],"features":["test_tier_full"]}}}}}}"#)).unwrap();
    assert!(run_gate(&ord_entries, &tmp.path.join("res5.jsonl"), &["--manifest", mf_p.to_str().unwrap()]).status.success());

    // 5. Symlinked repo_root/scripts fails closed during default allowlist discovery
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&tmp.path, repo.join("scripts")).unwrap();
        assert!(!run_gate(&risk_entries, &tmp.path.join("res6.jsonl"), &[]).status.success());
    }
}
