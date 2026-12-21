//! Local durability journal, cooperative writer lock, directory fencing, and replicated authority protocol for Oasis7 DistFS.
pub mod controlled_authority;
pub use controlled_authority::{
    ControlledAuthorityLocalJournal, activation, fencing, replicated_protocol,
};
#[cfg(test)]
mod test_process;
