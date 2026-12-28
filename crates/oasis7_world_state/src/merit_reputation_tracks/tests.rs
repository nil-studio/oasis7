use oasis7_agent_api::phase4_veteran_corridor_reputation::{
    AssetTransferLegSampleV1, CorridorTailDispositionKindV1, Phase4Wave2ContractErrorV1,
};

use super::*;

fn leg(
    id: &str,
    from: &str,
    to: &str,
    asset: &str,
    qty: u64,
    weight: u64,
    tick: u64,
) -> AssetTransferLegSampleV1 {
    AssetTransferLegSampleV1 {
        receipt_id: id.into(),
        from_principal_id: from.into(),
        from_tenure_generation: 1,
        to_principal_id: to.into(),
        to_tenure_generation: 1,
        from_source_owner_id: format!("own-{from}"),
        to_source_owner_id: format!("own-{to}"),
        asset_kind: asset.into(),
        quantity: qty,
        unit_work_weight: weight,
        settled_at_tick: tick,
    }
}

#[test]
fn default_world_state_keeps_merit_reputation_disabled() {
    assert!(!world_phase4_wave2_merit_reputation_mode(&WorldState::default()).is_active());
}

#[test]
fn acquisition_blocks_micro_symbolic_and_3hop_ring_wash_while_admitting_trade_sc31_and_corridor() {
    let mut ledger = MeritReputationLedgerV1::new_active();

    // 1. Valid large cross-asset trade with p-b: 50 alloy (w=10 => 500) for 500 Data (w=1 => 500).
    ledger
        .record_exchange_transfer_leg_v1(leg("t1", "p-a", "p-b", "alloy", 50, 10, 100))
        .unwrap();
    ledger
        .record_exchange_transfer_leg_v1(leg("t2", "p-b", "p-a", "data", 500, 1, 105))
        .unwrap();

    // 2. One-sided gift + 1 symbolic return leg with p-c -> rejected (min(500, 1) < 100).
    ledger
        .record_exchange_transfer_leg_v1(leg("t3", "p-a", "p-c", "alloy", 50, 10, 110))
        .unwrap();
    ledger
        .record_exchange_transfer_leg_v1(leg("t4", "p-c", "p-a", "data", 1, 1, 112))
        .unwrap();

    // 3. 3-hop closed-loop wash p-a -> p-d -> p-e -> p-a of both alloy & data -> deducted to 0!
    for (id, f, t) in [
        ("c1", "p-a", "p-d"),
        ("c2", "p-d", "p-e"),
        ("c3", "p-e", "p-a"),
    ] {
        ledger
            .record_exchange_transfer_leg_v1(leg(id, f, t, "alloy", 50, 10, 120))
            .unwrap();
    }
    for (id, f, t) in [
        ("c4", "p-d", "p-a"),
        ("c5", "p-a", "p-e"),
        ("c6", "p-e", "p-d"),
    ] {
        ledger
            .record_exchange_transfer_leg_v1(leg(id, f, t, "data", 500, 1, 125))
            .unwrap();
    }

    // 4. Parallel SC-31 charter & clean CorridorTemplateV1 sources qualify independently.
    ledger
        .record_sc31_charter_fulfillment_v1(Sc31CharterMeritSampleV1 {
            receipt_id: "sc31-1".into(),
            principal_id: "p-a".into(),
            principal_source_owner_id: "own-p-a".into(),
            tenure_generation: 1,
            charter_authority_id: "region-north".into(),
            charter_authority_source_owner_id: "own-region-north".into(),
            work_units: 180,
            settled_at_tick: 150,
        })
        .unwrap();
    ledger
        .record_corridor_checkpoint_outcome_v1(CorridorReliabilitySampleV1 {
            receipt_id: "cor-1".into(),
            provider_principal_id: "p-a".into(),
            provider_source_owner_id: "own-p-a".into(),
            provider_tenure_generation: 1,
            receiver_principal_id: "p-f".into(),
            receiver_source_owner_id: "own-p-f".into(),
            work_units_delivered: 140,
            disposition: CorridorTailDispositionKindV1::FullFulfilledNoShortfall,
            settled_at_tick: 160,
        })
        .unwrap();

    let rep = ledger
        .evaluate_agent_acquisition_qualification_v1("p-a", 300, None, None)
        .unwrap();
    assert_eq!(rep.qualified_exchange_counterparties, vec!["p-b"]);
    assert_eq!(rep.qualified_sc31_charter_sources, vec!["region-north"]);
    assert_eq!(rep.qualified_corridor_counterparties, vec!["p-f"]);
    assert_eq!(rep.total_qualified_independent_sources, 3);
    // Shared edge capacity across 2 intermediaries (p-b -> m1 -> p-a and p-b -> m2 -> p-a)
    // deducts at most the 100 iron transferred on p-a -> p-b, keeping p-a <-> p-b alloy/data trade qualified.
    for (id, f, t) in [
        ("sh1", "p-a", "p-b"),
        ("sh2", "p-b", "m1"),
        ("sh3", "m1", "p-a"),
        ("sh4", "p-b", "m2"),
        ("sh5", "m2", "p-a"),
    ] {
        ledger
            .record_exchange_transfer_leg_v1(leg(id, f, t, "iron", 100, 1, 170))
            .unwrap();
    }
    let rep2 = ledger
        .evaluate_agent_acquisition_qualification_v1("p-a", 300, None, None)
        .unwrap();
    assert!(
        rep2.qualified_exchange_counterparties
            .contains(&"p-b".to_string())
    );
    let mut s1 = leg("syb1", "p-a", "p-s1", "alloy", 50, 10, 180);
    s1.to_source_owner_id = "own-shared-sybil".into();
    let mut s2 = leg("syb2", "p-s1", "p-a", "data", 500, 1, 181);
    s2.from_source_owner_id = "own-shared-sybil".into();
    let mut s3 = leg("syb3", "p-a", "p-s2", "alloy", 50, 10, 182);
    s3.to_source_owner_id = "own-shared-sybil".into();
    let mut s4 = leg("syb4", "p-s2", "p-a", "data", 500, 1, 183);
    s4.from_source_owner_id = "own-shared-sybil".into();
    for l in [s1, s2, s3, s4] {
        ledger.record_exchange_transfer_leg_v1(l).unwrap();
    }
    let rep3 = ledger
        .evaluate_agent_acquisition_qualification_v1("p-a", 300, None, None)
        .unwrap();
    assert_eq!(
        rep3.qualified_exchange_counterparties,
        vec!["p-b".to_string(), "p-s1".to_string()]
    );
    assert_eq!(rep3.total_qualified_independent_sources, 4);
    assert_eq!(rep3.acquisition_reputation_units_v1(), 20);
    // Corridor samples with empty receiver_source_owner_id or sharing own-shared-sybil fail closed.
    ledger
        .record_corridor_checkpoint_outcome_v1(CorridorReliabilitySampleV1 {
            receipt_id: "cor-no-owner".into(),
            provider_principal_id: "p-a".into(),
            provider_source_owner_id: "own-p-a".into(),
            provider_tenure_generation: 1,
            receiver_principal_id: "p-g".into(),
            receiver_source_owner_id: String::new(),
            work_units_delivered: 200,
            disposition: CorridorTailDispositionKindV1::FullFulfilledNoShortfall,
            settled_at_tick: 190,
        })
        .unwrap();
    ledger
        .record_corridor_checkpoint_outcome_v1(CorridorReliabilitySampleV1 {
            receipt_id: "cor-sybil-owner".into(),
            provider_principal_id: "p-a".into(),
            provider_source_owner_id: "own-p-a".into(),
            provider_tenure_generation: 1,
            receiver_principal_id: "p-h".into(),
            receiver_source_owner_id: "own-shared-sybil".into(),
            work_units_delivered: 200,
            disposition: CorridorTailDispositionKindV1::FullFulfilledNoShortfall,
            settled_at_tick: 191,
        })
        .unwrap();
    let rep4 = ledger
        .evaluate_agent_acquisition_qualification_v1("p-a", 300, None, None)
        .unwrap();
    assert_eq!(
        rep4.qualified_corridor_counterparties,
        vec!["p-f".to_string()]
    );
    assert_eq!(rep4.total_qualified_independent_sources, 4);
    // Completing an exchange with region-north deduplicates across exchange & SC-31 (still 4 sources, not 5).
    ledger
        .record_exchange_transfer_leg_v1(leg("rn1", "p-a", "region-north", "alloy", 50, 10, 192))
        .unwrap();
    ledger
        .record_exchange_transfer_leg_v1(leg("rn2", "region-north", "p-a", "data", 500, 1, 193))
        .unwrap();
    let rep5 = ledger
        .evaluate_agent_acquisition_qualification_v1("p-a", 300, None, None)
        .unwrap();
    assert_eq!(rep5.total_qualified_independent_sources, 4);
    // Zero-net 2-hop round trips on intermediary edges (p-b <-> m3 and p-a <-> m3) must not forge a 3-hop cycle deduction.
    for (id, f, t) in [
        ("rt1", "p-b", "m3"),
        ("rt2", "m3", "p-b"),
        ("rt3", "p-a", "m3"),
        ("rt4", "m3", "p-a"),
    ] {
        ledger
            .record_exchange_transfer_leg_v1(leg(id, f, t, "alloy", 50, 10, 195))
            .unwrap();
    }
    let rep6 = ledger
        .evaluate_agent_acquisition_qualification_v1("p-a", 300, None, None)
        .unwrap();
    assert!(
        rep6.qualified_exchange_counterparties
            .contains(&"p-b".to_string())
    );
}

