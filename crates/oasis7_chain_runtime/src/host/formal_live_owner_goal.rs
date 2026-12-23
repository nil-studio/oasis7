//! First-goal adapter. The private proposal and salt stay on the primary.
//! Consensus receives only the existing signed public publication request.
use super::*;
use oasis7_agent_api::game::{GameGoalPublishV1, GameTaskControlV1, GameTaskStatusV1};
use oasis7_runtime::service_admission::participant_write::check_unversioned_agent;
use oasis7_world_service::{
    private_goal_prepare::SignedGoalPrepareV1, private_goal_read::GOAL_PREPARE_PATH,
};

pub(in super::super) const OWNER_GOAL_PREPARE_PATH: &str = "/v1/world/formal-owner-goal-prepare";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OwnerPrepare {
    access: ParticipantOwnerViewRequestV1,
    prepare: SignedGoalPrepareV1,
}

impl FormalLiveService {
    // Do not inherit a private store configured for a different API by default.
    pub(crate) fn with_configured_owner_goals(
        mut self,
        config: &crate::formal_live_config::FormalLiveConfigV1,
    ) -> Result<Self, String> {
        match std::env::var_os("OASIS7_HOSTED_FORMAL_GOAL_ENABLED").as_deref() {
            None => return Ok(self),
            Some(value) if value == "0" => return Ok(self),
            Some(value) if value == "1" => {}
            _ => return Err("expected 0 or 1 for formal goal support".into()),
        }
        let mut roots = vec![
            config.writer_directory.as_path(),
            config.node_keypair_directory.as_path(),
            config.writer_key_file.as_path(),
            config.formal_read_trust_file.as_path(),
        ];
        roots.extend(
            [
                config.approved_initial_file.as_deref(),
                config.recovery_permission_file.as_deref(),
                config.recovery_issuer_minimum_file.as_deref(),
                config.recovery_origin_history_directory.as_deref(),
            ]
            .into_iter()
            .flatten(),
        );
        self.owner_goals = Some(
            crate::world_service_api::private_goal::configured_store(config.status_bind, &roots)?
                .ok_or("formal owner goals require a dedicated private directory and key")?,
        );
        Ok(self)
    }

    pub(in super::super) fn handle_owner_goal_prepare(&self, body: &[u8]) -> HttpReply {
        let Ok(q) = parse_strict::<OwnerPrepare>(body) else {
            return raw_error(
                OWNER_GOAL_PREPARE_PATH,
                body,
                "invalid_request",
                "invalid owner proposal",
                &self.signer,
            );
        };
        self.prepare_first_goal(&q).unwrap_or_else(|_| {
            signed_error_with_digest(
                503,
                GOAL_PREPARE_PATH,
                authority::request_digest(GOAL_PREPARE_PATH, &q.prepare),
                "formal_goal_unavailable",
                "owner goal unavailable",
                &self.signer,
            )
        })
    }

    fn first_goal_context(
        &self,
        access: &ParticipantOwnerViewRequestV1,
        agent: &str,
        signer: &str,
    ) -> Result<(PinnedReadCut, FormalReadPublication, GameTaskControlV1), String> {
        if access.response_profile != Some(ParticipantOwnerViewProfileV1::OwnerControlV1)
            || signer != access.read.subject_public_key
            || access.read.request.scope_id != format!("agent:{agent}")
            || access.read.request.deadline_unix_ms.is_some()
        {
            return Err("owner goal context mismatch".into());
        }
        let (pin, publication, role) = self.participant_owner_observation(access)?;
        let task = role.view.game_task_control.ok_or("owner task missing")?;
        check_unversioned_agent(publication.world(), agent)?;
        game_task::ensure_task_not_closed(publication.world(), &task.task_id)?;
        if task.owner_public_key != signer
            || task.task_status != GameTaskStatusV1::Suspended
            || task.executor_epoch.0 != 0
            || task.executor_id.is_some()
            || task.executor_binding.is_some()
            || task.latest_goal_revision.0 != 0
            || task.active_goal_revision.0 != 0
            || task.active_goal_reference.is_some()
        {
            return Err("first goal unavailable".into());
        }
        Ok((pin, publication, task))
    }

    fn prepare_first_goal(&self, q: &OwnerPrepare) -> Result<HttpReply, String> {
        let store = self
            .owner_goals
            .as_ref()
            .ok_or("private store unavailable")?;
        let proof = &q.prepare;
        let (pin, _, task) = self.first_goal_context(
            &q.access,
            &proof.request.agent_id,
            &proof.subject_public_key,
        )?;
        proof.validate_against(&task)?;
        // No publisher lock across private fsync. A concurrent publication
        // can leave a private immutable record, never a public activation or
        // stale success. A retry has to authenticate again for the same task.
        drop(self.published.guard_owner_enqueue(&pin)?);
        let receipt = store
            .prepare(proof)
            .map_err(|_| "private preparation unavailable")?;
        let reply = signed_reply(200, GOAL_PREPARE_PATH, proof, &receipt, &self.signer);
        if !self.runtime_status().ready || reply.body.len() > 60 * 1024 {
            return Err("private reply unavailable".into());
        }
        drop(self.published.guard_owner_enqueue(&pin)?);
        Ok(reply)
    }

    pub(super) fn owner_goal_cut(
        &self,
        access: &ParticipantOwnerViewRequestV1,
        goal: &SignedReadRequest<GameGoalPublishV1>,
    ) -> Result<(PublishedReadCut, PinnedReadCut), String> {
        let store = self
            .owner_goals
            .as_ref()
            .ok_or("private store unavailable")?;
        let (pin, publication, task) =
            self.first_goal_context(access, &goal.request.agent_id, &goal.subject_public_key)?;
        game_task::validate_publish_owner(publication.world(), goal)?;
        // Verify the private commitment and every public field, then check
        // the exact signed predecessor against this authenticated task.
        let receipt = store
            .get_prepared(&goal.request)
            .map_err(|_| "private original unavailable")?;
        receipt.owner_proof.validate_against(&task)?;
        let (anchor, world) = publication.into_verified_cut();
        Ok((PublishedReadCut { anchor, world }, pin))
    }
}
