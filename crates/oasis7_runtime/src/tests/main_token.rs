use super::super::*;
use std::collections::{BTreeMap, BTreeSet};

#[path = "main_token/raw_monetary_core_publication_transaction_regressions.rs"]
mod raw_monetary_core_publication_transaction_regressions;
#[path = "main_token/raw_monetary_governance_publication_transaction_regressions.rs"]
mod raw_monetary_governance_publication_transaction_regressions;
#[path = "main_token/raw_policy_treasury_publication_transaction_regressions.rs"]
mod raw_policy_treasury_publication_transaction_regressions;
#[path = "main_token/raw_starter_oc_publication_transaction_regressions.rs"]
mod raw_starter_oc_publication_transaction_regressions;

pub(super) fn set_main_token_controller_registry_for_tests(
    world: &mut World,
    ecosystem_controller: &str,
) {
    world
        .set_governance_main_token_controller_registry(GovernanceMainTokenControllerRegistry {
            genesis_controller_account_id: "msig.genesis.v1".to_string(),
            treasury_bucket_controller_slots: BTreeMap::from([(
                MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL.to_string(),
                ecosystem_controller.to_string(),
            )]),
            restricted_starter_claim_admin_account_ids: BTreeSet::new(),
            controller_signer_policies: BTreeMap::from([
                (
                    "msig.genesis.v1".to_string(),
                    GovernanceThresholdSignerPolicy {
                        threshold: 1,
                        allowed_public_keys: BTreeSet::from([
                            "6249e5a58278dbc4e629a16b5d33f6b84c39e3ceeb10e963bb9ef64ea4daac30"
                                .to_string(),
                        ]),
                    },
                ),
                (
                    ecosystem_controller.to_string(),
                    GovernanceThresholdSignerPolicy {
                        threshold: 2,
                        allowed_public_keys: BTreeSet::from([
                            "13c160fc0f516b9a5663aa00c2a5446be6467f68ce341fdd79cdb64224dffd20"
                                .to_string(),
                            "10fa4d90abf753ec1aa54aee3ea53bab25f43e7078897e1fb6a3777af2255bcb"
                                .to_string(),
                        ]),
                    },
                ),
            ]),
        })
        .expect("set controller registry for tests");
}

#[path = "main_token_core_tests.rs"]
mod core_tests;
#[path = "main_token_governance_tests.rs"]
mod governance_tests;

#[test]
fn production_10b_oc_supply_crosses_u64_max_and_0_1_starter_oc_cannot_cover_claim() {
    let mut w = World::new();
    let mut cfg = production_hardened_main_token_config();
    cfg.inflation_policy.epochs_per_year = 1;
    w.set_main_token_config(cfg);
    for id in ["c", "t"] {
        let pos = crate::tests::pos(0, 0);
        w.submit_action(Action::RegisterAgent {
            agent_id: id.into(),
            pos,
        });
    }
    let mut allocations = core_tests::frozen_supply_genesis_sheet_fixture();
    allocations[4].recipient = "treasury:ecosystem_pool".into();
    w.submit_action(Action::InitializeMainTokenGenesis { allocations });
    let pk = Some("k1".into());
    w.submit_action(Action::ClaimStarterOc {
        agent_id: "c".into(),
        player_id: "p1".into(),
        public_key: pk,
    });
    w.submit_action(Action::ClaimAgent {
        claimer_agent_id: "c".into(),
        target_agent_id: "t".into(),
    });
    for _ in 0..5 {
        w.step().unwrap();
    }
    assert_eq!(w.main_token_liquid_balance("c"), 100_000_000);
    assert!(100_000_000 < crate::agent_claims::AGENT_CLAIM_BASE_UPKEEP_PER_EPOCH);
    assert!(w.agent_claim("t").is_none());
    let mut issued = 0_u128;
    for e in 1..=9 {
        w.submit_action(Action::ApplyMainTokenEpochIssuance {
            epoch_index: e,
            actual_stake_ratio_bps: 0,
        });
        w.step().unwrap();
        let r = w.main_token_epoch_issuance_record(e).unwrap();
        let sum = r.staking_reward_amount + r.node_service_reward_amount;
        assert_eq!(
            sum + r.ecosystem_pool_amount + r.security_reserve_amount,
            r.issued_amount
        );
        issued += r.issued_amount;
    }
    let s = w.main_token_supply();
    assert!(s.total_supply > u128::from(u64::MAX) && s.total_issued == issued);
    assert_eq!(
        s.total_supply,
        FROZEN_MAIN_TOKEN_INITIAL_SUPPLY + issued - s.total_burned
    );
}
