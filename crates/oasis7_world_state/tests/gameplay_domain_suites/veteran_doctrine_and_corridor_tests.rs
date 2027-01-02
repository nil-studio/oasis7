use oasis7_agent_api::phase4_veteran_corridor_reputation::{
    CORRIDOR_RESOLUTION_MODE, CorridorCheckpointSpecV1, CorridorDisputeModeV1,
    CorridorSubjectKindV1, CorridorTailDispositionKindV1, CorridorTailExemptionFactsV1,
    CorridorTemplateV1, DoctrineCardStateV1, DoctrineOverrideOpV1, OperationalDoctrineKindV1,
    Phase4Wave2ContractErrorV1,
};
use oasis7_world_state::WorldState;

use oasis7_world_state::veteran_doctrine_and_corridor::*;

#[test]
fn default_world_state_keeps_wave2_doctrine_corridor_disabled() {
    let ws = WorldState::default();
    assert!(!world_phase4_wave2_doctrine_corridor_mode(&ws).is_active());
}

#[test]
fn doctrine_unlock_pin_mute_retire_and_owner_generation_rotation_isolate_preferences() {
    let mut ledger = VeteranDoctrineAndCorridorLedgerV1::new_active();
    let kind = OperationalDoctrineKindV1::StormHardenedHauler;
    for id in ["storm-r1", "storm-r2", "storm-r3"] {
        ledger
            .record_agent_milestone_receipt_v1("agent-1", 1, kind, id)
            .unwrap();
    }
    ledger
        .register_doctrine_bound_pending_request_v1("agent-1", 1, "pend-req-1")
        .unwrap();

    let card = ledger
        .unlock_veteran_doctrine_card_v1(UnlockDoctrineCardInputV1 {
            request_id: "unlock-1".into(),
            agent_id: "agent-1".into(),
            owner_generation: 1,
            slot_index: 0,
            doctrine_kind: kind,
            trigger_receipt_refs: vec!["storm-r1".into(), "storm-r2".into(), "storm-r3".into()],
            preferred_posture: None,
            tradeoff_constraint: None,
            pinned: true,
            existing_non_doctrine_memory_bytes: 512,
            unlocked_at_tick: 90,
        })
        .unwrap();
    assert_eq!(card.state, DoctrineCardStateV1::Active);
    assert_eq!(
        ledger
            .active_doctrine_cards_for_harness_v1("agent-1", 1)
            .len(),
        1
    );

    // Muting freezes active pending requests so they cannot auto-resume under old assumptions.
    let muted = ledger
        .apply_doctrine_override_v1("agent-1", 1, 0, DoctrineOverrideOpV1::Mute, 512)
        .unwrap();
    assert_eq!(muted.state, DoctrineCardStateV1::Muted);
    assert!(
        ledger.agent_doctrines["agent-1"]
            .frozen_pending_requests_requiring_reconfirm
            .contains("pend-req-1")
    );
    let reactivated = ledger
        .apply_doctrine_override_v1("agent-1", 1, 0, DoctrineOverrideOpV1::Activate, 512)
        .unwrap();
    assert_eq!(reactivated.state, DoctrineCardStateV1::Active);

    // Rotating owner_generation clears active cards for generation 2 while keeping anonymized provenance.
    ledger
        .rotate_agent_owner_generation_v1("agent-1", 2)
        .unwrap();
    assert!(
        ledger
            .active_doctrine_cards_for_harness_v1("agent-1", 1)
            .is_empty()
    );
    assert!(
        ledger
            .active_doctrine_cards_for_harness_v1("agent-1", 2)
            .is_empty()
    );
    assert_eq!(ledger.provenance_plaques.len(), 1);
    assert_eq!(ledger.provenance_plaques[0].milestone_receipt_count, 3);
    assert!(
        ledger.agent_doctrines["agent-1"]
            .doctrine_unlock_receipts
            .is_empty()
    );
    assert_eq!(
        ledger.unlock_veteran_doctrine_card_v1(UnlockDoctrineCardInputV1 {
            request_id: "unlock-1".into(),
            agent_id: "agent-1".into(),
            owner_generation: 1,
            slot_index: 0,
            doctrine_kind: kind,
            trigger_receipt_refs: vec!["storm-r1".into(), "storm-r2".into(), "storm-r3".into()],
            preferred_posture: None,
            tradeoff_constraint: None,
            pinned: true,
            existing_non_doctrine_memory_bytes: 512,
            unlocked_at_tick: 95,
        }),
        Err(Phase4Wave2ContractErrorV1::OwnerGenerationMismatch {
            expected: 2,
            actual: 1,
        })
    );
}

