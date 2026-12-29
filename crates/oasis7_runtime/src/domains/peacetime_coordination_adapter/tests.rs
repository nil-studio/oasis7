use oasis7_agent_api::phase4_peacetime_escrow_and_season::{
    OutcomeBountyPredicateV1, PeacetimeInstitutionExemplarIdV1 as Pilot,
    PeacetimeMilestoneDomainV1 as Dom, PeacetimeMilestoneEntryV1, SponsorshipTargetKindV1,
};
use oasis7_agent_api::spatial_beacon::{
    CrisisInstanceV2, CrisisRuleModifier, EscrowBeaconSide, EscrowBeaconStatus,
    EscrowSettlementCurrency, M4_SPATIAL_BEACON_STATE_KEY, SiteBeaconFulfilledReceiptV1,
    SpatialBeaconRegistryV1, SpatialCrisisAnchor,
};
use oasis7_agent_api::world_action::{Action, GeoPos, MaterialLedgerId};
use oasis7_agent_api::world_geometry::ChunkCoord;
use oasis7_world_state::peacetime_coordination_and_season::{
    OutcomeBountyProofFactsV1, SettleOutcomeBountyInputV1,
};

use super::*;
use crate::{MainTokenAccountBalance, MainTokenSupplyState, MaterialTransferReceiptV1};

fn sample_beacon_receipt(
    req_id: &str,
    rcpt_id: &str,
    taker: &str,
    settled_oc: i64,
    at_tick: u64,
) -> SiteBeaconFulfilledReceiptV1 {
    SiteBeaconFulfilledReceiptV1 {
        receipt_id: rcpt_id.into(),
        request_id: req_id.into(),
        beacon_id: format!("beacon-{req_id}"),
        site_id: "site-north".into(),
        location_id: "loc-north".into(),
        maker_owner_id: "maker-1".into(),
        taker_agent_id: taker.into(),
        taker_material_ledger: MaterialLedgerId::agent(taker),
        side: EscrowBeaconSide::SellMaterial,
        material_kind: "iron_ingot".into(),
        filled_qty: 10,
        settlement_currency: EscrowSettlementCurrency::MainTokenOc,
        unit_price_electricity_or_oc: settled_oc / 10,
        total_payment_settled: settled_oc,
        previous_revision: 1,
        new_revision: 2,
        remaining_qty_after: 0,
        locked_escrow_balance_after: 0,
        slot_status_after: EscrowBeaconStatus::Closed,
        conflict_exposure_enrolled: false,
        fulfilled_at_tick: at_tick,
    }
}

