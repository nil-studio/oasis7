//! Current, bounded owner observation. Authenticate the original JSON read
//! (including its anchor), then use a single pinned World for every check.
//! Never treat a historical proof or an issuer's policy as a current owner.
use super::*;
pub(super) use oasis7_client_api::world_service::participant_discovery::PARTICIPANT_OWNER_VIEW_PATH;
use oasis7_client_api::world_service::{
    ProjectionVersion, VIEW_JSON_PATH,
    participant_discovery::{
        ParticipantOwnerControlResponseV1, ParticipantOwnerControlViewV1,
        ParticipantOwnerViewProfileV1, ParticipantOwnerViewRequestV1,
    },
    private_goal::verify_owner_signature_strict,
};
use oasis7_runtime::service_admission::participant::{account_key, validate_admission};

#[path = "formal_live_owner_goal.rs"]
mod goal;
pub(super) use goal::OWNER_GOAL_PREPARE_PATH;
#[path = "formal_live_goal_snapshot.rs"]
mod goal_snapshot;
pub(super) use oasis7_client_api::world_service::participant_discovery::formal_owner_authority::{
    FORMAL_CONTEXT_LOOKUP_PATH, FORMAL_CONTEXT_PREPARE_PATH, FORMAL_GOAL_SNAPSHOT_PATH,
    FORMAL_TASK_READ_PATH,
};
#[path = "formal_live_owner_submit.rs"]
mod submit;
pub(super) use submit::OWNER_SUBMIT_PATH;

pub(super) fn first_factory_enabled() -> bool {
    [
        "OASIS7_HOSTED_FORMAL_CONTEXT_PREPARE_ENABLED",
        "OASIS7_HOSTED_FORMAL_FIRST_FACTORY_ENABLED",
    ]
    .iter()
    .all(|key| std::env::var(key).as_deref() == Ok("1"))
}

impl FormalLiveService {
    pub(super) fn handle_participant_owner(&self, body: &[u8]) -> HttpReply {
        let path = PARTICIPANT_OWNER_VIEW_PATH;
        let Ok(request) = parse_strict::<ParticipantOwnerViewRequestV1>(body) else {
            return raw_error(
                path,
                body,
                "invalid_request",
                "invalid participant owner request",
                &self.signer,
            );
        };
        self.participant_owner_reply(&request).unwrap_or_else(|_| {
            // Do not reveal the presence of an account, Agent, grant or task.
            signed_error_with_digest(
                503,
                path,
                authority::request_digest(path, &request),
                "formal_participant_unavailable",
                "current participant owner observation unavailable",
                &self.signer,
            )
        })
    }

    fn participant_owner_reply(
        &self,
        request: &ParticipantOwnerViewRequestV1,
    ) -> Result<HttpReply, String> {
        let (pin, _, response) = self.participant_owner_observation(request)?;
        let reply = signed_reply(
            200,
            PARTICIPANT_OWNER_VIEW_PATH,
            request,
            &response,
            &self.signer,
        );
        // Do not publish a reply after the observed cut was replaced, even
        // at an identical height. Reserve room for the identity wrapper.
        let max_bytes =
            if request.response_profile == Some(ParticipantOwnerViewProfileV1::OwnerIndustryV1) {
                240 * 1024
            } else {
                60 * 1024
            };
        if reply.body.len() > max_bytes
            || request
                .read
                .request
                .deadline_unix_ms
                .is_some_and(|end| end <= now_unix_ms())
            || !self.runtime_status().ready
            || !Arc::ptr_eq(&pin, &self.published.pin().map_err(|e| e.to_string())?)
        {
            return Err("owner publication unavailable".into());
        }
        Ok(reply)
    }

