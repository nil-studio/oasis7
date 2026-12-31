//! Shared protocol fee burn/treasury settlement and zero-balance ordinary account pruning.

use std::collections::BTreeMap;

use super::super::{
    MAIN_TOKEN_TREASURY_BUCKET_GAS_FEE, MainTokenAccountBalance, MainTokenFeeKind,
    MainTokenSupplyState, RestrictedStarterClaimGrantStatus, WorldError,
    is_zero_balance_ordinary_main_token_account,
};
use super::main_token_monetary_publication::MonetaryRead;

pub(super) fn settle_main_token_fee_supply_and_treasury(
    read: &MonetaryRead<'_>,
    treasury_balances: &mut BTreeMap<String, u128>,
    kind: MainTokenFeeKind,
    amount: u128,
    burn: u128,
    treasury: u128,
    require_nonzero: bool,
) -> Result<Option<MainTokenSupplyState>, WorldError> {
    if amount == 0 {
        if require_nonzero {
            return Err(invalid("main token fee amount must be > 0"));
        }
        if burn != 0 || treasury != 0 {
            return Err(invalid(format!(
                "main token zero fee cannot carry non-zero split: burn={burn} treasury={treasury}"
            )));
        }
        return Ok(None);
    }
    let sum = burn.checked_add(treasury).ok_or_else(|| {
        invalid(format!(
            "main token fee settled overflow: amount={amount} burn={burn} treasury={treasury}"
        ))
    })?;
    if sum != amount {
        return Err(invalid(format!(
            "main token fee settled mismatch: amount={amount} burn={burn} treasury={treasury}"
        )));
    }
    let mut supply = read.supply.clone();
    if supply.circulating_supply < amount {
        return Err(invalid(format!(
            "main token circulating supply insufficient for fee settlement: circulating={} amount={amount}",
            supply.circulating_supply
        )));
    }
    if supply.total_supply < burn {
        return Err(invalid(format!(
            "main token total_supply insufficient for burn: total={} burn={burn}",
            supply.total_supply
        )));
    }
    supply.circulating_supply -= amount;
    supply.total_supply -= burn;
    supply.total_burned = supply.total_burned.checked_add(burn).ok_or_else(|| {
        invalid(format!(
            "main token total_burned overflow: current={} burn={burn}",
            supply.total_burned
        ))
    })?;

    let bucket =
        super::super::state::apply_domain_event_main_token::helpers::main_token_fee_treasury_bucket(
            kind,
        );
    if !treasury_balances.contains_key(bucket)
        && let Some(prior) = (read.treasury)(bucket)
    {
        treasury_balances.insert(bucket.into(), prior);
    }
    super::super::state::apply_domain_event_main_token::helpers::add_main_token_treasury_balance(
        treasury_balances,
        bucket,
        treasury,
    )?;
    if supply.circulating_supply > supply.total_supply {
        return Err(invalid(format!(
            "main token circulating exceeds total supply after fee settlement: circulating={} total={}",
            supply.circulating_supply, supply.total_supply
        )));
    }
    Ok(Some(supply))
}

// dark: #11200
pub fn apply_embedded_tx_gas_fee_to_supply_and_treasury(
    read: &MonetaryRead<'_>,
    base_supply: Option<MainTokenSupplyState>,
    treasury_balances: &mut BTreeMap<String, u128>,
    fee_paid: u128,
    fee_burned: u128,
    fee_treasury: u128,
) -> Result<Option<MainTokenSupplyState>, WorldError> {
    if fee_paid == 0 && fee_burned == 0 && fee_treasury == 0 {
        return Ok(base_supply);
    }
    if fee_paid == 0 {
        return Err(invalid(format!(
            "main token embedded tx fee mismatch: fee_paid=0 fee_burned={fee_burned} fee_treasury={fee_treasury}"
        )));
    }
    let sum = fee_burned.checked_add(fee_treasury).ok_or_else(|| {
        invalid(format!(
            "main token embedded tx fee overflow: fee_paid={fee_paid} fee_burned={fee_burned} fee_treasury={fee_treasury}"
        ))
    })?;
    if sum != fee_paid {
        return Err(invalid(format!(
            "main token embedded tx fee mismatch: fee_paid={fee_paid} fee_burned={fee_burned} fee_treasury={fee_treasury}"
        )));
    }
    let mut supply = base_supply.unwrap_or_else(|| read.supply.clone());
    if supply.circulating_supply < fee_paid {
        return Err(invalid(format!(
            "main token circulating supply insufficient for tx fee: circulating={} fee_paid={fee_paid}",
            supply.circulating_supply
        )));
    }
    if supply.total_supply < fee_burned {
        return Err(invalid(format!(
            "main token total_supply insufficient for tx fee burn: total={} fee_burned={fee_burned}",
            supply.total_supply
        )));
    }
    supply.circulating_supply -= fee_paid;
    supply.total_supply -= fee_burned;
    supply.total_burned = supply.total_burned.checked_add(fee_burned).ok_or_else(|| {
        invalid(format!(
            "main token total_burned overflow: current={} fee_burned={fee_burned}",
            supply.total_burned
        ))
    })?;
    let bucket = MAIN_TOKEN_TREASURY_BUCKET_GAS_FEE;
    if !treasury_balances.contains_key(bucket)
        && let Some(prior) = (read.treasury)(bucket)
    {
        treasury_balances.insert(bucket.to_string(), prior);
    }
    if fee_treasury > 0 || treasury_balances.contains_key(bucket) {
        super::super::state::apply_domain_event_main_token::helpers::add_main_token_treasury_balance(
            treasury_balances,
            bucket,
            fee_treasury,
        )?;
    }
    if supply.circulating_supply > supply.total_supply {
        return Err(invalid(format!(
            "main token circulating exceeds total supply after tx fee: circulating={} total={}",
            supply.circulating_supply, supply.total_supply
        )));
    }
    Ok(Some(supply))
}

