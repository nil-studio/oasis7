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
    struct RestorePathMode<'a>(&'a std::path::Path, u32);
    impl Drop for RestorePathMode<'_> {
        fn drop(&mut self) {
            let _ = fs::set_permissions(self.0, fs::Permissions::from_mode(self.1));
        }
    }
    fs::set_permissions(&ro_file, fs::Permissions::from_mode(0o400)).unwrap();
    let _ro_file_guard = RestorePathMode(&ro_file, 0o644);
    fs::File::open(&deps_dir)
        .unwrap()
        .set_times(fs::FileTimes::new().set_accessed(ts).set_modified(ts))
        .unwrap();
    fs::set_permissions(&deps_dir, fs::Permissions::from_mode(0o111)).unwrap();
    let _deps_dir_guard = RestorePathMode(&deps_dir, 0o755);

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
    drop(_deps_dir_guard);
    drop(_ro_file_guard);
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

#[test]
fn ustar_prefix_split_and_pax_long_leaf_delivery_pack_unpack_and_fail_closed_contracts() {
    use oasis7_ci::cache_archive_tar::{
        TAR_BLOCKSIZE, build_ustar_reg_header, read_checked_ustar_header, split_ustar_name,
        write_tar_padding, write_tar_record_termination,
    };

    // 1. Classic POSIX USTAR prefix[155] + '/' + name[100] rightmost split & header round-trip
    let inc_path = "target/debug/incremental/synthetic_incremental_engine-0123456789abcdef/s-hpdlr2mh4y-07t7sve-copcudy10eyjhtusr5m9ke993/query-cache.bin";
    assert!(inc_path.len() > 100 && inc_path.len() <= 255);
    let (pfx, leaf) = split_ustar_name(inc_path).unwrap();
    assert_eq!(leaf, "query-cache.bin");
    assert!(pfx.len() <= 155);
    let hdr = build_ustar_reg_header(inc_path, 4096, 0o644).unwrap();
    assert_eq!(
        read_checked_ustar_header(&mut &hdr[..], inc_path).unwrap(),
        4096
    );

    // Single-segment leaf > 100 bytes cannot fit classic USTAR without PAX
    let long_leaf_bin = "bin/required-full-fast-17-required-test-synthetic_world_incremental_engine-lib-synthetic_world_incremental_engine";
    assert_eq!(long_leaf_bin.len(), 113);
    assert!(split_ustar_name(long_leaf_bin).is_err());

    let long_leaf_alias = "bin/required-full-fast-18-required-test-synthetic_world_incremental_engine-lib-synthetic_world_incremental_engine";
    let deep_pax_res = format!(
        "resources/{}/fixture_payload.json",
        "nested_segment_0123456789abcdef/"
            .repeat(9)
            .trim_end_matches('/')
    );
    assert!(deep_pax_res.len() > 260);

    // 2. End-to-end oasis7-ci test-bundle pack-delivery & unpack-delivery across tar, gzip, and zstd
    let tmp = temp_test_dir("pax-delivery");
    let bin = env!("CARGO_BIN_EXE_oasis7-ci");
    let bundle_dir = tmp.join("bundle");
    fs::create_dir_all(bundle_dir.join("bin")).unwrap();

    let stub_script = b"#!/bin/sh\nif [ \"$1\" = \"--list\" ]; then\n  echo \"alpha_case: test\"\n  echo \"beta_case: test\"\nelse\n  echo \"running 2 tests\"\n  echo \"test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out\"\nfi\n";
    let stub_sha = sha256_hex(stub_script);

    for rel in ["bin/short_primary", long_leaf_bin, long_leaf_alias] {
        let p = bundle_dir.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, stub_script).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    let res_bytes = br#"{"fixture":true}"#;
    let res_sha = sha256_hex(res_bytes);
    let res_disk = bundle_dir.join(&deep_pax_res);
    fs::create_dir_all(res_disk.parent().unwrap()).unwrap();
    fs::write(&res_disk, res_bytes).unwrap();

    let manifest_json = format!(
        r#"{{
  "schema_version": 2,
  "scope": "ordinary",
  "source_sha": "1111111111111111111111111111111111111111",
  "tested_sha": "2222222222222222222222222222222222222222",
  "producer_run_id": "99",
  "producer_attempt": "1",
  "included_binaries": ["long_supp_a", "long_supp_b", "short_primary"],
  "libraries": {{}},
  "resources": {{
    "{deep_pax_res}": "{res_sha}"
  }},
  "binaries": {{
    "short_primary": {{
      "package": "alpha_core",
      "target": "alpha_core",
      "target_kind": ["lib"],
      "variant": "required",
      "ordinary": true,
      "test": true,
      "tests": ["alpha_case", "beta_case"],
      "ignored_tests": [],
      "path": "bin/short_primary",
      "sha256": "{stub_sha}",
      "bytes": {len}
    }},
    "long_supp_a": {{
      "package": "synthetic_world_incremental_engine",
      "target": "synthetic_world_incremental_engine",
      "target_kind": ["lib"],
      "variant": "required-full-fast-17",
      "ordinary": true,
      "test": true,
      "tests": ["alpha_case"],
      "ignored_tests": [],
      "path": "{long_leaf_bin}",
      "sha256": "{stub_sha}",
      "bytes": {len}
    }},
    "long_supp_b": {{
      "package": "synthetic_world_incremental_engine",
      "target": "synthetic_world_incremental_engine",
      "target_kind": ["lib"],
      "variant": "required-full-fast-18",
      "ordinary": true,
      "test": true,
      "tests": ["beta_case"],
      "ignored_tests": [],
      "path": "{long_leaf_alias}",
      "sha256": "{stub_sha}",
      "bytes": {len}
    }}
  }}
}}"#,
        len = stub_script.len()
    );
    fs::write(bundle_dir.join("manifest.json"), manifest_json).unwrap();

    let plan_p = tmp.join("plan.json");
    fs::write(
        &plan_p,
        r#"{
  "ordinary_artifact_partition_version": 2,
  "ordinary_artifact_delivery_version": 2,
  "ordinary_universal_sharding_version": 1,
  "ordinary_partitions": ["native-0", "native-1"]
}"#,
    )
    .unwrap();
    let pol_p = tmp.join("policy.json");
    fs::write(
        &pol_p,
        r#"{
  "partitions": ["native-0", "native-1"],
  "splittable_packages": ["alpha_core"]
}"#,
    )
    .unwrap();

    for (codec, ext) in [("tar", "tar"), ("gzip", "tar.gz"), ("zstd", "tar.zst")] {
        let out_dir = tmp.join(format!("deliv_{codec}"));
        let pack_out = Command::new(bin)
            .args([
                "test-bundle",
                "pack-delivery",
                "--bundle",
                bundle_dir.to_str().unwrap(),
                "--out-dir",
                out_dir.to_str().unwrap(),
                "--plan-file",
                plan_p.to_str().unwrap(),
                "--policy-file",
                pol_p.to_str().unwrap(),
                "--codec",
                codec,
            ])
            .output()
            .unwrap();
        assert!(
            pack_out.status.success(),
            "pack-delivery ({codec}) failed: {}",
            String::from_utf8_lossy(&pack_out.stderr)
        );

        for part in ["native-0", "native-1"] {
            let unpacked = tmp.join(format!("unpacked_{codec}_{part}"));
            let unp_out = Command::new(bin)
                .args([
                    "test-bundle",
                    "unpack-delivery",
                    "--common",
                    out_dir.join(format!("common.{ext}")).to_str().unwrap(),
                    "--payload",
                    out_dir.join(format!("{part}.{ext}")).to_str().unwrap(),
                    "--bundle",
                    unpacked.to_str().unwrap(),
                    "--partition",
                    part,
                    "--plan-file",
                    plan_p.to_str().unwrap(),
                    "--policy-file",
                    pol_p.to_str().unwrap(),
                ])
                .output()
                .unwrap();
            assert!(
                unp_out.status.success(),
                "unpack-delivery ({codec}/{part}) failed: {}",
                String::from_utf8_lossy(&unp_out.stderr)
            );
            assert_eq!(fs::read(unpacked.join(&deep_pax_res)).unwrap(), res_bytes);
        }
        let seen_long_a = ["native-0", "native-1"].iter().any(|p| {
            tmp.join(format!("unpacked_{codec}_{p}"))
                .join(long_leaf_bin)
                .is_file()
        });
        let seen_long_b = ["native-0", "native-1"].iter().any(|p| {
            tmp.join(format!("unpacked_{codec}_{p}"))
                .join(long_leaf_alias)
                .is_file()
        });
        assert!(seen_long_a && seen_long_b);
    }

    // Verify Python stdlib tarfile reads our PAX gzip archives cleanly
    let py_check = Command::new("python3")
        .args([
            "-c",
            "import sys, tarfile
for p in sys.argv[1:]:
  with tarfile.open(p, 'r|gz') as tf:
    names = [m.name for m in tf]
    assert names, p
",
            tmp.join("deliv_gzip/common.tar.gz").to_str().unwrap(),
            tmp.join("deliv_gzip/native-0.tar.gz").to_str().unwrap(),
            tmp.join("deliv_gzip/native-1.tar.gz").to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        py_check.status.success(),
        "python tarfile failed reading PAX archive: {}",
        String::from_utf8_lossy(&py_check.stderr)
    );

    // 3. Negative fail-closed test: orphan PAX 'x' header before EOF is rejected
    let pax_payload = b"22 path=manifest.json\n";
    let mut orphan_tar = Vec::new();
    let mut pax_hdr = [0u8; TAR_BLOCKSIZE];
    pax_hdr[..16].copy_from_slice(b"PaxHeaders.0/bad");
    pax_hdr[100..107].copy_from_slice(b"0000644");
    pax_hdr[108..115].copy_from_slice(b"0000000");
    pax_hdr[116..123].copy_from_slice(b"0000000");
    let sz_oct = format!("{:011o}", pax_payload.len());
    pax_hdr[124..135].copy_from_slice(sz_oct.as_bytes());
    pax_hdr[136..147].copy_from_slice(b"00000000000");
    pax_hdr[148..156].fill(b' ');
    pax_hdr[156] = b'x';
    pax_hdr[257..263].copy_from_slice(b"ustar\0");
    pax_hdr[263..265].copy_from_slice(b"00");
    let chk = format!("{:06o}", pax_hdr.iter().map(|&b| u64::from(b)).sum::<u64>());
    pax_hdr[148..154].copy_from_slice(chk.as_bytes());
    pax_hdr[154] = 0;
    pax_hdr[155] = b' ';
    orphan_tar.extend_from_slice(&pax_hdr);
    orphan_tar.extend_from_slice(pax_payload);
    let pad = write_tar_padding(&mut orphan_tar, pax_payload.len() as u64).unwrap();
    write_tar_record_termination(
        &mut orphan_tar,
        (TAR_BLOCKSIZE as u64) + (pax_payload.len() as u64) + pad,
    )
    .unwrap();
    let orphan_p = tmp.join("orphan_pax.tar");
    fs::write(&orphan_p, &orphan_tar).unwrap();

    let bad_out = Command::new(bin)
        .args([
            "test-bundle",
            "unpack-delivery",
            "--common",
            orphan_p.to_str().unwrap(),
            "--payload",
            tmp.join("deliv_tar/native-0.tar").to_str().unwrap(),
            "--bundle",
            tmp.join("orphan_unpacked").to_str().unwrap(),
            "--partition",
            "native-0",
            "--plan-file",
            plan_p.to_str().unwrap(),
            "--policy-file",
            pol_p.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(!bad_out.status.success());
    assert!(
        String::from_utf8_lossy(&bad_out.stderr).contains("orphan PAX extended header"),
        "unexpected stderr: {}",
        String::from_utf8_lossy(&bad_out.stderr)
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn cache_archive_compact_multi_megabyte_batch_sha256_unpack_contract() {
    let tmp = temp_test_dir("compact-batch-perf");
    let bin = env!("CARGO_BIN_EXE_oasis7-ci");
    let staged = tmp.join("staged");
    let deps_dir = staged.join("target/debug/deps");
    fs::create_dir_all(&deps_dir).unwrap();

    let fixed_ns: u64 = 1_700_000_000_000_000_000;
    let ts = UNIX_EPOCH + Duration::from_nanos(fixed_ns);
    let mut files_json = Vec::new();
    let mut expected: Vec<(String, String)> = Vec::new();

    for idx in 0..8usize {
        let mut buf = vec![0u8; 512 * 1024];
        for (pos, byte) in buf.iter_mut().enumerate() {
            *byte = ((pos.wrapping_mul(31).wrapping_add(idx * 17)) & 0xFF) as u8;
        }
        let sha = sha256_hex(&buf);
        let rel = format!("debug/deps/libbatch{idx}-0123456789abcdef.rlib");
        let full = staged.join("target").join(&rel);
        fs::write(&full, &buf).unwrap();
        let f = fs::File::open(&full).unwrap();
        f.set_times(fs::FileTimes::new().set_accessed(ts).set_modified(ts))
            .unwrap();
        files_json.push(format!(
            r#"    "{rel}": {{"bytes": {}, "mode": 420, "mtime_ns": {fixed_ns}, "sha256": "{sha}"}}"#,
            buf.len()
        ));
        if idx == 0 {
            let alias_rel = "debug/libbatch0.rlib".to_string();
            fs::hard_link(&full, staged.join("target").join(&alias_rel)).unwrap();
            files_json.push(format!(
                r#"    "{alias_rel}": {{"bytes": {}, "mode": 420, "mtime_ns": {fixed_ns}, "sha256": "{sha}"}}"#,
                buf.len()
            ));
            expected.push((alias_rel, sha.clone()));
        }
        expected.push((rel, sha));
    }

    let manifest = format!(
        "{{\n  \"directories\": {{\n    \"debug/deps\": {{\"mode\": 493, \"mtime_ns\": {fixed_ns}}}\n  }},\n  \"files\": {{\n{}\n  }}\n}}\n",
        files_json.join(",\n")
    );
    fs::write(staged.join("manifest.json"), manifest).unwrap();

    let archive_p = tmp.join("batch.tar.zst");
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

    let unpacked = tmp.join("unpacked");
    fs::create_dir_all(&unpacked).unwrap();
    let t0 = std::time::Instant::now();
    let unpack_out = Command::new(bin)
        .args([
            "cache-archive",
            "unpack",
            "--archive",
            archive_p.to_str().unwrap(),
            "--destination",
            unpacked.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    let elapsed_secs = t0.elapsed().as_secs_f64();
    assert!(
        unpack_out.status.success(),
        "{}",
        String::from_utf8_lossy(&unpack_out.stderr)
    );
    assert!(
        elapsed_secs < 5.0,
        "compact batch unpack too slow: {elapsed_secs}s"
    );
    for (rel, sha) in expected {
        let bytes = fs::read(unpacked.join("target").join(&rel)).unwrap();
        assert_eq!(sha256_hex(&bytes), sha, "digest mismatch on {rel}");
    }
    let _ = fs::remove_dir_all(&tmp);
}
