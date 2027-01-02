//! Shared protocol fee burn/treasury settlement and zero-balance ordinary account pruning.

use std::collections::BTreeMap;

use super::super::{
    MAIN_TOKEN_TREASURY_BUCKET_GAS_FEE, MainTokenAccountBalance, MainTokenFeeKind,
    MainTokenSupplyState, RestrictedStarterClaimGrantStatus, WorldError,
    is_zero_balance_ordinary_main_token_account,
};
use super::main_token_monetary_publication::MonetaryRead;

#[doc(hidden)]
pub fn settle_main_token_fee_supply_and_treasury(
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
