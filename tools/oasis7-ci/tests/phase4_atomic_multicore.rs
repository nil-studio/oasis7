//! Phase 4 (`#10249`) regression contracts for `oasis7-ci`:
//! - Fast `-O0` `Sha256` NIST FIPS 180-4 vectors & `std::thread::scope` `parallel_map_try`
//! - `cache-archive target-stage` canonical manifest checks & sibling temp-dir atomic swap
//! - `cache-archive target-record` sibling temp-dir atomic preservation on failure
//! - `cache-archive target-restore` full atomic rollback on mid-copy & post-copy `mtime` failure
//! - `cache-archive unpack` dirty extraction cleanup on corrupt/truncated stream
//! - `render-workflows` atomic temp-file swap without half-written outputs
//! - `test-bundle pack-delivery --jobs 4` multi-core concurrent role packing & all-or-nothing cleanup

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write as _;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use oasis7_ci::cache_archive::cargo_target_restore::{
    escape_dep_info_path, restore_with_input_toucher,
};
use oasis7_ci::cache_archive_tar::{build_ustar_reg_header, write_tar_padding};
use oasis7_ci::cargo_target_fs::{
    file_sha256_hex, metadata_mtime_ns, move_path_preserve, parallel_map_try, path_to_posix,
    set_mtime_ns,
};
use oasis7_ci::json_lite::{JsonValue, parse_json_strict};
use oasis7_ci::sha256::{Sha256, digest_to_hex, sha256_hex};

static P4_SEQ: AtomicUsize = AtomicUsize::new(1);

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        let seq = P4_SEQ.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or(Duration::ZERO)
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "o7ci_p4_{tag}_{}_{seq}_{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn ci_bin() -> &'static str {
    env!("CARGO_BIN_EXE_oasis7-ci")
}

fn run_cli(args: &[&str]) -> Output {
    Command::new(ci_bin())
        .args(args)
        .output()
        .expect("execute oasis7-ci")
}

fn write_text(path: &Path, content: &str) {
    if let Some(p) = path.parent() {
        fs::create_dir_all(p).unwrap();
    }
    fs::write(path, content.as_bytes()).unwrap();
}

fn set_past_secs(path: &Path, secs_ago: u64) -> i64 {
    let ts = SystemTime::now() - Duration::from_secs(secs_ago);
    let ns = i64::try_from(ts.duration_since(UNIX_EPOCH).unwrap().as_nanos()).unwrap();
    set_mtime_ns(path, ns).unwrap();
    metadata_mtime_ns(&fs::symlink_metadata(path).unwrap())
}

fn set_dir_past_secs(path: &Path, secs_ago: u64) {
    let ts = SystemTime::now() - Duration::from_secs(secs_ago);
    let f = fs::File::open(path).unwrap();
    f.set_times(fs::FileTimes::new().set_modified(ts)).unwrap();
}

