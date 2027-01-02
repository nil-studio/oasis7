//! Bottom-closed v1 world-rule state records, reader projections, and organization continuity engine.

use crate::{
    AgentCell, AgentClaimState, AgentLocationAuthorityV1, AllianceState, CrisisState,
    EconomicContractState, GameplayPolicyState, GovernanceFinalitySignerRegistry,
    GovernanceProposalState, GovernanceProposalStatus, LocationAnchorV1, MaterialLedgerId,
    StarterOcClaimState, WorldError, WorldTime,
    industrial_control::{ResolvedAgentOwnerV1, ResolvedAgentOwnerView},
};
use oasis7_agent_api::world_action::{
    EmergencyEvidenceV1, EmergencyServiceRegistrationV1, GovernanceFinalityCertificate,
    IndustrialWorkCommandV1, IndustrialWorkStateV1, OrdinaryStarterClaimV1, OrdinaryStarterStateV1,
    OrganizationEstateScopeV1, RecipeSubstitutionCommandV1, SubstitutionStateV1,
    WorldRuleCommandV1,
};
pub use oasis7_world_state_control::availability_work;
pub use oasis7_world_state_owned_graph::world_rules::*;
use serde::{Deserialize, Serialize};
use std::any::Any;
use std::collections::{BTreeMap, BTreeSet};

pub mod authority;
pub use authority::{
    verify_world_rule_authority, verify_world_rule_authority_from_facts,
    verify_world_rule_authority_paid,
};

pub mod industrial_work {
    pub use oasis7_world_state_control::industrial_work::{
        accept_root, apply_disposition, apply_parent_binding, consume_bound_slot, consume_lots,
        for_reader, import_lot, industrial_ref, record_receipt, validate_lot,
    };
}

mod supply_policy_types;
pub use supply_policy_types::*;
mod supply_read;

pub mod organization {
    pub use super::{
        OrganizationCaseV1, OrganizationDispositionPhaseV1, OrganizationEstateDepositV1,
        OrganizationGrantV1, OrganizationProtectionPhaseV1, OrganizationRecoveryRequestV1,
    };
    #[path = "organization_continuity.rs"]
    mod organization_continuity;
    pub use organization_continuity::*;
}
pub use organization::*;

pub trait BuiltFactoryLookup {
    fn contains_built_factory(&self, factory_id: &str) -> bool;
}

impl<V> BuiltFactoryLookup for BTreeMap<String, V> {
    fn contains_built_factory(&self, factory_id: &str) -> bool {
        self.contains_key(factory_id)
    }
}

pub trait StagedStarterRecoveryItem {
    fn staged_starter_grant(&self) -> Option<(&str, &OrdinaryStarterClaimV1)>;
    fn staged_agent_location(&self, agent: &str) -> Option<&AgentLocationAuthorityV1>;
}

pub trait StagedStarterRecoveryList {
    fn recovery_len(&self) -> usize;
    fn starter_grant_at(&self, index: usize) -> Option<(&str, &OrdinaryStarterClaimV1)>;
    fn latest_staged_location(&self, agent: &str) -> Option<&AgentLocationAuthorityV1>;
}

impl<R: StagedStarterRecoveryItem> StagedStarterRecoveryList for Vec<&R> {
    fn recovery_len(&self) -> usize {
        self.len()
    }
    fn starter_grant_at(&self, index: usize) -> Option<(&str, &OrdinaryStarterClaimV1)> {
        self.get(index)?.staged_starter_grant()
    }
    fn latest_staged_location(&self, agent: &str) -> Option<&AgentLocationAuthorityV1> {
        self.iter()
            .rev()
            .find_map(|item| item.staged_agent_location(agent))
    }
}

impl<R: StagedStarterRecoveryItem, const N: usize> StagedStarterRecoveryList for [&R; N] {
    fn recovery_len(&self) -> usize {
        N
    }
    fn starter_grant_at(&self, index: usize) -> Option<(&str, &OrdinaryStarterClaimV1)> {
        self.get(index)?.staged_starter_grant()
    }
    fn latest_staged_location(&self, agent: &str) -> Option<&AgentLocationAuthorityV1> {
        self.iter()
            .rev()
            .find_map(|item| item.staged_agent_location(agent))
    }
}

