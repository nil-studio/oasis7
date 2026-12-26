//! Stage S1 persistence primitives; re-exported from `oasis7_local_wal`.
pub use oasis7_local_wal::stage_s1::*;

// dark: #8601
pub use oasis7_runtime_paged_plan::stage_s1::archived_checkpoint_namespace;
// dark: #8601
pub use oasis7_runtime_paged_plan::stage_s1::archived_originals;
pub use oasis7_runtime_paged_plan::stage_s1::host_contract;
// dark: #8600
pub mod intent_wire;
// dark: #8601
pub use oasis7_runtime_paged_plan::stage_s1::prepared_original;
pub use oasis7_runtime_paged_plan::stage_s1::seam;

// dark: #8600
pub mod paid_gameplay {
    pub use crate::world::stage_s1_paid_gameplay::{
        PreparedPaidGameplay, PreparedPaidGroup, PreparedPaidSessionChange,
        PreparedPaidSessionRegistration,
    };
}

mod factory_history;
#[cfg(target_os = "linux")]
pub mod local_archive;
pub use factory_history::FactoryHistory;
