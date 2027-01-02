use super::*;

#[test]
fn main_token_fee_settlement_burns_supply_and_tracks_treasury_buckets() {
    let mut world = World::new();
    world.set_main_token_config(MainTokenConfig {
        initial_supply: 1_000,
        burn_policy: MainTokenBurnPolicy {
            gas_base_fee_burn_bps: 3_000,
            slash_burn_bps: 5_000,
            module_fee_burn_bps: 2_000,
        },
        ..MainTokenConfig::default()
    });
    world.submit_action(Action::InitializeMainTokenGenesis {
        allocations: vec![MainTokenGenesisAllocationPlan {
            bucket_id: "genesis_pool".to_string(),
            ratio_bps: 10_000,
            recipient: "protocol:treasury".to_string(),
            cliff_epochs: 0,
            linear_unlock_epochs: 0,
            start_epoch: 0,
        }],
    });
    world.step().expect("initialize main token genesis");
    world.set_main_token_supply(MainTokenSupplyState {
        total_supply: 1_000,
        circulating_supply: 500,
        total_issued: 0,
        total_burned: 0,
    });

    world
        .apply_endogenous_main_token_fee_settlement(MainTokenFeeKind::GasBaseFee, 100)
        .expect("settle gas fee");
    world
        .apply_endogenous_main_token_fee_settlement(MainTokenFeeKind::SlashPenalty, 100)
        .expect("settle slash fee");
    world
        .apply_endogenous_main_token_fee_settlement(MainTokenFeeKind::ModuleFee, 100)
        .expect("settle module fee");

    assert_eq!(world.main_token_supply().total_supply, 900);
    assert_eq!(world.main_token_supply().circulating_supply, 200);
    assert_eq!(world.main_token_supply().total_burned, 100);
    assert_eq!(
        world.main_token_treasury_balance(MAIN_TOKEN_TREASURY_BUCKET_GAS_FEE),
        70
    );
    assert_eq!(
        world.main_token_treasury_balance(MAIN_TOKEN_TREASURY_BUCKET_SLASH),
        50
    );
    assert_eq!(
        world.main_token_treasury_balance(MAIN_TOKEN_TREASURY_BUCKET_MODULE_FEE),
        80
    );

    let err = world
        .apply_endogenous_main_token_fee_settlement(MainTokenFeeKind::GasBaseFee, 250)
        .expect_err("insufficient circulating should reject");
    assert!(format!("{err:?}").contains("circulating"));
    world.submit_action(Action::SettleMainTokenFee {
        fee_kind: MainTokenFeeKind::GasBaseFee,
        amount: 10,
    });
    world
        .step()
        .expect("external fee settlement action must be sealed");
    match &world.journal().events.last().expect("event").body {
        WorldEventBody::Domain(DomainEvent::ActionRejected { reason, .. }) => match reason {
            RejectReason::RuleDenied { notes } => {
                assert!(
                    notes
                        .iter()
                        .any(|note| note.contains("sealed from external submission"))
                );
            }
            other => panic!("expected RuleDenied, got {other:?}"),
        },
        other => panic!("expected ActionRejected, got {other:?}"),
    }
}

