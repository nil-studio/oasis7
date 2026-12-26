use super::industry_fifo::compare;
use super::*;
use crate::{
    EpochSettlementReport, MAIN_TOKEN_TREASURY_BUCKET_NODE_SERVICE_REWARD, MainTokenConfig,
    MainTokenEpochIssuanceRecord, MainTokenSupplyState, NodeSettlement, ProtocolPowerReserve,
    RewardAssetConfig, RewardSignatureGovernancePolicy, reward_redeem_signature_v1,
};
use ed25519_dalek::SigningKey;
fn settlement(node_id: &str, awarded_points: u64) -> NodeSettlement {
    NodeSettlement {
        node_id: node_id.to_string(),
        obligation_met: true,
        compute_score: 0.0,
        storage_score: 0.0,
        uptime_score: 0.0,
        reliability_score: 0.0,
        storage_reward_score: 0.0,
        rewardable_storage_bytes: 0,
        penalty_score: 0.0,
        total_score: 0.0,
        main_awarded_points: awarded_points,
        storage_awarded_points: 0,
        awarded_points,
        cumulative_points: awarded_points,
    }
}

fn settlement_report(epoch_index: u64, settlements: Vec<NodeSettlement>) -> EpochSettlementReport {
    let distributed_points = settlements
        .iter()
        .map(|settlement| settlement.awarded_points)
        .sum::<u64>();
    EpochSettlementReport {
        epoch_index,
        pool_points: distributed_points,
        storage_pool_points: 0,
        distributed_points,
        storage_distributed_points: 0,
        total_distributed_points: distributed_points,
        settlements,
    }
}

fn bind_node_identity(world: &mut World, node_id: &str) {
    let public_key = format!("public-key-{node_id}");
    world
        .bind_node_identity(node_id, public_key.as_str())
        .expect("bind node identity");
}

fn bind_node_identity_with_seed(world: &mut World, node_id: &str, seed: u8) -> String {
    let private = [seed; 32];
    let signing_key = SigningKey::from_bytes(&private);
    let private_key_hex = hex::encode(signing_key.to_bytes());
    let public_key_hex = hex::encode(signing_key.verifying_key().to_bytes());
    world
        .bind_node_identity(node_id, public_key_hex.as_str())
        .expect("bind node identity with keypair");
    private_key_hex
}

fn configure_main_token_bridge_budget(
    world: &mut World,
    epoch_index: u64,
    node_service_budget: u128,
    treasury_balance: u128,
) {
    world.set_main_token_config(MainTokenConfig {
        initial_supply: 1_000,
        ..MainTokenConfig::default()
    });
    world.set_main_token_supply(MainTokenSupplyState {
        total_supply: 1_000,
        circulating_supply: 0,
        total_issued: 0,
        total_burned: 0,
    });
    world
        .record_main_token_epoch_issuance(MainTokenEpochIssuanceRecord {
            epoch_index,
            inflation_rate_bps: 0,
            issued_amount: node_service_budget,
            staking_reward_amount: 0,
            node_service_reward_amount: node_service_budget,
            ecosystem_pool_amount: 0,
            security_reserve_amount: 0,
        })
        .expect("record main token issuance");
    world
        .set_main_token_treasury_balance(
            MAIN_TOKEN_TREASURY_BUCKET_NODE_SERVICE_REWARD,
            treasury_balance,
        )
        .expect("set node service treasury balance");
}

