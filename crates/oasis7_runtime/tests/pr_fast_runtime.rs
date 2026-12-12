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

    mod economy_factory_lifecycle {
        include!("../src/tests/economy_factory_lifecycle_fixture.rs");
        include!("../src/tests/economy_factory_lifecycle_public_cases.rs");

        mod depreciation_and_maintenance {
            include!("../src/tests/economy_factory_lifecycle/depreciation_and_maintenance.rs");
        }

        mod site_material_authority {
            include!("../src/tests/economy_factory_lifecycle/site_material_authority.rs");
        }

        mod receipts {
            include!("../src/tests/economy_factory_lifecycle/receipts.rs");
        }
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