#[test]
fn sha256_nist_vectors_and_parallel_map_try_ordering_and_error_abort() {
    assert_eq!(
        sha256_hex(b""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        sha256_hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(
        sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
        "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
    );
    // 1,000,000 'a's streamed across misaligned chunk sizes
    let mut hasher = Sha256::new();
    let chunk_a = [b'a'; 1000];
    for i in 0..1000 {
        let split = (i * 17) % 1000;
        hasher.update(&chunk_a[..split]);
        hasher.update(&chunk_a[split..]);
    }
    assert_eq!(
        digest_to_hex(&hasher.finalize()),
        "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
    );

    let items: Vec<usize> = (0..32).collect();
    let squares = parallel_map_try(&items, Some(4), |&x| Ok(x * x)).expect("parallel_map_try ok");
    let expected: Vec<usize> = (0..32).map(|x| x * x).collect();
    assert_eq!(squares, expected);

    let err = parallel_map_try(&items, Some(4), |&x| {
        if x == 13 {
            Err("boom-13".to_string())
        } else {
            Ok(x)
        }
    })
    .unwrap_err();
    assert_eq!(err, "boom-13");
}

#[test]
fn target_stage_canonical_manifests_and_atomic_sibling_preserve() {
    let tmp = TempDirGuard::new("tstage");
    let root = tmp.path.join("ws");
    fs::create_dir_all(&root).unwrap();
    let root = root.canonicalize().unwrap();
    let cache = tmp.path.join("staged_cache");

    write_text(
        &root.join("Cargo.toml"),
        "[package]\nname = \"alpha_pkg\"\nversion = \"0.1.0\"\n",
    );
    write_text(&root.join("src/lib.rs"), "pub fn f() -> u32 { 42 }\n");
    write_text(
        &root.join("sub_wasm/Cargo.toml"),
        "[package]\nname = \"sub_wasm\"\nversion = \"0.1.0\"\n",
    );
    // Generated nested target directory born after input snapshot
    write_text(&root.join("sub_wasm/target/release/mod.wasm"), "wasm-bytes");

    let target = root.join("target");
    let uh = "1122334455667788";
    write_text(
        &target.join(format!("debug/deps/libalpha_pkg-{uh}.rlib")),
        "rlib-payload",
    );
    write_text(
        &target.join(format!("debug/deps/libalpha_pkg-{uh}.rmeta")),
        "rmeta-payload",
    );
    write_text(
        &target.join(format!("debug/.fingerprint/alpha_pkg-{uh}/lib-alpha_pkg")),
        "fp",
    );
    write_text(
        &target.join(format!(
            "debug/.fingerprint/alpha_pkg-{uh}/invoked.timestamp"
        )),
        "ts",
    );

    let mut inputs_json = Vec::new();
    for rel in ["Cargo.toml", "src/lib.rs", "sub_wasm/Cargo.toml"] {
        let p = root.join(rel);
        let ns = set_past_secs(&p, 30);
        let m = fs::symlink_metadata(&p).unwrap();
        let mode = m.permissions().mode() & 0o777;
        let sha = file_sha256_hex(&p).unwrap();
        inputs_json.push(format!(
            "\"{rel}\":{{\"bytes\":{},\"mode\":{mode},\"mtime_ns\":{ns},\"sha256\":\"{sha}\"}}",
            m.len()
        ));
    }
    for rel in [
        format!("debug/deps/libalpha_pkg-{uh}.rlib"),
        format!("debug/deps/libalpha_pkg-{uh}.rmeta"),
        format!("debug/.fingerprint/alpha_pkg-{uh}/lib-alpha_pkg"),
        format!("debug/.fingerprint/alpha_pkg-{uh}/invoked.timestamp"),
    ] {
        set_past_secs(&target.join(rel), 20);
    }
    set_dir_past_secs(
        &target.join(format!("debug/.fingerprint/alpha_pkg-{uh}")),
        20,
    );

    let state_path = tmp.path.join("state.json");
    let root_posix = path_to_posix(&root);
    let target_posix = path_to_posix(&target);
    let state_doc = format!(
        r#"{{
  "schema_version": 2,
  "checkout": "{root_posix}",
  "target": "{target_posix}",
  "selection": "libraries",
  "complete": true,
  "inputs": {{{}}},
  "generated_cargo_targets": {{"sub_wasm/Cargo.toml": "sub_wasm/target"}},
  "packages": {{"pkg#0.1.0": "alpha_pkg"}},
  "input_owners": {{"Cargo.toml": []}},
  "files": [
    "debug/deps/libalpha_pkg-{uh}.rlib",
    "debug/deps/libalpha_pkg-{uh}.rmeta"
  ],
  "directories": [
    "debug/.fingerprint/alpha_pkg-{uh}"
  ]
}}"#,
        inputs_json.join(",")
    );
    write_text(&state_path, &state_doc);

    // 1. Measure-only succeeds without writing cache
    let m_out = run_cli(&[
        "cache-archive",
        "target-stage",
        "--state",
        state_path.to_str().unwrap(),
        "--cache",
        cache.to_str().unwrap(),
        "--canonical-manifest",
        "sub_wasm/Cargo.toml",
        "--measure-only",
    ]);
    assert!(
        m_out.status.success(),
        "{}",
        String::from_utf8_lossy(&m_out.stderr)
    );
    let m_rep = parse_json_strict(std::str::from_utf8(&m_out.stdout).unwrap()).unwrap();
    assert_eq!(m_rep.as_object().unwrap()["save"].as_bool(), Some(false));
    assert_eq!(m_rep.as_object().unwrap()["eligible"].as_bool(), Some(true));
    assert!(!cache.exists());

    // 2. Full stage succeeds and atomically populates cache
    let s_out = run_cli(&[
        "cache-archive",
        "target-stage",
        "--state",
        state_path.to_str().unwrap(),
        "--cache",
        cache.to_str().unwrap(),
        "--canonical-manifest",
        "sub_wasm/Cargo.toml",
    ]);
    assert!(
        s_out.status.success(),
        "{}",
        String::from_utf8_lossy(&s_out.stderr)
    );
    let s_rep = parse_json_strict(std::str::from_utf8(&s_out.stdout).unwrap()).unwrap();
    assert_eq!(s_rep.as_object().unwrap()["save"].as_bool(), Some(true));
    let saved_manifest = fs::read_to_string(cache.join("manifest.json")).unwrap();
    assert!(
        cache
            .join(format!("target/debug/deps/libalpha_pkg-{uh}.rlib"))
            .is_file()
    );

    // 2b. Restore from staged cache with sub_wasm/target STILL present AND read-only cache parent (0o555):
    // must exclude sub_wasm/target (changed_inputs == 0) and place backups on writable target side!
    let ro_parent = tmp.path.join("ro_cache_holder");
    fs::create_dir_all(&ro_parent).unwrap();
    let ro_cache = ro_parent.join("cache_copy");
    move_path_preserve(&cache, &ro_cache).unwrap();
    // Copy ro_cache back to cache too for later checks, then lock ro_parent as 0o555
    fs::create_dir_all(cache.join("target")).unwrap();
    let _ = fs::remove_dir_all(&cache);
    let cp_status = Command::new("cp").args(["-a", ro_cache.to_str().unwrap(), cache.to_str().unwrap()]).status().unwrap();
    assert!(cp_status.success());
    fs::set_permissions(&ro_parent, fs::Permissions::from_mode(0o555)).unwrap();

    let rest_out = run_cli(&[
        "cache-archive",
        "target-restore",
        "--root",
        root.to_str().unwrap(),
        "--cache",
        ro_cache.to_str().unwrap(),
    ]);
    fs::set_permissions(&ro_parent, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(
        rest_out.status.success(),
        "restore from 0555 parent failed: {} {}",
        String::from_utf8_lossy(&rest_out.stdout),
        String::from_utf8_lossy(&rest_out.stderr)
    );
    let rest_rep = parse_json_strict(std::str::from_utf8(&rest_out.stdout).unwrap()).unwrap();
    assert_eq!(rest_rep.as_object().unwrap()["restored"].as_bool(), Some(true));
    assert_eq!(
        rest_rep.as_object().unwrap()["changed_inputs"].as_int(),
        Some(0),
        "generated_cargo_targets must remain excluded on restore: {}",
        String::from_utf8_lossy(&rest_out.stdout)
    );
    // Reset input mtimes back to 30s ago so step 3 tests staged manifest preservation cleanly
    for rel in ["Cargo.toml", "src/lib.rs", "sub_wasm/Cargo.toml"] {
        set_past_secs(&root.join(rel), 30);
    }

    // 3. Failing stage (omitting --canonical-manifest or mutating source input) MUST preserve existing cache!
    let fail_unauth = run_cli(&[
        "cache-archive",
        "target-stage",
        "--state",
        state_path.to_str().unwrap(),
        "--cache",
        cache.to_str().unwrap(),
    ]);
    assert!(!fail_unauth.status.success());
    let f_rep = parse_json_strict(std::str::from_utf8(&fail_unauth.stdout).unwrap()).unwrap();
    assert_eq!(
        f_rep.as_object().unwrap()["reason"].as_str(),
        Some("unknown canonical Cargo output declaration")
    );
    assert_eq!(
        fs::read_to_string(cache.join("manifest.json")).unwrap(),
        saved_manifest
    );

    write_text(&root.join("src/lib.rs"), "pub fn f() -> u32 { 99 }\n");
    let fail_mut = run_cli(&[
        "cache-archive",
        "target-stage",
        "--state",
        state_path.to_str().unwrap(),
        "--cache",
        cache.to_str().unwrap(),
        "--canonical-manifest",
        "sub_wasm/Cargo.toml",
    ]);
    assert!(!fail_mut.status.success());
    assert_eq!(
        fs::read_to_string(cache.join("manifest.json")).unwrap(),
        saved_manifest
    );

    // Zero leftover sibling temp dirs
    let leftovers: Vec<String> = fs::read_dir(&tmp.path)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with('.'))
        .collect();
    assert!(
        leftovers.is_empty(),
        "unexpected staging leftovers: {leftovers:?}"
    );
}