// dark: #11200
pub fn should_prune_zero_balance_ordinary_account(
    read: &MonetaryRead<'_>,
    account: &MainTokenAccountBalance,
    enable_pruning: bool,
) -> bool {
    if !enable_pruning || !is_zero_balance_ordinary_main_token_account(account) {
        return false;
    }
    let id = account.account_id.as_str();
    let has_active_grant = read
        .base
        .restricted_starter_claim_grants
        .get(id)
        .is_some_and(|grant| grant.status == RestrictedStarterClaimGrantStatus::Issued);
    if has_active_grant {
        return false;
    }
    let has_active_claim = read.base.agent_claims.values().any(|claim| {
        claim
            .owner_account_id
            .as_deref()
            .unwrap_or(claim.claim_owner_id.as_str())
            == id
    });
    if has_active_claim {
        return false;
    }
    let has_genesis_bucket = read
        .edits
        .buckets
        .values()
        .chain(read.base.main_token_genesis_buckets.values())
        .any(|bucket| bucket.recipient == id && bucket.claimed_amount < bucket.allocated_amount);
    !has_genesis_bucket
}

// dark: #11200
pub fn resolve_embedded_tx_fee_triplet(
    fee_paid: Option<u128>,
    fee_burned: Option<u128>,
    fee_treasury: Option<u128>,
) -> Result<(u128, u128, u128), WorldError> {
    match (fee_paid, fee_burned, fee_treasury) {
        (None, None, None) => Ok((0, 0, 0)),
        (Some(paid), Some(burned), Some(treasury)) => {
            let sum = burned.checked_add(treasury).ok_or_else(|| {
                invalid(format!(
                    "main token embedded tx fee overflow: fee_paid={paid} fee_burned={burned} fee_treasury={treasury}"
                ))
            })?;
            if sum != paid {
                return Err(invalid(format!(
                    "main token embedded tx fee mismatch: fee_paid={paid} fee_burned={burned} fee_treasury={treasury}"
                )));
            }
            Ok((paid, burned, treasury))
        }
        _ => Err(invalid(
            "main token embedded tx fee fields must be all present or all absent",
        )),
    }
}

// dark: #11200
pub fn validate_monetary_recipient_existential_deposit(
    read: &MonetaryRead<'_>,
    to: &str,
    target_before: Option<&MainTokenAccountBalance>,
    target_after: &MainTokenAccountBalance,
) -> Result<(), WorldError> {
    let min_ed = read
        .config(read.policy_epoch)
        .effective_min_account_existential_deposit();
    let total = oasis7_world_state_records::main_token_account_total_balance(target_after)
        .ok_or_else(|| {
            invalid(format!(
                "main token account total balance overflow: to_account_id={to}"
            ))
        })?;
    oasis7_world_state_records::validate_main_token_recipient_existential_deposit(
        to,
        target_before,
        total,
        min_ed,
    )
    .map_err(invalid)
}

// dark: #11200
pub fn finalize_monetary_debited_account(
    read: &MonetaryRead<'_>,
    balances: &mut BTreeMap<String, MainTokenAccountBalance>,
    pruned_account: &mut Option<String>,
    account: MainTokenAccountBalance,
) {
    let enable_pruning = read
        .config(read.policy_epoch)
        .effective_min_account_existential_deposit()
        > 0;
    if should_prune_zero_balance_ordinary_account(read, &account, enable_pruning) {
        if (read.account)(&account.account_id).is_some() {
            *pruned_account = Some(account.account_id);
        }
    } else {
        balances.insert(account.account_id.clone(), account);
    }
}

