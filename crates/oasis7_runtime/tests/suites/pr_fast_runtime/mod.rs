fn pos(x: i64, y: i64) -> oasis7_agent_api::world_action::GeoPos {
    oasis7_agent_api::world_action::GeoPos {
        x_cm: x,
        y_cm: y,
        z_cm: 0,
    }
}

#[path = "../../../src/tests/basic.rs"]
mod basic;

mod audit;
mod capability_effect_receipt_recovery;
mod execution_transaction_kernel;
mod state_serialization;
mod storage_cold_index;
