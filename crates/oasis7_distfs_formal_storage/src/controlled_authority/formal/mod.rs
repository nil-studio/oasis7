//! Formal full-sync issuer, physical storage durability, business pack/retention, and storage shadow engine.

mod maintenance_encoding;
pub use super::fencing;
pub use activation::*;
pub use business_history::*;
pub use durable_set_activation::*;
pub use durable_set_bootstrap::*;
pub use durable_set_install::*;
pub use durable_set_transition::*;
pub use frozen::*;
pub use oasis7_formal_protocol::controlled_authority::formal::business_index;
use oasis7_formal_protocol::controlled_authority::formal::{
    activation, business_history, crypto, durable_set_activation, durable_set_bootstrap,
    durable_set_install, durable_set_transition, frozen, proof, record, recovery,
    recovery_bootstrap, types,
};
pub use proof::*;
pub use record::*;
pub use recovery::*;
pub use recovery_bootstrap::*;
pub use types::*;

#[doc(hidden)]
pub mod business_pack;
#[doc(hidden)]
pub mod business_retention;
pub mod full_sync_issuer;
pub mod issuer;
#[doc(hidden)]
pub mod physical;
pub mod storage_shadow;

pub use full_sync_issuer::DurableFullSyncIssuerV2;
pub use physical::FormalPhysicalReclaimReport;
#[cfg(unix)]
pub use physical::{PhysicalReadWorkV1, read_unknown_length_durable_v1};
pub use storage_shadow::{
    FormalStorageShadowOptions, FormalStorageShadowProgress, FormalStorageShadowReport,
    FormalStorageShadowSession, advance_formal_storage_shadow,
    advance_formal_storage_shadow_with_session, build_formal_storage_shadow,
    build_formal_storage_shadow_optimized, build_formal_storage_shadow_with_options,
};

#[cfg(test)]
mod tests {
    pub(crate) use oasis7_formal_fixture_support::fixtures::{
        alternate_recovery_fixture, recovery_fixture,
    };
}
