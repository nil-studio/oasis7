type TxEventFeeTriplet = (Option<u128>, Option<u128>, Option<u128>);
use super::*;
#[path = "main_token_bridge_settlement.rs"]
mod main_token_bridge_settlement;
use super::super::main_token_monetary_publication::{MonetaryDelta, MonetaryEdits, MonetaryRead};
#[path = "main_token_endogenous.rs"]
pub(crate) mod main_token_endogenous;
#[path = "monetary_policy.rs"]
mod monetary_policy;
pub(super) fn hot_monetary(world: &World, id: ActionId, action: &Action) -> DomainEvent {
    let state = &world.state;
    let proposal = match action {
        Action::UpdateMainTokenPolicy { proposal_id, .. }
        | Action::DistributeMainTokenTreasury { proposal_id, .. } => {
            world.proposals.get(proposal_id)
        }
        _ => None,
    };
    let policy_epoch = world.current_governance_epoch();
    let now = if matches!(action, Action::UpdateMainTokenPolicy { .. }) {
        policy_epoch
    } else {
        state.time
    };
    let read = MonetaryRead {
        base: oasis7_world_state::AsPublicationWorldView::as_publication_world_view(state),
        now,
        policy_epoch,
        edits: &MonetaryEdits::default(),
        supply: &state.main_token_supply,
        account: &|key| state.main_token_balances.get(key),
        treasury: &|key| state.main_token_treasury_balances.get(key).copied(),
        pending_ledger: false,
        expected_chain_id: world.bound_main_token_chain_id(),
        committed_at_unix_ms: world.committed_tick_unix_ms(),
        enforce_public_chain_guards: true,
    };
    evaluate_monetary(read, id, action, proposal)
        .expect("monetary action")
        .0
}

