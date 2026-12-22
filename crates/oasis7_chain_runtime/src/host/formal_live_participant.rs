//! Current-only participant observations. The public formal proof authenticates
//! a view, not private registry membership. Consumers need the corresponding
//! independently qualified publication to recompute the issuer projection.
use super::*;
pub(super) use oasis7_client_api::world_service::participant_discovery::FORMAL_PARTICIPANT_PATH;
use oasis7_client_api::world_service::participant_discovery::{
    FormalParticipantRequestV1, FormalParticipantResponseV1,
};
use oasis7_world_service::{
    formal_participant_projection::observation, formal_participant_read::same_participant_anchor,
};

impl FormalLiveService {
    pub(super) fn handle_participant(&self, body: &[u8]) -> HttpReply {
        let path = FORMAL_PARTICIPANT_PATH;
        let Ok(request) = parse_strict::<FormalParticipantRequestV1>(body) else {
            return raw_error(
                path,
                body,
                "invalid_request",
                "invalid formal participant request",
                &self.signer,
            );
        };
        let digest = authority::request_digest(path, &request);
        if request
            .verify(
                &self.world,
                &hex::encode(self.signer.verifying_key().to_bytes()),
            )
            .is_err()
        {
            return signed_error_with_digest(
                400,
                path,
                digest,
                "invalid_request",
                "invalid formal participant request",
                &self.signer,
            );
        }
        // Do not disclose account material or internal proof failures in errors.
        self.participant_reply(&request).unwrap_or_else(|_| {
            signed_error_with_digest(
                503,
                path,
                digest,
                "formal_participant_unavailable",
                "current participant observation unavailable",
                &self.signer,
            )
        })
    }

    fn participant_reply(
        &self,
        request: &FormalParticipantRequestV1,
    ) -> FormalReadResult<HttpReply> {
        if !self.runtime_status().ready {
            return Err(FormalReadError::NotReady(
                "formal runtime is not ready".into(),
            ));
        }
        // This verifies history from the signed caller anchor. In particular,
        // the first page of a long advance is never a current vacancy proof.
        let (view, publication) = self.read_view_with_publication(&request.read)?;
        self.require_current_participant_cut(publication.anchor())?;
        let observation =
            observation(&publication, &view, request).map_err(FormalReadError::GrantRejected)?;
        let response = FormalParticipantResponseV1 { view, observation };
        response
            .validate_observation(request)
            .map_err(FormalReadError::Integrity)?;
        let reply = signed_reply(
            200,
            FORMAL_PARTICIPANT_PATH,
            request,
            &response,
            &self.signer,
        );
        // Registry access, proof construction and signing run outside the publisher. A
        // concurrent successor or loss of readiness discards the entire reply.
        self.require_current_participant_cut(publication.anchor())?;
        Ok(reply)
    }

    pub(super) fn require_current_participant_cut(
        &self,
        expected: &VerifiedFormalReadAnchorV1,
    ) -> FormalReadResult<()> {
        // Compare the entire authority context away from the publisher.
        // The final pointer check also rejects a new cut with the same head.
        let pin = self.published.pin()?;
        let actual = pin
            .lock()
            .map_err(|_| FormalReadError::Internal("formal read cut lock poisoned".into()))?
            .anchor
            .clone();
        if !same_participant_anchor(expected, &actual).map_err(FormalReadError::Integrity)?
            || !self.runtime_status().ready
            || !Arc::ptr_eq(&pin, &self.published.pin()?)
        {
            return Err(FormalReadError::NotReady(
                "participant publication changed".into(),
            ));
        }
        Ok(())
    }
}
