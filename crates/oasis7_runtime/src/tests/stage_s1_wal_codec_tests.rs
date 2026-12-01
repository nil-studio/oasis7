#[test]
fn wal_record_dual_roots_and_bounds() {
    use crate::stage_s1::commit_record::CommitRecord;
    let record = CommitRecord {
        deterministic_time_ms: 5,
        expected_state_root: [1; 32],
        expected_receipts_root: [2; 32],
        original_events: vec![3, 4],
        original_receipts: vec![5],
    };
    let bytes = record.encode().unwrap();
    let decoded = CommitRecord::decode(&bytes).unwrap();
    assert_eq!(decoded.original_events, vec![3, 4]);
    assert!(decoded.verify_roots([1; 32], [2; 32]).is_ok());
    assert!(decoded.verify_roots([1; 32], [9; 32]).is_err());
    for len in 0..bytes.len() {
        assert!(CommitRecord::decode(&bytes[..len]).is_err());
    }
}

#[test]
fn wal_crc32c_castagnoli_standard_vector() {
    assert_eq!(crate::stage_s1::crc32c::crc32c(&[b"123456789"]), 0xe3069283);
}
