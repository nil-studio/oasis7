use super::{MAIN_TOKEN_BPS_DENOMINATOR, MainTokenAccountBalance};

pub const DEFAULT_HARDENED_MAIN_TOKEN_TX_BASE_FEE: u128 = 1_000_000;

pub const DEFAULT_HARDENED_MAIN_TOKEN_MIN_ACCOUNT_EXISTENTIAL_DEPOSIT: u128 = 10_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MainTokenTxFeeQuote {
    pub required_fee: u128,
    pub base_fee: u128,
    pub priority_tip: u128,
    pub burn_amount: u128,
    pub treasury_amount: u128,
}

// dark: #11202 — Fee-grant priority deduction breakdown before falling back to transferable liquid_balance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FeeGrantPriorityDeduction {
    pub from_fee_grant: u128,
    pub from_liquid: u128,
    pub next_fee_grant_balance: u128,
    pub next_liquid_balance: u128,
}

// dark: #11202 — Deduct protocol transaction fee from restricted_fee_grant_balance first, then liquid_balance.
pub fn deduct_fee_from_grant_then_liquid(
    fee_grant_balance: u128,
    liquid_balance: u128,
    required_fee: u128,
) -> Result<FeeGrantPriorityDeduction, String> {
    let from_fee_grant = fee_grant_balance.min(required_fee);
    let from_liquid = required_fee.saturating_sub(from_fee_grant);
    if liquid_balance < from_liquid {
        return Err(format!(
            "insufficient fee balance (restricted_fee_grant_balance + liquid_balance): required_fee={required_fee} restricted_fee_grant_balance={fee_grant_balance} liquid_balance={liquid_balance}"
        ));
    }
    Ok(FeeGrantPriorityDeduction {
        from_fee_grant,
        from_liquid,
        next_fee_grant_balance: fee_grant_balance.saturating_sub(from_fee_grant),
        next_liquid_balance: liquid_balance.saturating_sub(from_liquid),
    })
}

pub fn compute_main_token_base_fee_burn_amount(
    base_fee: u128,
    gas_base_fee_burn_bps: u32,
) -> Result<u128, String> {
    if gas_base_fee_burn_bps > MAIN_TOKEN_BPS_DENOMINATOR {
        return Err(format!(
            "main token gas_base_fee_burn_bps must be <= {MAIN_TOKEN_BPS_DENOMINATOR}, got {gas_base_fee_burn_bps}"
        ));
    }
    let denom = u128::from(MAIN_TOKEN_BPS_DENOMINATOR);
    let bps = u128::from(gas_base_fee_burn_bps);
    Ok((base_fee / denom) * bps + ((base_fee % denom) * bps) / denom)
}

pub fn quote_main_token_tx_fee(
    base_fee: u128,
    priority_tip: Option<u128>,
    max_fee: Option<u128>,
    gas_base_fee_burn_bps: u32,
) -> Result<MainTokenTxFeeQuote, String> {
    let tip = priority_tip.unwrap_or(0);
    let required_fee = base_fee.checked_add(tip).ok_or_else(|| {
        format!("main token transaction fee overflow: base_fee={base_fee} priority_tip={tip}")
    })?;
    if required_fee > 0 {
        let Some(limit) = max_fee else {
            return Err(format!(
                "main token max_fee is required when protocol fee is non-zero: required_fee={required_fee} base_fee={base_fee} priority_tip={tip}"
            ));
        };
        if limit < required_fee {
            return Err(format!(
                "main token max_fee below required_fee: max_fee={limit} required_fee={required_fee} base_fee={base_fee} priority_tip={tip}"
            ));
        }
    } else if max_fee == Some(0) {
        return Err("main token max_fee must be > 0 when specified".to_string());
    }
    let burn_amount = compute_main_token_base_fee_burn_amount(base_fee, gas_base_fee_burn_bps)?;
    let treasury_amount = required_fee.saturating_sub(burn_amount);
    Ok(MainTokenTxFeeQuote {
        required_fee,
        base_fee,
        priority_tip: tip,
        burn_amount,
        treasury_amount,
    })
}

