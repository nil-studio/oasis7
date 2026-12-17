use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, UNIX_EPOCH};

use oasis7_ci::json_lite::parse_json_strict;
use oasis7_ci::sha256::sha256_hex;

fn temp_test_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "oasis7-ci-archive-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn cache_archive_compact_round_trip_alias_dedup_zstd_guard_and_upload_bound_contracts() {
    let tmp = temp_test_dir("contracts");
    let bin = env!("CARGO_BIN_EXE_oasis7-ci");

    let staged = tmp.join("staged");
    let target = staged.join("target/debug/deps");
    fs::create_dir_all(&target).unwrap();

    let payload = b"deterministic-cargo-rlib-payload-bytes-0123456789";
    let sha = sha256_hex(payload);
    let f_canon = target.join("libalpha-0123456789abcdef.rlib");
    let f_alias = staged.join("target/debug/libalpha.rlib");
    fs::write(&f_canon, payload).unwrap();
    fs::hard_link(&f_canon, &f_alias).unwrap();

    let fixed_ns: u64 = 1_700_000_000_123_456_789;
    let ts = UNIX_EPOCH + Duration::from_nanos(fixed_ns);
    {
        let f = fs::File::open(&f_canon).unwrap();
        f.set_times(fs::FileTimes::new().set_accessed(ts).set_modified(ts))
            .unwrap();
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&f_canon, fs::Permissions::from_mode(0o644)).unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o755)).unwrap();
    }
    {
        let df = fs::File::open(&target).unwrap();
        df.set_times(fs::FileTimes::new().set_accessed(ts).set_modified(ts))
            .unwrap();
    }

    let manifest = format!(
        r#"{{
  "directories": {{
    "debug/deps": {{"mode": 493, "mtime_ns": {fixed_ns}}}
  }},
  "files": {{
    "debug/deps/libalpha-0123456789abcdef.rlib": {{"bytes": {}, "mode": 420, "mtime_ns": {fixed_ns}, "sha256": "{sha}"}},
    "debug/libalpha.rlib": {{"bytes": {}, "mode": 420, "mtime_ns": {fixed_ns}, "sha256": "{sha}"}}
  }}
}}"#,
        payload.len(),
        payload.len()
    );
    fs::write(staged.join("manifest.json"), manifest).unwrap();

    // 1. Pack compact zstd archive
    let archive_p = tmp.join("out/workspace-units.tar.zst");
    let pack_out = Command::new(bin)
        .args([
            "cache-archive",
            "pack",
            "--staged",
            staged.to_str().unwrap(),
            "--archive",
            archive_p.to_str().unwrap(),
            "--compact",
        ])
        .output()
        .unwrap();
    assert!(
        pack_out.status.success(),
        "{}",
        String::from_utf8_lossy(&pack_out.stderr)
    );
    let pack_json = parse_json_strict(&String::from_utf8_lossy(&pack_out.stdout)).unwrap();
    let pobj = pack_json.as_object().unwrap();
    assert_eq!(
        pobj.get("archive_codec").and_then(|v| v.as_str()),
        Some("zstd")
    );
    assert_eq!(
        pobj.get("archive_alias_count").and_then(|v| v.as_int()),
        Some(1)
    );
    assert_eq!(
        pobj.get("archive_deduplicated_bytes")
            .and_then(|v| v.as_int()),
        Some(i64::try_from(payload.len()).unwrap())
    );

    // 2. Validate zstd frame & reject trailing concatenated bytes
    let val_ok = Command::new(bin)
        .args([
            "cache-archive",
            "validate-zstd-frame",
            "--archive",
            archive_p.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(val_ok.status.success());

    let tampered = tmp.join("out/tampered.tar.zst");
    let mut raw_bytes = fs::read(&archive_p).unwrap();
    raw_bytes.extend_from_slice(&[0x50, 0x2a, 0x4d, 0x18, 0, 0, 0, 0]);
    fs::write(&tampered, raw_bytes).unwrap();
    let val_bad = Command::new(bin)
        .args([
            "cache-archive",
            "validate-zstd-frame",
            "--archive",
            tampered.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(!val_bad.status.success());
    assert!(
        String::from_utf8_lossy(&val_bad.stderr)
            .contains("compact archive contains trailing bytes or frames")
    );

    // 3. Unpack and verify hardlink alias restoration
    let extracted = tmp.join("extracted");
    fs::create_dir_all(&extracted).unwrap();
    let unp_out = Command::new(bin)
        .args([
            "cache-archive",
            "unpack",
            "--archive",
            archive_p.to_str().unwrap(),
            "--destination",
            extracted.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        unp_out.status.success(),
        "{}",
        String::from_utf8_lossy(&unp_out.stderr)
    );
    let ext_canon = extracted.join("target/debug/deps/libalpha-0123456789abcdef.rlib");
    let ext_alias = extracted.join("target/debug/libalpha.rlib");
    assert_eq!(fs::read(&ext_canon).unwrap(), payload);
    assert_eq!(fs::read(&ext_alias).unwrap(), payload);
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        assert_eq!(
            fs::metadata(&ext_canon).unwrap().ino(),
            fs::metadata(&ext_alias).unwrap().ino()
        );
    }

    // 4. upload-bound
    let ub_out = Command::new(bin)
        .args([
            "cache-archive",
            "upload-bound",
            "--archive",
            archive_p.to_str().unwrap(),
            "--root",
            tmp.to_str().unwrap(),
        ])
        .env_remove("GITHUB_WORKSPACE")
        .output()
        .unwrap();
    assert!(
        ub_out.status.success(),
        "{}",
        String::from_utf8_lossy(&ub_out.stderr)
    );
    let ub_json = parse_json_strict(&String::from_utf8_lossy(&ub_out.stdout)).unwrap();
    assert!(
        ub_json
            .as_object()
            .unwrap()
            .get("upload_bound_bytes")
            .and_then(|v| v.as_int())
            .unwrap_or(0)
            > 0
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[cfg(unix)]
#[test]
fn cache_archive_unpack_restores_mtime_on_restrictive_modes() {
    use std::io::Write as _;
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
    use std::process::Stdio;

    let tmp = temp_test_dir("restrictive");
    let staged = tmp.join("staged");
    let deps_dir = staged.join("target/debug/deps");
    fs::create_dir_all(&deps_dir).unwrap();

    let ro_file = deps_dir.join("libwo-0123456789abcdef.rlib");
    let payload = b"restrictive mode payload".repeat(32);
    fs::write(&ro_file, &payload).unwrap();

    let ts_ns: i64 = 1_700_123_456_000_000_000;
    let ts = UNIX_EPOCH + Duration::from_nanos(ts_ns as u64);
    fs::File::open(&ro_file)
        .unwrap()
        .set_times(fs::FileTimes::new().set_accessed(ts).set_modified(ts))
        .unwrap();
    fs::set_permissions(&ro_file, fs::Permissions::from_mode(0o400)).unwrap();
    fs::File::open(&deps_dir)
        .unwrap()
        .set_times(fs::FileTimes::new().set_accessed(ts).set_modified(ts))
        .unwrap();
    fs::set_permissions(&deps_dir, fs::Permissions::from_mode(0o111)).unwrap();

    let sha = sha256_hex(&payload);
    let manifest = format!(
        r#"{{
  "directories": {{
    "debug/deps": {{ "mode": 73, "mtime_ns": {ts_ns} }}
  }},
  "files": {{
    "debug/deps/libwo-0123456789abcdef.rlib": {{
      "bytes": {},
      "mode": 256,
      "mtime_ns": {ts_ns},
      "sha256": "{sha}"
    }}
  }},
  "inputs": {{}},
  "schema_version": 2
}}"#,
        payload.len()
    );
    fs::write(staged.join("manifest.json"), manifest).unwrap();

    let bin = env!("CARGO_BIN_EXE_oasis7-ci");
    let archive_p = tmp.join("restrictive.tar.zst");
    let pack_out = Command::new(bin)
        .args([
            "cache-archive",
            "pack",
            "--staged",
            staged.to_str().unwrap(),
            "--archive",
            archive_p.to_str().unwrap(),
            "--compact",
        ])
        .output()
        .unwrap();
    let _ = fs::set_permissions(&deps_dir, fs::Permissions::from_mode(0o755));
    let _ = fs::set_permissions(&ro_file, fs::Permissions::from_mode(0o644));
    assert!(
        pack_out.status.success(),
        "{}",
        String::from_utf8_lossy(&pack_out.stderr)
    );

    // Mutate file mode 256 (0o400) -> 128 (0o200, write-only) inside manifest.json
    // (same 3-byte ASCII width, tar USTAR header covers only the 512-byte header block)
    let raw_tar = Command::new("zstd")
        .args(["-q", "-d", "-c", archive_p.to_str().unwrap()])
        .output()
        .unwrap()
        .stdout;
    let needle = br#""mode":256"#;
    let needle_spaced = br#""mode": 256"#;
    let patched_tar = if let Some(pos) = raw_tar.windows(needle.len()).position(|w| w == needle) {
        let mut v = raw_tar;
        v[pos..pos + needle.len()].copy_from_slice(br#""mode":128"#);
        v
    } else if let Some(pos) = raw_tar
        .windows(needle_spaced.len())
        .position(|w| w == needle_spaced)
    {
        let mut v = raw_tar;
        v[pos..pos + needle_spaced.len()].copy_from_slice(br#""mode": 128"#);
        v
    } else {
        panic!("expected mode 256 in archive manifest.json");
    };
    let mut zst = Command::new("zstd")
        .args(["-q", "-f", "-o", archive_p.to_str().unwrap()])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    zst.stdin.take().unwrap().write_all(&patched_tar).unwrap();
    assert!(zst.wait().unwrap().success());

    let extracted = tmp.join("extracted");
    fs::create_dir_all(&extracted).unwrap();
    let unp_out = Command::new(bin)
        .args([
            "cache-archive",
            "unpack",
            "--archive",
            archive_p.to_str().unwrap(),
            "--destination",
            extracted.to_str().unwrap(),
            "--compact",
        ])
        .output()
        .unwrap();
    assert!(
        unp_out.status.success(),
        "{}",
        String::from_utf8_lossy(&unp_out.stderr)
    );

    let ext_dir = extracted.join("target/debug/deps");
    let ext_file = ext_dir.join("libwo-0123456789abcdef.rlib");
    let dir_meta = fs::symlink_metadata(&ext_dir).unwrap();
    let file_meta = fs::symlink_metadata(&ext_file).unwrap();
    assert_eq!(dir_meta.mode() & 0o777, 0o111);
    assert_eq!(file_meta.mode() & 0o777, 0o200);
    assert_eq!(dir_meta.mtime(), 1_700_123_456);
    assert_eq!(file_meta.mtime(), 1_700_123_456);

    let _ = fs::set_permissions(&ext_dir, fs::Permissions::from_mode(0o755));
    let _ = fs::set_permissions(&ext_file, fs::Permissions::from_mode(0o644));
    let _ = fs::remove_dir_all(&tmp);
}
