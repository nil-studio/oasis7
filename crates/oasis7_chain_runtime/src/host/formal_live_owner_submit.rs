//! Ordinary submission and the scoped participant adapter. The role
//! proof is local admission context, never a second consensus payload.
use super::*;

pub(in super::super) const OWNER_SUBMIT_PATH: &str = "/v1/world/formal-owner-submit";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OwnerSubmit {
    access: ParticipantOwnerViewRequestV1,
    submit: SubmitIntentRequest<WorldServicePayloadV1>,
}

impl FormalLiveService {
    pub(in super::super) fn handle_submit(&self, body: &[u8]) -> HttpReply {
        let request: SubmitIntentRequest<WorldServicePayloadV1> = match parse_strict(body) {
            Ok(request) => request,
            Err(error) => {
                return raw_error(SUBMIT_PATH, body, "invalid_request", &error, &self.signer);
            }
        };
        let digest = authority::request_digest(SUBMIT_PATH, &request);
        match self.submit(request, body, None) {
            Ok(response) => {
                signed_reply_with_digest(200, SUBMIT_PATH, digest, &response, &self.signer)
            }
            Err((status, code, message)) => {
                signed_error_with_digest(status, SUBMIT_PATH, digest, code, &message, &self.signer)
            }
        }
    }

    pub(in super::super) fn handle_owner_submit(&self, body: &[u8]) -> HttpReply {
        let Ok(q) = parse_strict::<OwnerSubmit>(body) else {
            return raw_error(
                OWNER_SUBMIT_PATH,
                body,
                "invalid_request",
                "invalid owner submission",
                &self.signer,
            );
        };
        // Preserve the browser request that the ordinary Node and the
        // qualified original-lookup verifier both expect, without the grant.
        let Ok(original) = serde_json::to_vec(&q.submit) else {
            return raw_error(
                OWNER_SUBMIT_PATH,
                body,
                "invalid_request",
                "invalid owner intent",
                &self.signer,
            );
        };
        let digest = authority::request_digest(SUBMIT_PATH, &q.submit);
        // Validate the full publication before taking the shared admission
        // lock. submit rechecks its identity while inserting into the queue.
        let result = match &q.submit.signed_payload {
            _ if q.access.response_profile
                != Some(ParticipantOwnerViewProfileV1::OwnerControlV1) =>
            {
                Err("expected owner control access".into())
            }
            WorldServicePayloadV1::Cognition(_) | WorldServicePayloadV1::Scheduler(_)
                if first_factory_enabled() =>
            {
                self.owner_executor_cut(&q.access, &q.submit)
            }
            WorldServicePayloadV1::Delegation(_)
            | WorldServicePayloadV1::GameExecutorControl(_)
            | WorldServicePayloadV1::GameNativeDelegation(_) => {
                self.owner_setup_cut(&q.access, &q.submit)
            }
            WorldServicePayloadV1::GameGoalPublish(goal) if q.submit.deadline_unix_ms.is_none() => {
                self.owner_goal_cut(&q.access, goal)
            }
            _ => self.owner_task_cut(&q.access, &q.submit),
        }
        .and_then(|owner| {
            self.submit(q.submit, &original, Some(owner))
                .map_err(|(_, _, message)| message)
        });
        match result {
            Ok(received) => {
                signed_reply_with_digest(200, SUBMIT_PATH, digest, &received, &self.signer)
            }
            // An unsuccessful forward may already be in the Node queue.
            // Only the original lookup may report a terminal disposition.
            Err(_) => signed_error_with_digest(
                503,
                SUBMIT_PATH,
                digest,
                "formal_task_unavailable",
                "check the original task outcome",
                &self.signer,
            ),
        }
    }

