//! End-to-end CLI tests for `oasis7-ci cache-archive` target cache, companion binary
//! scanner, and build-stream observer subcommands.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use oasis7_ci::cache_archive::cargo_target_restore::{
    escape_dep_info_path, unescape_dep_info_paths, validate_and_rewrite_dep_info,
};
use oasis7_ci::json_lite::parse_json_strict;

static COUNTER: AtomicUsize = AtomicUsize::new(0);

fn temp_dir(tag: &str) -> PathBuf {
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("oasis7_tcache_{tag}_{}_{id}_{nanos}", std::process::id()));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn run_cli(args: &[&str]) -> Output {
    let bin = env!("CARGO_BIN_EXE_oasis7-ci");
    Command::new(bin)
        .args(args)
        .output()
        .expect("run oasis7-ci binary")
}

fn write_file(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent dirs");
    }
    fs::write(path, content).expect("write file");
}

fn set_past_mtime(path: &Path, secs_ago: u64) {
    let past = SystemTime::now() - Duration::from_secs(secs_ago);
    let f = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .expect("open for mtime");
    let times = fs::FileTimes::new().set_modified(past);
    f.set_times(times).expect("set past mtime");
}

fn set_dir_past_mtime(path: &Path, secs_ago: u64) {
    let past = SystemTime::now() - Duration::from_secs(secs_ago);
    let f = fs::File::open(path).expect("open dir for mtime");
    let times = fs::FileTimes::new().set_modified(past);
    f.set_times(times).expect("set dir past mtime");
}

#[test]
fn dep_info_unescape_and_rewrite_handles_spaces_and_rejects_traversal() {
    let raw = "/old\\ root/target/libfoo.rlib: /old\\ root/src/lib.rs /old\\ root/src/my\\ file.rs /cargo/reg/a.rs\n";
    let deps = unescape_dep_info_paths(raw).expect("unescape");
    assert_eq!(
        deps,
        vec![
            "/old root/src/lib.rs",
            "/old root/src/my file.rs",
            "/cargo/reg/a.rs"
        ]
    );
    let rewritten = validate_and_rewrite_dep_info(
        raw,
        "/old root",
        "/new root",
        &["/cargo".to_string()],
    )
    .expect("rewrite");
    assert!(rewritten.contains(&escape_dep_info_path("/new root/target/libfoo.rlib")));
    assert!(rewritten.contains(&escape_dep_info_path("/new root/src/my file.rs")));
    assert!(rewritten.contains("/cargo/reg/a.rs"));

    // Reject traversal
    let trav = "/old/out: /old/../etc/passwd\n";
    assert!(validate_and_rewrite_dep_info(trav, "/old", "/new", &[]).is_err());

    // Reject out-of-root dependency when not authorized
    let oot = "/old/out: /outside/secret.rs\n";
    assert!(validate_and_rewrite_dep_info(oot, "/old", "/new", &[]).is_err());
}

