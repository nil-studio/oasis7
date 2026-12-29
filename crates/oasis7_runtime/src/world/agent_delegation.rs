//! Player delegation is distinct from WASM capabilities. The host binds a
//! quote to an exact decision; only the existing cognition transaction can
//! publish its debit and domain references.
use super::World;
use super::transition::{
    BorrowedWorldView, DurableCommitConfirmation, PreparedStagedCommit, RootInstallContext,
    StagedTransition, SubsystemDelta, TransitionContext, TransitionReject,
};
use crate::cognition_recovery::cognition_digest_v1;
use crate::service_admission::participant_write::check_unversioned_agent;
use crate::{Action, WorldError};
use oasis7_agent_api::game::DelegatedActionKindV1;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::BTreeMap;
#[path = "agent_delegation_controls.rs"]
pub(crate) mod controls;
#[path = "agent_delegation_decision.rs"]
mod decision;
#[path = "agent_delegation_projection.rs"]
mod genesis_projection;
#[path = "agent_delegation_receipts.rs"]
mod receipts;
#[path = "standing_policy_runtime.rs"]
pub(crate) mod standing_policy_runtime;
pub use controls::{AgentOwnerControlKindV1, AgentOwnerControlV1};
pub(super) use genesis_projection::visit as visit_iws_delegation_projection;

pub use oasis7_agent_api::world_quote::AgentDelegationGrantV1;