fn setup() -> (World, String) {
    let mut w = World::new();
    configure_main_token_bridge_budget(&mut w, 20, 5, 5);
    bind_node_identity(&mut w, "node-a");
    let key = bind_node_identity_with_seed(&mut w, "signer", 9);
    w.bind_node_main_token_account("node-a", "account").unwrap();
    w.set_reward_signature_governance_policy(RewardSignatureGovernancePolicy {
        require_mintsig_v2: true,
        allow_mintsig_v1_fallback: false,
        require_redeem_signature: false,
        require_redeem_signer_match_node_id: false,
    });
    w.set_reward_asset_config(RewardAssetConfig {
        points_per_credit: 10,
        credits_per_power_unit: 2,
        min_redeem_power_unit: 1,
        max_redeem_power_per_epoch: 10,
    });
    w.set_protocol_power_reserve(ProtocolPowerReserve {
        epoch_index: 20,
        available_power_units: 8,
        redeemed_power_units: 0,
    });
    w.set_system_order_pool_budget(20, 10);
    (w, key)
}
fn mint(w: &World, key: &str, epoch: u64) -> Action {
    let report = settlement_report(epoch, vec![settlement("node-a", 100)]);
    let mint_records = w
        .clone()
        .apply_node_points_settlement_mint_v2(&report, "signer", key)
        .unwrap();
    assert_eq!(mint_records.len(), 1);
    Action::ApplyNodePointsSettlementSigned {
        report,
        signer_node_id: "signer".into(),
        mint_records,
    }
}
fn redeem(nonce: u64) -> Action {
    Action::RedeemPower {
        node_id: "node-a".into(),
        target_agent_id: "target".into(),
        redeem_credits: 4,
        nonce,
    }
}
#[test]
fn minted_credits_fund_both_redemptions_then_replay_is_rejected() {
    let (mut w, key) = setup();
    let mint = mint(&w, &key, 20);
    let signature = reward_redeem_signature_v1(
        "node-a",
        "target",
        4,
        2,
        "signer",
        w.node_identity_public_key("signer").unwrap(),
        &key,
    )
    .unwrap();
    let signed = Action::RedeemPowerSigned {
        node_id: "node-a".into(),
        target_agent_id: "target".into(),
        redeem_credits: 4,
        nonce: 2,
        signer_node_id: "signer".into(),
        signature,
    };
    for action in [
        Action::RegisterAgent {
            agent_id: "target".into(),
            pos: GeoPos::new(0, 0, 0),
        },
        mint.clone(),
        mint,
        redeem(1),
        signed,
    ] {
        w.submit_action(action);
    }
    let last = w.submit_action(redeem(2));
    compare(w, last, |prefix, events| {
        assert_eq!(prefix.node_power_credit_balance("node-a"), 2);
        assert_eq!(prefix.node_last_redeem_nonce("node-a"), Some(2));
        assert_eq!(prefix.protocol_power_reserve().available_power_units, 4);
        assert_eq!(prefix.reward_mint_records().len(), 1);
        assert_eq!(prefix.main_token_liquid_balance("account"), 5);
        assert_eq!(
            prefix.state.system_order_pool_budgets[&20].remaining_credit_budget,
            0
        );
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(
                    e.body,
                    WorldEventBody::Domain(DomainEvent::PowerRedeemed { .. })
                ))
                .count(),
            2
        );
        assert!(matches!(
            events.last().unwrap().body,
            WorldEventBody::Domain(DomainEvent::PowerRedeemRejected { .. })
        ));
    });
}
#[test]
fn invalid_mint_does_not_consume_epoch_and_append_order_is_not_epoch_order() {
    let (mut w, key) = setup();
    let good = mint(&w, &key, 20);
    let mut bad = good.clone();
    let Action::ApplyNodePointsSettlementSigned { mint_records, .. } = &mut bad else {
        unreachable!()
    };
    mint_records[0].signature.push('0');
    let older = mint(&w, &key, 15);
    w.submit_action(bad);
    w.submit_action(good);
    let last = w.submit_action(older);
    compare(w, last, |prefix, events| {
        assert_eq!(prefix.node_power_credit_balance("node-a"), 20);
        assert_eq!(
            prefix
                .reward_mint_records()
                .iter()
                .map(|r| r.epoch_index)
                .collect::<Vec<_>>(),
            [20, 15]
        );
        assert!(events.iter().any(|e| matches!(
            e.body,
            WorldEventBody::Domain(DomainEvent::ActionRejected { .. })
        )));
    });
}
#[test]
fn saturated_cap_allocation_preserves_rank_and_finishes_in_one_pass() {
    let report = settlement_report(1, vec![settlement("b", 2), settlement("a", 2)]);
    let mut budget = crate::SystemOrderPoolBudget {
        total_credit_budget: u64::MAX,
        ..Default::default()
    };
    oasis7_world_state::state::support::ensure_system_order_budget_caps_for_epoch(
        &report,
        &mut budget,
    );
    assert_eq!(budget.node_credit_caps["a"], 1u64 << 63);
    assert_eq!(budget.node_credit_caps["b"], (1u64 << 63) - 1);
}
#[test]
fn transfers_before_and_after_redemption_share_electricity_and_preserve_data() {
    use crate::{AgentCell, agent_state::AgentState};
    let (mut w, _) = setup();
    for id in ["target", "other"] {
        w.state.agents.insert(
            id.into(),
            AgentCell::new(AgentState::new(id, GeoPos::new(0, 0, 0)), 0),
        );
    }
    w.set_agent_resource_balance("other", ResourceKind::Electricity, 8)
        .unwrap();
    w.set_agent_resource_balance("target", ResourceKind::Electricity, 0)
        .unwrap();
    w.set_agent_resource_balance("target", ResourceKind::Data, 9)
        .unwrap();
    w.mint_node_power_credits("node-a", 8).unwrap();
    let send = |from: &str, to: &str, amount| Action::EmitResourceTransfer {
        from_agent_id: from.into(),
        to_agent_id: to.into(),
        kind: ResourceKind::Electricity,
        amount,
    };
    w.submit_action(send("other", "target", 3));
    w.submit_action(redeem(1));
    w.submit_action(send("target", "other", 5));
    let last = w.submit_action(redeem(2));
    compare(w, last, |prefix, _| {
        let stock = &prefix.state.agents["target"].state.resources;
        assert_eq!(stock.get(ResourceKind::Electricity), 2);
        assert_eq!(stock.get(ResourceKind::Data), 9);
        assert_eq!(
            prefix.state.agents["other"]
                .state
                .resources
                .get(ResourceKind::Electricity),
            10
        );
    });
}
#[test]
fn redeem_offsets_retained_negative_electricity_and_removes_exact_zero() {
    use crate::{AgentCell, agent_state::AgentState};
    for initial in [-5, -2] {
        let (mut w, _) = setup();
        let mut target = AgentCell::new(AgentState::new("target", GeoPos::new(0, 0, 0)), 0);
        target
            .state
            .resources
            .amounts
            .insert(ResourceKind::Electricity, initial);
        w.state.agents.insert("target".into(), target);
        w.mint_node_power_credits("node-a", 4).unwrap();
        let last = w.submit_action(redeem(1));
        compare(w, last, |prefix, _| {
            let stock = &prefix.state.agents["target"].state.resources;
            assert_eq!(stock.get(ResourceKind::Electricity), initial + 2);
            assert_eq!(
                stock.amounts.contains_key(&ResourceKind::Electricity),
                initial != -2
            );
            assert_eq!(prefix.node_power_credit_balance("node-a"), 0);
        });
    }
}
