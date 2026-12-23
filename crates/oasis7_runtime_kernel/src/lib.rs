//! Bottom-closed L2 execution kernel, node points accounting, signer admission, durable cognition
//! recovery/retention/scheduling, cognition economy leases/receipts, and zero-World paged-tick operators (#10645).

#[cfg(not(target_arch = "wasm32"))]
pub mod builtin_wasm_materializer;
#[cfg(not(target_arch = "wasm32"))]
pub mod chain_resource;
#[cfg(not(target_arch = "wasm32"))]
pub mod cognition {
    pub use oasis7_world_state::cognition::*;
}
#[cfg(not(target_arch = "wasm32"))]
pub mod cognition_recovery;
#[cfg(not(target_arch = "wasm32"))]
pub mod cognition_retention;
#[cfg(not(target_arch = "wasm32"))]
pub mod cognition_scheduler;
#[cfg(not(target_arch = "wasm32"))]
pub mod cognition_wake;
#[cfg(not(target_arch = "wasm32"))]
pub mod gameplay;
#[cfg(not(target_arch = "wasm32"))]
pub mod major_world_event;
#[cfg(not(target_arch = "wasm32"))]
pub mod module_source_compiler;
#[cfg(not(target_arch = "wasm32"))]
pub mod module_store;
#[cfg(not(target_arch = "wasm32"))]
mod native_kernel;
#[cfg(not(target_arch = "wasm32"))]
pub mod node_points;
#[cfg(not(target_arch = "wasm32"))]
pub mod node_points_runtime;
#[cfg(not(target_arch = "wasm32"))]
pub mod operability;
#[cfg(not(target_arch = "wasm32"))]
pub mod rules;
#[cfg(not(target_arch = "wasm32"))]
pub mod signer;
#[cfg(not(target_arch = "wasm32"))]
pub mod world;

#[cfg(not(target_arch = "wasm32"))]
pub use native_kernel::*;
#[cfg(target_arch = "wasm32")]
pub use oasis7_world_state::agent_state;
