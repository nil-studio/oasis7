//! Native monetary decisions share the Hot arithmetic. Account and treasury
//! writes use the same owners as starter grants, acquisition and terminal fees.
use super::*;
use crate::world::event_processing::{
    evaluate_monetary,
    main_token_endogenous::{
        default_endogenous_stake_ratio_bps, evaluate_endogenous_epoch_issuance,
    },
};
use crate::{
    MainTokenEpochIssuanceRecord as Issuance, MainTokenGenesisAllocationBucketState as Bucket,
};
use crate::{
    MainTokenScheduledPolicyUpdate as Policy, MainTokenTreasuryDistribution as Credit,
    MainTokenTreasuryDistributionRecord as Distribution,
};
use oasis7_proto::memory_budget::requested_btree_bytes;
use oasis7_world_state::world::main_token_monetary_publication::{MonetaryDelta, MonetaryRead};
use std::mem::size_of_val;

fn tree<K, V>(n: usize) -> Result<usize> {
    requested_btree_bytes::<K, V>(n).ok_or_else(invalid)
}
fn plus(a: usize, b: usize) -> Result<usize> {
    a.checked_add(b).ok_or_else(invalid)
}
fn times(a: usize, b: usize) -> Result<usize> {
    a.checked_mul(b).ok_or_else(invalid)
}

pub(in super::super) struct PreparedTransferNonce {
    key: String,
    nonce: u64,
    fee: MemoryReservation,
}

impl PreparedTransferNonce {
    pub(in super::super) fn apply(mut self, rows: &mut StarterRows<'_>) {
        if let Some(held) = &mut rows.monetary_fee {
            held.merge(&mut self.fee)
                .expect("same pool transfer nonce reservation");
        } else {
            rows.monetary_fee = Some(self.fee);
        }
        rows.monetary.transfers.insert(self.key, self.nonce);
    }
}