pub use oasis7_agent_api::world_quote::AgentDelegationAuthorizationV1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct AgentDecisionCausalContextV1 {
    pub intent_id: Option<String>,
    pub expected_consequence: Value,
    pub alternative: Value,
    pub stakes: Value,
    pub reason: Option<String>,
    pub evidence_refs: Vec<String>,
    pub correction_refs: Vec<String>,
    pub interruption_refs: Vec<String>,
    pub dissent: Option<String>,
    pub override_actor: Option<String>,
    #[serde(default)]
    pub owner_control_refs: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentCausalReceiptV1 {
    pub receipt_id: String,
    pub commit_id: String,
    pub agent_id: String,
    pub intent_id: Option<String>,
    pub effect_intent_id: Option<String>,
    pub action_id: u64,
    pub action_kind: String,
    pub domain_event_refs: Vec<u64>,
    pub disposition: String,
    pub primary_reason: Option<String>,
    pub next_step: String,
    pub expected_consequence: Value,
    pub actual_consequence: Value,
    pub alternative: Value,
    pub stakes: Value,
    pub evidence_refs: Vec<String>,
    pub correction_refs: Vec<String>,
    pub interruption_refs: Vec<String>,
    pub authorization: Option<AgentDelegationAuthorizationV1>,
    pub dissent: Option<String>,
    pub override_actor: Option<String>,
    pub hard_boundary: Option<String>,
    #[serde(default)]
    pub owner_control_refs: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct AgentDelegationDecisionV1 {
    pub decision_request_id: String,
    pub agent_id: String,
    pub action_digest: String,
    pub grant_id: Option<String>,
    pub grant_revision: Option<u64>,
    pub quote_id: Option<String>,
    pub quoted_units: u64,
    pub quote_valid_until_tick: u64,
    pub context: AgentDecisionCausalContextV1,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct Ledger {
    #[serde(default)]
    grants: BTreeMap<String, AgentDelegationGrantV1>,
    #[serde(default)]
    spent: BTreeMap<String, u64>,
    #[serde(default)]
    decisions: BTreeMap<String, AgentDelegationDecisionV1>,

    #[serde(default)]
    receipts: BTreeMap<String, AgentCausalReceiptV1>,
    #[serde(default)]
    controls: BTreeMap<String, controls::ControlLedgerEntry>,
}

fn denied(reason: &str) -> WorldError {
    WorldError::ResourceBalanceInvalid {
        reason: format!("agent_delegation:{reason}"),
    }
}

fn budget_key(grant: &AgentDelegationGrantV1) -> Result<String, WorldError> {
    serde_json::to_string(&(
        &grant.grant_id,
        &grant.source_id,
        &grant.object_id,
        &grant.period_id,
    ))
    .map_err(WorldError::from)
}

fn action_scope(action: &Action) -> Option<(&'static str, String)> {
    match action {
        Action::WorldRule { command, .. } => Some((
            DelegatedActionKindV1::WorldRule.as_str(),
            command.authority_scope(),
        )),
        Action::MoveAgent { agent_id, .. } => {
            Some((DelegatedActionKindV1::MoveAgent.as_str(), agent_id.clone()))
        }
        Action::TransferMaterial {
            from_ledger,
            to_ledger,
            kind,
            ..
        } => Some((
            DelegatedActionKindV1::TransferMaterial.as_str(),
            format!("{from_ledger}->{to_ledger}:{kind}"),
        )),
        Action::BuildFactory { spec, .. } => Some((
            DelegatedActionKindV1::BuildFactory.as_str(),
            spec.factory_id.clone(),
        )),
        Action::BuildFactoryWithModule { spec, .. } => {
            Some(("BuildFactoryWithModule", spec.factory_id.clone()))
        }
        Action::ScheduleRecipe { factory_id, .. }
        | Action::ScheduleEssentialRecipe { factory_id, .. } => Some((
            DelegatedActionKindV1::ScheduleRecipe.as_str(),
            factory_id.clone(),
        )),
        // Recognize unsupported delegated module actions so admission cannot bypass
        // the authority boundary; issuance and native quotes remain unavailable.
        Action::ScheduleRecipeWithModule { factory_id, .. } => {
            Some(("ScheduleRecipeWithModule", factory_id.clone()))
        }
        Action::BodyAction { .. } => {
            let (_, Ok(command)) =
                oasis7_agent_api::spatial_beacon::decode_site_beacon_body_action(action)?
            else {
                return None;
            };
            let site_id = match command {
                oasis7_agent_api::spatial_beacon::SiteBeaconCommandV1::PostSiteBeacon {
                    site_id,
                    ..
                }
                | oasis7_agent_api::spatial_beacon::SiteBeaconCommandV1::FulfillSiteBeacon {
                    site_id,
                    ..
                }
                | oasis7_agent_api::spatial_beacon::SiteBeaconCommandV1::CancelSiteBeacon {
                    site_id,
                    ..
                } => site_id,
            };
            (!site_id.trim().is_empty())
                .then_some((DelegatedActionKindV1::SiteBeacon.as_str(), site_id))
        }
        _ => None,
    }
}

impl World {
    /// Test bootstrap only: retain the production source/object/budget validation.
    /// This is not an owner-facing grant issuance API.
    #[cfg(any(
        test,
        feature = "test-support",
        feature = "test_tier_required",
        feature = "test_tier_full"
    ))]
    pub fn install_test_native_delegation_grant(
        &mut self,
        grant: AgentDelegationGrantV1,
    ) -> Result<(), WorldError> {
        self.install_agent_delegation_grant(grant)
    }

    fn delegation_ledger(&self) -> Result<Ledger, WorldError> {
        match self.cognition.get("agent_delegation") {
            None | Some(Value::Null) => Ok(Ledger::default()),
            Some(value) => serde_json::from_value(value.clone()).map_err(WorldError::from),
        }
    }

    pub(in crate::world::agent_delegation) fn save_delegation_ledger(
        &mut self,
        ledger: &Ledger,
    ) -> Result<(), WorldError> {
        if self.cognition.is_null() {
            self.cognition = crate::cognition_recovery::default_cognition_persistence_projection();
        }
        self.cognition["agent_delegation"] =
            serde_json::to_value(ledger).map_err(WorldError::from)?;
        Ok(())
    }

    fn validate_grant_source(&self, grant: &AgentDelegationGrantV1) -> Result<(), WorldError> {
        // Membership is not governance authorization. No organization issuer
        // resolver exists on this native lane; it must fail closed.
        if grant.organization_id.is_some() {
            return Err(denied("organization_source_unsupported"));
        }
        let owner = self
            .current_agent_owner(&grant.agent_id)
            .ok_or_else(|| denied("owner_source_unavailable"))?;
        if owner.player_id != grant.owner_id
            || grant.issuer_id != grant.owner_id
            || grant.source_id != owner.source_id
        {
            return Err(denied("owner_source_changed"));
        }
        if !self.state.agents.contains_key(&grant.agent_id) {
            return Err(denied("agent_missing"));
        }
        Ok(())
    }

    /// Test bootstrap transaction; authenticated production issuance uses authorization below.
    #[cfg(any(
        test,
        feature = "test-support",
        feature = "test_tier_required",
        feature = "test_tier_full"
    ))]
    pub(crate) fn install_agent_delegation_grant(
        &mut self,
        grant: AgentDelegationGrantV1,
    ) -> Result<(), WorldError> {
        let mut ledger = self.delegation_ledger()?;
        self.stage_agent_delegation_grant_in_ledger(&mut ledger, grant)?;
        let commit = PreparedStagedCommit::new(
            super::prepared_base_head::WorldPreparedBaseHead::capture(self)?,
            None,
            AgentDelegationDelta {
                encoded_ledger: serde_json::to_value(&ledger)?,
            },
        );
        let prev_cognition = self
            .persistence_dir
            .borrow()
            .is_some()
            .then(|| self.cognition.clone());
        commit
            .install_confirmed_unchecked_head(self, DurableCommitConfirmation::Confirmed)
            .map_err(TransitionReject::into_world_error)?;
        if let Err(err) = self.persist_runtime_transaction_if_configured() {
            if let Some(prev) = prev_cognition {
                self.cognition = prev;
            }
            return Err(err);
        }
        Ok(())
    }

    pub(super) fn install_agent_delegation_with_authorization(
        &mut self,
        grant: AgentDelegationGrantV1,
    ) -> Result<AgentDelegationAuthorizationV1, WorldError> {
        let staged = StagedAgentDelegationGrant::new(grant);
        let commit = staged
            .prepare(
                &BorrowedWorldView::new(self)?,
                &TransitionContext::default(),
            )
            .map_err(TransitionReject::into_world_error)?;
        let prev_cognition = self
            .persistence_dir
            .borrow()
            .is_some()
            .then(|| self.cognition.clone());
        commit
            .install_confirmed_unchecked_head(self, DurableCommitConfirmation::Confirmed)
            .map_err(TransitionReject::into_world_error)?;
        if let Err(err) = self.persist_runtime_transaction_if_configured() {
            if let Some(prev) = prev_cognition {
                self.cognition = prev;
            }
            return Err(err);
        }
        Ok(staged
            .take_authorization()
            .expect("staged delegation authorization"))
    }
}

