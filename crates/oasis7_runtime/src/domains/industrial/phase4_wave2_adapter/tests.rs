use oasis7_agent_api::phase4_veteran_corridor_reputation::{
    CorridorCheckpointSpecV1, CorridorDisputeModeV1, CorridorSubjectKindV1,
    CorridorTailDispositionKindV1, CorridorTemplateV1,
};
use oasis7_agent_api::spatial_beacon::{CrisisInstanceV2, CrisisRuleModifier, SpatialCrisisAnchor};
use oasis7_agent_api::world_action::{
    Action, GeoPos, MaterialLedgerId, MaterialTransitPriority, ResourceKind,
};
use oasis7_agent_api::world_geometry::ChunkCoord;

use super::*;

fn setup_world_with_agents() -> World {
    let mut w = World::new();
    for (id, data, elec) in [
        ("prov-a", 1_000, 500),
        ("recv-b", 2_000, 50),
        ("peer-c", 1_000, 50),
    ] {
        w.append_event(
            WorldEventBody::Domain(DomainEvent::AgentRegistered {
                registration_contract_version: 0,
                agent_id: id.into(),
                pos: GeoPos::new(0, 0, 0),
            }),
            None,
        )
        .unwrap();
        let ag = w.state.agents.get_mut(id).unwrap();
        ag.state.resources.set(ResourceKind::Data, data);
        ag.state.resources.set(ResourceKind::Electricity, elec);
    }
    w.enable_phase4_wave2_doctrine_corridor_and_merit().unwrap();
    w
}

fn two_cp_template(id: &str, subject: CorridorSubjectKindV1) -> CorridorTemplateV1 {
    CorridorTemplateV1 {
        corridor_id: id.into(),
        lineage_id: format!("lin-{id}"),
        provider_principal_id: "prov-a".into(),
        receiver_principal_id: "recv-b".into(),
        subject,
        grace_ticks_q: 15,
        dispute_mode: CorridorDisputeModeV1::DeterministicReceiptAutoSettle,
        operational_fee_hold_data: 10,
        closure_fee_hold_data: 10,
        checkpoints: vec![
            CorridorCheckpointSpecV1 {
                checkpoint_index: 0,
                opens_at_tick: 10,
                due_at_tick: 40,
                quantity_q: 10,
                unit_price_data_p: 20,
                unit_collateral_c: 5,
            },
            CorridorCheckpointSpecV1 {
                checkpoint_index: 1,
                opens_at_tick: 60,
                due_at_tick: 90,
                quantity_q: 10,
                unit_price_data_p: 20,
                unit_collateral_c: 5,
            },
        ],
    }
}

#[test]
fn electricity_corridor_atomic_rollback_and_scoped_spatial_storm_exemption() {
    let mut w = setup_world_with_agents();
    w.state.time = 5;
    let tpl = two_cp_template(
        "cor-e-1",
        CorridorSubjectKindV1::ColocatedElectricityDelivery {
            location_id: "loc-1".into(),
        },
    );
    let total_data_before: i64 = w
        .state
        .agents
        .values()
        .map(|a| a.state.resources.get(ResourceKind::Data))
        .sum();
    w.activate_fast_corridor_journaled("act-e1", tpl.clone())
        .unwrap();
    w.state.time = 6;
    w.activate_fast_corridor_journaled("act-e1", tpl).unwrap();

    // Atomic rollback check: if provider Data overflows i64::MAX on payout, Electricity & journal stay untouched
    w.state.time = 25;
    w.state
        .agents
        .get_mut("prov-a")
        .unwrap()
        .state
        .resources
        .set(ResourceKind::Data, i64::MAX);
    let j_len = w.journal.events.len();
    assert!(
        w.deliver_fast_corridor_range_journaled(DeliverFastCorridorRangeRequestV1 {
            request_id: "del-overflow".into(),
            corridor_id: "cor-e-1".into(),
            checkpoint_index: 0,
            unit_start: 0,
            unit_end: 10,
            settled_logistics_event_id: None,
        })
        .is_err()
    );
    assert_eq!(w.journal.events.len(), j_len);
    assert_eq!(
        w.state.agents["recv-b"]
            .state
            .resources
            .get(ResourceKind::Electricity),
        50
    );
    w.state
        .agents
        .get_mut("prov-a")
        .unwrap()
        .state
        .resources
        .set(ResourceKind::Data, 900);

    w.deliver_fast_corridor_range_journaled(DeliverFastCorridorRangeRequestV1 {
        request_id: "del-cp0".into(),
        corridor_id: "cor-e-1".into(),
        checkpoint_index: 0,
        unit_start: 0,
        unit_end: 10,
        settled_logistics_event_id: None,
    })
    .unwrap();
    w.state.time = 55;
    let t0 = w
        .settle_fast_corridor_tail_journaled(SettleFastCorridorTailRequestV1 {
            request_id: "tail-cp0".into(),
            corridor_id: "cor-e-1".into(),
            checkpoint_index: 0,
            receiver_revoked_access_or_buffer_full: false,
        })
        .unwrap();
    assert!(t0.completed_on_time);

    // Unrelated chunk storm (5,0,0) does NOT exempt; matching chunk (0,0,0) storm DOES exempt!
    let mut mod_storm = CrisisRuleModifier::identity();
    mod_storm.power_attenuation_bps = 4_000;
    for (id, x) in [("storm-far", 5), ("storm-local", 0)] {
        let anchor = SpatialCrisisAnchor::Chunk(ChunkCoord { x, y: 0, z: 0 });
        let c = CrisisInstanceV2::new_checked(
            id,
            "solar_storm",
            3,
            anchor,
            56,
            4,
            70,
            110,
            mod_storm,
            56,
        )
        .unwrap();
        w.state.register_spatial_crisis_v2(c, 56).unwrap();
    }

    w.state.time = 105;
    let t1 = w
        .settle_fast_corridor_tail_journaled(SettleFastCorridorTailRequestV1 {
            request_id: "tail-cp1".into(),
            corridor_id: "cor-e-1".into(),
            checkpoint_index: 1,
            receiver_revoked_access_or_buffer_full: false,
        })
        .unwrap();
    assert_eq!(
        t1.disposition,
        CorridorTailDispositionKindV1::NeutralForceMajeureOrReceiverBlockedRefund
    );
    let total_data_after: i64 = w
        .state
        .agents
        .values()
        .map(|a| a.state.resources.get(ResourceKind::Data))
        .sum();
    assert_eq!(total_data_before, total_data_after);
}

