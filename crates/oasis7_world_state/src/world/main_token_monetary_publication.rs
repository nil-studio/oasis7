//! Event-bound projection for raw main-token monetary events.

use serde::ser::SerializeStruct;
use std::collections::BTreeMap;

use super::super::{
    DomainEvent, MainTokenAccountBalance, MainTokenEpochIssuanceRecord,
    MainTokenGenesisAllocationBucketState, MainTokenSupplyState, MaterialLedgerId, WorldError,
    WorldState, WorldTime,
};
use super::economy_data_publication::SparseMapProjection;

#[inline]
fn into_u128<T: Into<u128>>(v: T) -> u128 {
    v.into()
}

#[derive(Debug)]
pub struct PreparedMainTokenMonetaryEvent {
    event: DomainEvent,
    supply: Option<MainTokenSupplyState>,
    balances: BTreeMap<String, MainTokenAccountBalance>,
    replace_balances: bool,
    genesis_buckets: BTreeMap<String, MainTokenGenesisAllocationBucketState>,
    replace_genesis_buckets: bool,
    claim_nonces: BTreeMap<String, u64>,
    transfer_nonces: BTreeMap<String, u64>,
    issuance_records: BTreeMap<u64, MainTokenEpochIssuanceRecord>,
    treasury_balances: BTreeMap<String, u128>,
    world_materials: BTreeMap<String, i64>,
}

/// Latest absolute rows not already represented by the starter token projection.
#[derive(Default, Debug)]
pub struct MonetaryEdits {
    pub policies: BTreeMap<u64, super::super::MainTokenScheduledPolicyUpdate>,
    pub distributions: BTreeMap<String, super::super::MainTokenTreasuryDistributionRecord>,
    pub buckets: BTreeMap<String, MainTokenGenesisAllocationBucketState>,
    pub claims: BTreeMap<String, u64>,
    pub transfers: BTreeMap<String, u64>,
    pub issuance: BTreeMap<u64, MainTokenEpochIssuanceRecord>,
}

/// Inputs borrowed only for a single decision. The account and treasury
/// callbacks include the Tick's earlier starter and terminal settlements.
pub struct MonetaryRead<'a> {
    pub base: &'a WorldState,
    pub now: WorldTime,
    pub edits: &'a MonetaryEdits,
    pub supply: &'a MainTokenSupplyState,
    pub account: &'a dyn Fn(&str) -> Option<&'a MainTokenAccountBalance>,
    pub treasury: &'a dyn Fn(&str) -> Option<u128>,
    pub pending_ledger: bool,
    pub expected_chain_id: Option<&'a str>,
    pub committed_at_unix_ms: Option<i64>,
    pub enforce_public_chain_guards: bool,
}