pub(crate) struct AgentDelegationDelta {
    pub(super) encoded_ledger: Value,
}
impl SubsystemDelta for AgentDelegationDelta {
    fn apply_infallible(self, ctx: &mut RootInstallContext<'_>) {
        let world = ctx.world_mut();
        if world.cognition.is_null() {
            world.cognition = crate::cognition_recovery::default_cognition_persistence_projection();
        }
        world.cognition["agent_delegation"] = self.encoded_ledger;
    }
}

pub(crate) struct StagedAgentDelegationGrant {
    pub(crate) grant: AgentDelegationGrantV1,
    pub(crate) authorization: RefCell<Option<AgentDelegationAuthorizationV1>>,
}
impl StagedAgentDelegationGrant {
    pub(crate) fn new(grant: AgentDelegationGrantV1) -> Self {
        Self {
            grant,
            authorization: RefCell::new(None),
        }
    }
    pub(crate) fn take_authorization(&self) -> Option<AgentDelegationAuthorizationV1> {
        self.authorization.borrow_mut().take()
    }
}
impl StagedTransition for StagedAgentDelegationGrant {
    type Delta = AgentDelegationDelta;
    fn prepare(
        &self,
        view: &BorrowedWorldView<'_>,
        _ctx: &TransitionContext,
    ) -> Result<PreparedStagedCommit<Self::Delta>, TransitionReject> {
        let (delta, authorization) = view
            .world()
            .prepare_agent_delegation_grant_delta(&self.grant)?;
        *self.authorization.borrow_mut() = Some(authorization);
        Ok(PreparedStagedCommit::new(
            view.base_head().clone(),
            None,
            delta,
        ))
    }
}