/// Only the two point accounts, one retained bucket, and bounded policy
/// and treasury lookups can contribute variable data besides the action.
impl StarterRows<'_> {
    fn monetary_scratch<C: FnMut() -> bool>(
        &self,
        action: &Action,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<MemoryReservation> {
        self.qualify(ctx)?;
        if self
            .monetary_fee
            .as_ref()
            .is_some_and(|f| !f.uses_budget(ctx.memory_budget()))
        {
            return Err(invalid());
        }
        let base = self.base;
        let updates = &self.monetary;
        let mut text = 0;
        let mut n = 1;
        let mut longest = 0;
        let mut ids = [None, None];
        ctx.charge_work(128, (size_of_val(action) + size_of::<DomainEvent>()) as u64)?;
        match action {
            Action::UpdateMainTokenPolicy { next, .. } => {
                text = next.symbol.len();
                let count = plus(
                    plus(
                        base.main_token_scheduled_policy_updates.len(),
                        updates.policies.len(),
                    )?,
                    plus(
                        base.main_token_epoch_issuance_records.len(),
                        updates.issuance.len(),
                    )?,
                )? as u64;
                ctx.charge_work(
                    count.saturating_mul(2).saturating_add(4 * 64 * 12),
                    count.saturating_mul(16).saturating_add(4 * 64 * 12 * 8),
                )?;
            }
            Action::DistributeMainTokenTreasury {
                distribution_id,
                bucket_id,
                distributions,
                ..
            } => {
                text = plus(distribution_id.len(), bucket_id.len())?;
                n = distributions.len().max(1);
                for _ in 0..2 {
                    pay_lookup(
                        base.main_token_treasury_distribution_records.len(),
                        distribution_id,
                        ctx,
                    )?;
                    pay_lookup(updates.distributions.len(), distribution_id, ctx)?;
                    pay_lookup(base.main_token_treasury_balances.len(), bucket_id, ctx)?;
                    pay_lookup(self.other_treasury.rows.len(), bucket_id, ctx)?;
                }
                ctx.charge_work(2, bucket_id.len() as u64)?;
                self.accepted_terminal_treasury(bucket_id.trim(), ctx)?;
                for item in distributions {
                    ctx.charge_work(4, item.account_id.len() as u64)?;
                    let id = item.account_id.trim();
                    text = plus(text, item.account_id.len())?;
                    longest = longest.max(id.len());
                    if let Some(row) = self.account(id, ctx)? {
                        text = plus(text, row.account_id.len())?;
                    }
                    pay_lookup(base.main_token_balances.len(), id, ctx)?;
                    pay_lookup(self.accounts.len(), id, ctx)?;
                }
            }
            Action::InitializeMainTokenGenesis { allocations } => {
                n = allocations.len().max(1);
                for plan in allocations {
                    ctx.charge_work(4, 0)?;
                    text = plus(text, plus(plan.bucket_id.len(), plan.recipient.len())?)?;
                    longest = longest.max(plan.bucket_id.len()).max(plan.recipient.len());
                }
                for bound in [
                    ECOSYSTEM,
                    crate::world::claim_acquisition_admission::LIVEOPS,
                    crate::MAIN_TOKEN_TREASURY_BUCKET_STAKING_REWARD,
                    crate::MAIN_TOKEN_TREASURY_BUCKET_SECURITY_RESERVE,
                    crate::MAIN_TOKEN_TREASURY_BUCKET_NODE_SERVICE_REWARD,
                ] {
                    self.accepted_terminal_treasury(bound, ctx)?;
                    pay_lookup(base.main_token_treasury_balances.len(), bound, ctx)?;
                    pay_lookup(self.other_treasury.rows.len(), bound, ctx)?;
                }
            }
            Action::TransferMainToken {
                from_account_id: from,
                to_account_id: to,
                asset_id,
                memo,
                ..
            } => {
                text = plus(
                    plus(from.len(), to.len())?,
                    plus(
                        asset_id.as_ref().map_or(0, String::len),
                        memo.as_ref().map_or(0, String::len),
                    )?,
                )?;
                ctx.charge_work(4, text as u64)?;
                ids = [Some(from.trim()), Some(to.trim())];
                pay_lookup(updates.transfers.len(), from, ctx)?;
                pay_lookup(base.main_token_transfer_nonces.len(), from, ctx)?;
                self.accepted_terminal_treasury(crate::MAIN_TOKEN_TREASURY_BUCKET_GAS_FEE, ctx)?;
                pay_lookup(
                    base.main_token_treasury_balances.len(),
                    crate::MAIN_TOKEN_TREASURY_BUCKET_GAS_FEE,
                    ctx,
                )?;
                pay_lookup(
                    self.other_treasury.rows.len(),
                    crate::MAIN_TOKEN_TREASURY_BUCKET_GAS_FEE,
                    ctx,
                )?;
            }
            Action::FundMainTokenTreasury {
                funding_id,
                funder_account_id: funder,
                target_bucket_id: bucket,
                memo,
                ..
            } => {
                text = plus(
                    plus(funding_id.len(), funder.len())?,
                    plus(bucket.len(), memo.as_ref().map_or(0, String::len))?,
                )?;
                longest = longest
                    .max(funding_id.trim().len())
                    .max(funder.trim().len())
                    .max(bucket.trim().len());
                ctx.charge_work(4, text as u64)?;
                ids[0] = Some(funder.trim());
                pay_lookup(updates.transfers.len(), funder, ctx)?;
                pay_lookup(base.main_token_transfer_nonces.len(), funder, ctx)?;
                self.accepted_terminal_treasury(bucket.trim(), ctx)?;
                pay_lookup(base.main_token_treasury_balances.len(), bucket, ctx)?;
                pay_lookup(self.other_treasury.rows.len(), bucket, ctx)?;
                self.accepted_terminal_treasury(crate::MAIN_TOKEN_TREASURY_BUCKET_GAS_FEE, ctx)?;
                pay_lookup(
                    base.main_token_treasury_balances.len(),
                    crate::MAIN_TOKEN_TREASURY_BUCKET_GAS_FEE,
                    ctx,
                )?;
                pay_lookup(
                    self.other_treasury.rows.len(),
                    crate::MAIN_TOKEN_TREASURY_BUCKET_GAS_FEE,
                    ctx,
                )?;
            }
            Action::ClaimMainTokenVesting {
                beneficiary,
                bucket_id,
                ..
            } => {
                ids[0] = Some(beneficiary.as_str());
                text = plus(beneficiary.len(), bucket_id.len())?;
                pay_lookup(updates.claims.len(), beneficiary, ctx)?;
                pay_lookup(base.main_token_claim_nonces.len(), beneficiary, ctx)?;
                self.accepted_terminal_treasury(crate::MAIN_TOKEN_TREASURY_BUCKET_GAS_FEE, ctx)?;
                pay_lookup(
                    base.main_token_treasury_balances.len(),
                    crate::MAIN_TOKEN_TREASURY_BUCKET_GAS_FEE,
                    ctx,
                )?;
                pay_lookup(
                    self.other_treasury.rows.len(),
                    crate::MAIN_TOKEN_TREASURY_BUCKET_GAS_FEE,
                    ctx,
                )?;
                for _ in 0..3 {
                    pay_lookup(updates.buckets.len(), bucket_id, ctx)?;
                    pay_lookup(base.main_token_genesis_buckets.len(), bucket_id, ctx)?;
                }
                if let Some(bucket) = updates
                    .buckets
                    .get(bucket_id)
                    .or_else(|| base.main_token_genesis_buckets.get(bucket_id))
                {
                    text = plus(text, plus(bucket.bucket_id.len(), bucket.recipient.len())?)?;
                }
            }
            Action::ApplyMainTokenEpochIssuance { .. } | Action::SettleMainTokenFee { .. } => {
                // Numeric B-tree bounds for admission and replay, then at most four
                // treasury keys from the fixed set of issuance and fee buckets.
                ctx.charge_work(4 * 64 * 12, 4 * 64 * 12 * 8)?;
                for bound in [
                    ECOSYSTEM,
                    crate::MAIN_TOKEN_TREASURY_BUCKET_STAKING_REWARD,
                    crate::MAIN_TOKEN_TREASURY_BUCKET_SECURITY_RESERVE,
                    crate::MAIN_TOKEN_TREASURY_BUCKET_NODE_SERVICE_REWARD,
                    crate::MAIN_TOKEN_TREASURY_BUCKET_SLASH,
                    crate::MAIN_TOKEN_TREASURY_BUCKET_GAS_FEE,
                    crate::MAIN_TOKEN_TREASURY_BUCKET_MODULE_FEE,
                ] {
                    self.accepted_terminal_treasury(bound, ctx)?;
                    pay_lookup(base.main_token_treasury_balances.len(), bound, ctx)?;
                    pay_lookup(self.other_treasury.rows.len(), bound, ctx)?;
                }
            }
            _ => return Err(invalid()),
        }
        for id in ids.into_iter().flatten() {
            if let Some(row) = self.account(id, ctx)? {
                text = plus(text, row.account_id.len())?;
            }
            pay_lookup(base.main_token_balances.len(), id, ctx)?;
            pay_lookup(self.accounts.len(), id, ctx)?;
        }
        // Two sorts, a uniqueness set, recipient aggregation, and two output
        // maps. Bound key comparisons even for long common prefixes.
        let levels = (usize::BITS - n.leading_zeros()) as usize;
        let visits = times(times(n, levels)?, 128)?;
        let scans = plus(times(visits, longest)?, times(text, 32)?)?;
        let mut bytes = plus(8192, times(text, 16)?)?;
        bytes = plus(bytes, times(n, 4 * size_of::<Bucket>())?)?;
        for size in [
            tree::<&str, ()>(n)?,
            tree::<String, u64>(n)?,
            tree::<String, Bucket>(n)?,
            tree::<String, MainTokenAccountBalance>(n.max(2))?,
            tree::<String, u64>(5)?,
            tree::<String, u64>(1)?,
            tree::<u64, Issuance>(1)?,
            tree::<u64, Policy>(1)?,
            tree::<String, Distribution>(1)?,
            tree::<String, ()>(n)?,
        ] {
            bytes = plus(bytes, size)?;
        }
        if bytes > maximum {
            return Err(invalid());
        }
        ctx.charge_work(visits as u64, plus(scans, bytes)? as u64)?;
        Ok(ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Paged monetary read binds world tick clock separately from governance policy epoch."
    )]
    fn with_monetary_read<T, C: FnMut() -> bool>(
        &self,
        now: u64,
        policy_epoch: u64,
        expected_chain_id: Option<&str>,
        committed_at_unix_ms: Option<i64>,
        enforce_public_chain_guards: bool,
        ctx: &mut ControlPageContext<'_, C>,
        f: impl FnOnce(MonetaryRead<'_>) -> T,
    ) -> Result<T> {
        let state = self.base;
        let account = |key: &str| match self.accounts.get(key) {
            Some(row) => row.value.as_ref(),
            None => state.main_token_balances.get(key),
        };
        let treasury = |key: &str| {
            self.accepted_treasury(key)
                .or_else(|| self.other_treasury.rows.get(key).map(|row| row.value))
                .or_else(|| state.main_token_treasury_balances.get(key).copied())
        };
        Ok(f(MonetaryRead {
            base: oasis7_world_state::AsPublicationWorldView::as_publication_world_view(state),
            now,
            policy_epoch,
            edits: &self.monetary,
            supply: self.supply(ctx)?,
            account: &account,
            treasury: &treasury,
            pending_ledger: !self.accounts.is_empty()
                || self.ecosystem_treasury.is_some()
                || self.liveops_treasury.is_some()
                || !self.other_treasury.rows.is_empty()
                || !self.monetary.claims.is_empty()
                || !self.monetary.transfers.is_empty(),
            expected_chain_id,
            committed_at_unix_ms,
            enforce_public_chain_guards,
        }))
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Paged monetary decision threads deterministic chain scope and block clock explicitly."
    )]
    fn decide_money<C: FnMut() -> bool>(
        &self,
        selected: &ActionEnvelope,
        proposal: Option<&crate::Proposal>,
        now: u64,
        policy_epoch: u64,
        expected_chain_id: Option<&str>,
        committed_at_unix_ms: Option<i64>,
        enforce_public_chain_guards: bool,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(
        OwnedTickDomainEvent,
        Option<(MonetaryDelta, MemoryReservation)>,
    )> {
        let fee = self.monetary_scratch(&selected.action, maximum, ctx)?;
        let (event, delta) = self
            .with_monetary_read(
                now,
                policy_epoch,
                expected_chain_id,
                committed_at_unix_ms,
                enforce_public_chain_guards,
                ctx,
                |read| evaluate_monetary(read, selected.id, &selected.action, proposal),
            )?
            .ok_or_else(invalid)?;
        let event = ctx.clone_tick_domain_event_graph(&event, maximum)?;
        Ok((event, delta.map(|delta| (delta, fee))))
    }

    fn decide_endogenous_issuance<C: FnMut() -> bool>(
        &self,
        epoch: u64,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<(OwnedTickDomainEvent, MonetaryDelta, MemoryReservation)>> {
        self.qualify(ctx)?;
        if self.monetary.buckets.is_empty() && self.base.main_token_genesis_buckets.is_empty() {
            return Ok(None);
        }
        let probe = Action::ApplyMainTokenEpochIssuance {
            epoch_index: epoch,
            actual_stake_ratio_bps: 0,
        };
        let fee = self.monetary_scratch(&probe, maximum, ctx)?;
        let count = plus(
            plus(
                self.base.main_token_scheduled_policy_updates.len(),
                self.monetary.policies.len(),
            )?,
            plus(
                self.base.main_token_epoch_issuance_records.len(),
                self.monetary.issuance.len(),
            )?,
        )? as u64;
        ctx.charge_work(count.saturating_mul(2), count.saturating_mul(16))?;
        let outcome = self.with_monetary_read(epoch, epoch, None, None, false, ctx, |read| {
            let ratio = default_endogenous_stake_ratio_bps(&read, epoch);
            evaluate_endogenous_epoch_issuance(read, epoch, ratio)
        })?;
        match outcome {
            Ok(Some((event, delta))) => Ok(Some((
                ctx.clone_tick_domain_event_graph(&event, maximum)?,
                delta,
                fee,
            ))),
            Ok(None) => Ok(None),
            Err(reason) => Err(StageError::PaidWorld {
                error: WorldError::ResourceBalanceInvalid {
                    reason: format!("endogenous main token epoch issuance failed: {reason}"),
                },
                _fee: fee,
            }
            .into()),
        }
    }

    pub(super) fn install_money<C: FnMut() -> bool>(
        &mut self,
        delta: MonetaryDelta,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<()> {
        self.qualify(ctx)?;
        if let Some(supply) = delta.supply {
            self.supply = Some(supply);
        }
        if let Some(pruned) = delta.pruned_account {
            self.install_token_prune(&pruned, maximum, ctx)?;
        }
        for (key, value) in delta.accounts {
            let supply = self.supply(ctx)?.clone();
            self.prepare_token_write(
                ClaimTokenWrite {
                    key: &key,
                    account_id: &value.account_id,
                    liquid: value.liquid_balance,
                    vested: value.vested_balance,
                    restricted: value.restricted_starter_claim_balance,
                    fee_grant: value.restricted_fee_grant_balance,
                    supply,
                    ecosystem: None,
                    liveops: None,
                },
                maximum,
                ctx,
            )?
            .apply(self);
        }
        for (key, value) in delta.treasury {
            ctx.charge_work(2, key.len() as u64)?;
            if key == crate::world::claim_acquisition_admission::LIVEOPS {
                self.liveops_treasury = Some(value);
                continue;
            }
            if key == ECOSYSTEM {
                self.ecosystem_treasury = Some(value);
                continue;
            }
            let other = &mut self.other_treasury;
            let count = plus(
                other.rows.len(),
                usize::from(other.accepted(&key, ctx)?.is_none()),
            )?;
            pay_lookup(count, &key, ctx)?;
            let growth =
                MapGrowth::prepare::<String, Update<u128>, _>(count, other.nodes.as_ref(), ctx)?;
            let fee = ctx.memory_budget().reserve(0, MemoryClass::Ordinary)?;
            let mut update = Update::new(&key, Admitted::new(value, fee), ctx)?;
            growth.apply(&mut other.nodes);
            other.rows.insert(std::mem::take(&mut update.key), update);
        }
        // Retain the exact moved string children and a conservative split bound
        // for each new sparse row, releasing the temporary replay graph afterwards.
        let edits = delta.edits;
        let prior = &mut self.monetary;
        let mut bytes = 0;
        // Bucket identity strings are unchanged by vesting. A nonce rewrite
        // replaces just the integer, with no new node or key allocation.
        let mut new_buckets = 0;
        for (id, bucket) in &edits.buckets {
            pay_lookup(plus(prior.buckets.len(), edits.buckets.len())?, id, ctx)?;
            pay_lookup(prior.buckets.len(), id, ctx)?;
            if !prior.buckets.contains_key(id) {
                bytes = plus(
                    bytes,
                    plus(
                        id.len(),
                        plus(bucket.bucket_id.len(), bucket.recipient.len())?,
                    )?,
                )?;
                new_buckets += 1;
            }
        }
        bytes = plus(bytes, tree::<String, Bucket>(new_buckets)?)?;
        for (old, rows) in [
            (&prior.claims, &edits.claims),
            (&prior.transfers, &edits.transfers),
        ] {
            for key in rows.keys() {
                pay_lookup(plus(old.len(), rows.len())?, key, ctx)?;
                pay_lookup(old.len(), key, ctx)?;
                if !old.contains_key(key) {
                    bytes = plus(bytes, plus(tree::<String, u64>(1)?, key.len())?)?;
                }
            }
        }
        bytes = plus(bytes, tree::<u64, Issuance>(edits.issuance.len())?)?;
        bytes = plus(bytes, tree::<u64, Policy>(edits.policies.len())?)?;
        for row in edits.policies.values() {
            bytes = plus(bytes, row.next_config.symbol.len())?;
        }
        bytes = plus(
            bytes,
            tree::<String, Distribution>(edits.distributions.len())?,
        )?;
        for (key, row) in &edits.distributions {
            pay_lookup(
                plus(prior.distributions.len(), edits.distributions.len())?,
                key,
                ctx,
            )?;
            bytes = plus(
                bytes,
                plus(
                    key.len(),
                    plus(row.distribution_id.len(), row.bucket_id.len())?,
                )?,
            )?;
            bytes = plus(
                bytes,
                times(row.distributions.capacity(), size_of::<Credit>())?,
            )?;
            for item in &row.distributions {
                ctx.charge_work(1, 0)?;
                bytes = plus(bytes, item.account_id.len())?;
            }
        }
        if bytes > maximum {
            return Err(invalid());
        }
        ctx.charge_work(64 * 12, bytes as u64)?;
        let mut fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
        if let Some(held) = &mut self.monetary_fee {
            held.merge(&mut fee).map_err(|_| invalid())?;
        } else {
            self.monetary_fee = Some(fee);
        }
        for (key, value) in edits.policies {
            prior.policies.insert(key, value);
        }
        for (key, value) in edits.distributions {
            prior.distributions.insert(key, value);
        }
        for (key, value) in edits.buckets {
            prior.buckets.insert(key, value);
        }
        for (key, value) in edits.claims {
            prior.claims.insert(key, value);
        }
        for (key, value) in edits.transfers {
            prior.transfers.insert(key, value);
        }
        for (key, value) in edits.issuance {
            prior.issuance.insert(key, value);
        }
        Ok(())
    }
    pub(in super::super) fn transfer_nonce<C: FnMut() -> bool>(
        &self,
        key: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<u64>> {
        pay_lookup(self.monetary.transfers.len(), key, ctx)?;
        if let Some(&n) = self.monetary.transfers.get(key) {
            return Ok(Some(n));
        }
        pay_lookup(self.base.main_token_transfer_nonces.len(), key, ctx)?;
        Ok(self.base.main_token_transfer_nonces.get(key).copied())
    }

    pub(in super::super) fn prepare_transfer_nonce<C: FnMut() -> bool>(
        &self,
        key: &str,
        nonce: u64,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedTransferNonce> {
        self.qualify(ctx)?;
        if self
            .monetary_fee
            .as_ref()
            .is_some_and(|f| !f.uses_budget(ctx.memory_budget()))
        {
            return Err(invalid());
        }
        pay_lookup(self.monetary.transfers.len(), key, ctx)?;
        let bytes = if self.monetary.transfers.contains_key(key) {
            0
        } else {
            plus(tree::<String, u64>(1)?, key.len())?
        };
        if bytes > maximum {
            return Err(invalid());
        }
        ctx.charge_work(4, bytes as u64)?;
        let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
        Ok(PreparedTransferNonce {
            key: key.to_owned(),
            nonce,
            fee,
        })
    }
    pub(in super::super) fn apply_recorded_main_token_transfer<C: FnMut() -> bool>(
        &mut self,
        event: &DomainEvent,
        now: u64,
        policy_epoch: u64,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<()> {
        let DomainEvent::MainTokenTransferred {
            from_account_id: f,
            to_account_id: t,
            amount,
            nonce,
            asset_id: a,
            memo: m,
            ..
        } = event
        else {
            return Err(invalid());
        };
        let probe = Action::TransferMainToken {
            from_account_id: f.clone(),
            to_account_id: t.clone(),
            amount: *amount,
            nonce: *nonce,
            asset_id: a.clone(),
            memo: m.clone(),
            chain_id: None,
            network_id: None,
            tx_version: None,
            tx_type: None,
            valid_until_unix_ms: None,
            max_fee: None,
            fee_asset_id: None,
            application_payload_hash: None,
            client_request_id: None,
            priority_tip: None,
        };
        let _fee = self.monetary_scratch(&probe, maximum, ctx)?;
        let delta = self
            .with_monetary_read(now, policy_epoch, None, None, false, ctx, |read| {
                read.decide(event)
            })?
            .map_err(|_| invalid())?;
        self.install_money(delta, maximum, ctx)
    }
}
impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    pub(in super::super) fn publish_monetary<'front>(
        &mut self,
        front: &FrontData,
        settled: SettledRuleAction<'front>,
        maximum: usize,
    ) -> Result<Option<(PublishedActionResult, RuleActionOrigin<'front>)>> {
        let selected = self.admitted_rule_action(front, &settled)?;
        let policy_epoch = self.claim_due_epoch();
        let (body, changes) = self.contribute(|ctx| {
            let proposal = match &selected.action {
                Action::UpdateMainTokenPolicy { proposal_id, .. }
                | Action::DistributeMainTokenTreasury { proposal_id, .. } => {
                    self.governance.proposal(*proposal_id, ctx)?
                }
                _ => None,
            };
            let now = if matches!(selected.action, Action::UpdateMainTokenPolicy { .. }) {
                policy_epoch
            } else {
                self.clock.time()
            };
            self.starter_claims.decide_money(
                selected,
                proposal,
                now,
                policy_epoch,
                self.base.bound_main_token_chain_id(),
                self.base.committed_tick_unix_ms(),
                true,
                maximum,
                ctx,
            )
        })?;
        if let Some(accepted) = self.prepare_front_accepted(front, maximum)? {
            self.publish_action_outcome(front, accepted, maximum)?;
        }
        self.ensure_tick_journal_stage()?;
        let Some((delta, _scratch)) = changes else {
            let result = self.publish_industry_denial(front, body, maximum)?;
            return Ok(Some((result, settled.into_origin())));
        };
        let stage = self.commands.stage.as_mut().ok_or_else(invalid)?;
        let index = stage.private_event_count();
        let cause = CausedBy::Action(front.original.id);
        let meta = TickEventMeta {
            caused_by: Some(&cause),
            ..stage.module_event_metadata()
        };
        let control = self.control;
        let materials = &mut self.materials;
        let (event, normalize) = control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                let event = ctx.wrap_tick_domain_event(meta, body, maximum)?;
                let normalize = materials.prepare_normalization(maximum, ctx)?;
                Ok::<_, PagedActionError>((event, normalize))
            })
        })?;
        let agents = &mut self.agents;
        let id =
            stage.append_indexed_monetary_using(control, front.original.id, event, |body| {
                control.with_io(|tx, _, _, ctx| {
                    tx.contribute(|_| agents.route_mailbox_data(body, maximum, ctx))
                })
            })?;
        normalize.apply();
        let tokens = &mut self.starter_claims;
        control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| tokens.install_money(delta, maximum, ctx))
        })?;
        Ok(Some((
            PublishedActionResult { id, index },
            settled.into_origin(),
        )))
    }

    pub(in super::super::super) fn publish_epoch_issuance(&mut self, maximum: usize) -> Result<()> {
        let epoch = self.claim_due_epoch();
        if epoch == 0 {
            return Ok(());
        }
        let Some((body, delta, _fee)) = self.contribute(|ctx| {
            self.starter_claims
                .decide_endogenous_issuance(epoch, maximum, ctx)
        })?
        else {
            return Ok(());
        };
        self.append_epoch_body(body, maximum)?;
        let tokens = &mut self.starter_claims;
        let materials = &mut self.materials;
        self.control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    materials.prepare_normalization(maximum, ctx)?.apply();
                    tokens.install_money(delta, maximum, ctx)
                })
            })
        })
    }
}
