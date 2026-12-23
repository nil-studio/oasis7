//! Bottom-closed L2 execution kernel, node points accounting, signer admission, durable cognition
//! recovery/retention/scheduling, cognition economy leases/receipts, and zero-World paged-tick operators (#10645).
#[cfg(not(target_arch = "wasm32"))]
include!("native_kernel.rs");
#[cfg(target_arch = "wasm32")]
pub use oasis7_world_state::agent_state;