#[test]
fn direct_treasury_genesis_buckets_fund_day0_starter_oc_and_slot1_claim_with_zero_genesis_liquid() {
    let mut world = World::new();
    world.set_main_token_config(production_hardened_main_token_config());
    for agent_id in ["starter-agent", "claimer-agent", "target-agent"] {
        world.submit_action(Action::RegisterAgent {
            agent_id: agent_id.to_string(),
            pos: oasis7_agent_api::world_action::GeoPos::new(0, 0, 0),
        });
    }
    world.step().expect("register agents");

    world.submit_action(Action::InitializeMainTokenGenesis {
        allocations: vec![
            MainTokenGenesisAllocationPlan {
                bucket_id: "team_vesting".to_string(),
                ratio_bps: 8_500,
                recipient: "protocol:team-core-vesting".to_string(),
                cliff_epochs: 365,
                linear_unlock_epochs: 1_095,
                start_epoch: 0,
            },
            MainTokenGenesisAllocationPlan {
                bucket_id: "ecosystem_day0_pool".to_string(),
                ratio_bps: 1_000,
                recipient: "treasury:ecosystem_pool".to_string(),
                cliff_epochs: 0,
                linear_unlock_epochs: 0,
                start_epoch: 0,
            },
            MainTokenGenesisAllocationPlan {
                bucket_id: "liveops_day0_pool".to_string(),
                ratio_bps: 500,
                recipient: "treasury:restricted_starter_claim_liveops_pool".to_string(),
                cliff_epochs: 0,
                linear_unlock_epochs: 0,
                start_epoch: 0,
            },
        ],
    });
    world
        .step()
        .expect("initialize genesis with direct treasury buckets");

    assert_eq!(
        world.main_token_supply().total_supply,
        into_u128(FROZEN_MAIN_TOKEN_INITIAL_SUPPLY)
    );
    assert_eq!(world.main_token_supply().circulating_supply, 0);
    assert!(
        world
            .main_token_account_balance("treasury:ecosystem_pool")
            .is_none()
    );
    assert_eq!(
        world
            .main_token_account_balance("protocol:team-core-vesting")
            .expect("team vested account")
            .liquid_balance,
        0
    );
    const OC: u128 = 1_000_000_000;
    assert_eq!(
        world.main_token_treasury_balance(MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL),
        1_000_000_000 * OC
    );
    assert_eq!(
        world.main_token_treasury_balance(
            MAIN_TOKEN_TREASURY_BUCKET_RESTRICTED_STARTER_CLAIM_LIVEOPS_POOL
        ),
        500_000_000 * OC
    );

    // Day-0 Starter OC claim succeeds directly from ecosystem_pool onto canonical oc:pk account.
    world.submit_action(Action::ClaimStarterOc {
        agent_id: "starter-agent".to_string(),
        player_id: "player-starter".to_string(),
        public_key: Some(
            "1111111111111111111111111111111111111111111111111111111111111111".to_string(),
        ),
        sybil_attestation: None,
    });
    // Day-0 slot-1 Agent claim for a zero-balance account auto-funds from liveops pool.
    world.submit_action(crate::new_claim_agent_action(
        "claimer-agent".to_string(),
        "target-agent".to_string(),
    ));
    world.step().expect("day0 starter OC and slot-1 claim");

    assert_eq!(
        world.main_token_liquid_balance(
            "oc:pk:1111111111111111111111111111111111111111111111111111111111111111"
        ),
        100_000_000
    );
    assert_eq!(world.main_token_liquid_balance("starter-agent"), 0);
    assert_eq!(world.main_token_liquid_balance("claimer-agent"), 0);
    assert_eq!(
        world
            .agent_claim("target-agent")
            .expect("slot-1 claim created")
            .claim_owner_id,
        "claimer-agent"
    );
    assert_eq!(
        world.main_token_treasury_balance(
            MAIN_TOKEN_TREASURY_BUCKET_RESTRICTED_STARTER_CLAIM_LIVEOPS_POOL
        ),
        (500_000_000 - 325) * OC
    );
    // Ecosystem pool paid 100_000_000 (0.1 OC) starter OC and received 50 OC activation treasury + 25 OC upkeep.
    assert_eq!(
        world.main_token_treasury_balance(MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL),
        1_000_000_000 * OC - 100_000_000 + 75 * OC
    );
    assert_eq!(world.main_token_supply().total_burned, 50 * OC);
    assert_eq!(world.main_token_supply().circulating_supply, 100_000_000);
}

