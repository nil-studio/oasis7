//! Test-only signed Formal fixtures instantiated from the single source owner.
//! Production crates must not depend on this package outside their explicit
//! test-only boundaries.
#![forbid(unsafe_code)]

pub use oasis7_formal_fixture_source::FROZEN_GEN_RUNTIME_HISTORY_V1;
use oasis7_formal_protocol::{
    controlled_authority, incremental_execution, incremental_history, incremental_state,
    native_environment,
};
pub mod snapshot;
pub mod fixtures {
    oasis7_formal_fixture_source::define_fixtures!(crate);
}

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
            oasis7_formal_fixture_source::FROZEN_GEN_RUNTIME_HISTORY_V1
        );
        assert_eq!(
            blake3::hash(FROZEN_GEN_RUNTIME_HISTORY_V1)
                .to_hex()
                .as_str(),
            "ffc0e98cb457c19c444bb7077776e4ed0dc114fe234f79dba454e55615f37cfe"
        );
        let manifest =
            history::RuntimeHistoryManifestV1::from_canonical_bytes(FROZEN_GEN_RUNTIME_HISTORY_V1)
                .unwrap();
        assert_eq!(
            manifest.canonical_bytes().unwrap(),
            *FROZEN_GEN_RUNTIME_HISTORY_V1
        );
    }
}