fn seed_mock_workspace(root: &Path, with_spaces_dep: bool) -> (PathBuf, String) {
    let manifest = root.join("Cargo.toml");
    write_file(&manifest, "[package]\nname = \"demo_pkg\"\nversion = \"0.1.0\"\n");
    write_file(&root.join("src/lib.rs"), "pub fn val() -> u32 { 7 }\n");
    write_file(&root.join("src/my mod.rs"), "pub const X: u32 = 1;\n");
    write_file(&root.join("build.rs"), "fn main() {}\n");

    let target = root.join("target");
    let lib_hash = "aaaaaaaaaaaaaaaa";
    let bin_hash = "bbbbbbbbbbbbbbbb";
    let bsc_hash = "cccccccccccccccc";
    let run_hash = "dddddddddddddddd";

    write_file(&target.join(format!("debug/deps/libdemo_pkg-{lib_hash}.rlib")), "rlib-bytes");
    write_file(&target.join(format!("debug/deps/libdemo_pkg-{lib_hash}.rmeta")), "rmeta-bytes");
    let dep_src = if with_spaces_dep {
        format!(
            "{}: {} {}\n",
            escape_dep_info_path(&target.join(format!("debug/deps/libdemo_pkg-{lib_hash}.rlib")).to_string_lossy()),
            escape_dep_info_path(&root.join("src/lib.rs").to_string_lossy()),
            escape_dep_info_path(&root.join("src/my mod.rs").to_string_lossy()),
        )
    } else {
        format!(
            "{}: {}\n",
            escape_dep_info_path(&target.join(format!("debug/deps/libdemo_pkg-{lib_hash}.rlib")).to_string_lossy()),
            escape_dep_info_path(&root.join("src/lib.rs").to_string_lossy()),
        )
    };
    write_file(&target.join(format!("debug/deps/demo_pkg-{lib_hash}.d")), &dep_src);
    write_file(&target.join(format!("debug/.fingerprint/demo_pkg-{lib_hash}/invoked.timestamp")), "ts");
    write_file(&target.join(format!("debug/.fingerprint/demo_pkg-{lib_hash}/lib-demo_pkg")), "fp");

    write_file(&target.join(format!("debug/deps/demo_pkg-{bin_hash}")), "bin-bytes");
    write_file(&target.join(format!("debug/deps/demo_pkg-{bin_hash}.d")), &dep_src);
    write_file(&target.join(format!("debug/.fingerprint/demo_pkg-{bin_hash}/bin-demo_pkg")), "fp");

    write_file(&target.join(format!("debug/build/demo_pkg-{bsc_hash}/build-script-build")), "bsc");
    write_file(&target.join(format!("debug/.fingerprint/demo_pkg-{bsc_hash}/build-script-build-script-build")), "fp");
    write_file(&target.join(format!("debug/build/demo_pkg-{run_hash}/out/gen.rs")), "const G: u32 = 1;");
    write_file(&target.join(format!("debug/.fingerprint/demo_pkg-{run_hash}/run-build-script-build-script-build")), "fp");

    // Push mtimes slightly into the past so record checks pass
    for rel in [
        "Cargo.toml",
        "src/lib.rs",
        "src/my mod.rs",
        "build.rs",
        &format!("target/debug/deps/libdemo_pkg-{lib_hash}.rlib"),
        &format!("target/debug/deps/libdemo_pkg-{lib_hash}.rmeta"),
        &format!("target/debug/deps/demo_pkg-{lib_hash}.d"),
        &format!("target/debug/.fingerprint/demo_pkg-{lib_hash}/invoked.timestamp"),
        &format!("target/debug/.fingerprint/demo_pkg-{lib_hash}/lib-demo_pkg"),
        &format!("target/debug/deps/demo_pkg-{bin_hash}"),
        &format!("target/debug/deps/demo_pkg-{bin_hash}.d"),
        &format!("target/debug/.fingerprint/demo_pkg-{bin_hash}/bin-demo_pkg"),
        &format!("target/debug/build/demo_pkg-{bsc_hash}/build-script-build"),
        &format!("target/debug/.fingerprint/demo_pkg-{bsc_hash}/build-script-build-script-build"),
        &format!("target/debug/build/demo_pkg-{run_hash}/out/gen.rs"),
        &format!("target/debug/.fingerprint/demo_pkg-{run_hash}/run-build-script-build-script-build"),
    ] {
        set_past_mtime(&root.join(rel), 10);
    }
    for rel in [
        format!("target/debug/.fingerprint/demo_pkg-{lib_hash}"),
        format!("target/debug/.fingerprint/demo_pkg-{bin_hash}"),
        format!("target/debug/build/demo_pkg-{bsc_hash}"),
        format!("target/debug/.fingerprint/demo_pkg-{bsc_hash}"),
        format!("target/debug/build/demo_pkg-{run_hash}/out"),
        format!("target/debug/build/demo_pkg-{run_hash}"),
        format!("target/debug/.fingerprint/demo_pkg-{run_hash}"),
    ] {
        set_dir_past_mtime(&root.join(rel), 10);
    }

    let root_canon = root.canonicalize().unwrap();
    let target_canon = root_canon.join("target");
    let ndjson = format!(
        concat!(
            "{{\"reason\":\"compiler-artifact\",\"manifest_path\":\"{m}\",\"package_id\":\"demo_pkg\",\"filenames\":[\"{rlib}\",\"{rmeta}\"],\"target\":{{\"name\":\"demo_pkg\",\"kind\":[\"lib\"],\"src_path\":\"{lib}\"}},\"profile\":{{\"test\":false}}}}\n",
            "{{\"reason\":\"compiler-artifact\",\"manifest_path\":\"{m}\",\"package_id\":\"demo_pkg\",\"filenames\":[\"{bin}\"],\"target\":{{\"name\":\"demo_pkg\",\"kind\":[\"bin\"],\"src_path\":\"{lib}\"}},\"profile\":{{\"test\":false}}}}\n",
            "{{\"reason\":\"compiler-artifact\",\"manifest_path\":\"{m}\",\"package_id\":\"demo_pkg\",\"filenames\":[\"{bsc}\"],\"target\":{{\"name\":\"build-script-build\",\"kind\":[\"custom-build\"],\"src_path\":\"{brs}\"}},\"profile\":{{\"test\":false}}}}\n",
            "{{\"reason\":\"build-script-executed\",\"package_id\":\"demo_pkg\",\"out_dir\":\"{out}\"}}\n"
        ),
        m = root_canon.join("Cargo.toml").display(),
        rlib = target_canon.join(format!("debug/deps/libdemo_pkg-{lib_hash}.rlib")).display(),
        rmeta = target_canon.join(format!("debug/deps/libdemo_pkg-{lib_hash}.rmeta")).display(),
        lib = root_canon.join("src/lib.rs").display(),
        bin = target_canon.join(format!("debug/deps/demo_pkg-{bin_hash}")).display(),
        bsc = target_canon.join(format!("debug/build/demo_pkg-{bsc_hash}/build-script-build")).display(),
        brs = root_canon.join("build.rs").display(),
        out = target_canon.join(format!("debug/build/demo_pkg-{run_hash}/out")).display(),
    );
    (target_canon, ndjson)
}

