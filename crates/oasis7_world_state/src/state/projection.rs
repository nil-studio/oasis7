mod governance;
mod industrial_terminal;
mod tick_alliances;
mod tick_contracts;
mod tick_factory_builds;
mod tick_governance_votes;
mod tick_material_replay;
mod tick_modules;
mod tick_organization_membership;
pub(crate) use tick_organization_membership::Overlay as RuleOverlay;
mod tick_recipe;
mod tick_war;
mod validation_history;
use super::body_projection::AgentMapProjection;
pub use super::body_projection::BodyOverlay;
use super::formal_retention_projection::{base_field_count, serialize_prefix};
use super::governance_identity_projection::{
    GovernanceIdentityProfileMapProjection, GovernanceIdentityProfileOverlay,
};
use super::module_admission_freeze::serialize_module_instance_projection;
use super::module_release_transition::ReleaseMapProjection;
use super::*;
use oasis7_agent_api::world_entity::ModuleVisualEntity;
use serde::Serialize;
use serde::ser::SerializeStruct;
// dark: #8600 supplies selected native module maps.
pub use claims::{TickClaimFields, TickClaimTokenFields, TickRestrictedRows};
pub use tick_alliances::TickAllianceRows;
pub use tick_contracts::TickContractFields;
pub use tick_factory_builds::TickFactoryBuildFields;
pub use tick_governance_votes::TickVoteRow;
pub use tick_material_replay::TickIndustryRow as TickPaidRow;
pub type TickPendingRecipeJobs<'a> = BTreeMap<ActionId, &'a RecipeJobState>;
pub use tick_material_replay::{
    TickIndustryEdits, TickIndustryRow, TickMaterialCellEdit, TickMaterialLedgerEdits,
    TickMaterialReplayFields,
};
pub use tick_modules::{TickMarket, TickMarketBook, TickModuleStateFields};
pub use tick_organization_membership::{
    TickActivityContracts, TickMembershipBinding, TickMembershipInterval, TickMembershipMember,
    TickOrganizationMembership, TickOrganizationMembershipRow, TickOrganizationSettlement,
    TickRuleDebits,
};
pub use tick_recipe::TickRecipeFields;
pub use tick_war::TickWarFields;
type TickDataPermissionEdit<'a> = (&'a str, Option<&'a BTreeSet<String>>);

type TickCollectDataNonceEdit<'a> = (&'a str, Option<&'a BTreeMap<String, u64>>);

/// Independent edits to the two maps shared with the economy data overlay.
#[derive(Clone, Copy)]
pub(super) struct TickDataFields<'a> {
    nonces: Option<&'a [TickCollectDataNonceEdit<'a>]>,
    permissions: Option<&'a [TickDataPermissionEdit<'a>]>,
}

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct TickRecipes<'a> {
    pending: Option<&'a TickPendingRecipeJobs<'a>>,
    validation: Option<&'a TickValidationHistory>,
    fields: Option<TickRecipeFields<'a>>,
}

/// Per-job replacement lists, with every unchanged job borrowed from the owner.
#[derive(Debug, Default)]
pub struct TickValidationHistory {
    pub receipts: BTreeMap<ActionId, TickPaidRow<Vec<ProductValidationReceiptV1>>>,
    pub attempts: BTreeMap<ActionId, TickPaidRow<Vec<ProductValidationAttemptV1>>>,
}

