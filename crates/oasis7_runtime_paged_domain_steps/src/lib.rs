//! Bottom-closed L2 stateless paged-tick domain admission, decision, settlement,
//! incremental fee/clock/allocator/commit steps, and builtin WASM identity manifest verification (#11085).

#[cfg(not(target_arch = "wasm32"))]
pub mod builtin_wasm_identity_manifest;
#[cfg(not(target_arch = "wasm32"))]
pub mod domains;
#[cfg(not(target_arch = "wasm32"))]
pub mod economy_emit;
#[cfg(not(target_arch = "wasm32"))]
pub mod paged_errors;
#[cfg(not(target_arch = "wasm32"))]
pub mod world;

#[cfg(not(target_arch = "wasm32"))]
pub use oasis7_runtime_kernel::{cognition_scheduler, cognition_wake, signer};
#[cfg(not(target_arch = "wasm32"))]
pub use oasis7_world_state::{
    agent_cell::{self, *},
    agent_claims::{self, *},
    agent_state::{self, *},
    audit::{self, *},
    builtin_factory_catalog::{self, *},
    builtin_recipe_catalog::{self, *},
    capability_authorization::{self, *},
    cognition_feedback_contract::{self, *},
    cognition_recovery::{self, *},
    commitment_envelope::{self, *},
    consensus::{self, *},
    durable_effect_outbox::{self, *},
    effect::{self, *},
    error::{self, *},
    events::{self, *},
    formal_retained_history::{self, *},
    gameplay_state::{self, *},
    governance::{self, *},
    institution_escrow::{self, *},
    main_token::{self, *},
    manifest::{self, *},
    modules::{self, *},
    node_points::{self, *},
    policy::{self, *},
    regional_charter_sink,
    reward_asset::{self, *},
    rules::{self, *},
    snapshot::{self, *},
    snapshot_delta::{self, *},
    spatial_beacon_conflict::{self, *},
    standing_policy::{self, *},
    state::{self, *},
    types::{self, *},
    util,
    world_event::{self, *},
    world_rules::{self, *},
};

#[cfg(target_arch = "wasm32")]
pub use oasis7_world_state::agent_state;
