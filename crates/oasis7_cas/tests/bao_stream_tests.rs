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
