use super::industry_fifo::compare;
use super::*;
use crate::{MainTokenConfig, MainTokenFeeKind, MainTokenGenesisAllocationPlan};

const ALICE: &str = "oc:pk:1111111111111111111111111111111111111111111111111111111111111111";
const ALICE_PADDED: &str =
    " oc:pk:1111111111111111111111111111111111111111111111111111111111111111 ";
const BOB: &str = "oc:pk:2222222222222222222222222222222222222222222222222222222222222222";
const CAROL: &str = "oc:pk:3333333333333333333333333333333333333333333333333333333333333333";

fn genesis() -> Action {
    Action::InitializeMainTokenGenesis {
        allocations: vec![MainTokenGenesisAllocationPlan {
            bucket_id: "vesting".into(),
            recipient: ALICE.into(),
            ratio_bps: 10000,
            cliff_epochs: 0,
            linear_unlock_epochs: 0,
            start_epoch: 0,
        }],
    }
}
fn vest() -> Action {
    Action::ClaimMainTokenVesting {
        beneficiary: ALICE.into(),
        bucket_id: "vesting".into(),
        nonce: 1,
        priority_tip: None,
        max_fee: None,
    }
}
fn send(from: &str, to: &str, amount: u128, nonce: u64) -> Action {
    Action::TransferMainToken {
        from_account_id: from.into(),
        to_account_id: to.into(),
        amount,
        nonce,
        asset_id: Some(" OC ".into()),
        memo: Some(" FIFO ".into()),
        chain_id: Some("oasis7-test-1".into()),
        network_id: None,
        tx_version: None,
        tx_type: None,
        valid_until_unix_ms: None,
        max_fee: None,
        fee_asset_id: None,
        application_payload_hash: None,
        client_request_id: None,
        priority_tip: None,
    }
}
fn world() -> World {
    let mut source = World::new();
    source.set_main_token_config(MainTokenConfig {
        initial_supply: 1_000_000,
        ..Default::default()
    });
    source
}
#[test]
fn genesis_vesting_then_spending_sees_latest_balances_and_nonces() {
    let mut source = world();
    source.state.materials.insert("legacy".into(), 9);
    for action in [
        genesis(),
        genesis(),
        vest(),
        vest(),
        send(ALICE_PADDED, BOB, 40, 1),
        send(ALICE, BOB, 1, 1),
        send(BOB, CAROL, 41, 1),
    ] {
        source.submit_action(action);
    }
    let last = source.submit_action(send(BOB, CAROL, 19, 1));
    compare(source, last, |prefix, events| {
        let state = &prefix.state;
        assert_eq!(state.main_token_balances[ALICE].liquid_balance, 999960);
        assert_eq!(state.main_token_balances[BOB].liquid_balance, 21);
        assert_eq!(state.main_token_balances[CAROL].liquid_balance, 19);
        assert_eq!(state.main_token_transfer_nonces[BOB], 1);
        assert_eq!(state.main_token_claim_nonces[ALICE], 1);
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(
                    e.body,
                    WorldEventBody::Domain(DomainEvent::ActionRejected { .. })
                ))
                .count(),
            4
        );
    });
}
#[test]
fn external_issuance_fee_and_chainless_transfers_reject_with_hot_paged_parity() {
    let mut source = world();
    source.set_chain_id_for_tests("oasis7-test-1");
    source.submit_action(genesis());
    source.submit_action(vest());
    source.step().unwrap();
    source.state.time = source.governance_execution_policy.epoch_length_ticks.max(1) - 1;
    let mut missing_chain = send(ALICE, BOB, 10, 1);
    let mut wrong_chain = send(ALICE, BOB, 10, 1);
    if let Action::TransferMainToken { chain_id, .. } = &mut missing_chain {
        *chain_id = None;
    }
    if let Action::TransferMainToken { chain_id, .. } = &mut wrong_chain {
        *chain_id = Some("other-chain".into());
    }
    for action in [
        Action::ApplyMainTokenEpochIssuance {
            epoch_index: 1,
            actual_stake_ratio_bps: 6000,
        },
        Action::SettleMainTokenFee {
            fee_kind: MainTokenFeeKind::GasBaseFee,
            amount: 100,
        },
        missing_chain,
        wrong_chain,
    ] {
        source.submit_action(action);
    }
    let last = source.submit_action(send(ALICE, BOB, 15, 1));
    compare(source, last, |prefix, events| {
        let issued = prefix.state.main_token_epoch_issuance_records[&1].clone();
        assert!(issued.issued_amount > 0 && issued.node_service_reward_amount > 0);
        assert_eq!(
            prefix.state.main_token_treasury_balances
                [crate::MAIN_TOKEN_TREASURY_BUCKET_NODE_SERVICE_REWARD],
            issued.node_service_reward_amount
        );
        assert_eq!(
            prefix.state.main_token_supply.total_supply,
            1_000_000 + issued.issued_amount
        );
        assert_eq!(prefix.state.main_token_supply.circulating_supply, 1_000_000);
        assert_eq!(prefix.state.main_token_balances[BOB].liquid_balance, 15);
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(
                    e.body,
                    WorldEventBody::Domain(DomainEvent::ActionRejected { .. })
                ))
                .count(),
            4
        );
    });
}

