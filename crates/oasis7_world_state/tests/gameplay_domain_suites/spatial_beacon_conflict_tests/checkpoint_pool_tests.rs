use super::*;
#[test]
fn conflict_checkpoint_pool_enforces_war_defer_default_physical_sustainment_contractor_isolation_and_128kib_budget()
 {
    let mut state = WorldState {
        time: 20,
        ..Default::default()
    };
    assert_eq!(
        state.active_conflict_settlement_profile(),
        ConflictSettlementProfileV1::LegacyCoreDefer
    );
    let participants: BTreeSet<String> = ["atk-1", "atk-2", "def-1", "def-2"]
        .into_iter()
        .map(str::to_string)
        .collect();
    assert_beacon_conflict_state_err(
        &state.open_governed_conflict_instance(
            "conflict-1",
            "branch-main",
            "alliance.red",
            "alliance.blue",
            4,
            2,
            participants.clone(),
            &["cp-alpha".to_string()],
            20,
        ),
        "state .open_governed_conflict_instance( \"conflict-1\", \"branch-main...",
    );
    state
        .set_versioned_conflict_settlement_profile(
            ConflictSettlementProfileV1::CheckpointLogisticsV1,
        )
        .expect("enable versioned conflict profile");
    let max_participants: BTreeSet<String> =
        (0..16).map(|i| format!("participant-{i:02}")).collect();
    let max_checkpoints: Vec<String> = (0..16).map(|i| format!("checkpoint-{i:02}")).collect();
    let (max_instance, _) = state
        .open_governed_conflict_instance(
            "conflict-budget-max",
            "branch-main",
            "alliance.red",
            "alliance.blue",
            5,
            2,
            max_participants,
            &max_checkpoints,
            20,
        )
        .expect("open 16-checkpoint conflict instance");
    let (pool_bytes, instance_bytes) = max_instance
        .validate_byte_budgets()
        .expect("validate budgets");
    assert!(pool_bytes <= MAX_CHECKPOINT_POOL_TOTAL_BYTES);
    assert!(instance_bytes <= MAX_GOVERNED_CONFLICT_INSTANCE_BYTES);
    let mut worst = max_instance.clone();
    worst.checkpoints.clear();
    for i in 0..16 {
        let long_id = format!("cp-{i:02}-{}", "x".repeat(MAX_CHECKPOINT_ID_BYTES - 6));
        let mut p = ConflictCheckpointSupplyPool::new(&long_id, 10, u64::MAX);
        p.window_index = u32::MAX;
        p.attacker_delivered_units = u64::MAX;
        p.defender_delivered_units = u64::MAX;
        p.consecutive_attacker_windows = u32::MAX;
        p.consumed_delivery_count = u32::MAX;
        p.last_consumed_delivery_root = *blake3::hash(long_id.as_bytes()).as_bytes();
        assert!(p.encoded_cbor_len() <= MAX_CHECKPOINT_POOL_SLOT_BYTES);
        worst.checkpoints.insert(long_id, p);
    }
    assert!(worst.validate_byte_budgets().is_ok());
    let (conflict, _) = state
        .open_governed_conflict_instance(
            "conflict-belt",
            "branch-main",
            "alliance.red",
            "alliance.blue",
            3,
            2,
            participants,
            &["cp-belt".to_string()],
            20,
        )
        .expect("open belt conflict");
    assert!(conflict.is_isolated_non_participant("solo-smith"));
    for (tag, zero_payload) in [
        (
            "headcount",
            CheckpointSupplyPayloadV1::NominalMemberOrRemoteStock {
                nominal_member_count: 50,
                remote_stock_units: 10_000,
            },
        ),
        (
            "in-transit",
            CheckpointSupplyPayloadV1::SettledMaterialArrival {
                material_kind: "alloy_plate".into(),
                amount: 100,
                destination_checkpoint_id: "cp-belt".into(),
                in_transit_unarrived: true,
                remote_undelivered_stock: false,
            },
        ),
        (
            "unmounted-drone",
            CheckpointSupplyPayloadV1::MountedLogisticsDroneCapacity {
                slot_id: "unmounted-inv".into(),
                host_checkpoint_id: "cp-belt".into(),
                active_mounted: false,
                service_units: 10,
            },
        ),
    ] {
        let (outcome, _) = state
            .ingest_checkpoint_supply_delivery(
                "conflict-belt",
                "cp-belt",
                &CheckpointSupplyDeliveryEvidenceV1 {
                    delivery_receipt_id: format!("zero-{tag}"),
                    world_branch_id: "branch-main".into(),
                    side: ConflictSideV1::Attacker,
                    delivering_participant_id: "atk-1".into(),
                    upstream_commercial_supplier_id: None,
                    payload: zero_payload,
                },
            )
            .expect("zero payload evaluated");
        assert_eq!(
            outcome,
            CheckpointSupplyIngestOutcomeV1::ZeroEligiblePhysicalUnits
        );
    }
    let atk_w1 = CheckpointSupplyDeliveryEvidenceV1 {
        delivery_receipt_id: "rcpt-atk-w1".into(),
        world_branch_id: "branch-main".into(),
        side: ConflictSideV1::Attacker,
        delivering_participant_id: "atk-1".into(),
        upstream_commercial_supplier_id: None,
        payload: CheckpointSupplyPayloadV1::SettledMaterialArrival {
            material_kind: "alloy_plate".into(),
            amount: 10,
            destination_checkpoint_id: "cp-belt".into(),
            in_transit_unarrived: false,
            remote_undelivered_stock: false,
        },
    };
    let (credited, _) = state
        .ingest_checkpoint_supply_delivery("conflict-belt", "cp-belt", &atk_w1)
        .expect("credit attacker w1");
    assert!(matches!(
        credited,
        CheckpointSupplyIngestOutcomeV1::Credited {
            credited_units: 40,
            ..
        }
    ));
    let (dedup, _) = state
        .ingest_checkpoint_supply_delivery("conflict-belt", "cp-belt", &atk_w1)
        .expect("replay delivery");
    assert!(matches!(
        dedup,
        CheckpointSupplyIngestOutcomeV1::DeduplicatedReplay { .. }
    ));
    let (w1_status, _) = state
        .record_checkpoint_control_window("conflict-belt")
        .expect("record window 1");
    assert_eq!(
        w1_status["cp-belt"],
        CheckpointWindowStatusV1::AttackerControlSustained
    );
    for (rcpt, side, actor, supplier, kind, amount) in [
        (
            "rcpt-atk-w2",
            ConflictSideV1::Attacker,
            "atk-1",
            None,
            "alloy_plate",
            10,
        ),
        (
            "rcpt-def-w2-beacon",
            ConflictSideV1::Defender,
            "def-1",
            Some("solo-smith".to_string()),
            "hardware_part",
            8,
        ),
    ] {
        state
            .ingest_checkpoint_supply_delivery(
                "conflict-belt",
                "cp-belt",
                &CheckpointSupplyDeliveryEvidenceV1 {
                    delivery_receipt_id: rcpt.into(),
                    world_branch_id: "branch-main".into(),
                    side,
                    delivering_participant_id: actor.into(),
                    upstream_commercial_supplier_id: supplier,
                    payload: CheckpointSupplyPayloadV1::SettledMaterialArrival {
                        material_kind: kind.into(),
                        amount,
                        destination_checkpoint_id: "cp-belt".into(),
                        in_transit_unarrived: false,
                        remote_undelivered_stock: false,
                    },
                },
            )
            .expect("credit window 2");
    }
    let (w2_status, _) = state
        .record_checkpoint_control_window("conflict-belt")
        .expect("record window 2");
    assert_eq!(
        w2_status["cp-belt"],
        CheckpointWindowStatusV1::DefenderHeldStreakBroken
    );
    let (resolution, _) = state
        .conclude_governed_conflict_instance("conflict-belt")
        .expect("conclude conflict");
    assert_eq!(
        resolution,
        ConflictResolutionOutcomeV1::DefenderHoldsStatusQuo
    );
    let reg = state.conflict_logistics_registry().expect("read registry");
    let final_inst = &reg.instances["conflict-belt"];
    assert!(!final_inst.tenure_transferred);
    assert!(final_inst.is_isolated_non_participant("solo-smith"));
    state.logistics_routes.insert(
        "edge-red-front".into(),
        LogisticsRouteV1 {
            route_id: "edge-red-front".into(),
            owner_agent_id: "atk-1".into(),
            from_ledger: MaterialLedgerId::agent("atk-1"),
            to_ledger: MaterialLedgerId::site("cp-belt"),
            kind: "alloy_plate".into(),
            distance_km: 10,
            priority: MaterialTransitPriority::Standard,
            available: true,
            capacity_units: 50,
            reserved_capacity_units: 0,
            tariff_electricity_per_unit: 1,
        },
    );
    for (aid, leader, m1, m2) in [
        ("alliance.red", "atk-1", "atk-1", "atk-2"),
        ("alliance.blue", "def-1", "def-1", "def-2"),
    ] {
        state.alliances.insert(
            aid.into(),
            crate::gameplay_state::AllianceState {
                alliance_id: aid.into(),
                members: vec![m1.into(), m2.into()],
                charter: aid.into(),
                formed_by_agent_id: leader.into(),
                formed_at: 1,
            },
        );
    }
    let quote_ext = state
        .project_conflict_logistics_quote_extension("alliance.red", "alliance.blue", 3, 20)
        .expect("quote extension available under CheckpointLogisticsV1");
    assert_eq!(
        quote_ext.defender_hold_threshold,
        DEFAULT_DEFENDER_HOLD_THRESHOLD_UNITS
    );
    assert!(quote_ext.route_loss_sensitivity_bps >= 1_000);
    assert_eq!(
        quote_ext.tie_or_starvation_outcome,
        ConflictResolutionOutcomeV1::DefenderHoldsStatusQuo
    );
}

pub(super) fn assert_beacon_conflict_state_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}
