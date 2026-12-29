use oasis7_agent_api::phase4_veteran_corridor_reputation::{
    CorridorCheckpointSpecV1, CorridorDisputeModeV1, CorridorSubjectKindV1,
    CorridorTailDispositionKindV1 as Disp, CorridorTemplateV1,
};
use oasis7_agent_api::spatial_beacon::{CrisisInstanceV2, CrisisRuleModifier, SpatialCrisisAnchor};
use oasis7_agent_api::world_action::{
    Action, GeoPos, MaterialLedgerId, MaterialTransitPriority, ResourceKind,
};
use oasis7_agent_api::world_geometry::ChunkCoord;
use oasis7_world_state::phase4_wave2_tactical_digest::{
    WorldStateTacticalDigestQueryV1 as TdQ, project_tactical_digest_from_world_state_v1 as proj_td,
};

use super::*;

fn setup_world() -> World {
    let mut w = World::new();
    for (id, d, e) in [
        ("prov-a", 1_000, 500),
        ("recv-b", 2_000, 50),
        ("peer-c", 1_000, 50),
    ] {
        let ev = DomainEvent::AgentRegistered {
            registration_contract_version: 0,
            agent_id: id.into(),
            pos: GeoPos::new(0, 0, 0),
        };
        w.append_event(WorldEventBody::Domain(ev), None).unwrap();
        let r = &mut w.state.agents.get_mut(id).unwrap().state.resources;
        r.set(ResourceKind::Data, d).unwrap();
        r.set(ResourceKind::Electricity, e).unwrap();
    }
    w.enable_phase4_wave2_doctrine_corridor_and_merit().unwrap();
    w
}

fn tpl(id: &str, subject: CorridorSubjectKindV1) -> CorridorTemplateV1 {
    let cp = |i, o, d| CorridorCheckpointSpecV1 {
        checkpoint_index: i,
        opens_at_tick: o,
        due_at_tick: d,
        quantity_q: 10,
        unit_price_data_p: 20,
        unit_collateral_c: 5,
    };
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
        checkpoints: vec![cp(0, 10, 40), cp(1, 60, 90)],
    }
}

fn del_req(id: &str, cor: &str, ev: Option<u64>) -> DeliverFastCorridorRangeRequestV1 {
    DeliverFastCorridorRangeRequestV1 {
        request_id: id.into(),
        corridor_id: cor.into(),
        checkpoint_index: 0,
        unit_start: 0,
        unit_end: 10,
        settled_logistics_event_id: ev,
    }
}

#[test]
fn electricity_corridor_atomic_rollback_and_scoped_spatial_storm_exemption() {
    let mut w = setup_world();
    w.state.time = 5;
    let sum_d = |w: &World| -> i64 {
        w.state
            .agents
            .values()
            .map(|a| a.state.resources.get(ResourceKind::Data))
            .sum()
    };
    let before = sum_d(&w);
    let t = tpl(
        "cor-e-1",
        CorridorSubjectKindV1::ColocatedElectricityDelivery {
            location_id: "loc-1".into(),
        },
    );
    w.activate_fast_corridor_journaled("act-e1", t.clone())
        .unwrap();
    w.state.time = 6;
    w.activate_fast_corridor_journaled("act-e1", t).unwrap();

    w.state.time = 25;
    w.state
        .agents
        .get_mut("prov-a")
        .unwrap()
        .state
        .resources
        .set(ResourceKind::Data, i64::MAX)
        .unwrap();
    let j_len = w.journal.events.len();
    assert!(
        w.deliver_fast_corridor_range_journaled(del_req("del-ovf", "cor-e-1", None))
            .is_err()
    );
    assert_eq!(
        (
            w.journal.events.len(),
            w.state.agents["recv-b"]
                .state
                .resources
                .get(ResourceKind::Electricity)
        ),
        (j_len, 50)
    );
    w.state
        .agents
        .get_mut("prov-a")
        .unwrap()
        .state
        .resources
        .set(ResourceKind::Data, 900)
        .unwrap();

    let tail = |id: &str, cp: u8| SettleFastCorridorTailRequestV1 {
        request_id: id.into(),
        corridor_id: "cor-e-1".into(),
        checkpoint_index: cp,
        receiver_revoked_access_or_buffer_full: false,
    };
    w.deliver_fast_corridor_range_journaled(del_req("del-cp0", "cor-e-1", None))
        .unwrap();
    w.state.time = 55;
    assert!(
        w.settle_fast_corridor_tail_journaled(tail("tail-cp0", 0))
            .unwrap()
            .completed_on_time
    );

    let mut m = CrisisRuleModifier::identity();
    m.power_attenuation_bps = 4_000;
    for (id, x) in [("storm-far", 5), ("storm-local", 0)] {
        let a = SpatialCrisisAnchor::Chunk(ChunkCoord { x, y: 0, z: 0 });
        w.state
            .register_spatial_crisis_v2(
                CrisisInstanceV2::new_checked(id, "solar_storm", 3, a, 56, 4, 70, 110, m, 56)
                    .unwrap(),
                56,
            )
            .unwrap();
    }
    w.state.time = 105;
    assert_eq!(
        w.settle_fast_corridor_tail_journaled(tail("tail-cp1", 1))
            .unwrap()
            .disposition,
        Disp::NeutralForceMajeureOrReceiverBlockedRefund
    );
    assert_eq!(before, sum_d(&w));
}

