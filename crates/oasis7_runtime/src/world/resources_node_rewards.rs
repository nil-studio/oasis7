//! Node identity binding, reward-asset invariants, signature checks, and settlement mint caps.
use super::*;

impl World {
    // ---------------------------------------------------------------------
    // Reward asset ledger
    // ---------------------------------------------------------------------

    pub fn reward_asset_config(&self) -> &RewardAssetConfig {
        &self.state.reward_asset_config
    }

    pub fn set_reward_asset_config(&mut self, config: RewardAssetConfig) {
        self.state.reward_asset_config = config;
    }

    pub fn reward_signature_governance_policy(&self) -> &RewardSignatureGovernancePolicy {
        &self.state.reward_signature_governance_policy
    }

    pub fn set_reward_signature_governance_policy(
        &mut self,
        policy: RewardSignatureGovernancePolicy,
    ) {
        self.state.reward_signature_governance_policy = policy;
    }

    pub fn protocol_power_reserve(&self) -> &ProtocolPowerReserve {
        &self.state.protocol_power_reserve
    }

    pub fn set_protocol_power_reserve(&mut self, reserve: ProtocolPowerReserve) {
        self.state.protocol_power_reserve = reserve;
    }

    pub fn node_asset_balance(&self, node_id: &str) -> Option<&NodeAssetBalance> {
        self.state.node_asset_balances.get(node_id)
    }

    pub fn node_power_credit_balance(&self, node_id: &str) -> u64 {
        self.state
            .node_asset_balances
            .get(node_id)
            .map(|balance| balance.power_credit_balance)
            .unwrap_or(0)
    }

    pub fn node_last_redeem_nonce(&self, node_id: &str) -> Option<u64> {
        self.state.node_redeem_nonces.get(node_id).copied()
    }

    pub fn node_identity_public_key(&self, node_id: &str) -> Option<&str> {
        self.state
            .node_identity_bindings
            .get(node_id)
            .map(String::as_str)
    }

    pub fn node_main_token_account(&self, node_id: &str) -> Option<&str> {
        self.state
            .node_main_token_account_bindings
            .get(node_id)
            .map(String::as_str)
    }

