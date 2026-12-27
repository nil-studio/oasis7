use oasis7_agent_api::phase4_duo_rd_and_frontier::{ChunkCoord3iV1, PioneerAllowedStepV1};
use oasis7_agent_api::phase4_spatial_and_substitution::{
    SiteTopologyCandidateInputV1, SiteTradeoffEvaluationOutcomeV1, SpatialSiteArchetypeV1,
};
use oasis7_world_state::frontier_survey_ledger::world_phase4_frontier_survey_rule_mode;
use oasis7_world_state::spatial_tradeoff_and_substitution::world_phase4_spatial_industrial_rule_mode;

use crate::World;

#[test]
fn runtime_wave1_cutover_keeps_legacy_default_and_journals_site_and_frontier_settlement() {
    let mut world = World::new();
    assert!(!world_phase4_spatial_industrial_rule_mode(&world.state).is_active());
    assert!(!world_phase4_frontier_survey_rule_mode(&world.state).is_active());

    let origin = ChunkCoord3iV1::new(0, 0, 0);
    world
        .enable_phase4_wave1_industrial_and_frontier(77, 1, &[origin])
        .expect("enable wave1");
    let cands = vec![
        SiteTopologyCandidateInputV1 {
            site_id: "site-ore".into(),
            archetype: SpatialSiteArchetypeV1::ProximityExtractionSite,
            input_haul_loss_ppm: 10_000,
            output_buffer_headroom_units: 24,
            local_wear_multiplier_ppm: 1_300_000,
            mitigation_pool_available_units: 100,
            mitigation_pool_demand_units: 80,
            colocated_beacon_or_terminal_ready: false,
            authority_complete: true,
        },
        SiteTopologyCandidateInputV1 {
            site_id: "site-hub".into(),
            archetype: SpatialSiteArchetypeV1::CorridorTerminalHubSite,
            input_haul_loss_ppm: 45_000,
            output_buffer_headroom_units: 96,
            local_wear_multiplier_ppm: 1_000_000,
            mitigation_pool_available_units: 100,
            mitigation_pool_demand_units: 20,
            colocated_beacon_or_terminal_ready: true,
            authority_complete: true,
        },
    ];
    let out = world
        .record_factory_site_tradeoff_journaled("fac-1", "site-hub", &cands)
        .expect("record tradeoff");
    assert!(matches!(
        out,
        SiteTradeoffEvaluationOutcomeV1::Evaluated { .. }
    ));

    let win = world
        .admit_and_survey_frontier_site_journaled(
            "req-1",
            ChunkCoord3iV1::new(1, 0, 0),
            origin,
            "owner-a",
            PioneerAllowedStepV1::MicroDepotAnchor,
            120,
        )
        .expect("frontier survey");
    assert_eq!(win.transfer_remaining, 1);
}
