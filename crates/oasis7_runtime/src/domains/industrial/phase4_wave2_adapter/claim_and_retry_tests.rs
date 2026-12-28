use std::collections::BTreeMap;

use super::*;
use crate::world_rules::{
    AgentIndustrialOrderV1, AgentIndustrialPhaseV1, AgentManufacturingQuoteV1,
    manufacturing_capacity_guard,
};
use crate::{
    AgentClaimState, MainTokenAccountBalance, MainTokenSupplyState, StarterOcClaimState,
    agent_claim_quote,
};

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

    // Legacy reputation stays 0 (tier 0, cap 1) while prov-a already holds slot 1.
    w.state.reputation_scores.insert("prov-a".into(), 0);
    w.state.starter_oc_claims.insert(
        "prov-a".into(),
        StarterOcClaimState {
            agent_id: "prov-a".into(),
            player_id: "player-a".into(),
            public_key: Some("pk-a".into()),
            amount: 1,
            claimed_at: 0,
            source_treasury_bucket_id: None,
        },
    );
    let slot1: AgentClaimState = serde_json::from_value(
        serde_json::json!({"target_agent_id": "prov-a", "claim_owner_id": "prov-a"}),
    )
    .unwrap();
    w.state.agent_claims.insert("prov-a".into(), slot1);
    w.state.main_token_supply = MainTokenSupplyState {
        total_supply: 5_000 * OC,
        circulating_supply: 5_000 * OC,
        ..Default::default()
    };
    w.state.main_token_balances.insert(
        "prov-a".into(),
        MainTokenAccountBalance {
            account_id: "prov-a".into(),
            liquid_balance: 5_000 * OC,
            ..Default::default()
        },
    );
    w.state
        .world_rules
        .get_or_insert_with(Default::default)
        .agent_orders
        .insert(
            "ord-target-2".into(),
            AgentIndustrialOrderV1 {
                order_id: "ord-target-2".into(),
                owner_id: "prov-a".into(),
                factory_id: "f1".into(),
                target_agent_id: "target-2".into(),
                policy_version: 1,
                inputs: BTreeMap::new(),
                confirmed_at: 0,
                ready_at: 1,
                delivered_at: Some(1),
                phase: AgentIndustrialPhaseV1::Delivered,
                quote: AgentManufacturingQuoteV1 {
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
                },
                started_at: None,
                produced_at: None,
                blocked_at: None,
                completed_work_ticks: 0,
                last_progress_tick: None,
                terminal_reason: None,
                refund_pending: false,
                refunded_at: None,
            },
        );

    // Before earning Wave 2 merit, capacity guard denies slot 2.
    assert!(manufacturing_capacity_guard(&w.state, "prov-a", Some("target-2"), false).is_err());

    w.state.time = 10;
    for (i, cp) in ["recv-b", "peer-c"].into_iter().enumerate() {
        for (rid, f, t, k, q, wt) in [
            (format!("leg-out-{i}"), "prov-a", cp, "iron_ingot", 20, 10),
            (format!("leg-in-{i}"), cp, "prov-a", "data", 200, 1),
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

    // Advance world clock and retry an identical receipt: must succeed idempotently & keep tick=10.
    w.state.time = 25;
    w.record_verified_exchange_leg_for_merit_journaled(RecordVerifiedExchangeLegInputV1 {
        receipt_id: "leg-out-0".into(),
        from_agent_id: "prov-a".into(),
        to_agent_id: "recv-b".into(),
        asset_kind: "iron_ingot".into(),
        quantity: 20,
        unit_work_weight: 10,
        settled_at_tick: None,
    })
    .unwrap();
    let mr: MrLed = w.load_w2(KEY_MR).unwrap();
    let stored = mr
        .transfer_legs
        .iter()
        .find(|s| s.receipt_id == "leg-out-0")
        .unwrap();
    assert_eq!(stored.settled_at_tick, 10);

    // Altered payload for the same receipt_id must still fail with SemanticConflict.
    assert!(
        w.record_verified_exchange_leg_for_merit_journaled(RecordVerifiedExchangeLegInputV1 {
            receipt_id: "leg-out-0".into(),
            from_agent_id: "prov-a".into(),
            to_agent_id: "recv-b".into(),
            asset_kind: "iron_ingot".into(),
            quantity: 99,
            unit_work_weight: 10,
            settled_at_tick: None,
        })
        .is_err()
    );

    // Now Wave 2 merit yields 10 units (tier 1, cap 2): both capacity guard and ClaimAgent step succeed!
    assert!(manufacturing_capacity_guard(&w.state, "prov-a", Some("target-2"), false).is_ok());
    w.submit_action(Action::ClaimAgent {
        claimer_agent_id: "prov-a".into(),
        target_agent_id: "target-2".into(),
    });
    w.step().unwrap();
    let claimed = w
        .state
        .agent_claims
        .get("target-2")
        .expect("slot 2 claim must settle via Wave 2 merit reputation");
    assert_eq!(claimed.claim_owner_id, "prov-a");
    assert_eq!(claimed.reputation_tier, 1);
    assert_eq!(claimed.slot_index, 2);
}
