//! Formal storage durability, issuer, and pack layers built on `oasis7_distfs_replicated`.

pub use oasis7_distfs_replicated::controlled_authority::{fencing, replicated_protocol};
pub mod formal;
