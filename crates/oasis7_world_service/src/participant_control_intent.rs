//! Shared participant command wire, also checked at the Runtime's Frozen
//! boundary. The transport never installs a controller.
pub use oasis7_runtime::service_admission::participant_handover::transaction::frozen::{
    decode, encode, encode_production,
};
