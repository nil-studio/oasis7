//! Narrow borrowed read/write state projections decoupling publication and replay reducers from `WorldState`.
use oasis7_world_state_records::industry_records::{AgentLocationAuthorityV1, LocationAnchorV1};

use crate::node_points::EpochSettlementReport;
use crate::{
    AgentCell, AgentClaimState, AgentIntentV2, AllianceState, BootstrapFinalityKeyRotationRecordV1,
    BuiltFactoryLookup, CrisisState, DomainEvent, EconomicContractState,
    FinalityKeyRotationRecordV1, GOVERNANCE_IDENTITY_DEFAULT_MAX_VOTE_WEIGHT, GameplayPolicyState,
    GovernanceFinalitySignerRegistry, GovernanceIdentityProfileState, GovernanceIdentityStatus,
    GovernanceMainTokenControllerRegistry, GovernanceProposalState,
    GovernanceValidatorAdmissionRecord, GovernanceVoteState, GovernanceVoteWeightSnapshotState,
    MainTokenAccountBalance, MainTokenConfig, MainTokenEpochIssuanceRecord,
    MainTokenGenesisAllocationBucketState, MainTokenNodePointsBridgeEpochRecord,
    MainTokenScheduledPolicyUpdate, MainTokenSupplyState, MainTokenTreasuryDistributionRecord,
    MaterialLedgerId, MetaProgressState, NodeAssetBalance, NodeRewardMintRecord,
    OrganizationWorldView, ProtocolPowerReserve, REWARD_MINT_SIGNATURE_V1_PREFIX,
    REWARD_MINT_SIGNATURE_V2_PREFIX, RestrictedStarterClaimGrantState,
    RestrictedStarterClaimGrantStatus, RestrictedStarterClaimLiveopsPoolTopUpRecord,
    RewardAssetConfig, RewardSignatureGovernancePolicy, StarterOcClaimState, SystemOrderPoolBudget,
    WarState, WorldError, WorldTime, agent_claim_cap_for_tier, agent_claim_reputation_tier,
    reward_mint_signature_v1, verify_reward_mint_signature_v2,
};
use oasis7_agent_api::{MaterialProfileV1, world_action::ResourceKind};
use oasis7_world_state_owned_graph::{
    state::LastProductValidationState,
    world_rules::industrial::{HotIndustrialOrderMeter, IndustrialOrderMeter},
};
use oasis7_world_state_rules::{
    industrial_control::is_manufactured_agent_with_rules,
    world_rules::{
        WorldRulesStateV1, organization_alliance_event_protected_in_rules,
        organization_risk_frozen_in_rules,
    },
};
use std::{
    any::Any,
    collections::{BTreeMap, BTreeSet},
};

pub type Wave2AcquisitionReputationHook = fn(&dyn Any, &str, u64) -> Option<i64>;

