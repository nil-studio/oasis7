//! Bounded-context domain coordination modules for `oasis7_runtime`.
//!
//! Pure state reducers remain in `oasis7_world_state`; each domain module here
//! coordinates multi-slice staging and produces [`crate::SubsystemDelta`]s installed
//! through [`crate::RootInstallContext`].

pub mod capability_authz;
#[cfg(all(test, feature = "wasmtime"))]
#[path = "../../tests/unit/decision_guest.rs"]
pub(crate) mod decision_guest;
pub mod industrial;
pub mod institutions;
pub mod module_lifecycle;
pub(crate) mod monetary;
pub mod peacetime_coordination_adapter;
