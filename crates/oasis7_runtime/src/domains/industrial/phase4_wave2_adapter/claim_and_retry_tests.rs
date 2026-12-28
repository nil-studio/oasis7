use std::collections::BTreeMap;

use super::*;
use crate::world_rules::{
    AgentIndustrialOrderV1, AgentManufacturingQuoteV1, manufacturing_capacity_guard,
};
use crate::{AgentClaimState, MainTokenAccountBalance, MainTokenSupplyState, agent_claim_quote};
use oasis7_world_state::gameplay_state::StarterOcClaimState;

#[test]
fn merit_retry_preserves_settlement_tick_and_wave2_merit_unlocks_slot2_claim_replay() {
    const OC: u128 = 1_000_000_000;
    let mut w = World::new();
    for id in ["prov-a", "recv-b", "peer-c", "target-2"] {
        w.submit_action(Action::RegisterAgent {
            agent_id: id.into(),
            pos: GeoPos::new(0, 0, 0),
        });
    }
    w.step().unwrap();
    w.enable_phase4_wave2_doctrine_corridor_and_merit().unwrap();

    w.state.reputation_scores.insert("prov-a".into(), 0);
    use serde_json::json as j;
    let sc = StarterOcClaimState {
        agent_id: "prov-a".into(),
        player_id: "player-a".into(),
        public_key: Some("pk-a".into()),
        amount: 1,
        claimed_at: 0,
        source_treasury_bucket_id: None,
    };
    w.state.starter_oc_claims.insert("prov-a".into(), sc);
    let slot1: AgentClaimState =
        serde_json::from_value(j!({"target_agent_id":"prov-a","claim_owner_id":"prov-a"})).unwrap();
    w.state.agent_claims.insert("prov-a".into(), slot1);
    let sup = 5_000 * OC;
    w.state.main_token_supply = MainTokenSupplyState {
        total_supply: sup,
        circulating_supply: sup,
        ..Default::default()
    };
    w.state.main_token_balances.insert(
        "prov-a".into(),
        MainTokenAccountBalance {
            account_id: "prov-a".into(),
            liquid_balance: sup,
            ..Default::default()
        },
    );
    let quote = AgentManufacturingQuoteV1 {
        policy_version: 1,
        world_binding: None,
        recipe_id: "recipe.assembler.agent_mk1".into(),
        owner_id: "prov-a".into(),
        owner_player_id: "player-a".into(),
        owner_source_id: "prov-a".into(),
        factory_id: "f1".into(),
        quoted_at: 0,
        expires_at: 5,
        quote_digest: "q".into(),
        dependency_digest: "d".into(),
        delivery_location_id: "site".into(),
        inputs: BTreeMap::new(),
        input_ledger: MaterialLedgerId::World,
        electricity: 48,
        claim_cost: agent_claim_quote(10, 1).unwrap(),
        upfront_liquid: 0,
        liquid_after_reservation: 0,
        electricity_after_reservation: 0,
        maintenance_per_tick: 0,
    };
    let ord: AgentIndustrialOrderV1 = serde_json::from_value(j!({
        "order_id":"ord-target-2","owner_id":"prov-a","factory_id":"f1","target_agent_id":"target-2",
        "policy_version":1,"inputs":{},"confirmed_at":0,"ready_at":1,"delivered_at":1,"phase":"delivered",
        "quote":quote,"started_at":null,"produced_at":null,"blocked_at":null,"completed_work_ticks":0,
        "last_progress_tick":null,"terminal_reason":null
    })).unwrap();
    w.state
        .world_rules
        .get_or_insert_with(Default::default)
        .agent_orders
        .insert("ord-target-2".into(), ord);

    assert!(manufacturing_capacity_guard(&w.state, "prov-a", Some("target-2"), false).is_err());

    let leg = |rid: String, f: &str, t: &str, k: &str, q, wt| RecordVerifiedExchangeLegInputV1 {
        receipt_id: rid,
        from_agent_id: f.into(),
        to_agent_id: t.into(),
        asset_kind: k.into(),
        quantity: q,
        unit_work_weight: wt,
        settled_at_tick: None,
    };
    w.state.time = 10;
    for (i, cp) in ["recv-b", "peer-c"].into_iter().enumerate() {
        w.record_verified_exchange_leg_for_merit_journaled(leg(
            format!("leg-out-{i}"),
            "prov-a",
            cp,
            "iron_ingot",
            20,
            10,
        ))
        .unwrap();
        w.record_verified_exchange_leg_for_merit_journaled(leg(
            format!("leg-in-{i}"),
            cp,
            "prov-a",
            "data",
            200,
            1,
        ))
        .unwrap();
    }
    let mk_leg = |q| leg("leg-out-0".into(), "prov-a", "recv-b", "iron_ingot", q, 10);
    w.state.time = 25;
    w.record_verified_exchange_leg_for_merit_journaled(mk_leg(20))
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
        w.record_verified_exchange_leg_for_merit_journaled(mk_leg(99))
            .is_err()
    );

    assert!(manufacturing_capacity_guard(&w.state, "prov-a", Some("target-2"), false).is_ok());
    w.submit_action(Action::ClaimAgent {
        claimer_agent_id: "prov-a".into(),
        target_agent_id: "target-2".into(),
    });
    w.step().unwrap();
    let claimed = w.state.agent_claims.get("target-2").unwrap();
    assert_eq!(claimed.claim_owner_id, "prov-a");
    assert_eq!((claimed.reputation_tier, claimed.slot_index), (1, 2));
}
