//! The same registration, signed task, executor, grant and device inputs used
//! by the normal runtime. Only the existing factory and its stock are seeded.
use crate::service_admission::{
    AgentSignerDelegationChangeV1, CanonicalIntentResultV1, SubmitIntentRequest, WorldIdentity,
    WorldServicePayloadV1, derive_correlation, game_task,
};
use crate::{FactoryProductionStatus, MaterialLedgerId};
use crate::{World, service_admission::sign_read_request};
use oasis7_agent_api::FactoryModuleSpec;
use oasis7_agent_api::game::{
    DecimalU64, GAME_EXECUTOR_CONTROL_DOMAIN, GAME_GOAL_PUBLISH_DOMAIN, GAME_TASK_CREATE_DOMAIN,
    GameExecutorControlV1, GameExecutorOperationV1, GameGoalPublishV1, GameTaskCreateV1,
    GameTaskFenceV1,
};
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_world_state::state::{FactoryProductionState, FactoryState};
use std::collections::BTreeMap;

fn record(world: &mut World, payload: WorldServicePayloadV1, height: u64) {
    let manifest = world.chain_resource_manifest();
    let request = SubmitIntentRequest {
        contract_version: 1,
        correlation: derive_correlation(
            WorldIdentity {
                world_id: manifest.world_id.clone(),
                genesis_digest: manifest.genesis_ref.clone().unwrap(),
            },
            &payload,
        )
        .unwrap(),
        deadline_unix_ms: None,
        signed_payload: payload,
    };
    let receipt = match &request.signed_payload {
        WorldServicePayloadV1::GameTaskCreate(_) => game_task::prepare_create(world, &request, []),
        WorldServicePayloadV1::GameGoalPublish(_) => {
            game_task::prepare_publish(world, &request, [], height)
        }
        WorldServicePayloadV1::GameExecutorControl(_) => {
            game_task::prepare_executor_control(world, &request, [])
        }
        _ => unreachable!(),
    }
    .unwrap();
    world
        .record_world_service_result(CanonicalIntentResultV1 {
            request,
            receipt,
            action_id: height,
            committed_height: height,
            rejected: None,
        })
        .unwrap();
}

fn active_task(world: &mut World, key: &str) -> GameTaskFenceV1 {
    let original = world.capability_revocation_state().participants.bindings[key].clone();
    let owner = super::h(72);
    let create = GameTaskCreateV1 {
        api_rev: 1,
        client_operation_id: "create".into(),
        world_id: original.world_id.clone(),
        genesis_digest: original.genesis_digest.clone(),
        branch_id: "main".into(),
        reorg_epoch: DecimalU64(0),
        agent_id: original.agent_id.clone(),
        owner_binding: original.owner_binding.clone(),
        owner_generation: original.owner_generation,
    };
    record(
        world,
        WorldServicePayloadV1::GameTaskCreate(
            sign_read_request(GAME_TASK_CREATE_DOMAIN, create, &owner).unwrap(),
        ),
        1,
    );
    let current = |world: &World| {
        game_task::current_control(world, &original.agent_id)
            .unwrap()
            .unwrap()
    };
    let control = current(world);
    let publish = GameGoalPublishV1 {
        api_rev: 1,
        world_id: control.world_id.clone(),
        genesis_digest: control.genesis_digest,
        task_id: control.task_id,
        agent_id: control.agent_id.clone(),
        owner_public_key: control.owner_public_key,
        owner_binding: control.owner_binding.clone(),
        owner_generation: control.owner_generation,
        branch_id: control.branch_id.clone(),
        reorg_epoch: control.reorg_epoch,
        expected_task_revision: control.task_revision,
        expected_latest_goal_revision: control.latest_goal_revision,
        goal_revision: DecimalU64(1),
        client_operation_id: "publish".into(),
        prepare_operation_id: "prepare-publish".into(),
        goal_ref: "ab".repeat(32),
    };
    record(
        world,
        WorldServicePayloadV1::GameGoalPublish(
            sign_read_request(GAME_GOAL_PUBLISH_DOMAIN, publish, &owner).unwrap(),
        ),
        2,
    );
    let delegate = super::public(75);
    world
        .apply_agent_signer_delegation(
            &sign_read_request(
                "delegation",
                AgentSignerDelegationChangeV1 {
                    world_id: control.world_id,
                    branch_id: control.branch_id,
                    agent_id: control.agent_id,
                    owner_binding: control.owner_binding,
                    agent_identity_generation: control.owner_generation.0,
                    delegate_public_key: delegate.clone(),
                    generation: 1,
                    revoked: false,
                    nonce: 1,
                },
                &owner,
            )
            .unwrap(),
        )
        .unwrap();
    let bind = GameExecutorControlV1 {
        api_rev: 1,
        client_operation_id: "bind".into(),
        fence: GameTaskFenceV1::from_control(&current(world)),
        operation: GameExecutorOperationV1::Bind {
            executor_id: "worker".into(),
            executor_public_key: delegate,
            delegation_generation: DecimalU64(1),
        },
    };
    record(
        world,
        WorldServicePayloadV1::GameExecutorControl(
            sign_read_request(GAME_EXECUTOR_CONTROL_DOMAIN, bind, &owner).unwrap(),
        ),
        3,
    );
    GameTaskFenceV1::from_control(&current(world))
}