    // Reads and first-task admission share the same validated audience, role
    // and current task. The caller must check the pin at the point of use.
    fn participant_owner_observation(
        &self,
        request: &ParticipantOwnerViewRequestV1,
    ) -> Result<
        (
            PinnedReadCut,
            FormalReadPublication,
            ParticipantOwnerControlResponseV1,
        ),
        String,
    > {
        let read = &request.read.request;
        let reader = &request.read.subject_public_key;
        let expired = || {
            read.deadline_unix_ms
                .is_some_and(|end| end <= now_unix_ms())
        };
        read.validate_formal_shape().map_err(|e| e.to_string())?;
        let industry =
            request.response_profile == Some(ParticipantOwnerViewProfileV1::OwnerIndustryV1);
        if (!industry
            && request.response_profile != Some(ParticipantOwnerViewProfileV1::OwnerControlV1))
            || read.world != self.world
            || read.fixed_commit.is_some()
            || read.min_commit.is_some()
            || reader != &request.owner.subject_public_key
            || expired()
            || !self.runtime_status().ready
        {
            return Err("unavailable owner request".into());
        }
        verify_owner_signature_strict(VIEW_JSON_PATH, read, reader, &request.read.signature_hex)?;

        // Reject stale or unauthorized requests before cloning the World or
        // building projections. Holding this pin never locks the publisher.
        let pin = self.published.pin().map_err(|e| e.to_string())?;
        let (current, agent, expected) = {
            let cut = pin.lock().map_err(|_| "owner publication lock")?;
            let expected = anchor_ref(&cut.anchor).map_err(|e| e.to_string())?;
            if read.formal_anchor.as_ref() != Some(&expected) {
                return Err("owner publication changed".into());
            }
            let binding = cut
                .world
                .current_cognition_runtime_binding()
                .map_err(|e| format!("{e:?}"))?;
            validate_admission(
                &cut.world,
                &request.owner,
                &request.admission,
                &binding.branch_id,
                binding.reorg_epoch,
            )?;
            let key = account_key(&request.owner.request)?;
            let participant = cut
                .world
                .capability_revocation_state()
                .participants
                .bindings
                .get(&key)
                .ok_or("participant binding unavailable")?;
            if &participant.owner_public_key != reader
                || read.scope_id != format!("agent:{}", participant.agent_id)
            {
                return Err("owner scope mismatch".into());
            }
            (cut.clone(), participant.agent_id.clone(), expected)
        };

        // Verify inclusion for the actual audience and obtain its canonical
        // commit. Only the bounded control projection leaves the node.
        let publication =
            FormalReadPublication::new(current.anchor, current.world).map_err(|e| e.to_string())?;
        let commit = publication
            .view_at_own_anchor(read, reader)
            .map_err(|e| e.to_string())?
            .version
            .commit;
        let world = publication.world();
        let owner = agent_chat::owner_view(world, &agent)?
            .ok_or("canonical participant owner unavailable")?;
        let task = game_task::current_control(world, &agent)?;
        if let Some(current) = &task {
            let fence = oasis7_agent_api::game::GameTaskFenceV1::from_control(current);
            game_task::validate_task_reader(world, &fence, reader)?;
        }
        let view = ParticipantOwnerControlViewV1 {
            canonical_agent_owner: oasis7_proto::viewer::CanonicalAgentOwnerFenceV1::from(&owner),
            game_task_control: task,
            native_delegation_source_id: industry
                .then(|| {
                    world
                        .current_agent_owner(&agent)
                        .map(|owner| owner.source_id)
                })
                .flatten(),
            native_delegation_authorizations: industry
                .then(|| {
                    world
                        .agent_delegation_authorizations(&agent)
                        .map_err(|e| format!("{e:?}"))
                })
                .transpose()?,
            ordinary_starter: industry.then(|| world.ordinary_starter_status(Some(&agent))),
        };
        let response = ParticipantOwnerControlResponseV1 {
            schema_revision: 1,
            world: self.world.clone(),
            version: ProjectionVersion {
                commit,
                visibility_scope: read.scope_id.clone(),
                projection_revision: authority::request_digest("projection", &view)?,
            },
            logical_tick: world.state().time,
            view,
        };
        response.validate_formal(request, &expected)?;
        Ok((pin, publication, response))
    }
}