impl World {
    pub(super) fn prepare_agent_delegation_grant_delta(
        &self,
        grant: &AgentDelegationGrantV1,
    ) -> Result<(AgentDelegationDelta, AgentDelegationAuthorizationV1), WorldError> {
        let mut ledger = self.delegation_ledger()?;
        self.stage_agent_delegation_grant_in_ledger(&mut ledger, grant.clone())?;
        let authorization = self.delegation_authorization(&ledger, grant)?;
        Ok((
            AgentDelegationDelta {
                encoded_ledger: serde_json::to_value(&ledger)?,
            },
            authorization,
        ))
    }

    fn stage_agent_delegation_grant_in_ledger(
        &self,
        ledger: &mut Ledger,
        grant: AgentDelegationGrantV1,
    ) -> Result<(), WorldError> {
        self.validate_grant_source(&grant)?;
        if [
            &grant.grant_id,
            &grant.source_id,
            &grant.object_id,
            &grant.period_id,
        ]
        .iter()
        .any(|v| v.trim().is_empty())
            || grant.revision == 0
            || grant.limit_units == 0
            || grant.resource_kind != "electricity"
            || grant.valid_until_tick < grant.valid_from_tick
            || grant.action_kinds.is_empty()
            || grant
                .action_kinds
                .iter()
                .any(|kind| !DelegatedActionKindV1::is_allowed_str(kind))
        {
            return Err(denied("grant_invalid"));
        }
        if let Some(old) = ledger.grants.get(&grant.grant_id) {
            if old == &grant {
                return Ok(());
            }
            // Revisions may revoke/contract scope; a source/object/period or
            // owner change is a new grant, never a reset of this allowance.
            if grant.revision <= old.revision
                || budget_key(old)? != budget_key(&grant)?
                || old.owner_id != grant.owner_id
                || old.agent_id != grant.agent_id
                || old.limit_units != grant.limit_units
                || old.resource_kind != grant.resource_kind
                || old.valid_from_tick != grant.valid_from_tick
                || old.valid_until_tick != grant.valid_until_tick
                || grant
                    .action_kinds
                    .iter()
                    .any(|kind| !old.action_kinds.contains(kind))
            {
                return Err(denied("grant_revision_conflict"));
            }
        }
        if !grant.revoked {
            check_unversioned_agent(self, &grant.agent_id).map_err(denied)?;
        }
        ledger.grants.insert(grant.grant_id.clone(), grant);
        Ok(())
    }

    /// Production host binding: selects current scope and derives cost from
    /// the exact native action. No caller/provider accounting is accepted.
    pub(crate) fn bind_agent_causal_decision(
        &mut self,
        request_id: &str,
        agent_id: &str,
        action: &Action,
        context: AgentDecisionCausalContextV1,
    ) -> Result<(), WorldError> {
        let result = self.bind_agent_causal_decision_inner(
            request_id,
            agent_id,
            action,
            context.clone(),
            false,
        );
        if let Err(error) = &result {
            self.persist_agent_delegation_denial(agent_id, &context, error)?;
        }
        result
    }

