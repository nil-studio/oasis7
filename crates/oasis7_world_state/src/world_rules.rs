//! Authoritative v1 world-rule business state and sparse transaction preparation.
use crate::{AgentCell, DomainEvent, MaterialLedgerId, WorldError, WorldState, WorldTime};
use oasis7_agent_api::world_action::WorldRuleCommandV1;
use serde::ser::SerializeStruct;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

mod authority;
use oasis7_world_state_control::availability_work;
pub mod ordinary_starter;
pub use authority::verify_world_rule_authority;
pub use ordinary_starter::*;

pub mod industrial;
pub mod industrial_claim_read;
mod industrial_completion;
pub mod industrial_work {
    pub use oasis7_world_state_control::industrial_work::{
        accept_root, apply_disposition, apply_parent_binding, consume_bound_slot, consume_lots,
        for_reader, import_lot, industrial_ref, record_receipt, validate_lot,
    };
}
pub mod industrial_work_admission;
pub mod industrial_work_start;
mod industrial_work_terminate;
pub use industrial_completion::validate_industrial_completion;
pub mod recipe_substitution;
pub mod substitution_read;
use oasis7_agent_api::world_action::{IndustrialWorkStateV1, OrdinaryStarterStateV1};
pub use recipe_substitution::*;
mod organization;
#[cfg(test)]
pub use organization::economic_contract_terms_hash;
pub use organization::{activity_catalog_root, activity_close_commitment};
mod supply;
pub use industrial::*;
pub use organization::*;
pub use supply::*;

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
    #[serde(default, skip_serializing_if = "industrial_work_is_empty")]
    pub industrial_work: IndustrialWorkStateV1,
    #[serde(default, skip_serializing_if = "substitution_is_empty")]
    pub substitution: SubstitutionStateV1,
    #[serde(default, skip_serializing_if = "ordinary_starter_is_empty")]
    pub ordinary_starter: OrdinaryStarterStateV1,
}

fn ordinary_starter_is_empty(value: &OrdinaryStarterStateV1) -> bool {
    value == &OrdinaryStarterStateV1::default()
}

fn industrial_work_is_empty(value: &IndustrialWorkStateV1) -> bool {
    value == &IndustrialWorkStateV1::default()
}
fn substitution_is_empty(value: &SubstitutionStateV1) -> bool {
    value == &SubstitutionStateV1::default()
}

pub struct WorldRulesContinuityProjection<'a, T: ?Sized = OrganizationContinuityStateV1> {
    pub base: &'a WorldRulesStateV1,
    pub organization_continuity: &'a T,
}