pub struct MonetaryDelta {
    pub supply: Option<MainTokenSupplyState>,
    pub accounts: BTreeMap<String, MainTokenAccountBalance>,
    pub treasury: BTreeMap<String, u128>,
    pub edits: MonetaryEdits,
}
impl<'a> MonetaryRead<'a> {
    pub fn config(&self, epoch: u64) -> &'a super::super::MainTokenConfig {
        let base = self
            .base
            .main_token_scheduled_policy_updates
            .range(..=epoch)
            .next_back();
        let pending = self.edits.policies.range(..=epoch).next_back();
        pending
            .into_iter()
            .chain(base)
            .max_by_key(|(id, _)| *id)
            .map(|(_, row)| &row.next_config)
            .unwrap_or(&self.base.main_token_config)
    }
    pub fn scheduled(&self, epoch: u64) -> bool {
        self.edits.policies.contains_key(&epoch)
            || self
                .base
                .main_token_scheduled_policy_updates
                .contains_key(&epoch)
    }
    pub fn scheduled_proposal(&self, id: u64) -> bool {
        self.edits
            .policies
            .values()
            .chain(self.base.main_token_scheduled_policy_updates.values())
            .any(|item| item.proposal_id == id)
    }
    pub fn distributed(&self, id: &str) -> bool {
        self.edits.distributions.contains_key(id)
            || self
                .base
                .main_token_treasury_distribution_records
                .contains_key(id)
    }
    pub fn has_genesis(&self) -> bool {
        !self.edits.buckets.is_empty() || !self.base.main_token_genesis_buckets.is_empty()
    }
    pub fn bucket(&self, key: &str) -> Option<&'a MainTokenGenesisAllocationBucketState> {
        self.edits
            .buckets
            .get(key)
            .or_else(|| self.base.main_token_genesis_buckets.get(key))
    }
    pub fn issued(&self, epoch: u64) -> bool {
        self.edits.issuance.contains_key(&epoch)
            || self
                .base
                .main_token_epoch_issuance_records
                .contains_key(&epoch)
    }
    pub fn controller_last_nonce(&self, controller_account_id: &str) -> Option<u64> {
        let key =
            oasis7_world_state_records::main_token_controller_nonce_key(controller_account_id)
                .ok()?;
        self.edits
            .transfers
            .get(&key)
            .copied()
            .or_else(|| self.base.main_token_transfer_nonces.get(&key).copied())
    }
    /// This sparse result has no authority to install a Hot event.
    pub fn decide(&self, event: &DomainEvent) -> Result<MonetaryDelta, WorldError> {
        if matches!(
            event,
            DomainEvent::MainTokenPolicyUpdateScheduled { .. }
                | DomainEvent::MainTokenTreasuryDistributed { .. }
        ) {
            return super::main_token_governance_monetary_publication::PreparedMainTokenGovernanceMonetaryEvent::sparse(self,event);
        }
        let result = PreparedMainTokenMonetaryEvent::evaluate(self, event, false)?;
        Ok(MonetaryDelta {
            supply: result.supply,
            accounts: result.balances,
            treasury: result.treasury_balances,
            edits: MonetaryEdits {
                buckets: result.genesis_buckets,
                claims: result.claim_nonces,
                transfers: result.transfer_nonces,
                issuance: result.issuance_records,
                ..Default::default()
            },
        })
    }
}
impl PreparedMainTokenMonetaryEvent {
    pub fn prepare(
        state: &WorldState,
        event: &DomainEvent,
        now: WorldTime,
    ) -> Result<Self, WorldError> {
        Self::evaluate(
            &MonetaryRead {
                base: state,
                now,
                edits: &MonetaryEdits::default(),
                supply: &state.main_token_supply,
                account: &|key| state.main_token_balances.get(key),
                treasury: &|key| state.main_token_treasury_balances.get(key).copied(),
                pending_ledger: false,
                expected_chain_id: None,
                committed_at_unix_ms: None,
                enforce_public_chain_guards: false,
            },
            event,
            true,
        )
    }
    fn evaluate(
        read: &MonetaryRead<'_>,
        event: &DomainEvent,
        hot: bool,
    ) -> Result<Self, WorldError> {
        let state = read.base;
        let now = read.now;
        let mut out = Self {
            event: event.clone(),
            supply: None,
            balances: BTreeMap::new(),
            replace_balances: false,
            genesis_buckets: BTreeMap::new(),
            replace_genesis_buckets: false,
            claim_nonces: BTreeMap::new(),
            transfer_nonces: BTreeMap::new(),
            issuance_records: BTreeMap::new(),
            treasury_balances: BTreeMap::new(),
            world_materials: if !hot {
                BTreeMap::new()
            } else {
                state
                    .material_ledgers
                    .get(&MaterialLedgerId::world())
                    .filter(|ledger| !ledger.is_empty())
                    .unwrap_or(&state.materials)
                    .clone()
            },
        };
        match event {
            DomainEvent::MainTokenGenesisInitialized {
                total_supply,
                allocations,
            } => out.prepare_genesis(read, into_u128(*total_supply), allocations)?,
            DomainEvent::MainTokenVestingClaimed {
                bucket_id,
                beneficiary,
                amount,
                nonce,
            } => out.prepare_vesting(
                read,
                bucket_id,
                beneficiary,
                into_u128(*amount),
                *nonce,
                now,
            )?,
            DomainEvent::MainTokenTransferred {
                from_account_id,
                to_account_id,
                amount,
                nonce,
                ..
            } => out.prepare_transfer(
                read,
                from_account_id,
                to_account_id,
                into_u128(*amount),
                *nonce,
            )?,
            DomainEvent::MainTokenTreasuryFunded {
                funding_id,
                funder_account_id,
                target_bucket_id,
                amount,
                nonce,
                ..
            } => out.prepare_fund_treasury(
                read,
                funding_id,
                funder_account_id,
                target_bucket_id,
                into_u128(*amount),
                *nonce,
            )?,
            DomainEvent::MainTokenEpochIssued {
                epoch_index,
                inflation_rate_bps,
                issued_amount,
                staking_reward_amount,
                node_service_reward_amount,
                ecosystem_pool_amount,
                security_reserve_amount,
            } => out.prepare_epoch(
                read,
                *epoch_index,
                *inflation_rate_bps,
                into_u128(*issued_amount),
                into_u128(*staking_reward_amount),
                into_u128(*node_service_reward_amount),
                into_u128(*ecosystem_pool_amount),
                into_u128(*security_reserve_amount),
            )?,
            DomainEvent::MainTokenFeeSettled {
                fee_kind,
                amount,
                burn_amount,
                treasury_amount,
            } => out.prepare_fee(
                read,
                *fee_kind,
                into_u128(*amount),
                into_u128(*burn_amount),
                into_u128(*treasury_amount),
            )?,
            _ => {
                return Err(invalid(
                    "main-token monetary preparation requires a monetary event",
                ));
            }
        }
        if hot && !out.treasury_balances.is_empty() {
            let mut full = state.main_token_treasury_balances.clone();
            full.append(&mut out.treasury_balances);
            out.treasury_balances = full;
        }
        Ok(out)
    }

