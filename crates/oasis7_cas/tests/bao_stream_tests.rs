use oasis7_cas::bao_stream::*;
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
    assert!(writer.finish().is_err());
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
    assert!(writer.push_chunk(&[4; 99], &[]).is_err());
    assert!(writer.finish().is_err());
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
    assert!(
        store
            .has_verified_blob_with_len(&cid, data.len() as u32 - 1)
            .is_err()
    );
    assert!(!store.has_verified_blob_with_len(&[0; 32], 1).unwrap());
    drop(writer);
    std::fs::remove_dir_all(root).unwrap();
}
#[test]
fn extreme_length_is_rejected_before_creating_staging() {
    let staging = path();
    assert!(BaoVerifiedStreamWriter::new(staging.clone(), [0; 32], [0; 32], u64::MAX).is_err());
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
    assert!(writer.publish(&store, "staging").is_err());
    assert!(!store.blobs_dir().exists());
    drop(writer);
    std::fs::remove_dir_all(root).unwrap();
}