#[test]
fn restricted_oc_blocked_storm_pool_conserves_u128_and_chapter_finalizes_without_wipe() {
    const OC: u128 = 1_000_000_000;
    const OC_I64: i64 = 1_000_000_000;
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
            liquid_balance: 150 * OC,
            restricted_starter_claim_balance: 50 * OC,
            vested_balance: 0,
        },
    );
    w.state.main_token_balances.insert(
        "ag-b".into(),
        MainTokenAccountBalance {
            account_id: "ag-b".into(),
            liquid_balance: 50 * OC,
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
            160 * OC,
            0,
            "Sector Beacon"
        )
        .is_err()
    );

    // Cross-tick bounty-open idempotency & canonical delivery receipt single-consumption.
    w.state.time = 8;
    let pred = OutcomeBountyPredicateV1::FourFragmentFacilityDelivery {
        facility_id: "depot-alpha".into(),
        material_kind: "iron_ingot".into(),
        min_arrived_units: 5,
    };
    let b1 = w
        .open_outcome_bounty_journaled("b-open-1", "bnty-1", "ag-a", 10 * OC, 0, pred.clone(), 50)
        .unwrap();
    w.state.time = 9;
    let b1_retry = w
        .open_outcome_bounty_journaled("b-open-1", "bnty-1", "ag-a", 10 * OC, 0, pred.clone(), 50)
        .unwrap();
    assert_eq!(b1, b1_retry);
    assert!(
        w.open_outcome_bounty_journaled("b-open-1", "bnty-1", "ag-a", 10 * OC, 0, pred.clone(), 60)
            .is_err()
    );
    w.open_outcome_bounty_journaled("b-open-2", "bnty-2", "ag-a", 10 * OC, 0, pred, 50)
        .unwrap();
    w.state.direct_material_transfer_receipts.insert(
        7,
        MaterialTransferReceiptV1 {
            transfer_id: 7,
            requester_agent_id: "ag-b".into(),
            from_ledger: MaterialLedgerId::agent("ag-b"),
            to_ledger: MaterialLedgerId::Site("depot-alpha".into()),
            kind: "iron_ingot".into(),
            amount: 6,
            distance_km: 0,
            priority: Default::default(),
            route_id: None,
        },
    );
    let proof = OutcomeBountyProofFactsV1::FourFragmentFacilityDelivery {
        facility_id: "depot-alpha".into(),
        material_kind: "iron_ingot".into(),
        arrived_units: 6,
    };
    w.state
        .material_ledgers
        .entry(MaterialLedgerId::Site("depot-alpha".into()))
        .or_default()
        .insert("iron_ingot".into(), 6);
    let s1 = w
        .settle_outcome_bounty_journaled(SettleOutcomeBountyInputV1 {
            request_id: "b-settle-1".into(),
            bounty_id: "bnty-1".into(),
            claimer_principal_id: "ag-b".into(),
            verified_world_receipt_id: "7".into(),
            proof: proof.clone(),
            settled_at_tick: 9,
        })
        .unwrap();
    let s1_alias_retry = w
        .settle_outcome_bounty_journaled(SettleOutcomeBountyInputV1 {
            request_id: "b-settle-1".into(),
            bounty_id: "bnty-1".into(),
            claimer_principal_id: "ag-b".into(),
            verified_world_receipt_id: "direct_transfer_receipt:7".into(),
            proof: proof.clone(),
            settled_at_tick: 12,
        })
        .unwrap();
    assert_eq!(s1, s1_alias_retry);
    assert!(
        w.settle_outcome_bounty_journaled(SettleOutcomeBountyInputV1 {
            request_id: "b-settle-2".into(),
            bounty_id: "bnty-2".into(),
            claimer_principal_id: "ag-b".into(),
            verified_world_receipt_id: "direct_transfer_receipt:7".into(),
            proof,
            settled_at_tick: 10,
        })
        .is_err()
    );
    w.state.time = 55;
    w.refund_expired_outcome_bounty_journaled("b-refund-2", "bnty-2")
        .unwrap();

    // Storm mutual-aid pool with authoritative beacon receipt verification.
    w.state.time = 60;
    let c1 = w
        .contribute_storm_mutual_aid_journaled(
            "st-in-1",
            "pool-1",
            "sec-north",
            55,
            90,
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
            55,
            90,
            "ag-a",
            10 * OC,
            0,
        )
        .unwrap();
    assert_eq!(c1, c1_retry);

    let mut reg = SpatialBeaconRegistryV1::default();
    let mut m = CrisisRuleModifier::identity();
    m.power_attenuation_bps = 3_000;
    let cr = CrisisInstanceV2::new_checked(
        "storm-k1",
        "solar_storm",
        2,
        SpatialCrisisAnchor::Chunk(ChunkCoord { x: 0, y: 0, z: 0 }),
        56,
        2,
        62,
        80,
        m,
        60,
    )
    .unwrap();
    reg.spatial_crises_v2.insert(cr.crisis_id.clone(), cr);
    for (req, rcpt, taker, tick) in [
        ("req-b", "rcpt-storm-b", "ag-b", 65),
        ("req-c", "rcpt-storm-c", "ag-c", 66),
        ("req-out", "rcpt-outside", "ag-b", 58),
    ] {
        reg.fulfill_receipts_by_request.insert(
            req.into(),
            sample_beacon_receipt(req, rcpt, taker, 15 * OC_I64, tick),
        );
    }
    w.state
        .module_states
        .insert(M4_SPATIAL_BEACON_STATE_KEY.into(), reg.encode_bytes());

    // Reject bare crisis ID, outside-storm-window receipt, non-party, and inflated loss (> 15 OC).
    for (bad_lin, bad_claimant, bad_loss) in [
        ("storm-k1", "ag-b", 5 * OC),
        ("rcpt-outside", "ag-b", 5 * OC),
        ("rcpt-storm-b", "ag-c", 5 * OC),
        ("rcpt-storm-b", "ag-b", 16 * OC),
    ] {
        assert!(
            w.register_verified_storm_claim_journaled(RegisterStormClaimInputV1 {
                request_id: "cl-bad".into(),
                pool_id: "pool-1".into(),
                claimant_principal_id: bad_claimant.into(),
                storm_receipt_lineage_id: bad_lin.into(),
                verified_loss_oc: bad_loss,
            })
            .is_err()
        );
    }

    w.register_verified_storm_claim_journaled(RegisterStormClaimInputV1 {
        request_id: "cl-b".into(),
        pool_id: "pool-1".into(),
        claimant_principal_id: "ag-b".into(),
        storm_receipt_lineage_id: "rcpt-storm-b".into(),
        verified_loss_oc: 15 * OC,
    })
    .unwrap();
    let sc32_cbor = ConsumedStormClaimReceiptsLedgerV1::decode_from_world_state(&w.state).unwrap();
    assert!(
        sc32_cbor
            .consumed_by_receipt_id
            .contains_key("rcpt-storm-b")
    );
    w.register_verified_storm_claim_journaled(RegisterStormClaimInputV1 {
        request_id: "cl-c".into(),
        pool_id: "pool-1".into(),
        claimant_principal_id: "ag-c".into(),
        storm_receipt_lineage_id: "rcpt-storm-c".into(),
        verified_loss_oc: 15 * OC,
    })
    .unwrap();

    w.state.time = 95;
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

    w.open_peacetime_chapter_window_journaled("chap-1", "belt_harmony", 95, 130)
        .unwrap();
    let ms = PeacetimeMilestoneEntryV1 {
        domain: Dom::StormDisasterRecovery,
        origin_receipt_id: "st-settle-1".into(),
        contributor_display_id: "ag-a".into(),
        fact_tag: "storm_pool_relief".into(),
        recorded_at_tick: 100,
    };
    assert!(
        w.record_peacetime_chapter_milestone_journaled("chap-1", ms.clone())
            .unwrap()
    );
    assert!(
        !w.record_peacetime_chapter_milestone_journaled("chap-1", ms)
            .unwrap()
    );
    w.state.time = 135;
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