    fn prepare_genesis(
        &mut self,
        read: &MonetaryRead<'_>,
        total_supply: u128,
        allocations: &[MainTokenGenesisAllocationBucketState],
    ) -> Result<(), WorldError> {
        if total_supply == 0 {
            return Err(invalid("main token genesis total_supply must be > 0"));
        }
        if allocations.is_empty() {
            return Err(invalid("main token genesis allocations cannot be empty"));
        }
        let state = read.base;
        if read.has_genesis() {
            return Err(invalid("main token genesis already initialized"));
        }
        if read.pending_ledger
            || !state.main_token_balances.is_empty()
            || !state.main_token_treasury_balances.is_empty()
            || !state.main_token_claim_nonces.is_empty()
            || !state.main_token_transfer_nonces.is_empty()
        {
            return Err(invalid(
                "main token ledger is not empty during genesis initialization",
            ));
        }
        let current = read.supply;
        if current.total_supply > 0
            || current.total_issued > 0
            || current.total_burned > 0
            || current.circulating_supply > 0
        {
            return Err(invalid("main token supply already initialized"));
        }
        let mut ratio_sum = 0_u64;
        let mut allocated_sum = 0_u128;
        let mut recipient_vested = BTreeMap::<String, u128>::new();
        for allocation in allocations {
            if allocation.bucket_id.trim().is_empty() {
                return Err(invalid("main token allocation bucket_id cannot be empty"));
            }
            if allocation.recipient.trim().is_empty() {
                return Err(invalid(format!(
                    "main token allocation recipient cannot be empty: bucket={}",
                    allocation.bucket_id
                )));
            }
            let direct_treasury_bucket =
                super::super::main_token::parse_main_token_treasury_recipient(
                    &allocation.recipient,
                )
                .map_err(invalid)?;
            if direct_treasury_bucket.is_some()
                && (allocation.cliff_epochs != 0 || allocation.linear_unlock_epochs != 0)
            {
                return Err(invalid(format!(
                    "main token direct treasury genesis bucket cannot set cliff_epochs or linear_unlock_epochs: bucket={} cliff={} linear={}",
                    allocation.bucket_id, allocation.cliff_epochs, allocation.linear_unlock_epochs
                )));
            }
            if allocation.ratio_bps == 0 {
                return Err(invalid(format!(
                    "main token allocation ratio must be > 0: bucket={}",
                    allocation.bucket_id
                )));
            }
            if allocation.claimed_amount != 0 {
                return Err(invalid(format!(
                    "main token allocation claimed_amount must be 0 at genesis: bucket={}",
                    allocation.bucket_id
                )));
            }
            let allocated_amount = into_u128(allocation.allocated_amount);
            ratio_sum = ratio_sum.saturating_add(u64::from(allocation.ratio_bps));
            allocated_sum = allocated_sum.saturating_add(allocated_amount);
            if self
                .genesis_buckets
                .insert(allocation.bucket_id.clone(), allocation.clone())
                .is_some()
            {
                return Err(invalid(format!(
                    "duplicate main token allocation bucket_id: {}",
                    allocation.bucket_id
                )));
            }
            if let Some(treasury_bucket) = direct_treasury_bucket {
                super::super::state::apply_domain_event_main_token::helpers::add_main_token_treasury_balance(
                    &mut self.treasury_balances,
                    treasury_bucket,
                    allocated_amount,
                )?;
            } else {
                recipient_vested
                    .entry(allocation.recipient.clone())
                    .and_modify(|value| *value = value.saturating_add(allocated_amount))
                    .or_insert(allocated_amount);
            }
        }
        if ratio_sum != 10_000 {
            return Err(invalid(format!(
                "main token allocation ratio sum must be 10000 bps, got {ratio_sum}"
            )));
        }
        if allocated_sum != total_supply {
            return Err(invalid(format!(
                "main token allocation sum mismatch: allocated={allocated_sum} total_supply={total_supply}"
            )));
        }
        self.supply = Some(MainTokenSupplyState {
            total_supply,
            circulating_supply: 0,
            total_issued: 0,
            total_burned: 0,
        });
        self.balances = recipient_vested
            .into_iter()
            .map(|(recipient, vested_balance)| {
                (
                    recipient.clone(),
                    MainTokenAccountBalance {
                        account_id: recipient,
                        liquid_balance: 0,
                        vested_balance,
                        restricted_starter_claim_balance: 0,
                    },
                )
            })
            .collect();
        self.replace_balances = true;
        self.replace_genesis_buckets = true;
        Ok(())
    }

