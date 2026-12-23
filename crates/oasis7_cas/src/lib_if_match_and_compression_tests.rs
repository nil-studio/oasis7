use super::*;

#[test]
fn file_store_write_if_match_enforces_hash_precondition() {
    let dir = temp_dir("file-cas-write");
    let store = LocalCasStore::new(&dir);

    let first = store.write_file("state/a.txt", b"v1").expect("write first");
    let second = store
        .write_file_if_match("state/a.txt", Some(first.content_hash.as_str()), b"v2")
        .expect("write with match");
    assert_ne!(first.content_hash, second.content_hash);
    assert_eq!(store.read_file("state/a.txt").expect("read"), b"v2");

    let stale_write =
        store.write_file_if_match("state/a.txt", Some(first.content_hash.as_str()), b"v3");
    assert!(matches!(
        stale_write,
        Err(WorldError::DistributedValidationFailed { .. })
    ));

    let missing_precondition = store.write_file_if_match(
        "state/missing.txt",
        Some(first.content_hash.as_str()),
        b"new",
    );
    assert!(matches!(
        missing_precondition,
        Err(WorldError::DistributedValidationFailed { .. })
    ));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn file_store_delete_if_match_enforces_hash_precondition() {
    let dir = temp_dir("file-cas-delete");
    let store = LocalCasStore::new(&dir);

    let written = store.write_file("state/a.txt", b"v1").expect("write");
    let mismatch = store.delete_file_if_match("state/a.txt", Some("stale-hash"));
    assert!(matches!(
        mismatch,
        Err(WorldError::DistributedValidationFailed { .. })
    ));
    assert!(store.stat_file("state/a.txt").expect("stat").is_some());

    let removed = store
        .delete_file_if_match("state/a.txt", Some(written.content_hash.as_str()))
        .expect("delete with match");
    assert!(removed);
    assert!(store.stat_file("state/a.txt").expect("stat").is_none());
    assert!(
        !store
            .delete_file_if_match("state/a.txt", None)
            .expect("delete missing without precondition")
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn file_store_if_match_rejects_invalid_expected_hash() {
    let dir = temp_dir("file-cas-invalid-hash");
    let store = LocalCasStore::new(&dir);

    let write_result = store.write_file_if_match("a.txt", Some("../bad"), b"hello");
    assert!(matches!(
        write_result,
        Err(WorldError::BlobHashInvalid { .. })
    ));

    let delete_result = store.delete_file_if_match("a.txt", Some("../bad"));
    assert!(matches!(
        delete_result,
        Err(WorldError::BlobHashInvalid { .. })
    ));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn file_index_audit_reports_missing_dangling_and_orphan_blobs() {
    let dir = temp_dir("file-audit");
    let store = LocalCasStore::new(&dir);

    let live = store.write_file("live.txt", b"live").expect("write live");
    let orphan_hash = store.put_bytes(b"orphan").expect("write orphan blob");

    let missing = store
        .write_file("missing.txt", b"missing")
        .expect("write missing");
    let missing_path = store
        .blob_path(missing.content_hash.as_str())
        .expect("missing path");
    fs::remove_file(missing_path).expect("remove missing blob");

    let dangling_pin_hash = store.put_bytes(b"dangling-pin").expect("put dangling");
    store.pin(dangling_pin_hash.as_str()).expect("pin");
    let dangling_path = store
        .blob_path(dangling_pin_hash.as_str())
        .expect("dangling path");
    fs::remove_file(dangling_path).expect("remove dangling blob");

    let report = store.audit_file_index().expect("audit");
    assert_eq!(report.total_indexed_files, 2);
    assert_eq!(report.total_pins, 1);
    assert!(
        report
            .missing_file_blob_hashes
            .contains(&missing.content_hash)
    );
    assert!(!report.missing_file_blob_hashes.contains(&live.content_hash));
    assert!(report.dangling_pin_hashes.contains(&dangling_pin_hash));
    assert!(report.orphan_blob_hashes.contains(&orphan_hash));
    assert!(!report.is_clean());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn prune_orphan_blobs_removes_only_unreferenced_data() {
    let dir = temp_dir("prune-orphan");
    let store = LocalCasStore::new(&dir);

    let live = store
        .write_file("live.txt", b"live-data")
        .expect("write live");
    let orphan_hash = store.put_bytes(b"old-data").expect("write orphan");

    let pinned_hash = store.put_bytes(b"pinned-data").expect("put pinned");
    store.pin(pinned_hash.as_str()).expect("pin");

    let freed = store.prune_orphan_blobs().expect("prune orphan");
    assert!(freed > 0);
    assert!(store.has(live.content_hash.as_str()).expect("live exists"));
    assert!(store.has(pinned_hash.as_str()).expect("pinned exists"));
    assert!(!store.has(orphan_hash.as_str()).expect("orphan removed"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn legacy_zstd_0133_frame_verified_and_range_reads() {
    let raw: Vec<u8> = (0..65536)
        .map(|i| ((i % 251) ^ ((i / 4096) % 17)) as u8)
        .collect();
    let hash = "0f227458a96cb2b18610d9624d5750390613bf9e84107e46ff48902b5b31be88";
    assert_eq!(blake3_hex(&raw), hash);
    let dir = temp_dir("legacy-zstd");
    let store = LocalCasStore::new(&dir);
    store.ensure_dirs().unwrap();
    let mut encoded = COMPRESSED_BLOB_MAGIC.to_vec();
    encoded.extend_from_slice(&(raw.len() as u64).to_le_bytes());
    encoded.extend_from_slice(hash.as_bytes());
    encoded.extend_from_slice(include_bytes!(
        "../tests/fixtures/zstd-0.13.3-level3-stream.zst"
    ));
    fs::write(store.blob_path(hash).unwrap(), encoded).unwrap();
    // Reopen the store so this cannot pass through a current-version write cache.
    let store = LocalCasStore::new(&dir);
    assert_eq!(store.get_verified(hash).unwrap(), raw);
    for (offset, limit) in [(0, 1), (4090, 64), (65520, 64), (65536, 1)] {
        let (bytes, _) = store.get_range(hash, offset as u64, limit).unwrap();
        assert_eq!(bytes, raw[offset..raw.len().min(offset + limit)]);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn put_rejects_existing_corrupt_blob_without_overwriting_evidence() {
    for corruption in [b"".as_slice(), b"wrong bytes".as_slice()] {
        let dir = temp_dir("existing-corrupt");
        let store = LocalCasStore::new(&dir);
        let original = b"authoritative original bytes";
        let hash = store.put_bytes(original).expect("initial put");
        let path = store.blob_path(&hash).expect("path");
        fs::write(&path, corruption).expect("simulate damaged disk bytes");
        assert!(matches!(
            store.put(&hash, original),
            Err(WorldError::BlobHashMismatch { .. })
        ));
        assert_eq!(fs::read(&path).expect("preserved evidence"), corruption);
        fs::remove_dir_all(dir).expect("cleanup");
    }
}

#[test]
fn duplicate_put_accepts_verified_compressed_and_raw_blobs() {
    let dir = temp_dir("verified-duplicate");
    let store = LocalCasStore::new(&dir);
    for original in [b"small original".to_vec(), vec![42; 16384]] {
        let hash = store.put_bytes(&original).expect("initial put");
        store.put(&hash, &original).expect("verified duplicate");
        assert_eq!(store.get_verified(&hash).expect("verified read"), original);
    }
    fs::remove_dir_all(dir).expect("cleanup");
}

#[test]
fn near_capacity_disk_encoding_streams_compressed_or_rewrites_exact_raw() {
    let dir = temp_dir("bounded-encoding");
    let store = LocalCasStore::new(&dir);
    let mut original = vec![42; 66 * 1024 * 1024 - 17];
    for compressible in [true, false] {
        if !compressible {
            let mut state = 0x2718_2818_2845_9045u64;
            for chunk in original.chunks_mut(8) {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                chunk.copy_from_slice(&state.to_le_bytes()[..chunk.len()]);
            }
        }
        let hash = store.hash_hex(&original);
        store.put(&hash, &original).unwrap();
        let path = store.blob_path(&hash).unwrap();
        let mut file = fs::File::open(&path).unwrap();
        let disk_len = file.metadata().unwrap().len() as usize;
        assert!(disk_len <= original.len());
        assert_eq!(disk_len < original.len(), compressible);
        let mut prefix = [0; 8];
        file.read_exact(&mut prefix).unwrap();
        assert_eq!(&prefix == COMPRESSED_BLOB_MAGIC, compressible);
        file.rewind().unwrap();
        let (count, receipt) = decode_local_blob_with(
            HashAlgorithm::Blake3,
            &hash,
            file,
            original.len(),
            Some(23),
            |reader| std::io::copy(reader, &mut std::io::sink()),
        )
        .unwrap();
        assert_eq!(count, original.len() as u64);
        assert_eq!(receipt.decoded_bytes, original.len());
        assert_eq!(receipt.content_hash, hash);
        store.put(&hash, &original).unwrap();
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn compression_handles_partial_writes_and_does_not_hide_real_io_errors() {
    struct Writer {
        total: usize,
        largest: usize,
        fail: Option<std::io::ErrorKind>,
    }
    impl Write for Writer {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.largest = self.largest.max(bytes.len());
            if self.total >= COMPRESSED_BLOB_HEADER_LEN
                && let Some(kind) = self.fail
            {
                return Err(std::io::Error::new(kind, "injected disk error"));
            }
            let count = bytes.len().min(7);
            self.total += count;
            Ok(count)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let store = LocalCasStore::new(temp_dir("streaming-writer"));
    let mut raw = vec![0; 512 * 1024];
    let mut state = 0x1234_5678_9abc_def0u64;
    // Repeat within the bounded 64KiB online decoder history.
    for chunk in raw[..32 * 1024].chunks_mut(8) {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        chunk.copy_from_slice(&state.to_le_bytes());
    }
    for offset in (32 * 1024..raw.len()).step_by(32 * 1024) {
        raw.copy_within(..32 * 1024, offset);
    }
    let hash = store.hash_hex(&raw);
    let mut writer = Writer {
        total: 0,
        largest: 0,
        fail: None,
    };
    assert!(store.compress_blob_into(&hash, &raw, &mut writer).unwrap());
    assert!(writer.total > 32 * 1024 && writer.total < raw.len());
    assert!(writer.largest <= 32 * 1024, "pinned zio output buffer");
    for kind in [std::io::ErrorKind::WriteZero, std::io::ErrorKind::Other] {
        let mut writer = Writer {
            total: 0,
            largest: 0,
            fail: Some(kind),
        };
        let error = store
            .compress_blob_into(&hash, &raw, &mut writer)
            .unwrap_err();
        assert_eq!(
            error.kind(),
            kind,
            "real I/O error cannot request raw fallback"
        );
    }
}

#[cfg(unix)]
#[test]
fn duplicate_put_rejects_symlink_dangling_fifo_and_directory_leaves() {
    use std::os::unix::{ffi::OsStrExt, fs::symlink};
    let dir = temp_dir("nofollow-existing");
    let store = LocalCasStore::new(&dir);
    let raw = b"original nofollow content";
    let hash = store.put_bytes(raw).unwrap();
    let path = store.blob_path(&hash).unwrap();
    let target = dir.join("target");
    fs::write(&target, raw).unwrap();
    fs::remove_file(&path).unwrap();
    for destination in [&target, &dir.join("missing-target")] {
        symlink(destination, &path).unwrap();
        assert_if_match_compression_err(&store.put(&hash, raw), "store.put(&hash, raw)");
        assert!(
            fs::symlink_metadata(&path)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        fs::remove_file(&path).unwrap();
    }
    assert_eq!(fs::read(&target).unwrap(), raw);
    assert!(!dir.join("missing-target").exists());
    let name = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
    // SAFETY: name owns a NUL-terminated path for the entire call; mode is a
    // valid permission mask. mkfifo neither retains nor writes this pointer.
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    assert_if_match_compression_err(&store.put(&hash, raw), "store.put(&hash, raw)");
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    assert_if_match_compression_err(&store.put(&hash, raw), "store.put(&hash, raw)");
    assert!(path.is_dir());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn duplicate_put_bounds_decoder_history_without_changing_generic_cold_read() {
    let dir = temp_dir("bounded-history");
    let store = LocalCasStore::new(&dir);
    let raw = vec![71; 9 * 1024 * 1024];
    let hash = store.put_bytes(&raw).unwrap();
    let path = store.blob_path(&hash).unwrap();
    for window in [23, 24] {
        let mut disk = COMPRESSED_BLOB_MAGIC.to_vec();
        disk.extend_from_slice(&(raw.len() as u64).to_le_bytes());
        disk.extend_from_slice(hash.as_bytes());
        let mut encoder = zstd::stream::write::Encoder::new(&mut disk, 3).unwrap();
        encoder.window_log(window).unwrap();
        encoder.write_all(&raw).unwrap();
        encoder.finish().unwrap();
        fs::write(&path, &disk).unwrap();
        assert_eq!(store.put(&hash, &raw).is_ok(), window == 23);
        assert_eq!(fs::read(&path).unwrap(), disk);
        assert_eq!(store.get_verified(&hash).unwrap(), raw);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn duplicate_put_streams_both_hashes_and_rejects_damaged_encoded_headers() {
    for algorithm in [HashAlgorithm::Blake3, HashAlgorithm::Sha256] {
        let dir = temp_dir("stream-verified-duplicate");
        let store = LocalCasStore::new_with_hash_algorithm(&dir, algorithm);
        let original = vec![77; 256 * 1024 + 3];
        let hash = store.put_bytes(&original).unwrap();
        let path = store.blob_path(&hash).unwrap();
        let encoded = fs::read(&path).unwrap();
        assert!(encoded.starts_with(COMPRESSED_BLOB_MAGIC));
        store.put(&hash, &original).unwrap();
        assert_eq!(fs::read(&path).unwrap(), encoded);
        for malformed in [
            encoded[..encoded.len() - 1].to_vec(),
            {
                let mut b = encoded.clone();
                b[8..16].copy_from_slice(&(original.len() as u64 + 1).to_le_bytes());
                b
            },
            {
                let mut b = encoded.clone();
                b[16] ^= 1;
                b
            },
        ] {
            fs::write(&path, &malformed).unwrap();
            assert_if_match_compression_err(
                &store.put(&hash, &original),
                "store.put(&hash, &original)",
            );
            assert_eq!(fs::read(&path).unwrap(), malformed);
        }
        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn cas_get_range_rejects_compressed_blob_expanding_past_declared_raw_len() {
    let dir = temp_dir("cas-compressed-range-bounded-probe");
    let store = LocalCasStore::new(&dir);
    let declared_raw = vec![b'z'; 16];
    let hash = store.hash_hex(&declared_raw);
    store.ensure_dirs().expect("ensure cas dirs");
    let blob_path = store.blob_path(&hash).expect("blob path");

    let oversized_stream =
        zstd::stream::encode_all(vec![0u8; 2 * 1024 * 1024].as_slice(), 3).expect("encode bomb");
    let mut forged = Vec::new();
    forged.extend_from_slice(COMPRESSED_BLOB_MAGIC);
    forged.extend_from_slice(&(16u64).to_le_bytes());
    forged.extend_from_slice(hash.as_bytes());
    forged.extend_from_slice(&oversized_stream);
    fs::write(&blob_path, &forged).expect("write forged compressed blob");

    let err = store
        .get_range(&hash, 0, 16)
        .expect_err("oversized zstd stream must fail closed at raw_len + 1 probe");
    match err {
        WorldError::DistributedValidationFailed { reason } => {
            assert!(
                reason.contains("expected=16, actual=17"),
                "unexpected mismatch reason: {reason}"
            );
        }
        other => panic!("unexpected error variant: {other:?}"),
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn cas_get_range_invalidates_cached_compressed_entry_when_blob_file_changes() {
    let dir = temp_dir("cas-compressed-range-cache-key");
    let store = LocalCasStore::new(&dir);
    let initial = vec![b'x'; 2048];
    let hash = store
        .put_bytes(&initial)
        .expect("put initial compressed blob");
    assert_eq!(
        store.get_range(&hash, 0, 32).expect("initial cached range"),
        (vec![b'x'; 32], false)
    );

    let replacement_raw = vec![b'y'; 4096];
    let replacement_zstd =
        zstd::stream::encode_all(replacement_raw.as_slice(), 3).expect("encode replacement");
    let mut rewritten = Vec::new();
    rewritten.extend_from_slice(COMPRESSED_BLOB_MAGIC);
    rewritten.extend_from_slice(&(replacement_raw.len() as u64).to_le_bytes());
    rewritten.extend_from_slice(hash.as_bytes());
    rewritten.extend_from_slice(&replacement_zstd);
    let blob_path = store.blob_path(&hash).expect("blob path");
    fs::write(&blob_path, &rewritten).expect("overwrite blob path");

    assert_eq!(
        store
            .get_range(&hash, 0, 32)
            .expect("fresh range after file rewrite"),
        (vec![b'y'; 32], false)
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn cas_get_fails_closed_and_bounds_expansion_on_corrupt_or_oversized_compressed_blob() {
    let dir = temp_dir("cas-get-bounded-fail-closed");
    let store = LocalCasStore::new(&dir);
    let declared_raw = vec![b'q'; 32];
    let hash = store.hash_hex(&declared_raw);
    store.ensure_dirs().expect("ensure cas dirs");
    let blob_path = store.blob_path(&hash).expect("blob path");

    let oversized_stream =
        zstd::stream::encode_all(vec![0u8; 2 * 1024 * 1024].as_slice(), 3).expect("encode bomb");
    let mut forged = COMPRESSED_BLOB_MAGIC.to_vec();
    forged.extend_from_slice(&(32u64).to_le_bytes());
    forged.extend_from_slice(hash.as_bytes());
    forged.extend_from_slice(&oversized_stream);
    fs::write(&blob_path, &forged).expect("write forged bomb");

    match store
        .get(&hash)
        .expect_err("oversized stream must fail closed")
    {
        WorldError::DistributedValidationFailed { reason } => {
            assert!(
                reason.contains("expected=32, actual=33"),
                "unexpected mismatch reason: {reason}"
            );
        }
        other => panic!("unexpected error variant: {other:?}"),
    }

    let mut corrupt = COMPRESSED_BLOB_MAGIC.to_vec();
    corrupt.extend_from_slice(&(32u64).to_le_bytes());
    corrupt.extend_from_slice(hash.as_bytes());
    corrupt.extend_from_slice(b"not-valid-zstd-frame");
    fs::write(&blob_path, &corrupt).expect("write corrupt compressed stream");
    assert!(matches!(
        store.get(&hash),
        Err(WorldError::DistributedValidationFailed { .. })
    ));
    let quarantined = store
        .restore_verified_blob(&hash, &declared_raw)
        .expect("restore corrupt compressed blob")
        .expect("quarantined path");
    assert_eq!(fs::read(quarantined).expect("quarantined bytes"), corrupt);
    assert_eq!(store.get_verified(&hash).expect("restored"), declared_raw);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn cas_get_range_reads_long_raw_blob_starting_with_compressed_magic() {
    let dir = temp_dir("cas-raw-magic-range");
    let store = LocalCasStore::new(&dir);
    let mut raw = COMPRESSED_BLOB_MAGIC.to_vec();
    raw.extend_from_slice(&(0..120u8).collect::<Vec<u8>>());
    assert!(raw.len() > COMPRESSED_BLOB_HEADER_LEN);
    let hash = store.put_bytes(&raw).expect("put raw magic-prefixed blob");

    assert_eq!(
        store.get_range(&hash, 0, 24).expect("prefix range"),
        (raw[..24].to_vec(), false)
    );
    assert_eq!(
        store.get_range(&hash, 80, 64).expect("tail range"),
        (raw[80..].to_vec(), true)
    );
    let _ = fs::remove_dir_all(&dir);
}

fn assert_if_match_compression_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}
