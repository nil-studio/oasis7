//! Distributed storage coordination built on the local CAS and pure proof layers.

#[cfg(test)]
pub(crate) use oasis7_cas::LocalCasStore;
pub use oasis7_cas::{
    FileStore, StorageChallengeAdaptivePolicy, StorageChallengeProbeConfig,
    StorageChallengeProbeCursorState, StorageChallengeProbeReport, blake3_hex,
    decode_local_blob_into,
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