    fn prepare_vesting(
        &mut self,
        read: &MonetaryRead<'_>,
        bucket_id: &str,
        beneficiary: &str,
        amount: u128,
        nonce: u64,
        now: WorldTime,
    ) -> Result<(), WorldError> {
        if amount == 0 {
            return Err(invalid("main token vesting claim amount must be > 0"));
        }
        if nonce == 0 {
            return Err(invalid("main token vesting claim nonce must be > 0"));
        }
        if let Some(last) = read
            .edits
            .claims
            .get(beneficiary)
            .or_else(|| read.base.main_token_claim_nonces.get(beneficiary))
            && nonce <= *last
        {
            return Err(invalid(format!(
                "main token vesting claim nonce replay: beneficiary={beneficiary} nonce={nonce} last_nonce={last}"
            )));
        }
        let mut bucket = read
            .bucket(bucket_id)
            .cloned()
            .ok_or_else(|| invalid(format!("main token genesis bucket not found: {bucket_id}")))?;
        if super::super::main_token::parse_main_token_treasury_recipient(&bucket.recipient)
            .map_err(invalid)?
            .is_some()
        {
            return Err(invalid(format!(
                "main token direct treasury genesis bucket cannot be claimed via vesting: bucket={bucket_id} recipient={}",
                bucket.recipient
            )));
        }
        if bucket.recipient != beneficiary {
            return Err(invalid(format!(
                "main token vesting beneficiary mismatch: bucket recipient={} beneficiary={beneficiary}",
                bucket.recipient
            )));
        }
        let releasable = super::super::main_token::main_token_bucket_unlocked_amount(&bucket, now)
            .saturating_sub(bucket.claimed_amount);
        if releasable == 0 {
            return Err(invalid(format!(
                "main token vesting has no releasable amount: bucket={bucket_id} epoch={now}"
            )));
        }
        if amount != releasable {
            return Err(invalid(format!(
                "main token vesting claim amount mismatch: expected={releasable} actual={amount}"
            )));
        }
        let mut account = (read.account)(beneficiary).cloned().ok_or_else(|| {
            invalid(format!(
                "main token beneficiary account not found: {beneficiary}"
            ))
        })?;
        if account.vested_balance < amount {
            return Err(invalid(format!(
                "main token vested balance insufficient: beneficiary={beneficiary} vested={} claim={amount}",
                account.vested_balance
            )));
        }
        account.vested_balance -= amount;
        account.liquid_balance = account.liquid_balance.checked_add(amount).ok_or_else(|| invalid(format!("main token liquid balance overflow: beneficiary={beneficiary} current={} claim={amount}", account.liquid_balance)))?;
        bucket.claimed_amount = bucket.claimed_amount.checked_add(amount).ok_or_else(|| {
            invalid(format!(
                "main token claimed amount overflow: bucket={bucket_id} current={} claim={amount}",
                bucket.claimed_amount
            ))
        })?;
        if bucket.claimed_amount > bucket.allocated_amount {
            return Err(invalid(format!(
                "main token claimed exceeds allocation: bucket={bucket_id} claimed={} allocated={}",
                bucket.claimed_amount, bucket.allocated_amount
            )));
        }
        let mut supply = read.supply.clone();
        supply.circulating_supply =
            supply
                .circulating_supply
                .checked_add(amount)
                .ok_or_else(|| {
                    invalid(format!(
                        "main token circulating supply overflow: current={} delta={amount}",
                        supply.circulating_supply
                    ))
                })?;
        if supply.circulating_supply > supply.total_supply {
            return Err(invalid(format!(
                "main token circulating exceeds total supply: circulating={} total={}",
                supply.circulating_supply, supply.total_supply
            )));
        }
        self.balances.insert(beneficiary.to_string(), account);
        self.genesis_buckets.insert(bucket_id.to_string(), bucket);
        self.claim_nonces.insert(beneficiary.to_string(), nonce);
        self.supply = Some(supply);
        Ok(())
    }

