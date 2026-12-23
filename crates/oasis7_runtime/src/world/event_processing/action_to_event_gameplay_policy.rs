//! Deterministic gameplay policy publication, separate from controller admission.
use super::*;

impl World {
    pub(super) fn gameplay_policy_event(
        &self,
        action_id: ActionId,
        action: &Action,
    ) -> Result<WorldEventBody, WorldError> {
        use crate::world::gameplay_policy_admission::{PolicyRequest, authorizes, initial_checks};
        let Some(request) = PolicyRequest::from_action(action) else {
            return Err(WorldError::GovernancePolicyInvalid {
                reason: "expected gameplay policy action".into(),
            });
        };
        if let Err(denial) = initial_checks(
            request,
            &mut (),
            |actor, _| Ok::<_, std::convert::Infallible>(self.state.agents.contains_key(actor)),
            |actor, _| {
                Ok(self
                    .state
                    .governance_proposals
                    .values()
                    .any(|row| authorizes(row, actor)))
            },
        )
        .unwrap()
        {
            return Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
                action_id,
                reason: denial.hot_reason(),
            }));
        }
        let mut normalized_blocked_agents = BTreeSet::new();
        for value in request.blocked {
            let candidate = value.trim();
            if candidate.is_empty() {
                continue;
            }
            if !self.state.agents.contains_key(candidate) {
                return Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
                    action_id,
                    reason: RejectReason::AgentNotFound {
                        agent_id: candidate.to_string(),
                    },
                }));
            }
            normalized_blocked_agents.insert(candidate.to_string());
        }
        let mut normalized_forbidden_location_ids = BTreeSet::new();
        for value in request.forbidden {
            let candidate = value.trim();
            if candidate.is_empty() {
                continue;
            }
            normalized_forbidden_location_ids.insert(candidate.to_string());
        }
        Ok(WorldEventBody::Domain(DomainEvent::GameplayPolicyUpdated {
            operator_agent_id: request.operator.to_owned(),
            electricity_tax_bps: request.electricity_tax,
            data_tax_bps: request.data_tax,
            power_trade_fee_bps: request.power_fee,
            max_open_contracts_per_agent: request.contract_quota,
            blocked_agents: normalized_blocked_agents.into_iter().collect(),
            forbidden_location_ids: normalized_forbidden_location_ids.into_iter().collect(),
        }))
    }
}
