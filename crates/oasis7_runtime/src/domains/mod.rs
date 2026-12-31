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

// An internal row binding, never an activation grant. Implementations must
// borrow or copy fixed data, use allocation-free serializers and retain no
// control handle. The host supplies the admitted artifact and call limits.
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    feature = "wasmtime"
))]
pub(crate) trait SystemDecision {
    const MODULE: &'static str;
    const VERSION: &'static str;
    const ORIGIN: &'static str;
    type Input: serde::Serialize;
    type Output;

    fn time(&self) -> u64;
    fn input(&self) -> Self::Input;
    fn accept(self, output: &oasis7_wasm_abi::ModuleOutput) -> Option<Self::Output>;
}
