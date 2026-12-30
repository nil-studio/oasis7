use oasis7_agent_api::phase4_veteran_corridor_reputation::{
    CorridorSubjectKindV1 as Subj, CorridorTailDispositionKindV1 as Disp, CorridorTemplateV1,
};
use oasis7_agent_api::spatial_beacon::{CrisisInstanceV2, CrisisRuleModifier, SpatialCrisisAnchor};
use oasis7_agent_api::world_action::{
    Action, GeoPos, MaterialLedgerId, MaterialTransitPriority as Pri, ResourceKind,
};
use oasis7_agent_api::world_geometry::ChunkCoord;
use oasis7_world_state::phase4_wave2_tactical_digest::{
    WorldStateTacticalDigestQueryV1 as TdQ, project_tactical_digest_from_world_state_v1 as proj_td,
};

use super::*;
use crate::world_rules::{AgentIndustrialOrderV1, manufacturing_capacity_guard};
use crate::{AgentClaimState, MainTokenAccountBalance, MainTokenSupplyState, agent_claim_quote};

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

fn tpl(id: &str, subject: Subj) -> CorridorTemplateV1 {
    let sj = serde_json::to_string(&subject).unwrap();
    serde_json::from_str(&format!(r#"{{"corridor_id":"{id}","lineage_id":"lin-{id}","provider_principal_id":"prov-a","receiver_principal_id":"recv-b","subject":{sj},"grace_ticks_q":15,"dispute_mode":"deterministic_receipt_auto_settle","operational_fee_hold_data":10,"closure_fee_hold_data":10,"checkpoints":[{{"checkpoint_index":0,"opens_at_tick":10,"due_at_tick":40,"quantity_q":10,"unit_price_data_p":20,"unit_collateral_c":5}},{{"checkpoint_index":1,"opens_at_tick":60,"due_at_tick":90,"quantity_q":10,"unit_price_data_p":20,"unit_collateral_c":5}}]}}"#)).unwrap()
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

fn mk_leg(id: &str, f: &str, t: &str, k: &str, q: u64) -> RecordVerifiedExchangeLegInputV1 {
    RecordVerifiedExchangeLegInputV1 {
        receipt_id: id.into(),
        from_agent_id: f.into(),
        to_agent_id: t.into(),
        asset_kind: k.into(),
        quantity: q,
        unit_work_weight: if k == "data" { 1 } else { 10 },
        settled_at_tick: None,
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
        Subj::ColocatedElectricityDelivery {
            location_id: "loc-1".into(),
        },
    );
    w.activate_fast_corridor_journaled("act-e1", t.clone())
        .unwrap();
    w.state.time = 6;
    w.activate_fast_corridor_journaled("act-e1", t).unwrap();
    w.state.time = 25;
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
fn material_corridor_transit_credit_cursor_and_ownership_generation_merit() {
    let mut w = setup_world();
    w.state
        .material_ledgers
        .entry(MaterialLedgerId::agent("prov-a"))
        .or_default()
        .insert("iron_ingot".into(), 50);
    let (la, lb) = (
        MaterialLedgerId::agent("prov-a"),
        MaterialLedgerId::agent("recv-b"),
    );
    w.submit_action(Action::RegisterLogisticsRoute {
        requester_agent_id: "prov-a".into(),
        from_ledger: la.clone(),
        to_ledger: lb.clone(),
        kind: "iron_ingot".into(),
        distance_km: 5,
        priority: Pri::Standard,
        capacity_units: 20,
        tariff_electricity_per_unit: 1,
    });
    w.step().unwrap();
    let rid = w.state.logistics_routes.keys().next().unwrap().clone();
    w.state.time = 5;
    w.activate_fast_corridor_journaled(
        "act-m1",
        tpl(
            "cor-m-1",
            Subj::TerminalMaterialTransfer {
                route_id: rid.clone(),
                material_kind: "iron_ingot".into(),
            },
        ),
    )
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
    w.submit_action(Action::RegisterAgent {
        agent_id: "ev".into(),
        pos: GeoPos::new(0, 0, 0),
    });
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
}

#[test]
fn merit_retry_preserves_settlement_tick_and_wave2_merit_unlocks_slot2_claim_replay() {
    let mut w = setup_world();
    w.submit_action(Action::RegisterAgent {
        agent_id: "target-2".into(),
        pos: GeoPos::new(0, 0, 0),
    });
    w.step().unwrap();
    w.state.reputation_scores.insert("prov-a".into(), 0);
    w.state.starter_oc_claims.insert("prov-a".into(), serde_json::from_str(r#"{"agent_id":"prov-a","player_id":"player-a","public_key":"1111111111111111111111111111111111111111111111111111111111111111","amount":1,"claimed_at":0,"source_treasury_bucket_id":null}"#).unwrap());
    let s1: AgentClaimState =
        serde_json::from_str(r#"{"target_agent_id":"prov-a","claim_owner_id":"prov-a","owner_account_id":"oc:pk:1111111111111111111111111111111111111111111111111111111111111111"}"#).unwrap();
    w.state.agent_claims.insert("prov-a".into(), s1);
    let sup = 5_000_000_000_000u128;
    w.state.main_token_supply = MainTokenSupplyState {
        total_supply: sup,
        circulating_supply: sup,
        ..Default::default()
    };
    w.state.main_token_balances.insert(
        "oc:pk:1111111111111111111111111111111111111111111111111111111111111111".into(),
        MainTokenAccountBalance {
            account_id: "oc:pk:1111111111111111111111111111111111111111111111111111111111111111"
                .into(),
            liquid_balance: sup,
            ..Default::default()
        },
    );
    let cc = serde_json::to_string(&agent_claim_quote(10, 1).unwrap()).unwrap();
    let ord: AgentIndustrialOrderV1 = serde_json::from_str(&format!(r#"{{"order_id":"ord-target-2","owner_id":"prov-a","factory_id":"f1","target_agent_id":"target-2","policy_version":1,"inputs":{{}},"confirmed_at":0,"ready_at":1,"delivered_at":1,"phase":"delivered","quote":{{"policy_version":1,"world_binding":null,"recipe_id":"recipe.assembler.agent_mk1","owner_id":"prov-a","owner_player_id":"player-a","owner_source_id":"prov-a","factory_id":"f1","quoted_at":0,"expires_at":5,"quote_digest":"q","dependency_digest":"d","delivery_location_id":"site","inputs":{{}},"input_ledger":"world","electricity":48,"claim_cost":{cc},"upfront_liquid":0,"liquid_after_reservation":0,"electricity_after_reservation":0,"maintenance_per_tick":0}},"started_at":null,"produced_at":null,"blocked_at":null,"completed_work_ticks":0,"last_progress_tick":null,"terminal_reason":null}}"#)).unwrap();
    w.state
        .world_rules
        .get_or_insert_with(Default::default)
        .agent_orders
        .insert("ord-target-2".into(), ord);
    assert!(manufacturing_capacity_guard(&w.state, "prov-a", Some("target-2"), false).is_err());
    w.state.time = 10;
    for (i, cp) in ["recv-b", "peer-c"].into_iter().enumerate() {
        w.record_verified_exchange_leg_for_merit_journaled(mk_leg(
            &format!("leg-out-{i}"),
            "prov-a",
            cp,
            "iron_ingot",
            20,
        ))
        .unwrap();
        w.record_verified_exchange_leg_for_merit_journaled(mk_leg(
            &format!("leg-in-{i}"),
            cp,
            "prov-a",
            "data",
            200,
        ))
        .unwrap();
    }
    w.state.time = 25;
    w.record_verified_exchange_leg_for_merit_journaled(mk_leg(
        "leg-out-0",
        "prov-a",
        "recv-b",
        "iron_ingot",
        20,
    ))
    .unwrap();
    let mr: MrLed = w.load_w2(KEY_MR).unwrap();
    assert_eq!(
        mr.transfer_legs
            .iter()
            .find(|s| s.receipt_id == "leg-out-0")
            .unwrap()
            .settled_at_tick,
        10
    );
    assert!(
        w.record_verified_exchange_leg_for_merit_journaled(mk_leg(
            "leg-out-0",
            "prov-a",
            "recv-b",
            "iron_ingot",
            99
        ))
        .is_err()
    );
    assert!(manufacturing_capacity_guard(&w.state, "prov-a", Some("target-2"), false).is_ok());
    w.submit_action(crate::new_claim_agent_action("prov-a", "target-2"));
    w.step().unwrap();
    let c = &w.state.agent_claims["target-2"];
    assert_eq!(
        (c.claim_owner_id.as_str(), c.reputation_tier, c.slot_index),
        ("prov-a", 1, 2)
    );
    assert_eq!(
        resolve_phase4_wave2_acquisition_reputation(&w.state, "prov-a"),
        Some(10)
    );
    w.state.starter_oc_claims.remove("prov-a");
    w.state.agent_claims.remove("prov-a");
    w.state
        .agent_claim_acquisition_sequences
        .insert("prov-a".into(), 2);
    assert_eq!(
        resolve_phase4_wave2_acquisition_reputation(&w.state, "prov-a"),
        Some(0)
    );
}
