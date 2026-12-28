use serde_json::json;

use super::*;

#[test]
fn doctrine_deck_enforces_6_slots_384b_4096b_owner_generation_and_zero_cadence_privilege() {
    let (pref, trade) =
        OperationalDoctrineKindV1::StormHardenedHauler.default_posture_and_tradeoff();
    let card = OperationalDoctrineCardV1 {
        slot_index: 0,
        owner_generation: 2,
        doctrine_kind: OperationalDoctrineKindV1::StormHardenedHauler,
        trigger_receipt_refs: vec!["r1".into(), "r2".into(), "r3".into()],
        preferred_posture: pref.into(),
        tradeoff_constraint: trade.into(),
        pinned: true,
        state: DoctrineCardStateV1::Active,
        unlocked_at_tick: 120,
    };
    assert_eq!(card.extra_wake_cadence_privilege(), 0);
    assert_eq!(card.extra_action_slots_privilege(), 0);
    let mut edge_card = card.clone();
    while serde_json::to_vec(&edge_card).unwrap().len() < 383 {
        edge_card.preferred_posture.push('x');
    }
    assert!(matches!(
        validate_doctrine_card_v1(&edge_card),
        Err(Phase4Wave2ContractErrorV1::DoctrineCardTooLarge { .. })
    ));
    let len = validate_doctrine_card_v1(&card).expect("valid card");
    assert!(len <= MAX_DOCTRINE_CARD_UTF8_BYTES);
    assert_eq!(
        validate_doctrine_deck_budget_v1(std::slice::from_ref(&card), 3, 100),
        Err(Phase4Wave2ContractErrorV1::OwnerGenerationMismatch {
            expected: 3,
            actual: 2,
        })
    );
    assert!(matches!(
        validate_doctrine_deck_budget_v1(std::slice::from_ref(&card), 2, 4_000),
        Err(Phase4Wave2ContractErrorV1::HarnessMemoryBudgetExceeded { .. })
    ));
}

#[test]
fn corridor_template_enforces_2_to_4_checkpoints_25pct_collateral_cap_and_4kib_envelope() {
    let mut tpl = CorridorTemplateV1 {
        corridor_id: "cor-1".into(),
        lineage_id: "lin-cor-1".into(),
        provider_principal_id: "prov-a".into(),
        receiver_principal_id: "recv-b".into(),
        subject: CorridorSubjectKindV1::ColocatedElectricityDelivery {
            location_id: "loc-hub".into(),
        },
        grace_ticks_q: 30,
        dispute_mode: CorridorDisputeModeV1::DeterministicReceiptAutoSettle,
        operational_fee_hold_data: 40,
        closure_fee_hold_data: 40,
        checkpoints: vec![
            CorridorCheckpointSpecV1 {
                checkpoint_index: 0,
                opens_at_tick: 10,
                due_at_tick: 50,
                quantity_q: 20,
                unit_price_data_p: 10,
                unit_collateral_c: 3, // ceil(10 * 2500 / 10000) == 3
            },
            CorridorCheckpointSpecV1 {
                checkpoint_index: 1,
                opens_at_tick: 80,
                due_at_tick: 120,
                quantity_q: 20,
                unit_price_data_p: 10,
                unit_collateral_c: 2,
            },
        ],
    };
    assert_eq!(validate_corridor_template_v1(&tpl).unwrap(), (400, 100));
    let mut overflow_tpl = tpl.clone();
    overflow_tpl.grace_ticks_q = u64::MAX;
    assert_eq!(
        validate_corridor_template_v1(&overflow_tpl),
        Err(Phase4Wave2ContractErrorV1::ArithmeticOverflow)
    );
    let mut zero_coll = tpl.clone();
    zero_coll.checkpoints[0].unit_collateral_c = 0;
    assert_eq!(
        validate_corridor_template_v1(&zero_coll),
        Err(Phase4Wave2ContractErrorV1::InvalidCorridorCheckpointSchedule)
    );
    tpl.checkpoints[0].unit_collateral_c = 4;
    assert!(matches!(
        validate_corridor_template_v1(&tpl),
        Err(Phase4Wave2ContractErrorV1::CorridorCollateralCapExceeded { max_allowed: 3, .. })
    ));
}