fn seed_recordable_workspace(root: &Path) -> (PathBuf, String) {
    write_text(
        &root.join("Cargo.toml"),
        "[package]\nname = \"demo_pkg\"\nversion = \"0.1.0\"\n",
    );
    write_text(&root.join("src/lib.rs"), "pub fn a() -> u32 { 1 }\n");
    write_text(&root.join("src/extra.rs"), "pub fn b() -> u32 { 2 }\n");

    let target = root.join("target");
    let uh = "aaaaaaaaaaaaaaaa";
    write_text(
        &target.join(format!("debug/deps/libdemo_pkg-{uh}.rlib")),
        "cached-rlib-bytes",
    );
    write_text(
        &target.join(format!("debug/deps/libdemo_pkg-{uh}.rmeta")),
        "cached-rmeta-bytes",
    );
    let dep_line = format!(
        "{}: {} {}\n",
        escape_dep_info_path(
            &target
                .join(format!("debug/deps/libdemo_pkg-{uh}.d"))
                .to_string_lossy()
        ),
        escape_dep_info_path(&root.join("src/lib.rs").to_string_lossy()),
        escape_dep_info_path(&root.join("src/extra.rs").to_string_lossy()),
    );
    write_text(
        &target.join(format!("debug/deps/libdemo_pkg-{uh}.d")),
        &dep_line,
    );
    write_text(
        &target.join(format!("debug/.fingerprint/demo_pkg-{uh}/lib-demo_pkg")),
        "fp-new",
    );
    write_text(
        &target.join(format!(
            "debug/.fingerprint/demo_pkg-{uh}/invoked.timestamp"
        )),
        "ts-new",
    );

    for rel in ["Cargo.toml", "src/lib.rs", "src/extra.rs"] {
        set_past_secs(&root.join(rel), 40);
    }
    for rel in [
        format!("debug/deps/libdemo_pkg-{uh}.rlib"),
        format!("debug/deps/libdemo_pkg-{uh}.rmeta"),
        format!("debug/deps/libdemo_pkg-{uh}.d"),
        format!("debug/.fingerprint/demo_pkg-{uh}/lib-demo_pkg"),
        format!("debug/.fingerprint/demo_pkg-{uh}/invoked.timestamp"),
    ] {
        set_past_secs(&target.join(rel), 25);
    }
    set_dir_past_secs(
        &target.join(format!("debug/.fingerprint/demo_pkg-{uh}")),
        25,
    );

    let msg = format!(
        r#"{{"reason":"compiler-artifact","package_id":"demo_pkg#0.1.0","manifest_path":"{}","target":{{"kind":["lib"],"name":"demo_pkg","src_path":"{}"}},"profile":{{"test":false}},"filenames":["{}","{}"],"executable":null,"fresh":false}}"#,
        root.join("Cargo.toml").display(),
        root.join("src/lib.rs").display(),
        target
            .join(format!("debug/deps/libdemo_pkg-{uh}.rlib"))
            .display(),
        target
            .join(format!("debug/deps/libdemo_pkg-{uh}.rmeta"))
            .display(),
    );
    let msg_path = root
        .parent()
        .unwrap()
        .join(format!("messages_{}.ndjson", P4_SEQ.fetch_add(1, Ordering::Relaxed)));
    write_text(&msg_path, &format!("{msg}\n"));
    (msg_path, uh.to_string())
}