#[test]
fn three_orthogonal_tracks_reject_social_declarations_omit_composite_score_and_isolate_tenure() {
    let mut ledger = MeritReputationLedgerV1::new_active();
    assert_eq!(
        ledger.reject_declarative_social_fact_for_merit_v1("PublishSocialFact"),
        Err(Phase4Wave2ContractErrorV1::DeclarativeSocialFactRejectedForMerit)
    );
    ledger
        .record_corridor_checkpoint_outcome_v1(CorridorReliabilitySampleV1 {
            receipt_id: "cor-r1".into(),
            provider_principal_id: "p-a".into(),
            provider_source_owner_id: "own-p-a".into(),
            provider_tenure_generation: 1,
            receiver_principal_id: "p-b".into(),
            receiver_source_owner_id: "own-p-b".into(),
            work_units_delivered: 120,
            disposition: CorridorTailDispositionKindV1::NeutralForceMajeureOrReceiverBlockedRefund,
            settled_at_tick: 200,
        })
        .unwrap();
    ledger
        .record_frontier_pioneer_utility_v1(FrontierSurveyUtilitySampleV1 {
            receipt_id: "fr-r1".into(),
            principal_id: "p-a".into(),
            tenure_generation: 1,
            kind: FrontierUtilityKindV1::ConsumedPioneerWindow,
            settled_at_tick: 210,
        })
        .unwrap();
    ledger
        .record_crisis_steward_action_v1(CrisisStewardSampleV1 {
            receipt_id: "cr-r1".into(),
            principal_id: "p-a".into(),
            tenure_generation: 1,
            kind: CrisisStewardKindV1::EmergencyBeaconResupply,
            settled_at_tick: 220,
        })
        .unwrap();

    let g1 = ledger.project_contextual_track_summary_v1("p-a", 300, None);
    let json_g1 = serde_json::to_string(&g1).unwrap();
    assert!(!json_g1.contains("total_score") && !json_g1.contains("global_reputation"));
    assert_eq!(g1.corridor_reliability.neutral_storm_exempt_closures, 1);
    assert_eq!(g1.frontier_survey_utility.consumed_pioneer_windows, 1);
    assert_eq!(g1.crisis_steward.emergency_beacon_resupplies, 1);

    // Tenure generation rotation prevents inheriting prior personal merit.
    ledger
        .rotate_principal_tenure_generation_v1("p-a", 2)
        .unwrap();
    // Delayed ingestion of a generation-1 exchange leg after rotating p-a to generation 2 stays isolated from generation 2.
    ledger
        .record_exchange_transfer_leg_v1(leg("late-g1-1", "p-a", "p-z", "alloy", 50, 10, 230))
        .unwrap();
    ledger
        .record_exchange_transfer_leg_v1(leg("late-g1-2", "p-z", "p-a", "data", 500, 1, 231))
        .unwrap();
    let acq_g2 = ledger
        .evaluate_agent_acquisition_qualification_v1("p-a", 300, None, None)
        .unwrap();
    assert_eq!(acq_g2.total_qualified_independent_sources, 0);
    let g2 = ledger.project_contextual_track_summary_v1("p-a", 300, None);
    assert_eq!(g2.corridor_reliability.neutral_storm_exempt_closures, 0);
    assert_eq!(g2.frontier_survey_utility.consumed_pioneer_windows, 0);
    assert_eq!(g2.crisis_steward.emergency_beacon_resupplies, 0);
    let encoded = serde_json::to_vec(&ledger).unwrap();
    let decoded: MeritReputationLedgerV1 = serde_json::from_slice(&encoded).unwrap();
    assert_eq!(decoded, ledger);
}
