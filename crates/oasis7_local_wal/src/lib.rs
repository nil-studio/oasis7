//! Standalone local WAL primitives crate for Oasis7 Stage S1 persistence.
//!
//! Stage S1 modules are migrated from `oasis7_runtime` in the follow-up cutover PR
//! once `oasis7_local_wal` is registered in the trusted `main` CI scope policy.

/// Crate identity marker used until Stage S1 modules are moved in PR 2/2.
pub const CRATE_NAME: &str = "oasis7_local_wal";

#[cfg(test)]
mod tests {
    use super::CRATE_NAME;

    #[test]
    fn crate_identity_is_non_empty() {
        assert_eq!(CRATE_NAME, "oasis7_local_wal");
    }
}
