//! Stage S1 persistence primitives; not connected to the active host.
pub mod dedup_table;
pub mod seam;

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

pub mod host_contract;
pub mod snapshot_source;
#[cfg(all(test, unix))]
#[path = "../tests/stage_s1_snapshot_source_tests.rs"]
mod stage_s1_snapshot_source_tests;
