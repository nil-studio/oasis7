//! Stage S1 persistence primitives; not connected to the active host.
pub mod dedup_table;

#[cfg(test)]
#[path = "../tests/stage_s1_dedup_snapshot_tests.rs"]
mod stage_s1_dedup_snapshot_tests;

pub mod command_wal;
pub mod commit_record;
pub mod crc32c;
pub mod recovery;
pub mod sequencer;
#[cfg(all(test, unix))]
#[path = "../tests/stage_s1_wal_recovery_tests.rs"]
mod stage_s1_wal_recovery_tests;

#[cfg(test)]
#[path = "../tests/stage_s1_wal_backend_tests.rs"]
mod stage_s1_wal_backend_tests;
#[cfg(test)]
#[path = "../tests/stage_s1_wal_codec_tests.rs"]
mod stage_s1_wal_codec_tests;

mod anchored_metadata;
mod anchored_recovery;
pub mod anchored_writer;
mod fence_identity;
mod owned_lock;

mod local_files;

// dark: #8601
mod anchored_cold_read;

// dark: #8601
mod anchored_archive_source;
pub use anchored_archive_source::{SealedWalSegment, SealedWalSegmentInfo};

// dark: #8601
pub mod archive_inventory;

// dark: #8601
mod anchored_checkpoint_seal;

// dark: #8601
pub mod archived_wal_scan;

#[cfg(target_os = "linux")]
mod anchored_local_archive;