/// Both execution paths use the same decision and replay arithmetic.
pub(crate) fn evaluate_monetary<'a, 'p>(
    read: MonetaryRead<'a>,
    id: ActionId,
    action: &Action,
    proposal: Option<&'p crate::Proposal>,
) -> Option<(DomainEvent, Option<MonetaryDelta>)> {
    let mut evaluator = MonetaryEvaluator {
        read,
        delta: None,
        proposal,
    };
    let event = evaluator.evaluate(id, action)?;
    Some((event, evaluator.delta))
}
struct MonetaryEvaluator<'a, 'p> {
    proposal: Option<&'p crate::Proposal>,
    read: MonetaryRead<'a>,
    delta: Option<MonetaryDelta>,
}
impl MonetaryEvaluator<'_, '_> {
    fn validate(&mut self, event: &DomainEvent) -> Result<(), WorldError> {
        self.delta = Some(self.read.decide(event)?);
        Ok(())
    }
    fn evaluate(&mut self, action_id: ActionId, action: &Action) -> Option<DomainEvent> {
        match action {
            Action::UpdateMainTokenPolicy { proposal_id, next } => {
                Some(self.evaluate_update_main_token_policy_action(action_id, *proposal_id, next))
            }
            Action::DistributeMainTokenTreasury {
                proposal_id,
                distribution_id,
                bucket_id,
                distributions,
            } => Some(self.evaluate_distribute_main_token_treasury_action(
                action_id,
                *proposal_id,
                distribution_id,
                bucket_id,
                distributions,
            )),
            Action::InitializeMainTokenGenesis { allocations } => {
                Some(self.evaluate_initialize_main_token_genesis_action(
                    action_id,
                    allocations.as_slice(),
                ))
            }
            Action::ClaimMainTokenVesting {
                bucket_id,
                beneficiary,
                nonce,
                priority_tip,
                max_fee,
            } => Some(self.evaluate_claim_main_token_vesting_action(
                action_id,
                bucket_id.as_str(),
                beneficiary.as_str(),
                *nonce,
                (*priority_tip, *max_fee),
            )),
            Action::TransferMainToken {
                from_account_id,
                to_account_id,
                amount,
                nonce,
                asset_id,
                memo,
                chain_id,
                valid_until_unix_ms,
                priority_tip,
                max_fee,
                ..
            } => Some(self.evaluate_transfer_main_token_action(
                action_id,
                from_account_id.as_str(),
                to_account_id.as_str(),
                *amount,
                *nonce,
                asset_id.as_deref(),
                memo.as_deref(),
                chain_id.as_deref(),
                *valid_until_unix_ms,
                (*priority_tip, *max_fee),
            )),
            Action::FundMainTokenTreasury {
                funding_id,
                funder_account_id,
                target_bucket_id,
                amount,
                nonce,
                memo,
                priority_tip,
                max_fee,
            } => Some(self.evaluate_fund_main_token_treasury_action(
                action_id,
                funding_id.as_str(),
                funder_account_id.as_str(),
                target_bucket_id.as_str(),
                *amount,
                *nonce,
                memo.as_deref(),
                (*priority_tip, *max_fee),
            )),
            Action::ApplyMainTokenEpochIssuance {
                epoch_index,
                actual_stake_ratio_bps,
            } => Some(self.evaluate_apply_main_token_epoch_issuance_action(
                action_id,
                *epoch_index,
                *actual_stake_ratio_bps,
            )),
            Action::SettleMainTokenFee { fee_kind, amount } => {
                Some(self.evaluate_settle_main_token_fee_action(action_id, *fee_kind, *amount))
            }
            _ => None,
        }
    }
    fn build_main_token_genesis_allocations(
        &self,
        plans: &[MainTokenGenesisAllocationPlan],
    ) -> Result<Vec<MainTokenGenesisAllocationBucketState>, String> {
        if plans.is_empty() {
            return Err("allocations cannot be empty".to_string());
        }
        let mut seen_bucket_ids = BTreeSet::new();
        let mut ratio_sum = 0_u64;
        for plan in plans {
            if plan.bucket_id.trim().is_empty() {
                return Err("allocation bucket_id cannot be empty".to_string());
            }
            if !seen_bucket_ids.insert(plan.bucket_id.as_str()) {
                return Err(format!(
                    "duplicate allocation bucket_id: {}",
                    plan.bucket_id
                ));
            }
            if plan.recipient.trim().is_empty() {
                return Err(format!(
                    "allocation recipient cannot be empty: bucket={}",
                    plan.bucket_id
                ));
            }
            if parse_main_token_treasury_recipient(&plan.recipient)?.is_some()
                && (plan.cliff_epochs != 0 || plan.linear_unlock_epochs != 0)
            {
                return Err(format!(
                    "direct treasury genesis bucket cannot specify cliff_epochs or linear_unlock_epochs: bucket={}",
                    plan.bucket_id
                ));
            }
            if plan.ratio_bps == 0 {
                return Err(format!(
                    "allocation ratio must be > 0: bucket={}",
                    plan.bucket_id
                ));
            }
            ratio_sum = ratio_sum.saturating_add(u64::from(plan.ratio_bps));
        }
        if ratio_sum != 10_000 {
            return Err(format!(
                "allocation ratio sum must be 10000 bps, got {}",
                ratio_sum
            ));
        }

        let initial_supply = into_u128(self.read.base.main_token_config.initial_supply);
        if initial_supply == 0 {
            return Err("main token initial_supply must be > 0".to_string());
        }

        let mut allocations = Vec::with_capacity(plans.len());
        let mut distributed = 0_u128;
        for plan in plans {
            let allocated_amount = initial_supply
                .checked_mul(u128::from(plan.ratio_bps))
                .ok_or_else(|| format!("allocated amount overflow: bucket={}", plan.bucket_id))?
                / u128::from(10_000_u32);
            distributed = distributed
                .checked_add(allocated_amount)
                .ok_or_else(|| "distributed allocation overflow".to_string())?;
            allocations.push(MainTokenGenesisAllocationBucketState {
                bucket_id: plan.bucket_id.clone(),
                ratio_bps: plan.ratio_bps,
                recipient: plan.recipient.clone(),
                cliff_epochs: plan.cliff_epochs,
                linear_unlock_epochs: plan.linear_unlock_epochs,
                start_epoch: plan.start_epoch,
                allocated_amount,
                claimed_amount: 0,
            });
        }

        let mut remainder = initial_supply.saturating_sub(distributed);
        allocations.sort_by(|a, b| {
            b.ratio_bps
                .cmp(&a.ratio_bps)
                .then_with(|| a.bucket_id.cmp(&b.bucket_id))
        });
        let mut index = 0_usize;
        while remainder > 0 && !allocations.is_empty() {
            let target = index % allocations.len();
            allocations[target].allocated_amount =
                allocations[target].allocated_amount.saturating_add(1);
            remainder -= 1;
            index = index.saturating_add(1);
        }
        allocations.sort_by(|a, b| a.bucket_id.cmp(&b.bucket_id));
        Ok(allocations)
    }

