//! Complete runtime contracts without the full library test harness.
#![cfg(not(target_arch = "wasm32"))]

pub use oasis7_runtime::*;

mod tests {
    fn pos(x: i64, y: i64) -> oasis7_agent_api::world_action::GeoPos {
        oasis7_agent_api::world_action::GeoPos {
            x_cm: x,
            y_cm: y,
            z_cm: 0,
        }
    }

    mod basic {
        include!("../src/tests/basic.rs");
    }

    mod effects {
        include!("../src/tests/effects.rs");
    }

    mod audit {
        include!("suites/pr_fast_runtime/audit.rs");
    }

    mod capability_effect_receipt_recovery {
        include!("suites/pr_fast_runtime/capability_effect_receipt_recovery.rs");
    }

    mod execution_transaction_kernel {
        include!("suites/pr_fast_runtime/execution_transaction_kernel.rs");
    }

    mod state_serialization {
        include!("suites/pr_fast_runtime/state_serialization.rs");
    }

    mod storage_cold_index {
        include!("suites/pr_fast_runtime/storage_cold_index.rs");
    }
}
