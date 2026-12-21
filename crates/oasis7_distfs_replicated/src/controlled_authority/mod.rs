//! Local durability prerequisite, cooperative writer lock, local directory fencing, and replicated protocol.

pub mod activation;
pub mod fencing;
mod journal;
pub use oasis7_formal_protocol::controlled_authority::proof;
pub mod replicated_protocol;
mod storage;
pub mod writer_lock;
pub use journal::ControlledAuthorityLocalJournal;
pub use oasis7_formal_protocol::controlled_authority::*;
#[cfg(test)]
mod tests;