#[test]
fn target_record_failure_preserves_existing_cache_dir() {
    let tmp = TempDirGuard::new("trec_atomic");
    let root = tmp.path.join("ws");
    fs::create_dir_all(&root).unwrap();
    let root = root.canonicalize().unwrap();
    let (msg_path, uh) = seed_recordable_workspace(&root);

    let cache = tmp.path.join("cache_out");
    write_text(&cache.join("manifest.json"), "{\"sentinel\":\"keep\"}\n");

    // Inject an unauthorized out-of-root path into the .d file and pass --cargo-root
    write_text(
        &root
            .join("target")
            .join(format!("debug/deps/libdemo_pkg-{uh}.d")),
        "/outside/forbidden.o: /outside/secret.rs\n",
    );
    set_past_secs(
        &root
            .join("target")
            .join(format!("debug/deps/libdemo_pkg-{uh}.d")),
        25,
    );

    let out = run_cli(&[
        "cache-archive",
        "target-record",
        "--root",
        root.to_str().unwrap(),
        "--cache",
        cache.to_str().unwrap(),
        "--messages",
        msg_path.to_str().unwrap(),
        "--cargo-root",
        "/allowed_cargo_home",
    ]);
    assert!(!out.status.success());
    assert_eq!(
        fs::read_to_string(cache.join("manifest.json")).unwrap(),
        "{\"sentinel\":\"keep\"}\n"
    );
}