#[derive(Clone, Copy)]
pub struct PublicationWorldView<'a> {
    pub world_rules: &'a Option<WorldRulesStateV1>,
    pub time: WorldTime,
    pub agents: &'a BTreeMap<String, AgentCell>,
    pub agent_intent_ledger: &'a BTreeMap<String, AgentIntentV2>,
    pub resources: &'a BTreeMap<ResourceKind, i64>,
    pub materials: &'a BTreeMap<String, i64>,
    pub material_ledgers: &'a BTreeMap<MaterialLedgerId, BTreeMap<String, i64>>,
    pub material_profiles: &'a BTreeMap<String, MaterialProfileV1>,
    pub pending_material_transits_len: usize,
    pub latest_product_validation: &'a Option<LastProductValidationState>,
    pub alliances: &'a BTreeMap<String, AllianceState>,
    pub data_access_permissions: &'a BTreeMap<String, BTreeSet<String>>,
    pub economic_contracts: &'a BTreeMap<String, EconomicContractState>,
    pub agent_claims: &'a BTreeMap<String, AgentClaimState>,
    pub agent_claim_acquisition_sequences: &'a BTreeMap<String, u64>,
    pub starter_oc_claims: &'a BTreeMap<String, StarterOcClaimState>,
    pub authenticated_collect_data_last_nonces: &'a BTreeMap<String, BTreeMap<String, u64>>,
    pub agent_claim_last_processed_epoch: u64,
    pub contract_pair_last_success_settled_at: &'a BTreeMap<String, WorldTime>,
    pub reputation_reward_window_started_at: &'a BTreeMap<String, WorldTime>,
    pub reputation_reward_window_accumulated: &'a BTreeMap<String, i64>,
    pub reputation_scores: &'a BTreeMap<String, i64>,
    pub wars: &'a BTreeMap<String, WarState>,
    pub governance_votes: &'a BTreeMap<String, GovernanceVoteState>,
    pub governance_proposals: &'a BTreeMap<String, GovernanceProposalState>,
    pub governance_identity_profiles: &'a BTreeMap<String, GovernanceIdentityProfileState>,
    pub crises: &'a BTreeMap<String, CrisisState>,
    pub meta_progress: &'a BTreeMap<String, MetaProgressState>,
    pub gameplay_policy: &'a GameplayPolicyState,
    pub governance_finality_signer_registry: Option<&'a GovernanceFinalitySignerRegistry>,
    pub agent_location_authorities: &'a BTreeMap<String, AgentLocationAuthorityV1>,
    pub location_anchors: &'a BTreeMap<String, LocationAnchorV1>,
    pub factories: &'a dyn BuiltFactoryLookup,
    pub retired_factory_ids: &'a BTreeSet<String>,
    pub main_token_config: &'a MainTokenConfig,
    pub main_token_supply: &'a MainTokenSupplyState,
    pub main_token_balances: &'a BTreeMap<String, MainTokenAccountBalance>,
    pub restricted_starter_claim_grants: &'a BTreeMap<String, RestrictedStarterClaimGrantState>,
    pub main_token_genesis_buckets: &'a BTreeMap<String, MainTokenGenesisAllocationBucketState>,
    pub main_token_epoch_issuance_records: &'a BTreeMap<u64, MainTokenEpochIssuanceRecord>,
    pub main_token_treasury_balances: &'a BTreeMap<String, u128>,
    pub main_token_claim_nonces: &'a BTreeMap<String, u64>,
    pub main_token_transfer_nonces: &'a BTreeMap<String, u64>,
    pub main_token_scheduled_policy_updates: &'a BTreeMap<u64, MainTokenScheduledPolicyUpdate>,
    pub main_token_node_points_bridge_records:
        &'a BTreeMap<u64, MainTokenNodePointsBridgeEpochRecord>,
    pub main_token_treasury_distribution_records:
        &'a BTreeMap<String, MainTokenTreasuryDistributionRecord>,
    pub restricted_starter_claim_liveops_pool_top_up_records:
        &'a BTreeMap<String, RestrictedStarterClaimLiveopsPoolTopUpRecord>,
    pub reward_asset_config: &'a RewardAssetConfig,
    pub node_asset_balances: &'a BTreeMap<String, NodeAssetBalance>,
    pub protocol_power_reserve: &'a ProtocolPowerReserve,
    pub reward_mint_records: &'a Vec<NodeRewardMintRecord>,
    pub node_redeem_nonces: &'a BTreeMap<String, u64>,
    pub system_order_pool_budgets: &'a BTreeMap<u64, SystemOrderPoolBudget>,
    pub node_identity_bindings: &'a BTreeMap<String, String>,
    pub node_main_token_account_bindings: &'a BTreeMap<String, String>,
    pub governance_validator_admissions: &'a BTreeMap<String, GovernanceValidatorAdmissionRecord>,
    pub governance_finality_key_rotations: &'a BTreeMap<String, FinalityKeyRotationRecordV1>,
    pub governance_bootstrap_finality_key_rotations:
        &'a BTreeMap<String, BootstrapFinalityKeyRotationRecordV1>,
    pub governance_main_token_controller_registry:
        &'a Option<GovernanceMainTokenControllerRegistry>,
    pub governance_authorization_nonces: &'a BTreeMap<String, u64>,
    pub reward_signature_governance_policy: &'a RewardSignatureGovernancePolicy,
    pub host_world: Option<&'a dyn Any>,
    pub wave2_acquisition_reputation_hook: Option<Wave2AcquisitionReputationHook>,
}

pub trait AsPublicationWorldView {
    fn as_publication_world_view(&self) -> PublicationWorldView<'_>;
}

impl AsPublicationWorldView for PublicationWorldView<'_> {
    fn as_publication_world_view(&self) -> PublicationWorldView<'_> {
        *self
    }
}

impl<T: AsPublicationWorldView + ?Sized> AsPublicationWorldView for &T {
    fn as_publication_world_view(&self) -> PublicationWorldView<'_> {
        (**self).as_publication_world_view()
    }
}