impl<T: Serialize + ?Sized> Serialize for WorldRulesContinuityProjection<'_, T> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.serialize_fields(
            serializer,
            &self.base.emergency_supply,
            &self.base.requests,
            &self.base.organization_estate,
            &self.base.governance_effects,
            None,
        )
    }
}
impl<T: Serialize + ?Sized> WorldRulesContinuityProjection<'_, T> {
    pub(crate) fn serialize_fields<S: serde::Serializer>(
        &self,
        serializer: S,
        supply: &impl Serialize,
        requests: &impl Serialize,
        estate: &impl Serialize,
        governance: &impl Serialize,
        recovery: Option<&TickSupplyChanges<'_>>,
    ) -> Result<S::Ok, S::Error> {
        let work = &self.base.industrial_work;
        let has_starter = !ordinary_starter_is_empty(&self.base.ordinary_starter)
            || recovery.is_some_and(|r| !r.claims.is_empty());
        let has_substitution = !substitution_is_empty(&self.base.substitution)
            || recovery.is_some_and(|r| !r.substitutes.is_empty());
        let has_work = !industrial_work_is_empty(work)
            || recovery.is_some_and(|r| {
                !r.lots.is_empty() || !r.authorities.is_empty() || !r.roots.is_empty()
            });
        let mut output = serializer.serialize_struct(
            "WorldRulesStateV1",
            11 + usize::from(has_work) + usize::from(has_substitution) + usize::from(has_starter),
        )?;
        output.serialize_field("requests", requests)?;
        output.serialize_field("governance_effects", governance)?;
        output.serialize_field("organization_cases", &self.base.organization_cases)?;
        output.serialize_field("organization_estate", estate)?;
        output.serialize_field(
            "supply_authorizations",
            &Replaced(
                &self.base.supply_authorizations,
                recovery.map(|r| &r.authorizations),
            ),
        )?;
        output.serialize_field(
            "supply_batches",
            &Replaced(&self.base.supply_batches, recovery.map(|r| &r.batches)),
        )?;
        output.serialize_field(
            "supply_lineages",
            &Replaced(&self.base.supply_lineages, recovery.map(|r| &r.lineages)),
        )?;
        output.serialize_field(
            "supply_shipments",
            &Replaced(&self.base.supply_shipments, recovery.map(|r| &r.shipments)),
        )?;
        output.serialize_field("organization_continuity", self.organization_continuity)?;
        output.serialize_field("emergency_supply", supply)?;
        output.serialize_field(
            "agent_orders",
            &crate::state::RuleOverlay(&self.base.agent_orders, recovery.map(|r| &r.manufacturing)),
        )?;
        if has_work {
            output.serialize_field("industrial_work", &WorkProjection(work, recovery))?;
        }
        if has_substitution {
            output.serialize_field(
                "substitution",
                &SubstitutionProjection(&self.base.substitution, recovery),
            )?;
        }
        if has_starter {
            #[derive(Serialize)]
            #[serde(rename = "OrdinaryStarterStateV1")]
            struct Starter<O, C> {
                offers: O,
                claims: C,
            }
            let base = &self.base.ordinary_starter;
            output.serialize_field(
                "ordinary_starter",
                &Starter {
                    offers: &base.offers,
                    claims: crate::state::RuleOverlay(&base.claims, recovery.map(|r| &r.claims)),
                },
            )?;
        }
        output.end()
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldRuleReceiptV1 {
    pub request_id: String,
    pub actor_id: String,
    pub command: WorldRuleCommandV1,
    pub committed_at: WorldTime,
    pub result_id: String,
}
#[derive(Debug)]
pub struct PreparedWorldRule {
    pub event: DomainEvent,
    pub rules: WorldRulesStateV1,
    pub ledgers: BTreeMap<MaterialLedgerId, BTreeMap<String, i64>>,
    pub agents: BTreeMap<String, AgentCell>,
    pub locations: BTreeMap<String, crate::AgentLocationAuthorityV1>,
    pub sites: BTreeMap<String, crate::FactorySiteAuthorityV1>,
    pub token_accounts: BTreeMap<String, crate::MainTokenAccountBalance>,
    pub removed_alliance: Option<String>,
    pub industry: Option<crate::state::industry_transition::PreparedIndustryEvent>,
    pub claim: Option<crate::world::agent_claim_economic_publication::PreparedAgentClaimEconomic>,
}
impl PreparedWorldRule {
    pub fn prepare(
        state: &WorldState,
        event: &DomainEvent,
        now: WorldTime,
    ) -> Result<Self, WorldError> {
        if let Some(availability) = Self::prepare_hot_availability(state, event, now) {
            return availability;
        }
        let DomainEvent::WorldRuleCommitted {
            action_id,
            actor_id,
            request_id,
            command,
            governance_epoch,
            world_binding,
            ..
        } = event
        else {
            return Err(invalid("unsupported rule event"));
        };
        validate_id(actor_id)?;
        validate_id(request_id)?;
        if !state.agents.contains_key(actor_id) {
            return Err(invalid("actor_not_found"));
        }
        let key = request_key(actor_id, request_id);
        let mut next = Self {
            event: event.clone(),
            rules: state.world_rules.clone().unwrap_or_default(),
            ledgers: BTreeMap::new(),
            agents: BTreeMap::from([(actor_id.clone(), state.agents[actor_id].clone())]),
            removed_alliance: None,
            token_accounts: BTreeMap::new(),
            locations: BTreeMap::new(),
            sites: BTreeMap::new(),
            industry: None,
            claim: None,
        };
        if let Some(receipt) = next.rules.requests.get(&key) {
            if receipt.actor_id != *actor_id || receipt.command != *command {
                return Err(invalid("request_content_conflict"));
            }
            return Ok(next);
        }
        validate_manufactured_world_scope(state, actor_id, world_binding.as_deref())?;
        if *action_id != 0 && state.has_unbuilt_pioneer_lease(actor_id) {
            return Err(invalid(
                "pioneer_lease_escrow_requires_starter_factory_built",
            ));
        }
        if serde_json::to_vec(command)?.len() > 65_536 {
            return Err(invalid("world_rule_command_too_large"));
        }
        if retired_organization_command(command) {
            return Err(invalid("organization_continuity_upgrade_required"));
        }
        if command
            .governance_proposal()
            .is_some_and(|id| next.rules.governance_effects.contains_key(id))
        {
            return Err(invalid("governance_proposal_already_consumed"));
        }
        if state
            .gameplay_policy
            .blocked_agents
            .iter()
            .any(|id| id == actor_id)
            && !matches!(
                command,
                WorldRuleCommandV1::CloseSupply { .. } | WorldRuleCommandV1::SettleSupply { .. }
            )
            && !matches!(event,DomainEvent::WorldRuleCommitted {action_id:0,command:WorldRuleCommandV1::EmergencySupply{command:oasis7_agent_api::world_action::EmergencySupplyCommandV1::Observe{..}|oasis7_agent_api::world_action::EmergencySupplyCommandV1::Close{..}},..})
            && !matches!(event,DomainEvent::WorldRuleCommitted {action_id:0,command:WorldRuleCommandV1::OrganizationContinuity{command:oasis7_agent_api::world_action::OrganizationContinuityCommandV1::FinalizeAvailabilityUnknown{..}|oasis7_agent_api::world_action::OrganizationContinuityCommandV1::OpenDormancyCase{..}|oasis7_agent_api::world_action::OrganizationContinuityCommandV1::PublishNotice{..}|oasis7_agent_api::world_action::OrganizationContinuityCommandV1::AdvancePhase{..}},..})
            && !matches!(event,DomainEvent::WorldRuleCommitted {action_id:0,command:WorldRuleCommandV1::AdvanceAgentOrder{..}|WorldRuleCommandV1::CancelAgentOrder{..}|WorldRuleCommandV1::DisposeAgentOrder{..},..})
            && !matches!(
                event,
                DomainEvent::WorldRuleCommitted {
                    action_id: 0,
                    command: WorldRuleCommandV1::OpenOrganizationProtection { .. }
                        | WorldRuleCommandV1::OrdinaryStarter { .. },
                    ..
                }
            )
            && !matches!(event, DomainEvent::WorldRuleCommitted { action_id: 0, command, .. } if command.is_runtime_observation())
            && !matches!(event,DomainEvent::WorldRuleCommitted{action_id:0,command:WorldRuleCommandV1::AdvanceOrganization{case_id,..},..} if next.rules.organization_cases.get(case_id).is_some_and(|c|c.phase==OrganizationProtectionPhaseV1::Notice || c.phase==OrganizationProtectionPhaseV1::Limited && c.grants.values().all(|g|g.expires_at<=now||g.scopes.is_empty())))
        {
            return Err(invalid("actor_blocked"));
        }
        if matches!(event,DomainEvent::WorldRuleCommitted {action_id,..} if *action_id>0) {
            next.agents
                .get_mut(actor_id)
                .expect("validated actor")
                .last_active = now;
        }
        if command.is_runtime_observation()
            && !matches!(event, DomainEvent::WorldRuleCommitted { action_id: 0, .. })
        {
            return Err(invalid("runtime_observation_is_system_only"));
        }
        let result_id = match command {
            WorldRuleCommandV1::OrdinaryStarter { command } => next.ordinary_starter_command(
                state,
                command,
                ordinary_starter::OrdinaryStarterCommandContext {
                    actor: actor_id,
                    request: request_id,
                    key: &key,
                    now,
                    world_binding: world_binding.as_deref(),
                    system: *action_id == 0,
                },
            )?,
            WorldRuleCommandV1::IndustrialWork { command } => next.industrial_work_command(
                state,
                actor_id,
                &key,
                command,
                now,
                world_binding.as_deref(),
            )?,
            WorldRuleCommandV1::RecipeSubstitution { command } => next.recipe_substitution(
                state,
                actor_id,
                &key,
                command,
                now,
                world_binding.as_deref(),
            )?,
            WorldRuleCommandV1::MinimumService { command } => next.minimum_service(
                state,
                actor_id,
                &key,
                command,
                now,
                world_binding.as_deref().unwrap_or(""),
            )?,
            WorldRuleCommandV1::OrganizationContinuity { .. } => next.organization_continuity(
                state,
                actor_id,
                &key,
                command,
                now,
                world_binding.as_deref().unwrap_or(""),
                *action_id == 0,
            )?,
            WorldRuleCommandV1::EmergencySupply { command } => {
                if world_binding.is_none() || world_binding != &next.rules.emergency_supply.world_id
                {
                    return Err(invalid("emergency_supply_world_binding_mismatch"));
                }
                next.emergency_supply(state, actor_id, &key, command, now)?
            }
            WorldRuleCommandV1::ConfirmAgentOrder { .. }
            | WorldRuleCommandV1::DeliverAgentOrder { .. }
            | WorldRuleCommandV1::AdvanceAgentOrder { .. }
            | WorldRuleCommandV1::CancelAgentOrder { .. }
            | WorldRuleCommandV1::DisposeAgentOrder { .. } => {
                next.industrial(state, actor_id, &key, command, *governance_epoch, now)?
            }
            WorldRuleCommandV1::AuthorizeSupply { .. }
            | WorldRuleCommandV1::RequestSupply { .. }
            | WorldRuleCommandV1::FreezeSupply { .. }
            | WorldRuleCommandV1::AllocateSupply { .. }
            | WorldRuleCommandV1::DispatchSupply { .. }
            | WorldRuleCommandV1::SettleSupply { .. }
            | WorldRuleCommandV1::CloseSupply { .. } => {
                next.supply(state, actor_id, &key, command, now)?
            }
            _ => next.organization(
                state,
                actor_id,
                &key,
                command,
                now,
                world_binding.as_deref().unwrap_or(""),
            )?,
        };
        if let Some(industry) = next.industry.as_mut() {
            industry.set_routing_event(event);
        }
        if let WorldRuleCommandV1::DeliverAgentOrder { order_id } = command {
            let order = &next.rules.agent_orders[order_id];
            if order.delivered_at == Some(now) {
                next.locations.insert(
                    order.target_agent_id.clone(),
                    crate::AgentLocationAuthorityV1 {
                        agent_id: order.target_agent_id.clone(),
                        location_id: order.quote.delivery_location_id.clone(),
                        active: true,
                        authority_revision: 1,
                        effective_at: now,
                    },
                );
            }
        }
        if let Some(id) = command.governance_proposal() {
            next.rules
                .governance_effects
                .insert(id.into(), result_id.clone());
        }
        let runtime_observation = command.is_runtime_observation()
            && matches!(event, DomainEvent::WorldRuleCommitted { action_id: 0, .. });
        if !runtime_observation {
            next.rules.requests.insert(
                key,
                WorldRuleReceiptV1 {
                    request_id: request_id.clone(),
                    actor_id: actor_id.clone(),
                    command: command.clone(),
                    committed_at: now,
                    result_id,
                },
            );
        }
        Ok(next)
    }
    pub fn install(self, state: &mut WorldState) {
        if let Some(claim) = self.claim {
            claim.install_infallible(state);
        } else if let Some(industry) = self.industry {
            industry.install(state);
        } else {
            state.agents.extend(self.agents);
        }
        state.agent_location_authorities.extend(self.locations);
        state.factory_site_authorities.extend(self.sites);
        state.main_token_balances.extend(self.token_accounts);
        state.material_ledgers.extend(self.ledgers);
        if let Some(id) = self.removed_alliance {
            state.alliances.remove(&id);
        }
        state.world_rules = Some(self.rules);
    }
    fn debit(
        &mut self,
        state: &WorldState,
        ledger: &MaterialLedgerId,
        inputs: &BTreeMap<String, i64>,
    ) -> Result<(), WorldError> {
        let values = self.ledgers.entry(ledger.clone()).or_insert_with(|| {
            state
                .material_ledgers
                .get(ledger)
                .cloned()
                .unwrap_or_default()
        });
        for (kind, amount) in inputs {
            if *amount <= 0 || values.get(kind).copied().unwrap_or(0) < *amount {
                return Err(invalid(format!("insufficient_material:{kind}")));
            }
        }
        for (kind, amount) in inputs {
            *values.entry(kind.clone()).or_default() -= amount;
        }
        Ok(())
    }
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
        || supply::terminal_supply(command)
}
pub fn invalid(reason: impl Into<String>) -> WorldError {
    WorldError::ResourceBalanceInvalid {
        reason: reason.into(),
    }
}
fn validate_id(id: &str) -> Result<(), WorldError> {
    if id.is_empty() || id.len() > 128 || id.trim() != id {
        Err(invalid("invalid_identity"))
    } else {
        Ok(())
    }
}
pub fn request_key(actor: &str, request: &str) -> String {
    oasis7_agent_api::world_action::world_rule_request_key_v1(actor, request)
}

impl WorldState {
    /// Read-only order availability; no identity or claim is created by a quote.
    pub fn agent_industrial_order_blocker(
        &self,
        order: &AgentIndustrialOrderV1,
        now: WorldTime,
    ) -> Option<String> {
        order.blocker(self, now)
    }
}

impl PreparedWorldRule {
    pub fn serialize_agents<S: serde::ser::SerializeStruct>(
        &self,
        state: &WorldState,
        output: &mut S,
    ) -> Result<(), S::Error> {
        if let Some(claim) = &self.claim {
            return claim.serialize_agents(state, output);
        }
        if let Some(industry) = &self.industry {
            return industry.serialize_agents(state, output);
        }
        let mut agents = self.agents.clone();
        if let Some(id) = self.event.agent_id()
            && let Some(agent) = agents.get_mut(id)
        {
            agent.mailbox.push_back(self.event.clone());
        }
        output.serialize_field(
            "agents",
            &crate::world::economy_data_publication::SparseMapProjection {
                base: &state.agents,
                updates: &agents,
                deletion: None,
            },
        )
    }
    pub fn serialize_materials<S: serde::ser::SerializeStruct>(
        &self,
        state: &WorldState,
        output: &mut S,
    ) -> Result<(), S::Error> {
        if let Some(claim) = &self.claim {
            return claim.serialize_materials(state, output);
        }
        if let Some(industry) = &self.industry {
            return industry.serialize_materials(state, output);
        }
        output.serialize_field("materials", &state.materials)?;
        output.serialize_field(
            "material_ledgers",
            &crate::world::economy_data_publication::SparseMapProjection {
                base: &state.material_ledgers,
                updates: &self.ledgers,
                deletion: None,
            },
        )
    }
}

impl PreparedWorldRule {
    fn credit(
        &mut self,
        state: &WorldState,
        ledger: &MaterialLedgerId,
        kind: &str,
        amount: i64,
    ) -> Result<(), WorldError> {
        if amount < 0 {
            return Err(invalid("negative_credit"));
        }
        let values = self.ledgers.entry(ledger.clone()).or_insert_with(|| {
            state
                .material_ledgers
                .get(ledger)
                .cloned()
                .unwrap_or_default()
        });
        let balance = values.entry(kind.into()).or_default();
        *balance = balance
            .checked_add(amount)
            .ok_or_else(|| invalid("material_overflow"))?;
        Ok(())
    }
}
fn require_governance(
    state: &WorldState,
    actor: &str,
    proposal_key: &str,
    command: &WorldRuleCommandV1,
) -> Result<(), WorldError> {
    let p = state
        .governance_proposals
        .get(proposal_key)
        .ok_or_else(|| invalid("governance_proposal_missing"))?;
    require_governance_binding(p, actor, command)
}

fn require_governance_binding(
    proposal: &crate::GovernanceProposalState,
    actor: &str,
    command: &WorldRuleCommandV1,
) -> Result<(), WorldError> {
    let binding = oasis7_agent_api::world_action::world_rule_proposal_description(command)
        .map_err(|_| invalid("invalid_governance_binding"))?;
    if proposal.proposer_agent_id != actor
        || proposal.status != crate::GovernanceProposalStatus::Passed
        || proposal.description != binding
    {
        return Err(invalid("bound_governance_approval_required"));
    }
    Ok(())
}

impl PreparedWorldRule {
    pub fn serialize_alliances<S: serde::ser::SerializeStruct>(
        &self,
        state: &WorldState,
        output: &mut S,
    ) -> Result<(), S::Error> {
        output.serialize_field(
            "alliances",
            &crate::world::economy_data_publication::SparseMapProjection {
                base: &state.alliances,
                updates: &BTreeMap::new(),
                deletion: self.removed_alliance.as_ref(),
            },
        )
    }
}

pub(crate) fn legacy_organization_risk_frozen(case: &OrganizationCaseV1) -> bool {
    case.phase != OrganizationProtectionPhaseV1::Resolved
        && (case.disposition != OrganizationDispositionPhaseV1::None
            || matches!(
                case.phase,
                OrganizationProtectionPhaseV1::Protected | OrganizationProtectionPhaseV1::Limited
            ))
}

impl WorldState {
    pub fn organization_risk_frozen(&self, id: &str) -> bool {
        self.world_rules.as_ref().is_some_and(|r| {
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
    /// Read-only, source-tick-bound explanation; never an executable snapshot.
    pub fn world_rule_status(&self, reader: Option<&str>) -> Option<serde_json::Value> {
        self.world_rule_status_with_binding(reader, None)
    }
    pub fn world_rule_status_with_binding(
        &self,
        reader: Option<&str>,
        world_binding: Option<&str>,
    ) -> Option<serde_json::Value> {
        let empty = WorldRulesStateV1::default();
        let rules = self.world_rules.as_ref().unwrap_or(&empty);
        let orders=rules.agent_orders.iter().take(128).map(|(id,order)| {
            let owner=self.can_read_agent_industrial_order(order,reader,world_binding);
            let blocker=owner.then(||order.blocker(self,self.time)).flatten();
            let next_step=if order.refund_pending {if blocker.as_deref()==Some("refund_pending_authoritative_release"){"await_authoritative_refund_release"}else{"restore_original_owner_source_for_frozen_refund"}}else if order.is_terminal(){"query_original_receipt"}else if order.phase==AgentIndustrialPhaseV1::AwaitingDelivery {"deliver_or_resolve_blocker_before_deadline"}else{"await_legal_production_or_cancel_before_start"};
            (id.clone(),serde_json::json!({"phase":order.phase,"refund_pending":order.refund_pending,"refunded_at":order.refunded_at,"completed_work_ticks":order.completed_work_ticks,"ready_at":order.ready_at,"production_deadline":order.production_deadline(),"delivery_deadline":order.produced_at.map(|at|at.saturating_add(24)),"blocker":blocker,"next_step":next_step}))
        }).collect::<BTreeMap<_,_>>();
        let quotes=reader.into_iter().flat_map(|actor|self.factories.iter().filter(move|(_,f)|f.builder_agent_id==actor).take(128).map(move|(id,_)| {
            let quote=self.agent_manufacturing_quote_with_binding(actor,id,self.time,world_binding);
            (id.clone(),match quote {Ok(q)=>serde_json::json!({"quote":q}),Err(e)=>serde_json::json!({"blocker":format!("{e:?}"),"next_step":"restore_quote_prerequisites"})})
        })).collect::<BTreeMap<_,_>>();
        let activity_contract_candidates = rules
            .organization_continuity
            .activity_contract_candidates(self, reader, world_binding);
        if self.world_rules.is_none() && quotes.is_empty() {
            return None;
        }
        Some(
            serde_json::json!({"source_tick":self.time,"recipe_substitution":self.recipe_substitution_status(reader,world_binding),"agent_orders":orders,"manufacturing_quotes":quotes,"agent_order_count":rules.agent_orders.len(),"agent_orders_truncated":rules.agent_orders.len()>128,"organization_activity_contract_candidates":activity_contract_candidates,"supply_next_step":"inspect_verified_source_and_adapter_availability","organization_next_step":"inspect_explicit_continuity_registration_and_case"}),
        )
    }
}

impl WorldRulesStateV1 {
    pub fn has_exact_request(
        &self,
        actor: &str,
        request: &str,
        command: &WorldRuleCommandV1,
    ) -> bool {
        self.requests
            .get(&request_key(actor, request))
            .is_some_and(|receipt| {
                receipt.actor_id == actor
                    && receipt.request_id == request
                    && receipt.command == *command
            })
    }

    /// Public outcomes retain identity and phase; private demand/request bodies
    /// require the participating actor or the resource provider.
    pub fn for_reader(&self, reader: Option<&str>) -> Self {
        let mut value = self.clone();
        value
            .agent_orders
            .retain(|_, o| reader == Some(o.owner_id.as_str()));
        value.requests.retain(|_, r| {
            Some(r.actor_id.as_str()) == reader
                && !matches!(
                    r.command,
                    WorldRuleCommandV1::IndustrialWork { .. }
                        | WorldRuleCommandV1::RecipeSubstitution { .. }
                        | WorldRuleCommandV1::OrdinaryStarter { .. }
                )
        });
        // Without the canonical owner source, private industrial records stay closed.
        value.industrial_work = IndustrialWorkStateV1::default();
        value.substitution = SubstitutionStateV1::default();
        // Participant ownership lives in Runtime; an Agent string is insufficient here.
        value.ordinary_starter.claims.clear();
        value.emergency_supply = self.emergency_supply.for_reader(reader);
        value.organization_continuity = self.organization_continuity.for_reader(reader);
        let mut visible_lineages = std::collections::BTreeSet::new();
        for auth in self.supply_authorizations.values() {
            for beneficiary in &auth.beneficiaries {
                if reader == Some(auth.provider_id.as_str()) || reader == Some(beneficiary.as_str())
                {
                    visible_lineages.insert(supply::lineage(auth, beneficiary));
                }
            }
        }
        for auth in value.supply_authorizations.values_mut() {
            let provider = reader == Some(auth.provider_id.as_str());
            auth.requests
                .retain(|id, _| provider || reader == Some(id.as_str()));
        }
        for batch in value.supply_batches.values_mut() {
            let provider = self
                .supply_authorizations
                .get(&batch.authorization_id)
                .is_some_and(|auth| reader == Some(auth.provider_id.as_str()));
            batch
                .demands
                .retain(|id, _| provider || reader == Some(id.as_str()));
            batch
                .allocation
                .retain(|id, _| provider || reader == Some(id.as_str()));
            batch
                .frozen_lineages
                .retain(|id, _| visible_lineages.contains(id));
        }
        value
            .supply_lineages
            .retain(|id, _| visible_lineages.contains(id));
        value.supply_shipments.retain(|_, s| {
            reader == Some(s.beneficiary_id.as_str())
                || self
                    .supply_authorizations
                    .get(&s.authorization_id)
                    .is_some_and(|auth| reader == Some(auth.provider_id.as_str()))
        });
        for case in value.organization_cases.values_mut() {
            let custodian = reader == Some(case.founder_id.as_str())
                || case
                    .grants
                    .values()
                    .any(|g| reader == Some(g.delegate_id.as_str()));
            case.requests
                .retain(|_, r| custodian || reader == Some(r.requester_id.as_str()));
        }
        value
    }
}

pub fn validate_manufactured_world_scope(
    state: &WorldState,
    agent: &str,
    binding: Option<&str>,
) -> Result<(), WorldError> {
    if let Some(order) = state.world_rules.as_ref().and_then(|rules| {
        rules
            .agent_orders
            .values()
            .find(|order| order.target_agent_id == agent)
    }) && order.quote.world_binding.as_deref() != binding
    {
        return Err(invalid("manufactured_actor_world_binding_mismatch"));
    }
    Ok(())
}

struct WorkProjection<'a>(&'a IndustrialWorkStateV1, Option<&'a TickSupplyChanges<'a>>);
impl Serialize for WorkProjection<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use crate::state::RuleOverlay;
        let Some(changes) = self.1 else {
            return self.0.serialize(serializer);
        };
        let mut output = serializer.serialize_struct("IndustrialWorkStateV1", 7)?;
        output.serialize_field("roots", &RuleOverlay(&self.0.roots, Some(&changes.roots)))?;
        output.serialize_field("lots", &RuleOverlay(&self.0.lots, Some(&changes.lots)))?;
        output.serialize_field(
            "imported_lot_authorities",
            &RuleOverlay(&self.0.imported_lot_authorities, Some(&changes.authorities)),
        )?;
        output.serialize_field(
            "receipts",
            &RuleOverlay(&self.0.receipts, Some(&changes.receipts)),
        )?;
        output.serialize_field("sink_keys", &Joined(&self.0.sink_keys, &changes.sinks))?;
        output.serialize_field("bindings", &Appended(&self.0.bindings, &changes.bindings))?;
        output.serialize_field(
            "dispositions",
            &RuleOverlay(&self.0.dispositions, Some(&changes.dispositions)),
        )?;
        output.end()
    }
}

struct SubstitutionProjection<'a>(&'a SubstitutionStateV1, Option<&'a TickSupplyChanges<'a>>);
impl Serialize for SubstitutionProjection<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use crate::state::RuleOverlay;
        let Some(changes) = self.1 else {
            return self.0.serialize(serializer);
        };
        let mut output = serializer.serialize_struct("SubstitutionStateV1", 6)?;
        output.serialize_field(
            "authorities",
            &RuleOverlay(&self.0.authorities, Some(&changes.substitutes)),
        )?;
        output.serialize_field(
            "decisions",
            &RuleOverlay(&self.0.decisions, Some(&changes.decisions)),
        )?;
        output.serialize_field(
            "settlements",
            &RuleOverlay(&self.0.settlements, Some(&changes.settlements)),
        )?;
        output.serialize_field(
            "conversion_domains",
            &Joined(&self.0.conversion_domains, &changes.domains),
        )?;
        output.serialize_field(
            "terminal_used",
            &RuleOverlay(&self.0.terminal_used, Some(&changes.terminal_used)),
        )?;
        output.serialize_field(
            "retained_residuals",
            &RuleOverlay(&self.0.retained_residuals, Some(&changes.residuals)),
        )?;
        output.end()
    }
}

struct Appended<'a, T>(&'a [T], &'a [&'a T]);
impl<T: Serialize> Serialize for Appended<'_, T> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(self.0.iter().chain(self.1.iter().copied()))
    }
}
struct Joined<'a>(
    &'a std::collections::BTreeSet<String>,
    &'a std::collections::BTreeSet<&'a str>,
);
impl Serialize for Joined<'_> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeSeq;
        let mut seq = s.serialize_seq(Some(self.0.len() + self.1.len()))?;
        let mut added = self.1.iter().copied().peekable();
        for key in self.0 {
            while added.peek().is_some_and(|k| *k < key.as_str()) {
                seq.serialize_element(added.next().unwrap())?;
            }
            seq.serialize_element(key)?;
        }
        for key in added {
            seq.serialize_element(key)?;
        }
        seq.end()
    }
}