impl<R: StagedStarterRecoveryItem> StagedStarterRecoveryList for &[&R] {
    fn recovery_len(&self) -> usize {
        self.len()
    }
    fn starter_grant_at(&self, index: usize) -> Option<(&str, &OrdinaryStarterClaimV1)> {
        self.get(index)?.staged_starter_grant()
    }
    fn latest_staged_location(&self, agent: &str) -> Option<&AgentLocationAuthorityV1> {
        self.iter()
            .rev()
            .find_map(|item| item.staged_agent_location(agent))
    }
}

/// Borrowed read-only view of retained world authorities required by world-rule
/// and organization continuity reducers without coupling to `WorldState`.
#[derive(Clone, Copy)]
pub struct OrganizationWorldView<'a> {
    pub time: WorldTime,
    pub agents: &'a BTreeMap<String, AgentCell>,
    pub alliances: &'a BTreeMap<String, AllianceState>,
    pub economic_contracts: &'a BTreeMap<String, EconomicContractState>,
    pub governance_proposals: &'a BTreeMap<String, GovernanceProposalState>,
    pub material_ledgers: &'a BTreeMap<MaterialLedgerId, BTreeMap<String, i64>>,
    pub gameplay_policy: &'a GameplayPolicyState,
    pub agent_claim_acquisition_sequences: &'a BTreeMap<String, u64>,
    pub agent_claims: &'a BTreeMap<String, AgentClaimState>,
    pub starter_oc_claims: &'a BTreeMap<String, StarterOcClaimState>,
    pub governance_finality_signer_registry: Option<&'a GovernanceFinalitySignerRegistry>,
    pub node_identity_bindings: &'a BTreeMap<String, String>,
    pub agent_location_authorities: &'a BTreeMap<String, AgentLocationAuthorityV1>,
    pub location_anchors: &'a BTreeMap<String, LocationAnchorV1>,
    pub factories: &'a dyn BuiltFactoryLookup,
    pub retired_factory_ids: &'a BTreeSet<String>,
    pub world_rules: Option<&'a WorldRulesStateV1>,
    #[doc(hidden)]
    pub host_world: Option<&'a dyn Any>,
}

impl<'a> OrganizationWorldView<'a> {
    pub fn resolved_agent_owner(self, agent: &str) -> Option<ResolvedAgentOwnerV1> {
        crate::industrial_control::resolved_agent_owner_in_view(self, agent)
    }

    pub fn resolved_agent_owner_view_with<E>(
        self,
        agent: &str,
        charge: &mut impl FnMut(u64, u64) -> Result<(), E>,
    ) -> Result<Option<ResolvedAgentOwnerView<'a>>, E> {
        self.resolved_agent_owner_view_with_rules(self.world_rules, agent, charge)
    }

    #[doc(hidden)]
    pub fn resolved_agent_owner_view_with_rules<E>(
        self,
        rules: Option<&'a WorldRulesStateV1>,
        agent: &str,
        charge: &mut impl FnMut(u64, u64) -> Result<(), E>,
    ) -> Result<Option<ResolvedAgentOwnerView<'a>>, E> {
        crate::industrial_control::resolved_agent_owner_view_in_view(self, rules, agent, charge)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct WorldRulesStateV1 {
    pub requests: BTreeMap<String, WorldRuleReceiptV1>,
    pub governance_effects: BTreeMap<String, String>,
    pub organization_cases: BTreeMap<String, OrganizationCaseV1>,
    pub organization_estate: BTreeMap<String, OrganizationEstateDepositV1>,
    pub supply_authorizations: BTreeMap<String, SupplyAuthorizationV1>,
    pub supply_batches: BTreeMap<String, SupplyBatchV1>,
    pub supply_lineages: BTreeMap<String, SupplyLineageV1>,
    pub supply_shipments: BTreeMap<u64, SupplyShipmentV1>,
    #[serde(default)]
    pub organization_continuity: OrganizationContinuityStateV1,
    #[serde(default)]
    pub emergency_supply: EmergencySupplyStateV1,
    pub agent_orders: BTreeMap<String, AgentIndustrialOrderV1>,
    #[serde(default, skip_serializing_if = "ordinary_industrial_work_is_empty")]
    pub industrial_work: IndustrialWorkStateV1,
    #[serde(default, skip_serializing_if = "ordinary_substitution_is_empty")]
    pub substitution: SubstitutionStateV1,
    #[serde(default, skip_serializing_if = "ordinary_starter_state_is_empty")]
    pub ordinary_starter: OrdinaryStarterStateV1,
}

