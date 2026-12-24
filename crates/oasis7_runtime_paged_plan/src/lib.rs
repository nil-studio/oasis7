//! Bottom-closed L2 stateless paged-plan, incremental module/scheduler/action physical operators,
//! Stage S1 archived-original primitives, and industrial decision plans (#10829).

#[cfg(not(target_arch = "wasm32"))]
mod native_paged_plan;
#[cfg(not(target_arch = "wasm32"))]
pub mod service_admission;
#[cfg(not(target_arch = "wasm32"))]
pub mod stage_s1;
#[cfg(not(target_arch = "wasm32"))]
pub mod world;

#[cfg(not(target_arch = "wasm32"))]
pub use native_paged_plan::*;

#[cfg(target_arch = "wasm32")]
pub use oasis7_world_state::agent_state;
