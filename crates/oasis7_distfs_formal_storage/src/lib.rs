//! Bottom-closed formal storage, physical durability, full-sync issuer, business pack/retention, and storage shadow layers for Oasis7 DistFS.

pub mod controlled_authority;
pub mod storage_inventory;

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
