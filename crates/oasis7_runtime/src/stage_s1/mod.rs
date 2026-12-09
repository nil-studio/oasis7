//! Stage S1 persistence primitives; re-exported from `oasis7_local_wal`.
pub use oasis7_local_wal::stage_s1::*;

// dark: #8601
pub mod archived_checkpoint_namespace;
// dark: #8601
pub mod archived_originals;
pub mod host_contract;
// dark: #8601
pub mod prepared_original;
pub mod seam;
