//! Causal receipt read-model verification, native authority roots, and commit settlement.

use super::{
    AgentCausalReceiptV1, AgentDelegationAuthorizationV1, AgentDelegationGrantV1, Ledger, World,
    budget_key, controls, denied,
};
use crate::cognition_recovery::WorldCommitRecordV1;
use crate::{Action, DomainEvent, WorldError, WorldEventBody};
use serde_json::{Value, json};

impl World {
    /// Read model only. Domain journal and commit marker remain effect truth.
    pub fn agent_causal_receipts(
        &self,
        agent_id: &str,
    ) -> Result<Vec<AgentCausalReceiptV1>, WorldError> {
        let ledger = self.delegation_ledger()?;
        let mut receipts: Vec<_> = ledger
            .receipts
            .values()
            .filter(|r| r.agent_id == agent_id)
            .cloned()
            .collect();
        receipts.sort_by_key(|r| r.action_id);
        for receipt in &receipts {
            let lineage = self.read_runtime_receipt_lineage(&receipt.receipt_id)?;
            if lineage.agent_id != receipt.agent_id
                || lineage.action_id != format!("action:{}", receipt.action_id)
            {
                return Err(denied("receipt_lineage_conflict"));
            }
            let actual: Result<Vec<Value>, WorldError> = receipt
                .domain_event_refs
                .iter()
                .map(|id| {
                    let event = self
                        .journal
                        .events
                        .iter()
                        .find(|event| event.id == *id)
                        .ok_or_else(|| denied("domain_reference_unavailable"))?;
                    if event.caused_by != Some(crate::CausedBy::Action(receipt.action_id)) {
                        return Err(denied("domain_reference_action_mismatch"));
                    }
                    match &event.body {
                        WorldEventBody::Domain(domain) => {
                            serde_json::to_value(domain).map_err(WorldError::from)
                        }
                        WorldEventBody::ModuleStateUpdated(update)
                            if update.module_id
                                == oasis7_agent_api::spatial_beacon::M4_SPATIAL_BEACON_STATE_KEY =>
                        {
                            Ok(json!({
                                "module_id": update.module_id,
                                "trace_id": update.trace_id,
                            }))
                        }
                        _ => Err(denied("domain_reference_invalid")),
                    }
                })
                .collect();
            if json!(actual?) != receipt.actual_consequence {
                return Err(denied("domain_projection_conflict"));
            }
        }
        Ok(receipts)
    }

    /// Stable native authority definitions. Spending and receipts are deliberately
    /// excluded: a committed action must still be able to settle its outcome.
    pub fn native_task_authorization_root(&self, agent_id: &str) -> Result<String, WorldError> {
        self.verify_capability_authorization_root()?;
        let ledger = self.delegation_ledger()?;
        let grants: Vec<_> = ledger
            .grants
            .values()
            .filter(|g| g.agent_id == agent_id)
            .collect();
        for grant in &grants {
            self.validate_grant_source(grant)?;
        }
        let controls: Vec<_> = ledger
            .controls
            .values()
            .filter_map(controls::ControlLedgerEntry::as_owner_control)
            .filter(|r| r.control.agent_id == agent_id)
            .map(|r| (&r.owner_id, &r.control, &r.disposition))
            .collect();
        let policies = self.standing_policies_for_authority_root(&ledger, agent_id);
        if policies.is_empty() {
            crate::service_admission::request_digest(
                "native-task-authorization/v1",
                &(agent_id, grants, controls),
            )
        } else {
            crate::service_admission::request_digest(
                "native-task-authorization/v1",
                &(agent_id, grants, controls, policies),
            )
        }
        .map_err(|_| denied("native_authority_digest_unavailable"))
    }

    pub(super) fn delegation_authorization(
        &self,
        ledger: &Ledger,
        grant: &AgentDelegationGrantV1,
    ) -> Result<AgentDelegationAuthorizationV1, WorldError> {
        let spent = *ledger.spent.get(&budget_key(grant)?).unwrap_or(&0);
        Ok(AgentDelegationAuthorizationV1 {
            grant: grant.clone(),
            cost_units: 0,
            spent_units: spent,
            remaining_units: grant
                .limit_units
                .checked_sub(spent)
                .ok_or_else(|| denied("budget_corrupt"))?,
        })
    }

    pub fn agent_delegation_authorizations(
        &self,
        agent_id: &str,
    ) -> Result<Vec<AgentDelegationAuthorizationV1>, WorldError> {
        let ledger = self.delegation_ledger()?;
        ledger
            .grants
            .values()
            .filter(|g| g.agent_id == agent_id)
            .map(|grant| self.delegation_authorization(&ledger, grant))
            .collect()
    }