impl<'a> From<PublicationWorldView<'a>> for OrganizationWorldView<'a> {
    fn from(view: PublicationWorldView<'a>) -> Self {
        Self {
            time: view.time,
            agents: view.agents,
            alliances: view.alliances,
            economic_contracts: view.economic_contracts,
            governance_proposals: view.governance_proposals,
            material_ledgers: view.material_ledgers,
            gameplay_policy: view.gameplay_policy,
            agent_claim_acquisition_sequences: view.agent_claim_acquisition_sequences,
            agent_claims: view.agent_claims,
            starter_oc_claims: view.starter_oc_claims,
            governance_finality_signer_registry: view.governance_finality_signer_registry,
            node_identity_bindings: view.node_identity_bindings,
            agent_location_authorities: view.agent_location_authorities,
            location_anchors: view.location_anchors,
            factories: view.factories,
            retired_factory_ids: view.retired_factory_ids,
            world_rules: view.world_rules.as_ref(),
            host_world: view.host_world,
        }
    }
}

impl<'a> From<&PublicationWorldView<'a>> for OrganizationWorldView<'a> {
    fn from(view: &PublicationWorldView<'a>) -> Self {
        (*view).into()
    }
}

pub struct PublicationWorldMut<'a> {
    pub world_rules: &'a mut Option<WorldRulesStateV1>,
    pub agents: &'a mut BTreeMap<String, AgentCell>,
    pub agent_intent_ledger: &'a mut BTreeMap<String, AgentIntentV2>,
    pub resources: &'a mut BTreeMap<ResourceKind, i64>,
    pub materials: &'a mut BTreeMap<String, i64>,
    pub material_ledgers: &'a mut BTreeMap<MaterialLedgerId, BTreeMap<String, i64>>,
    pub latest_product_validation: &'a mut Option<LastProductValidationState>,
    pub alliances: &'a mut BTreeMap<String, AllianceState>,
    pub data_access_permissions: &'a mut BTreeMap<String, BTreeSet<String>>,
    pub economic_contracts: &'a mut BTreeMap<String, EconomicContractState>,
    pub agent_claims: &'a mut BTreeMap<String, AgentClaimState>,
    pub agent_claim_acquisition_sequences: &'a mut BTreeMap<String, u64>,
    pub starter_oc_claims: &'a mut BTreeMap<String, StarterOcClaimState>,
    pub authenticated_collect_data_last_nonces: &'a mut BTreeMap<String, BTreeMap<String, u64>>,
    pub agent_claim_last_processed_epoch: &'a mut u64,
    pub contract_pair_last_success_settled_at: &'a mut BTreeMap<String, WorldTime>,
    pub reputation_reward_window_started_at: &'a mut BTreeMap<String, WorldTime>,
    pub reputation_reward_window_accumulated: &'a mut BTreeMap<String, i64>,
    pub reputation_scores: &'a mut BTreeMap<String, i64>,
    pub wars: &'a mut BTreeMap<String, WarState>,
    pub governance_votes: &'a mut BTreeMap<String, GovernanceVoteState>,
    pub governance_proposals: &'a mut BTreeMap<String, GovernanceProposalState>,
    pub crises: &'a mut BTreeMap<String, CrisisState>,
    pub meta_progress: &'a mut BTreeMap<String, MetaProgressState>,
    pub main_token_supply: &'a mut MainTokenSupplyState,
    pub main_token_balances: &'a mut BTreeMap<String, MainTokenAccountBalance>,
    pub restricted_starter_claim_grants: &'a mut BTreeMap<String, RestrictedStarterClaimGrantState>,
    pub main_token_genesis_buckets: &'a mut BTreeMap<String, MainTokenGenesisAllocationBucketState>,
    pub main_token_epoch_issuance_records: &'a mut BTreeMap<u64, MainTokenEpochIssuanceRecord>,
    pub main_token_treasury_balances: &'a mut BTreeMap<String, u128>,
    pub main_token_claim_nonces: &'a mut BTreeMap<String, u64>,
    pub main_token_transfer_nonces: &'a mut BTreeMap<String, u64>,
    pub main_token_scheduled_policy_updates: &'a mut BTreeMap<u64, MainTokenScheduledPolicyUpdate>,
    pub main_token_node_points_bridge_records:
        &'a mut BTreeMap<u64, MainTokenNodePointsBridgeEpochRecord>,
    pub main_token_treasury_distribution_records:
        &'a mut BTreeMap<String, MainTokenTreasuryDistributionRecord>,
    pub restricted_starter_claim_liveops_pool_top_up_records:
        &'a mut BTreeMap<String, RestrictedStarterClaimLiveopsPoolTopUpRecord>,
    pub node_asset_balances: &'a mut BTreeMap<String, NodeAssetBalance>,
    pub protocol_power_reserve: &'a mut ProtocolPowerReserve,
    pub reward_mint_records: &'a mut Vec<NodeRewardMintRecord>,
    pub node_redeem_nonces: &'a mut BTreeMap<String, u64>,
    pub system_order_pool_budgets: &'a mut BTreeMap<u64, SystemOrderPoolBudget>,
    pub node_identity_bindings: &'a mut BTreeMap<String, String>,
    pub node_main_token_account_bindings: &'a mut BTreeMap<String, String>,
    pub governance_validator_admissions:
        &'a mut BTreeMap<String, GovernanceValidatorAdmissionRecord>,
    pub governance_finality_key_rotations: &'a mut BTreeMap<String, FinalityKeyRotationRecordV1>,
    pub governance_bootstrap_finality_key_rotations:
        &'a mut BTreeMap<String, BootstrapFinalityKeyRotationRecordV1>,
    pub governance_main_token_controller_registry:
        &'a mut Option<GovernanceMainTokenControllerRegistry>,
    pub governance_authorization_nonces: &'a mut BTreeMap<String, u64>,
}

