//! Test-only facade for the staged Formal signed-fixture migration.
//! Production crates must not depend on this package outside their explicit
//! test-only boundaries. The authoritative fixture and frozen bytes remain in
//! Formal Protocol until the final cutover.
#![forbid(unsafe_code)]

pub use oasis7_formal_protocol::controlled_authority::formal::test_fixtures as fixtures;
pub use oasis7_formal_protocol::incremental_runtime_history_manifest::FROZEN_GEN_RUNTIME_HISTORY_V1;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn facade_reexports_the_original_signed_fixture_and_frozen_resource() {
        use oasis7_formal_protocol::{
            controlled_authority::formal::{InitialActivationTrustV1, VerifiedFormalReadAnchorV1},
            incremental_runtime_history_manifest as history,
        };

        let (certificate, _, proof, _) = fixtures::initial_with_profile(2);
        let trust = InitialActivationTrustV1 {
            issuer_public_key: fixtures::public(9),
            world: certificate.body.authority.world.clone(),
            initial_state_root: certificate.body.initial_state_root.clone(),
            governing_manifest_digest: certificate.body.governing_manifest_digest.clone(),
            recovery_policy_digest: certificate.body.recovery_policy.digest().unwrap(),
        };
        VerifiedFormalReadAnchorV1::from_initial(&certificate, &trust, &proof).unwrap();
        assert_eq!(
            FROZEN_GEN_RUNTIME_HISTORY_V1.len(),
            history::RUNTIME_HISTORY_MANIFEST_BYTES_V1
        );
        assert_eq!(
            FROZEN_GEN_RUNTIME_HISTORY_V1,
            history::FROZEN_GEN_RUNTIME_HISTORY_V1
        );
    }
}
