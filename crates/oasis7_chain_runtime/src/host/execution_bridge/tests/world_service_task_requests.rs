use super::*;
use oasis7_agent_api::game::{DecimalU64, GAME_TASK_CREATE_DOMAIN, GameTaskCreateV1};
pub(super) fn create(
    identity: &WorldIdentity,
    owner: &str,
    id: &str,
) -> SubmitIntentRequest<WorldServicePayloadV1> {
    request(
        identity,
        WorldServicePayloadV1::GameTaskCreate(
            sign_read_request(
                GAME_TASK_CREATE_DOMAIN,
                GameTaskCreateV1 {
                    api_rev: 1,
                    client_operation_id: id.into(),
                    world_id: identity.world_id.clone(),
                    genesis_digest: identity.genesis_digest.clone(),
                    branch_id: "main".into(),
                    reorg_epoch: DecimalU64(0),
                    agent_id: "agent-a".into(),
                    owner_binding: "owner-a".into(),
                    owner_generation: DecimalU64(1),
                },
                owner,
            )
            .unwrap(),
        ),
    )
}
pub(super) fn publish(
    identity: &WorldIdentity,
    owner: &str,
    control: &oasis7_agent_api::game::GameTaskControlV1,
    id: &str,
) -> SubmitIntentRequest<WorldServicePayloadV1> {
    request(
        identity,
        WorldServicePayloadV1::GameGoalPublish(
            sign_read_request(
                oasis7_agent_api::game::GAME_GOAL_PUBLISH_DOMAIN,
                oasis7_agent_api::game::GameGoalPublishV1 {
                    api_rev: 1,
                    world_id: identity.world_id.clone(),
                    genesis_digest: identity.genesis_digest.clone(),
                    task_id: control.task_id.clone(),
                    agent_id: control.agent_id.clone(),
                    owner_public_key: control.owner_public_key.clone(),
                    owner_binding: control.owner_binding.clone(),
                    owner_generation: control.owner_generation,
                    branch_id: control.branch_id.clone(),
                    reorg_epoch: control.reorg_epoch,
                    expected_task_revision: control.task_revision,
                    expected_latest_goal_revision: control.latest_goal_revision,
                    goal_revision: DecimalU64(control.latest_goal_revision.0 + 1),
                    client_operation_id: id.into(),
                    prepare_operation_id: format!("prepared-{id}"),
                    goal_ref: "ab".repeat(32),
                },
                owner,
            )
            .unwrap(),
        ),
    )
}
