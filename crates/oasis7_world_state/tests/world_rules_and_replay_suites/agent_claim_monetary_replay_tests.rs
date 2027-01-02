use crate::{
    AgentCell, MaterialLedgerId, WorldError, WorldState,
    agent_claims::{agent_claim_quote, split_agent_claim_upfront_funding},
    agent_state::AgentState,
    world::agent_claim_economic_publication::PreparedAgentClaimEconomic,
};
use oasis7_agent_api::world_action::GeoPos;
use oasis7_world_state::main_token::{
    MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL as ECOSYSTEM,
    MAIN_TOKEN_TREASURY_BUCKET_RESTRICTED_STARTER_CLAIM_LIVEOPS_POOL as LIVEOPS,
};
use oasis7_world_state::world::agent_claim_monetary_replay::*;
use oasis7_world_state::{DomainEvent, MainTokenAccountBalance, MainTokenSupplyState};

const OWNER: &str = "owner";
const TARGET: &str = "target";
const OC: u128 = 1_000_000_000;

fn fixture(liquid: Option<u128>, liveops: u128) -> WorldState {
    let mut state = WorldState::default();
    for agent in [OWNER, TARGET] {
        state.agents.insert(
            agent.into(),
            AgentCell::new(AgentState::new(agent, GeoPos::new(0, 0, 0)), 0),
        );
    }
    state.main_token_supply = MainTokenSupplyState {
        total_supply: liquid.unwrap_or_default() + liveops + 40 * OC,
        circulating_supply: liquid.unwrap_or_default(),
        total_issued: liquid.unwrap_or_default() + liveops + 40 * OC,
        total_burned: 9 * OC,
    };
    if let Some(liquid_balance) = liquid {
        state.main_token_balances.insert(
            OWNER.into(),
            MainTokenAccountBalance {
                account_id: "persisted-alias".into(),
                liquid_balance,
                vested_balance: 21 * OC,
                restricted_starter_claim_balance: 13 * OC,
                restricted_fee_grant_balance: 100_000_000,
            },
        );
    }
    state
        .main_token_treasury_balances
        .insert(LIVEOPS.into(), liveops);
    state
        .main_token_treasury_balances
        .insert(ECOSYSTEM.into(), 40 * OC);
    state.materials.insert("ore".into(), 5);
    state
}

fn read(state: &WorldState) -> ClaimMonetaryRead<'_> {
    ClaimMonetaryRead {
        account: state.main_token_balances.get(OWNER),
        supply: &state.main_token_supply,
        liveops: state.main_token_treasury_balances[LIVEOPS],
        ecosystem: state.main_token_treasury_balances[ECOSYSTEM],
        active_restricted_grant: false,
    }
}

fn acquired(state: &WorldState, version: u8) -> DomainEvent {
    let quote = agent_claim_quote(0, 0).unwrap();
    let read = read(state);
    let liquid = read.account.map_or(0, |row| row.liquid_balance);
    let restricted = read
        .account
        .map_or(0, |row| row.restricted_starter_claim_balance);
    let auto = quote.preview_restricted_starter_grant(liquid, restricted, read.liveops, false);
    let funding = split_agent_claim_upfront_funding(
        quote.slot_index,
        liquid,
        restricted + auto,
        quote.activation_fee_amount,
        quote.claim_bond_amount,
        quote.upkeep_per_epoch,
    )
    .unwrap();
    DomainEvent::new_agent_claimed(crate::events::AgentClaimedEventInput {
        acquisition_contract_version: version,
        claimer_agent_id: OWNER.into(),
        target_agent_id: TARGET.into(),
        owner_account_id: None,
        reputation_tier: quote.reputation_tier,
        slot_index: quote.slot_index,
        activation_fee_amount: quote.activation_fee_amount,
        activation_fee_burn_amount: quote.activation_fee_burn_amount,
        activation_fee_treasury_amount: quote.activation_fee_treasury_amount,
        claim_bond_amount: quote.claim_bond_amount,
        upfront_restricted_spent_amount: funding.upfront.restricted_amount,
        upfront_liquid_spent_amount: funding.upfront.liquid_amount,
        auto_issued_restricted_amount: auto,
        auto_issued_restricted_source_treasury_bucket_id: (auto > 0
            && funding.claim_bond.restricted_amount > 0)
            .then(|| LIVEOPS.into()),
        claim_bond_locked_restricted_amount: funding.claim_bond.restricted_amount,
        claim_bond_locked_liquid_amount: funding.claim_bond.liquid_amount,
        upkeep_per_epoch: quote.upkeep_per_epoch,
        claimed_at_epoch: 5,
        upkeep_paid_through_epoch: 5,
        release_cooldown_epochs: quote.release_cooldown_epochs,
        grace_epochs: quote.grace_epochs,
        idle_warning_epochs: quote.idle_warning_epochs,
        forced_idle_reclaim_epochs: quote.forced_idle_reclaim_epochs,
        forced_reclaim_penalty_bps: quote.forced_reclaim_penalty_bps,
    })
}

