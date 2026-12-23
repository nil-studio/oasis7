use super::super::*;
use crate::service_admission::participant_handover::production::task_fence_digest;
use oasis7_agent_api::game::GameTaskFenceV1;

pub(super) fn prepared() -> (World, ControlIntentV1, GameTaskFenceV1) {
    let (mut world, mut intent) = registered();
    let fence =
        crate::formal_read_fixtures::participant_production::setup(&mut world, &intent.account_key);
    let ControlChangeV1::Grant(grant) = &mut intent.change else {
        unreachable!()
    };
    grant.task_id = fence.task_id.clone();
    (world, intent, fence)
}

pub(super) fn ready() -> (World, ProductionProofV1) {
    let (world, intent, fence) = prepared();
    authorize(world, intent, fence)
}

pub(super) fn authorize(
    mut world: World,
    intent: ControlIntentV1,
    fence: GameTaskFenceV1,
) -> (World, ProductionProofV1) {
    install(&mut world, &intent, &signed(OWNER_GRANT, &intent, OWNER));
    install(
        &mut world,
        &intent,
        &approved(&takeover(&intent, B, "B", 0), B),
    );
    let mut cmd = command(&intent, &fence.agent_id);
    cmd.task_fence_digest = task_fence_digest(&fence).unwrap();
    let ControlChangeV1::Consume {
        task_id, batches, ..
    } = &mut cmd.control.change
    else {
        unreachable!()
    };
    *task_id = fence.task_id;
    *batches = 1;
    cmd.recipe_id = "recipe.smelter.iron_ingot".into();
    cmd.quote_digest = [0; 32];
    let read =
        sign_read_request(DEVICE_PRODUCTION_QUOTE, cmd.clone(), &hex::encode([B; 32])).unwrap();
    cmd.quote_digest = world.quote_participant_production(&read).unwrap().1;
    (world, sign(&cmd, B))
}