#[doc(hidden)]
pub fn ordinary_starter_state_is_empty(value: &OrdinaryStarterStateV1) -> bool {
    value == &OrdinaryStarterStateV1::default()
}

#[doc(hidden)]
pub fn ordinary_industrial_work_is_empty(value: &IndustrialWorkStateV1) -> bool {
    value == &IndustrialWorkStateV1::default()
}

#[doc(hidden)]
pub fn ordinary_substitution_is_empty(value: &SubstitutionStateV1) -> bool {
    value == &SubstitutionStateV1::default()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldRuleReceiptV1 {
    pub request_id: String,
    pub actor_id: String,
    pub command: WorldRuleCommandV1,
    pub committed_at: WorldTime,
    pub result_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OrganizationProtectionPhaseV1 {
    Active,
    Notice,
    Protected,
    Limited,
    Resolved,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OrganizationDispositionPhaseV1 {
    None,
    Frozen,
    Obligations,
    Business,
    Residual,
    Complete,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrganizationEstateDepositV1 {
    pub id: String,
    pub organization_id: String,
    pub contributor_id: String,
    pub material: String,
    pub amount: i64,
    pub held_in_trust: bool,
    pub disposed: bool,
    pub effect_receipt: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrganizationGrantV1 {
    pub id: String,
    pub delegate_id: String,
    pub scopes: BTreeSet<OrganizationEstateScopeV1>,
    pub revision: u64,
    pub expires_at: u64,
    pub source_proposal: String,
    pub replaces: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrganizationRecoveryRequestV1 {
    pub requester_id: String,
    pub appeal: bool,
    pub approved: Option<bool>,
    pub resolved_by: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrganizationCaseV1 {
    pub id: String,
    pub organization_id: String,
    pub founder_id: String,
    pub members: BTreeSet<String>,
    pub policy_version: u32,
    pub revision: u64,
    pub phase: OrganizationProtectionPhaseV1,
    pub disposition: OrganizationDispositionPhaseV1,
    pub notified_at: Option<u64>,
    pub protected_at: Option<u64>,
    pub grants: BTreeMap<String, OrganizationGrantV1>,
    pub requests: BTreeMap<String, OrganizationRecoveryRequestV1>,
    pub stage_receipts: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SupplyAuthorizationV1 {
    pub id: String,
    pub provider_id: String,
    pub crisis_id: String,
    pub crisis_evidence: CrisisState,
    pub material: String,
    pub beneficiaries: BTreeSet<String>,
    pub policy_version: u32,
    pub starts_at: u64,
    pub expires_at: u64,
    pub review_proposal: String,
    pub remaining_escrow: i64,
    pub requests: BTreeMap<String, i64>,
    pub revision: u64,
    pub active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct SupplyLineageV1 {
    pub target: i64,
    pub fulfilled: i64,
    pub reserved: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SupplyBatchV1 {
    pub id: String,
    pub authorization_id: String,
    pub frozen_at: u64,
    pub authorization_revision: u64,
    pub frozen_escrow: i64,
    pub frozen_lineages: BTreeMap<String, SupplyLineageV1>,
    pub demands: BTreeMap<String, i64>,
    pub allocation: BTreeMap<String, i64>,
    pub allocated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SupplyShipmentV1 {
    pub authorization_id: String,
    pub batch_id: String,
    pub beneficiary_id: String,
    pub lineage_id: String,
    pub input_amount: i64,
    pub delivered_amount: i64,
    pub settled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MinimumServiceContractV1 {
    pub registration: EmergencyServiceRegistrationV1,
    pub owner_source_id: String,
    pub operator_agent_id: String,
    pub region_budget_lineage: String,
    pub registered_at: u64,
    pub certificate: GovernanceFinalityCertificate,
}

pub const MATERIAL_TRANSIT_AUTHORITY: bool = false;

impl SupplyAuthorizationV1 {
    pub fn is_valid<W>(&self, _state: &W, _now: u64) -> bool {
        MATERIAL_TRANSIT_AUTHORITY
    }
}

pub fn lineage(auth: &SupplyAuthorizationV1, beneficiary: &str) -> String {
    format!(
        "{}:{}{}:{}{}",
        auth.crisis_id.len(),
        auth.crisis_id,
        auth.material.len(),
        auth.material,
        beneficiary
    )
}

pub fn terminal_supply(command: &WorldRuleCommandV1) -> bool {
    !MATERIAL_TRANSIT_AUTHORITY
        && matches!(
            command,
            WorldRuleCommandV1::AuthorizeSupply { .. }
                | WorldRuleCommandV1::RequestSupply { .. }
                | WorldRuleCommandV1::FreezeSupply { .. }
                | WorldRuleCommandV1::AllocateSupply { .. }
                | WorldRuleCommandV1::DispatchSupply { .. }
        )
}

#[doc(hidden)]
pub fn check_terminal_supply(
    rules: Option<&WorldRulesStateV1>,
    command: &WorldRuleCommandV1,
    meter: &mut availability_work::Meter<'_>,
) -> availability_work::Result<()> {
    use WorldRuleCommandV1 as C;
    if !terminal_supply(command) {
        return Ok(());
    }
    let (id, reason) = match command {
        C::AuthorizeSupply { material, .. } => {
            meter.charge(1, material.len())?;
            return Err(invalid(if material == "Electricity" {
                "unsupported_resource_path"
            } else {
                "scope_mismatch"
            })
            .into());
        }
        C::RequestSupply {
            authorization_id, ..
        } => (authorization_id, "authorization_or_collection_closed"),
        C::FreezeSupply { authorization_id } => {
            (authorization_id, "batch_not_ready_or_already_frozen")
        }
        C::AllocateSupply { batch_id } | C::DispatchSupply { batch_id, .. } => {
            meter.lookup(rules.map_or(0, |r| r.supply_batches.len()), batch_id.len())?;
            let batch = rules
                .and_then(|r| r.supply_batches.get(batch_id))
                .ok_or_else(|| invalid("batch_missing"))?;
            (
                &batch.authorization_id,
                if matches!(command, C::AllocateSupply { .. }) {
                    "batch_not_executable"
                } else {
                    "allocation_or_dispatch_invalid"
                },
            )
        }
        _ => return Ok(()),
    };
    meter.lookup(rules.map_or(0, |r| r.supply_authorizations.len()), id.len())?;
    if !rules.is_some_and(|r| r.supply_authorizations.contains_key(id)) {
        return Err(invalid("authorization_missing").into());
    }
    Err(invalid(reason).into())
}

pub fn retired_organization_command(command: &WorldRuleCommandV1) -> bool {
    matches!(
        command,
        WorldRuleCommandV1::OpenOrganizationProtection { .. }
            | WorldRuleCommandV1::BeginOrganizationDissolution { .. }
            | WorldRuleCommandV1::AdvanceOrganization { .. }
            | WorldRuleCommandV1::GrantOrganizationScope { .. }
            | WorldRuleCommandV1::RevokeOrganizationScope { .. }
            | WorldRuleCommandV1::RequestOrganizationRecovery { .. }
            | WorldRuleCommandV1::ResolveOrganizationRecovery { .. }
            | WorldRuleCommandV1::DisposeOrganizationEstate { .. }
    )
}

/// These originals can only replay a stored effect or terminate at admission.
pub fn terminal_world_rule(command: &WorldRuleCommandV1) -> bool {
    retired_organization_command(command)
        || command.is_runtime_observation()
        || terminal_supply(command)
}

pub fn invalid(reason: impl Into<String>) -> WorldError {
    WorldError::ResourceBalanceInvalid {
        reason: reason.into(),
    }
}

#[doc(hidden)]
pub fn validate_id(id: &str) -> Result<(), WorldError> {
    if id.is_empty() || id.len() > 128 || id.trim() != id {
        Err(invalid("invalid_identity"))
    } else {
        Ok(())
    }
}

pub fn request_key(actor: &str, request: &str) -> String {
    oasis7_agent_api::world_action::world_rule_request_key_v1(actor, request)
}

#[doc(hidden)]
pub fn require_governance_binding(
    proposal: &GovernanceProposalState,
    actor: &str,
    command: &WorldRuleCommandV1,
) -> Result<(), WorldError> {
    let binding = oasis7_agent_api::world_action::world_rule_proposal_description(command)
        .map_err(|_| invalid("invalid_governance_binding"))?;
    if proposal.proposer_agent_id != actor
        || proposal.status != GovernanceProposalStatus::Passed
        || proposal.description != binding
    {
        return Err(invalid("bound_governance_approval_required"));
    }
    Ok(())
}

#[doc(hidden)]
pub fn legacy_organization_risk_frozen(case: &OrganizationCaseV1) -> bool {
    case.phase != OrganizationProtectionPhaseV1::Resolved
        && (case.disposition != OrganizationDispositionPhaseV1::None
            || matches!(
                case.phase,
                OrganizationProtectionPhaseV1::Protected | OrganizationProtectionPhaseV1::Limited
            ))
}

pub fn organization_risk_frozen_in_rules(rules: Option<&WorldRulesStateV1>, id: &str) -> bool {
    rules.is_some_and(|r| {
        r.organization_continuity.cases.values().any(|c| {
            c.organization_id == id
                && !matches!(
                    c.phase,
                    OrganizationContinuityPhaseV1::Resolved
                        | OrganizationContinuityPhaseV1::Cancelled
                )
        }) || r
            .organization_cases
            .values()
            .any(|c| c.organization_id == id && legacy_organization_risk_frozen(c))
    })
}

#[doc(hidden)]
pub fn is_pioneer_claim_tenure_confirmed_in_view(
    view: OrganizationWorldView<'_>,
    claim: &OrdinaryStarterClaimV1,
) -> bool {
    view.factories.contains_built_factory(&claim.factory_id)
        || view.retired_factory_ids.contains(&claim.factory_id)
}

#[doc(hidden)]
pub fn is_pioneer_claim_in_unbuilt_escrow_in_view(
    view: OrganizationWorldView<'_>,
    claim: &OrdinaryStarterClaimV1,
) -> bool {
    claim.reclaimed_at.is_none()
        && claim.lease_until_tick.is_some()
        && !is_pioneer_claim_tenure_confirmed_in_view(view, claim)
}

#[doc(hidden)]
pub fn effective_starter_claims_from_list<'a>(
    existing: Option<&'a OrdinaryStarterStateV1>,
    earlier: Option<&'a dyn StagedStarterRecoveryList>,
) -> BTreeMap<&'a str, &'a OrdinaryStarterClaimV1> {
    let mut merged = existing
        .into_iter()
        .flat_map(|s| s.claims.iter())
        .map(|(k, v)| (k.as_str(), v))
        .collect::<BTreeMap<_, _>>();
    if let Some(list) = earlier {
        for index in 0..list.recovery_len() {
            if let Some((owner, claim)) = list.starter_grant_at(index) {
                merged.insert(owner, claim);
            }
        }
    }
    merged
}

#[doc(hidden)]
pub fn owner_binding_digest_from_owner(
    owner: Option<ResolvedAgentOwnerV1>,
) -> Result<String, WorldError> {
    let owner = owner
        .filter(|o| {
            !o.player_id.is_empty()
                && !o.source_id.is_empty()
                && o.public_key.as_ref().is_some_and(|k| !k.is_empty())
        })
        .ok_or_else(|| invalid("industrial_owner_authority_missing"))?;
    crate::util::hash_json(&(
        owner.primary_agent_id,
        owner.player_id,
        owner.public_key,
        owner.source_id,
        owner.generation,
    ))
}

#[doc(hidden)]
pub fn substitution_state_for_reader(
    state: &SubstitutionStateV1,
    reader: &str,
) -> SubstitutionStateV1 {
    let mut view = state.clone();
    view.authorities.retain(|_, a| a.owner_id == reader);
    view.decisions.retain(|_, d| d.owner_id == reader);
    view.settlements
        .retain(|id, _| view.decisions.contains_key(id));
    view.conversion_domains.retain(|key| {
        view.decisions.values().any(|d| {
            d.candidate
                .plan
                .as_ref()
                .is_some_and(|plan| &plan.domain_key == key)
        })
    });
    view.terminal_used
        .retain(|id, _| view.authorities.contains_key(id));
    view.retained_residuals.retain(|_, r| r.owner_id == reader);
    view
}

mod reader_and_supply_sources;
pub use reader_and_supply_sources::{
    source_owner_is_current_in_view, supply_snapshot_key, validate_location_in_view,
};