mod tick_gameplay_proposals;
pub use tick_gameplay_proposals::{TickGameplayFinalization, TickGameplayProposals};
type CrisisEdit<'a> = (&'a str, Option<&'a crate::gameplay_state::CrisisState>);
/// Borrowed typed overlays preserving canonical serialization.
#[derive(Debug)]
pub struct WorldStateProjection<'a> {
    state: &'a WorldState,
    world_rule_overlay: Option<&'a crate::world_rules::PreparedWorldRule>,
    body_overlay: Option<BodyOverlay>,
    command_overlay: Option<CommandStateOverlay<'a>>,
    tick_overlay: Option<TickStateOverlay<'a>>,
    tick_module_fields: Option<TickModuleStateFields<'a>>,
    tick_contract_fields: Option<TickContractFields<'a>>,
    tick_data_permissions: Option<&'a [TickDataPermissionEdit<'a>]>,
    tick_collect_data_nonces: Option<&'a [TickCollectDataNonceEdit<'a>]>,
    tick_rule_debits: Option<&'a TickRuleDebits<'a>>,
    tick_organization_membership: Option<&'a TickOrganizationMembership<'a>>,
    tick_gameplay_policy: Option<TickGameplayPolicy<'a>>,
    tick_claim_fields: Option<TickClaimFields<'a>>,
    tick_claim_tokens: Option<TickClaimTokenFields<'a>>,
    tick_votes: Option<&'a [TickVoteRow<'a>]>,
    tick_crises: Option<&'a [CrisisEdit<'a>]>,
    tick_gameplay_proposals: Option<TickGameplayProposals<'a>>,
    tick_material_replay: Option<TickMaterialReplayFields<'a>>,
    tick_factory_builds: Option<TickFactoryBuildFields<'a>>,
    tick_recipes: Option<TickRecipes<'a>>,
    tick_wars: Option<TickWarFields<'a>>,
    tick_alliances: Option<TickAllianceRows<'a>>,
    tick_product_validation: Option<&'a LastProductValidationState>,
    tick_meta_progress: Option<&'a [(&'a str, &'a MetaProgressState)]>,
    command_agent_resources: Option<&'a BTreeMap<String, CommandAgentResourceUpdate>>,
    module_visual_entities_overlay:
        Option<&'a BTreeMap<String, ModuleVisualEntity>>,
    module_instance_overlay: Option<&'a module_instance_transition::PreparedModuleInstance>,
    module_release_overlay: Option<&'a module_release_transition::PreparedModuleRelease>,
    module_marketplace_overlay:
        Option<&'a module_marketplace_transition::PreparedModuleMarketplace>,
    governance_identity_profile_overlay: Option<GovernanceIdentityProfileOverlay>,
    governance_registry_overlay: Option<
        &'a crate::world::governance_registry_publication::PreparedGovernanceRegistryEvent,
    >,
    agent_intent_overlay:
        Option<&'a crate::world::agent_intent_publication::PreparedAgentIntent>,
    economy_data_overlay:
        Option<&'a crate::world::economy_data_publication::PreparedEconomyDataEvent>,
    economic_contract_overlay: Option<
        &'a crate::world::economic_contract_publication::PreparedEconomicContractEvent,
    >,
    alliance_war_overlay: Option<&'a crate::world::alliance_war_publication::PreparedAllianceWarEvent>,
    governance_meta_overlay: Option<&'a crate::world::governance_meta_publication::PreparedGovernanceMetaEvent>,
    core_policy_overlay: Option<&'a super::core_policy_transition::PreparedCorePolicyEvent>,
    pub industry_overlay: Option<&'a super::industry_transition::PreparedIndustryEvent>,
    power_redemption_overlay: Option<
        &'a crate::world::power_redemption_publication::PreparedPowerRedemptionEvent,
    >,
    node_points_settlement_overlay: Option<
        &'a crate::world::node_points_settlement_publication::PreparedNodePointsSettlement,
    >,
    main_token_monetary_overlay: Option<
        &'a crate::world::main_token_monetary_publication::PreparedMainTokenMonetaryEvent,
    >,
    main_token_governance_monetary_overlay: Option<
        &'a crate::world::main_token_governance_monetary_publication::PreparedMainTokenGovernanceMonetaryEvent,
    >,
    main_token_restricted_claim_overlay: Option<
        &'a crate::world::main_token_restricted_claim_publication::PreparedMainTokenRestrictedClaimEvent,
    >,
    starter_oc_claim_overlay: Option<
        &'a crate::world::starter_oc_claim_publication::PreparedStarterOcClaimed,
    >,
    agent_claim_light_lifecycle_overlay: Option<
        &'a crate::world::agent_claim_light_lifecycle_publication::PreparedAgentClaimLightLifecycle,
    >,
    agent_claim_economic_overlay: Option<&'a crate::world::agent_claim_economic_publication::PreparedAgentClaimEconomic>,
    agent_claim_terminal_overlay: Option<&'a crate::world::agent_claim_terminal_publication::PreparedAgentClaimTerminal>,
    product_validation_delivery_cursor: Option<&'a ProductValidationDeliveryCursor>,
    industry_history_overlay: Option<&'a super::industry_history_transition::PreparedIndustryHistoryEvent>,
}

