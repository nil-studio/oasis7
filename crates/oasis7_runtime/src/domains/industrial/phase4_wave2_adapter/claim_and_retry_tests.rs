use super::*;
use crate::world_rules::{AgentIndustrialOrderV1, manufacturing_capacity_guard};
use crate::{AgentClaimState, MainTokenAccountBalance, MainTokenSupplyState, agent_claim_quote};

#[test]
fn merit_retry_preserves_settlement_tick_and_wave2_merit_unlocks_slot2_claim_replay() {
    let mut w = World::new();
    for id in ["prov-a", "recv-b", "peer-c", "target-2"] {
        let pos = GeoPos::new(0, 0, 0);
        w.submit_action(Action::RegisterAgent {
            agent_id: id.into(),
            pos,
        });
    }
    w.step().unwrap();
    w.enable_phase4_wave2_doctrine_corridor_and_merit().unwrap();
    w.state.reputation_scores.insert("prov-a".into(), 0);
    let sc = serde_json::from_str(r#"{"agent_id":"prov-a","player_id":"player-a","public_key":"pk-a","amount":1,"claimed_at":0,"source_treasury_bucket_id":null}"#).unwrap();
    w.state.starter_oc_claims.insert("prov-a".into(), sc);
    let s1: AgentClaimState =
        serde_json::from_str(r#"{"target_agent_id":"prov-a","claim_owner_id":"prov-a"}"#).unwrap();
    w.state.agent_claims.insert("prov-a".into(), s1);
    let sup = 5_000_000_000_000u128;
    w.state.main_token_supply = MainTokenSupplyState {
        total_supply: sup,
        circulating_supply: sup,
        ..Default::default()
    };
    let bal = MainTokenAccountBalance {
        account_id: "prov-a".into(),
        liquid_balance: sup,
        ..Default::default()
    };
    w.state.main_token_balances.insert("prov-a".into(), bal);
    let cc = serde_json::to_string(&agent_claim_quote(10, 1).unwrap()).unwrap();
    let ord_s = format!(
        r#"{{"order_id":"ord-target-2","owner_id":"prov-a","factory_id":"f1","target_agent_id":"target-2","policy_version":1,"inputs":{{}},"confirmed_at":0,"ready_at":1,"delivered_at":1,"phase":"delivered","quote":{{"policy_version":1,"world_binding":null,"recipe_id":"recipe.assembler.agent_mk1","owner_id":"prov-a","owner_player_id":"player-a","owner_source_id":"prov-a","factory_id":"f1","quoted_at":0,"expires_at":5,"quote_digest":"q","dependency_digest":"d","delivery_location_id":"site","inputs":{{}},"input_ledger":"World","electricity":48,"claim_cost":{cc},"upfront_liquid":0,"liquid_after_reservation":0,"electricity_after_reservation":0,"maintenance_per_tick":0}},"started_at":null,"produced_at":null,"blocked_at":null,"completed_work_ticks":0,"last_progress_tick":null,"terminal_reason":null}}"#
    );
    let ord: AgentIndustrialOrderV1 = serde_json::from_str(&ord_s).unwrap();
    w.state
        .world_rules
        .get_or_insert_with(Default::default)
        .agent_orders
        .insert("ord-target-2".into(), ord);
    assert!(manufacturing_capacity_guard(&w.state, "prov-a", Some("target-2"), false).is_err());

    let leg = |id: String, f: &str, t: &str, k: &str, q, wt| RecordVerifiedExchangeLegInputV1 {
        receipt_id: id,
        from_agent_id: f.into(),
        to_agent_id: t.into(),
        asset_kind: k.into(),
        quantity: q,
        unit_work_weight: wt,
        settled_at_tick: None,
    };
    w.state.time = 10;
    for (i, cp) in ["recv-b", "peer-c"].into_iter().enumerate() {
        let l1 = leg(format!("leg-out-{i}"), "prov-a", cp, "iron_ingot", 20, 10);
        let l2 = leg(format!("leg-in-{i}"), cp, "prov-a", "data", 200, 1);
        w.record_verified_exchange_leg_for_merit_journaled(l1)
            .unwrap();
        w.record_verified_exchange_leg_for_merit_journaled(l2)
            .unwrap();
    }
    let mk = |q| leg("leg-out-0".into(), "prov-a", "recv-b", "iron_ingot", q, 10);
    w.state.time = 25;
    w.record_verified_exchange_leg_for_merit_journaled(mk(20))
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
        w.record_verified_exchange_leg_for_merit_journaled(mk(99))
            .is_err()
    );
    assert!(manufacturing_capacity_guard(&w.state, "prov-a", Some("target-2"), false).is_ok());
    w.submit_action(Action::ClaimAgent {
        claimer_agent_id: "prov-a".into(),
        target_agent_id: "target-2".into(),
    });
    w.step().unwrap();
    let c = &w.state.agent_claims["target-2"];
    assert_eq!(
        (c.claim_owner_id.as_str(), c.reputation_tier, c.slot_index),
        ("prov-a", 1, 2)
    );
}
