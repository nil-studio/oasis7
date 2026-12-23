//! Two pinned services, three issuer-only operations. No peer address comes
//! from the wire. The verifier maintains its own World, trust and history.
//! Neither a public view nor two free-standing signatures prove absence.
use super::*;
pub(super) use oasis7_client_api::world_service::participant_discovery::formal_issuer::{
    PIN_PATH, QUALIFY_PATH, SEAL_PATH,
};
use oasis7_client_api::world_service::{
    SignedServiceResponse,
    participant_discovery::{
        FORMAL_PARTICIPANT_PATH, FormalParticipantResponseV1,
        formal_issuer::{
            OriginalV1, PinRequestV1, PublicationV1, QualificationV1, SealV1, verify_reply,
        },
    },
};
use oasis7_world_service::{
    formal_participant_projection::observation,
    formal_participant_read::{same_participant_anchor, verify_at_publication},
};

type Anchor = VerifiedFormalReadAnchorV1;
type Reply<T> = Result<(T, Anchor), String>;

pub(super) fn pin(anchor: &Anchor) -> Result<PublicationV1, String> {
    Ok(PublicationV1 {
        anchor: anchor_ref(anchor).map_err(|e| e.to_string())?,
        checkpoint_digest: anchor.checkpoint().digest().map_err(|e| e.to_string())?,
        authority_context: anchor
            .authority()
            .context_digest()
            .map_err(|e| e.to_string())?,
    })
}

impl FormalLiveService {
    pub(super) fn handle_participant_issuer(&self, path: &str, body: &[u8]) -> HttpReply {
        match path {
            PIN_PATH => self.issuer_reply(PIN_PATH, body, Self::pin_issuer_publication),
            SEAL_PATH => self.issuer_reply(SEAL_PATH, body, Self::seal_primary_read),
            QUALIFY_PATH => self.issuer_reply(QUALIFY_PATH, body, Self::qualify_primary_read),
            _ => raw_error(
                path,
                body,
                "invalid_request",
                "unknown issuer operation",
                &self.signer,
            ),
        }
    }

    pub(super) fn issuer_reply<Q: DeserializeOwned + Serialize, T: Serialize>(
        &self,
        path: &str,
        body: &[u8],
        respond: fn(&Self, &Q) -> Reply<T>,
    ) -> HttpReply {
        let Ok(q) = parse_strict::<Q>(body) else {
            return raw_error(
                path,
                body,
                "invalid_request",
                "invalid issuer request",
                &self.signer,
            );
        };
        if let Ok((payload, current)) = respond(self, &q) {
            let reply = signed_reply(200, path, &q, &payload, &self.signer);
            if self.require_current_participant_cut(&current).is_ok() {
                return reply;
            }
        }
        signed_error_with_digest(
            503,
            path,
            authority::request_digest(path, &q),
            "formal_participant_unavailable",
            "current participant observation unavailable",
            &self.signer,
        )
    }

    fn issuer_cut(&self, service: &str, issuer: &str) -> Result<FormalReadPublication, String> {
        if service != hex::encode(self.signer.verifying_key().to_bytes())
            || !self.runtime_status().ready
        {
            return Err("wrong or unavailable issuer service".into());
        }
        // Reject arbitrary self-signed callers before any copy or replay.
        self.published.observe(|cut| {
            if cut
                .world
                .capability_revocation_state()
                .participants
                .policy
                .as_ref()
                .is_none_or(|p| p.issuer_public_key != issuer)
            {
                return Err("participant issuer unavailable".into());
            }
            Ok(())
        })?;
        let current = self.published.current()?;
        let cut =
            FormalReadPublication::new(current.anchor, current.world).map_err(|e| e.to_string())?;
        let policy = cut
            .world()
            .capability_revocation_state()
            .participants
            .policy
            .as_ref()
            .ok_or("no participant policy")?;
        if policy.issuer_public_key != issuer || !policy.registry_complete {
            return Err("participant issuer changed".into());
        }
        Ok(cut)
    }

    fn pin_issuer_publication(
        &self,
        signed: &SignedReadRequest<PinRequestV1>,
    ) -> Reply<PublicationV1> {
        PinRequestV1::verify(signed, &self.world, &self.trust.checkpoint_digest)?;
        let q = &signed.request;
        let current = self.issuer_cut(&q.verifier, &signed.subject_public_key)?;
        let anchor = current.anchor().clone();
        let publication = pin(&anchor)?;
        publication.check_previous(q.previous.as_ref())?;
        self.history.verify_governance_history(&anchor)?;
        self.verify_issuer_history(q, current)?;
        Ok((publication, anchor))
    }

