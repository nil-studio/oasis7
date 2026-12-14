use super::industry_fifo::compare;
use super::*;
use crate::{MainTokenConfig, MainTokenFeeKind, MainTokenGenesisAllocationPlan};

fn genesis() -> Action {
    Action::InitializeMainTokenGenesis {
        allocations: vec![MainTokenGenesisAllocationPlan {
            bucket_id: "vesting".into(),
            recipient: "alice".into(),
            ratio_bps: 10000,
            cliff_epochs: 0,
            linear_unlock_epochs: 0,
            start_epoch: 0,
        }],
    }
}
fn vest() -> Action {
    Action::ClaimMainTokenVesting {
        beneficiary: "alice".into(),
        bucket_id: "vesting".into(),
        nonce: 1,
    }
}
fn send(from: &str, to: &str, amount: u64, nonce: u64) -> Action {
    Action::TransferMainToken {
        from_account_id: from.into(),
        to_account_id: to.into(),
        amount,
        nonce,
        asset_id: Some(" OC ".into()),
        memo: Some(" FIFO ".into()),
        chain_id: None,
        network_id: None,
        tx_version: None,
        tx_type: None,
        valid_until_unix_ms: None,
        max_fee: None,
        fee_asset_id: None,
        application_payload_hash: None,
        client_request_id: None,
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
        send(" alice ", "bob", 40, 1),
        send("alice", "bob", 1, 1),
        send("bob", "carol", 41, 1),
    ] {
        source.submit_action(action);
    }
    let last = source.submit_action(send("bob", "carol", 19, 1));
    compare(source, last, |prefix, events| {
        let state = &prefix.state;
        assert_eq!(state.main_token_balances["alice"].liquid_balance, 999960);
        assert_eq!(state.main_token_balances["bob"].liquid_balance, 21);
        assert_eq!(state.main_token_balances["carol"].liquid_balance, 19);
        assert_eq!(state.main_token_transfer_nonces["bob"], 1);
        assert_eq!(state.main_token_claim_nonces["alice"], 1);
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
fn repeated_issuance_and_fee_settlement_share_supply_and_treasury() {
    let mut source = world();
    source.submit_action(genesis());
    source.submit_action(vest());
    source.step().unwrap();
    let issue = |epoch_index| Action::ApplyMainTokenEpochIssuance {
        epoch_index,
        actual_stake_ratio_bps: 6000,
    };
    let fee = |amount| Action::SettleMainTokenFee {
        fee_kind: MainTokenFeeKind::GasBaseFee,
        amount,
    };
    for action in [issue(1), fee(100), issue(1), fee(0), issue(2)] {
        source.submit_action(action);
    }
    let last = source.submit_action(fee(50));
    compare(source, last, |prefix, events| {
        assert_eq!(prefix.state.main_token_epoch_issuance_records.len(), 2);
        assert_eq!(prefix.state.main_token_supply.circulating_supply, 999850);
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(
                    e.body,
                    WorldEventBody::Domain(DomainEvent::ActionRejected { .. })
                ))
                .count(),
            2
        );
    });
}

#[test]
fn scheduled_policy_prices_future_issuance_and_distribution_funds_transfer() {
    let mut source = world();
    super::industry_fifo::approve(&mut source);
    source.submit_action(Action::RegisterAgent {
        agent_id: "alice".into(),
        pos: GeoPos::new(0, 0, 0),
    });
    source.step().unwrap();
    let epoch = source.state.time + 3;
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
                account_id: "bob".into(),
                amount: 3,
            },
            crate::MainTokenTreasuryDistribution {
                account_id: "carol".into(),
                amount: 2,
            },
        ],
    };
    for action in [
        genesis(),
        vest(),
        policy.clone(),
        policy,
        Action::ApplyMainTokenEpochIssuance {
            epoch_index: epoch,
            actual_stake_ratio_bps: 6000,
        },
        distribute.clone(),
        distribute,
        send("alice", "bob", 2, 1),
        send("alice", "bob", 1, 2),
    ] {
        source.submit_action(action);
    }
    let last = source.submit_action(send("bob", "carol", 6, 1));
    compare(source, last, |prefix, _| {
        let state = &prefix.state;
        assert_eq!(
            state.main_token_epoch_issuance_records[&epoch].inflation_rate_bps,
            600
        );
        assert_eq!(
            state.main_token_treasury_distribution_records["first"].total_amount,
            5
        );
        assert_eq!(state.main_token_balances["carol"].liquid_balance, 8);
        assert_eq!(state.main_token_transfer_nonces["alice"], 2);
    });
}
