use oasis7_agent_api::phase4_peacetime_escrow_and_season::{
    PeacetimeInstitutionExemplarIdV1 as Pilot, PeacetimeMilestoneDomainV1 as Dom,
    PeacetimeMilestoneEntryV1, SponsorshipTargetKindV1,
};
use oasis7_agent_api::spatial_beacon::{CrisisInstanceV2, CrisisRuleModifier, SpatialCrisisAnchor};
use oasis7_agent_api::world_action::{Action, GeoPos, MaterialLedgerId};
use oasis7_agent_api::world_geometry::ChunkCoord;

use super::*;
use crate::{MainTokenAccountBalance, MainTokenSupplyState};

#[test]
fn restricted_oc_blocked_storm_pool_conserves_u128_and_chapter_finalizes_without_wipe() {
    const OC: u128 = 1_000_000_000;
    let mut w = World::new();
    for id in ["ag-a", "ag-b", "ag-c"] {
        w.submit_action(Action::RegisterAgent {
            agent_id: id.into(),
            pos: GeoPos::new(0, 0, 0),
        });
    }
    w.step().unwrap();
    w.enable_phase4_wave3_peacetime_coordination_and_season()
        .unwrap();

    let supply = 300 * OC;
    w.state.main_token_supply = MainTokenSupplyState {
        total_supply: supply,
        circulating_supply: supply,
        ..Default::default()
    };
    w.state.main_token_balances.insert(
        "ag-a".into(),
        MainTokenAccountBalance {
            account_id: "ag-a".into(),
            liquid_balance: 100 * OC,
            restricted_starter_claim_balance: 50 * OC,
            vested_balance: 0,
        },
    );
    w.state.main_token_balances.insert(
        "ag-b".into(),
        MainTokenAccountBalance {
            account_id: "ag-b".into(),
            liquid_balance: 100 * OC,
            restricted_starter_claim_balance: 0,
            vested_balance: 0,
        },
    );
    w.state.main_token_balances.insert(
        "ag-c".into(),
        MainTokenAccountBalance {
            account_id: "ag-c".into(),
            liquid_balance: 50 * OC,
            restricted_starter_claim_balance: 0,
            vested_balance: 0,
        },
    );
    w.state
        .material_ledgers
        .entry(MaterialLedgerId::agent("ag-a"))
        .or_default()
        .insert("iron_ingot".into(), 42);
    w.state.reputation_scores.insert("ag-a".into(), 7);

    assert!(
        w.record_commemorative_sponsorship_journaled(
            "sp-bad",
            "s0",
            "ag-a",
            SponsorshipTargetKindV1::PublicMicroDepotMaintenance {
                depot_id: "dep-1".into()
            },
            120 * OC,
            0,
            "Sector Beacon"
        )
        .is_err()
    );

    w.state.time = 10;
    let c1 = w
        .contribute_storm_mutual_aid_journaled(
            "st-in-1",
            "pool-1",
            "sec-north",
            5,
            40,
            "ag-a",
            10 * OC,
            0,
        )
        .unwrap();
    let c1_retry = w
        .contribute_storm_mutual_aid_journaled(
            "st-in-1",
            "pool-1",
            "sec-north",
            5,
            40,
            "ag-a",
            10 * OC,
            0,
        )
        .unwrap();
    assert_eq!(c1, c1_retry);
    assert_eq!(w.state.main_token_balances["ag-a"].liquid_balance, 90 * OC);

    let mut m = CrisisRuleModifier::identity();
    m.power_attenuation_bps = 3_000;
    for id in ["storm-k1", "storm-k2"] {
        let cr = CrisisInstanceV2::new_checked(
            id,
            "solar_storm",
            2,
            SpatialCrisisAnchor::Chunk(ChunkCoord { x: 0, y: 0, z: 0 }),
            8,
            2,
            12,
            30,
            m,
            10,
        )
        .unwrap();
        w.state.register_spatial_crisis_v2(cr, 10).unwrap();
    }
    w.register_verified_storm_claim_journaled(RegisterStormClaimInputV1 {
        request_id: "cl-b".into(),
        pool_id: "pool-1".into(),
        claimant_principal_id: "ag-b".into(),
        storm_receipt_lineage_id: "storm-k1".into(),
        verified_loss_oc: 15 * OC,
    })
    .unwrap();
    let sc32_cbor = ConsumedStormClaimReceiptsLedgerV1::decode_from_world_state(&w.state).unwrap();
    assert!(sc32_cbor.consumed_by_receipt_id.contains_key("storm-k1"));
    w.register_verified_storm_claim_journaled(RegisterStormClaimInputV1 {
        request_id: "cl-c".into(),
        pool_id: "pool-1".into(),
        claimant_principal_id: "ag-c".into(),
        storm_receipt_lineage_id: "storm-k2".into(),
        verified_loss_oc: 15 * OC,
    })
    .unwrap();

    w.state.time = 45;
    let settled = w
        .settle_storm_mutual_aid_pool_journaled("st-settle-1", "pool-1")
        .unwrap();
    assert_eq!(
        settled.receipt.liquid_oc_escrow_delta.payout_out_oc,
        10 * OC
    );
    assert_eq!(
        w.state.main_token_balances[PEACETIME_COORDINATION_ESCROW_ACCOUNT_ID].liquid_balance,
        0
    );
    let total_after: u128 = w
        .state
        .main_token_balances
        .values()
        .map(|b| b.liquid_balance + b.restricted_starter_claim_balance + b.vested_balance)
        .sum();
    assert_eq!(total_after, supply);
    assert_eq!(
        (
            w.state.material_ledgers[&MaterialLedgerId::agent("ag-a")]["iron_ingot"],
            w.state.reputation_scores["ag-a"]
        ),
        (42, 7)
    );

    w.activate_sc32_peacetime_pilot_journaled(true, Pilot::StormInsurancePoolV1)
        .unwrap();
    assert!(
        w.activate_sc32_peacetime_pilot_journaled(true, Pilot::CorridorDividendCharterV1)
            .is_err()
    );

    w.open_peacetime_chapter_window_journaled("chap-1", "belt_harmony", 40, 80)
        .unwrap();
    let ms = PeacetimeMilestoneEntryV1 {
        domain: Dom::StormDisasterRecovery,
        origin_receipt_id: "st-settle-1".into(),
        contributor_display_id: "ag-a".into(),
        fact_tag: "storm_pool_relief".into(),
        recorded_at_tick: 50,
    };
    assert!(
        w.record_peacetime_chapter_milestone_journaled("chap-1", ms.clone())
            .unwrap()
    );
    assert!(
        !w.record_peacetime_chapter_milestone_journaled("chap-1", ms)
            .unwrap()
    );
    w.state.time = 85;
    let arch = w
        .finalize_peacetime_chapter_to_monument_journaled("chap-1")
        .unwrap();
    assert_eq!(
        (
            arch.completed_milestone_roots.len(),
            arch.minted_oc_reward(),
            w.state.agents.len()
        ),
        (1, 0, 3)
    );
    assert_eq!(
        w.state.material_ledgers[&MaterialLedgerId::agent("ag-a")]["iron_ingot"],
        42
    );
}