#[test]
fn target_restore_post_copy_mtime_failure_rolls_back_target_cache_and_source_mtimes() {
    let tmp = TempDirGuard::new("trest_rb");
    let root = tmp.path.join("ws");
    fs::create_dir_all(&root).unwrap();
    let root = root.canonicalize().unwrap();
    let (msg_path, uh) = seed_recordable_workspace(&root);
    let cache = tmp.path.join("cache_saved");

    let rec_out = run_cli(&[
        "cache-archive",
        "target-record",
        "--root",
        root.to_str().unwrap(),
        "--cache",
        cache.to_str().unwrap(),
        "--messages",
        msg_path.to_str().unwrap(),
    ]);
    assert!(
        rec_out.status.success(),
        "{}",
        String::from_utf8_lossy(&rec_out.stderr)
    );

    // Prepare pre-restore target state with overlapping unit root + pre-existing rlib + unrelated file
    let target = root.join("target");
    fs::remove_dir_all(&target).unwrap();
    write_text(&target.join("debug/unrelated.txt"), "keep-unrelated");
    write_text(
        &target.join(format!("debug/deps/libdemo_pkg-{uh}.rlib")),
        "preexisting-rlib",
    );
    write_text(
        &target.join(format!(
            "debug/.fingerprint/demo_pkg-{uh}/preexisting_marker"
        )),
        "preexisting-fp",
    );
    set_past_secs(&target.join("debug/unrelated.txt"), 50);
    set_past_secs(
        &target.join(format!("debug/deps/libdemo_pkg-{uh}.rlib")),
        50,
    );
    set_past_secs(
        &target.join(format!(
            "debug/.fingerprint/demo_pkg-{uh}/preexisting_marker"
        )),
        50,
    );

    // Modify src/extra.rs and set distinct sentinel mtimes on all 3 workspace source files
    write_text(&root.join("src/extra.rs"), "pub fn b() -> u32 { 999 }\n");
    let orig_cargo_ns = set_past_secs(&root.join("Cargo.toml"), 15);
    let orig_lib_ns = set_past_secs(&root.join("src/lib.rs"), 14);
    let orig_extra_ns = set_past_secs(&root.join("src/extra.rs"), 13);

    // Fault-inject failure on the 3rd source file (`src/lib.rs`) AFTER copy_cache_tree(--consume-source)
    // and AFTER the first two source files' mtimes were already mutated on disk!
    let mut seen_touches = 0usize;
    let mut fail_report = BTreeMap::new();
    let err = restore_with_input_toucher(
        &root,
        &cache,
        8 * 1024 * 1024 * 1024,
        true, // consume_source = true!
        &[],
        &BTreeSet::new(),
        &mut fail_report,
        |path, ns| {
            seen_touches += 1;
            if seen_touches == 3 {
                Err("injected post-copy source mtime failure".to_string())
            } else {
                set_mtime_ns(path, ns)
            }
        },
    )
    .unwrap_err();
    assert_eq!(err, "injected post-copy source mtime failure");
    assert_eq!(seen_touches, 3);

    // 1. Source input mtimes MUST be reverted to exact pre-restore values
    assert_eq!(
        metadata_mtime_ns(&fs::symlink_metadata(root.join("Cargo.toml")).unwrap()),
        orig_cargo_ns
    );
    assert_eq!(
        metadata_mtime_ns(&fs::symlink_metadata(root.join("src/lib.rs")).unwrap()),
        orig_lib_ns
    );
    assert_eq!(
        metadata_mtime_ns(&fs::symlink_metadata(root.join("src/extra.rs")).unwrap()),
        orig_extra_ns
    );

    // 2. target/ pre-existing files & overlapping unit dir MUST be restored, and newly copied files removed
    assert_eq!(
        fs::read_to_string(target.join("debug/unrelated.txt")).unwrap(),
        "keep-unrelated"
    );
    assert_eq!(
        fs::read_to_string(target.join(format!("debug/deps/libdemo_pkg-{uh}.rlib"))).unwrap(),
        "preexisting-rlib"
    );
    assert!(
        !target
            .join(format!("debug/deps/libdemo_pkg-{uh}.rmeta"))
            .exists()
    );
    assert_eq!(
        fs::read_to_string(target.join(format!(
            "debug/.fingerprint/demo_pkg-{uh}/preexisting_marker"
        )))
        .unwrap(),
        "preexisting-fp"
    );
    assert!(
        !target
            .join(format!("debug/.fingerprint/demo_pkg-{uh}/lib-demo_pkg"))
            .exists()
    );

    // 3. cache/target/ files consumed by consume_source=true MUST be restored so a retry succeeds!
    let retry_out = run_cli(&[
        "cache-archive",
        "target-restore",
        "--root",
        root.to_str().unwrap(),
        "--cache",
        cache.to_str().unwrap(),
        "--consume-source",
    ]);
    assert!(
        retry_out.status.success(),
        "retry restore failed: {} {}",
        String::from_utf8_lossy(&retry_out.stdout),
        String::from_utf8_lossy(&retry_out.stderr)
    );
    assert_eq!(
        fs::read_to_string(target.join(format!("debug/deps/libdemo_pkg-{uh}.rlib"))).unwrap(),
        "cached-rlib-bytes"
    );
    assert_eq!(
        fs::read_to_string(target.join(format!("debug/deps/libdemo_pkg-{uh}.rmeta"))).unwrap(),
        "cached-rmeta-bytes"
    );

    let leftovers: Vec<String> = fs::read_dir(&tmp.path)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with('.'))
        .collect();
    assert!(leftovers.is_empty(), "leftover backup dirs: {leftovers:?}");
}