pub trait AsPublicationWorldMut {
    fn as_publication_world_mut(&mut self) -> PublicationWorldMut<'_>;
}

impl<'a> PublicationWorldView<'a> {
    pub fn is_manufactured_agent(&self, agent: &str) -> bool {
        is_manufactured_agent_with_rules(self.world_rules.as_ref(), agent, &mut |_, _| {
            Ok::<_, std::convert::Infallible>(())
        })
        .unwrap_or(false)
    }

    pub fn is_ordinary_starter_supplier(&self, agent_id: &str) -> bool {
        let Some(rules) = self.world_rules.as_ref() else {
            return false;
        };
        rules
            .ordinary_starter
            .offers
            .values()
            .any(|offer| offer.supplier_agent_id == agent_id)
    }

    pub fn organization_risk_frozen(&self, id: &str) -> bool {
        organization_risk_frozen_in_rules(self.world_rules.as_ref(), id)
    }

    pub fn organization_alliance_event_protected(&self, event: &DomainEvent) -> bool {
        organization_alliance_event_protected_in_rules(self.world_rules.as_ref(), event)
    }

    pub fn resolve_bound_starter_owner_account_id(
        &self,
        agent_id: &str,
    ) -> Result<Option<String>, String> {
        let Some(starter) = self.starter_oc_claims.get(agent_id) else {
            return Ok(None);
        };
        starter.canonical_owner_account_id()
    }

    pub fn effective_claim_acquisition_reputation_score_at(
        &self,
        agent_id: &str,
        eval_tick: u64,
    ) -> i64 {
        if let (Some(host), Some(hook)) = (self.host_world, self.wave2_acquisition_reputation_hook)
            && let Some(score) = hook(host, agent_id, eval_tick)
        {
            return score;
        }
        self.reputation_scores.get(agent_id).copied().unwrap_or(0)
    }

    pub fn governance_identity_snapshot_for_agent(
        &self,
        agent_id: &str,
        snapshot_tick: WorldTime,
    ) -> GovernanceVoteWeightSnapshotState {
        let reputation_score = self.reputation_scores.get(agent_id).copied().unwrap_or(0);
        if let Some(profile) = self.governance_identity_profiles.get(agent_id) {
            let vote_weight_cap =
                governance_vote_weight_cap_from_profile(reputation_score, profile, snapshot_tick);
            return GovernanceVoteWeightSnapshotState {
                agent_id: agent_id.to_string(),
                reputation_score,
                stake_locked: profile.stake_locked,
                status: profile.status,
                vote_weight_cap,
            };
        }
        GovernanceVoteWeightSnapshotState {
            agent_id: agent_id.to_string(),
            reputation_score,
            stake_locked: 0,
            status: GovernanceIdentityStatus::Active,
            vote_weight_cap: GOVERNANCE_IDENTITY_DEFAULT_MAX_VOTE_WEIGHT,
        }
    }
}

pub fn integer_sqrt_u64(value: u64) -> u64 {
    if value < 2 {
        return value;
    }
    let mut x0 = value;
    let mut x1 = value.div_ceil(2);
    while x1 < x0 {
        x0 = x1;
        x1 = (x0 + value / x0) / 2;
    }
    x0
}

