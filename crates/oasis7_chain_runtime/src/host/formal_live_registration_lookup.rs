//! Return one compact result after consuming the same formal lookup page as
//! a native client. Each pinned service checks its own complete history.
//! Neither public anchors nor authority over a different Agent permit a read.
use super::*;
pub(in super::super) use oasis7_client_api::world_service::participant_discovery::formal_issuer::REGISTRATION_LOOKUP_PATH;
use oasis7_client_api::world_service::participant_discovery::formal_issuer::RegistrationLookupV1;
use oasis7_game_client::formal_business::{
    FormalBusinessPageVerification, verify_formal_business_outcome_page,
};
use oasis7_world_projection::WorldServiceProjection;

impl FormalLiveService {
    pub(in super::super) fn handle_registration_lookup(&self, body: &[u8]) -> HttpReply {
        let path = REGISTRATION_LOOKUP_PATH;
        let Ok(q) = parse_strict::<RegistrationLookupV1>(body) else {
            return raw_error(
                path,
                body,
                "invalid_request",
                "invalid registration lookup",
                &self.signer,
            );
        };
        let result = self.registration_lookup(&q);
        if let Ok((outcome, anchor)) = result {
            let reply = signed_reply(200, path, &q, &outcome, &self.signer);
            if self.require_current_participant_cut(&anchor).is_ok() {
                return reply;
            }
        }
        signed_error_with_digest(
            503,
            path,
            authority::request_digest(path, &q),
            "formal_lookup_unavailable",
            "qualified registration unavailable",
            &self.signer,
        )
    }

    fn registration_lookup(
        &self,
        q: &RegistrationLookupV1,
    ) -> Result<
        (
            IntentResponse<serde_json::Value>,
            VerifiedFormalReadAnchorV1,
        ),
        String,
    > {
        let correlation = q.verify(&self.world)?;
        let oasis7_client_api::world_service_wire::WorldServicePayloadV1::GameParticipantRegister {
            owner,
            admission,
        } = &q.lookup.original
        else {
            return Err("registration required".into());
        };
        let key = oasis7_world_service::participant::account_key(&owner.request)?;
        let (anchor, binding) = self.published.observe(|cut| {
            let binding = cut
                .world
                .capability_revocation_state()
                .participants
                .bindings
                .get(&key)
                .ok_or("no current registration")?;
            if q.read.request.scope_id != format!("agent:{}", binding.agent_id)
                || binding.owner_public_key != q.read.subject_public_key
                || agent_authority::owner_public_key(&cut.world, &binding.agent_id)?
                    != q.read.subject_public_key
            {
                return Err("registration owner changed".into());
            }
            Ok((cut.anchor.clone(), binding.clone()))
        })?;
        self.require_current_participant_cut(&anchor)
            .map_err(|e| e.to_string())?;
        if anchor_ref(&anchor).map_err(|e| e.to_string())? != q.publication.anchor
            || anchor.checkpoint().digest().map_err(|e| e.to_string())?
                != q.publication.checkpoint_digest
            || anchor
                .authority()
                .context_digest()
                .map_err(|e| e.to_string())?
                != q.publication.authority_context
        {
            return Err("registration publication changed".into());
        }
        let request = FormalAuthenticatedLookupV1 {
            schema_version: 1,
            lookup: AuthenticatedLookup {
                request: q.lookup.request.clone(),
                original: WorldServicePayloadV1::GameParticipantRegister {
                    owner: owner.clone(),
                    admission: admission.clone(),
                },
            },
            read: q.read.clone(),
        };
        let page = self.lookup_page(&request).map_err(|e| e.to_string())?;
        // Admission renewal leaves the correlation unchanged. Reconstruct the
        // exact original browser envelope so a renewed proof cannot substitute.
        let original = SubmitIntentRequest {
            contract_version: WORLD_SERVICE_CONTRACT_VERSION,
            correlation: correlation.clone(),
            deadline_unix_ms: None,
            signed_payload: request.lookup.original,
        };
        let mut verifier = FormalReadVerifier::new(&self.trust.initial_trust, anchor.clone())?;
        let FormalBusinessPageVerification::Complete(verified) =
            verify_formal_business_outcome_page::<WorldServiceProjection>(
                &mut verifier,
                &page,
                &original,
                &q.read.subject_public_key,
            )?
        else {
            return Err("registration history incomplete".into());
        };
        if !oasis7_world_service::formal_participant_read::same_participant_anchor(
            &anchor,
            verifier.current_anchor(),
        )? {
            return Err("registration lookup advanced during verification".into());
        }
        let outcome = verified.into_lookup_reply();
        if let IntentOutcome::Committed { receipt, .. } = &outcome
            && receipt != &serde_json::to_value(binding).map_err(|e| e.to_string())?
        {
            return Err("registration receipt does not match the live binding".into());
        }
        let reply = IntentResponse {
            contract_version: WORLD_SERVICE_CONTRACT_VERSION,
            gameplay_submit_tick: None,
            terminal_recovery_authority: None,
            formal_profile: Some(FormalReadProfileV1::controlled()),
            execution_evidence_scope: None,
            correlation,
            outcome,
        };
        reply
            .validate(&original.correlation)
            .map_err(|e| e.to_string())?;
        Ok((reply, anchor))
    }
}