    fn prepare_transfer(
        &mut self,
        read: &MonetaryRead<'_>,
        from: &str,
        to: &str,
        amount: u128,
        nonce: u64,
    ) -> Result<(), WorldError> {
        let from = from.trim();
        let to = to.trim();
        if from.is_empty() {
            return Err(invalid(
                "main token transfer from_account_id cannot be empty",
            ));
        }
        if to.is_empty() {
            return Err(invalid("main token transfer to_account_id cannot be empty"));
        }
        if from == to {
            return Err(invalid(format!(
                "main token transfer from_account_id and to_account_id cannot be the same: {from}"
            )));
        }
        if read.enforce_public_chain_guards
            && (oasis7_world_state_records::is_reserved_main_token_controller_nonce_key(from)
                || oasis7_world_state_records::is_reserved_main_token_controller_nonce_key(to))
        {
            return Err(invalid(
                "main token transfer account_id cannot use reserved controller nonce prefix",
            ));
        }
        if read.enforce_public_chain_guards {
            oasis7_world_state_records::validate_canonical_main_token_account_id(from)
                .map_err(invalid)?;
            oasis7_world_state_records::validate_canonical_main_token_account_id(to)
                .map_err(invalid)?;
        }
        if amount == 0 {
            return Err(invalid("main token transfer amount must be > 0"));
        }
        if nonce == 0 {
            return Err(invalid("main token transfer nonce must be > 0"));
        }
        if let Some(last) = read
            .edits
            .transfers
            .get(from)
            .or_else(|| read.base.main_token_transfer_nonces.get(from))
            && nonce <= *last
        {
            return Err(invalid(format!(
                "main token transfer nonce replay: from_account_id={from} nonce={nonce} last_nonce={last}"
            )));
        }
        let mut source = (read.account)(from).cloned().ok_or_else(|| {
            invalid(format!(
                "main token transfer source account not found: {from}"
            ))
        })?;
        if source.account_id != from {
            return Err(invalid(format!(
                "main token transfer source account key mismatch: key={from} value={}",
                source.account_id
            )));
        }
        if source.liquid_balance < amount {
            return Err(invalid(format!(
                "main token transfer source balance insufficient: from_account_id={from} balance={} amount={amount}",
                source.liquid_balance
            )));
        }
        let target_before = (read.account)(to).cloned();
        if let Some(target) = &target_before
            && target.account_id != to
        {
            return Err(invalid(format!(
                "main token transfer target account key mismatch: key={to} value={}",
                target.account_id
            )));
        }
        let target_liquid = target_before.as_ref().map(|a| a.liquid_balance).unwrap_or(0).checked_add(amount).ok_or_else(|| invalid(format!("main token transfer target balance overflow: to_account_id={to} amount={amount}")))?;
        source.liquid_balance -= amount;
        let mut target = target_before.unwrap_or_else(|| MainTokenAccountBalance {
            account_id: to.to_string(),
            ..MainTokenAccountBalance::default()
        });
        target.liquid_balance = target_liquid;
        self.balances.insert(from.to_string(), source);
        self.balances.insert(to.to_string(), target);
        self.transfer_nonces.insert(from.to_string(), nonce);
        Ok(())
    }