    fn evaluate_initialize_main_token_genesis_action(
        &mut self,
        action_id: ActionId,
        allocations: &[MainTokenGenesisAllocationPlan],
    ) -> DomainEvent {
        if self.read.has_genesis() {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec!["main token genesis is already initialized".to_string()],
                },
            };
        }
        if self.read.supply.total_supply > 0
            || self.read.supply.total_issued > 0
            || self.read.supply.total_burned > 0
        {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec!["main token supply is already initialized".to_string()],
                },
            };
        }

        let resolved_allocations = match self.build_main_token_genesis_allocations(allocations) {
            Ok(values) => values,
            Err(reason) => {
                return DomainEvent::ActionRejected {
                    action_id,
                    reason: RejectReason::RuleDenied {
                        notes: vec![format!("initialize main token genesis rejected: {reason}")],
                    },
                };
            }
        };

        let event = DomainEvent::MainTokenGenesisInitialized {
            total_supply: into_u128(self.read.base.main_token_config.initial_supply),
            allocations: resolved_allocations,
        };
        if let Err(err) = self.validate(&event) {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!("initialize main token genesis rejected: {err:?}")],
                },
            };
        }
        event
    }

    fn quote_tx_event_fees(
        &self,
        (priority_tip, max_fee): (Option<u128>, Option<u128>),
    ) -> Result<TxEventFeeTriplet, String> {
        let cfg = self.resolve_main_token_effective_config_for_epoch(self.read.policy_epoch);
        let q = oasis7_world_state::quote_main_token_tx_fee(
            cfg.effective_tx_base_fee(),
            priority_tip,
            max_fee,
            cfg.burn_policy.gas_base_fee_burn_bps,
        )?;
        Ok(if q.required_fee > 0 {
            (
                Some(q.required_fee),
                Some(q.burn_amount),
                Some(q.treasury_amount),
            )
        } else {
            (None, None, None)
        })
    }

    fn evaluate_claim_main_token_vesting_action(
        &mut self,
        action_id: ActionId,
        bucket_id: &str,
        beneficiary: &str,
        nonce: u64,
        fee_opts: (Option<u128>, Option<u128>),
    ) -> DomainEvent {
        if bucket_id.trim().is_empty() {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec!["bucket_id cannot be empty".to_string()],
                },
            };
        }
        if beneficiary.trim().is_empty() {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec!["beneficiary cannot be empty".to_string()],
                },
            };
        }
        if nonce == 0 {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec!["nonce must be > 0".to_string()],
                },
            };
        }
        let Some(bucket) = self.read.bucket(bucket_id) else {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!("genesis bucket not found: {bucket_id}")],
                },
            };
        };
        match parse_main_token_treasury_recipient(&bucket.recipient) {
            Ok(Some(treasury_bucket)) => {
                return DomainEvent::ActionRejected {
                    action_id,
                    reason: RejectReason::RuleDenied {
                        notes: vec![format!(
                            "direct treasury genesis bucket cannot be claimed via vesting: bucket={bucket_id} treasury_bucket={treasury_bucket}"
                        )],
                    },
                };
            }
            Err(reason) => {
                return DomainEvent::ActionRejected {
                    action_id,
                    reason: RejectReason::RuleDenied {
                        notes: vec![reason],
                    },
                };
            }
            Ok(None) => {}
        }
        if bucket.recipient != beneficiary {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!(
                        "beneficiary mismatch: bucket recipient={} claim beneficiary={}",
                        bucket.recipient, beneficiary
                    )],
                },
            };
        }
        let unlocked = main_token_bucket_unlocked_amount(bucket, self.read.now);
        let releasable = unlocked.saturating_sub(bucket.claimed_amount);
        if releasable == 0 {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!(
                        "no releasable vesting balance for bucket={} at epoch={}",
                        bucket_id, self.read.now
                    )],
                },
            };
        }

        let (fee_paid, fee_burned, fee_treasury) = match self.quote_tx_event_fees(fee_opts) {
            Ok(v) => v,
            Err(reason) => {
                return DomainEvent::ActionRejected {
                    action_id,
                    reason: RejectReason::RuleDenied {
                        notes: vec![format!("claim main token vesting rejected: {reason}")],
                    },
                };
            }
        };
        let event = DomainEvent::MainTokenVestingClaimed {
            bucket_id: bucket_id.to_string(),
            beneficiary: beneficiary.to_string(),
            amount: releasable,
            nonce,
            fee_paid,
            fee_burned,
            fee_treasury,
        };
        if let Err(err) = self.validate(&event) {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!("claim main token vesting rejected: {err:?}")],
                },
            };
        }
        event
    }

    fn resolve_main_token_effective_config_for_epoch(&self, epoch_index: u64) -> &MainTokenConfig {
        self.read.config(epoch_index)
    }

    fn resolve_main_token_effective_rate_bps(
        &self,
        config: &MainTokenConfig,
        actual_stake_ratio_bps: u32,
    ) -> Result<u32, String> {
        if actual_stake_ratio_bps > MAIN_TOKEN_BPS_DENOMINATOR {
            return Err(format!(
                "actual_stake_ratio_bps must be <= 10000, got {}",
                actual_stake_ratio_bps
            ));
        }
        let policy = &config.inflation_policy;
        if policy.epochs_per_year == 0 {
            return Err("inflation_policy.epochs_per_year must be > 0".to_string());
        }
        if policy.min_rate_bps > policy.max_rate_bps {
            return Err(format!(
                "inflation_policy min_rate_bps > max_rate_bps: {} > {}",
                policy.min_rate_bps, policy.max_rate_bps
            ));
        }
        let target = i128::from(policy.target_stake_ratio_bps);
        let actual = i128::from(actual_stake_ratio_bps);
        let gain = i128::from(policy.stake_feedback_gain_bps);
        let base = i128::from(policy.base_rate_bps);
        let feedback = target
            .saturating_sub(actual)
            .saturating_mul(gain)
            .saturating_div(i128::from(MAIN_TOKEN_BPS_DENOMINATOR));
        let rate = base.saturating_add(feedback);
        let clamped = rate.clamp(
            i128::from(policy.min_rate_bps),
            i128::from(policy.max_rate_bps),
        );
        u32::try_from(clamped)
            .map_err(|_| format!("effective inflation rate out of range: {clamped}"))
    }

    fn resolve_main_token_epoch_issued_amount(
        &self,
        config: &MainTokenConfig,
        inflation_rate_bps: u32,
    ) -> Result<u128, String> {
        let supply = self.read.supply;
        let policy = &config.inflation_policy;
        if policy.epochs_per_year == 0 {
            return Err("inflation_policy.epochs_per_year must be > 0".to_string());
        }
        let numerator = supply
            .circulating_supply
            .checked_mul(u128::from(inflation_rate_bps))
            .ok_or_else(|| {
                format!(
                    "main token issuance overflow: circulating={} rate_bps={}",
                    supply.circulating_supply, inflation_rate_bps
                )
            })?;
        let denominator = u128::from(policy.epochs_per_year)
            .saturating_mul(u128::from(MAIN_TOKEN_BPS_DENOMINATOR));
        if denominator == 0 {
            return Err("main token issuance denominator cannot be zero".to_string());
        }
        let mut issued = numerator / denominator;

        if let Some(max_supply) = config.max_supply {
            let max_supply = into_u128(max_supply);
            if supply.total_supply > max_supply {
                return Err(format!(
                    "main token total_supply already exceeds max_supply: total={} max={}",
                    supply.total_supply, max_supply
                ));
            }
            let remaining = max_supply.saturating_sub(supply.total_supply);
            issued = issued.min(remaining);
        }
        Ok(issued)
    }

    fn resolve_main_token_epoch_split_amounts(
        &self,
        config: &MainTokenConfig,
        issued_amount: u128,
    ) -> Result<(u128, u128, u128, u128), String> {
        let split = &config.issuance_split;
        let split_sum = u64::from(split.staking_reward_bps)
            .saturating_add(u64::from(split.node_service_reward_bps))
            .saturating_add(u64::from(split.ecosystem_pool_bps))
            .saturating_add(u64::from(split.security_reserve_bps));
        if split_sum != u64::from(MAIN_TOKEN_BPS_DENOMINATOR) {
            return Err(format!(
                "main token issuance split sum must be 10000 bps, got {}",
                split_sum
            ));
        }

        let staking_reward_amount = issued_amount
            .saturating_mul(u128::from(split.staking_reward_bps))
            / u128::from(MAIN_TOKEN_BPS_DENOMINATOR);
        let node_service_reward_amount = issued_amount
            .saturating_mul(u128::from(split.node_service_reward_bps))
            / u128::from(MAIN_TOKEN_BPS_DENOMINATOR);
        let ecosystem_pool_amount = issued_amount
            .saturating_mul(u128::from(split.ecosystem_pool_bps))
            / u128::from(MAIN_TOKEN_BPS_DENOMINATOR);
        let distributed = staking_reward_amount
            .checked_add(node_service_reward_amount)
            .and_then(|value| value.checked_add(ecosystem_pool_amount))
            .ok_or_else(|| {
                format!(
                    "main token issuance split overflow: issued={} staking={} node_service={} ecosystem={}",
                    issued_amount,
                    staking_reward_amount,
                    node_service_reward_amount,
                    ecosystem_pool_amount
                )
            })?;
        let security_reserve_amount = issued_amount.saturating_sub(distributed);
        Ok((
            staking_reward_amount,
            node_service_reward_amount,
            ecosystem_pool_amount,
            security_reserve_amount,
        ))
    }

    fn evaluate_apply_main_token_epoch_issuance_action(
        &mut self,
        action_id: ActionId,
        _epoch_index: u64,
        _actual_stake_ratio_bps: u32,
    ) -> DomainEvent {
        DomainEvent::ActionRejected {
            action_id,
            reason: RejectReason::RuleDenied {
                notes: vec![
                    "protocol-internal monetary action is sealed from external submission: ApplyMainTokenEpochIssuance"
                        .to_string(),
                ],
            },
        }
    }

    fn resolve_main_token_fee_burn_bps(
        &self,
        config: &MainTokenConfig,
        fee_kind: MainTokenFeeKind,
    ) -> u32 {
        let policy = &config.burn_policy;
        match fee_kind {
            MainTokenFeeKind::GasBaseFee => policy.gas_base_fee_burn_bps,
            MainTokenFeeKind::SlashPenalty => policy.slash_burn_bps,
            MainTokenFeeKind::ModuleFee => policy.module_fee_burn_bps,
        }
    }

    fn evaluate_settle_main_token_fee_action(
        &mut self,
        action_id: ActionId,
        _fee_kind: MainTokenFeeKind,
        _amount: u128,
    ) -> DomainEvent {
        DomainEvent::ActionRejected {
            action_id,
            reason: RejectReason::RuleDenied {
                notes: vec![
                    "protocol-internal monetary action is sealed from external submission: SettleMainTokenFee"
                        .to_string(),
                ],
            },
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Main-token transfer validation keeps the signed action fields explicit and ordered."
    )]
    fn evaluate_transfer_main_token_action(
        &mut self,
        action_id: ActionId,
        from_account_id: &str,
        to_account_id: &str,
        amount: u128,
        nonce: u64,
        asset_id: Option<&str>,
        memo: Option<&str>,
        chain_id: Option<&str>,
        valid_until_unix_ms: Option<i64>,
        fee_opts: (Option<u128>, Option<u128>),
    ) -> DomainEvent {
        let from_account_id = from_account_id.trim();
        let to_account_id = to_account_id.trim();
        let asset_id = asset_id.map(str::trim).filter(|value| !value.is_empty());
        let memo = memo.map(str::trim).filter(|value| !value.is_empty());
        if from_account_id.is_empty() {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec!["from_account_id cannot be empty".to_string()],
                },
            };
        }
        if to_account_id.is_empty() {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec!["to_account_id cannot be empty".to_string()],
                },
            };
        }
        if from_account_id == to_account_id {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec!["from_account_id and to_account_id cannot be the same".to_string()],
                },
            };
        }
        if amount == 0 {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec!["amount must be > 0".to_string()],
                },
            };
        }
        if nonce == 0 {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec!["nonce must be > 0".to_string()],
                },
            };
        }
        if let Err(reason) =
            self.validate_transfer_public_chain_guards(chain_id, valid_until_unix_ms)
        {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!("main token transfer rejected: {reason}")],
                },
            };
        }

        let (fee_paid, fee_burned, fee_treasury) = match self.quote_tx_event_fees(fee_opts) {
            Ok(v) => v,
            Err(reason) => {
                return DomainEvent::ActionRejected {
                    action_id,
                    reason: RejectReason::RuleDenied {
                        notes: vec![format!("main token transfer rejected: {reason}")],
                    },
                };
            }
        };
        let event = DomainEvent::MainTokenTransferred {
            from_account_id: from_account_id.to_string(),
            to_account_id: to_account_id.to_string(),
            amount: into_u128(amount),
            nonce,
            asset_id: asset_id.map(ToOwned::to_owned),
            memo: memo.map(ToOwned::to_owned),
            fee_paid,
            fee_burned,
            fee_treasury,
        };
        if let Err(err) = self.validate(&event) {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!("main token transfer rejected: {err:?}")],
                },
            };
        }
        event
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Main-token treasury funding validation keeps the signed action fields explicit and ordered."
    )]
    fn evaluate_fund_main_token_treasury_action(
        &mut self,
        action_id: ActionId,
        funding_id: &str,
        funder_account_id: &str,
        target_bucket_id: &str,
        amount: u128,
        nonce: u64,
        memo: Option<&str>,
        fee_opts: (Option<u128>, Option<u128>),
    ) -> DomainEvent {
        let funding_id = funding_id.trim();
        let funder_account_id = funder_account_id.trim();
        let target_bucket_id = target_bucket_id.trim();
        let memo = memo.map(str::trim).filter(|value| !value.is_empty());
        if funding_id.is_empty() {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec!["funding_id cannot be empty".to_string()],
                },
            };
        }
        if funder_account_id.is_empty() {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec!["funder_account_id cannot be empty".to_string()],
                },
            };
        }
        if target_bucket_id.is_empty() {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec!["target_bucket_id cannot be empty".to_string()],
                },
            };
        }
        if amount == 0 {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec!["amount must be > 0".to_string()],
                },
            };
        }
        if nonce == 0 {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec!["nonce must be > 0".to_string()],
                },
            };
        }
        let (fee_paid, fee_burned, fee_treasury) = match self.quote_tx_event_fees(fee_opts) {
            Ok(v) => v,
            Err(reason) => {
                return DomainEvent::ActionRejected {
                    action_id,
                    reason: RejectReason::RuleDenied {
                        notes: vec![format!("main token treasury funding rejected: {reason}")],
                    },
                };
            }
        };
        let event = DomainEvent::MainTokenTreasuryFunded {
            funding_id: funding_id.to_string(),
            funder_account_id: funder_account_id.to_string(),
            target_bucket_id: target_bucket_id.to_string(),
            amount: into_u128(amount),
            nonce,
            memo: memo.map(ToOwned::to_owned),
            fee_paid,
            fee_burned,
            fee_treasury,
        };
        if let Err(err) = self.validate(&event) {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!("main token treasury funding rejected: {err:?}")],
                },
            };
        }
        event
    }
}
#[inline]
fn into_u128<T: Into<u128>>(v: T) -> u128 {
    v.into()
}
