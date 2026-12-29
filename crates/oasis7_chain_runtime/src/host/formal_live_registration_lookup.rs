//! Return one compact result after consuming the same formal lookup page as
//! a native client. Each pinned service checks its own complete history.
//! Neither public anchors nor authority over a different Agent permit a read.
use super::*;
use oasis7_client_api::world_service::RequestCorrelation;
pub(in super::super) use oasis7_client_api::world_service::participant_discovery::formal_issuer::{
    OWNER_LOOKUP_PATH, REGISTRATION_LOOKUP_PATH,
};
use oasis7_client_api::world_service::participant_discovery::formal_issuer::{
    OwnerLookupV1, PublicationV1, RegistrationLookupV1,
};
use oasis7_game_client_formal_verifier::formal_business::{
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

    pub(in super::super) fn handle_owner_lookup(&self, body: &[u8]) -> HttpReply {
        let path = OWNER_LOOKUP_PATH;
        let Ok(q) = parse_strict::<OwnerLookupV1>(body) else {
            return raw_error(
                path,
                body,
                "invalid_request",
                "invalid owner operation lookup",
                &self.signer,
            );
        };
        let result = self.owner_lookup(&q);
        if let Ok((outcome, anchor)) = result {
            let reply = signed_reply(200, path, &q, &outcome, &self.signer);
            if reply.body.len() <= 60 * 1024
                && self.require_current_participant_cut(&anchor).is_ok()
            {
                return reply;
            }
        }
        signed_error_with_digest(
            503,
            path,
            authority::request_digest(path, &q),
            "formal_lookup_unavailable",
            "qualified owner operation unavailable",
            &self.signer,
        )
    }

    pub(in super::super) fn owner_lookup(
        &self,
        q: &OwnerLookupV1,
    ) -> Result<
        (
            IntentResponse<serde_json::Value>,
            VerifiedFormalReadAnchorV1,
        ),
        String,
    > {
        use oasis7_client_api::world_service_wire::WorldServicePayloadV1 as BrowserPayload;
        let correlation = q.verify(&self.world)?;
        let original = match &q.lookup.original {
            BrowserPayload::GameTaskCreate(s) => WorldServicePayloadV1::GameTaskCreate(s.clone()),
            BrowserPayload::GameGoalPublish(s) => WorldServicePayloadV1::GameGoalPublish(s.clone()),
            BrowserPayload::Delegation(s) => WorldServicePayloadV1::Delegation(s.clone()),
            BrowserPayload::GameExecutorControl(s) => {
                WorldServicePayloadV1::GameExecutorControl(s.clone())
            }
            BrowserPayload::GameNativeDelegation(s) => {
                WorldServicePayloadV1::GameNativeDelegation(s.clone())
            }
            BrowserPayload::Cognition(_) | BrowserPayload::Scheduler(_) => serde_json::from_value(
                serde_json::to_value(&q.lookup.original).map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?,
            _ => return Err("unsupported owner operation".into()),
        };
        // Validate the current owner, generation and branch without repeating
        // fresh-write checks against an already applied action. Do not hold the
        // publisher lock while authenticating or reading business history.
        let anchor = {
            let pin = self.published.pin().map_err(|e| e.to_string())?;
            let cut = pin.lock().map_err(|_| "owner lookup publication lock")?;
            match &q.lookup.original {
                BrowserPayload::Cognition(_) | BrowserPayload::Scheduler(_) => {
                    use oasis7_client_api::world_service::participant_discovery::formal_owner_authority::executor_fence;
                    let f = executor_fence(&q.lookup.original)?;
                    let current = agent_chat::owner_view(&cut.world, &f.agent_id)?
                        .ok_or("owner history unavailable")?;
                    let binding = cut
                        .world
                        .current_cognition_runtime_binding()
                        .map_err(|_| "executor history unavailable")?;
                    if current.public_key != f.owner_public_key
                        || current.player_id != f.owner_binding
                        || current.canonical_authority.agent_identity_generation
                            != f.owner_generation.0
                        || current.canonical_authority.branch_id != f.branch_id
                        || current.world_id != f.world_id
                        || binding.reorg_epoch != f.reorg_epoch.0
                        || cut.world.chain_resource_manifest().genesis_ref.as_ref()
                            != Some(&f.genesis_digest)
                    {
                        return Err("executor receipt authority changed".into());
                    }
                }
                _ => validate_owner_receipt(&cut.world, &original)?,
            }
            cut.anchor.clone()
        };
        let request = FormalAuthenticatedLookupV1 {
            schema_version: 1,
            lookup: AuthenticatedLookup {
                request: q.lookup.request.clone(),
                original,
            },
            read: q.read.clone(),
        };
        self.verified_browser_receipt(&q.publication, anchor, request, correlation)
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
        let (reply, anchor) =
            self.verified_browser_receipt(&q.publication, anchor, request, correlation)?;
        if let IntentOutcome::Committed { receipt, .. } = &reply.outcome
            && receipt != &serde_json::to_value(binding).map_err(|e| e.to_string())?
        {
            return Err("registration receipt does not match the live binding".into());
        }
        Ok((reply, anchor))
    }

    fn verified_browser_receipt(
        &self,
        publication: &PublicationV1,
        anchor: VerifiedFormalReadAnchorV1,
        request: FormalAuthenticatedLookupV1,
        correlation: RequestCorrelation,
    ) -> Result<
        (
            IntentResponse<serde_json::Value>,
            VerifiedFormalReadAnchorV1,
        ),
        String,
    > {
        self.require_current_participant_cut(&anchor)
            .map_err(|e| e.to_string())?;
        if anchor_ref(&anchor).map_err(|e| e.to_string())? != publication.anchor
            || anchor.checkpoint().digest().map_err(|e| e.to_string())?
                != publication.checkpoint_digest
            || anchor
                .authority()
                .context_digest()
                .map_err(|e| e.to_string())?
                != publication.authority_context
        {
            return Err("formal publication changed".into());
        }
        let page = self.lookup_page(&request).map_err(|e| e.to_string())?;
        // Reconstruct the complete, no-deadline browser request. The proof
        // must match this exact envelope even if the key was reused.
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
                &request.read.subject_public_key,
            )?
        else {
            return Err("business history incomplete".into());
        };
        if !oasis7_world_service::formal_participant_read::same_participant_anchor(
            &anchor,
            verifier.current_anchor(),
        )? {
            return Err("business lookup advanced during verification".into());
        }
        let outcome = verified.into_lookup_reply();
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

// A rotated or revoked delegate cannot act, but the unchanged Owner must
// still be able to recover the exact signed result. Do not re-run fresh
// signer-generation admission against a historical lookup. The caller then
// verifies the original and receipt against the complete business proof.
fn validate_owner_receipt(world: &World, original: &WorldServicePayloadV1) -> Result<(), String> {
    use oasis7_client_api::world_service::private_goal::verify_owner_signature_strict;
    let (agent, signer, owner, generation, world_id, branch) = match original {
        WorldServicePayloadV1::Delegation(s) => {
            let r = &s.request;
            verify_owner_signature_strict(
                "delegation",
                r,
                &s.subject_public_key,
                &s.signature_hex,
            )?;
            (
                &r.agent_id,
                &s.subject_public_key,
                &r.owner_binding,
                r.agent_identity_generation,
                &r.world_id,
                &r.branch_id,
            )
        }
        WorldServicePayloadV1::GameExecutorControl(s) => {
            game_task::verify_executor_control(s)?;
            let f = &s.request.fence;
            let binding = world
                .current_cognition_runtime_binding()
                .map_err(|_| "owner history unavailable")?;
            if f.reorg_epoch.0 != binding.reorg_epoch
                || world.chain_resource_manifest().genesis_ref.as_ref() != Some(&f.genesis_digest)
            {
                return Err("executor receipt history mismatch".into());
            }
            (
                &f.agent_id,
                &s.subject_public_key,
                &f.owner_binding,
                f.owner_generation.0,
                &f.world_id,
                &f.branch_id,
            )
        }
        _ => return payload_authority::validate_lookup_payload(world, original),
    };
    let current = agent_chat::owner_view(world, agent)?.ok_or("owner history unavailable")?;
    if signer != &current.public_key
        || owner != &current.player_id
        || generation != current.canonical_authority.agent_identity_generation
        || branch != &current.canonical_authority.branch_id
        || world_id != &current.world_id
    {
        return Err("owner receipt authority changed".into());
    }
    Ok(())
}