fn governance_vote_weight_cap_from_profile(
    reputation_score: i64,
    profile: &GovernanceIdentityProfileState,
    snapshot_tick: WorldTime,
) -> u32 {
    if profile.status != GovernanceIdentityStatus::Active
        || snapshot_tick < profile.warmup_until_tick
    {
        return 0;
    }
    let stake_component = integer_sqrt_u64(profile.stake_locked);
    let reputation_component = reputation_score.max(0).saturating_div(10) as u64;
    stake_component
        .saturating_add(reputation_component)
        .max(1)
        .min(u64::from(GOVERNANCE_IDENTITY_DEFAULT_MAX_VOTE_WEIGHT)) as u32
}

pub fn economic_contract_pair_key(left_agent_id: &str, right_agent_id: &str) -> String {
    if left_agent_id <= right_agent_id {
        format!("{left_agent_id}|{right_agent_id}")
    } else {
        format!("{right_agent_id}|{left_agent_id}")
    }
}

fn invalid_rule(reason: &str) -> WorldError {
    WorldError::ResourceBalanceInvalid {
        reason: reason.to_string(),
    }
}

pub fn manufacturing_reserved_targets(
    state: &impl AsPublicationWorldView,
    owner: &str,
) -> BTreeSet<String> {
    let state = state.as_publication_world_view();
    state
        .world_rules
        .as_ref()
        .into_iter()
        .flat_map(|r| r.agent_orders.values())
        .filter(|o| o.owner_id == owner && !o.is_terminal())
        .map(|o| o.target_agent_id.clone())
        .collect()
}

pub fn manufacturing_existing_targets(
    state: &impl AsPublicationWorldView,
    owner: &str,
) -> Result<BTreeSet<String>, WorldError> {
    let state = state.as_publication_world_view();
    let mut meter = HotIndustrialOrderMeter;
    if !state.agents.contains_key(owner) {
        return Err(invalid_rule("primary_bound_agent_missing"));
    }
    let Some(root) = state.starter_oc_claims.get(owner) else {
        return Err(invalid_rule("primary_bound_agent_required"));
    };
    if !meter.text_eq(&root.agent_id, owner)?
        || root.player_id.is_empty()
        || root.public_key.as_ref().is_none_or(String::is_empty)
    {
        return Err(invalid_rule("primary_owner_source_unavailable"));
    }
    let mut targets = BTreeSet::from([owner.to_string()]);
    targets.extend(
        state
            .agent_claims
            .values()
            .filter(|c| c.claim_owner_id == owner)
            .map(|c| c.target_agent_id.clone()),
    );
    Ok(targets)
}

pub fn manufacturing_capacity_guard_at(
    state: &impl AsPublicationWorldView,
    owner: &str,
    target: Option<&str>,
    new_order: bool,
    eval_tick: WorldTime,
) -> Result<(), WorldError> {
    let view = state.as_publication_world_view();
    let mut set = manufacturing_existing_targets(&view, owner)?;
    let creates_new_identity = new_order || target.is_some_and(|id| !set.contains(id));
    set.extend(manufacturing_reserved_targets(&view, owner));
    if let Some(target) = target {
        set.insert(target.into());
    }
    let count = set.len() + usize::from(new_order);
    let tier = agent_claim_reputation_tier(
        view.effective_claim_acquisition_reputation_score_at(owner, eval_tick),
    );
    if creates_new_identity && count > usize::from(agent_claim_cap_for_tier(tier)) {
        return Err(invalid_rule("manufacturing_acquisition_cap"));
    }
    Ok(())
}