#[test]
fn per_asset_leg_netting_admits_large_cross_asset_trade_and_blocks_micro_and_roundtrip_wash() {
    // 1. Equivalent cross-asset trade: A delivers 100 iron (w=10 => 1000) for B's 1000 Data (w=1 => 1000).
    let mut legs = vec![
        AssetTransferLegSampleV1 {
            receipt_id: "tx-1".into(),
            from_principal_id: "p-a".into(),
            from_tenure_generation: 1,
            to_principal_id: "p-b".into(),
            to_tenure_generation: 1,
            from_source_owner_id: "own-a".into(),
            to_source_owner_id: "own-b".into(),
            asset_kind: "iron_ingot".into(),
            quantity: 100,
            unit_work_weight: 10,
            settled_at_tick: 500,
        },
        AssetTransferLegSampleV1 {
            receipt_id: "tx-2".into(),
            from_principal_id: "p-b".into(),
            from_tenure_generation: 1,
            to_principal_id: "p-a".into(),
            to_tenure_generation: 1,
            from_source_owner_id: "own-b".into(),
            to_source_owner_id: "own-a".into(),
            asset_kind: "data".into(),
            quantity: 1_000,
            unit_work_weight: 1,
            settled_at_tick: 505,
        },
    ];
    let ok = evaluate_per_asset_leg_pair_qualification_v1(
        "p-a",
        "p-b",
        &legs,
        &PairExchangeEvalParamsV1 {
            window_end_tick: 600,
            window_ticks: 600,
            cycle_return_work_units_ab: 0,
            cycle_return_work_units_ba: 0,
            min_substantive_exchange_work_units: 100,
        },
    )
    .unwrap();
    assert!(ok.qualified && ok.min_bilateral_net_work_units == 1_000);

    // 2. Round-trip same-asset reversal zeroes out per-asset delta_k(A, B).
    legs.push(AssetTransferLegSampleV1 {
        receipt_id: "tx-3-rev".into(),
        from_principal_id: "p-b".into(),
        from_tenure_generation: 1,
        to_principal_id: "p-a".into(),
        to_tenure_generation: 1,
        from_source_owner_id: "own-b".into(),
        to_source_owner_id: "own-a".into(),
        asset_kind: "iron_ingot".into(),
        quantity: 100,
        unit_work_weight: 10,
        settled_at_tick: 520,
    });
    let washed = evaluate_per_asset_leg_pair_qualification_v1(
        "p-a",
        "p-b",
        &legs,
        &PairExchangeEvalParamsV1 {
            window_end_tick: 600,
            window_ticks: 600,
            cycle_return_work_units_ab: 0,
            cycle_return_work_units_ba: 0,
            min_substantive_exchange_work_units: 100,
        },
    )
    .unwrap();
    assert!(!washed.qualified && washed.min_bilateral_net_work_units == 0);

    // 3. 5 x 1 micro-swaps fail min_substantive_exchange_work_units (5 < 100).
    let mut micro = Vec::new();
    for i in 0..5 {
        micro.push(AssetTransferLegSampleV1 {
            receipt_id: format!("m-ab-{i}"),
            from_principal_id: "p-a".into(),
            from_tenure_generation: 1,
            to_principal_id: "p-b".into(),
            to_tenure_generation: 1,
            from_source_owner_id: "own-a".into(),
            to_source_owner_id: "own-b".into(),
            asset_kind: "iron_ingot".into(),
            quantity: 1,
            unit_work_weight: 1,
            settled_at_tick: 400 + i,
        });
        micro.push(AssetTransferLegSampleV1 {
            receipt_id: format!("m-ba-{i}"),
            from_principal_id: "p-b".into(),
            from_tenure_generation: 1,
            to_principal_id: "p-a".into(),
            to_tenure_generation: 1,
            from_source_owner_id: "own-b".into(),
            to_source_owner_id: "own-a".into(),
            asset_kind: "data".into(),
            quantity: 1,
            unit_work_weight: 1,
            settled_at_tick: 400 + i,
        });
    }
    let micro_res = evaluate_per_asset_leg_pair_qualification_v1(
        "p-a",
        "p-b",
        &micro,
        &PairExchangeEvalParamsV1 {
            window_end_tick: 600,
            window_ticks: 600,
            cycle_return_work_units_ab: 0,
            cycle_return_work_units_ba: 0,
            min_substantive_exchange_work_units: 100,
        },
    )
    .unwrap();
    assert!(!micro_res.qualified && micro_res.min_bilateral_net_work_units == 5);
    // 4. Empty source-owner provenance fails closed (qualified == false).
    let mut missing_owner = vec![legs[0].clone(), legs[1].clone()];
    missing_owner[0].from_source_owner_id.clear();
    let no_prov = evaluate_per_asset_leg_pair_qualification_v1(
        "p-a",
        "p-b",
        &missing_owner,
        &PairExchangeEvalParamsV1 {
            window_end_tick: 600,
            window_ticks: 600,
            cycle_return_work_units_ab: 0,
            cycle_return_work_units_ba: 0,
            min_substantive_exchange_work_units: 100,
        },
    )
    .unwrap();
    assert!(!no_prov.qualified && no_prov.min_bilateral_net_work_units == 0);
}

