#[allow(unused_imports)]
pub(crate) use oasis7_chain_live_services::formal_live_config::*;

#[cfg(unix)]
#[path = "formal_live_read_authorization_config.rs"]
mod read_authorization;
#[cfg(unix)]
#[allow(unused_imports)]
pub(crate) use read_authorization::{FormalLiveReadAuthorizationExt, FormalLiveReadGateExt};

#[cfg(all(test, unix))]
use oasis7_distfs::controlled_authority::formal::{
    VerifiedFormalReadAnchorV1, verify_formal_qualified,
};
#[cfg(all(test, unix))]
use oasis7_world_service::client::FormalReadTrustConfigV1;
#[cfg(all(test, unix))]
use std::path::PathBuf;

#[cfg(all(test, unix))]
#[path = "formal_live_config_tests.rs"]
mod tests;
