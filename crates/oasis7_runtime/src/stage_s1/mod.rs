//! Stage S1 persistence primitives; re-exported from `oasis7_local_wal`.
pub use oasis7_local_wal::stage_s1::*;

// dark: #8601
pub mod archived_checkpoint_namespace;
// dark: #8601
pub mod archived_originals;
pub mod host_contract;
// dark: #8600
pub mod intent_wire;
// dark: #8601
pub mod prepared_original;
pub mod seam;

// dark: #8600
pub mod paid_gameplay {
    pub use crate::world::stage_s1_paid_gameplay::{
        PreparedPaidGameplay, PreparedPaidGroup, PreparedPaidSessionChange,
        PreparedPaidSessionRegistration,
    };
}