#[test]
fn scheduled_policy_prices_future_issuance_and_distribution_funds_transfer() {
    let mut source = world();
    super::industry_fifo::approve(&mut source);
    source.submit_action(Action::RegisterAgent {
        agent_id: "alice-agent".into(),
        pos: GeoPos::new(0, 0, 0),
    });
    source.step().unwrap();
    source.state.time = source.governance_execution_policy.epoch_length_ticks.max(1) - 1;
    let epoch = 1 + crate::MAIN_TOKEN_POLICY_UPDATE_DELAY_EPOCHS;
    let mut next = source.state.main_token_config.clone();
    next.inflation_policy.base_rate_bps = 600;
    let policy = Action::UpdateMainTokenPolicy {
        proposal_id: 17,
        next,
    };
    let distribute = Action::DistributeMainTokenTreasury {
        proposal_id: 17,
        distribution_id: " first ".into(),
        bucket_id: crate::MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL.into(),
        distributions: vec![
            crate::MainTokenTreasuryDistribution {
                account_id: BOB.into(),
                amount: 3,
            },
            crate::MainTokenTreasuryDistribution {
                account_id: CAROL.into(),
                amount: 2,
            },
        ],
    };
    for action in [
        genesis(),
        vest(),
        Action::FundMainTokenTreasury {
            funding_id: "seed-eco".into(),
            funder_account_id: ALICE.into(),
            target_bucket_id: crate::MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL.into(),
            amount: 10,
            nonce: 1,
            memo: None,
            priority_tip: None,
            max_fee: None,
        },
        policy.clone(),
        policy,
        distribute.clone(),
        distribute,
        send(ALICE, BOB, 2, 2),
        send(ALICE, BOB, 1, 3),
    ] {
        source.submit_action(action);
    }
    let last = source.submit_action(send(BOB, CAROL, 6, 1));
    compare(source, last, |prefix, _| {
        let mut issued = prefix.clone();
        issued.state.time =
            issued.governance_execution_policy.epoch_length_ticks.max(1) * epoch - 1;
        let tick_last = issued.submit_action(send(ALICE, BOB, 1, 4));
        compare(issued, tick_last, |after, _| {
            assert_eq!(
                after.state.main_token_epoch_issuance_records[&epoch].inflation_rate_bps,
                600
            );
        });
        let state = &prefix.state;
        assert_eq!(
            state.main_token_treasury_distribution_records["first"].total_amount,
            5
        );
        assert_eq!(state.main_token_balances[CAROL].liquid_balance, 8);
        assert_eq!(state.main_token_transfer_nonces[ALICE], 3);
    });
}

