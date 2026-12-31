//! Feed latest paid starter Claim and token rows into native canonical state.
use super::super::claims::root::{Edit, pay_projection, sort_projection};
use super::*;
use crate::world::claim_acquisition_admission::LIVEOPS;
use oasis7_world_state::state::TickClaimTokenFields;

pub(in super::super) struct ProjectedClaimTokens<'a> {
    rewards: Option<&'a RewardRows>,
    restricted: Option<&'a TickRestrictedRows>,
    monetary: Option<&'a MonetaryEdits>,
    starter_claims: Vec<Edit<'a, StarterOcClaimState>>,
    accounts: Vec<Edit<'a, MainTokenAccountBalance>>,
    treasury: Vec<Edit<'a, u128>>,
    supply: Option<&'a MainTokenSupplyState>,
    _memory: MemoryReservation,
}

impl ProjectedClaimTokens<'_> {
    pub(in super::super) fn fields(&self) -> TickClaimTokenFields<'_> {
        TickClaimTokenFields {
            rewards: self.rewards,
            restricted: self.restricted,
            monetary: self.monetary,
            starter_claims: &self.starter_claims,
            accounts: &self.accounts,
            treasury: &self.treasury,
            supply: self.supply,
        }
    }
}

impl StarterRows<'_> {
    pub(in super::super) fn project<C: FnMut() -> bool>(
        &self,
        base: &WorldState,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<ProjectedClaimTokens<'_>>> {
        self.qualify(ctx)?;
        if !std::ptr::eq(self.base, base) {
            return Err(invalid());
        }
        let treasury_count = self
            .other_treasury
            .rows
            .len()
            .checked_add(usize::from(self.ecosystem_treasury.is_some()))
            .and_then(|count| count.checked_add(usize::from(self.liveops_treasury.is_some())))
            .ok_or_else(invalid)?;
        if self.rows.is_empty()
            && self.accounts.is_empty()
            && treasury_count == 0
            && self.supply.is_none()
            && self.monetary_fee.is_none()
            && self.restricted.is_empty()
            && self.reward_fee.is_none()
        {
            return Ok(None);
        }
        let bytes = self
            .rows
            .len()
            .checked_mul(size_of::<Edit<'_, StarterOcClaimState>>())
            .and_then(|bytes| {
                bytes.checked_add(
                    self.accounts
                        .len()
                        .checked_mul(size_of::<Edit<'_, MainTokenAccountBalance>>())?,
                )
            })
            .and_then(|bytes| {
                bytes.checked_add(treasury_count.checked_mul(size_of::<Edit<'_, u128>>())?)
            })
            .filter(|&bytes| bytes <= maximum)
            .ok_or_else(invalid)?;
        ctx.charge_work(3, bytes as u64)?;
        let memory = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
        let mut starter_claims = Vec::with_capacity(self.rows.len());
        let mut accounts = Vec::with_capacity(self.accounts.len());
        let mut treasury = Vec::with_capacity(treasury_count);
        if starter_claims.capacity() != self.rows.len()
            || accounts.capacity() != self.accounts.len()
            || treasury.capacity() != treasury_count
        {
            return Err(invalid());
        }
        self.append_starter_stages(&mut starter_claims, ctx)?;
        for (key, row) in &self.accounts {
            Self::check_row(row, ctx)?;
            accounts.push((key.as_str(), row.value.as_ref()));
        }
        for (key, row) in &self.other_treasury.rows {
            Self::check_row(row, ctx)?;
            treasury.push((key.as_str(), Some(&row.value)));
        }
        for (key, balance) in [
            (ECOSYSTEM, self.ecosystem_treasury.as_ref()),
            (LIVEOPS, self.liveops_treasury.as_ref()),
        ] {
            ctx.charge_work(1, 0)?;
            if let Some(balance) = balance {
                treasury.push((key, Some(balance)));
            }
        }
        if treasury.len() > 1 {
            sort_projection(&mut treasury, ctx)?;
        }
        pay_projection(&base.starter_oc_claims, &starter_claims, ctx)?;
        pay_projection(&base.main_token_balances, &accounts, ctx)?;
        pay_projection(&base.main_token_treasury_balances, &treasury, ctx)?;
        let monetary = if let Some(fee) = &self.monetary_fee {
            if !fee.uses_budget(ctx.memory_budget()) {
                return Err(invalid());
            }
            let edits = &self.monetary;
            use super::super::state_root::pay_string_map;
            pay_string_map(&base.main_token_genesis_buckets, &edits.buckets, ctx)?;
            pay_string_map(&base.main_token_transfer_nonces, &edits.transfers, ctx)?;
            pay_string_map(&base.main_token_claim_nonces, &edits.claims, ctx)?;
            pay_string_map(
                &base.main_token_treasury_distribution_records,
                &edits.distributions,
                ctx,
            )?;
            let rows = base
                .main_token_epoch_issuance_records
                .len()
                .checked_add(edits.issuance.len())
                .and_then(|n| n.checked_add(base.main_token_scheduled_policy_updates.len()))
                .and_then(|n| n.checked_add(edits.policies.len()))
                .ok_or_else(invalid)?;
            let visits = (rows as u64).saturating_mul(64 * 12);
            ctx.charge_work(visits, visits.saturating_mul(8))?;
            Some(edits)
        } else {
            None
        };
        let restricted = if self.restricted.is_empty() {
            None
        } else {
            use super::super::state_root::pay_string_map;
            pay_string_map(
                &base.restricted_starter_claim_grants,
                &self.restricted.grants,
                ctx,
            )?;
            pay_string_map(
                &base.restricted_starter_claim_liveops_pool_top_up_records,
                &self.restricted.topups,
                ctx,
            )?;
            Some(&self.restricted)
        };
        let rewards = self.project_rewards(ctx)?;
        Ok(Some(ProjectedClaimTokens {
            rewards,
            restricted,
            monetary,
            starter_claims,
            accounts,
            treasury,
            supply: self.supply.as_ref(),
            _memory: memory,
        }))
    }
}