#[test]
fn direct_treasury_genesis_rejects_invalid_bucket_nonzero_vesting_and_vesting_claim() {
    let mut world = World::new();
    world.set_main_token_config(MainTokenConfig {
        initial_supply: 10_000,
        ..Default::default()
    });

    // 1. Disallowed treasury bucket rejected.
    world.submit_action(Action::InitializeMainTokenGenesis {
        allocations: vec![MainTokenGenesisAllocationPlan {
            bucket_id: "bad_treasury".to_string(),
            ratio_bps: 10_000,
            recipient: "treasury:gas_fee_treasury".to_string(),
            cliff_epochs: 0,
            linear_unlock_epochs: 0,
            start_epoch: 0,
        }],
    });
    world.step().expect("reject disallowed treasury bucket");
    assert_eq!(world.main_token_supply().total_supply, 0);

    // 2. Non-zero cliff_epochs on direct treasury bucket rejected.
    world.submit_action(Action::InitializeMainTokenGenesis {
        allocations: vec![MainTokenGenesisAllocationPlan {
            bucket_id: "bad_cliff".to_string(),
            ratio_bps: 10_000,
            recipient: "treasury:ecosystem_pool".to_string(),
            cliff_epochs: 10,
            linear_unlock_epochs: 0,
            start_epoch: 0,
        }],
    });
    world
        .step()
        .expect("reject nonzero cliff on treasury bucket");
    assert_eq!(world.main_token_supply().total_supply, 0);

    // 3. Valid direct treasury genesis cannot be claimed via ClaimMainTokenVesting.
    world.submit_action(Action::InitializeMainTokenGenesis {
        allocations: vec![MainTokenGenesisAllocationPlan {
            bucket_id: "eco_direct".to_string(),
            ratio_bps: 10_000,
            recipient: "treasury:ecosystem_pool".to_string(),
            cliff_epochs: 0,
            linear_unlock_epochs: 0,
            start_epoch: 0,
        }],
    });
    world.submit_action(Action::ClaimMainTokenVesting {
        bucket_id: "eco_direct".to_string(),
        beneficiary: "treasury:ecosystem_pool".to_string(),
        nonce: 1,
        priority_tip: None,
        max_fee: None,
    });
    world
        .step()
        .expect("initialize valid treasury genesis and reject vesting claim");

    assert_eq!(world.main_token_supply().total_supply, 10_000);
    assert_eq!(world.main_token_supply().circulating_supply, 0);
    assert_eq!(
        world.main_token_treasury_balance(MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL),
        10_000
    );
    match &world
        .journal()
        .events
        .last()
        .expect("vesting reject event")
        .body
    {
        WorldEventBody::Domain(DomainEvent::ActionRejected { reason, .. }) => match reason {
            RejectReason::RuleDenied { notes } => {
                assert!(
                    notes
                        .iter()
                        .any(|note| note.contains("direct treasury genesis bucket")),
                    "unexpected notes: {notes:?}"
                );
            }
            other => panic!("expected RuleDenied, got {other:?}"),
        },
        other => panic!("expected ActionRejected, got {other:?}"),
    }
}

#[test]
fn main_token_treasury_funded_event_debits_liquid_circulating_credits_treasury_and_enforces_nonce()
{
    let mut world = World::new();
    world.set_main_token_supply(MainTokenSupplyState {
        total_supply: 1_000,
        circulating_supply: 600,
        total_issued: 0,
        total_burned: 0,
    });
    world
        .set_main_token_account_balance("funder-1", 600, 400)
        .expect("seed funder balance");

    world
        .append_event_for_test(
            WorldEventBody::Domain(DomainEvent::MainTokenTreasuryFunded {
                funding_id: "fund-day1-liveops".to_string(),
                funder_account_id: "funder-1".to_string(),
                target_bucket_id: MAIN_TOKEN_TREASURY_BUCKET_RESTRICTED_STARTER_CLAIM_LIVEOPS_POOL
                    .to_string(),
                amount: 250,
                nonce: 1,
                memo: Some("seed liveops pool".to_string()),
                fee_paid: None,
                fee_burned: None,
                fee_treasury: None,
            }),
            None,
        )
        .expect("apply MainTokenTreasuryFunded");

    assert_eq!(world.main_token_liquid_balance("funder-1"), 350);
    assert_eq!(
        world
            .main_token_account_balance("funder-1")
            .expect("funder account")
            .vested_balance,
        400
    );
    assert_eq!(world.main_token_supply().total_supply, 1_000);
    assert_eq!(world.main_token_supply().circulating_supply, 350);
    assert_eq!(
        world.main_token_treasury_balance(
            MAIN_TOKEN_TREASURY_BUCKET_RESTRICTED_STARTER_CLAIM_LIVEOPS_POOL
        ),
        250
    );

    // Replay with same nonce must fail closed without mutating state.
    assert!(
        world
            .append_event_for_test(
                WorldEventBody::Domain(DomainEvent::MainTokenTreasuryFunded {
                    funding_id: "fund-replay".to_string(),
                    funder_account_id: "funder-1".to_string(),
                    target_bucket_id: MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL.to_string(),
                    amount: 50,
                    nonce: 1,
                    memo: None,
                    fee_paid: None,
                    fee_burned: None,
                    fee_treasury: None,
                }),
                None,
            )
            .is_err()
    );
    // Disallowed treasury bucket must fail closed.
    assert!(
        world
            .append_event_for_test(
                WorldEventBody::Domain(DomainEvent::MainTokenTreasuryFunded {
                    funding_id: "fund-disallowed".to_string(),
                    funder_account_id: "funder-1".to_string(),
                    target_bucket_id: MAIN_TOKEN_TREASURY_BUCKET_GAS_FEE.to_string(),
                    amount: 50,
                    nonce: 2,
                    memo: None,
                    fee_paid: None,
                    fee_burned: None,
                    fee_treasury: None,
                }),
                None,
            )
            .is_err()
    );
    assert_eq!(world.main_token_liquid_balance("funder-1"), 350);
    assert_eq!(world.main_token_supply().circulating_supply, 350);
}