impl<'a> WorldStateProjection<'a> {
    pub fn with_world_rule_overlay(
        mut self,
        overlay: &'a crate::world_rules::PreparedWorldRule,
    ) -> Self {
        self.world_rule_overlay = Some(overlay);
        self.agent_claim_economic_overlay = overlay.claim.as_ref();
        self.industry_overlay = overlay.industry.as_ref();
        self
    }
    pub fn borrowed(state: &'a WorldState) -> Self {
        Self {
            state,
            world_rule_overlay: None,
            body_overlay: None,
            command_overlay: None,
            tick_overlay: None,
            tick_module_fields: None,
            tick_contract_fields: None,
            tick_data_permissions: None,
            tick_collect_data_nonces: None,
            tick_rule_debits: None,
            tick_organization_membership: None,
            tick_gameplay_policy: None,
            tick_claim_fields: None,
            tick_claim_tokens: None,
            tick_votes: None,
            tick_crises: None,
            tick_gameplay_proposals: None,
            tick_material_replay: None,
            tick_factory_builds: None,
            tick_recipes: None,
            tick_wars: None,
            tick_alliances: None,
            tick_product_validation: None,
            tick_meta_progress: None,
            command_agent_resources: None,
            module_visual_entities_overlay: None,
            module_instance_overlay: None,
            module_release_overlay: None,
            module_marketplace_overlay: None,
            governance_identity_profile_overlay: None,
            governance_registry_overlay: None,
            agent_intent_overlay: None,
            economy_data_overlay: None,
            economic_contract_overlay: None,
            alliance_war_overlay: None,
            governance_meta_overlay: None,
            core_policy_overlay: None,
            industry_overlay: None,
            power_redemption_overlay: None,
            node_points_settlement_overlay: None,
            main_token_monetary_overlay: None,
            main_token_governance_monetary_overlay: None,
            main_token_restricted_claim_overlay: None,
            starter_oc_claim_overlay: None,
            agent_claim_light_lifecycle_overlay: None,
            agent_claim_economic_overlay: None,
            agent_claim_terminal_overlay: None,
            product_validation_delivery_cursor: None,
            industry_history_overlay: None,
        }
    }

    pub fn with_industry_history_overlay(
        mut self,
        overlay: &'a super::industry_history_transition::PreparedIndustryHistoryEvent,
    ) -> Self {
        self.industry_history_overlay = Some(overlay);
        self
    }

    pub fn with_governance_registry_overlay(
        mut self,
        overlay: &'a crate::world::governance_registry_publication::PreparedGovernanceRegistryEvent,
    ) -> Self {
        self.governance_registry_overlay = Some(overlay);
        self
    }

    pub fn with_agent_intent_overlay(
        mut self,
        overlay: &'a crate::world::agent_intent_publication::PreparedAgentIntent,
    ) -> Self {
        self.agent_intent_overlay = Some(overlay);
        self
    }

    pub fn with_economy_data_overlay(
        mut self,
        overlay: &'a crate::world::economy_data_publication::PreparedEconomyDataEvent,
    ) -> Self {
        self.economy_data_overlay = Some(overlay);
        self
    }

    pub fn with_economic_contract_overlay(
        mut self,
        overlay: &'a crate::world::economic_contract_publication::PreparedEconomicContractEvent,
    ) -> Self {
        self.economic_contract_overlay = Some(overlay);
        self
    }

    pub fn with_alliance_war_overlay(
        mut self,
        overlay: &'a crate::world::alliance_war_publication::PreparedAllianceWarEvent,
    ) -> Self {
        self.alliance_war_overlay = Some(overlay);
        self
    }
    pub fn with_governance_meta_overlay(
        mut self,
        overlay: &'a crate::world::governance_meta_publication::PreparedGovernanceMetaEvent,
    ) -> Self {
        self.governance_meta_overlay = Some(overlay);
        self
    }
    pub fn with_core_policy_overlay(
        mut self,
        overlay: &'a super::core_policy_transition::PreparedCorePolicyEvent,
    ) -> Self {
        self.core_policy_overlay = Some(overlay);
        self
    }
    pub fn with_power_redemption_overlay(
        mut self,
        overlay: &'a crate::world::power_redemption_publication::PreparedPowerRedemptionEvent,
    ) -> Self {
        self.power_redemption_overlay = Some(overlay);
        self
    }

    pub fn with_node_points_settlement_overlay(
        mut self,
        overlay: &'a crate::world::node_points_settlement_publication::PreparedNodePointsSettlement,
    ) -> Self {
        self.node_points_settlement_overlay = Some(overlay);
        self
    }