/// Seed only the physical plant and materials at activation, without any
/// task, delegation, control, service result, or production operation.
pub fn factory(world: &mut World, agent: &str) {
    // Registration has already sealed the current tick. Keep its event
    // history and authority context while committing the fixture state.
    world
        .mutate_state_and_refresh_tick_consensus_for_test(|state| seed_factory(state, agent))
        .unwrap();
}

fn seed_factory(state: &mut crate::WorldState, agent: &str) {
    let factory = "foundry";
    let site = MaterialLedgerId::site("input");
    state
        .agents
        .get_mut(agent)
        .unwrap()
        .state
        .resources
        .set(ResourceKind::Electricity, 128)
        .unwrap();
    state.material_ledgers.insert(
        site.clone(),
        BTreeMap::from([("iron_ore".into(), 100), ("carbon_fuel".into(), 100)]),
    );
    state.factories.insert(
        factory.into(),
        FactoryState {
            factory_id: factory.into(),
            site_id: "input".into(),
            builder_agent_id: agent.into(),
            spec: FactoryModuleSpec {
                factory_id: factory.into(),
                display_name: "Smelter".into(),
                tier: 1,
                tags: vec!["smelter".into()],
                build_cost: Vec::new(),
                build_time_ticks: 1,
                base_power_draw: 1,
                recipe_slots: 2,
                throughput_bps: 10_000,
                maintenance_per_tick: 0,
            },
            input_ledger: site,
            output_ledger: MaterialLedgerId::site("output"),
            durability_ppm: 1_000_000,
            production: FactoryProductionState {
                status: FactoryProductionStatus::Paused,
                ..Default::default()
            },
            site_authority_revision: None,
            site_location_id: None,
            location_anchor_revision: None,
            construction_power_profile_key: None,
            construction_power_profile_revision: None,
            built_at: 0,
        },
    );
}

/// Shared by the Runtime and Host tests. Only the signed task and original
/// factory are present at activation. The control table remains empty.
pub fn setup(world: &mut World, key: &str) -> GameTaskFenceV1 {
    let fence = active_task(world, key);
    factory(world, &fence.agent_id);
    fence
}

/// Derive the signed ordinary commands on a private draft. Do not seed
/// results or copy any part of the draft into a qualified initial state.
pub fn task_commands(world: &World, key: &str) -> Vec<SubmitIntentRequest<WorldServicePayloadV1>> {
    let mut draft = world.clone();
    assert!(
        draft
            .capability_revocation_state()
            .world_service_results
            .is_empty()
    );
    let fence = active_task(&mut draft, key);
    let state = draft.capability_revocation_state();
    let mut recorded: Vec<CanonicalIntentResultV1> = state
        .world_service_results
        .values()
        .map(|row| serde_json::from_value(row.clone()).unwrap())
        .collect();
    recorded.sort_by_key(|r| r.committed_height);
    let mut commands: Vec<_> = recorded.into_iter().map(|r| r.request).collect();
    assert_eq!(commands.len(), 3);
    let payload = WorldServicePayloadV1::Delegation(
        sign_read_request(
            "delegation",
            state.agent_signer_delegations[&fence.agent_id].clone(),
            &super::h(72),
        )
        .unwrap(),
    );
    let correlation =
        derive_correlation(commands[0].correlation.key.world.clone(), &payload).unwrap();
    commands.insert(
        2,
        SubmitIntentRequest {
            contract_version: 1,
            correlation,
            deadline_unix_ms: None,
            signed_payload: payload,
        },
    );
    commands
}