    fn prepare_fund_treasury(
        &mut self,
        read: &MonetaryRead<'_>,
        funding_id: &str,
        funder_account_id: &str,
        target_bucket_id: &str,
        amount: u128,
        nonce: u64,
    ) -> Result<(), WorldError> {
        let funding_id = funding_id.trim();
        let funder = funder_account_id.trim();
        let bucket = target_bucket_id.trim();
        if funding_id.is_empty() {
            return Err(invalid("main token treasury funding_id cannot be empty"));
        }
        if funder.is_empty() {
            return Err(invalid(
                "main token treasury funder_account_id cannot be empty",
            ));
        }
        if read.enforce_public_chain_guards
            && oasis7_world_state_records::is_reserved_main_token_controller_nonce_key(funder)
        {
            return Err(invalid(
                "main token treasury funder_account_id cannot use reserved controller nonce prefix",
            ));
        }
        if oasis7_world_state_records::parse_main_token_treasury_recipient(funder)
            .map_err(invalid)?
            .is_some()
        {
            return Err(invalid(format!(
                "main token treasury funder_account_id cannot be a direct treasury recipient: {funder}"
            )));
        }
        if read.enforce_public_chain_guards {
            oasis7_world_state_records::validate_canonical_main_token_account_id(funder)
                .map_err(invalid)?;
        }
        if !oasis7_world_state_records::is_main_token_genesis_direct_treasury_bucket(bucket) {
            return Err(invalid(format!(
                "main token treasury funding target_bucket_id is not an allowed runtime treasury bucket: {bucket}"
            )));
        }
        if amount == 0 {
            return Err(invalid("main token treasury funding amount must be > 0"));
        }
        if nonce == 0 {
            return Err(invalid("main token treasury funding nonce must be > 0"));
        }
        if let Some(last) = read
            .edits
            .transfers
            .get(funder)
            .or_else(|| read.base.main_token_transfer_nonces.get(funder))
            && nonce <= *last
        {
            return Err(invalid(format!(
                "main token treasury funding nonce replay: funder_account_id={funder} nonce={nonce} last_nonce={last}"
            )));
        }
        let mut source = (read.account)(funder).cloned().ok_or_else(|| {
            invalid(format!(
                "main token treasury funder account not found: {funder}"
            ))
        })?;
        if source.account_id != funder {
            return Err(invalid(format!(
                "main token treasury funder account key mismatch: key={funder} value={}",
                source.account_id
            )));
        }
        if source.liquid_balance < amount {
            return Err(invalid(format!(
                "main token treasury funder liquid balance insufficient: funder_account_id={funder} balance={} amount={amount}",
                source.liquid_balance
            )));
        }
        let mut supply = read.supply.clone();
        if supply.circulating_supply < amount {
            return Err(invalid(format!(
                "main token circulating supply insufficient for treasury funding: circulating={} amount={amount}",
                supply.circulating_supply
            )));
        }
        source.liquid_balance -= amount;
        supply.circulating_supply -= amount;
        let next_treasury = (read.treasury)(bucket)
            .unwrap_or(0)
            .checked_add(amount)
            .ok_or_else(|| {
                invalid(format!(
                    "main token treasury balance overflow: bucket={bucket} amount={amount}"
                ))
            })?;
        self.balances.insert(funder.to_string(), source);
        self.treasury_balances
            .insert(bucket.to_string(), next_treasury);
        self.transfer_nonces.insert(funder.to_string(), nonce);
        self.supply = Some(supply);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn prepare_epoch(
        &mut self,
        read: &MonetaryRead<'_>,
        epoch: u64,
        rate: u32,
        issued: u128,
        staking: u128,
        node: u128,
        ecosystem: u128,
        security: u128,
    ) -> Result<(), WorldError> {
        if read.issued(epoch) {
            return Err(invalid(format!(
                "main token epoch issuance already exists: epoch={epoch}"
            )));
        }
        let split = staking.checked_add(node).and_then(|v| v.checked_add(ecosystem)).and_then(|v| v.checked_add(security)).ok_or_else(|| invalid(format!("main token epoch split overflow: epoch={epoch} staking={staking} node_service={node} ecosystem={ecosystem} security={security}")))?;
        if split != issued {
            return Err(invalid(format!(
                "main token epoch split mismatch: epoch={epoch} issued={issued} split_sum={split}"
            )));
        }
        let mut supply = read.supply.clone();
        supply.total_issued = supply.total_issued.checked_add(issued).ok_or_else(|| {
            invalid(format!(
                "main token total_issued overflow: current={} issued={issued}",
                supply.total_issued
            ))
        })?;
        supply.total_supply = supply.total_supply.checked_add(issued).ok_or_else(|| {
            invalid(format!(
                "main token total_supply overflow: current={} issued={issued}",
                supply.total_supply
            ))
        })?;
        if let Some(max) = read.config(epoch).max_supply
            && supply.total_supply > into_u128(max)
        {
            return Err(invalid(format!(
                "main token total_supply exceeds max_supply: next={} max={max}",
                supply.total_supply
            )));
        }

        for (bucket, amount) in [
            (
                super::super::MAIN_TOKEN_TREASURY_BUCKET_STAKING_REWARD,
                staking,
            ),
            (
                super::super::MAIN_TOKEN_TREASURY_BUCKET_NODE_SERVICE_REWARD,
                node,
            ),
            (
                super::super::MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL,
                ecosystem,
            ),
            (
                super::super::MAIN_TOKEN_TREASURY_BUCKET_SECURITY_RESERVE,
                security,
            ),
        ] {
            if let Some(prior) = (read.treasury)(bucket) {
                self.treasury_balances.insert(bucket.into(), prior);
            }
            super::super::state::apply_domain_event_main_token::helpers::add_main_token_treasury_balance(&mut self.treasury_balances, bucket, amount)?;
        }
        self.supply = Some(supply);
        self.issuance_records.insert(
            epoch,
            MainTokenEpochIssuanceRecord {
                epoch_index: epoch,
                inflation_rate_bps: rate,
                issued_amount: issued,
                staking_reward_amount: staking,
                node_service_reward_amount: node,
                ecosystem_pool_amount: ecosystem,
                security_reserve_amount: security,
            },
        );
        Ok(())
    }

    fn prepare_fee(
        &mut self,
        read: &MonetaryRead<'_>,
        kind: super::super::MainTokenFeeKind,
        amount: u128,
        burn: u128,
        treasury: u128,
    ) -> Result<(), WorldError> {
        if amount == 0 {
            return Err(invalid("main token fee amount must be > 0"));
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

        let bucket = super::super::state::apply_domain_event_main_token::helpers::main_token_fee_treasury_bucket(kind);
        if let Some(prior) = (read.treasury)(bucket) {
            self.treasury_balances.insert(bucket.into(), prior);
        }
        super::super::state::apply_domain_event_main_token::helpers::add_main_token_treasury_balance(&mut self.treasury_balances, bucket, treasury)?;
        if supply.circulating_supply > supply.total_supply {
            return Err(invalid(format!(
                "main token circulating exceeds total supply after fee settlement: circulating={} total={}",
                supply.circulating_supply, supply.total_supply
            )));
        }
        self.supply = Some(supply);
        Ok(())
    }

    pub fn matches_event(&self, event: &DomainEvent) -> bool {
        &self.event == event
    }
    fn routed_agents(&self, state: &WorldState) -> BTreeMap<String, super::super::AgentCell> {
        let id = match &self.event {
            DomainEvent::MainTokenVestingClaimed { beneficiary, .. } => Some(beneficiary),
            DomainEvent::MainTokenTransferred {
                from_account_id, ..
            } => Some(from_account_id),
            DomainEvent::MainTokenTreasuryFunded {
                funder_account_id, ..
            } => Some(funder_account_id),
            _ => None,
        };
        let mut out = BTreeMap::new();
        if let Some(id) = id
            && let Some(mut cell) = state.agents.get(id).cloned()
        {
            cell.mailbox.push_back(self.event.clone());
            out.insert(id.clone(), cell);
        }
        out
    }
    pub fn install_infallible(self, state: &mut WorldState) {
        if let Some(supply) = self.supply {
            state.main_token_supply = supply;
        }
        if self.replace_balances {
            state.main_token_balances = self.balances;
        } else {
            state.main_token_balances.extend(self.balances);
        }
        if self.replace_genesis_buckets {
            state.main_token_genesis_buckets = self.genesis_buckets;
        } else {
            state
                .main_token_genesis_buckets
                .extend(self.genesis_buckets);
        }
        state.main_token_claim_nonces.extend(self.claim_nonces);
        state
            .main_token_transfer_nonces
            .extend(self.transfer_nonces);
        state
            .main_token_epoch_issuance_records
            .extend(self.issuance_records);
        if !self.treasury_balances.is_empty() {
            state.main_token_treasury_balances = self.treasury_balances;
        }
        state.materials = self.world_materials.clone();
        state
            .material_ledgers
            .insert(MaterialLedgerId::world(), self.world_materials);
    }
    pub fn serialize_agents<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        let updates = self.routed_agents(state);
        out.serialize_field(
            "agents",
            &SparseMapProjection {
                base: &state.agents,
                updates: &updates,
                deletion: None,
            },
        )
    }
    pub fn serialize_materials<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        out.serialize_field("materials", &self.world_materials)?;
        let updates = BTreeMap::from([(MaterialLedgerId::world(), self.world_materials.clone())]);
        out.serialize_field(
            "material_ledgers",
            &SparseMapProjection {
                base: &state.material_ledgers,
                updates: &updates,
                deletion: None,
            },
        )
    }
    pub fn serialize_supply_balances<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        out.serialize_field(
            "main_token_supply",
            self.supply.as_ref().unwrap_or(&state.main_token_supply),
        )?;
        if self.replace_balances {
            out.serialize_field("main_token_balances", &self.balances)
        } else {
            out.serialize_field(
                "main_token_balances",
                &SparseMapProjection {
                    base: &state.main_token_balances,
                    updates: &self.balances,
                    deletion: None,
                },
            )
        }
    }
    pub fn serialize_buckets<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        if self.replace_genesis_buckets {
            out.serialize_field("main_token_genesis_buckets", &self.genesis_buckets)
        } else {
            out.serialize_field(
                "main_token_genesis_buckets",
                &SparseMapProjection {
                    base: &state.main_token_genesis_buckets,
                    updates: &self.genesis_buckets,
                    deletion: None,
                },
            )
        }
    }
    pub fn serialize_issuance<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        out.serialize_field(
            "main_token_epoch_issuance_records",
            &SparseMapProjection {
                base: &state.main_token_epoch_issuance_records,
                updates: &self.issuance_records,
                deletion: None,
            },
        )
    }
    pub fn serialize_treasury<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        if self.treasury_balances.is_empty() {
            out.serialize_field(
                "main_token_treasury_balances",
                &crate::world::economy_data_publication::DecimalU128MapView(
                    &state.main_token_treasury_balances,
                ),
            )
        } else {
            out.serialize_field(
                "main_token_treasury_balances",
                &crate::world::economy_data_publication::DecimalU128MapView(
                    &self.treasury_balances,
                ),
            )
        }
    }
    pub fn serialize_claim_nonces<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        out.serialize_field(
            "main_token_claim_nonces",
            &SparseMapProjection {
                base: &state.main_token_claim_nonces,
                updates: &self.claim_nonces,
                deletion: None,
            },
        )
    }
    pub fn serialize_transfer_nonces<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        out.serialize_field(
            "main_token_transfer_nonces",
            &SparseMapProjection {
                base: &state.main_token_transfer_nonces,
                updates: &self.transfer_nonces,
                deletion: None,
            },
        )
    }
}

fn invalid(reason: impl Into<String>) -> WorldError {
    WorldError::ResourceBalanceInvalid {
        reason: reason.into(),
    }
}