    pub fn with_main_token_monetary_overlay(
        mut self,
        overlay: &'a crate::world::main_token_monetary_publication::PreparedMainTokenMonetaryEvent,
    ) -> Self {
        self.main_token_monetary_overlay = Some(overlay);
        self
    }

    pub fn with_main_token_governance_monetary_overlay(
        mut self,
        overlay: &'a crate::world::main_token_governance_monetary_publication::PreparedMainTokenGovernanceMonetaryEvent,
    ) -> Self {
        self.main_token_governance_monetary_overlay = Some(overlay);
        self
    }

    pub fn with_main_token_restricted_claim_overlay(
        mut self,
        overlay: &'a crate::world::main_token_restricted_claim_publication::PreparedMainTokenRestrictedClaimEvent,
    ) -> Self {
        self.main_token_restricted_claim_overlay = Some(overlay);
        self
    }

    pub fn with_body_overlay(mut self, body_overlay: BodyOverlay) -> Self {
        self.body_overlay = Some(body_overlay);
        self
    }

    pub fn with_product_validation_delivery_cursor(
        mut self,
        cursor: &'a ProductValidationDeliveryCursor,
    ) -> Self {
        self.product_validation_delivery_cursor = Some(cursor);
        self
    }

    pub fn with_module_instance_overlay(
        mut self,
        overlay: &'a module_instance_transition::PreparedModuleInstance,
    ) -> Self {
        self.module_instance_overlay = Some(overlay);
        self
    }

    pub fn with_module_release_overlay(
        mut self,
        overlay: &'a module_release_transition::PreparedModuleRelease,
    ) -> Self {
        self.module_release_overlay = Some(overlay);
        self
    }

    pub fn with_module_marketplace_overlay(
        mut self,
        overlay: &'a module_marketplace_transition::PreparedModuleMarketplace,
    ) -> Self {
        self.module_marketplace_overlay = Some(overlay);
        self
    }

    pub fn with_command_agent_resources(
        mut self,
        updates: &'a BTreeMap<String, CommandAgentResourceUpdate>,
    ) -> Self {
        self.command_agent_resources = Some(updates);
        self
    }

