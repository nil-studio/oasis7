//! Protocol-internal endogenous monetary hooks (epoch issuance & fee settlement)
//! and deterministic public-chain transfer guards (`chain_id` & block-time expiry).
use super::*;
use oasis7_world_state::main_token::{
    validate_main_token_chain_id_binding, validate_main_token_deterministic_expiry,
};

impl MonetaryEvaluator<'_, '_> {
    pub(super) fn validate_transfer_public_chain_guards(
        &self,
        chain_id: Option<&str>,
        valid_until_unix_ms: Option<i64>,
    ) -> Result<(), String> {
        if !self.read.enforce_public_chain_guards {
            return Ok(());
        }
        validate_main_token_chain_id_binding(self.read.expected_chain_id, chain_id)?;
        validate_main_token_deterministic_expiry(
            self.read.committed_at_unix_ms,
            valid_until_unix_ms,
        )?;
        Ok(())
    }
}

pub(crate) fn default_endogenous_stake_ratio_bps(read: &MonetaryRead<'_>, epoch_index: u64) -> u32 {
    read.config(epoch_index)
        .inflation_policy
        .target_stake_ratio_bps
        .min(MAIN_TOKEN_BPS_DENOMINATOR)
}

pub(crate) fn evaluate_endogenous_epoch_issuance(
    read: MonetaryRead<'_>,
    epoch_index: u64,
    actual_stake_ratio_bps: u32,
) -> Result<Option<(DomainEvent, MonetaryDelta)>, String> {
    if !read.has_genesis() || read.issued(epoch_index) {
        return Ok(None);
    }
    if epoch_index > read.now {
        return Err(format!(
            "endogenous epoch issuance cannot target future epoch: target={epoch_index} now={}",
            read.now
        ));
    }
    let mut evaluator = MonetaryEvaluator {
        proposal: None,
        read,
        delta: None,
    };
    let effective_config = evaluator.resolve_main_token_effective_config_for_epoch(epoch_index);
    if let Some(max_supply) = effective_config.max_supply
        && evaluator.read.supply.total_supply > super::into_u128(max_supply)
    {
        return Ok(None);
    }
    let inflation_rate_bps = evaluator
        .resolve_main_token_effective_rate_bps(effective_config, actual_stake_ratio_bps)?;
    let issued_amount =
        evaluator.resolve_main_token_epoch_issued_amount(effective_config, inflation_rate_bps)?;
    let (
        staking_reward_amount,
        node_service_reward_amount,
        ecosystem_pool_amount,
        security_reserve_amount,
    ) = evaluator.resolve_main_token_epoch_split_amounts(effective_config, issued_amount)?;

    let event = DomainEvent::MainTokenEpochIssued {
        epoch_index,
        inflation_rate_bps,
        issued_amount,
        staking_reward_amount,
        node_service_reward_amount,
        ecosystem_pool_amount,
        security_reserve_amount,
    };
    evaluator
        .validate(&event)
        .map_err(|err| format!("endogenous epoch issuance rejected: {err:?}"))?;
    let delta = evaluator
        .delta
        .ok_or_else(|| "endogenous epoch issuance produced no monetary delta".to_string())?;
    Ok(Some((event, delta)))
}

pub(crate) fn evaluate_endogenous_fee_settlement(
    read: MonetaryRead<'_>,
    fee_kind: MainTokenFeeKind,
    amount: u128,
) -> Result<(DomainEvent, MonetaryDelta), String> {
    if !read.has_genesis() {
        return Err("main token genesis is not initialized".to_string());
    }
    if amount == 0 {
        return Err("main token fee amount must be > 0".to_string());
    }
    let mut evaluator = MonetaryEvaluator {
        proposal: None,
        read,
        delta: None,
    };
    let effective_config =
        evaluator.resolve_main_token_effective_config_for_epoch(evaluator.read.now);
    let burn_bps = evaluator.resolve_main_token_fee_burn_bps(effective_config, fee_kind);
    if burn_bps > MAIN_TOKEN_BPS_DENOMINATOR {
        return Err(format!(
            "main token burn bps must be <= 10000, got {burn_bps}"
        ));
    }
    let burn_amount =
        amount.saturating_mul(u128::from(burn_bps)) / u128::from(MAIN_TOKEN_BPS_DENOMINATOR);
    let treasury_amount = amount.saturating_sub(burn_amount);
    let event = DomainEvent::MainTokenFeeSettled {
        fee_kind,
        amount,
        burn_amount,
        treasury_amount,
    };
    evaluator
        .validate(&event)
        .map_err(|err| format!("endogenous fee settlement rejected: {err:?}"))?;
    let delta = evaluator
        .delta
        .ok_or_else(|| "endogenous fee settlement produced no monetary delta".to_string())?;
    Ok((event, delta))
}

impl World {
    fn with_endogenous_read<T>(&self, f: impl FnOnce(MonetaryRead<'_>) -> T) -> T {
        let state = &self.state;
        let edits = MonetaryEdits::default();
        let policy_epoch = self.current_governance_epoch();
        f(MonetaryRead {
            base: oasis7_world_state::AsPublicationWorldView::as_publication_world_view(state),
            now: policy_epoch,
            policy_epoch,
            edits: &edits,
            supply: &state.main_token_supply,
            account: &|key| state.main_token_balances.get(key),
            treasury: &|key| state.main_token_treasury_balances.get(key).copied(),
            pending_ledger: false,
            expected_chain_id: self.bound_main_token_chain_id(),
            committed_at_unix_ms: self.committed_tick_unix_ms(),
            enforce_public_chain_guards: false,
        })
    }

    pub(crate) fn process_main_token_epoch_issuance(
        &mut self,
    ) -> Result<Vec<WorldEvent>, WorldError> {
        let epoch = self.current_governance_epoch();
        if epoch == 0 || self.state.main_token_genesis_buckets.is_empty() {
            return Ok(Vec::new());
        }
        let ratio = self.with_endogenous_read(|r| default_endogenous_stake_ratio_bps(&r, epoch));
        Ok(self
            .apply_endogenous_main_token_epoch_issuance(epoch, ratio)?
            .into_iter()
            .collect())
    }

    pub fn apply_endogenous_main_token_epoch_issuance(
        &mut self,
        epoch_index: u64,
        actual_stake_ratio_bps: u32,
    ) -> Result<Option<WorldEvent>, WorldError> {
        let Some((event, _)) = self
            .with_endogenous_read(|r| {
                evaluate_endogenous_epoch_issuance(r, epoch_index, actual_stake_ratio_bps)
            })
            .map_err(|reason| WorldError::ResourceBalanceInvalid {
                reason: format!("endogenous main token epoch issuance failed: {reason}"),
            })?
        else {
            return Ok(None);
        };
        let body = WorldEventBody::Domain(event);
        self.preflight_domain_event(&body)?;
        self.append_event(body, None)?;
        Ok(self.journal.events.last().cloned())
    }

    pub fn apply_endogenous_main_token_fee_settlement(
        &mut self,
        fee_kind: MainTokenFeeKind,
        amount: u128,
    ) -> Result<WorldEvent, WorldError> {
        let (event, _) = self
            .with_endogenous_read(|r| evaluate_endogenous_fee_settlement(r, fee_kind, amount))
            .map_err(|reason| WorldError::ResourceBalanceInvalid {
                reason: format!("endogenous main token fee settlement failed: {reason}"),
            })?;
        let body = WorldEventBody::Domain(event);
        self.preflight_domain_event(&body)?;
        self.append_event(body, None)?;
        Ok(self.journal.events.last().cloned().expect("fee settled"))
    }
}
