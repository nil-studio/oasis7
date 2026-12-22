//! Current-cut verification for a consumer with independently qualified World
//! material. A remote caller with only the public projection must fail closed.
use crate::{
    formal_participant_projection::observation,
    formal_read::{FormalReadVerifier, verify_view},
    formal_read_service::FormalReadPublication,
    projection::WorldServiceProjection,
};
use oasis7_client_api::world_service::{
    SignedServiceResponse, WorldIdentity,
    participant_discovery::{
        FORMAL_PARTICIPANT_PATH, FormalParticipantObservationV1, FormalParticipantRequestV1,
        FormalParticipantResponseV1,
    },
    private_goal::verify_owner_signature_strict,
    request_digest,
};

use oasis7_formal_protocol::controlled_authority::formal::VerifiedFormalReadAnchorV1;

/// The compact wire selector omits recovery context. Even an identical
/// authority definition can be active in another recovery window.
pub fn same_participant_anchor(
    a: &VerifiedFormalReadAnchorV1,
    b: &VerifiedFormalReadAnchorV1,
) -> Result<bool, String> {
    Ok(a.head().head() == b.head().head()
        && a.head().finalizing_authority_id() == b.head().finalizing_authority_id()
        && a.initial_certificate() == b.initial_certificate()
        && a.authority().authority_id().map_err(|e| e.to_string())?
            == b.authority().authority_id().map_err(|e| e.to_string())?
        && a.authority().context_digest().map_err(|e| e.to_string())?
            == b.authority().context_digest().map_err(|e| e.to_string())?)
}

/// The caller supplies the original fresh request, a verifier seeded from its
/// own trusted history, and the independently obtained current publication.
/// Neither a service-supplied anchor nor a saved observation qualifies a cut.
/// Consume the verifier by value so rejection cannot advance a shared cursor.
///
/// Success is scoped to this publication. Before issuing, recheck freshness
/// and apply the separate issuer-side account and reservation transaction.
pub fn verify_at_publication(
    mut verifier: FormalReadVerifier,
    publication: &FormalReadPublication,
    request: &FormalParticipantRequestV1,
    response: &SignedServiceResponse<FormalParticipantResponseV1<WorldServiceProjection>>,
    trusted_service_public_key: &str,
) -> Result<FormalParticipantObservationV1, String> {
    let anchor = publication.anchor();
    let world = &anchor.head().record().world;
    request.verify(
        &WorldIdentity {
            world_id: world.world_id.clone(),
            genesis_digest: world.genesis_digest.clone(),
        },
        trusted_service_public_key,
    )?;
    if request.read.request.formal_anchor.as_ref() != Some(&verifier.anchor_ref()?)
        || response.request_digest != request_digest(FORMAL_PARTICIPANT_PATH, request)?
    {
        return Err("formal participant origin or original request mismatch".into());
    }
    let payload = &response.payload;
    verify_owner_signature_strict(
        FORMAL_PARTICIPANT_PATH,
        &(&response.request_digest, payload),
        trusted_service_public_key,
        &response.signature_hex,
    )?;
    payload.validate_observation(request)?;
    let proved = verify_view(
        &mut verifier,
        &payload.view,
        &request.read.request,
        &request.read.subject_public_key,
    )?;
    if proved.commit().head() != anchor.head().head()
        || !same_participant_anchor(proved.read_anchor(), anchor)?
    {
        return Err("formal participant proof does not reach the current publication".into());
    }
    // The public leaf does not commit to each private account. Compare the
    // entire attached result, including absence, against the rooted registry.
    let expected = observation(publication, &payload.view, request)?;
    if expected != payload.observation {
        return Err("formal participant observation differs from the qualified registry".into());
    }
    Ok(expected)
}
