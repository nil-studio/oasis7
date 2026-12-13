//! Domain-independent WASM rule-plan orchestration.
//! No World, Runtime, Executor, governance or persistence ownership.
//! Ports are supplied by the authoritative caller. No active execution is wired.
mod ports;

pub use oasis7_wasm_abi::rule_plan;
pub use ports::*;
