use super::super::WorldError;
use super::super::main_token::main_token_account_id_from_node_public_key;
use super::super::reward_asset::{
    REWARD_MINT_SIGNATURE_V1_PREFIX, REWARD_MINT_SIGNATURE_V2_PREFIX, reward_mint_signature_v1,
    reward_mint_signature_v2, verify_reward_mint_signature_v2, verify_reward_redeem_signature_v1,
};
use super::super::util::hash_json;
use super::super::{
    EpochSettlementReport, FactoryProfileV1, MainTokenAccountBalance, MainTokenConfig,
    MainTokenEpochIssuanceRecord, MainTokenGenesisAllocationBucketState,
    MainTokenNodePointsBridgeEpochRecord, MainTokenScheduledPolicyUpdate, MainTokenSupplyState,
    MainTokenTreasuryDistributionRecord, MaterialLedgerId, MaterialProfileV1, MaterialStack,
    NodeAssetBalance, NodeRewardMintRecord, ProductProfileV1, ProtocolPowerReserve,
    RecipeProfileV1, RestrictedStarterClaimGrantState,
    RestrictedStarterClaimLiveopsPoolTopUpRecord, RewardAssetConfig, RewardAssetInvariantReport,
    RewardAssetInvariantViolation, RewardSignatureGovernancePolicy, SystemOrderPoolBudget,
};
use super::World;
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_agent_api::world_resource::StockError;
use std::collections::BTreeMap;

impl World {
    // ---------------------------------------------------------------------
    // Main token ledger
    // ---------------------------------------------------------------------

    pub fn main_token_config(&self) -> &MainTokenConfig {
        &self.state.main_token_config
    }

    pub fn set_main_token_config(&mut self, config: MainTokenConfig) {
        self.state.main_token_config = config;
    }

    pub fn main_token_supply(&self) -> &MainTokenSupplyState {
        &self.state.main_token_supply
    }

    pub fn set_main_token_supply(&mut self, supply: MainTokenSupplyState) {
        self.state.main_token_supply = supply;
    }

    pub fn main_token_account_balance(&self, account_id: &str) -> Option<&MainTokenAccountBalance> {
        self.state.main_token_balances.get(account_id)
    }

    pub fn main_token_liquid_balance(&self, account_id: &str) -> u128 {
        self.state
            .main_token_balances
            .get(account_id)
            .map(|balance| balance.liquid_balance)
            .unwrap_or(0)
    }

    pub fn main_token_restricted_starter_claim_balance(&self, account_id: &str) -> u128 {
        self.state
            .main_token_balances
            .get(account_id)
            .map(|balance| balance.restricted_starter_claim_balance)
            .unwrap_or(0)
    }

    pub fn main_token_restricted_fee_grant_balance(&self, account_id: &str) -> u128 {
        self.state
            .main_token_balances
            .get(account_id)
            .map(|balance| balance.restricted_fee_grant_balance)
            .unwrap_or(0)
    }

    pub fn main_token_claim_eligible_balance(&self, account_id: &str, slot_index: u8) -> u128 {
        match slot_index {
            1 => self
                .main_token_liquid_balance(account_id)
                .saturating_add(self.main_token_restricted_starter_claim_balance(account_id)),
            _ => self.main_token_liquid_balance(account_id),
        }
    }

    pub fn main_token_account_balances(&self) -> Vec<MainTokenAccountBalance> {
        self.state.main_token_balances.values().cloned().collect()
    }

    pub fn restricted_starter_claim_grant(
        &self,
        account_id: &str,
    ) -> Option<&RestrictedStarterClaimGrantState> {
        self.state.restricted_starter_claim_grants.get(account_id)
    }

    pub fn set_main_token_account_balance(
        &mut self,
        account_id: &str,
        liquid_balance: u128,
        vested_balance: u128,
    ) -> Result<(), WorldError> {
        self.set_main_token_account_balance_with_restricted(
            account_id,
            liquid_balance,
            vested_balance,
            0,
        )
    }

