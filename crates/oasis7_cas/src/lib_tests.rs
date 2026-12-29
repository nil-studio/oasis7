use super::*;
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

pub(super) fn temp_dir(prefix: &str) -> PathBuf {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("duration")
        .as_nanos();
    std::env::temp_dir().join(format!("oasis7-distfs-{prefix}-{unique}"))
}

#[test]
fn atomic_temp_paths_do_not_collide_between_concurrent_writers() {
    let barrier = std::sync::Barrier::new(8);
    let paths = std::thread::scope(|scope| {
        let writers: Vec<_> = (0..8)
            .map(|_| {
                scope.spawn(|| {
                    barrier.wait();
                    (0..4096)
                        .map(|_| unique_atomic_temp_path(Path::new("same.blob")))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        writers
            .into_iter()
            .flat_map(|writer| writer.join().expect("writer completed"))
            .collect::<Vec<_>>()
    });
    let unique: BTreeSet<_> = paths.iter().collect();
    assert_eq!(
        unique.len(),
        paths.len(),
        "writers must own distinct temporary files"
    );
}

#[test]
fn concurrent_atomic_writers_publish_complete_files() {
    let dir = temp_dir("concurrent-atomic-writers");
    fs::create_dir_all(&dir).expect("create root");
    let path = dir.join("shared.blob");
    let barrier = std::sync::Barrier::new(8);
    std::thread::scope(|scope| {
        for writer in 0..8u8 {
            let path = &path;
            let barrier = &barrier;
            scope.spawn(move || {
                let bytes = vec![writer; 8192];
                barrier.wait();
                for _ in 0..32 {
                    write_bytes_atomic(path, &bytes).expect("publish complete file");
                }
            });
        }
    });
    let bytes = fs::read(&path).expect("read published file");
    assert_eq!(bytes.len(), 8192);
    assert!(bytes.iter().all(|byte| *byte == bytes[0]));
    assert_eq!(fs::read_dir(&dir).expect("list root").count(), 1);
    fs::remove_dir_all(dir).expect("remove test root");
}

#[test]
fn failed_or_panicking_atomic_writer_preserves_publication_and_cleans_temp() {
    let dir = temp_dir("failed-atomic-writer");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("original");
    fs::write(&path, b"published original").unwrap();
    for panic in [false, true] {
        let result = std::panic::catch_unwind(|| {
            write_file_atomic(&path, |file| {
                file.write_all(b"partial replacement")?;
                assert!(!panic, "injected writer unwind");
                Err(std::io::Error::other("injected disk failure"))
            })
        });
        if panic {
            assert!(result.is_err(), "the callback must actually unwind");
        } else {
            assert!(matches!(result, Ok(Err(_))));
        }
        assert_eq!(fs::read(&path).unwrap(), b"published original");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn cas_roundtrip_and_pin() {
    let dir = temp_dir("cas");
    let store = LocalCasStore::new(&dir);

    let bytes = b"hello distfs".to_vec();
    let hash = store.put_bytes(&bytes).expect("put");
    assert!(store.has(&hash).expect("has"));
    assert_eq!(store.get(&hash).expect("get"), bytes);

    store.pin(&hash).expect("pin");
    assert!(store.is_pinned(&hash).expect("is pinned"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn scoped_pin_shards_are_atomic_effective_pins_and_can_be_cleared() {
    let dir = temp_dir("scoped-pins");
    let store = LocalCasStore::new(&dir);
    let first = store.put_bytes(b"scoped-first").expect("put first");
    let second = store.put_bytes(b"scoped-second").expect("put second");
    let orphan = store.put_bytes(b"scoped-orphan").expect("put orphan");

    store
        .replace_pin_scope_shard(
            "execution_bridge_v1",
            "record-1",
            &BTreeSet::from([first.clone()]),
        )
        .expect("publish first shard");
    store
        .replace_pin_scope_shard(
            "execution_bridge_v1",
            "record-1",
            &BTreeSet::from([second.clone()]),
        )
        .expect("replace shard");
    assert_eq!(
        store
            .list_pin_scope_shards("execution_bridge_v1")
            .expect("list shards"),
        vec!["record-1"]
    );

    assert!(
        !store
            .is_effectively_pinned(first.as_str())
            .expect("first pin")
    );
    assert!(
        store
            .is_effectively_pinned(second.as_str())
            .expect("second pin")
    );
    assert!(store.list_pins().expect("legacy pins").is_empty());
    assert!(!store.is_pinned(second.as_str()).expect("legacy pin state"));
    assert!(!store.unpin(second.as_str()).expect("legacy unpin"));
    assert!(
        store
            .is_effectively_pinned(second.as_str())
            .expect("scoped pin remains independently owned")
    );
    store.prune_orphan_blobs().expect("prune with scoped pin");
    assert!(store.has(second.as_str()).expect("second exists"));
    assert!(!store.has(first.as_str()).expect("first removed"));
    assert!(!store.has(orphan.as_str()).expect("orphan removed"));

    store
        .clear_pin_scope("execution_bridge_v1")
        .expect("clear scope");
    assert!(
        store
            .list_pin_scope_shards("execution_bridge_v1")
            .expect("list cleared scope")
            .is_empty()
    );
    assert!(
        !store
            .is_effectively_pinned(second.as_str())
            .expect("cleared pin")
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn cas_sha256_roundtrip_and_verify() {
    let dir = temp_dir("cas-sha256");
    let store = LocalCasStore::new_with_hash_algorithm(&dir, HashAlgorithm::Sha256);

    let bytes = b"hello sha256 distfs".to_vec();
    let hash = store.put_bytes(&bytes).expect("put");
    assert!(store.has(&hash).expect("has"));
    assert_eq!(store.get_verified(&hash).expect("verified get"), bytes);

    let blob_path = store.blobs_dir().join(format!("{hash}.blob"));
    fs::write(&blob_path, b"tampered").expect("tamper blob");
    assert!(matches!(
        store.get_verified(&hash),
        Err(WorldError::BlobHashMismatch { .. })
    ));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn cas_transparently_compresses_large_blob_on_disk() {
    let dir = temp_dir("cas-compressed-blob");
    let store = LocalCasStore::new(&dir);

    let bytes = vec![b'a'; 16 * 1024];
    let hash = store.put_bytes(&bytes).expect("put");
    let blob_path = store.blobs_dir().join(format!("{hash}.blob"));
    let disk_bytes = fs::read(blob_path.as_path()).expect("read blob from disk");

    assert!(disk_bytes.starts_with(b"O7CBLOB1"));
    assert!(disk_bytes.len() < bytes.len());
    assert_eq!(store.get(&hash).expect("get"), bytes);
    assert_eq!(store.get_verified(&hash).expect("verified get"), bytes);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn cas_raw_range_honors_a_nonzero_offset_once() {
    let dir = temp_dir("cas-raw-range-offset");
    let store = LocalCasStore::new(&dir);
    let bytes = b"0123456789abcdef".to_vec();
    let hash = store.put_bytes(&bytes).expect("put");
    let blob_path = store.blobs_dir().join(format!("{hash}.blob"));
    // Keep this fixture raw: range reads must not skip after the file seek.
    fs::write(blob_path, &bytes).expect("write raw blob");

    assert_eq!(
        store.get_range(&hash, 4, 5).expect("range"),
        (b"45678".to_vec(), false)
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn cas_compressed_late_ranges_are_stable_for_concurrent_checkpoint_reads() {
    let dir = temp_dir("cas-compressed-range-cache");
    let store = LocalCasStore::new(&dir);
    let bytes = vec![b'z'; 16 * 1024 * 1024];
    let hash = store.put_bytes(&bytes).expect("put compressed blob");
    let offset = 12 * 1024 * 1024;
    assert_eq!(
        store.get_range(&hash, offset, 1024).expect("late range").0,
        bytes[offset as usize..offset as usize + 1024]
    );

    let mut readers = Vec::new();
    for _ in 0..4 {
        let store = store.clone();
        let hash = hash.clone();
        readers.push(std::thread::spawn(move || {
            store
                .get_range(&hash, offset, 1024)
                .expect("concurrent late range")
        }));
    }
    for reader in readers {
        assert_eq!(
            reader.join().expect("reader"),
            (
                bytes[offset as usize..offset as usize + 1024].to_vec(),
                false
            )
        );
    }

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn cas_compressed_cache_rotates_distinct_blobs_without_global_decode_locking() {
    let dir = temp_dir("cas-compressed-range-rotation");
    let store = LocalCasStore::new(&dir);
    let blobs = [b'a', b'b', b'c'].map(|byte| vec![byte; 16 * 1024 * 1024]);
    let hashes: Vec<_> = blobs
        .iter()
        .map(|bytes| store.put_bytes(bytes).expect("put compressed blob"))
        .collect();
    let offset = 12 * 1024 * 1024;
    for (hash, bytes) in hashes.iter().zip(&blobs) {
        assert_eq!(
            store.get_range(hash, offset, 1024).expect("late range").0,
            bytes[offset as usize..offset as usize + 1024]
        );
    }
    // The process-wide FIFO can be changed by other libtests at any time.
    // Its exact order and eviction semantics are covered by the isolated cache test.
    let first = store.clone();
    let first_hash = hashes[1].clone();
    let second = store.clone();
    let second_hash = hashes[2].clone();
    let first_reader = std::thread::spawn(move || first.get_range(&first_hash, offset, 1024));
    let second_reader = std::thread::spawn(move || second.get_range(&second_hash, offset, 1024));
    assert_eq!(
        first_reader
            .join()
            .expect("first reader")
            .expect("first range")
            .0,
        vec![b'b'; 1024]
    );
    assert_eq!(
        second_reader
            .join()
            .expect("second reader")
            .expect("second range")
            .0,
        vec![b'c'; 1024]
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn cas_does_not_misdecode_raw_blob_that_looks_like_compressed_payload() {
    let dir = temp_dir("cas-magic-collision");
    let store = LocalCasStore::new(&dir);

    let mut bytes = b"O7CBLOB1".to_vec();
    bytes.extend_from_slice(&(4_u64).to_le_bytes());
    bytes.extend_from_slice(
        zstd::stream::encode_all(b"evil".as_slice(), 3)
            .expect("encode fake compressed suffix")
            .as_slice(),
    );
    let hash = store.put_bytes(&bytes).expect("put");

    assert_eq!(store.get(&hash).expect("get"), bytes);
    assert_eq!(store.get_verified(&hash).expect("verified get"), bytes);
    store
        .put(&hash, &bytes)
        .expect("same raw magic-prefixed original");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn file_store_write_read_roundtrip() {
    let dir = temp_dir("file-roundtrip");
    let store = LocalCasStore::new(&dir);

    let metadata = store
        .write_file("docs/readme.txt", b"hello distfs file")
        .expect("write");
    assert_eq!(metadata.path, "docs/readme.txt");
    assert_eq!(metadata.size_bytes, 17);
    assert!(!metadata.content_hash.is_empty());
    assert!(metadata.updated_at_ms > 0);

    let loaded = store.read_file("docs/readme.txt").expect("read");
    assert_eq!(loaded, b"hello distfs file");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn file_store_overwrite_updates_hash_and_metadata() {
    let dir = temp_dir("file-overwrite");
    let store = LocalCasStore::new(&dir);

    let first = store.write_file("a/note.txt", b"v1").expect("write first");
    let first_blob_path = store
        .blob_path(first.content_hash.as_str())
        .expect("first blob path");
    assert!(
        first_blob_path.exists(),
        "first blob should exist before overwrite"
    );
    let second = store
        .write_file("a/note.txt", b"v2-data")
        .expect("write second");

    assert_eq!(first.path, second.path);
    assert_ne!(first.content_hash, second.content_hash);
    assert!(second.updated_at_ms >= first.updated_at_ms);
    assert_eq!(second.size_bytes, 7);

    let loaded = store.read_file("a/note.txt").expect("read");
    assert_eq!(loaded, b"v2-data");
    let stat = store
        .stat_file("a/note.txt")
        .expect("stat")
        .expect("exists");
    assert_eq!(stat.content_hash, second.content_hash);
    assert_eq!(stat.size_bytes, 7);
    assert!(
        !first_blob_path.exists(),
        "unreferenced overwrite blob should be pruned immediately"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn file_store_delete_removes_mapping() {
    let dir = temp_dir("file-delete");
    let store = LocalCasStore::new(&dir);

    let written = store
        .write_file("workspace/a.log", b"to-delete")
        .expect("write");
    let blob_path = store
        .blob_path(written.content_hash.as_str())
        .expect("blob path");
    assert!(blob_path.exists(), "blob should exist before delete");
    let removed = store.delete_file("workspace/a.log").expect("delete");
    assert!(removed);
    assert!(store.stat_file("workspace/a.log").expect("stat").is_none());
    assert!(!store.delete_file("workspace/a.log").expect("delete again"));
    assert!(
        !blob_path.exists(),
        "delete should prune the now-unreferenced blob"
    );

    let read_result = store.read_file("workspace/a.log");
    assert!(matches!(
        read_result,
        Err(WorldError::DistributedValidationFailed { .. })
    ));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn file_store_delete_preserves_blob_referenced_by_another_file() {
    let dir = temp_dir("file-delete-shared-blob");
    let store = LocalCasStore::new(&dir);

    let first = store
        .write_file("workspace/a.log", b"shared")
        .expect("write a");
    let second = store
        .write_file("workspace/b.log", b"shared")
        .expect("write b");
    assert_eq!(first.content_hash, second.content_hash);

    let blob_path = store
        .blob_path(first.content_hash.as_str())
        .expect("blob path");
    assert!(blob_path.exists(), "shared blob should exist before delete");

    let removed = store.delete_file("workspace/a.log").expect("delete a");
    assert!(removed);
    assert!(
        store
            .stat_file("workspace/a.log")
            .expect("stat a")
            .is_none()
    );
    assert!(blob_path.exists(), "delete should keep the shared blob");
    assert_eq!(
        store.read_file("workspace/b.log").expect("read b"),
        b"shared"
    );

    let removed = store.delete_file("workspace/b.log").expect("delete b");
    assert!(removed);
    assert!(
        !blob_path.exists(),
        "last reference deletion should prune the blob"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn file_store_delete_repairs_legacy_index_without_ref_counts() {
    let dir = temp_dir("file-delete-legacy-index");
    let store = LocalCasStore::new(&dir);

    let first = store
        .write_file("workspace/a.log", b"shared")
        .expect("write a");
    let second = store
        .write_file("workspace/b.log", b"shared")
        .expect("write b");
    assert_eq!(first.content_hash, second.content_hash);

    let mut legacy_index: serde_json::Value =
        serde_json::from_slice(&fs::read(store.files_index_path()).expect("read index"))
            .expect("parse index");
    legacy_index
        .as_object_mut()
        .expect("index object")
        .remove("content_hash_ref_counts");
    fs::write(
        store.files_index_path(),
        serde_json::to_vec(&legacy_index).expect("serialize legacy index"),
    )
    .expect("write legacy index");

    let blob_path = store
        .blob_path(first.content_hash.as_str())
        .expect("blob path");
    assert!(store.delete_file("workspace/a.log").expect("delete a"));
    assert!(
        blob_path.exists(),
        "legacy index migration should keep the shared blob"
    );
    assert_eq!(
        store.read_file("workspace/b.log").expect("read b"),
        b"shared"
    );

    let repaired_index: serde_json::Value =
        serde_json::from_slice(&fs::read(store.files_index_path()).expect("read repaired index"))
            .expect("parse repaired index");
    assert!(
        repaired_index
            .get("content_hash_ref_counts")
            .and_then(|value| value.get(first.content_hash.as_str()))
            .and_then(|value| value.as_u64())
            .is_some(),
        "mutating a legacy index should persist repaired ref counts"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn file_store_compacts_files_index_json() {
    let dir = temp_dir("file-index-compact");
    let store = LocalCasStore::new(&dir);

    store
        .write_file("docs/readme.txt", b"hello distfs file")
        .expect("write");

    let bytes = fs::read(store.files_index_path()).expect("read files index");
    assert!(
        !bytes.contains(&b'\n'),
        "files index should be written without pretty-print newlines"
    );
    assert!(
        !bytes.windows(2).any(|window| window == b"  "),
        "files index should not contain indentation padding"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn file_store_list_and_stat_return_indexed_entries() {
    let dir = temp_dir("file-list");
    let store = LocalCasStore::new(&dir);

    store.write_file("b/file.txt", b"bbb").expect("write b");
    store.write_file("./a/file.txt", b"aaa").expect("write a");

    let files = store.list_files().expect("list");
    let paths: Vec<String> = files.iter().map(|item| item.path.clone()).collect();
    assert_eq!(
        paths,
        vec!["a/file.txt".to_string(), "b/file.txt".to_string()]
    );

    let stat_a = store
        .stat_file("a/file.txt")
        .expect("stat a")
        .expect("exists");
    assert_eq!(stat_a.size_bytes, 3);
    let bytes = store.read_file("a/file.txt").expect("read a");
    assert_eq!(bytes, b"aaa");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn file_store_rejects_invalid_paths() {
    let dir = temp_dir("file-invalid-path");
    let store = LocalCasStore::new(&dir);

    for invalid in ["", "/", "/root.txt", "..", "../a.txt", "a/../../b"] {
        assert!(matches!(
            store.write_file(invalid, b"bad"),
            Err(WorldError::DistributedValidationFailed { .. })
        ));
        assert!(matches!(
            store.read_file(invalid),
            Err(WorldError::DistributedValidationFailed { .. })
        ));
        assert!(matches!(
            store.delete_file(invalid),
            Err(WorldError::DistributedValidationFailed { .. })
        ));
        assert!(matches!(
            store.stat_file(invalid),
            Err(WorldError::DistributedValidationFailed { .. })
        ));
    }

    let _ = fs::remove_dir_all(&dir);
}

#[path = "lib_if_match_and_compression_tests.rs"]
mod if_match_and_compression_tests;

#[test]
fn normalize_file_path_rejects_backslash_and_nul_bytes() {
    for invalid in [
        "foo\\..\\bar",
        "C:\\Windows\\System32",
        "foo\0bar",
        "\\server\\share",
    ] {
        let err =
            super::normalize_file_path(invalid).expect_err("must reject invalid separator or NUL");
        assert!(matches!(
            err,
            WorldError::DistributedValidationFailed { .. }
        ));
    }
    assert_eq!(
        super::normalize_file_path("a/./b/c.bin").expect("valid relative POSIX path"),
        "a/b/c.bin"
    );
}

#[test]
fn validate_hash_rejects_dot_nul_empty_traversal_and_separators() {
    let dir = temp_dir("validate-hash-guards");
    let store = LocalCasStore::new(&dir);
    for invalid in ["", ".", "..", "a..b", "a/b", "a\\b", "abc\0def", "\0"] {
        assert!(
            matches!(
                super::validate_hash(invalid),
                Err(WorldError::BlobHashInvalid { .. })
            ),
            "expected {invalid:?} to fail validate_hash"
        );
        assert!(
            matches!(store.has(invalid), Err(WorldError::BlobHashInvalid { .. })),
            "expected store.has({invalid:?}) to fail"
        );
    }
    super::validate_hash("deadbeef0123456789abcdef").expect("valid hex digest");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn normalize_file_path_rejects_control_characters() {
    for invalid in [
        "a/b\nc.txt",
        "a/\rb.txt",
        "a/\tb.txt",
        "a/\u{0007}b.txt",
        "a/\u{007f}b.txt",
    ] {
        let err = super::normalize_file_path(invalid)
            .expect_err("control characters in file path must fail");
        assert!(
            matches!(err, WorldError::DistributedValidationFailed { .. }),
            "unexpected error for {invalid:?}: {err:?}"
        );
    }
}
