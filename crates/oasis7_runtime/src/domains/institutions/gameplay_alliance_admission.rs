use std::convert::Infallible;
use crate::{Action, ActionId, DomainEvent, RejectReason, World, WorldEventBody};
pub(crate) use oasis7_runtime_paged_domain_steps::domains::institutions::gameplay_alliance_admission::*;

impl World {
    pub(crate) fn is_sc32_alliance_form_frozen(&self) -> bool {
        self.sc32_pilot_activation().is_some_and(|active| {
            active.pilot_kind == oasis7_world_state::Sc32PilotKindV1::Alliance
        })
    }
}

struct Hot<'a>(&'a World);

impl<'a> Read<'a> for Hot<'a> {
    type Error = Infallible;

    fn sc32_new_form_frozen(&self) -> bool {
        self.0.is_sc32_alliance_form_frozen()
    }

    fn work(&mut self, _: u64, _: u64) -> Result<(), Infallible> {
        Ok(())
    }

    fn actor_exists(&mut self, actor: &str) -> Result<bool, Infallible> {
        Ok(self.0.state.agents.contains_key(actor))
    }

    fn alliance_exists(&mut self, id: &str) -> Result<bool, Infallible> {
        Ok(self.0.state.alliances.contains_key(id))
    }

    fn current_alliance(&mut self, actor: &str) -> Result<Option<&'a str>, Infallible> {
        Ok(self.0.agent_alliance_id(actor))
    }
}

pub(crate) fn hot_form(world: &World, action_id: ActionId, action: &Action) -> WorldEventBody {
    let request = FormRequest::from_action(action).expect("native FormAlliance action");
    let event = match evaluate(&request, &mut Hot(world)).unwrap_or_else(|never| match never {}) {
        Ok(founding) => DomainEvent::AllianceFormed {
            proposer_agent_id: request.proposer.to_owned(),
            alliance_id: founding.key.to_owned(),
            members: founding
                .members
                .as_slice()
                .iter()
                .map(|member| (*member).to_owned())
                .collect(),
            charter: founding.charter.to_owned(),
        },
        Err(denial) => DomainEvent::ActionRejected {
            action_id,
            reason: match denial {
                Denial::MissingActor(id) => RejectReason::AgentNotFound {
                    agent_id: id.to_owned(),
                },
                denial => RejectReason::RuleDenied {
                    notes: vec![denial.to_string()],
                },
            },
        },
    };
    WorldEventBody::Domain(event)
}

impl<'a> MembershipRead<'a> for Hot<'a> {
    fn members(&mut self, key: &str) -> Result<Option<&'a [String]>, Infallible> {
        Ok(self
            .0
            .state
            .alliances
            .get(key)
            .map(|row| row.members.as_slice()))
    }

    fn active_war(&mut self, key: &str) -> Result<bool, Infallible> {
        Ok(self.0.alliance_has_active_war(key))
    }
}

pub(crate) fn hot_membership(
    world: &World,
    action_id: ActionId,
    operator: &str,
    key: &str,
    change: MembershipChange<'_>,
) -> WorldEventBody {
    use MembershipChange as Change;
    let event = match evaluate_membership(operator, key, change, &mut Hot(world))
        .unwrap_or_else(|never| match never {})
    {
        Ok(approved) => match approved.change {
            Change::Join(member) => DomainEvent::AllianceJoined {
                operator_agent_id: operator.to_owned(),
                alliance_id: approved.key.to_owned(),
                member_agent_id: member.to_owned(),
            },
            Change::Leave(member) => DomainEvent::AllianceLeft {
                operator_agent_id: operator.to_owned(),
                alliance_id: approved.key.to_owned(),
                member_agent_id: member.to_owned(),
            },
            Change::Dissolve(reason) => DomainEvent::AllianceDissolved {
                operator_agent_id: operator.to_owned(),
                alliance_id: approved.key.to_owned(),
                reason: reason.to_owned(),
                former_members: approved.members.to_vec(),
            },
        },
        Err(MembershipDenial::MissingActor(actor)) => DomainEvent::ActionRejected {
            action_id,
            reason: RejectReason::AgentNotFound {
                agent_id: actor.to_owned(),
            },
        },
        Err(denial) => DomainEvent::ActionRejected {
            action_id,
            reason: RejectReason::RuleDenied {
                notes: vec![denial.to_string()],
            },
        },
    };
    WorldEventBody::Domain(event)
}