    pub(in crate::world::agent_delegation) fn bind_agent_causal_decision_inner(
        &mut self,
        request_id: &str,
        agent_id: &str,
        action: &Action,
        mut context: AgentDecisionCausalContextV1,
        preview_only: bool,
    ) -> Result<(), WorldError> {
        let ledger = self.delegation_ledger()?;
        let scoped = action_scope(action);
        let mut grants: Vec<_> = ledger
            .grants
            .values()
            .filter(|g| {
                g.agent_id == agent_id
                    && scoped.as_ref().is_some_and(|(kind, object)| {
                        &g.object_id == object && g.action_kinds.iter().any(|v| v == *kind)
                    })
            })
            .collect();
        // Revoked records remain in the ledger for audit and original-result
        // recovery, but cannot compete with a newly authorized grant. Other
        // eligibility checks remain in validate_delegation_decision; expiration
        // or budget exhaustion must not silently select a different allowance.
        let had_scoped_grants = !grants.is_empty();
        grants.retain(|grant| !grant.revoked);
        if had_scoped_grants && grants.is_empty() {
            let action_digest =
                cognition_digest_v1("oasis7.cognition.action.v1", &serde_json::to_value(action)?);
            if !preview_only {
                self.escalate_standing_policy_on_revoked_grant_if_applicable(
                    request_id,
                    agent_id,
                    action,
                    &action_digest,
                    &context,
                )?;
            }
            return Err(denied("grant_revoked"));
        }
        if grants.len() > 1 {
            return Err(denied("grant_selection_ambiguous"));
        }
        let grant = grants.first().copied();
        if grant.is_none() && ledger.grants.values().any(|g| g.agent_id == agent_id) {
            return Err(denied("grant_scope_mismatch"));
        }
        let action_digest =
            cognition_digest_v1("oasis7.cognition.action.v1", &serde_json::to_value(action)?);
        self.apply_current_owner_control(&ledger, grant, &mut context)?;
        context.policy_id =
            self.resolve_effective_policy_id_for_action(&ledger, agent_id, action, &context)?;
        let decision = AgentDelegationDecisionV1 {
            decision_request_id: request_id.into(),
            agent_id: agent_id.into(),
            action_digest: action_digest.clone(),
            grant_id: grant.map(|g| g.grant_id.clone()),
            grant_revision: grant.map(|g| g.revision),
            quote_id: grant.map(|_| format!("native-electricity:{action_digest}")),
            quoted_units: if grant.is_some() {
                self.native_delegation_quote(action)?
            } else {
                0
            },
            quote_valid_until_tick: self.state.time.saturating_add(1),
            context,
        };
        if preview_only {
            self.bind_agent_delegation_decision_with_mode(decision, action, true)
        } else {
            self.bind_agent_delegation_decision(decision, action)
        }
    }

    /// Quote consumers read the exact validated host binding rather than
    /// independently selecting from the historical authorization read model.
    pub(crate) fn bound_agent_delegation_authorization(
        &self,
        request_id: &str,
        action: &Action,
    ) -> Result<Option<AgentDelegationAuthorizationV1>, WorldError> {
        let ledger = self.delegation_ledger()?;
        let decision = ledger
            .decisions
            .get(request_id)
            .ok_or_else(|| denied("decision_binding_required"))?;
        self.validate_delegation_decision(decision, action)
    }

    pub(crate) fn prepare_agent_delegation_commit(
        &mut self,
        request_id: &str,
        action: &Action,
    ) -> Result<(), WorldError> {
        let ledger = self.delegation_ledger()?;
        if let Some(decision) = ledger.decisions.get(request_id) {
            if decision.action_digest
                != cognition_digest_v1("oasis7.cognition.action.v1", &serde_json::to_value(action)?)
            {
                return Err(denied("decision_action_changed"));
            }
            self.validate_delegation_decision(decision, action)?;
            self.reserve_and_verify_standing_policy_at_commit(request_id, action)?;
            self.cognition["agent_delegation_active_decision"] = json!(request_id);
        } else if ledger
            .grants
            .values()
            .any(|g| action.actor_id() == Some(g.agent_id.as_str()))
        {
            return Err(denied("decision_binding_required"));
        }
        Ok(())
    }

    pub(super) fn delegation_action_admission(&self, action: &Action) -> Result<(), WorldError> {
        let ledger = self.delegation_ledger()?;
        if !ledger
            .grants
            .values()
            .any(|g| action.actor_id() == Some(g.agent_id.as_str()))
        {
            return Ok(());
        }
        let request_id = self
            .cognition
            .get("agent_delegation_active_decision")
            .and_then(Value::as_str)
            .ok_or_else(|| denied("decision_binding_required"))?;
        let decision = ledger
            .decisions
            .get(request_id)
            .ok_or_else(|| denied("decision_binding_required"))?;
        if decision.action_digest
            != cognition_digest_v1("oasis7.cognition.action.v1", &serde_json::to_value(action)?)
        {
            return Err(denied("decision_action_changed"));
        }
        self.validate_delegation_decision(decision, action)?;
        self.verify_standing_policy_at_commit(&ledger, decision, action)?;
        Ok(())
    }
}