pub fn verify_reward_mint_record_signature_with_state(
    state: &impl AsPublicationWorldView,
    record: &NodeRewardMintRecord,
) -> Result<(), String> {
    let state = state.as_publication_world_view();
    let signer_public_key = state
        .node_identity_bindings
        .get(record.signer_node_id.as_str())
        .map(String::as_str)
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
        if !state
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
        if expected_signature != record.signature {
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

pub fn ensure_system_order_budget_caps_for_epoch(
    report: &EpochSettlementReport,
    budget: &mut SystemOrderPoolBudget,
) {
    if !budget.node_credit_caps.is_empty()
        || budget.total_credit_budget == 0
        || report.settlements.is_empty()
    {
        return;
    }
    let total_awarded_points: u64 = report.settlements.iter().map(|s| s.awarded_points).sum();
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
    let remainder = budget.total_credit_budget.saturating_sub(distributed);
    if remainder == 0 {
        return;
    }
    let mut ranked = report
        .settlements
        .iter()
        .map(|s| (s.node_id.as_str(), s.awarded_points))
        .collect::<Vec<_>>();
    ranked.sort_by(|(a_id, a_pts), (b_id, b_pts)| b_pts.cmp(a_pts).then_with(|| a_id.cmp(b_id)));
    let rounds = remainder / ranked.len() as u64;
    let prefix = remainder % ranked.len() as u64;
    for (i, (id, _)) in ranked.into_iter().enumerate() {
        if let Some(cap) = budget.node_credit_caps.get_mut(id) {
            *cap = cap
                .saturating_add(rounds)
                .saturating_add(u64::from((i as u64) < prefix));
        }
    }
}

pub mod main_token_helpers {
    use super::*;
    use crate::events::MainTokenFeeKind;
    use crate::main_token::{
        MAIN_TOKEN_TREASURY_BUCKET_GAS_FEE, MAIN_TOKEN_TREASURY_BUCKET_MODULE_FEE,
        MAIN_TOKEN_TREASURY_BUCKET_SLASH,
    };

    pub fn add_main_token_treasury_balance(
        balances: &mut BTreeMap<String, u128>,
        bucket_id: &str,
        amount: u128,
    ) -> Result<(), WorldError> {
        let next = balances
            .get(bucket_id)
            .copied()
            .unwrap_or(0)
            .checked_add(amount)
            .ok_or_else(|| WorldError::ResourceBalanceInvalid {
                reason: format!(
                    "main token treasury balance overflow: bucket={} amount={}",
                    bucket_id, amount
                ),
            })?;
        balances.insert(bucket_id.to_string(), next);
        Ok(())
    }

    pub fn debit_main_token_treasury_balance(
        balances: &mut BTreeMap<String, u128>,
        bucket_id: &str,
        amount: u128,
    ) -> Result<(), WorldError> {
        let current = balances.get(bucket_id).copied().unwrap_or(0);
        if current < amount {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: format!(
                    "main token treasury insufficient: bucket={} balance={} amount={}",
                    bucket_id, current, amount
                ),
            });
        }
        balances.insert(bucket_id.to_string(), current - amount);
        Ok(())
    }

    pub fn debit_main_token_restricted_starter_claim_balance(
        balances: &mut BTreeMap<String, MainTokenAccountBalance>,
        account_id: &str,
        amount: u128,
    ) -> Result<(), WorldError> {
        let Some(account) = balances.get_mut(account_id) else {
            if amount == 0 {
                return Ok(());
            }
            return Err(WorldError::ResourceBalanceInvalid {
                reason: format!("restricted grant account not found: {account_id}"),
            });
        };
        if account.restricted_starter_claim_balance < amount {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: format!(
                    "restricted grant balance insufficient: account={} balance={} amount={}",
                    account_id, account.restricted_starter_claim_balance, amount
                ),
            });
        }
        account.restricted_starter_claim_balance -= amount;
        Ok(())
    }

    pub fn restricted_starter_claim_grant_can_be_inserted(
        state: &impl AsPublicationWorldView,
        beneficiary_account_id: &str,
    ) -> bool {
        let state = state.as_publication_world_view();
        let Some(grant) = state
            .restricted_starter_claim_grants
            .get(beneficiary_account_id)
        else {
            return true;
        };
        if grant.status == RestrictedStarterClaimGrantStatus::Issued {
            return false;
        }
        let restricted_balance = state
            .main_token_balances
            .get(beneficiary_account_id)
            .map(|balance| balance.restricted_starter_claim_balance)
            .unwrap_or(0);
        let locked_restricted = state
            .agent_claims
            .values()
            .filter(|claim| {
                claim
                    .owner_account_id
                    .as_deref()
                    .unwrap_or(claim.claim_owner_id.as_str())
                    == beneficiary_account_id
            })
            .fold(0_u128, |acc, claim| {
                acc.saturating_add(claim.claim_bond_locked_restricted_amount)
            });
        restricted_balance == 0 && locked_restricted == 0
    }

    pub fn main_token_fee_treasury_bucket(fee_kind: MainTokenFeeKind) -> &'static str {
        match fee_kind {
            MainTokenFeeKind::GasBaseFee => MAIN_TOKEN_TREASURY_BUCKET_GAS_FEE,
            MainTokenFeeKind::SlashPenalty => MAIN_TOKEN_TREASURY_BUCKET_SLASH,
            MainTokenFeeKind::ModuleFee => MAIN_TOKEN_TREASURY_BUCKET_MODULE_FEE,
        }
    }
}