#[test]
fn tactical_digest_truncates_within_8kib_and_chronicle_card_fails_closed_on_private_keys() {
    let mut digest = TacticalDigestV1 {
        world_id: "oasis-main".into(),
        source_cut_tick: 900,
        since_tick: 300,
        prior_outcome_unknown_count: 2,
        recent_triplets: (0..5)
            .map(|i| TacticalReportTripletV1 {
                receipt_id: format!("r-{i}"),
                settled_at_tick: 800 + i,
                action_label: "deliver".into(),
                outcome_label: "settled".into(),
                impact_label: "+200 Data".into(),
            })
            .collect(),
        pinned_dilemmas: vec![],
        fleet_status: vec![],
        active_countdowns: vec![],
        next_milestone_preview: Some("80% to CorridorRelayAnchor".into()),
        truncated: false,
    };
    let bytes = enforce_tactical_digest_budget_v1(&mut digest).unwrap();
    assert!(bytes <= MAX_TACTICAL_DIGEST_UTF8_BYTES && digest.truncated);
    assert_eq!(digest.recent_triplets.len(), MAX_TACTICAL_TRIPLETS);
    assert_eq!(digest.prior_outcome_unknown_count, 2);

    assert!(matches!(
        build_sanitized_chronicle_card_v1(&json!({
            "schema_version": 1,
            "world_epoch_label": "E1",
            "rules_version": 1,
            "tick_range": [10, 50],
            "milestone_kind": "first_ingot",
            "landmark_glyph_flags": ["smelter"],
            "receipt_commitment_prefix": "a1b2c3d4",
            "counterparty_id": "secret-bob"
        })),
        Err(Phase4Wave2ContractErrorV1::ChronicleWhitelistViolation { .. })
    ));
    let clean = build_sanitized_chronicle_card_v1(&json!({
        "schema_version": 1,
        "world_epoch_label": "E1",
        "rules_version": 1,
        "tick_range": [10, 50],
        "milestone_kind": "first_ingot",
        "landmark_glyph_flags": ["smelter"],
        "opt_in_display_tag": "Pioneer-07",
        "receipt_commitment_prefix": "a1b2c3d4"
    }))
    .expect("whitelisted chronicle card");
    assert_eq!(clean.milestone_kind, "first_ingot");
}
