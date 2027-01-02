use crate::{
    AgentCell, MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL as ECOSYSTEM, MaterialLedgerId,
    WorldError, WorldState, agent_state::AgentState,
};
use oasis7_agent_api::world_action::GeoPos;
use oasis7_world_state::world::agent_claim_nonterminal_replay::*;
use oasis7_world_state::world::*;
use std::convert::Infallible;

const ACTOR: &str = "claim-owner";
const TARGET: &str = "retained-outer-key";
const EMBEDDED: &str = "embedded-claim-target";

fn fixture() -> WorldState {
    let mut state = WorldState::default();
    state.agents.insert(
        ACTOR.into(),
        AgentCell::new(AgentState::new(ACTOR, GeoPos::new(0, 0, 0)), 2),
    );
    let row = serde_json::from_value(serde_json::json!({
        "target_agent_id": EMBEDDED,
        "claim_owner_id": ACTOR,
        "slot_index": 1,
        "upkeep_per_epoch": 10,
        "upkeep_paid_through_epoch": 6,
        "delinquent_since_epoch": 7,
        "grace_deadline_epoch": 12,
        "idle_warning_emitted_at_epoch": 8
    }))
    .unwrap();
    state.agent_claims.insert(TARGET.into(), row);
    state.agent_claim_last_processed_epoch = 8;
    state.main_token_balances.insert(
        ACTOR.into(),
        MainTokenAccountBalance {
            account_id: "old-token-account-id".into(),
            liquid_balance: 40,
            vested_balance: 16,
            restricted_starter_claim_balance: 10,
            restricted_fee_grant_balance: 5,
        },
    );
    state.main_token_supply = MainTokenSupplyState {
        total_supply: 200,
        circulating_supply: 90,
        total_issued: 209,
        total_burned: 9,
    };
    state
        .main_token_treasury_balances
        .insert(ECOSYSTEM.into(), 33);
    state.materials.insert("old-ore".into(), 5);
    state
}

fn read(world: &WorldState) -> ClaimUpkeepRead<'_> {
    ClaimUpkeepRead {
        claim: world.agent_claims.get(TARGET),
        account: world.main_token_balances.get(ACTOR),
        supply: &world.main_token_supply,
    }
}

fn upkeep(version: u8) -> DomainEvent {
    DomainEvent::AgentClaimUpkeepSettled {
        activity_contract_version: version,
        claimer_agent_id: ACTOR.into(),
        target_agent_id: TARGET.into(),
        settled_at_epoch: 11,
        charged_epochs: 2,
        amount: 20,
        restricted_spent_amount: 10,
        liquid_spent_amount: 10,
        upkeep_paid_through_epoch: 3,
    }
}

#[test]
fn both_recorded_upkeep_activity_versions_install_exact_borrowed_writes() {
    let base_state = fixture();
    for version in [0, 1] {
        let mut state = base_state.clone();
        let event = upkeep(version);
        let plan = prepare_claim_upkeep_replay(&event, read(&state), || {
            Ok::<_, Infallible>(state.main_token_treasury_balances[ECOSYSTEM])
        })
        .unwrap();
        assert_eq!(
            (plan.account_id, plan.liquid, plan.vested, plan.restricted),
            ("old-token-account-id", 30, 16, 0)
        );
        assert_eq!(plan.supply.circulating_supply, 70);
        assert_eq!(
            (plan.ecosystem, plan.settled_at_epoch, plan.activate_owner),
            (53, 11, version == 0)
        );
        let mut expected_claim = state.agent_claims[TARGET].clone();
        plan.apply_claim(&mut expected_claim);
        assert_eq!(expected_claim.upkeep_paid_through_epoch, 3);
        assert_eq!(expected_claim.delinquent_since_epoch, None);
        assert_eq!(expected_claim.grace_deadline_epoch, None);
        assert_eq!(expected_claim.idle_warning_emitted_at_epoch, Some(8));
        let expected_account = MainTokenAccountBalance {
            account_id: plan.account_id.to_owned(),
            liquid_balance: plan.liquid,
            vested_balance: plan.vested,
            restricted_starter_claim_balance: plan.restricted,
            restricted_fee_grant_balance: plan.fee_grant,
        };
        let expected_supply = plan.supply.clone();
        state.apply_domain_event(&event, 14).unwrap();
        assert_eq!(
            state.agents[ACTOR].last_active,
            if version == 0 { 14 } else { 2 }
        );
        assert_eq!(state.agent_claims[EMBEDDED], expected_claim);
        assert_eq!(state.agent_claims[TARGET].upkeep_paid_through_epoch, 6);
        assert_eq!(state.agent_claim_last_processed_epoch, 11);
        assert_eq!(state.main_token_balances[ACTOR], expected_account);
        assert_eq!(state.main_token_supply, expected_supply);
        assert_eq!(state.main_token_treasury_balances[ECOSYSTEM], 53);
        assert_eq!(
            state.material_ledgers[&MaterialLedgerId::World],
            state.materials
        );
    }
}

