//! Local durability prerequisite and formal durability engine for Oasis7 DistFS.

pub use oasis7_distfs_replicated::controlled_authority::{
    ControlledAuthorityLocalJournal, activation, replicated_protocol,
};
#[path = "formal/fencing.rs"]
pub mod fencing;
pub mod formal;
pub use oasis7_formal_protocol::controlled_authority::proof;
pub use oasis7_formal_protocol::controlled_authority::*;
