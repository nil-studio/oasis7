//! Shared genesis for the paid gameplay and indexed writer crash tests.
use super::*;

pub(super) fn initial_world(with_prior_settlement: bool) -> Box<World> {
    let (mut world, _) = bootstrap_formal_release_runtime_world().unwrap();
    if with_prior_settlement {
        // This fixture covers recovery after a past starter settlement.
        // It does not test earning the industrial milestone from genesis.
        let mut state = world.snapshot().state;
        state.industry_progress.starter_industrial_milestone =
            Some(oasis7_runtime::StarterIndustrialMilestoneV1 {
                settlement_summary: None,
                committed_recipe_origin: None,
                profile_id: oasis7_runtime::STARTER_INDUSTRIAL_PROFILE_ID.into(),
                profile_revision: oasis7_runtime::STARTER_INDUSTRIAL_PROFILE_REVISION,
                factory_id: oasis7_runtime::STARTER_SMELTER_FACTORY_ID.into(),
                recipe_id: oasis7_runtime::STARTER_SMELTER_RECIPE_ID.into(),
                output_ledger: MaterialLedgerId::site("site-smelter"),
                settlement_job_id: 1,
                settled_at: 0,
            });
        // Start a new fixture before sealing its first Tick. Editing a
        // committed snapshot would invalidate its existing consensus root.
        world = oasis7_runtime_world_host::world::new_with_state(state)
            .with_release_security_policy(world.release_security_policy().clone());
        assert!(
            world
                .state()
                .starter_industrial_feasibility()
                .disabled_reason()
                .is_none()
        );
    }
    let master = SigningKey::from_bytes(&[72; 32]);
    world.submit_action(Action::ClaimStarterOc {
        agent_id: BUILDER.into(),
        player_id: PLAYER.into(),
        public_key: Some(hex::encode(master.verifying_key().to_bytes())),
    });
    world.step().unwrap();
    world
        .install_capability_agent_identity(BUILDER, PLAYER, 1)
        .unwrap();
    world
        .bind_cognition_runtime(WORLD, "main", 0, None, "pending", 0)
        .unwrap();
    let genesis = hex::encode([7; 32]);
    let snapshot = world.snapshot_with_chain_resource_context(
        ChainResourceDerivationContext {
            world_id: WORLD,
            chain_id: "paid-smelter-chain",
            genesis_ref: Some(&genesis),
            created_at_height: 0,
            manifest_height: 0,
            commit_block_hash: None,
            tick: world.state().time,
        },
        hex::encode([8; 32]),
        hex::encode([9; 32]),
    );
    Box::new(
        oasis7_runtime_world_host::world::from_snapshot(snapshot, world.journal().clone()).unwrap(),
    )
}