#[test]
fn cache_archive_unpack_corrupt_stream_leaves_destination_empty() {
    let tmp = TempDirGuard::new("unpack_clean");
    // Craft a gzip archive containing a valid manifest.json + file 0 (`files/000000`)
    // followed by a truncated file 1 (`files/000001`), so manifest.json & file 0 are
    // already written to `destination` before truncation is hit!
    let manifest_bytes = br#"{"directories":{"debug":{"mode":493}},"files":{"debug/a.bin":{"bytes":5,"mode":420},"debug/b.bin":{"bytes":32,"mode":420}}}"#;
    let mut tar_stream = Vec::new();
    let h_mf = build_ustar_reg_header("manifest.json", manifest_bytes.len() as u64, 0o600).unwrap();
    tar_stream.extend_from_slice(&h_mf);
    tar_stream.extend_from_slice(manifest_bytes);
    write_tar_padding(&mut tar_stream, manifest_bytes.len() as u64).unwrap();

    let h_f0 = build_ustar_reg_header("files/000000", 5, 0o600).unwrap();
    tar_stream.extend_from_slice(&h_f0);
    tar_stream.extend_from_slice(b"hello");
    write_tar_padding(&mut tar_stream, 5).unwrap();

    // Header claims 32 bytes for files/000001, but stream ends after 4 bytes!
    let h_f1 = build_ustar_reg_header("files/000001", 32, 0o600).unwrap();
    tar_stream.extend_from_slice(&h_f1);
    tar_stream.extend_from_slice(b"trun");

    let corrupt_gz = tmp.path.join("corrupt.tgz");
    let out_f = fs::File::create(&corrupt_gz).unwrap();
    let mut gz = Command::new("gzip")
        .args(["-n", "-1", "-c"])
        .stdin(Stdio::piped())
        .stdout(Stdio::from(out_f))
        .spawn()
        .unwrap();
    gz.stdin.take().unwrap().write_all(&tar_stream).unwrap();
    assert!(gz.wait().unwrap().success());

    let dest = tmp.path.join("extract_dst");
    fs::create_dir_all(&dest).unwrap();
    let unp = run_cli(&[
        "cache-archive",
        "unpack",
        "--archive",
        corrupt_gz.to_str().unwrap(),
        "--destination",
        dest.to_str().unwrap(),
    ]);
    assert!(!unp.status.success());
    let remaining: Vec<_> = fs::read_dir(&dest).unwrap().collect();
    assert!(
        remaining.is_empty(),
        "destination must be empty after failed unpack, found {remaining:?}"
    );
}