#[test]
fn material_corridor_requires_native_transit_completion_and_anti_wash_merit_works() {
    let mut w = setup_world();
    let (la, lb) = (
        MaterialLedgerId::agent("prov-a"),
        MaterialLedgerId::agent("recv-b"),
    );
    w.state
        .material_ledgers
        .entry(la.clone())
        .or_default()
        .insert("iron_ingot".into(), 50);
    w.submit_action(Action::RegisterLogisticsRoute {
        requester_agent_id: "prov-a".into(),
        from_ledger: la.clone(),
        to_ledger: lb.clone(),
        kind: "iron_ingot".into(),
        distance_km: 5,
        priority: MaterialTransitPriority::Standard,
        capacity_units: 20,
        tariff_electricity_per_unit: 1,
    });
    w.step().unwrap();
    let rid = w.state.logistics_routes.keys().next().unwrap().clone();

    w.state.time = 5;
    let subj = CorridorSubjectKindV1::TerminalMaterialTransfer {
        route_id: rid.clone(),
        material_kind: "iron_ingot".into(),
    };
    w.activate_fast_corridor_journaled("act-m1", tpl("cor-m-1", subj))
        .unwrap();
    w.state.time = 15;
    assert!(
        w.deliver_fast_corridor_range_journaled(del_req("del-pre", "cor-m-1", None))
            .is_err()
    );

    w.submit_action(Action::TransferMaterial {
        requester_agent_id: "prov-a".into(),
        from_ledger: la,
        to_ledger: lb,
        kind: "iron_ingot".into(),
        amount: 10,
        distance_km: 0,
        priority: None,
        route_id: None,
        route_ids: vec![rid],
        auto_reroute: false,
    });
    for _ in 0..8 {
        w.step().unwrap();
    }
    let ev_id = w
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
    w.runtime_memory_limits.max_journal_events = 1;
    w.step().unwrap();
    w.step().unwrap();
    assert!(w.journal.events.iter().all(|e| e.id != ev_id));
    let cred_t = w.state.time;
    let rec = w
        .deliver_fast_corridor_range_journaled(del_req("del-m-ok", "cor-m-1", Some(ev_id)))
        .unwrap();
    assert!(rec.delivered_at_tick < cred_t);
    let q = TdQ {
        world_id: "w",
        subject_agent_id: Some("prov-a"),
        authoritative_owner_id: None,
        is_authorized_owner_or_executor: true,
        since_tick: cred_t,
        idle_cost_per_tick: 1,
        standing_policies: &[],
        dilemma_inbox: None,
    };
    assert_eq!(
        proj_td(&w.state, &q).unwrap().recent_triplets[0].settled_at_tick,
        cred_t
    );

    let leg = |id: String, f: &str, t: &str, k: &str, q, wt| RecordVerifiedExchangeLegInputV1 {
        receipt_id: id,
        from_agent_id: f.into(),
        to_agent_id: t.into(),
        asset_kind: k.into(),
        quantity: q,
        unit_work_weight: wt,
        settled_at_tick: None,
    };
    for (i, cp) in ["recv-b", "peer-c"].into_iter().enumerate() {
        w.record_verified_exchange_leg_for_merit_journaled(leg(
            format!("eo-{i}"),
            "prov-a",
            cp,
            "iron_ingot",
            20,
            10,
        ))
        .unwrap();
        w.record_verified_exchange_leg_for_merit_journaled(leg(
            format!("ei-{i}"),
            cp,
            "prov-a",
            "data",
            200,
            1,
        ))
        .unwrap();
    }
    assert_eq!(
        resolve_phase4_wave2_acquisition_reputation(&w.state, "prov-a"),
        Some(10)
    );
    w.state
        .agent_claim_acquisition_sequences
        .insert("prov-a".into(), 2);
    assert_eq!(
        resolve_phase4_wave2_acquisition_reputation(&w.state, "prov-a"),
        Some(0)
    );
}
