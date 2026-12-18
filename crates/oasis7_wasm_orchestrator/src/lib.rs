//! Domain-independent WASM rule-plan orchestration.
//! No World, Runtime, Executor, governance or persistence ownership.
//! Ports are supplied by the authoritative caller. No active execution is wired.
mod batch_planner;
mod column_arena;
mod columns;
mod compiler;
mod graph;
mod group_preparation;
mod logical_budget_arithmetic;
mod parallel_group;
mod ports;
mod resources;
mod schedule;
mod serial_call;
mod serial_group;
mod settlements;
mod terminal_group;
mod terminal_staging;
mod wire_lengths;

pub use batch_planner::*;
pub use column_arena::*;
pub use columns::*;
pub use compiler::*;
pub use graph::*;
pub use group_preparation::*;
pub use logical_budget_arithmetic::*;
pub use oasis7_wasm_abi::rule_plan;
pub use parallel_group::*;
pub use ports::*;
pub use resources::*;
pub use schedule::*;
pub use serial_call::*;
pub use serial_group::*;
pub use settlements::*;
pub use terminal_group::*;
pub use terminal_staging::*;
pub use wire_lengths::*;