    pub(in crate::world) fn finish_agent_causal_commit(
        &self,
        post_step_world: &Self,
        next: &mut Value,
        marker: &WorldCommitRecordV1,
        action: &Action,
        events: &[crate::WorldEvent],
    ) -> Result<(), WorldError> {
        let mut ledger =
            self.load_committable_ledger_for_finish(next, &marker.decision_request_id)?;
        let decision = ledger.decisions.get(&marker.decision_request_id).cloned();
        let context = decision
            .as_ref()
            .map(|d| d.context.clone())
            .unwrap_or_default();
        let authorization = decision
            .as_ref()
            .map(|d| self.validate_delegation_decision(d, action))
            .transpose()?
            .flatten();
        let action_id = marker
            .action_id
            .strip_prefix("action:")
            .and_then(|v| v.parse().ok())
            .ok_or_else(|| denied("action_id_invalid"))?;
        let mut references = Vec::new();
        let mut actual = Vec::new();
        let mut rejection = None;
        let mut hard_boundary = None;
        for event in events {
            if event.caused_by != Some(crate::CausedBy::Action(action_id)) {
                continue;
            }
            if let WorldEventBody::Domain(domain) = &event.body {
                let relevant = match domain {
                    DomainEvent::WorldRuleCommitted {
                        action_id: id,
                        actor_id,
                        ..
                    } => *id == action_id && action.actor_id() == Some(actor_id.as_str()),
                    DomainEvent::AgentMoved { agent_id, .. } => {
                        action.actor_id() == Some(agent_id.as_str())
                    }
                    DomainEvent::MaterialTransferred { transfer_id, .. } => {
                        *transfer_id == Some(action_id)
                    }
                    DomainEvent::MaterialTransitStarted { job_id, .. } => *job_id == action_id,
                    DomainEvent::RecipeStarted { job_id, .. } => *job_id == action_id,
                    DomainEvent::FactoryBuildStarted { job_id, .. } => *job_id == action_id,
                    DomainEvent::ActionRejected {
                        action_id: id,
                        reason,
                    } if *id == action_id => {
                        rejection = Some(format!("{reason:?}"));
                        if matches!(reason, crate::RejectReason::RuleDenied { .. }) {
                            hard_boundary = rejection.clone();
                        }
                        true
                    }
                    _ => false,
                };
                if relevant {
                    references.push(event.id);
                    actual.push(serde_json::to_value(domain)?);
                }
            } else if let WorldEventBody::ModuleStateUpdated(update) = &event.body
                && update.module_id == oasis7_agent_api::spatial_beacon::M4_SPATIAL_BEACON_STATE_KEY
                && oasis7_agent_api::spatial_beacon::decode_site_beacon_body_action(action)
                    .is_some()
            {
                references.push(event.id);
                actual.push(json!({
                    "module_id": update.module_id,
                    "trace_id": update.trace_id,
                }));
            }
        }
        // A committed cognition receipt means its transaction settled, not
        // necessarily that a domain action produced the expected effect.
        let applied = rejection.is_none() && !actual.is_empty();
        let supported =
            matches!(
                action,
                Action::WorldRule { .. }
                    | Action::MoveAgent { .. }
                    | Action::BuildFactory { .. }
                    | Action::BuildFactoryWithModule { .. }
                    | Action::TransferMaterial { .. }
                    | Action::ScheduleRecipe { .. }
                    | Action::ScheduleEssentialRecipe { .. }
                    | Action::ScheduleRecipeWithModule { .. }
            ) || oasis7_agent_api::spatial_beacon::decode_site_beacon_body_action(action).is_some();
        let mut authorization = authorization;
        if applied && let Some(auth) = authorization.as_mut() {
            auth.spent_units = auth
                .spent_units
                .checked_add(auth.cost_units)
                .ok_or_else(|| denied("budget_overflow"))?;
            auth.remaining_units = auth
                .grant
                .limit_units
                .checked_sub(auth.spent_units)
                .ok_or_else(|| denied("budget_exhausted"))?;
            ledger
                .spent
                .insert(budget_key(&auth.grant)?, auth.spent_units);
        }
        let intent = context
            .intent_id
            .as_ref()
            .and_then(|id| self.state.agent_intent_ledger.get(id));
        for control_id in &context.owner_control_refs {
            if let Some(control) = ledger
                .controls
                .get_mut(control_id)
                .and_then(controls::ControlLedgerEntry::as_owner_control_mut)
            {
                control.consumed_receipt_id = Some(marker.receipt_id.clone());
            }
        }
        post_step_world.settle_standing_policy_in_causal_commit(
            &mut ledger,
            decision.as_ref(),
            action,
            &marker.receipt_id,
            applied,
            rejection.as_deref(),
            events,
        )?;
        let effect_intent_id = intent.and_then(|i| i.effect_intent_id.clone());
        let receipt = AgentCausalReceiptV1 {
            receipt_id: marker.receipt_id.clone(),
            commit_id: marker.commit_id.clone(),
            agent_id: marker.agent_id.clone(),
            intent_id: context.intent_id,
            effect_intent_id,
            action_id,
            action_kind: serde_json::to_value(action)?
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_string(),
            domain_event_refs: references,
            disposition: if applied {
                "applied"
            } else if supported || rejection.is_some() {
                "not_applied"
            } else {
                "unavailable"
            }
            .into(),
            primary_reason: rejection.clone().or(context.reason),
            next_step: if applied {
                "observe_domain_result"
            } else {
                "replan_required"
            }
            .into(),
            expected_consequence: context.expected_consequence,
            actual_consequence: json!(actual),
            alternative: context.alternative,
            stakes: context.stakes,
            evidence_refs: context.evidence_refs,
            correction_refs: context.correction_refs,
            interruption_refs: context.interruption_refs,
            authorization,
            dissent: context.dissent,
            override_actor: context.override_actor,
            hard_boundary,
            owner_control_refs: context.owner_control_refs,
            policy_id: context.policy_id,
        };
        ledger.receipts.insert(marker.receipt_id.clone(), receipt);
        next["agent_delegation"] = serde_json::to_value(ledger)?;
        next.as_object_mut()
            .ok_or_else(|| denied("cognition_invalid"))?
            .remove("agent_delegation_active_decision");
        Ok(())
    }
}