    pub fn set_main_token_account_balance_with_restricted(
        &mut self,
        account_id: &str,
        liquid_balance: u128,
        vested_balance: u128,
        restricted_starter_claim_balance: u128,
    ) -> Result<(), WorldError> {
        let account_id = account_id.trim();
        if account_id.is_empty() {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: "main token account_id cannot be empty".to_string(),
            });
        }
        self.state.main_token_balances.insert(
            account_id.to_string(),
            MainTokenAccountBalance {
                account_id: account_id.to_string(),
                liquid_balance,
                vested_balance,
                restricted_starter_claim_balance,
                restricted_fee_grant_balance: 0,
            },
        );
        Ok(())
    }

    pub fn main_token_genesis_bucket(
        &self,
        bucket_id: &str,
    ) -> Option<&MainTokenGenesisAllocationBucketState> {
        self.state.main_token_genesis_buckets.get(bucket_id)
    }

    pub fn set_main_token_genesis_bucket(
        &mut self,
        bucket: MainTokenGenesisAllocationBucketState,
    ) -> Result<(), WorldError> {
        if bucket.bucket_id.trim().is_empty() {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: "main token bucket_id cannot be empty".to_string(),
            });
        }
        self.state
            .main_token_genesis_buckets
            .insert(bucket.bucket_id.clone(), bucket);
        Ok(())
    }

    pub fn main_token_epoch_issuance_record(
        &self,
        epoch_index: u64,
    ) -> Option<&MainTokenEpochIssuanceRecord> {
        self.state
            .main_token_epoch_issuance_records
            .get(&epoch_index)
    }

    pub fn record_main_token_epoch_issuance(
        &mut self,
        record: MainTokenEpochIssuanceRecord,
    ) -> Result<(), WorldError> {
        self.state
            .main_token_epoch_issuance_records
            .insert(record.epoch_index, record);
        Ok(())
    }

    pub fn main_token_treasury_balance(&self, bucket_id: &str) -> u128 {
        self.state
            .main_token_treasury_balances
            .get(bucket_id)
            .copied()
            .unwrap_or(0)
    }

    pub fn main_token_last_claim_nonce(&self, beneficiary: &str) -> Option<u64> {
        self.state.main_token_claim_nonces.get(beneficiary).copied()
    }

    pub fn main_token_last_transfer_nonce(&self, from_account_id: &str) -> Option<u64> {
        self.state
            .main_token_transfer_nonces
            .get(from_account_id)
            .copied()
    }

    pub fn main_token_controller_last_nonce(&self, controller_account_id: &str) -> Option<u64> {
        self.state
            .main_token_controller_last_nonce(controller_account_id)
    }

    #[cfg(test)]
    pub(crate) fn set_chain_id_for_tests(&mut self, chain_id: impl Into<String>) {
        self.chain_resource_manifest.chain_id = chain_id.into();
    }

    pub fn bound_main_token_chain_id(&self) -> Option<&str> {
        if let Some(parent) = &self.bft_governance_parent {
            let scope_chain = parent.schedule.scope().chain_id.trim();
            if !scope_chain.is_empty() && !scope_chain.eq_ignore_ascii_case("unbound") {
                return Some(scope_chain);
            }
        }
        let manifest_chain = self.chain_resource_manifest.chain_id.trim();
        (!manifest_chain.is_empty() && !manifest_chain.eq_ignore_ascii_case("unbound"))
            .then_some(manifest_chain)
    }

    pub fn committed_tick_unix_ms(&self) -> Option<i64> {
        self.formal_execution_tick
            .as_ref()
            .map(|(ctx, _)| ctx.committed_at_unix_ms)
            .filter(|&ms| ms > 0)
            .or_else(|| {
                self.bft_governance_parent
                    .as_ref()
                    .and_then(|parent| parent.active_committed_unix_ms())
            })
    }

    pub fn main_token_scheduled_policy_update(
        &self,
        effective_epoch: u64,
    ) -> Option<&MainTokenScheduledPolicyUpdate> {
        self.state
            .main_token_scheduled_policy_updates
            .get(&effective_epoch)
    }

    pub fn main_token_node_points_bridge_record(
        &self,
        epoch_index: u64,
    ) -> Option<&MainTokenNodePointsBridgeEpochRecord> {
        self.state
            .main_token_node_points_bridge_records
            .get(&epoch_index)
    }

    pub fn main_token_treasury_distribution_record(
        &self,
        distribution_id: &str,
    ) -> Option<&MainTokenTreasuryDistributionRecord> {
        self.state
            .main_token_treasury_distribution_records
            .get(distribution_id)
    }

    pub fn restricted_starter_claim_liveops_pool_top_up_record(
        &self,
        top_up_id: &str,
    ) -> Option<&RestrictedStarterClaimLiveopsPoolTopUpRecord> {
        self.state
            .restricted_starter_claim_liveops_pool_top_up_records
            .get(top_up_id)
    }

    pub fn set_main_token_treasury_balance(
        &mut self,
        bucket_id: &str,
        amount: u128,
    ) -> Result<(), WorldError> {
        let bucket_id = bucket_id.trim();
        if bucket_id.is_empty() {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: "main token treasury bucket_id cannot be empty".to_string(),
            });
        }
        self.state
            .main_token_treasury_balances
            .insert(bucket_id.to_string(), amount);
        Ok(())
    }

    // ---------------------------------------------------------------------
    // Resource ledger
    // ---------------------------------------------------------------------

    pub fn resource_balance(&self, kind: ResourceKind) -> i64 {
        self.state.resources.get(&kind).copied().unwrap_or(0)
    }

    pub fn set_resource_balance(&mut self, kind: ResourceKind, amount: i64) {
        self.state.resources.insert(kind, amount);
    }

    pub fn adjust_resource_balance(
        &mut self,
        kind: ResourceKind,
        delta: i64,
    ) -> Result<i64, WorldError> {
        let entry = self.state.resources.entry(kind).or_insert(0);
        let next = entry
            .checked_add(delta)
            .ok_or_else(|| WorldError::ResourceBalanceInvalid {
                reason: format!(
                    "resource balance overflow: kind={kind:?} current={} delta={delta}",
                    *entry
                ),
            })?;
        *entry = next;
        Ok(*entry)
    }

    pub fn material_profile(&self, material_kind: &str) -> Option<&MaterialProfileV1> {
        self.state.material_profiles.get(material_kind)
    }

    pub fn product_profile(&self, product_id: &str) -> Option<&ProductProfileV1> {
        self.state.product_profiles.get(product_id)
    }

    pub fn recipe_profile(&self, recipe_id: &str) -> Option<&RecipeProfileV1> {
        self.state.recipe_profiles.get(recipe_id)
    }

    pub fn factory_profile(&self, factory_id: &str) -> Option<&FactoryProfileV1> {
        self.state.factory_profiles.get(factory_id)
    }

    pub fn upsert_material_profile(
        &mut self,
        profile: MaterialProfileV1,
    ) -> Result<(), WorldError> {
        if profile.kind.trim().is_empty() {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: "material profile kind cannot be empty".to_string(),
            });
        }
        if profile.tier == 0 {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: format!("material profile tier must be >= 1: {}", profile.kind),
            });
        }
        self.state
            .material_profiles
            .insert(profile.kind.clone(), profile);
        Ok(())
    }

    pub fn upsert_product_profile(&mut self, profile: ProductProfileV1) -> Result<(), WorldError> {
        if profile.product_id.trim().is_empty() {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: "product profile product_id cannot be empty".to_string(),
            });
        }
        self.state
            .product_profiles
            .insert(profile.product_id.clone(), profile);
        Ok(())
    }

    pub fn upsert_recipe_profile(&mut self, profile: RecipeProfileV1) -> Result<(), WorldError> {
        profile.validate_substitution_rules().map_err(|error| {
            WorldError::ResourceBalanceInvalid {
                reason: format!("invalid recipe substitution profile: {error}"),
            }
        })?;
        if profile.recipe_id.trim().is_empty() {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: "recipe profile recipe_id cannot be empty".to_string(),
            });
        }
        self.state
            .recipe_profiles
            .insert(profile.recipe_id.clone(), profile);
        Ok(())
    }

    pub fn upsert_factory_profile(&mut self, profile: FactoryProfileV1) -> Result<(), WorldError> {
        if profile.factory_id.trim().is_empty() {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: "factory profile factory_id cannot be empty".to_string(),
            });
        }
        if profile.tier == 0 {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: format!("factory profile tier must be >= 1: {}", profile.factory_id),
            });
        }
        if profile.recipe_slots == 0 {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: format!(
                    "factory profile recipe_slots must be > 0: {}",
                    profile.factory_id
                ),
            });
        }
        self.state
            .factory_profiles
            .insert(profile.factory_id.clone(), profile);
        Ok(())
    }

    pub fn material_balance(&self, material_kind: &str) -> i64 {
        self.ledger_material_balance(&MaterialLedgerId::world(), material_kind)
    }

    pub fn ledger_material_balance(
        &self,
        ledger_id: &MaterialLedgerId,
        material_kind: &str,
    ) -> i64 {
        self.state
            .material_ledgers
            .get(ledger_id)
            .and_then(|ledger| ledger.get(material_kind))
            .copied()
            .unwrap_or_default()
    }

    pub fn has_materials_in_ledger(
        &self,
        ledger_id: &MaterialLedgerId,
        consume: &[MaterialStack],
    ) -> bool {
        consume.iter().all(|stack| {
            stack.amount > 0
                && self.ledger_material_balance(ledger_id, stack.kind.as_str()) >= stack.amount
        })
    }

    pub fn ledger_material_stacks(&self, ledger_id: &MaterialLedgerId) -> Vec<MaterialStack> {
        self.state
            .material_ledgers
            .get(ledger_id)
            .map(|ledger| {
                ledger
                    .iter()
                    .filter(|(_, amount)| **amount > 0)
                    .map(|(kind, amount)| MaterialStack::new(kind.clone(), *amount))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn set_material_balance(
        &mut self,
        material_kind: impl Into<String>,
        amount: i64,
    ) -> Result<(), WorldError> {
        self.set_ledger_material_balance(MaterialLedgerId::world(), material_kind, amount)
    }

    pub fn set_ledger_material_balance(
        &mut self,
        ledger_id: MaterialLedgerId,
        material_kind: impl Into<String>,
        amount: i64,
    ) -> Result<(), WorldError> {
        if amount < 0 {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: format!("material balance must be >= 0, got {amount}"),
            });
        }
        let material_kind = material_kind.into();
        if material_kind.trim().is_empty() {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: "material kind cannot be empty".to_string(),
            });
        }
        let ledger = self.state.material_ledgers.entry(ledger_id).or_default();
        if amount == 0 {
            ledger.remove(&material_kind);
        } else {
            ledger.insert(material_kind, amount);
        }
        self.sync_compat_world_materials_cache();
        Ok(())
    }

    pub fn adjust_material_balance(
        &mut self,
        material_kind: impl Into<String>,
        delta: i64,
    ) -> Result<i64, WorldError> {
        self.adjust_ledger_material_balance(MaterialLedgerId::world(), material_kind, delta)
    }

    pub fn adjust_ledger_material_balance(
        &mut self,
        ledger_id: MaterialLedgerId,
        material_kind: impl Into<String>,
        delta: i64,
    ) -> Result<i64, WorldError> {
        let material_kind = material_kind.into();
        if material_kind.trim().is_empty() {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: "material kind cannot be empty".to_string(),
            });
        }
        let current = self.ledger_material_balance(&ledger_id, material_kind.as_str());
        let next =
            current
                .checked_add(delta)
                .ok_or_else(|| WorldError::ResourceBalanceInvalid {
                    reason: format!(
                        "material balance overflow: kind={} current={} delta={}",
                        material_kind, current, delta
                    ),
                })?;
        if next < 0 {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: format!(
                    "material balance cannot be negative: kind={} current={} delta={}",
                    material_kind, current, delta
                ),
            });
        }
        let ledger = self.state.material_ledgers.entry(ledger_id).or_default();
        if next == 0 {
            ledger.remove(&material_kind);
        } else {
            ledger.insert(material_kind, next);
        }
        self.sync_compat_world_materials_cache();
        Ok(next)
    }

    pub fn transfer_material_between_ledgers(
        &mut self,
        from_ledger: &MaterialLedgerId,
        to_ledger: &MaterialLedgerId,
        material_kind: &str,
        amount: i64,
    ) -> Result<(), WorldError> {
        if amount <= 0 {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: format!("material transfer amount must be > 0, got {amount}"),
            });
        }
        let destination_current = self.ledger_material_balance(to_ledger, material_kind);
        destination_current.checked_add(amount).ok_or_else(|| {
            WorldError::ResourceBalanceInvalid {
                reason: format!(
                    "material balance overflow: kind={} current={} delta={}",
                    material_kind, destination_current, amount
                ),
            }
        })?;
        self.adjust_ledger_material_balance(
            from_ledger.clone(),
            material_kind.to_string(),
            -amount,
        )?;
        self.adjust_ledger_material_balance(to_ledger.clone(), material_kind.to_string(), amount)?;
        Ok(())
    }

    pub(super) fn apply_rule_fee_settlement(
        &mut self,
        settlement: &crate::domains::monetary::StagedRuleFeeSettlement<'_>,
    ) -> Result<(), WorldError> {
        use super::transition::{RootInstallContext, SubsystemDelta};

        // Single authoritative RuleFee install site through RootInstallContext;
        // Stage 1 checks deficits and overflow before any canonical mutation.
        let delta = settlement.prepare_delta(&self.state.resources)?;
        delta.apply_infallible(&mut RootInstallContext::new(self));
        Ok(())
    }

    pub fn agent_resource_balance(
        &self,
        agent_id: &str,
        kind: ResourceKind,
    ) -> Result<i64, WorldError> {
        let cell = self
            .state
            .agents
            .get(agent_id)
            .ok_or_else(|| WorldError::AgentNotFound {
                agent_id: agent_id.to_string(),
            })?;
        Ok(cell.state.resources.get(kind))
    }

    pub fn set_agent_resource_balance(
        &mut self,
        agent_id: &str,
        kind: ResourceKind,
        amount: i64,
    ) -> Result<(), WorldError> {
        let cell =
            self.state
                .agents
                .get_mut(agent_id)
                .ok_or_else(|| WorldError::AgentNotFound {
                    agent_id: agent_id.to_string(),
                })?;
        cell.state
            .resources
            .set(kind, amount)
            .map_err(|err| WorldError::ResourceBalanceInvalid {
                reason: format!("set resource failed: {err:?}"),
            })
    }

    pub fn adjust_agent_resource_balance(
        &mut self,
        agent_id: &str,
        kind: ResourceKind,
        delta: i64,
    ) -> Result<i64, WorldError> {
        let cell =
            self.state
                .agents
                .get_mut(agent_id)
                .ok_or_else(|| WorldError::AgentNotFound {
                    agent_id: agent_id.to_string(),
                })?;
        if delta >= 0 {
            cell.state.resources.add(kind, delta).map_err(|err| {
                WorldError::ResourceBalanceInvalid {
                    reason: format!("add resource failed: {err:?}"),
                }
            })?;
        } else {
            let amount = delta.saturating_abs();
            cell.state
                .resources
                .remove(kind, amount)
                .map_err(|err| match err {
                    StockError::NegativeAmount { .. }
                    | StockError::Insufficient { .. }
                    | StockError::Overflow { .. } => WorldError::ResourceBalanceInvalid {
                        reason: format!("remove resource failed: {err:?}"),
                    },
                })?;
        }
        Ok(cell.state.resources.get(kind))
    }

    fn sync_compat_world_materials_cache(&mut self) {
        self.state.materials = self
            .state
            .material_ledgers
            .get(&MaterialLedgerId::world())
            .cloned()
            .unwrap_or_default();
    }
}

#[path = "resources_node_rewards.rs"]
mod node_rewards;
