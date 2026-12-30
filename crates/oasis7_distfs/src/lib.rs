//! Distributed storage coordination built on the local CAS and pure proof layers.

pub use oasis7_cas::{
    BlobReadReceipt, BlobStore, FileIndexAuditReport, FileIndexManifest, FileIndexManifestRef,
    FileMetadata, FileStore, HashAlgorithm, LocalCasStore, blake3_hex, decode_local_blob_into,
};
pub use oasis7_cas::{
    NodeStorageChallengeStats, STORAGE_CHALLENGE_DEFAULT_ALLOWED_CLOCK_SKEW_MS,
    STORAGE_CHALLENGE_DEFAULT_MAX_SAMPLE_BYTES, STORAGE_CHALLENGE_DEFAULT_TTL_MS,
    STORAGE_CHALLENGE_DEFAULTS_PER_TICK, STORAGE_CHALLENGE_PROOF_KIND_CHUNK_HASH_V1,
    STORAGE_CHALLENGE_VERSION, StorageChallenge, StorageChallengeAdaptivePolicy,
    StorageChallengeProbeConfig, StorageChallengeProbeCursorState, StorageChallengeProbeReport,
    StorageChallengeReceipt, StorageChallengeRequest, storage_challenge_receipt_to_proof_semantics,
    summarize_node_storage_challenge_stats, verify_storage_challenge_receipt,
};
pub mod controlled_authority;
pub use oasis7_distfs_feedback::*;
pub use oasis7_distfs_formal_storage::storage_inventory;
pub use oasis7_distfs_incremental::incremental_page_store;

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;

#[cfg(test)]
mod test_process;

#[cfg(test)]
#[track_caller]
pub(crate) fn assert_nonempty_err<T, E: std::fmt::Debug>(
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