pub fn main_token_account_total_balance(account: &MainTokenAccountBalance) -> Option<u128> {
    account
        .liquid_balance
        .checked_add(account.vested_balance)?
        .checked_add(account.restricted_starter_claim_balance)?
        .checked_add(account.restricted_fee_grant_balance)
}

pub fn validate_main_token_recipient_existential_deposit(
    to_account_id: &str,
    existing_account: Option<&MainTokenAccountBalance>,
    resulting_total_balance: u128,
    min_existential_deposit: u128,
) -> Result<(), String> {
    if min_existential_deposit == 0 || to_account_id.trim().starts_with("__m4_escrow_beacon_oc__:")
    {
        return Ok(());
    }
    let already_active = existing_account
        .and_then(main_token_account_total_balance)
        .is_some_and(|existing_total| existing_total > 0);
    if !already_active && resulting_total_balance < min_existential_deposit {
        return Err(format!(
            "main token new account deposit below min_account_existential_deposit: to_account_id={} resulting_balance={resulting_total_balance} min_existential_deposit={min_existential_deposit}",
            to_account_id.trim()
        ));
    }
    Ok(())
}

pub fn is_zero_balance_ordinary_main_token_account(account: &MainTokenAccountBalance) -> bool {
    super::main_token_account::parse_canonical_main_token_user_account_pubkey(&account.account_id)
        .is_ok()
        && account.liquid_balance == 0
        && account.vested_balance == 0
        && account.restricted_starter_claim_balance == 0
        && account.restricted_fee_grant_balance == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    const USER_PK_ACCT: &str =
        "oc:pk:1111111111111111111111111111111111111111111111111111111111111111";

    #[test]
    fn quote_main_token_tx_fee_splits_base_burn_and_tip_treasury_with_exact_conservation() {
        let quote = quote_main_token_tx_fee(
            DEFAULT_HARDENED_MAIN_TOKEN_TX_BASE_FEE,
            Some(250_000),
            Some(2_000_000),
            3_000,
        )
        .expect("valid fee quote");
        assert_eq!(quote.required_fee, 1_250_000);
        assert_eq!(quote.base_fee, 1_000_000);
        assert_eq!(quote.priority_tip, 250_000);
        assert_eq!(quote.burn_amount, 300_000);
        assert_eq!(quote.treasury_amount, 950_000);
        assert_eq!(
            quote.burn_amount + quote.treasury_amount,
            quote.required_fee
        );

        let missing_max = quote_main_token_tx_fee(1_000_000, None, None, 3_000).unwrap_err();
        assert!(missing_max.contains("max_fee is required"), "{missing_max}");

        let low_max =
            quote_main_token_tx_fee(1_000_000, Some(500_000), Some(1_499_999), 3_000).unwrap_err();
        assert!(low_max.contains("below required_fee"), "{low_max}");

        let zero_fee = quote_main_token_tx_fee(0, None, None, 3_000).expect("zero protocol fee");
        assert_eq!(zero_fee.required_fee, 0);
        assert_eq!(zero_fee.burn_amount, 0);
        assert_eq!(zero_fee.treasury_amount, 0);

        let zero_max_err = quote_main_token_tx_fee(0, None, Some(0), 3_000).unwrap_err();
        assert!(zero_max_err.contains("must be > 0"), "{zero_max_err}");

        let large_base = u128::MAX - 10_000;
        let large_quote = quote_main_token_tx_fee(large_base, Some(5_000), Some(u128::MAX), 5_000)
            .expect("u128 high-bound fee quote must not overflow");
        assert_eq!(
            large_quote.burn_amount + large_quote.treasury_amount,
            large_quote.required_fee
        );
    }

    #[test]
    fn deduct_fee_from_grant_then_liquid_prioritizes_fee_grant_before_liquid() {
        let grant_only = deduct_fee_from_grant_then_liquid(100_000_000, 0, 1_000_000).unwrap();
        assert_eq!(
            grant_only,
            FeeGrantPriorityDeduction {
                from_fee_grant: 1_000_000,
                from_liquid: 0,
                next_fee_grant_balance: 99_000_000,
                next_liquid_balance: 0,
            }
        );

        let hybrid = deduct_fee_from_grant_then_liquid(400_000, 2_000_000, 1_000_000).unwrap();
        assert_eq!(
            hybrid,
            FeeGrantPriorityDeduction {
                from_fee_grant: 400_000,
                from_liquid: 600_000,
                next_fee_grant_balance: 0,
                next_liquid_balance: 1_400_000,
            }
        );

        let err = deduct_fee_from_grant_then_liquid(400_000, 599_999, 1_000_000).unwrap_err();
        assert!(err.contains("insufficient fee balance"), "{err}");
    }

    #[test]
    fn existential_deposit_and_ordinary_account_pruning_predicates_enforce_dust_bounds() {
        let dust_err = validate_main_token_recipient_existential_deposit(
            USER_PK_ACCT,
            None,
            1,
            DEFAULT_HARDENED_MAIN_TOKEN_MIN_ACCOUNT_EXISTENTIAL_DEPOSIT,
        )
        .unwrap_err();
        assert!(
            dust_err.contains("below min_account_existential_deposit"),
            "{dust_err}"
        );

        assert!(
            validate_main_token_recipient_existential_deposit(
                USER_PK_ACCT,
                None,
                DEFAULT_HARDENED_MAIN_TOKEN_MIN_ACCOUNT_EXISTENTIAL_DEPOSIT,
                DEFAULT_HARDENED_MAIN_TOKEN_MIN_ACCOUNT_EXISTENTIAL_DEPOSIT,
            )
            .is_ok()
        );

        let existing = MainTokenAccountBalance {
            account_id: USER_PK_ACCT.to_string(),
            liquid_balance: DEFAULT_HARDENED_MAIN_TOKEN_MIN_ACCOUNT_EXISTENTIAL_DEPOSIT,
            vested_balance: 0,
            restricted_starter_claim_balance: 0,
            restricted_fee_grant_balance: 0,
        };
        assert!(
            validate_main_token_recipient_existential_deposit(
                USER_PK_ACCT,
                Some(&existing),
                DEFAULT_HARDENED_MAIN_TOKEN_MIN_ACCOUNT_EXISTENTIAL_DEPOSIT + 1,
                DEFAULT_HARDENED_MAIN_TOKEN_MIN_ACCOUNT_EXISTENTIAL_DEPOSIT,
            )
            .is_ok()
        );

        let drained_user = MainTokenAccountBalance {
            account_id: USER_PK_ACCT.to_string(),
            liquid_balance: 0,
            vested_balance: 0,
            restricted_starter_claim_balance: 0,
            restricted_fee_grant_balance: 0,
        };
        assert!(is_zero_balance_ordinary_main_token_account(&drained_user));

        let fee_grant_only_user = MainTokenAccountBalance {
            account_id: USER_PK_ACCT.to_string(),
            liquid_balance: 0,
            vested_balance: 0,
            restricted_starter_claim_balance: 0,
            restricted_fee_grant_balance: 100_000_000,
        };
        assert_eq!(
            main_token_account_total_balance(&fee_grant_only_user),
            Some(100_000_000)
        );
        assert!(!is_zero_balance_ordinary_main_token_account(
            &fee_grant_only_user
        ));
        assert!(
            validate_main_token_recipient_existential_deposit(
                USER_PK_ACCT,
                Some(&drained_user),
                1,
                DEFAULT_HARDENED_MAIN_TOKEN_MIN_ACCOUNT_EXISTENTIAL_DEPOSIT,
            )
            .is_err()
        );

        let system_zero = MainTokenAccountBalance {
            account_id: "protocol:fee-collector".to_string(),
            liquid_balance: 0,
            vested_balance: 0,
            restricted_starter_claim_balance: 0,
            restricted_fee_grant_balance: 0,
        };
        assert!(!is_zero_balance_ordinary_main_token_account(&system_zero));
    }
}
