//! Domain-independent WASM rule-plan orchestration.
//! No World, Runtime, Executor, governance or persistence ownership.
//! Ports are supplied by the authoritative caller. No active execution is wired.
mod batch_planner;
mod column_arena;
mod group_preparation;
mod ports;
mod terminal_group;
mod terminal_staging;
mod wire_lengths;

pub use oasis7_wasm_abi::rule_plan;
pub use batch_planner::*;
pub use column_arena::*;
pub use group_preparation::*;
pub use ports::*;
pub use terminal_group::*;
pub use terminal_staging::*;
pub use wire_lengths::*;