#[test]
fn direct_treasury_genesis_unblocks_same_tick_starter_oc_and_slot1_claim_in_paged_fifo() {
    let mut source = World::new();
    source.set_main_token_config(MainTokenConfig {
        initial_supply: 500_000_000_000_000_000,
        ..Default::default()
    });
    for agent_id in ["starter", "claimer", "target"] {
        source.submit_action(Action::RegisterAgent {
            agent_id: agent_id.into(),
            pos: GeoPos::new(0, 0, 0),
        });
    }
    source.step().unwrap();

    for action in [
        Action::InitializeMainTokenGenesis {
            allocations: vec![
                MainTokenGenesisAllocationPlan {
                    bucket_id: "team".into(),
                    recipient: "protocol:team".into(),
                    ratio_bps: 5_000,
                    cliff_epochs: 90,
                    linear_unlock_epochs: 365,
                    start_epoch: 0,
                },
                MainTokenGenesisAllocationPlan {
                    bucket_id: "eco".into(),
                    recipient: "treasury:ecosystem_pool".into(),
                    ratio_bps: 4_000,
                    cliff_epochs: 0,
                    linear_unlock_epochs: 0,
                    start_epoch: 0,
                },
                MainTokenGenesisAllocationPlan {
                    bucket_id: "liveops".into(),
                    recipient: "treasury:restricted_starter_claim_liveops_pool".into(),
                    ratio_bps: 1_000,
                    cliff_epochs: 0,
                    linear_unlock_epochs: 0,
                    start_epoch: 0,
                },
            ],
        },
        Action::ClaimMainTokenVesting {
            bucket_id: "eco".into(),
            beneficiary: "treasury:ecosystem_pool".into(),
            nonce: 1,
            priority_tip: None,
            max_fee: None,
        },
        Action::ClaimStarterOc {
            agent_id: "starter".into(),
            player_id: "player-1".into(),
            public_key: Some(
                "1111111111111111111111111111111111111111111111111111111111111111".into(),
            ),
        },
    ] {
        source.submit_action(action);
    }
    let last = source.submit_action(crate::new_claim_agent_action("claimer", "target"));
    compare(source, last, |prefix, events| {
        let state = &prefix.state;
        assert_eq!(
            state.main_token_balances["oc:pk:1111111111111111111111111111111111111111111111111111111111111111"].liquid_balance,
            100_000_000
        );
        assert!(!state.main_token_balances.contains_key("starter"));
        assert_eq!(
            state.main_token_balances["protocol:team"].vested_balance,
            250_000_000_000_000_000
        );
        assert!(
            !state
                .main_token_balances
                .contains_key("treasury:ecosystem_pool")
        );
        assert_eq!(
            state.main_token_treasury_balances[crate::MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL],
            200_000_000_000_000_000 - 100_000_000 + 75_000_000_000
        );
        assert_eq!(
            state.main_token_treasury_balances
                [crate::MAIN_TOKEN_TREASURY_BUCKET_RESTRICTED_STARTER_CLAIM_LIVEOPS_POOL],
            50_000_000_000_000_000 - 325_000_000_000
        );
        assert_eq!(state.main_token_supply.total_burned, 50_000_000_000);
        assert_eq!(state.main_token_supply.circulating_supply, 100_000_000);
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(
                    e.body,
                    WorldEventBody::Domain(DomainEvent::ActionRejected { .. })
                ))
                .count(),
            1
        );
    });
}

#[test]
fn fund_treasury_debits_liquid_and_circulating_and_keeps_hot_paged_parity() {
    let mut source = world();
    let fund = |id: &str, bucket: &str, amount: u128, nonce: u64| Action::FundMainTokenTreasury {
        funding_id: id.into(),
        funder_account_id: ALICE_PADDED.into(),
        target_bucket_id: bucket.into(),
        amount,
        nonce,
        memo: Some(" seed ".into()),
        priority_tip: None,
        max_fee: None,
    };
    for action in [
        genesis(),
        vest(),
        fund("f-1", "ecosystem_pool", 300, 1),
        fund("f-replay", "ecosystem_pool", 10, 1),
        fund("f-bad-bucket", "gas_fee_treasury", 10, 2),
        fund("f-over", "ecosystem_pool", 2_000_000, 2),
    ] {
        source.submit_action(action);
    }
    let last = source.submit_action(fund("f-2", "restricted_starter_claim_liveops_pool", 200, 2));
    compare(source, last, |prefix, events| {
        let state = &prefix.state;
        assert_eq!(state.main_token_balances[ALICE].liquid_balance, 999_500);
        assert_eq!(state.main_token_supply.circulating_supply, 999_500);
        assert_eq!(state.main_token_supply.total_supply, 1_000_000);
        assert_eq!(state.main_token_treasury_balances["ecosystem_pool"], 300);
        assert_eq!(
            state.main_token_treasury_balances["restricted_starter_claim_liveops_pool"],
            200
        );
        assert_eq!(state.main_token_transfer_nonces[ALICE], 2);
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(
                    e.body,
                    WorldEventBody::Domain(DomainEvent::ActionRejected { .. })
                ))
                .count(),
            3
        );
    });
}