#[test]
fn material_corridor_requires_native_transit_completion_and_anti_wash_merit_works() {
    let mut w = setup_world_with_agents();
    w.state
        .material_ledgers
        .entry(MaterialLedgerId::agent("prov-a"))
        .or_default()
        .insert("iron_ingot".into(), 50);
    w.submit_action(Action::RegisterLogisticsRoute {
        requester_agent_id: "prov-a".into(),
        from_ledger: MaterialLedgerId::agent("prov-a"),
        to_ledger: MaterialLedgerId::agent("recv-b"),
        kind: "iron_ingot".into(),
        distance_km: 5,
        priority: MaterialTransitPriority::Standard,
        capacity_units: 20,
        tariff_electricity_per_unit: 1,
    });
    w.step().unwrap();
    let route_id = w.state.logistics_routes.keys().next().unwrap().clone();

    w.state.time = 5;
    let tpl = two_cp_template(
        "cor-m-1",
        CorridorSubjectKindV1::TerminalMaterialTransfer {
            route_id: route_id.clone(),
            material_kind: "iron_ingot".into(),
        },
    );
    w.activate_fast_corridor_journaled("act-m1", tpl).unwrap();
    w.state.time = 15;
    // Direct unbacked nonzero-distance delivery must be rejected before native transit finishes
    assert!(
        w.deliver_fast_corridor_range_journaled(DeliverFastCorridorRangeRequestV1 {
            request_id: "del-m-premature".into(),
            corridor_id: "cor-m-1".into(),
            checkpoint_index: 0,
            unit_start: 0,
            unit_end: 10,
            settled_logistics_event_id: None,
        })
        .is_err()
    );

    w.submit_action(Action::TransferMaterial {
        requester_agent_id: "prov-a".into(),
        from_ledger: MaterialLedgerId::agent("prov-a"),
        to_ledger: MaterialLedgerId::agent("recv-b"),
        kind: "iron_ingot".into(),
        amount: 10,
        distance_km: 0,
        priority: None,
        route_id: None,
        route_ids: vec![route_id],
        auto_reroute: false,
    });
    for _ in 0..8 {
        w.step().unwrap();
    }
    let completed_ev_id = w
        .journal
        .events
        .iter()
        .rev()
        .find(|e| {
            matches!(
                e.body,
                WorldEventBody::Domain(DomainEvent::MaterialTransitCompleted { .. })
            )
        })
        .unwrap()
        .id;
    w.deliver_fast_corridor_range_journaled(DeliverFastCorridorRangeRequestV1 {
        request_id: "del-m-ok".into(),
        corridor_id: "cor-m-1".into(),
        checkpoint_index: 0,
        unit_start: 0,
        unit_end: 10,
        settled_logistics_event_id: Some(completed_ev_id),
    })
    .unwrap();

    for (i, cp) in ["recv-b", "peer-c"].into_iter().enumerate() {
        for (rid, f, t, k, q, wt) in [
            (format!("eo-{i}"), "prov-a", cp, "iron_ingot", 20, 10),
            (format!("ei-{i}"), cp, "prov-a", "data", 200, 1),
        ] {
            w.record_verified_exchange_leg_for_merit_journaled(RecordVerifiedExchangeLegInputV1 {
                receipt_id: rid,
                from_agent_id: f.into(),
                to_agent_id: t.into(),
                asset_kind: k.into(),
                quantity: q,
                unit_work_weight: wt,
                settled_at_tick: None,
            })
            .unwrap();
        }
    }
    assert_eq!(
        resolve_phase4_wave2_acquisition_reputation(&w.state, "prov-a"),
        Some(10)
    );
}
