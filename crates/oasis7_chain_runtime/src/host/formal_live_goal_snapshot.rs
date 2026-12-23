//! Read the private goal only after proving the historical activation from the
//! current publication. Never send its body to a verifier or consensus queue.
use super::*;
use oasis7_client_api::{
    world_service::{
        LookupIntentRequest,
        participant_discovery::{
            formal_issuer::OwnerLookupV1,
            formal_owner_authority::{FORMAL_GOAL_SNAPSHOT_PATH, FormalGoalSnapshotV1},
        },
        task_context::{GoalExecutionSnapshotV1, TASK_SNAPSHOT_PATH},
    },
    world_service_wire::{AuthenticatedLookup, WorldServicePayloadV1 as BrowserPayload},
};
use oasis7_runtime::service_admission::participant_write::check_unversioned_agent;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Query {
    access: ParticipantOwnerViewRequestV1,
    request: FormalGoalSnapshotV1,
}

impl FormalLiveService {
    pub(in super::super) fn handle_formal_goal_snapshot(&self, body: &[u8]) -> HttpReply {
        let Ok(query) = parse_strict::<Query>(body) else {
            return raw_error(
                FORMAL_GOAL_SNAPSHOT_PATH,
                body,
                "invalid_request",
                "invalid goal snapshot",
                &self.signer,
            );
        };
        self.formal_goal_snapshot(&query).unwrap_or_else(|_| {
            signed_error_with_digest(
                503,
                TASK_SNAPSHOT_PATH,
                authority::request_digest(TASK_SNAPSHOT_PATH, &query.request.snapshot),
                "formal_snapshot_unavailable",
                "current goal snapshot unavailable",
                &self.signer,
            )
        })
    }

    fn formal_goal_snapshot(&self, query: &Query) -> Result<HttpReply, String> {
        let store = self
            .owner_goals
            .as_ref()
            .ok_or("private store unavailable")?;
        let (pin, publication, observed) = self.participant_owner_observation(&query.access)?;
        let request = &query.request;
        request.validate_against(&query.access, &observed)?;
        let world = publication.world();
        let fence = &request.snapshot.request.fence;
        check_unversioned_agent(world, &fence.agent_id)?;
        game_task::validate_task_executor(world, fence, &request.snapshot.subject_public_key)?;
        let active =
            game_task::active_publish(world, &fence.agent_id)?.ok_or("no active publication")?;
        let WorldServicePayloadV1::GameGoalPublish(public) = &active.request.signed_payload else {
            return Err("unexpected activation".into());
        };
        if active.request.deadline_unix_ms.is_some() || active.rejected.is_some() {
            return Err("unsupported activation original".into());
        }
        let lookup = OwnerLookupV1 {
            schema_version: 1,
            publication: request.publication.clone(),
            read: request.read.clone(),
            lookup: AuthenticatedLookup {
                request: LookupIntentRequest {
                    contract_version: active.request.contract_version,
                    key: active.request.correlation.key.clone(),
                },
                original: BrowserPayload::GameGoalPublish(public.clone()),
            },
        };
        // Require a complete business proof for the original activation.
        // Do not infer the activation commit from the current task revision.
        let (reply, _) = self.owner_lookup(&lookup)?;
        let IntentOutcome::Committed { commit, receipt } = reply.outcome else {
            return Err("activation is not committed".into());
        };
        if commit.position != active.committed_height
            || receipt != active.receipt
            || reply.correlation != active.request.correlation
        {
            return Err("activation record differs from verified original".into());
        }
        drop(self.published.guard_owner_enqueue(&pin)?);
        let actor = world
            .state()
            .agents
            .get(&fence.agent_id)
            .ok_or("agent unavailable")?;
        let output = GoalExecutionSnapshotV1 {
            schema_revision: request.snapshot.request.schema_revision,
            control: observed
                .view
                .game_task_control
                .clone()
                .ok_or("task unavailable")?,
            read_commit: observed.version.commit.clone(),
            activation_commit: *commit,
            active_goal: store
                .get_prepared(&public.request)
                .map_err(|_| "private goal unavailable")?,
            actor_observation_schema: "world-agent-state/v1".into(),
            actor_observation: serde_json::to_value(actor).map_err(|e| e.to_string())?,
            provider_authority: None,
            native_authority: Some(world.canonical_native_task_authority(fence)?),
            runtime_binding: world
                .current_cognition_runtime_binding()
                .map_err(|_| "runtime unavailable")?,
            captured_base_binding: world
                .current_cognition_base_binding()
                .map_err(|_| "base unavailable")?,
        };
        request.check_delivery(&observed, &output)?;
        let reply = signed_reply(
            200,
            TASK_SNAPSHOT_PATH,
            &request.snapshot,
            &output,
            &self.signer,
        );
        if !self.runtime_status().ready || reply.body.len() > 2 * 1024 * 1024 {
            return Err("private snapshot unavailable".into());
        }
        drop(self.published.guard_owner_enqueue(&pin)?);
        Ok(reply)
    }
}
