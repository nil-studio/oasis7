//! Operational fencing adapters; local directory/file fencing lives in `oasis7_distfs_replicated`.
use crate::controlled_authority::replicated_protocol::EndpointRole;
use ed25519_dalek::SigningKey;
pub use oasis7_distfs_replicated::controlled_authority::fencing::*;
use oasis7_formal_protocol::controlled_authority::fencing::{
    encoding_bytes as bytes, sign_fencing_body as sign,
};
use serde::{Deserialize, Serialize};
#[path = "fencing_remote.rs"]
mod remote;
pub use remote::*;
