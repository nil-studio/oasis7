//! Signed test-only recovery evidence; no external checkpoint replacement.
use super::*;
use crate::formal_live_recovery_test_support as recovery_test_support;
use oasis7_distfs::controlled_authority::fencing::*;
use oasis7_world_service::formal_read::{FormalReadFencingEvidenceV1, FormalRecoveryReadStepV1};

pub(super) fn empty_recovery_fixture(
    original: &FullSyncCutFixture,
    trust: &oasis7_world_service::client::FormalReadTrustConfigV1,
) -> Result<(FullSyncCutFixture, Vec<FormalReadStepV1>), String> {
    let cut = &original.anchor;
    let next = recovery_test_support::successor(cut.authority(), cut, 2, [101, 102, 103]);
    let seals = [
        recovery_test_support::epoch_seal_with_tail(
            cut.authority(),
            cut,
            2,
            5,
            EndpointRole::Primary,
            SealedTailV1::empty(),
        ),
        recovery_test_support::epoch_seal_with_tail(
            cut.authority(),
            cut,
            2,
            6,
            EndpointRole::Replica,
            SealedTailV1::empty(),
        ),
    ];
    let floor =
        issuer::IssuerAnchorV1::initial(cut.authority().policy()).map_err(|e| e.to_string())?;
    let (raw, _) = recovery_test_support::permission_for_sealed_endpoints(
        cut,
        &trust.initial_trust,
        next,
        RecoveryTailWitnessV1::Empty,
        seals.clone(),
        None,
        &fixtures::key(1),
        &fixtures::key(2),
        floor.clone(),
    )?;
    let verified =
        raw.verify_at_minimum(&trust.initial_trust, cut.initial_certificate(), &floor)?;
    let recovered = cut
        .with_empty_recovery(verified.recovery())
        .map_err(|e| e.to_string())?;
    let step = FormalReadStepV1::Recovery(Box::new(FormalRecoveryReadStepV1 {
        certificate: raw.certificate,
        issuance: raw.issuer_witness,
        fencing: FormalReadFencingEvidenceV1::HealthyPair(Box::new(seals)),
        original_tail: RecoveryTailWitnessV1::Empty,
    }));
    Ok((
        FullSyncCutFixture {
            world: original.world.clone(),
            anchor: recovered,
            material: original.material.clone(),
            proof: original.proof.clone(),
        },
        vec![step],
    ))
}
