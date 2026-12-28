//! End-to-end contract and security regression tests for `oasis7-ci test-bundle` (`v1.4.0`):
//! `merge`, `delivery-layout`, `pack-delivery` (gzip/zstd/tar), `unpack-delivery`,
//! `filter-entries`, and `run-shard` (`R1` domain-neutral).

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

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
fn test_bundle_fast_runtime_deferred_alias_and_full_fast_exclusive_dedup_contracts() {
    let tmp = ScopedTempDir::new("ci01");
    let sha40 = "3333333333333333333333333333333333333333";

    // 1. pr-fast with ordinary_fast_targets: primary runtime lib honors deferred_cases["runtime-tests"]
    let fast_plan = format!(
        r#"{{
  "fast_plan_version": 1,
  "execution_profile": "pr-fast",
  "scope": "targeted",
  "source_sha": "{sha40}",
  "tested_sha": "{sha40}",
  "ordinary_artifact_partition_version": 2,
  "ordinary_artifact_delivery_version": 2,
  "ordinary_universal_sharding_version": 1,
  "ordinary_artifact_partitions": ["native-0", "native-1"],
  "ordinary_partitions": ["native-0", "native-1"],
  "formal_deferred_ordinary_cases": {{"runtime-tests": ["mod_a::deferred_heavy_bft"]}},
  "ordinary_fast_targets": [{{
    "package": "core_rt",
    "target_kind": "lib",
    "target_name": "core_rt",
    "case_prefixes": ["mod_a::"]
  }}]
}}"#
    );
    let fast_plan_p = tmp.path.join("fast_plan.json");
    fs::write(&fast_plan_p, &fast_plan).unwrap();

    let pol_json = r#"{
  "primary_runtime_target": {"package": "core_rt", "target": "core_rt", "target_kind": "lib", "variant": "required"},
  "splittable_packages": ["core_rt"],
  "partitions": ["native-0", "native-1"],
  "allow_empty_partitions": true,
  "exclusive_cases": {"core_rt": ["mod_a::deferred_heavy_bft", "mod_a::excl_bft_quorum"]}
}"#;
    let pol_p = tmp.path.join("policy.json");
    fs::write(&pol_p, pol_json).unwrap();

    let fast_cases = [
        "mod_a::fast_unit",
        "mod_a::deferred_heavy_bft",
        "mod_a::excl_bft_quorum",
    ];
    let fast_bundle = tmp.path.join("fast_bundle");
    let (fb_sha, fb_len) =
        write_exec_libtest_stub(&fast_bundle.join("bin/rt_fast"), &fast_cases, &[], "");
    let fb_lsha = python_array_sha(&fast_cases);
    let fb_bins = format!(
        r#"{{"required-fast-0-core_rt": {{"path": "bin/rt_fast", "sha256": "{fb_sha}", "bytes": {fb_len}, "package": "core_rt", "target": "core_rt", "target_kind": ["lib"], "variant": "required-fast-0", "test": true, "ordinary": true, "tests": ["mod_a::deferred_heavy_bft", "mod_a::excl_bft_quorum", "mod_a::fast_unit"], "ignored_tests": [], "test_list_sha256": "{fb_lsha}", "libraries": []}}}}"#
    );
    seed_component_bundle(
        &fast_bundle,
        "ordinary",
        &fast_plan,
        sha40,
        b"lib",
        &fb_bins,
        "[\"required-fast-0-core_rt\"]",
    );

    let fast_pol_p = tmp.path.join("fast_policy.json");
    fs::write(
        &fast_pol_p,
        pol_json.replace("[\"native-0\", \"native-1\"]", "[\"native-0\"]"),
    )
    .unwrap();
    let mut seen_fast = BTreeSet::new();
    for part in ["native-0"] {
        let out = Command::new(ci_bin())
            .args([
                "test-bundle",
                "filter-entries",
                "--bundle",
                fast_bundle.to_str().unwrap(),
                "--plan-file",
                fast_plan_p.to_str().unwrap(),
                "--policy-file",
                fast_pol_p.to_str().unwrap(),
                "--partition",
                part,
            ])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let arr = parse_json_strict(&String::from_utf8(out.stdout).unwrap()).unwrap();
        for item in arr.as_array().unwrap() {
            let obj = item.as_object().unwrap();
            let name = obj["name"].as_str().unwrap();
            assert_ne!(
                name, "mod_a::deferred_heavy_bft",
                "deferred runtime-tests case leaked into pr-fast"
            );
            seen_fast.insert(name.to_string());
            if obj["mode"].as_str() == Some("batch") {
                let args: Vec<&str> = obj["args"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter_map(|v| v.as_str())
                    .collect();
                assert!(args.contains(&"mod_a::deferred_heavy_bft"));
            }
        }
    }
    assert!(seen_fast.contains("mod_a::excl_bft_quorum"));

    // 2. periodic-full with both required and required-full-fast-0: exclusive cases run once on required
    let full_plan = format!(
        r#"{{
  "fast_plan_version": 1,
  "execution_profile": "periodic-full",
  "scope": "explicit-full",
  "source_sha": "{sha40}",
  "tested_sha": "{sha40}",
  "ordinary_artifact_partition_version": 2,
  "ordinary_artifact_delivery_version": 2,
  "ordinary_universal_sharding_version": 1,
  "ordinary_artifact_partitions": ["native-0", "native-1"],
  "ordinary_partitions": ["native-0", "native-1"],
  "full_fast_test_inventory_version": 1,
  "ordinary_full_fast_targets": [{{
    "package": "core_rt",
    "target_kind": "lib",
    "target_name": "core_rt",
    "case_prefixes": ["mod_a::"]
  }}]
}}"#
    );
    let full_plan_p = tmp.path.join("full_plan.json");
    fs::write(&full_plan_p, &full_plan).unwrap();

    let req_cases = ["mod_a::c1", "mod_a::c2", "mod_a::excl_bft_quorum"];
    let supp_cases = ["mod_a::c1", "mod_a::excl_bft_quorum", "mod_a::extra_full"];
    let full_bundle = tmp.path.join("full_bundle");
    let (r_sha, r_len) =
        write_exec_libtest_stub(&full_bundle.join("bin/rt_req"), &req_cases, &[], "");
    let (s_sha, s_len) =
        write_exec_libtest_stub(&full_bundle.join("bin/rt_supp"), &supp_cases, &[], "");
    let r_lsha = python_array_sha(&req_cases);
    let s_lsha = python_array_sha(&supp_cases);
    let full_bins = format!(
        r#"{{
  "runtime-tests": {{"path": "bin/rt_req", "sha256": "{r_sha}", "bytes": {r_len}, "package": "core_rt", "target": "core_rt", "target_kind": ["lib"], "variant": "required", "test": true, "ordinary": true, "tests": ["mod_a::c1", "mod_a::c2", "mod_a::excl_bft_quorum"], "ignored_tests": [], "test_list_sha256": "{r_lsha}", "libraries": []}},
  "required-full-fast-0-runtime-tests": {{"path": "bin/rt_supp", "sha256": "{s_sha}", "bytes": {s_len}, "package": "core_rt", "target": "core_rt", "target_kind": ["lib"], "variant": "required-full-fast-0", "test": true, "ordinary": true, "tests": ["mod_a::c1", "mod_a::excl_bft_quorum", "mod_a::extra_full"], "ignored_tests": [], "test_list_sha256": "{s_lsha}", "libraries": []}}
}}"#
    );
    seed_component_bundle(
        &full_bundle,
        "ordinary",
        &full_plan,
        sha40,
        b"lib",
        &full_bins,
        "[\"required-full-fast-0-runtime-tests\", \"runtime-tests\"]",
    );

    let mut excl_owners = Vec::new();
    for part in ["native-0", "native-1"] {
        let out = Command::new(ci_bin())
            .args([
                "test-bundle",
                "filter-entries",
                "--bundle",
                full_bundle.to_str().unwrap(),
                "--plan-file",
                full_plan_p.to_str().unwrap(),
                "--policy-file",
                pol_p.to_str().unwrap(),
                "--partition",
                part,
            ])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let arr = parse_json_strict(&String::from_utf8(out.stdout).unwrap()).unwrap();
        for item in arr.as_array().unwrap() {
            let obj = item.as_object().unwrap();
            if obj["mode"].as_str() == Some("exact")
                && obj["name"].as_str() == Some("mod_a::excl_bft_quorum")
            {
                excl_owners.push(obj["binary"].as_str().unwrap().to_string());
            }
        }
    }
    assert_eq!(excl_owners, vec!["runtime-tests".to_string()]);
}