#[test]
fn both_native_acquisition_versions_install_exact_checked_token_plan() {
    for version in [0, 1] {
        for (liquid, liveops) in [(Some(1_000 * OC), 0), (None, 1_000 * OC)] {
            let state = fixture(liquid, liveops);
            let event = acquired(&state, version);
            let plan = prepare_agent_claim_monetary_replay(&event, read(&state)).unwrap();

            let mut hot = state.clone();
            PreparedAgentClaimEconomic::prepare(&state, &event, 7)
                .unwrap()
                .install_infallible(&mut hot);
            let actual = &hot.main_token_balances[OWNER];
            assert_eq!(actual.account_id, plan.account_id);
            assert_eq!(actual.liquid_balance, plan.liquid);
            assert_eq!(actual.vested_balance, plan.vested);
            assert_eq!(actual.restricted_starter_claim_balance, plan.restricted);
            assert_eq!(actual.restricted_fee_grant_balance, plan.fee_grant);
            assert_eq!(hot.main_token_supply, plan.supply);
            assert_eq!(
                hot.main_token_treasury_balances[LIVEOPS],
                plan.liveops_after.unwrap_or(liveops)
            );
            assert_eq!(
                hot.main_token_treasury_balances[ECOSYSTEM],
                plan.ecosystem_after
            );
            assert_eq!(hot.main_token_supply.total_burned, 59 * OC);
            assert_eq!(hot.main_token_treasury_balances[ECOSYSTEM], 115 * OC);
            assert_eq!(hot.agents[OWNER].last_active, 7);
            assert_eq!(hot.material_ledgers[&MaterialLedgerId::World]["ore"], 5);
            assert_eq!(hot.agent_claim_last_processed_epoch, 5);
            assert_eq!(
                hot.agent_claim_acquisition_sequences.get(TARGET),
                (version == 1).then_some(&1)
            );
            if liquid.is_some() {
                assert_eq!(actual.account_id, "persisted-alias");
                assert_eq!(actual.vested_balance, 21 * OC);
                assert_eq!(actual.liquid_balance, 688 * OC);
                assert_eq!(plan.liveops_after, None);
            } else {
                assert_eq!(actual.account_id, OWNER);
                assert_eq!(plan.liveops_after, Some(675 * OC));
                assert_eq!(hot.main_token_supply.circulating_supply, 0);
            }
            assert!(state.agent_claims.is_empty());
            assert!(hot.restricted_starter_claim_grants.is_empty());
        }
    }
}

fn assert_rejected(state: &WorldState, event: &DomainEvent, reason: &str) {
    let before = serde_json::to_vec(state).unwrap();
    let paid = prepare_agent_claim_monetary_replay(event, read(state)).unwrap_err();
    assert_eq!(paid.to_string(), reason);
    let hot = PreparedAgentClaimEconomic::prepare(state, event, 7).unwrap_err();
    assert!(
        matches!(hot, WorldError::ResourceBalanceInvalid { reason: actual } if actual == reason)
    );
    assert_eq!(serde_json::to_vec(state).unwrap(), before);
}

#[test]
fn exact_native_provenance_and_monetary_overflow_order_remains_unchanged() {
    let mut state = fixture(Some(1_000 * OC), 0);
    let event = acquired(&state, 1);
    state.main_token_supply.circulating_supply = 0;
    state.main_token_supply.total_burned = u128::MAX;
    state
        .main_token_treasury_balances
        .insert(ECOSYSTEM.into(), u128::MAX);
    assert_rejected(
        &state,
        &event,
        "main token circulating supply insufficient: circulating=0 amount=325000000000",
    );
    state.main_token_supply.circulating_supply = 1_000 * OC;
    assert_rejected(
        &state,
        &event,
        &format!(
            "main token total_burned overflow: current={} burn=50000000000",
            u128::MAX
        ),
    );
    state.main_token_supply.total_burned = 9 * OC;
    assert_rejected(
        &state,
        &event,
        &format!("main token treasury overflow: bucket={ECOSYSTEM} amount=75000000000"),
    );

    let mut state = fixture(None, 1_000 * OC);
    let mut event = acquired(&state, 1);
    let DomainEvent::AgentClaimed {
        auto_issued_restricted_amount,
        ..
    } = &mut event
    else {
        unreachable!();
    };
    *auto_issued_restricted_amount = 0;
    state.main_token_supply.circulating_supply = u128::MAX;
    let source = Some(LIVEOPS);
    assert_rejected(
        &state,
        &event,
        &format!(
            "agent claim auto funding mismatch: target={TARGET} expected_amount=325000000000 actual_amount=0 expected_bucket={source:?} actual_bucket={source:?}"
        ),
    );
    let event = acquired(&state, 1);
    assert_rejected(
        &state,
        &event,
        &format!(
            "main token circulating supply overflow: current={} amount=325000000000",
            u128::MAX
        ),
    );
}
