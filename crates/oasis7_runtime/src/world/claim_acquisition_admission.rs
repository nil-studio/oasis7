use super::World;
use crate::{ActionId, DomainEvent, RejectReason, WorldError, WorldEventBody};
pub(super) use oasis7_runtime_paged_domain_steps::world::claim_acquisition_admission::*;

struct Wave2AwareHotRead<'a>(HotRead<'a>);

impl AcquisitionRead for Wave2AwareHotRead<'_> {
    type Error = <HotRead<'static> as AcquisitionRead>::Error;

    fn actor_exists(&mut self, id: &str) -> Result<bool, Self::Error> {
        self.0.actor_exists(id)
    }
    fn reserved_supplier(&mut self, id: &str) -> Result<bool, Self::Error> {
        self.0.reserved_supplier(id)
    }
    fn has_claim(&mut self, id: &str) -> Result<bool, Self::Error> {
        self.0.has_claim(id)
    }
    fn manufactured(&mut self, id: &str) -> Result<bool, Self::Error> {
        self.0.manufactured(id)
    }
    fn bound(&mut self, id: &str) -> Result<bool, Self::Error> {
        self.0.bound(id)
    }
    fn owned(&mut self, id: &str) -> Result<usize, Self::Error> {
        self.0.owned(id)
    }
    fn occupancy(
        &mut self,
        claimer: &str,
        target: &str,
    ) -> Result<
        Result<
            oasis7_world_state::world_rules::industrial_claim_read::ClaimOccupancy,
            &'static str,
        >,
        Self::Error,
    > {
        self.0.occupancy(claimer, target)
    }
    fn reputation(&mut self, id: &str) -> Result<i64, Self::Error> {
        if let Some(units) =
            crate::domains::industrial::phase4_wave2_adapter::resolve_phase4_wave2_acquisition_reputation(
                self.0.0, id,
            )
        {
            return Ok(units);
        }
        self.0.reputation(id)
    }
    fn funding(&mut self, id: &str) -> Result<ClaimFunding, Self::Error> {
        self.0.funding(id)
    }
}

pub(super) fn hot_claim(
    world: &World,
    action_id: ActionId,
    claimer: &str,
    target: &str,
) -> Result<WorldEventBody, WorldError> {
    let mut reader = Wave2AwareHotRead(HotRead(&world.state));
    let decision = decide_acquisition(claimer, target, &mut reader)
        .map_err(|error| resource_error(error.to_string()))?;
    let reason = match decision {
        Ok(input) => {
            let event = input.hot_event(world.current_governance_epoch());
            match super::agent_claim_economic_publication::PreparedAgentClaimEconomic::prepare(
                &world.state,
                &event,
                world.state.time,
            ) {
                Ok(_) => return Ok(WorldEventBody::Domain(event)),
                Err(error) => format!("claim agent rejected: {error:?}"),
            }
        }
        Err(denial) => match denial {
            Denial::MissingAgent(agent_id) => {
                return Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
                    action_id,
                    reason: RejectReason::AgentNotFound {
                        agent_id: agent_id.into(),
                    },
                }));
            }
            Denial::Fixed(reason) => reason.into(),
            Denial::AlreadyClaimed(target) => {
                format!("agent already claimed: target_agent_id={target}")
            }
            Denial::Industrial(reason) => format!("{:?}", resource_error(reason)),
            Denial::Quote { agent, reason } => format!(
                "claim agent rejected: {:?}",
                resource_error(format!(
                    "agent claim quote unavailable: claimer={agent} reason={reason}"
                ),)
            ),
            Denial::Funding(reason) => {
                format!("claim agent rejected: restricted/liquid funding unavailable: {reason}")
            }
        },
    };
    Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
        action_id,
        reason: RejectReason::RuleDenied {
            notes: vec![reason],
        },
    }))
}
