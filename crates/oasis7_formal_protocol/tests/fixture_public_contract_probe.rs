//! One-shot public-only fixture extraction feasibility probe. Do not merge.
#[allow(dead_code)]
#[path = "../src/controlled_authority/formal/test_fixtures.rs"]
mod fixture;

#[test]
fn public_protocol_boundary_constructs_and_verifies_same_signed_history() {
    let setup = fixture::incremental::setup();
    assert_eq!(
        setup.authority.definition().world.world_id,
        setup.config.world_id
    );
    assert_eq!(
        setup.commit.record().runtime_manifest_digest,
        setup.certificate.body.runtime_manifest_digest
    );
    assert_eq!(
        setup.commit.record().artifact_roots,
        setup.proof.decision.record.artifact_roots
    );
    let (_, authority, proof, verified) = fixture::initial();
    assert_eq!(
        verified.record().record_id().unwrap(),
        proof.decision.record.record_id().unwrap()
    );
    assert_eq!(
        verified.record().original_authority_id,
        authority.authority_id().unwrap()
    );
}
