//! Local durability journal, cooperative writer lock, directory fencing, and replicated authority protocol for Oasis7 DistFS.
pub mod controlled_authority;
pub use controlled_authority::{
    ControlledAuthorityLocalJournal, activation, fencing, replicated_protocol,
};
#[cfg(test)]
mod test_process;

#[cfg(test)]
#[track_caller]
pub(crate) fn assert_nonempty_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}