fn invalid(reason: impl Into<String>) -> WorldError {
    WorldError::ResourceBalanceInvalid {
        reason: reason.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::main_token_monetary_publication::MonetaryEdits;
    use crate::{AgentClaimState, RestrictedStarterClaimGrantState, WorldState};

    const SENDER: &str = "oc:pk:1111111111111111111111111111111111111111111111111111111111111111";

    #[test]
    fn embedded_tx_fee_conserves_supply_and_routes_treasury_remainder() {
        let mut state = WorldState {
            main_token_supply: MainTokenSupplyState {
                total_supply: 1_000_000_000,
                circulating_supply: 500_000_000,
                total_issued: 0,
                total_burned: 0,
            },
            ..WorldState::default()
        };
        state
            .main_token_treasury_balances
            .insert(MAIN_TOKEN_TREASURY_BUCKET_GAS_FEE.to_string(), 50_000);
        let edits = MonetaryEdits::default();
        let read = MonetaryRead {
            base: &state,
            now: 0,
            policy_epoch: 0,
            edits: &edits,
            supply: &state.main_token_supply,
            account: &|k| state.main_token_balances.get(k),
            treasury: &|k| state.main_token_treasury_balances.get(k).copied(),
            pending_ledger: false,
            expected_chain_id: None,
            committed_at_unix_ms: None,
            enforce_public_chain_guards: true,
        };
        let mut treasury = BTreeMap::new();
        let next_supply = apply_embedded_tx_gas_fee_to_supply_and_treasury(
            &read,
            None,
            &mut treasury,
            1_250_000,
            300_000,
            950_000,
        )
        .expect("fee split applies")
        .expect("updated supply");
        assert_eq!(next_supply.total_supply, 1_000_000_000 - 300_000);
        assert_eq!(next_supply.circulating_supply, 500_000_000 - 1_250_000);
        assert_eq!(next_supply.total_burned, 300_000);
        assert_eq!(treasury[MAIN_TOKEN_TREASURY_BUCKET_GAS_FEE], 1_000_000);
    }

    #[test]
    fn zero_balance_ordinary_account_pruning_respects_active_claims_and_grants() {
        let mut state = WorldState::default();
        let drained = MainTokenAccountBalance {
            account_id: SENDER.to_string(),
            liquid_balance: 0,
            vested_balance: 0,
            restricted_starter_claim_balance: 0,
        };
        let edits = MonetaryEdits::default();
        let check = |s: &WorldState, enabled: bool| {
            let read = MonetaryRead {
                base: s,
                now: 0,
                policy_epoch: 0,
                edits: &edits,
                supply: &s.main_token_supply,
                account: &|k| s.main_token_balances.get(k),
                treasury: &|k| s.main_token_treasury_balances.get(k).copied(),
                pending_ledger: false,
                expected_chain_id: None,
                committed_at_unix_ms: None,
                enforce_public_chain_guards: true,
            };
            should_prune_zero_balance_ordinary_account(&read, &drained, enabled)
        };
        assert!(!check(&state, false));
        assert!(check(&state, true));

        state.agent_claims.insert(
            "agent-1".to_string(),
            serde_json::from_value::<AgentClaimState>(serde_json::json!({
                "target_agent_id": "agent-1",
                "claim_owner_id": "claimer-1",
                "owner_account_id": SENDER,
                "claimed_at": 0,
                "upkeep_paid_through_epoch": 0
            }))
            .expect("valid test claim state"),
        );
        assert!(!check(&state, true));
        state.agent_claims.clear();

        state.restricted_starter_claim_grants.insert(
            SENDER.to_string(),
            RestrictedStarterClaimGrantState {
                beneficiary_account_id: SENDER.to_string(),
                status: RestrictedStarterClaimGrantStatus::Issued,
                ..RestrictedStarterClaimGrantState::default()
            },
        );
        assert!(!check(&state, true));
    }

    #[test]
    fn standalone_fee_settled_preserves_zero_treasury_bucket_entry_parity() {
        let state = WorldState {
            main_token_supply: MainTokenSupplyState {
                total_supply: 1_000_000,
                circulating_supply: 1_000_000,
                total_issued: 0,
                total_burned: 0,
            },
            ..WorldState::default()
        };
        let edits = MonetaryEdits::default();
        let read = MonetaryRead {
            base: &state,
            now: 0,
            policy_epoch: 0,
            edits: &edits,
            supply: &state.main_token_supply,
            account: &|k| state.main_token_balances.get(k),
            treasury: &|k| state.main_token_treasury_balances.get(k).copied(),
            pending_ledger: false,
            expected_chain_id: None,
            committed_at_unix_ms: None,
            enforce_public_chain_guards: false,
        };
        let mut treasury = BTreeMap::new();
        settle_main_token_fee_supply_and_treasury(
            &read,
            &mut treasury,
            MainTokenFeeKind::GasBaseFee,
            500,
            500,
            0,
            true,
        )
        .expect("100% burn standalone fee settles");
        assert_eq!(treasury.get(MAIN_TOKEN_TREASURY_BUCKET_GAS_FEE), Some(&0));
    }
}
