pub(crate) fn assert_non_empty_debug_err<T, E: std::fmt::Debug>(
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

#[cfg(any(unix, windows))]
pub(crate) fn sample_world_identity() -> crate::WorldIdentity {
    crate::WorldIdentity {
        world_id: "world".into(),
        genesis_digest: "genesis".into(),
    }
}