    fn owner_executor_cut(
        &self,
        access: &ParticipantOwnerViewRequestV1,
        submit: &SubmitIntentRequest<WorldServicePayloadV1>,
    ) -> Result<(PublishedReadCut, PinnedReadCut), String> {
        use oasis7_agent_api::world_action::{Action, MaterialLedgerId};
        use oasis7_client_api::world_service::participant_discovery::formal_owner_authority;
        if access.read.request.deadline_unix_ms.is_some() || submit.deadline_unix_ms.is_some() {
            return Err("recoverable executor original required".into());
        }
        let (pin, publication, observed) = self.participant_owner_observation(access)?;
        let payload = serde_json::from_value(
            serde_json::to_value(&submit.signed_payload).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        formal_owner_authority::validate_executor_write(&observed, &payload)?;
        let fence = formal_owner_authority::executor_fence(&payload)?;
        let world = publication.world();
        let executor = &fence
            .executor_binding
            .as_ref()
            .ok_or("missing executor")?
            .executor_public_key;
        game_task::validate_task_executor(world, fence, executor)?;
        if let WorldServicePayloadV1::Cognition(s) = &submit.signed_payload {
            let claim = world.ordinary_starter_status(Some(&fence.agent_id)).claim;
            let valid = match (&s.request.action, claim) {
                (Action::WorldRule { .. }, None) => true,
                (Action::BuildFactory { site_id, spec, .. }, Some(c)) => {
                    site_id == &c.site_id && spec.factory_id == c.factory_id
                }
                (
                    Action::TransferMaterial {
                        to_ledger: MaterialLedgerId::Site(site),
                        ..
                    },
                    Some(c),
                ) => site == &c.site_id,
                (
                    Action::ScheduleRecipe {
                        factory_id,
                        recipe_id,
                        ..
                    },
                    Some(c),
                ) => factory_id == &c.factory_id && recipe_id == &c.recipe_id,
                _ => false,
            };
            if !valid {
                return Err("action outside starter claim".into());
            }
        }
        let (anchor, world) = publication.into_verified_cut();
        Ok((PublishedReadCut { anchor, world }, pin))
    }

    fn owner_setup_cut(
        &self,
        access: &ParticipantOwnerViewRequestV1,
        submit: &SubmitIntentRequest<WorldServicePayloadV1>,
    ) -> Result<(PublishedReadCut, PinnedReadCut), String> {
        use oasis7_client_api::world_service::participant_discovery::formal_owner_authority;
        if access.read.request.deadline_unix_ms.is_some() || submit.deadline_unix_ms.is_some() {
            return Err("executor setup requires a recoverable original".into());
        }
        let (pin, publication, response) = self.participant_owner_observation(access)?;
        formal_owner_authority::validate_setup(&response, &submit.signed_payload)?;
        if let WorldServicePayloadV1::Delegation(change) = &submit.signed_payload
            && publication
                .world()
                .capability_revocation_state()
                .agent_signer_delegations
                .contains_key(&change.request.agent_id)
        {
            return Err("executor signer already established".into());
        }
        // submit authenticates the live delegate, rechecks participant write
        // authority and holds the publication pin across queue insertion.
        let (anchor, world) = publication.into_verified_cut();
        Ok((PublishedReadCut { anchor, world }, pin))
    }

    pub(in super::super) fn owner_task_cut(
        &self,
        access: &ParticipantOwnerViewRequestV1,
        submit: &SubmitIntentRequest<WorldServicePayloadV1>,
    ) -> Result<(PublishedReadCut, PinnedReadCut), String> {
        let WorldServicePayloadV1::GameTaskCreate(task) = &submit.signed_payload else {
            return Err("only task creation is supported".into());
        };
        // The formal browser lookup reconstructs the exact no-deadline
        // envelope. Never admit an original that it could not verify.
        if task.subject_public_key != access.read.subject_public_key
            || access.read.request.scope_id != format!("agent:{}", task.request.agent_id)
            || access.read.request.deadline_unix_ms.is_some()
            || submit.deadline_unix_ms.is_some()
        {
            return Err("unexpected owner submission context".into());
        }
        let (pin, publication, response) = self.participant_owner_observation(access)?;
        if response.view.game_task_control.is_some() {
            return Err("participant already has a task".into());
        }
        let (anchor, world) = publication.into_verified_cut();
        Ok((PublishedReadCut { anchor, world }, pin))
    }
}

impl PublishedReadState {
    pub(in super::super) fn guard_owner_enqueue(
        &self,
        expected: &PinnedReadCut,
    ) -> Result<std::sync::MutexGuard<'_, Option<PinnedReadCut>>, String> {
        let current = self.current.lock().map_err(|_| "publication unavailable")?;
        if current
            .as_ref()
            .is_none_or(|cut| !Arc::ptr_eq(cut, expected))
        {
            return Err("owner publication changed".into());
        }
        Ok(current)
    }
}