#[test]
fn render_workflows_symlink_rejection_leaves_existing_sibling_intact() {
    let tmp = TempDirGuard::new("wf_atomic");
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    let policy = repo_root.join("ci/policy.toml");

    let out_dir = tmp.path.join("workflows");
    fs::create_dir_all(&out_dir).unwrap();
    write_text(&out_dir.join("rust.yml"), "keep-original-rust-yml\n");
    let outside = tmp.path.join("outside.yml");
    write_text(&outside, "outside-untouched\n");
    symlink(&outside, out_dir.join("rust-full.yml")).unwrap();

    let out = run_cli(&[
        "render-workflows",
        "--policy",
        policy.to_str().unwrap(),
        "--out-dir",
        out_dir.to_str().unwrap(),
    ]);
    assert!(!out.status.success());
    assert_eq!(
        fs::read_to_string(out_dir.join("rust.yml")).unwrap(),
        "keep-original-rust-yml\n"
    );
    assert_eq!(fs::read_to_string(&outside).unwrap(), "outside-untouched\n");
    let temps: Vec<String> = fs::read_dir(&out_dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with('.'))
        .collect();
    assert!(temps.is_empty(), "leftover workflow temp files: {temps:?}");
}

#[test]
fn pack_delivery_multicore_and_all_or_nothing_cleanup_on_corrupted_role() {
    let tmp = TempDirGuard::new("deliv_mc");
    let bundle_dir = tmp.path.join("bundle");
    fs::create_dir_all(bundle_dir.join("bin")).unwrap();
    fs::create_dir_all(bundle_dir.join("lib")).unwrap();

    let write_exec = |rel: &str, body: &[u8]| -> (String, usize) {
        let p = bundle_dir.join(rel);
        fs::write(&p, body).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        (sha256_hex(body), body.len())
    };
    let (sha_a, len_a) = write_exec("bin/alpha_test", b"#!/bin/sh\necho alpha\n");
    let (sha_b, len_b) = write_exec("bin/beta_test", b"#!/bin/sh\necho beta\n");
    let lib_bytes = b"shared-lib-payload";
    fs::write(bundle_dir.join("lib/libcommon.so"), lib_bytes).unwrap();
    let sha_lib = sha256_hex(lib_bytes);

    let plan_json = r#"{
  "ordinary_partition_version": 2,
  "ordinary_universal_partitioning": true,
  "ordinary_partitions": ["native-0", "native-1"],
  "packages": ["pkg_alpha", "pkg_beta"]
}"#;
    let plan_path = tmp.path.join("plan.json");
    write_text(&plan_path, plan_json);

    let manifest_json = format!(
        r#"{{
  "schema_version": 2,
  "scope": "ordinary",
  "tested_sha": "1111111111111111111111111111111111111111",
  "source_sha": "1111111111111111111111111111111111111111",
  "producer_run_id": "99",
  "producer_attempt": "1",
  "execution_plan": {plan_json},
  "included_binaries": ["alpha_test", "beta_test"],
  "libraries": {{"lib/libcommon.so": "{sha_lib}"}},
  "suites": {{}},
  "selection": null,
  "binaries": {{
    "alpha_test": {{
      "package": "pkg_alpha",
      "target": "alpha_test",
      "target_kind": ["test"],
      "path": "bin/alpha_test",
      "sha256": "{sha_a}",
      "bytes": {len_a},
      "test": true,
      "ordinary": true,
      "libraries": ["lib/libcommon.so"],
      "tests": ["t_a1", "t_a2"]
    }},
    "beta_test": {{
      "package": "pkg_beta",
      "target": "beta_test",
      "target_kind": ["test"],
      "path": "bin/beta_test",
      "sha256": "{sha_b}",
      "bytes": {len_b},
      "test": true,
      "ordinary": true,
      "libraries": ["lib/libcommon.so"],
      "tests": ["t_b1"]
    }}
  }}
}}"#
    );
    write_text(&bundle_dir.join("manifest.json"), &manifest_json);

    // 1. Multi-core pack-delivery --jobs 4 succeeds and unpacks cleanly for both partitions
    let ok_dir = tmp.path.join("packed_ok");
    let pack_ok = run_cli(&[
        "test-bundle",
        "pack-delivery",
        "--bundle",
        bundle_dir.to_str().unwrap(),
        "--out-dir",
        ok_dir.to_str().unwrap(),
        "--plan-file",
        plan_path.to_str().unwrap(),
        "--codec",
        "zstd",
        "--jobs",
        "4",
    ]);
    assert!(
        pack_ok.status.success(),
        "{}",
        String::from_utf8_lossy(&pack_ok.stderr)
    );
    for part in ["native-0", "native-1"] {
        let unp_dir = tmp.path.join(format!("unp_{part}"));
        let unp = run_cli(&[
            "test-bundle",
            "unpack-delivery",
            "--common",
            ok_dir.join("common.tar.zst").to_str().unwrap(),
            "--payload",
            ok_dir.join(format!("{part}.tar.zst")).to_str().unwrap(),
            "--bundle",
            unp_dir.to_str().unwrap(),
            "--partition",
            part,
            "--plan-file",
            plan_path.to_str().unwrap(),
        ]);
        assert!(
            unp.status.success(),
            "{}",
            String::from_utf8_lossy(&unp.stderr)
        );
    }

    // 2. Corrupt same-length bytes in beta_test (owned exclusively by one partition)
    // so the other two role workers (`common` and the other partition) succeed while
    // beta_test's worker fails streaming SHA-256; assert out_dir_fail is 100% empty!
    let mut bad_beta = b"#!/bin/sh\necho beta\n".to_vec();
    *bad_beta.last_mut().unwrap() = b'X';
    fs::write(bundle_dir.join("bin/beta_test"), &bad_beta).unwrap();
    fs::set_permissions(
        bundle_dir.join("bin/beta_test"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();

    let fail_dir = tmp.path.join("packed_fail");
    let pack_fail = run_cli(&[
        "test-bundle",
        "pack-delivery",
        "--bundle",
        bundle_dir.to_str().unwrap(),
        "--out-dir",
        fail_dir.to_str().unwrap(),
        "--plan-file",
        plan_path.to_str().unwrap(),
        "--codec",
        "zstd",
        "--jobs",
        "4",
    ]);
    assert!(!pack_fail.status.success());
    let entries: Vec<String> = fs::read_dir(&fail_dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        entries.is_empty(),
        "failed pack-delivery must leave 0 files in out_dir, found {entries:?}"
    );
    let _ = JsonValue::Null;
}

#[test]
fn move_path_preserve_fallback_keeps_originals_intact_on_mid_copy_failure() {
    let tmp = TempDirGuard::new("move_preserve");
    let src = tmp.path.join("src_tree");
    write_text(&src.join("a_first.txt"), "alpha-original");
    write_text(&src.join("z_second.txt"), "zeta-original");

    // Pre-create dst as a non-empty directory so fs::rename(&src, &dst) fails with ENOTEMPTY/EEXIST
    // and exercises copy_path_preserve_all; make dst/z_second.txt a directory so copying a_first.txt
    // succeeds and copying z_second.txt fails mid-tree!
    let dst = tmp.path.join("dst_tree");
    write_text(&dst.join("z_second.txt/blocker"), "dir-blocks-file-copy");

    let res = move_path_preserve(&src, &dst);
    assert!(res.is_err(), "expected mid-copy failure when file collides with dir");
    assert_eq!(
        fs::read_to_string(src.join("a_first.txt")).unwrap(),
        "alpha-original",
        "first child in src must remain intact when later child copy fails"
    );
    assert_eq!(
        fs::read_to_string(src.join("z_second.txt")).unwrap(),
        "zeta-original",
        "second child in src must remain intact"
    );
}