#[test]
fn transit_delivery_bounty_settles_and_retries_after_journal_eviction() {
    use oasis7_agent_api::world_action::{Action, GeoPos, MaterialTransitPriority, ResourceKind};
    const OC: u128 = 1_000_000_000;
    let mut w = World::new();
    for id in ["poster", "hauler"] {
        w.submit_action(Action::RegisterAgent {
            agent_id: id.into(),
            pos: GeoPos::new(0, 0, 0),
        });
    }
    w.step().unwrap();
    for id in ["poster", "hauler"] {
        w.state
            .agents
            .get_mut(id)
            .unwrap()
            .state
            .resources
            .set(ResourceKind::Electricity, 500)
            .unwrap();
    }
    let sup = 1_000 * OC;
    w.state.main_token_supply = crate::MainTokenSupplyState {
        total_supply: sup,
        circulating_supply: sup,
        ..Default::default()
    };
    w.state.main_token_balances.insert(
        "poster".into(),
        crate::MainTokenAccountBalance {
            account_id: "poster".into(),
            liquid_balance: sup,
            ..Default::default()
        },
    );
    let from_l = MaterialLedgerId::agent("hauler");
    let to_l = MaterialLedgerId::factory("fac-4frag");
    w.state
        .material_ledgers
        .entry(from_l.clone())
        .or_default()
        .insert("iron_ingot".into(), 40);
    w.enable_phase4_wave3_peacetime_coordination_and_season()
        .unwrap();

    w.submit_action(Action::RegisterLogisticsRoute {
        requester_agent_id: "hauler".into(),
        from_ledger: from_l.clone(),
        to_ledger: to_l.clone(),
        kind: "iron_ingot".into(),
        distance_km: 5,
        priority: MaterialTransitPriority::Standard,
        capacity_units: 30,
        tariff_electricity_per_unit: 1,
    });
    w.step().unwrap();
    let route_id = w.state.logistics_routes.keys().next().unwrap().clone();

    let pred = OutcomeBountyPredicateV1::FourFragmentFacilityDelivery {
        facility_id: "fac-4frag".into(),
        material_kind: "iron_ingot".into(),
        min_arrived_units: 10,
    };
    w.open_outcome_bounty_journaled("req-open-tr", "bounty-tr", "poster", 25 * OC, 0, pred, 500)
        .unwrap();

    w.submit_action(Action::TransferMaterial {
        requester_agent_id: "hauler".into(),
        from_ledger: from_l,
        to_ledger: to_l,
        kind: "iron_ingot".into(),
        amount: 12,
        distance_km: 0,
        priority: None,
        route_id: None,
        route_ids: vec![route_id],
        auto_reroute: false,
    });
    w.step().unwrap();
    w.runtime_memory_limits.max_journal_events = 1;
    let mut returned_transit_ev_id = None;
    for _ in 0..8 {
        let evs = w.process_due_material_transits().unwrap();
        if let Some(ev) = evs.iter().find(|e| {
            matches!(
                e.body,
                WorldEventBody::Domain(DomainEvent::MaterialTransitCompleted { .. })
            )
        }) {
            returned_transit_ev_id = Some(ev.id);
            assert!(evs.iter().any(|e| matches!(&e.body, WorldEventBody::ModuleStateUpdated(u) if u.module_id == M4_PHASE4_WAVE3_SETTLED_TRANSITS_KEY)));
            break;
        }
        w.step().unwrap();
    }
    let transit_ev_id = returned_transit_ev_id.unwrap();
    assert!(w.journal.events.iter().all(|e| e.id != transit_ev_id));

    let proof = OutcomeBountyProofFactsV1::FourFragmentFacilityDelivery {
        facility_id: "fac-4frag".into(),
        material_kind: "iron_ingot".into(),
        arrived_units: 10,
    };
    let mk_in = |rid: String| SettleOutcomeBountyInputV1 {
        request_id: "req-settle-tr".into(),
        bounty_id: "bounty-tr".into(),
        claimer_principal_id: "hauler".into(),
        verified_world_receipt_id: rid,
        proof: proof.clone(),
        settled_at_tick: 0,
    };
    w.state.direct_material_transfer_receipts.insert(
        999,
        MaterialTransferReceiptV1 {
            transfer_id: 999,
            requester_agent_id: "hauler".into(),
            from_ledger: MaterialLedgerId::agent("hauler"),
            to_ledger: MaterialLedgerId::agent("fac-4frag"),
            kind: "iron_ingot".into(),
            amount: 12,
            distance_km: 0,
            priority: Default::default(),
            route_id: None,
        },
    );
    assert!(
        w.settle_outcome_bounty_journaled(mk_in("direct_transfer_receipt:999".into()))
            .is_err()
    );

    let first = w
        .settle_outcome_bounty_journaled(mk_in(transit_ev_id.to_string()))
        .unwrap();
    assert_eq!(first.liquid_oc_escrow_delta.payout_out_oc, 25 * OC);

    w.state
        .module_states
        .remove(M4_PHASE4_WAVE3_SETTLED_TRANSITS_KEY);
    let retry_raw = w
        .settle_outcome_bounty_journaled(mk_in(transit_ev_id.to_string()))
        .unwrap();
    let retry_prefixed = w
        .settle_outcome_bounty_journaled(mk_in(format!("transit_event:{transit_ev_id}")))
        .unwrap();
    assert_eq!((retry_raw, retry_prefixed), (first.clone(), first));
    assert!(
        w.settle_outcome_bounty_journaled(mk_in(format!("transit_event:{}", transit_ev_id + 1)))
            .is_err()
    );

    // Owned Site inventory is accepted as a valid bounty delivery source, while unowned Site fails.
    let pred_site = OutcomeBountyPredicateV1::FourFragmentFacilityDelivery {
        facility_id: "fac-4frag".into(),
        material_kind: "iron_ingot".into(),
        min_arrived_units: 10,
    };
    w.open_outcome_bounty_journaled(
        "req-open-site",
        "bounty-site",
        "poster",
        15 * OC,
        0,
        pred_site,
        500,
    )
    .unwrap();
    w.state.direct_material_transfer_receipts.insert(
        1001,
        MaterialTransferReceiptV1 {
            transfer_id: 1001,
            requester_agent_id: "hauler".into(),
            from_ledger: MaterialLedgerId::Site("hauler-site".into()),
            to_ledger: MaterialLedgerId::Factory("fac-4frag".into()),
            kind: "iron_ingot".into(),
            amount: 10,
            distance_km: 0,
            priority: Default::default(),
            route_id: None,
        },
    );
    let site_in = || SettleOutcomeBountyInputV1 {
        request_id: "req-settle-site".into(),
        bounty_id: "bounty-site".into(),
        claimer_principal_id: "hauler".into(),
        verified_world_receipt_id: "direct_transfer_receipt:1001".into(),
        proof: proof.clone(),
        settled_at_tick: 0,
    };
    assert!(w.settle_outcome_bounty_journaled(site_in()).is_err());
    w.state.factory_site_authorities.insert(
        "hauler-site".into(),
        serde_json::from_str(r#"{"site_id":"hauler-site","owner_agent_id":"hauler","active":true,"authority_revision":1}"#).unwrap(),
    );
    assert_eq!(
        w.settle_outcome_bounty_journaled(site_in())
            .unwrap()
            .liquid_oc_escrow_delta
            .payout_out_oc,
        15 * OC
    );

    // Bare owned-site destination resolves as Site (not Factory) & recycled source factory remains eligible.
    w.state.factory_site_authorities.insert(
        "dest-owned-site".into(),
        serde_json::from_str(r#"{"site_id":"dest-owned-site","owner_agent_id":"poster","active":true,"authority_revision":1}"#).unwrap(),
    );
    w.state
        .material_ledgers
        .entry(MaterialLedgerId::Site("dest-owned-site".into()))
        .or_default()
        .insert("iron_ingot".into(), 10);
    w.state.retired_factory_ids.insert("recycled-fac".into());
    w.state.factory_recycle_receipts.insert(
        "recycled-fac".into(),
        serde_json::from_str(r#"{"operator_agent_id":"hauler","factory_id":"recycled-fac"}"#)
            .unwrap(),
    );
    w.state.direct_material_transfer_receipts.insert(
        1002,
        MaterialTransferReceiptV1 {
            transfer_id: 1002,
            requester_agent_id: "hauler".into(),
            from_ledger: MaterialLedgerId::Factory("recycled-fac".into()),
            to_ledger: MaterialLedgerId::Site("dest-owned-site".into()),
            kind: "iron_ingot".into(),
            amount: 10,
            distance_km: 0,
            priority: Default::default(),
            route_id: None,
        },
    );
    let pred_rec = OutcomeBountyPredicateV1::FourFragmentFacilityDelivery {
        facility_id: "dest-owned-site".into(),
        material_kind: "iron_ingot".into(),
        min_arrived_units: 10,
    };
    w.open_outcome_bounty_journaled(
        "req-open-rec",
        "bounty-rec",
        "poster",
        12 * OC,
        0,
        pred_rec,
        500,
    )
    .unwrap();
    let rec_proof = OutcomeBountyProofFactsV1::FourFragmentFacilityDelivery {
        facility_id: "dest-owned-site".into(),
        material_kind: "iron_ingot".into(),
        arrived_units: 10,
    };
    assert_eq!(
        w.settle_outcome_bounty_journaled(SettleOutcomeBountyInputV1 {
            request_id: "req-settle-rec".into(),
            bounty_id: "bounty-rec".into(),
            claimer_principal_id: "hauler".into(),
            verified_world_receipt_id: "direct_transfer_receipt:0001002".into(),
            proof: rec_proof.clone(),
            settled_at_tick: 0,
        })
        .unwrap()
        .liquid_oc_escrow_delta
        .payout_out_oc,
        12 * OC
    );
    for ok_alias in ["0001002", "direct_transfer_receipt:0001002"] {
        assert_eq!(
            w.settle_outcome_bounty_journaled(SettleOutcomeBountyInputV1 {
                request_id: "req-settle-rec".into(),
                bounty_id: "bounty-rec".into(),
                claimer_principal_id: "hauler".into(),
                verified_world_receipt_id: ok_alias.into(),
                proof: rec_proof.clone(),
                settled_at_tick: 0,
            })
            .unwrap()
            .liquid_oc_escrow_delta
            .payout_out_oc,
            12 * OC
        );
    }
    assert!(
        w.settle_outcome_bounty_journaled(SettleOutcomeBountyInputV1 {
            request_id: "req-settle-rec".into(),
            bounty_id: "bounty-rec".into(),
            claimer_principal_id: "hauler".into(),
            verified_world_receipt_id: "transit_event:0001002".into(),
            proof: rec_proof,
            settled_at_tick: 0,
        })
        .is_err()
    );

    // Electricity-denominated beacon receipts cannot be claimed as OC storm losses.
    let mut elec_rcpt = sample_beacon_receipt(
        "req-elec-bcn",
        "site-beacon-fulfilled:req-elec-bcn",
        "hauler",
        500,
        10,
    );
    elec_rcpt.settlement_currency = EscrowSettlementCurrency::Electricity;
    let mut reg = SpatialBeaconRegistryV1::default();
    let mut mod_s = CrisisRuleModifier::identity();
    mod_s.power_attenuation_bps = 3_000;
    reg.spatial_crises_v2.insert(
        "storm-e".into(),
        CrisisInstanceV2::new_checked(
            "storm-e",
            "solar_storm",
            3,
            SpatialCrisisAnchor::Chunk(ChunkCoord { x: 0, y: 0, z: 0 }),
            0,
            2,
            5,
            100,
            mod_s,
            10,
        )
        .unwrap(),
    );
    reg.fulfill_receipts_by_request
        .insert("req-elec-bcn".into(), elec_rcpt);
    w.state
        .module_states
        .insert(M4_SPATIAL_BEACON_STATE_KEY.into(), reg.encode_bytes());
    w.contribute_storm_mutual_aid_journaled(
        "req-pool-e",
        "pool-e",
        "sec-1",
        1,
        400,
        "poster",
        20 * OC,
        0,
    )
    .unwrap();
    assert!(
        w.register_verified_storm_claim_journaled(
            oasis7_world_state::peacetime_coordination_and_season::RegisterStormClaimInputV1 {
                request_id: "req-clm-elec".into(),
                pool_id: "pool-e".into(),
                claimant_principal_id: "hauler".into(),
                storm_receipt_lineage_id: "site-beacon-fulfilled:req-elec-bcn".into(),
                verified_loss_oc: 100,
            }
        )
        .is_err()
    );
}