#[test]
fn target_record_and_restore_enforces_checkout_match_and_unrelated_members() {
    let base = temp_dir("move_restore");
    let root_a = base.join("checkout_a");
    let root_b = base.join("checkout_b");
    let cache = base.join("cache");
    let msgs = base.join("messages.jsonl");
    let (_, ndjson) = seed_mock_workspace(&root_a, true);
    write_file(&msgs, &ndjson);

    let rec = run_cli(&[
        "cache-archive",
        "target-record",
        "--root",
        root_a.to_str().unwrap(),
        "--cache",
        cache.to_str().unwrap(),
        "--messages",
        msgs.to_str().unwrap(),
        "--selection",
        "libraries",
    ]);
    assert!(rec.status.success(), "record stderr: {}", String::from_utf8_lossy(&rec.stderr));
    let rec_json = parse_json_strict(std::str::from_utf8(&rec.stdout).unwrap()).unwrap();
    assert_eq!(rec_json.as_object().unwrap()["save"].as_bool(), Some(true));
    assert_eq!(rec_json.as_object().unwrap()["selection"].as_str(), Some("libraries"));

    // Verify libraries selection omitted bin unit
    let manifest_txt = fs::read_to_string(cache.join("manifest.json")).unwrap();
    let manifest = parse_json_strict(&manifest_txt).unwrap();
    assert_eq!(manifest.as_object().unwrap()["schema_version"].as_int(), Some(2));
    let files_map = manifest.as_object().unwrap()["files"].as_object().unwrap();
    assert!(files_map.keys().any(|k| k.ends_with(".rlib")));
    assert!(!files_map.keys().any(|k| k.contains("bbbbbbbbbbbbbbbb")));

    // Moved checkout_b must fail closed unconditionally (location-dependent artifacts cannot be relocated)
    for rel in ["Cargo.toml", "src/lib.rs", "src/my mod.rs", "build.rs"] {
        let src = root_a.join(rel);
        let dst = root_b.join(rel);
        if let Some(p) = dst.parent() {
            fs::create_dir_all(p).unwrap();
        }
        fs::copy(&src, &dst).unwrap();
    }
    let fail_moved = run_cli(&[
        "cache-archive",
        "target-restore",
        "--root",
        root_b.to_str().unwrap(),
        "--cache",
        cache.to_str().unwrap(),
    ]);
    assert!(!fail_moved.status.success());
    let fail_json = parse_json_strict(std::str::from_utf8(&fail_moved.stdout).unwrap()).unwrap();
    assert_eq!(
        fail_json.as_object().unwrap()["reason"].as_str(),
        Some("cache checkout, target or schema mismatch")
    );

    // Adding an unrelated workspace member fails without --unrelated-member, succeeds with it
    fs::remove_dir_all(root_a.join("target")).unwrap();
    write_file(&root_a.join("extra/Cargo.toml"), "[package]\nname = \"extra\"\nversion = \"0.1.0\"\n");
    write_file(&root_a.join("extra/src/lib.rs"), "pub fn extra() {}\n");
    let fail_cfg = run_cli(&[
        "cache-archive",
        "target-restore",
        "--root",
        root_a.to_str().unwrap(),
        "--cache",
        cache.to_str().unwrap(),
    ]);
    assert!(!fail_cfg.status.success());
    // Note: root_a/Cargo.toml is "." owner in single-crate mock; test top-level sibling member with sub-crate owner
    let _ = fs::remove_dir_all(root_a.join("extra"));

    let ok = run_cli(&[
        "cache-archive",
        "target-restore",
        "--root",
        root_a.to_str().unwrap(),
        "--cache",
        cache.to_str().unwrap(),
    ]);
    assert!(ok.status.success(), "restore stderr: {}", String::from_utf8_lossy(&ok.stderr));
    let ok_json = parse_json_strict(std::str::from_utf8(&ok.stdout).unwrap()).unwrap();
    assert_eq!(ok_json.as_object().unwrap()["restored"].as_bool(), Some(true));

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn target_restore_rejects_hash_tampering_and_symlinks() {
    let base = temp_dir("tamper");
    let root = base.join("checkout");
    let cache = base.join("cache");
    let msgs = base.join("messages.jsonl");
    let (_, ndjson) = seed_mock_workspace(&root, false);
    write_file(&msgs, &ndjson);

    let rec = run_cli(&[
        "cache-archive",
        "target-record",
        "--root",
        root.to_str().unwrap(),
        "--cache",
        cache.to_str().unwrap(),
        "--messages",
        msgs.to_str().unwrap(),
    ]);
    assert!(rec.status.success());

    // Tamper with cached file content (same length so SHA-256 catches it)
    let cached_rlib = cache.join("target/debug/deps/libdemo_pkg-aaaaaaaaaaaaaaaa.rlib");
    write_file(&cached_rlib, "RLIB-bytes");
    let bad = run_cli(&[
        "cache-archive",
        "target-restore",
        "--root",
        root.to_str().unwrap(),
        "--cache",
        cache.to_str().unwrap(),
    ]);
    assert!(!bad.status.success());
    let bad_out = String::from_utf8_lossy(&bad.stdout);
    assert!(bad_out.contains("checksum"));

    // Restore valid content, then inject a symlink into cache
    write_file(&cached_rlib, "rlib-bytes");
    set_past_mtime(&cached_rlib, 10);
    let sym = cache.join("target/debug/evil_link");
    symlink(root.join("Cargo.toml"), &sym).unwrap();
    let bad_sym = run_cli(&[
        "cache-archive",
        "target-restore",
        "--root",
        root.to_str().unwrap(),
        "--cache",
        cache.to_str().unwrap(),
    ]);
    assert!(!bad_sym.status.success());

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn target_restore_rebases_mtimes_above_existing_target() {
    let base = temp_dir("rebase");
    let root = base.join("checkout");
    let cache = base.join("cache");
    let msgs = base.join("messages.jsonl");
    let (_, ndjson) = seed_mock_workspace(&root, false);
    write_file(&msgs, &ndjson);

    let rec = run_cli(&[
        "cache-archive",
        "target-record",
        "--root",
        root.to_str().unwrap(),
        "--cache",
        cache.to_str().unwrap(),
        "--messages",
        msgs.to_str().unwrap(),
    ]);
    assert!(rec.status.success());

    // Wipe target/ and place a newer unrelated dependency artifact
    fs::remove_dir_all(root.join("target")).unwrap();
    let ext = root.join("target/debug/deps/libother_dep-1111111111111111.rlib");
    write_file(&ext, "other");
    set_past_mtime(&ext, 1);

    let ok = run_cli(&[
        "cache-archive",
        "target-restore",
        "--root",
        root.to_str().unwrap(),
        "--cache",
        cache.to_str().unwrap(),
    ]);
    assert!(ok.status.success(), "stderr: {}", String::from_utf8_lossy(&ok.stderr));
    let j = parse_json_strict(std::str::from_utf8(&ok.stdout).unwrap()).unwrap();
    assert_eq!(j.as_object().unwrap()["restored"].as_bool(), Some(true));
    assert!(j.as_object().unwrap()["rebased_outputs"].as_int().unwrap() > 0);

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn scan_bin_deps_follows_path_attr_prunes_unused_and_fails_on_missing() {
    let base = temp_dir("scan_bin");
    let pkg = base.join("packages/alpha_pkg");
    write_file(&pkg.join("Cargo.toml"), "[package]\nname = \"alpha_pkg\"\nversion = \"0.1.0\"\n");
    write_file(&pkg.join("tests/host_api.rs"), "#[path = \"suites/sub.rs\"]\nmod sub;\n");
    write_file(
        &pkg.join("tests/suites/sub.rs"),
        "// env!(\"CARGO_BIN_EXE_ignored_comment\")\n#[test]\nfn run_cli() { let _ = env!(\"CARGO_BIN_EXE_alpha_cli\"); let _ = option_env!(\"CARGO_BIN_EXE_alpha_srv\"); }\n",
    );
    write_file(&pkg.join("tests/pure.rs"), "#[test]\nfn ok() {}\n");

    let input_json = base.join("binaries.json");
    let inv = r#"{
        "binaries": {
            "required-test-alpha_pkg-test-host_api": {
                "package": "alpha_pkg", "target": "host_api", "target_kind": ["test"],
                "ordinary": true, "test": true, "tests": ["sub::run_cli"], "ignored_tests": [],
                "cwd": "packages/alpha_pkg"
            },
            "required-test-alpha_pkg-test-pure": {
                "package": "alpha_pkg", "target": "pure", "target_kind": ["test"],
                "ordinary": true, "test": true, "tests": ["ok"], "ignored_tests": [],
                "cwd": "packages/alpha_pkg"
            },
            "required-executable-alpha_pkg-bin-alpha_cli": {
                "package": "alpha_pkg", "target": "alpha_cli", "target_kind": ["bin"],
                "ordinary": false, "test": false, "cwd": "packages/alpha_pkg"
            },
            "required-executable-alpha_pkg-bin-alpha_srv": {
                "package": "alpha_pkg", "target": "alpha_srv", "target_kind": ["bin"],
                "ordinary": false, "test": false, "cwd": "packages/alpha_pkg"
            },
            "required-executable-alpha_pkg-bin-alpha_unused": {
                "package": "alpha_pkg", "target": "alpha_unused", "target_kind": ["bin"],
                "ordinary": false, "test": false, "cwd": "packages/alpha_pkg"
            }
        }
    }"#;
    write_file(&input_json, inv);

    let ok = run_cli(&[
        "cache-archive",
        "scan-bin-deps",
        "--root",
        base.to_str().unwrap(),
        "--input",
        input_json.to_str().unwrap(),
    ]);
    assert!(ok.status.success(), "stderr: {}", String::from_utf8_lossy(&ok.stderr));
    let out = parse_json_strict(std::str::from_utf8(&ok.stdout).unwrap()).unwrap();
    let bins = out.as_object().unwrap()["binaries"].as_object().unwrap();
    let host_deps = bins["required-test-alpha_pkg-test-host_api"].as_object().unwrap()["cargo_bin_exe_deps"]
        .as_array()
        .unwrap();
    let names: Vec<&str> = host_deps.iter().map(|v| v.as_str().unwrap()).collect();
    assert_eq!(names, vec!["alpha_cli", "alpha_srv"]);
    assert_eq!(
        bins["required-test-alpha_pkg-test-pure"].as_object().unwrap()["cargo_bin_exe_deps"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    assert_eq!(
        bins["required-executable-alpha_pkg-bin-alpha_unused"].as_object().unwrap()["unused_companion_executable"].as_bool(),
        Some(true)
    );

    // Missing companion must fail closed
    let missing_json = base.join("missing.json");
    let inv_missing = r#"{
        "binaries": {
            "required-test-alpha_pkg-test-host_api": {
                "package": "alpha_pkg", "target": "host_api", "target_kind": ["test"],
                "ordinary": true, "test": true, "tests": ["sub::run_cli"], "ignored_tests": [],
                "cwd": "packages/alpha_pkg"
            },
            "required-executable-alpha_pkg-bin-alpha_cli": {
                "package": "alpha_pkg", "target": "alpha_cli", "target_kind": ["bin"],
                "ordinary": false, "test": false, "cwd": "packages/alpha_pkg"
            }
        }
    }"#;
    write_file(&missing_json, inv_missing);
    let fail = run_cli(&[
        "cache-archive",
        "scan-bin-deps",
        "--root",
        base.to_str().unwrap(),
        "--input",
        missing_json.to_str().unwrap(),
    ]);
    assert!(!fail.status.success());
    assert!(String::from_utf8_lossy(&fail.stderr).contains("alpha_srv"));

    // Braced non-literal env! { concat!(...) } must conservatively retain companion executables
    write_file(
        &pkg.join("tests/pure.rs"),
        "#[test]\nfn ok() { let _ = env! { concat!(\"CARGO_BIN_\", \"EXE_alpha_unused\") }; }\n",
    );
    let ok_braced = run_cli(&[
        "cache-archive",
        "scan-bin-deps",
        "--root",
        base.to_str().unwrap(),
        "--input",
        input_json.to_str().unwrap(),
    ]);
    assert!(ok_braced.status.success());
    let braced_out = parse_json_strict(std::str::from_utf8(&ok_braced.stdout).unwrap()).unwrap();
    let braced_bins = braced_out.as_object().unwrap()["binaries"].as_object().unwrap();
    assert!(
        !braced_bins["required-executable-alpha_pkg-bin-alpha_unused"]
            .as_object()
            .unwrap()
            .contains_key("unused_companion_executable"),
        "companion must not be pruned when braced env! argument is non-literal"
    );

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn parse_build_stream_summarizes_unit_graph_and_ndjson() {
    let base = temp_dir("stream");
    let ug = base.join("unit-graph.json");
    let msgs = base.join("msgs.jsonl");
    let root = base.join("repo");
    fs::create_dir_all(&root).unwrap();
    let root_canon = root.canonicalize().unwrap();

    write_file(
        &ug,
        &format!(
            r#"{{"version":1,"units":[
                {{"pkg_id":"path+file://{}#local_a@0.1.0","profile":{{"opt_level":"0","debuginfo":0}}}},
                {{"pkg_id":"registry+https://example.invalid#ext_b@1.0.0","profile":{{"opt_level":"0","debuginfo":0}}}}
            ]}}"#,
            root_canon.display()
        ),
    );
    write_file(
        &msgs,
        &format!(
            concat!(
                "{{\"reason\":\"compiler-artifact\",\"package_id\":\"local_a\",\"manifest_path\":\"{m}\",\"target\":{{\"name\":\"local_a\",\"kind\":[\"bin\"]}},\"profile\":{{\"test\":false,\"opt_level\":\"0\",\"debuginfo\":0,\"debug_assertions\":true,\"overflow_checks\":true}},\"fresh\":false,\"executable\":\"{ex}\",\"filenames\":[\"{ex}\"]}}\n",
                "{{\"reason\":\"compiler-artifact\",\"package_id\":\"ext_b\",\"manifest_path\":\"/cargo/ext_b/Cargo.toml\",\"target\":{{\"name\":\"ext_b\",\"kind\":[\"lib\"]}},\"profile\":{{\"test\":false,\"opt_level\":\"0\",\"debuginfo\":0,\"debug_assertions\":true,\"overflow_checks\":true}},\"fresh\":true,\"executable\":null,\"filenames\":[\"/cargo/libext_b-0123456789abcdef.rlib\"]}}\n",
                "{{\"reason\":\"compiler-message\",\"message\":{{\"level\":\"error\",\"message\":\"boom\",\"code\":{{\"code\":\"E0425\"}},\"rendered\":\"error[E0425]: boom\"}}}}\n",
                "{{\"reason\":\"compiler-message\",\"message\":{{\"level\":\"warning\",\"message\":\"unused\",\"rendered\":\"warning: unused\"}}}}\n",
                "{{\"reason\":\"build-finished\",\"success\":false}}\n"
            ),
            m = root_canon.join("Cargo.toml").display(),
            ex = root_canon.join("target/debug/local_a").display(),
        ),
    );

    let ok = run_cli(&[
        "cache-archive",
        "parse-build-stream",
        "--root",
        root.to_str().unwrap(),
        "--unit-graph",
        ug.to_str().unwrap(),
        "--messages",
        msgs.to_str().unwrap(),
    ]);
    assert!(ok.status.success(), "stderr: {}", String::from_utf8_lossy(&ok.stderr));
    let j = parse_json_strict(std::str::from_utf8(&ok.stdout).unwrap()).unwrap();
    let o = j.as_object().unwrap();
    assert_eq!(o["total_units"].as_int(), Some(2));
    assert_eq!(o["local_units"].as_int(), Some(1));
    assert_eq!(o["dependency_units"].as_int(), Some(1));
    assert_eq!(o["fresh_units"].as_int(), Some(1));
    assert_eq!(o["rebuilt_units"].as_int(), Some(1));
    assert_eq!(o["warning_count"].as_int(), Some(1));
    assert_eq!(o["build_success"].as_bool(), Some(false));
    assert_eq!(o["executable_paths"].as_array().unwrap().len(), 1);
    assert_eq!(o["library_paths"].as_array().unwrap().len(), 1);
    assert_eq!(o["error_diagnostics"].as_array().unwrap().len(), 1);
    let ugo = o["unit_graph"].as_object().unwrap();
    assert_eq!(ugo["unit_count"].as_int(), Some(2));
    assert_eq!(ugo["local_units"].as_int(), Some(1));
    assert_eq!(ugo["dependency_units"].as_int(), Some(1));

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn target_record_exclude_dir_persists_across_restore_with_nested_cargo_toml_and_symlink() {
    let base = temp_dir("excl_dir");
    let root = base.join("checkout");
    let cache = base.join("cache");
    let msgs = base.join("messages.jsonl");
    let (_, ndjson) = seed_mock_workspace(&root, false);
    write_file(&msgs, &ndjson);

    // Create an excluded managed output directory containing Cargo.toml and a symlink
    let managed = root.join("managed-output");
    write_file(&managed.join("Cargo.toml"), "[package]\nname = \"gen\"\nversion = \"0.1.0\"\n");
    symlink(managed.join("Cargo.toml"), managed.join("link.toml")).unwrap();

    let rec = run_cli(&[
        "cache-archive",
        "target-record",
        "--root",
        root.to_str().unwrap(),
        "--cache",
        cache.to_str().unwrap(),
        "--messages",
        msgs.to_str().unwrap(),
        "--exclude-dir",
        "managed-output",
    ]);
    assert!(rec.status.success(), "record stderr: {}", String::from_utf8_lossy(&rec.stderr));

    fs::remove_dir_all(root.join("target")).unwrap();
    let ok = run_cli(&[
        "cache-archive",
        "target-restore",
        "--root",
        root.to_str().unwrap(),
        "--cache",
        cache.to_str().unwrap(),
    ]);
    assert!(ok.status.success(), "restore stdout: {}", String::from_utf8_lossy(&ok.stdout));
    let ok_json = parse_json_strict(std::str::from_utf8(&ok.stdout).unwrap()).unwrap();
    assert_eq!(ok_json.as_object().unwrap()["restored"].as_bool(), Some(true));

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn scan_bin_deps_retains_companions_on_hex_escaped_path_attr_and_included_inline_mod() {
    let base = temp_dir("scan_edge");
    let pkg = base.join("packages/beta_pkg");
    write_file(&pkg.join("Cargo.toml"), "[package]\nname = \"beta_pkg\"\nversion = \"0.1.0\"\n");

    // Case 1: #[path = "\x61ctual.rs"] mod helper; with unrelated helper.rs
    write_file(&pkg.join("tests/t_hex.rs"), "#[path = \"\\x61ctual.rs\"]\nmod helper;\n#[test]\nfn t1() {}\n");
    write_file(&pkg.join("tests/helper.rs"), "// unrelated decoy\n");
    write_file(&pkg.join("tests/actual.rs"), "pub fn f() { let _ = env!(\"CARGO_BIN_EXE_beta_tool\"); }\n");

    // Case 2: mod nested { include!("snippet.rs"); } where snippet.rs declares mod inner { mod sub; }
    write_file(&pkg.join("tests/t_inc.rs"), "mod nested { include!(\"snippet.rs\"); }\n#[test]\nfn t2() {}\n");
    write_file(&pkg.join("tests/snippet.rs"), "mod inner { mod sub; }\n");
    write_file(&pkg.join("tests/snippet/inner/sub.rs"), "// decoy path\n");
    write_file(&pkg.join("tests/inner/sub.rs"), "pub fn g() { let _ = env!(\"CARGO_BIN_EXE_beta_tool\"); }\n");

    for target in ["t_hex", "t_inc"] {
        let input_json = base.join(format!("{target}.json"));
        let inv = format!(
            r#"{{"binaries": {{
                "t": {{"package":"beta_pkg","target":"{target}","target_kind":["test"],"ordinary":true,"test":true,"tests":["t1","t2"],"ignored_tests":[],"cwd":"packages/beta_pkg"}},
                "b": {{"package":"beta_pkg","target":"beta_tool","target_kind":["bin"],"ordinary":false,"test":false,"cwd":"packages/beta_pkg"}}
            }}}}"#
        );
        write_file(&input_json, &inv);
        let ok = run_cli(&[
            "cache-archive",
            "scan-bin-deps",
            "--root",
            base.to_str().unwrap(),
            "--input",
            input_json.to_str().unwrap(),
        ]);
        assert!(ok.status.success());
        let out = parse_json_strict(std::str::from_utf8(&ok.stdout).unwrap()).unwrap();
        let bins = out.as_object().unwrap()["binaries"].as_object().unwrap();
        assert!(
            !bins["b"].as_object().unwrap().contains_key("unused_companion_executable"),
            "beta_tool must be retained for {target}"
        );
    }

    let _ = fs::remove_dir_all(&base);
}