#[test]
fn delayed_supply_cap_projection_and_overcap_activation_keep_hot_paged_parity() {
    let mut source = World::new();
    source.set_main_token_config(MainTokenConfig {
        initial_supply: 1_000,
        inflation_policy: oasis7_agent_api::world_action::MainTokenInflationPolicy {
            base_rate_bps: 300,
            min_rate_bps: 300,
            max_rate_bps: 300,
            target_stake_ratio_bps: 6_000,
            stake_feedback_gain_bps: 0,
            epochs_per_year: 10,
        },
        ..Default::default()
    });
    super::industry_fifo::approve(&mut source);
    source.submit_action(Action::InitializeMainTokenGenesis {
        allocations: vec![MainTokenGenesisAllocationPlan {
            bucket_id: "eco".into(),
            recipient: "treasury:ecosystem_pool".into(),
            ratio_bps: 10_000,
            cliff_epochs: 0,
            linear_unlock_epochs: 0,
            start_epoch: 0,
        }],
    });
    source.step().unwrap();
    // Schedule max_supply = Some(1_000) at epoch 0 while circulating_supply == 0, then expand
    // circulating_supply in the same tick after scheduling so epoch 1 issues +3 (total 1_003).
    let mut cap_cfg = source.state.main_token_config.clone();
    cap_cfg.max_supply = Some(1_000);
    source.submit_action(Action::UpdateMainTokenPolicy {
        proposal_id: 17,
        next: cap_cfg.clone(),
    });
    let last = source.submit_action(Action::DistributeMainTokenTreasury {
        proposal_id: 17,
        distribution_id: "expand".into(),
        bucket_id: crate::MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL.into(),
        distributions: vec![crate::MainTokenTreasuryDistribution {
            account_id: ALICE.into(),
            amount: 1_000,
        }],
    });
    compare(source, last, |prefix, _| {
        let epoch_ticks = prefix.governance_execution_policy.epoch_length_ticks.max(1);
        let mut epoch1 = prefix.clone();
        epoch1.state.time = epoch_ticks - 1;
        // Now circulating_supply == 1_000, so another cap=1_000 at epoch 1 rejects, while epoch 1
        // issues +3 (pushing total_supply to 1_003 > scheduled epoch-2 cap of 1_000).
        let reject_last = epoch1.submit_action(Action::UpdateMainTokenPolicy {
            proposal_id: 17,
            next: cap_cfg,
        });
        compare(epoch1, reject_last, |after_e1, events_e1| {
            assert_eq!(after_e1.state.main_token_supply.total_supply, 1_003);
            assert!(events_e1.iter().any(|e| matches!(
                e.body,
                WorldEventBody::Domain(DomainEvent::ActionRejected { .. })
            )));
            let mut epoch2 = after_e1.clone();
            epoch2.state.time = epoch_ticks * 2 - 1;
            let tick_e2 = epoch2.submit_action(send(ALICE, BOB, 1, 1));
            compare(epoch2, tick_e2, |after_e2, _| {
                assert_eq!(after_e2.state.main_token_supply.total_supply, 1_003);
                assert!(
                    !after_e2
                        .state
                        .main_token_epoch_issuance_records
                        .contains_key(&2)
                );
                assert_eq!(after_e2.state.main_token_balances[BOB].liquid_balance, 1);
            });
        });
    });
}