#[test]
fn fast_corridor_settles_proportional_units_storm_force_majeure_refund_and_unexcused_shortfall() {
    let mut ledger = VeteranDoctrineAndCorridorLedgerV1::new_active();
    let tpl = CorridorTemplateV1 {
        corridor_id: "cor-pwr-1".into(),
        lineage_id: "lin-pwr-1".into(),
        provider_principal_id: "prov-1".into(),
        receiver_principal_id: "recv-1".into(),
        subject: CorridorSubjectKindV1::ColocatedElectricityDelivery {
            location_id: "loc-alpha".into(),
        },
        grace_ticks_q: 20,
        dispute_mode: CorridorDisputeModeV1::DeterministicReceiptAutoSettle,
        operational_fee_hold_data: 32,
        closure_fee_hold_data: 32,
        checkpoints: vec![
            CorridorCheckpointSpecV1 {
                checkpoint_index: 0,
                opens_at_tick: 10,
                due_at_tick: 50,
                quantity_q: 10,
                unit_price_data_p: 20,
                unit_collateral_c: 5,
            },
            CorridorCheckpointSpecV1 {
                checkpoint_index: 1,
                opens_at_tick: 80,
                due_at_tick: 120,
                quantity_q: 10,
                unit_price_data_p: 20,
                unit_collateral_c: 5,
            },
        ],
    };
    assert_eq!(
        ledger.activate_corridor_template_v1("act-too-late", tpl.clone(), 10),
        Err(Phase4Wave2ContractErrorV1::InvalidCorridorCheckpointSchedule)
    );
    let act = ledger
        .activate_corridor_template_v1("act-1", tpl, 5)
        .unwrap();
    assert_eq!(act.locked_receiver_price_data, 400);
    assert_eq!(act.locked_provider_collateral_data, 100);

    // Checkpoint 0: deliver [0, 6), reject overlapping [5, 8), then storm overlap at due+Q triggers neutral refund on remaining 4 units.
    let del = ledger
        .deliver_corridor_checkpoint_range_v1(DeliverCorridorUnitsInputV1 {
            request_id: "del-0".into(),
            corridor_id: "cor-pwr-1".into(),
            checkpoint_index: 0,
            unit_start: 0,
            unit_end: 6,
            delivered_at_tick: 30,
        })
        .unwrap();
    assert_eq!(del.paid_to_provider_data, 120);
    assert_eq!(del.released_to_provider_collateral_data, 30);
    assert_eq!(
        ledger.deliver_corridor_checkpoint_range_v1(DeliverCorridorUnitsInputV1 {
            request_id: "del-overlap".into(),
            corridor_id: "cor-pwr-1".into(),
            checkpoint_index: 0,
            unit_start: 5,
            unit_end: 8,
            delivered_at_tick: 35,
        }),
        Err(Phase4Wave2ContractErrorV1::UnitRangeInvalidOrOverlapping)
    );

    let tail0 = ledger
        .settle_corridor_checkpoint_tail_v1(SettleCorridorCheckpointTailInputV1 {
            request_id: "tail-0".into(),
            corridor_id: "cor-pwr-1".into(),
            checkpoint_index: 0,
            current_tick: 70, // due_at(50) + Q(20)
            exemption_facts: CorridorTailExemptionFactsV1 {
                receiver_revoked_access_or_buffer_full: false,
                overlapping_confirmed_storm_crisis_ids: vec!["crisis-storm-9".into()],
            },
        })
        .unwrap();
    assert_eq!(
        tail0.disposition,
        CorridorTailDispositionKindV1::NeutralForceMajeureOrReceiverBlockedRefund
    );
    assert_eq!(tail0.refunded_to_receiver_price_data, 80);
    assert_eq!(tail0.released_to_provider_collateral_data, 20);
    assert_eq!(tail0.compensated_to_receiver_collateral_data, 0);
    assert_eq!(tail0.resolution_mode, CORRIDOR_RESOLUTION_MODE);

    // Checkpoint 1: unexcused shortfall of all 10 units at tick 140 compensates receiver with 50 Data collateral.
    let tail1 = ledger
        .settle_corridor_checkpoint_tail_v1(SettleCorridorCheckpointTailInputV1 {
            request_id: "tail-1".into(),
            corridor_id: "cor-pwr-1".into(),
            checkpoint_index: 1,
            current_tick: 140,
            exemption_facts: CorridorTailExemptionFactsV1::default(),
        })
        .unwrap();
    assert_eq!(
        tail1.disposition,
        CorridorTailDispositionKindV1::ProviderShortfallLiquidatedCompensation
    );
    assert_eq!(tail1.refunded_to_receiver_price_data, 200);
    assert_eq!(tail1.compensated_to_receiver_collateral_data, 50);
    assert_eq!(tail1.released_to_provider_collateral_data, 0);
    // Retry at later tick preserves original settled_at_tick; JSON round-trip preserves full ledger.
    let retry_tail1 = ledger
        .settle_corridor_checkpoint_tail_v1(SettleCorridorCheckpointTailInputV1 {
            request_id: "tail-1".into(),
            corridor_id: "cor-pwr-1".into(),
            checkpoint_index: 1,
            current_tick: 155,
            exemption_facts: CorridorTailExemptionFactsV1::default(),
        })
        .unwrap();
    assert_eq!(retry_tail1.settled_at_tick, 140);
    let encoded = serde_json::to_vec(&ledger).unwrap();
    let decoded: VeteranDoctrineAndCorridorLedgerV1 = serde_json::from_slice(&encoded).unwrap();
    assert_eq!(decoded, ledger);
}