    pub fn bind_node_identity(
        &mut self,
        node_id: &str,
        public_key_hex: &str,
    ) -> Result<(), WorldError> {
        let node_id = node_id.trim();
        if node_id.is_empty() {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: "node_id cannot be empty".to_string(),
            });
        }
        let public_key_hex = public_key_hex.trim();
        if public_key_hex.is_empty() {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: "public_key_hex cannot be empty".to_string(),
            });
        }
        self.state
            .node_identity_bindings
            .insert(node_id.to_string(), public_key_hex.to_string());
        self.state
            .node_main_token_account_bindings
            .entry(node_id.to_string())
            .or_insert_with(|| main_token_account_id_from_node_public_key(public_key_hex));
        Ok(())
    }

    pub fn bind_node_main_token_account(
        &mut self,
        node_id: &str,
        account_id: &str,
    ) -> Result<(), WorldError> {
        let node_id = node_id.trim();
        if node_id.is_empty() {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: "node_id cannot be empty".to_string(),
            });
        }
        let account_id = account_id.trim();
        if account_id.is_empty() {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: "main token account_id cannot be empty".to_string(),
            });
        }
        self.state
            .node_main_token_account_bindings
            .insert(node_id.to_string(), account_id.to_string());
        Ok(())
    }

    pub fn reward_mint_records(&self) -> &[NodeRewardMintRecord] {
        self.state.reward_mint_records.as_slice()
    }

    pub fn reward_asset_invariant_report(&self) -> RewardAssetInvariantReport {
        let mut report = RewardAssetInvariantReport {
            total_nodes: self.state.node_asset_balances.len(),
            mint_record_count: self.state.reward_mint_records.len(),
            ..RewardAssetInvariantReport::default()
        };

        for (node_id_key, balance) in &self.state.node_asset_balances {
            if balance.node_id.trim().is_empty() {
                report.violations.push(RewardAssetInvariantViolation {
                    code: "node_id_empty".to_string(),
                    message: "node asset balance contains empty node_id".to_string(),
                });
            } else if node_id_key != &balance.node_id {
                report.violations.push(RewardAssetInvariantViolation {
                    code: "node_id_key_mismatch".to_string(),
                    message: format!(
                        "node asset key {} mismatches payload {}",
                        node_id_key, balance.node_id
                    ),
                });
            }

            report.total_minted_credits = report
                .total_minted_credits
                .saturating_add(balance.total_minted_credits);
            report.total_burned_credits = report
                .total_burned_credits
                .saturating_add(balance.total_burned_credits);
            report.total_power_credit_balance = report
                .total_power_credit_balance
                .saturating_add(balance.power_credit_balance);

            if balance.total_burned_credits > balance.total_minted_credits {
                report.violations.push(RewardAssetInvariantViolation {
                    code: "node_burn_over_mint".to_string(),
                    message: format!(
                        "node {} has burned > minted (burned={} minted={})",
                        balance.node_id, balance.total_burned_credits, balance.total_minted_credits
                    ),
                });
                continue;
            }

            let expected_balance = balance
                .total_minted_credits
                .saturating_sub(balance.total_burned_credits);
            if balance.power_credit_balance != expected_balance {
                report.violations.push(RewardAssetInvariantViolation {
                    code: "node_balance_mismatch".to_string(),
                    message: format!(
                        "node {} balance mismatch (actual={} expected={})",
                        balance.node_id, balance.power_credit_balance, expected_balance
                    ),
                });
            }
        }

        let expected_total_balance = report
            .total_minted_credits
            .saturating_sub(report.total_burned_credits);
        if report.total_power_credit_balance != expected_total_balance {
            report.violations.push(RewardAssetInvariantViolation {
                code: "global_balance_mismatch".to_string(),
                message: format!(
                    "global power_credit balance mismatch (actual={} expected={})",
                    report.total_power_credit_balance, expected_total_balance
                ),
            });
        }

        for record in &self.state.reward_mint_records {
            if let Err(reason) = self.verify_reward_mint_record_signature(record) {
                report.violations.push(RewardAssetInvariantViolation {
                    code: "mint_signature_invalid".to_string(),
                    message: format!(
                        "mint record signature invalid (epoch={} node={}): {reason}",
                        record.epoch_index, record.node_id
                    ),
                });
            }
        }

        report
    }

    pub fn verify_reward_mint_record_signature(
        &self,
        record: &NodeRewardMintRecord,
    ) -> Result<(), String> {
        let signer_public_key = self
            .node_identity_public_key(record.signer_node_id.as_str())
            .ok_or_else(|| {
                format!(
                    "reward mint signer identity is not bound: {}",
                    record.signer_node_id
                )
            })?;
        if record
            .signature
            .starts_with(REWARD_MINT_SIGNATURE_V2_PREFIX)
        {
            return verify_reward_mint_signature_v2(
                record.signature.as_str(),
                record.epoch_index,
                record.node_id.as_str(),
                record.source_awarded_points,
                record.minted_power_credits,
                record.settlement_hash.as_str(),
                record.signer_node_id.as_str(),
                signer_public_key,
            );
        }
        if record
            .signature
            .starts_with(REWARD_MINT_SIGNATURE_V1_PREFIX)
        {
            if !self
                .state
                .reward_signature_governance_policy
                .allow_mintsig_v1_fallback
            {
                return Err("mintsig:v1 is disabled by governance policy".to_string());
            }
            let expected_signature = reward_mint_signature_v1(
                record.epoch_index,
                record.node_id.as_str(),
                record.source_awarded_points,
                record.minted_power_credits,
                record.settlement_hash.as_str(),
                record.signer_node_id.as_str(),
                signer_public_key,
            );
            if record.signature != expected_signature {
                return Err(format!(
                    "reward mint signature mismatch for node {} at epoch {}",
                    record.node_id, record.epoch_index
                ));
            }
            return Ok(());
        }
        Err(format!(
            "unsupported reward mint signature version for node {} at epoch {}",
            record.node_id, record.epoch_index
        ))
    }

    pub fn verify_redeem_power_signature(
        &self,
        node_id: &str,
        target_agent_id: &str,
        redeem_credits: u64,
        nonce: u64,
        signer_node_id: &str,
        signature: &str,
    ) -> Result<(), String> {
        let signer_public_key = self
            .node_identity_public_key(signer_node_id)
            .ok_or_else(|| format!("redeem signer identity is not bound: {signer_node_id}"))?;
        verify_reward_redeem_signature_v1(
            signature,
            node_id,
            target_agent_id,
            redeem_credits,
            nonce,
            signer_node_id,
            signer_public_key,
        )
    }

    pub fn system_order_pool_budget(&self, epoch_index: u64) -> Option<&SystemOrderPoolBudget> {
        self.state.system_order_pool_budgets.get(&epoch_index)
    }

    pub fn set_system_order_pool_budget(&mut self, epoch_index: u64, total_credit_budget: u64) {
        self.state.system_order_pool_budgets.insert(
            epoch_index,
            SystemOrderPoolBudget {
                epoch_index,
                total_credit_budget,
                remaining_credit_budget: total_credit_budget,
                node_credit_caps: BTreeMap::new(),
                node_credit_allocated: BTreeMap::new(),
            },
        );
    }

    pub fn apply_node_points_settlement_mint(
        &mut self,
        report: &EpochSettlementReport,
        signer_node_id: &str,
    ) -> Result<Vec<NodeRewardMintRecord>, WorldError> {
        if self
            .state
            .reward_signature_governance_policy
            .require_mintsig_v2
        {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: "mintsig:v2 is required by governance policy; use apply_node_points_settlement_mint_v2".to_string(),
            });
        }
        self.apply_node_points_settlement_mint_internal(report, signer_node_id, None)
    }

    pub fn apply_node_points_settlement_mint_v2(
        &mut self,
        report: &EpochSettlementReport,
        signer_node_id: &str,
        signer_private_key_hex: &str,
    ) -> Result<Vec<NodeRewardMintRecord>, WorldError> {
        self.apply_node_points_settlement_mint_internal(
            report,
            signer_node_id,
            Some(signer_private_key_hex),
        )
    }

    fn apply_node_points_settlement_mint_internal(
        &mut self,
        report: &EpochSettlementReport,
        signer_node_id: &str,
        signer_private_key_hex: Option<&str>,
    ) -> Result<Vec<NodeRewardMintRecord>, WorldError> {
        if signer_node_id.trim().is_empty() {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: "signer_node_id cannot be empty".to_string(),
            });
        }
        let points_per_credit = self.state.reward_asset_config.points_per_credit;
        if points_per_credit == 0 {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: "points_per_credit must be positive".to_string(),
            });
        }
        let signer_public_key = self
            .require_bound_node_identity(signer_node_id)?
            .to_string();
        for settlement in &report.settlements {
            self.require_bound_node_identity(settlement.node_id.as_str())?;
        }
        self.ensure_system_order_budget_caps_for_epoch(report);

        let settlement_hash = hash_json(report)?;
        let mut minted_records = Vec::new();
        for settlement in &report.settlements {
            if self.state.reward_mint_records.iter().any(|record| {
                record.epoch_index == report.epoch_index && record.node_id == settlement.node_id
            }) {
                continue;
            }

            let minted_power_credits = settlement.awarded_points / points_per_credit;
            let minted_power_credits = self.cap_minted_credits_by_system_order_budget(
                report.epoch_index,
                settlement.node_id.as_str(),
                minted_power_credits,
            );
            if minted_power_credits == 0 {
                continue;
            }
            self.mint_node_power_credits(settlement.node_id.as_str(), minted_power_credits)?;
            let signature = if let Some(signer_private_key_hex) = signer_private_key_hex {
                reward_mint_signature_v2(
                    report.epoch_index,
                    settlement.node_id.as_str(),
                    settlement.awarded_points,
                    minted_power_credits,
                    settlement_hash.as_str(),
                    signer_node_id,
                    signer_public_key.as_str(),
                    signer_private_key_hex,
                )
                .map_err(|reason| WorldError::ResourceBalanceInvalid { reason })?
            } else {
                reward_mint_signature_v1(
                    report.epoch_index,
                    settlement.node_id.as_str(),
                    settlement.awarded_points,
                    minted_power_credits,
                    settlement_hash.as_str(),
                    signer_node_id,
                    signer_public_key.as_str(),
                )
            };

            let record = NodeRewardMintRecord {
                epoch_index: report.epoch_index,
                node_id: settlement.node_id.clone(),
                source_awarded_points: settlement.awarded_points,
                minted_power_credits,
                settlement_hash: settlement_hash.clone(),
                signer_node_id: signer_node_id.to_string(),
                signature,
            };
            self.state.reward_mint_records.push(record.clone());
            minted_records.push(record);
        }

        Ok(minted_records)
    }

    fn ensure_system_order_budget_caps_for_epoch(&mut self, report: &EpochSettlementReport) {
        let Some(budget) = self
            .state
            .system_order_pool_budgets
            .get_mut(&report.epoch_index)
        else {
            return;
        };
        if !budget.node_credit_caps.is_empty() {
            return;
        }
        if budget.total_credit_budget == 0 || report.settlements.is_empty() {
            return;
        }

        let total_awarded_points = report
            .settlements
            .iter()
            .map(|settlement| settlement.awarded_points)
            .sum::<u64>();
        if total_awarded_points == 0 {
            return;
        }

        let mut distributed = 0_u64;
        for settlement in &report.settlements {
            let cap = budget
                .total_credit_budget
                .saturating_mul(settlement.awarded_points)
                / total_awarded_points;
            distributed = distributed.saturating_add(cap);
            budget
                .node_credit_caps
                .insert(settlement.node_id.clone(), cap);
        }

        let mut remainder = budget.total_credit_budget.saturating_sub(distributed);
        if remainder == 0 {
            return;
        }
        let mut ranked = report
            .settlements
            .iter()
            .map(|settlement| (settlement.node_id.as_str(), settlement.awarded_points))
            .collect::<Vec<_>>();
        ranked.sort_by(|(a_node_id, a_points), (b_node_id, b_points)| {
            b_points
                .cmp(a_points)
                .then_with(|| a_node_id.cmp(b_node_id))
        });
        let mut index = 0_usize;
        while remainder > 0 && !ranked.is_empty() {
            let node_id = ranked[index % ranked.len()].0;
            if let Some(cap) = budget.node_credit_caps.get_mut(node_id) {
                *cap = cap.saturating_add(1);
                remainder -= 1;
            }
            index = index.saturating_add(1);
        }
    }

    fn cap_minted_credits_by_system_order_budget(
        &mut self,
        epoch_index: u64,
        node_id: &str,
        requested_credits: u64,
    ) -> u64 {
        let Some(budget) = self.state.system_order_pool_budgets.get_mut(&epoch_index) else {
            return requested_credits;
        };
        if requested_credits == 0 || budget.remaining_credit_budget == 0 {
            return 0;
        }
        let node_cap = budget.node_credit_caps.get(node_id).copied().unwrap_or(0);
        let node_allocated = budget
            .node_credit_allocated
            .get(node_id)
            .copied()
            .unwrap_or(0);
        let node_remaining = node_cap.saturating_sub(node_allocated);
        if node_remaining == 0 {
            return 0;
        }
        let allowed = requested_credits
            .min(node_remaining)
            .min(budget.remaining_credit_budget);
        if allowed == 0 {
            return 0;
        }
        budget.remaining_credit_budget = budget.remaining_credit_budget.saturating_sub(allowed);
        budget
            .node_credit_allocated
            .entry(node_id.to_string())
            .and_modify(|value| *value = value.saturating_add(allowed))
            .or_insert(allowed);
        allowed
    }

    fn require_bound_node_identity(&self, node_id: &str) -> Result<&str, WorldError> {
        self.state
            .node_identity_bindings
            .get(node_id)
            .map(String::as_str)
            .ok_or_else(|| WorldError::ResourceBalanceInvalid {
                reason: format!("node identity is not bound: {node_id}"),
            })
    }

    pub fn mint_node_power_credits(
        &mut self,
        node_id: &str,
        amount: u64,
    ) -> Result<u64, WorldError> {
        let balance = self.node_asset_balance_entry_mut(node_id)?;
        balance.power_credit_balance = balance.power_credit_balance.saturating_add(amount);
        balance.total_minted_credits = balance.total_minted_credits.saturating_add(amount);
        Ok(balance.power_credit_balance)
    }

    pub fn burn_node_power_credits(
        &mut self,
        node_id: &str,
        amount: u64,
    ) -> Result<u64, WorldError> {
        let balance = self.node_asset_balance_entry_mut(node_id)?;
        if amount > balance.power_credit_balance {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: format!(
                    "insufficient power credits for {}: balance={} burn={}",
                    node_id, balance.power_credit_balance, amount
                ),
            });
        }
        balance.power_credit_balance -= amount;
        balance.total_burned_credits = balance.total_burned_credits.saturating_add(amount);
        Ok(balance.power_credit_balance)
    }

    fn node_asset_balance_entry_mut(
        &mut self,
        node_id: &str,
    ) -> Result<&mut NodeAssetBalance, WorldError> {
        if node_id.trim().is_empty() {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: "node_id cannot be empty".to_string(),
            });
        }
        Ok(self
            .state
            .node_asset_balances
            .entry(node_id.to_string())
            .or_insert_with(|| NodeAssetBalance {
                node_id: node_id.to_string(),
                ..NodeAssetBalance::default()
            }))
    }
}