#[test]
fn upkeep_error_order_keeps_treasury_and_activity_checks_after_balances() {
    let mut state = fixture();
    let event = upkeep(2);
    state.main_token_supply.circulating_supply = 12;
    let result = prepare_claim_upkeep_replay(&event, read(&state), || -> Result<_, Infallible> {
        panic!("circulating balance rejects before a treasury lookup")
    });
    assert!(
        matches!(result, Err(ClaimUpkeepReplayError::Rule(reason)) if reason.to_string() == "main token circulating supply insufficient: circulating=12 amount=20")
    );
    state.main_token_supply.circulating_supply = 90;
    let result = prepare_claim_upkeep_replay(&event, read(&state), || Err("cancelled"));
    assert!(matches!(
        result,
        Err(ClaimUpkeepReplayError::Source("cancelled"))
    ));
    state
        .main_token_treasury_balances
        .insert(ECOSYSTEM.into(), u128::MAX);
    let snapshot = state.clone();
    let treasury_error = format!("main token treasury overflow: bucket={ECOSYSTEM} amount=20");
    assert!(
        matches!(state.apply_domain_event(&event, 14), Err(WorldError::ResourceBalanceInvalid { reason }) if reason == treasury_error)
    );
    assert_eq!(state.agent_claims, snapshot.agent_claims);
    assert_eq!(state.main_token_balances, snapshot.main_token_balances);
    assert_eq!(state.main_token_supply, snapshot.main_token_supply);
    assert_eq!(
        state.main_token_treasury_balances,
        snapshot.main_token_treasury_balances
    );
    assert_eq!(state.agents[ACTOR].last_active, 2);
    assert_eq!(state.materials, snapshot.materials);
    assert_eq!(state.material_ledgers, snapshot.material_ledgers);
    state
        .main_token_treasury_balances
        .insert(ECOSYSTEM.into(), 33);
    assert!(
        matches!(state.apply_domain_event(&event, 14), Err(WorldError::ResourceBalanceInvalid { reason }) if reason == "unsupported_claim_activity_contract")
    );
    assert_eq!(state.agent_claim_last_processed_epoch, 8);
    assert_eq!(state.agent_claims, snapshot.agent_claims);
    assert_eq!(state.main_token_balances, snapshot.main_token_balances);
}

#[test]
fn grace_and_repeated_warning_update_the_native_raw_row_without_touching_activity() {
    let mut state = fixture();
    let grace = DomainEvent::AgentClaimEnteredGrace {
        claimer_agent_id: ACTOR.into(),
        target_agent_id: TARGET.into(),
        delinquent_since_epoch: 10,
        grace_deadline_epoch: 11,
        upkeep_arrears_amount: 20,
    };
    let mut expected = state.agent_claims[TARGET].clone();
    prepare_claim_grace_or_warning(&grace, &expected)
        .unwrap()
        .apply(&mut expected);
    state.apply_domain_event(&grace, 14).unwrap();
    assert_eq!(state.agent_claims[EMBEDDED], expected);
    assert_eq!(state.agent_claims[TARGET].grace_deadline_epoch, Some(12));
    let warning = DomainEvent::AgentClaimIdleWarning {
        claimer_agent_id: ACTOR.into(),
        target_agent_id: EMBEDDED.into(),
        warning_emitted_at_epoch: 9,
        forced_reclaim_at_epoch: 9,
    };
    prepare_claim_grace_or_warning(&warning, &expected)
        .unwrap()
        .apply(&mut expected);
    state.apply_domain_event(&warning, 14).unwrap();
    assert_eq!(state.agent_claims[EMBEDDED], expected);
    assert_eq!(
        state.agent_claims[EMBEDDED].idle_warning_emitted_at_epoch,
        Some(9)
    );
    assert_eq!(state.agent_claims[EMBEDDED].grace_deadline_epoch, Some(11));
    assert_eq!(state.agents[ACTOR].last_active, 2);
    assert_eq!(state.agent_claim_last_processed_epoch, 8);
    assert_eq!(state.main_token_treasury_balances[ECOSYSTEM], 33);
    assert_eq!(
        state.material_ledgers[&MaterialLedgerId::World],
        state.materials
    );
}

#[test]
fn invalid_light_replay_keeps_exact_owner_then_arrears_and_epoch_priority() {
    let mut state = fixture();
    let invalid_grace = DomainEvent::AgentClaimEnteredGrace {
        claimer_agent_id: ACTOR.into(),
        target_agent_id: TARGET.into(),
        delinquent_since_epoch: 10,
        grace_deadline_epoch: 9,
        upkeep_arrears_amount: 0,
    };
    state.agent_claims.get_mut(TARGET).unwrap().claim_owner_id = "wrong-owner".into();
    let owner_error = format!(
        "agent claim grace owner mismatch: target={TARGET} owner=wrong-owner claimer={ACTOR}"
    );
    assert!(
        matches!(state.apply_domain_event(&invalid_grace, 14), Err(WorldError::ResourceBalanceInvalid { reason }) if reason == owner_error)
    );
    state.agent_claims.get_mut(TARGET).unwrap().claim_owner_id = ACTOR.into();
    let arrears_error = format!("agent claim grace arrears must be positive: target={TARGET}");
    assert!(
        matches!(state.apply_domain_event(&invalid_grace, 14), Err(WorldError::ResourceBalanceInvalid { reason }) if reason == arrears_error)
    );
    let warning = DomainEvent::AgentClaimIdleWarning {
        claimer_agent_id: ACTOR.into(),
        target_agent_id: TARGET.into(),
        warning_emitted_at_epoch: 9,
        forced_reclaim_at_epoch: 8,
    };
    let epoch_error =
        format!("agent claim idle warning epoch mismatch: target={TARGET} warning=9 forced=8");
    assert!(
        matches!(state.apply_domain_event(&warning, 14), Err(WorldError::ResourceBalanceInvalid { reason }) if reason == epoch_error)
    );
    assert!(!state.agent_claims.contains_key(EMBEDDED));
    assert_eq!(state.agents[ACTOR].last_active, 2);
}
