use oasis7_cas::{BlobStore, bao_stream::*};
use std::sync::atomic::{AtomicU64, Ordering};
fn path() -> std::path::PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    std::env::temp_dir().join(format!(
        "o7-bao-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ))
}
#[test]
fn two_chunks_verify_standard_cid_and_remove_staging() {
    let data = vec![17; BAO_CHUNK_BYTES + 1];
    let left = leaf_hash(0, &data[..BAO_CHUNK_BYTES]);
    let right = leaf_hash(1, &data[BAO_CHUNK_BYTES..]);
    let staging = path();
    let mut writer = BaoVerifiedStreamWriter::new(
        staging.clone(),
        *blake3::hash(&data).as_bytes(),
        parent_hash(left, right),
        data.len() as u64,
    )
    .unwrap();
    writer
        .push_chunk(&data[..BAO_CHUNK_BYTES], &[right])
        .unwrap();
    assert_bao_stream_err(writer.finish(), "writer.finish()");
    assert!(!staging.exists());
    drop(writer);
    let mut writer = BaoVerifiedStreamWriter::new(
        staging.clone(),
        *blake3::hash(&data).as_bytes(),
        parent_hash(left, right),
        data.len() as u64,
    )
    .unwrap();
    writer
        .push_chunk(&data[..BAO_CHUNK_BYTES], &[right])
        .unwrap();
    writer
        .push_chunk(&data[BAO_CHUNK_BYTES..], &[left])
        .unwrap();
    assert_eq!(std::fs::read(writer.finish().unwrap()).unwrap(), data);
    drop(writer);
    assert!(!staging.exists());
}
#[test]
fn corrupt_chunk_and_wrong_cid_never_finish() {
    let data = vec![3; 99];
    let staging = path();
    let mut writer =
        BaoVerifiedStreamWriter::new(staging.clone(), [0; 32], leaf_hash(0, &data), 99).unwrap();
    assert_bao_stream_err(
        writer.push_chunk(&[4; 99], &[]),
        "writer.push_chunk(&[4; 99], &[])",
    );
    assert_bao_stream_err(writer.finish(), "writer.finish()");
    assert!(!staging.exists());
    drop(writer);
    let staging = path();
    let mut writer =
        BaoVerifiedStreamWriter::new(staging.clone(), [0; 32], leaf_hash(0, &data), 99).unwrap();
    // Valid chunk proof alone must never substitute for the independent CID.
    writer.push_chunk(&data, &[]).unwrap();
    assert_bao_stream_err(writer.finish(), "writer.finish()");
    assert!(!staging.exists());
}

#[test]
fn publish_is_pinned_and_compatible_with_existing_cas() {
    use oasis7_cas::BlobStore;
    let root = path();
    let store = oasis7_cas::LocalCasStore::new(&root);
    let data = vec![17; BAO_CHUNK_BYTES + 1];
    let cid = *blake3::hash(&data).as_bytes();
    let left = leaf_hash(0, &data[..BAO_CHUNK_BYTES]);
    let right = leaf_hash(1, &data[BAO_CHUNK_BYTES..]);
    let staging = root.join("upload.tmp");
    std::fs::create_dir_all(&root).unwrap();
    let mut writer =
        BaoVerifiedStreamWriter::new(staging, cid, parent_hash(left, right), data.len() as u64)
            .unwrap();
    writer
        .push_chunk(&data[..BAO_CHUNK_BYTES], &[right])
        .unwrap();
    writer
        .push_chunk(&data[BAO_CHUNK_BYTES..], &[left])
        .unwrap();
    writer.publish(&store, "staging").unwrap();
    let hash = blake3::Hash::from(cid).to_hex().to_string();
    assert_eq!(store.get_verified(&hash).unwrap(), data);
    assert_eq!(store.put_bytes(&data).unwrap(), hash);
    writer.publish(&store, "staging").unwrap();
    assert!(store.is_effectively_pinned(&hash).unwrap());
    assert!(
        store
            .pin_verified_blob_if_present(&cid, data.len() as u32, "presign")
            .unwrap()
    );
    assert!(
        store
            .has_verified_blob_with_len(&cid, data.len() as u32)
            .unwrap()
    );
    assert_bao_stream_err(
        store.has_verified_blob_with_len(&cid, data.len() as u32 - 1),
        "store .has_verified_blob_with_len(&cid, data.len() as u32 - 1)",
    );
    assert!(!store.has_verified_blob_with_len(&[0; 32], 1).unwrap());
    drop(writer);
    std::fs::remove_dir_all(root).unwrap();
}
#[test]
fn extreme_length_is_rejected_before_creating_staging() {
    let staging = path();
    assert_bao_stream_err(
        BaoVerifiedStreamWriter::new(staging.clone(), [0; 32], [0; 32], u64::MAX),
        "BaoVerifiedStreamWriter::new(staging.clone(), [0; 32], [0; 32], u64::MAX",
    );
    assert!(!staging.exists());
}

#[test]
fn sha256_store_rejected_before_namespace_publication() {
    let root = path();
    std::fs::create_dir_all(&root).unwrap();
    let store = oasis7_cas::LocalCasStore::new_with_hash_algorithm(
        &root,
        oasis7_cas::HashAlgorithm::Sha256,
    );
    let data = b"hello";
    let cid = *blake3::hash(data).as_bytes();
    let mut writer = BaoVerifiedStreamWriter::new(
        root.join("staging"),
        cid,
        leaf_hash(0, data),
        data.len() as u64,
    )
    .unwrap();
    writer.push_chunk(data, &[]).unwrap();
    assert_bao_stream_err(
        writer.publish(&store, "staging"),
        "writer.publish(&store, \"staging\")",
    );
    assert!(!store.blobs_dir().exists());
    drop(writer);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn failed_publish_removes_only_its_new_pin() {
    for existing_pin in [false, true] {
        let root = path();
        let store = oasis7_cas::LocalCasStore::new(&root);
        let bytes = b"verified publication";
        let hash = store.put_bytes(bytes).unwrap();
        let cid = *blake3::hash(bytes).as_bytes();
        let pin = store.pin_scope_shard_path("failed-upload", &hash).unwrap();
        if existing_pin {
            store
                .replace_pin_scope_shard(
                    "failed-upload",
                    &hash,
                    &std::collections::BTreeSet::from([hash.clone()]),
                )
                .unwrap();
        }
        // An existing corrupt object fails the final create-if-absent branch.
        std::fs::write(root.join("blobs").join(format!("{hash}.blob")), b"corrupt").unwrap();
        let mut writer =
            BaoVerifiedStreamWriter::new(path(), cid, leaf_hash(0, bytes), bytes.len() as u64)
                .unwrap();
        writer.push_chunk(bytes, &[]).unwrap();
        assert_bao_stream_err(
            writer.publish(&store, "failed-upload"),
            "writer.publish(&store, \"failed-upload\")",
        );
        assert_eq!(pin.exists(), existing_pin);
        if existing_pin {
            store
                .verify_pin_scope_shard(
                    "failed-upload",
                    &hash,
                    &std::collections::BTreeSet::from([hash.clone()]),
                )
                .unwrap();
        }
        drop(writer);
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn legacy_normalization_verifies_before_atomic_replacement() {
    use std::io::Write;
    let root = path();
    let store = oasis7_cas::LocalCasStore::new(&root);
    let data = vec![7; BAO_CHUNK_BYTES + 1];
    let hash = store.put_bytes(&data).unwrap();
    let cid = *blake3::hash(&data).as_bytes();
    let mut legacy = b"O7CBLOB1".to_vec();
    legacy.extend_from_slice(&(data.len() as u64).to_le_bytes());
    legacy.extend_from_slice(hash.as_bytes());
    let mut encoder = zstd::stream::write::Encoder::new(&mut legacy, 3).unwrap();
    encoder.write_all(&data).unwrap();
    encoder.finish().unwrap();
    let destination = store.blobs_dir().join(format!("{hash}.blob"));
    std::fs::write(&destination, &legacy).unwrap();
    assert_bao_stream_err(
        store.has_verified_blob_with_len(&cid, data.len() as u32),
        "store .has_verified_blob_with_len(&cid, data.len() as u32)",
    );
    assert!(
        store
            .normalize_legacy_blob(&cid, data.len() as u32)
            .unwrap()
    );
    assert_eq!(store.get_verified(&hash).unwrap(), data);
    assert!(
        store
            .pin_verified_blob_if_present(&cid, data.len() as u32, "migrated")
            .unwrap()
    );
    legacy[16] ^= 1;
    std::fs::write(&destination, &legacy).unwrap();
    assert_bao_stream_err(
        store.normalize_legacy_blob(&cid, data.len() as u32),
        "store .normalize_legacy_blob(&cid, data.len() as u32)",
    );
    assert_eq!(std::fs::read(&destination).unwrap(), legacy);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn raw_magic_prefixes_remain_verified_and_bad_compressed_headers_rejected() {
    for bytes in [
        b"O7CBLOB1".to_vec(),
        [b"O7CBLOB1".as_slice(), &[9; 100]].concat(),
    ] {
        let root = path();
        let store = oasis7_cas::LocalCasStore::new(&root);
        let hash = store.put_bytes(&bytes).unwrap();
        let cid = *blake3::hash(&bytes).as_bytes();
        assert!(
            store
                .pin_verified_blob_if_present(&cid, bytes.len() as u32, "magic")
                .unwrap()
        );
        assert_eq!(store.get_verified(&hash).unwrap(), bytes);
        std::fs::remove_dir_all(root).unwrap();
    }
    let root = path();
    let store = oasis7_cas::LocalCasStore::new(&root);
    let bytes = vec![5; 2048];
    let hash = store.put_bytes(&bytes).unwrap();
    let cid = *blake3::hash(&bytes).as_bytes();
    let file = store.blobs_dir().join(format!("{hash}.blob"));
    let mut corrupt = std::fs::read(&file).unwrap();
    assert!(corrupt.starts_with(b"O7CBLOB1"));
    corrupt[16] ^= 1;
    std::fs::write(&file, &corrupt).unwrap();
    assert_bao_stream_err(
        store.pin_verified_blob_if_present(&cid, bytes.len() as u32, "bad"),
        "store .pin_verified_blob_if_present(&cid, bytes.len() as u32, \"bad\")",
    );
    assert_eq!(std::fs::read(&file).unwrap(), corrupt);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn new_put_matches_the_bounded_online_reader_and_survives_gc_under_pin() {
    let root = path();
    let store = oasis7_cas::LocalCasStore::new(&root);
    let bytes = vec![7; BAO_CHUNK_BYTES + 1];
    let hash = store.put_bytes(&bytes).unwrap();
    let cid = *blake3::hash(&bytes).as_bytes();
    assert!(
        std::fs::read(store.blobs_dir().join(format!("{hash}.blob")))
            .unwrap()
            .starts_with(b"O7CBLOB1")
    );
    let left = leaf_hash(0, &bytes[..BAO_CHUNK_BYTES]);
    let right = leaf_hash(1, &bytes[BAO_CHUNK_BYTES..]);
    let mut duplicate = BaoVerifiedStreamWriter::new(
        root.join("duplicate"),
        cid,
        parent_hash(left, right),
        bytes.len() as u64,
    )
    .unwrap();
    duplicate
        .push_chunk(&bytes[..BAO_CHUNK_BYTES], &[right])
        .unwrap();
    duplicate
        .push_chunk(&bytes[BAO_CHUNK_BYTES..], &[left])
        .unwrap();
    // The put-created compressed destination forces AlreadyExists decoding.
    duplicate.publish(&store, "compressed-existing").unwrap();
    drop(duplicate);
    assert!(
        store
            .has_verified_blob_with_len(&cid, bytes.len() as u32)
            .unwrap()
    );
    assert!(
        store
            .pin_verified_blob_if_present(&cid, bytes.len() as u32, "online-new-put")
            .unwrap()
    );
    store.prune_orphan_blobs().unwrap();
    assert_eq!(store.get_verified(&hash).unwrap(), bytes);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn public_string_publish_rejects_managed_scopes_before_finish_or_namespace_changes() {
    use oasis7_cas::verified_retention::VerifiedAssetScope;
    use oasis7_proto::memory_budget::MemoryBudget;
    for complete in [true, false] {
        let root = path();
        let store = oasis7_cas::LocalCasStore::new(&root);
        let budget = MemoryBudget::new(8 << 20, 0).unwrap();
        let scope = VerifiedAssetScope::create_new(store.clone(), &budget, [2; 16]).unwrap();
        let manifest = root.join(format!(".orthogonal-leases-{}", hex::encode([2; 16])));
        let before = std::fs::read(&manifest).unwrap();
        let data = b"managed string escape";
        let cid = *blake3::hash(data).as_bytes();
        let mut writer = BaoVerifiedStreamWriter::new(
            root.join("upload"),
            cid,
            leaf_hash(0, data),
            data.len() as u64,
        )
        .unwrap();
        if complete {
            writer.push_chunk(data, &[]).unwrap();
        }
        for name in [
            format!("orthogonal-verified-{}", hex::encode([2; 16])),
            "OrThOgOnAl-VeRiFiEd-unrecognized".into(),
        ] {
            let error = writer.publish(&store, &name).unwrap_err();
            assert!(
                matches!(error, oasis7_proto::world_error::WorldError::DistributedValidationFailed { reason }
                if reason == "private verified scope requires its owner")
            );
            assert!(!store.has(&hex::encode(cid)).unwrap());
            assert!(store.list_pin_scope_shards(&name).unwrap().is_empty());
            assert_eq!(std::fs::read(&manifest).unwrap(), before);
        }
        // Rejection must precede finish: an incomplete writer remains usable.
        if !complete {
            writer.push_chunk(data, &[]).unwrap();
        }
        writer.publish(&store, "ordinary-staging").unwrap();
        assert_eq!(store.get_verified(&hex::encode(cid)).unwrap(), data);
        assert_eq!(std::fs::read(manifest).unwrap(), before);
        drop(writer);
        drop(scope);
        assert_eq!(budget.used(), 0);
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn public_string_existing_pin_rejects_managed_scopes_before_decode_or_io() {
    let root = path();
    let store = oasis7_cas::LocalCasStore::new(&root);
    let name = "ORTHOGONAL-VERIFIED-private";
    let check = |cid: &[u8; 32], len| {
        let error = store
            .pin_verified_blob_if_present(cid, len, name)
            .unwrap_err();
        assert!(
            matches!(error, oasis7_proto::world_error::WorldError::DistributedValidationFailed { reason }
            if reason == "private verified scope requires its owner")
        );
    };
    check(&[0; 32], 1);
    assert!(!root.exists());
    let data = b"existing managed string escape";
    let cid = *blake3::hash(data).as_bytes();
    store.put_bytes(data).unwrap();
    check(&cid, data.len() as u32);
    let target = store.blobs_dir().join(format!("{}.blob", hex::encode(cid)));
    std::fs::write(&target, b"invalid frame").unwrap();
    check(&cid, data.len() as u32);
    assert_eq!(std::fs::read(target).unwrap(), b"invalid frame");
    assert!(store.list_pin_scope_shards(name).unwrap().is_empty());
    std::fs::remove_dir_all(root).unwrap();
}

fn assert_bao_stream_err<T, E: std::fmt::Debug>(result: std::result::Result<T, E>, context: &str) {
    let Err(err) = result else {
        panic!("expected Bao stream verification rejection ({context}), got Ok");
    };
    assert!(
        !format!("{err:?}").is_empty(),
        "{context}: empty error debug"
    );
}
