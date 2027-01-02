//! Public-API standalone gameplay, spatial beacon, subsurface discovery, and season/corridor test suites.
#![cfg(not(target_arch = "wasm32"))]

pub use oasis7_world_state::*;

// tier_full(slow): Multi-tick state scaling, formal proof replay, or compile-budgeted full-tier suite (>= 300 LOC)
#[cfg(feature = "test_tier_full")]
#[path = "gameplay_domain_suites/agent_service_record_tests.rs"]
mod agent_service_record_tests;
#[path = "gameplay_domain_suites/duo_rd_fast_track_tests.rs"]
mod duo_rd_fast_track_tests;
#[path = "gameplay_domain_suites/frontier_survey_ledger_tests.rs"]
mod frontier_survey_ledger_tests;
#[path = "gameplay_domain_suites/merit_reputation_tracks_tests.rs"]
mod merit_reputation_tracks_tests;
#[path = "gameplay_domain_suites/peacetime_coordination_and_season_tests.rs"]
mod peacetime_coordination_and_season_tests;
#[path = "gameplay_domain_suites/pitstop_and_regional_recognition_tests.rs"]
mod pitstop_and_regional_recognition_tests;
#[path = "gameplay_domain_suites/regional_charter_sink_tests.rs"]
mod regional_charter_sink_tests;
// tier_full(slow): Multi-tick state scaling, formal proof replay, or compile-budgeted full-tier suite (>= 300 LOC)
#[cfg(feature = "test_tier_full")]
#[path = "gameplay_domain_suites/spatial_beacon_conflict_tests.rs"]
mod spatial_beacon_conflict_tests;
#[path = "gameplay_domain_suites/spatial_storm_upside_tests.rs"]
mod spatial_storm_upside_tests;
#[path = "gameplay_domain_suites/spatial_tradeoff_and_substitution_tests.rs"]
mod spatial_tradeoff_and_substitution_tests;
// tier_full(slow): Multi-tick state scaling, formal proof replay, or compile-budgeted full-tier suite (>= 300 LOC)
#[cfg(feature = "test_tier_full")]
#[path = "gameplay_domain_suites/subsurface_discovery_tests.rs"]
mod subsurface_discovery_tests;
#[path = "gameplay_domain_suites/veteran_doctrine_and_corridor_tests.rs"]
mod veteran_doctrine_and_corridor_tests;
