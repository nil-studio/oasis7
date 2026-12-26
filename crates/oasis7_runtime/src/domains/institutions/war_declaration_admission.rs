use std::convert::Infallible;
use oasis7_agent_api::world_action::ResourceKind;
use crate::{Action, ActionId, DomainEvent, RejectReason, World, WorldEventBody};
pub(crate) use oasis7_runtime_paged_domain_steps::domains::institutions::war_declaration_admission::*;

struct Hot<'a>(&'a World);

impl<'a> Read<'a> for Hot<'a> {
    type Error = Infallible;

    fn work(&mut self, _: u64, _: u64) -> Result<(), Infallible> {
        Ok(())
    }

    fn actor_exists(&mut self, actor: &str) -> Result<bool, Infallible> {
        Ok(self.0.state.agents.contains_key(actor))
    }

    fn war_exists(&mut self, id: &str) -> Result<bool, Infallible> {
        Ok(self.0.state.wars.contains_key(id))
    }

    fn members(&mut self, id: &str) -> Result<Option<&'a [String]>, Infallible> {
        Ok(self
            .0
            .state
            .alliances
            .get(id)
            .map(|row| row.members.as_slice()))
    }

    fn conflict(&mut self, aggressor: &str, defender: &str) -> Result<bool, Infallible> {
        Ok(self.0.alliance_has_active_war(aggressor) || self.0.alliance_has_active_war(defender))
    }

    fn stock(&mut self, actor: &str, kind: ResourceKind) -> Result<i64, Infallible> {
        Ok(self
            .0
            .state
            .agents
            .get(actor)
            .map_or(0, |cell| cell.state.resources.get(kind)))
    }
}

pub(crate) fn hot_declaration(
    world: &World,
    action_id: ActionId,
    action: &Action,
) -> WorldEventBody {
    let request = Request::from_action(action).expect("native DeclareWar action");
    let event = match evaluate(&request, &mut Hot(world)).unwrap_or_else(|never| match never {}) {
        Ok(declaration) => DomainEvent::WarDeclared {
            initiator_agent_id: request.initiator.to_owned(),
            war_id: declaration.id.to_owned(),
            aggressor_alliance_id: declaration.aggressor.to_owned(),
            defender_alliance_id: declaration.defender.to_owned(),
            objective: declaration.objective.to_owned(),
            intensity: declaration.intensity,
            mobilization_electricity_cost: declaration.electricity,
            mobilization_data_cost: declaration.data,
        },
        Err(denial) => DomainEvent::ActionRejected {
            action_id,
            reason: match denial {
                Denial::MissingActor => RejectReason::AgentNotFound {
                    agent_id: request.initiator.to_owned(),
                },
                Denial::Insufficient {
                    kind,
                    required,
                    available,
                } => RejectReason::InsufficientResource {
                    agent_id: request.initiator.to_owned(),
                    kind,
                    requested: required,
                    available,
                },
                denial => RejectReason::RuleDenied {
                    notes: vec![DenialNote(&denial, request.initiator).to_string()],
                },
            },
        },
    };
    WorldEventBody::Domain(event)
}