    // Each page must advance the independently verified origin. Intermediate
    // pages are never returned to the issuer. Only a verified final publication
    // can become the next durable cursor in the issuer's transaction.
    fn verify_issuer_history(
        &self,
        request: &PinRequestV1,
        current: FormalReadPublication,
    ) -> Result<(), String> {
        let started = Instant::now();
        let trusted = self.trust.verified_anchor()?;
        let fixed = pin(&trusted)?;
        let origin = request.previous.as_ref().unwrap_or(&fixed);
        origin.check_previous(Some(&fixed))?;
        let live = current.anchor().clone();
        let target = pin(&live)?;
        target.check_previous(Some(origin))?;
        if origin == &target {
            return Ok(());
        }
        let mut from = self
            .history
            .origin_publication(&origin.anchor)
            .map_err(|e| e.to_string())?;
        if &pin(from.anchor())? != origin {
            return Err("participant history starts elsewhere".into());
        }
        let mut verifier =
            FormalReadVerifier::new(&self.trust.initial_trust, from.anchor().clone())?;
        let mut remaining = Some(current);
        loop {
            if started.elapsed() >= HTTP_CONNECTION_TIMEOUT {
                return Err("participant history deadline".into());
            }
            // Reserve space for recovery and activation steps in each page.
            let width = MAX_FORMAL_HISTORY_STEPS / 2;
            let distance = live
                .head()
                .record()
                .position
                .checked_sub(from.anchor().head().record().position)
                .ok_or("participant history is ahead")?;
            let to = if distance > width as u64 {
                self.history
                    .forward_publication(from.anchor(), &live, width)
                    .map_err(|e| e.to_string())?
            } else {
                remaining.take().ok_or("missing final participant page")?
            };
            let advance = to
                .anchor()
                .head()
                .record()
                .position
                .checked_sub(from.anchor().head().record().position)
                .ok_or("participant history regressed")?;
            if advance != distance.min(width as u64) || advance == 0 {
                return Err("participant history page did not advance".into());
            }
            let history = self
                .history
                .history_page(from.anchor(), to.anchor(), MAX_FORMAL_HISTORY_STEPS)
                .map_err(|e| e.to_string())?;
            if history.schema_version != 1
                || history.steps.is_empty()
                || history.steps.len() > MAX_FORMAL_HISTORY_STEPS
            {
                return Err("invalid participant history page".into());
            }
            let probe = authority::sign_read_request(
                VIEW_PATH,
                ReadWorldViewRequest {
                    observation_nonce: Some(request.nonce.clone()),
                    formal_anchor: Some(verifier.anchor_ref()?),
                    contract_version: WORLD_SERVICE_CONTRACT_VERSION,
                    world: self.world.clone(),
                    scope_id: "public".into(),
                    min_commit: None,
                    fixed_commit: None,
                    deadline_unix_ms: None,
                },
                &hex::encode(self.signer.to_bytes()),
            )?;
            let service = FormalCommittedReadService::new(self.trust.initial_trust.clone(), to)
                .map_err(|e| e.to_string())?;
            let response = service
                .read(&probe, &from, &history)
                .map_err(|e| e.to_string())?;
            oasis7_world_projection::formal_read::verify_view(
                &mut verifier,
                &response,
                &probe.request,
                &probe.subject_public_key,
            )?;
            if !same_participant_anchor(verifier.current_anchor(), service.publication().anchor())?
            {
                return Err("participant history page disagrees".into());
            }
            if remaining.is_none() {
                return Ok(());
            }
            from = service.into_publication();
        }
    }

    fn original_cut(
        &self,
        original: &OriginalV1,
        service: &str,
    ) -> Result<FormalReadPublication, String> {
        original.verify(&self.world, &self.trust.checkpoint_digest)?;
        let cut = self.issuer_cut(service, &original.challenge.subject_public_key)?;
        if pin(cut.anchor())? != original.publication.payload {
            return Err("participant publication changed".into());
        }
        Ok(cut)
    }

    fn seal_primary_read(&self, original: &OriginalV1) -> Reply<SealV1> {
        let current = self.original_cut(original, &original.challenge.request.primary)?;
        let request = &original.request;
        let view = current
            .view_at_own_anchor(&request.read.request, &request.read.subject_public_key)
            .map_err(|e| e.to_string())?;
        let observation = observation(&current, &view, request)?;
        let response = FormalParticipantResponseV1 { view, observation };
        response.validate_observation(request)?;
        let signed = authority::sign_service_response(
            FORMAL_PARTICIPANT_PATH,
            authority::request_digest(FORMAL_PARTICIPANT_PATH, request)?,
            response,
            &hex::encode(self.signer.to_bytes()),
        )?;
        Ok((
            SealV1 {
                observation: signed.payload.observation,
                response_signature: signed.signature_hex,
            },
            current.anchor().clone(),
        ))
    }

    fn qualify_primary_read(&self, q: &QualificationV1) -> Reply<PublicationV1> {
        let keys = &q.original.challenge.request;
        verify_reply(SEAL_PATH, &q.original, &q.seal, &keys.primary)?;
        let current = self.original_cut(&q.original, &keys.verifier)?;
        // Reconstruct the exact signed envelope on the independent World.
        // Only the compact observation and seal cross the loopback links.
        let request = &q.original.request;
        let view = current
            .view_at_own_anchor(&request.read.request, &request.read.subject_public_key)
            .map_err(|e| e.to_string())?;
        let response = SignedServiceResponse {
            request_digest: authority::request_digest(FORMAL_PARTICIPANT_PATH, request)?,
            payload: FormalParticipantResponseV1 {
                view,
                observation: q.seal.payload.observation.clone(),
            },
            signature_hex: q.seal.payload.response_signature.clone(),
        };
        let verifier =
            FormalReadVerifier::new(&self.trust.initial_trust, current.anchor().clone())?;
        verify_at_publication(verifier, &current, request, &response, &keys.primary)?;
        Ok((pin(current.anchor())?, current.anchor().clone()))
    }
}