    fn tick_data_fields(&self) -> Option<TickDataFields<'a>> {
        if self.tick_collect_data_nonces.is_none() && self.tick_data_permissions.is_none() {
            return None;
        }
        Some(TickDataFields {
            nonces: self.tick_collect_data_nonces,
            permissions: self.tick_data_permissions,
        })
    }

    pub fn with_tick_data_permissions(mut self, rows: &'a [TickDataPermissionEdit<'a>]) -> Self {
        self.tick_data_permissions = Some(rows);
        self
    }

    /// Borrow paid signed collection nonce updates in canonical player order.
    pub fn with_tick_collect_data_nonces(
        mut self,
        rows: &'a [TickCollectDataNonceEdit<'a>],
    ) -> Self {
        self.tick_collect_data_nonces = Some(rows);
        self
    }

    pub fn with_tick_recipe_fields(mut self, fields: TickRecipeFields<'a>) -> Self {
        self.tick_recipes.get_or_insert_default().fields = Some(fields);
        self
    }

    pub fn with_tick_gameplay_policy(
        mut self,
        policy: &'a GameplayPolicyState,
        stage: Option<(IndustryStage, WorldTime)>,
    ) -> Self {
        self.tick_gameplay_policy = Some(TickGameplayPolicy { policy, stage });
        self
    }

    pub fn with_tick_contract_fields(mut self, fields: TickContractFields<'a>) -> Self {
        self.tick_contract_fields = Some(fields);
        self
    }

    // dark: #8600
    pub fn with_tick_rule_debits(mut self, edits: &'a TickRuleDebits<'a>) -> Self {
        self.tick_rule_debits = (!edits.is_empty()).then_some(edits);
        self
    }
    pub fn with_tick_organization_membership(
        mut self,
        membership: &'a TickOrganizationMembership<'a>,
    ) -> Self {
        self.tick_organization_membership = (!membership.is_empty()).then_some(membership);
        self
    }

    // dark: #8600
    pub fn with_tick_claim_fields(mut self, fields: TickClaimFields<'a>) -> Self {
        self.tick_claim_fields = Some(fields);
        self
    }

    pub fn with_tick_claim_tokens(mut self, fields: TickClaimTokenFields<'a>) -> Self {
        self.tick_claim_tokens = Some(fields);
        self
    }

    pub fn with_tick_vote_rows(mut self, rows: &'a [TickVoteRow<'a>]) -> Self {
        self.tick_votes = Some(rows);
        self
    }

    pub fn with_tick_gameplay_proposals(mut self, rows: TickGameplayProposals<'a>) -> Self {
        self.tick_gameplay_proposals = Some(rows);
        self
    }

    pub fn with_tick_crises(mut self, rows: &'a [CrisisEdit<'a>]) -> Self {
        self.tick_crises = Some(rows);
        self
    }

    pub fn with_tick_module_fields(mut self, fields: TickModuleStateFields<'a>) -> Self {
        self.tick_module_fields = Some(fields);
        self
    }

    // dark: #8600
    pub fn with_tick_material_replay(mut self, fields: TickMaterialReplayFields<'a>) -> Self {
        self.tick_material_replay = Some(fields);
        self
    }

    /// Merge the original Tick build fields in native key order.
    pub fn with_tick_pending_recipe_jobs(mut self, jobs: &'a TickPendingRecipeJobs<'a>) -> Self {
        self.tick_recipes.get_or_insert_default().pending = Some(jobs);
        self
    }

    pub fn with_tick_factory_builds(mut self, fields: TickFactoryBuildFields<'a>) -> Self {
        self.tick_factory_builds = Some(fields);
        self
    }

    /// Project a funded private Tick summary in the native singleton field.
    pub fn with_tick_wars(mut self, fields: TickWarFields<'a>) -> Self {
        self.tick_wars = Some(fields);
        self
    }

    /// Project the latest alliance insertions, replacements and removals.
    pub fn with_tick_alliances(mut self, rows: TickAllianceRows<'a>) -> Self {
        self.tick_alliances = Some(rows);
        self
    }

    pub fn with_tick_validation_history(mut self, history: &'a TickValidationHistory) -> Self {
        self.tick_recipes.get_or_insert_default().validation = Some(history);
        self
    }

    pub fn with_tick_product_validation(mut self, product: &'a LastProductValidationState) -> Self {
        self.tick_product_validation = Some(product);
        self
    }

    /// Project the latest paid outer keys, preserving each row's embedded identity.
    // dark: #8600
    pub fn with_tick_meta_progress(mut self, rows: &'a [(&'a str, &'a MetaProgressState)]) -> Self {
        self.tick_meta_progress = Some(rows);
        self
    }

    pub fn with_tick_overlay(mut self, overlay: TickStateOverlay<'a>) -> Self {
        self.tick_overlay = Some(overlay);
        self
    }

    pub fn with_command_overlay(mut self, command_overlay: CommandStateOverlay<'a>) -> Self {
        self.command_overlay = Some(command_overlay);
        self
    }

    pub fn with_module_visual_entities_overlay(
        mut self,
        module_visual_entities: &'a BTreeMap<String, ModuleVisualEntity>,
    ) -> Self {
        self.module_visual_entities_overlay = Some(module_visual_entities);
        self
    }

    pub fn with_governance_identity_profile_overlay(
        mut self,
        target_agent_id: impl Into<String>,
        next_profile: GovernanceIdentityProfileState,
    ) -> Self {
        self.governance_identity_profile_overlay = Some(GovernanceIdentityProfileOverlay {
            target_agent_id: target_agent_id.into(),
            next_profile,
            allow_insert: false,
        });
        self
    }

    pub fn with_governance_identity_profile_insert_overlay(
        mut self,
        target_agent_id: impl Into<String>,
        next_profile: GovernanceIdentityProfileState,
    ) -> Self {
        self.governance_identity_profile_overlay = Some(GovernanceIdentityProfileOverlay {
            target_agent_id: target_agent_id.into(),
            next_profile,
            allow_insert: true,
        });
        self
    }
}

#[path = "projection_claims.rs"]
mod claims;
#[path = "projection_serialization.rs"]
mod serialization;

mod serialize;
use serialize::serialize_world_state;

#[derive(Clone, Copy, Debug)]
struct TickGameplayPolicy<'a> {
    policy: &'a GameplayPolicyState,
    stage: Option<(IndustryStage, WorldTime)>,
}

mod tick_rewards;
