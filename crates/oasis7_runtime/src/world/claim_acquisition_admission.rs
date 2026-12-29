use super::World;
use crate::{ActionId, DomainEvent, RejectReason, WorldError, WorldEventBody};
pub(super) use oasis7_runtime_paged_domain_steps::world::claim_acquisition_admission::*;

use oasis7_world_state::world_rules::industrial_claim_read::ClaimOccupancy;

struct Wave2AwareHotRead<'a>(HotRead<'a>);
macro_rules! delegate_hot_read {
    ($($m:ident($($a:ident : $t:ty),*) -> $r:ty;)*) => {
        $(fn $m(&mut self, $($a: $t),*) -> Result<$r, Self::Error> { self.0.$m($($a),*) })*
    };
}
impl AcquisitionRead for Wave2AwareHotRead<'_> {
    type Error = <HotRead<'static> as AcquisitionRead>::Error;
    delegate_hot_read! {
        actor_exists(id: &str) -> bool;
        reserved_supplier(id: &str) -> bool;
        has_claim(id: &str) -> bool;
        manufactured(id: &str) -> bool;
        bound(id: &str) -> bool;
        owned(id: &str) -> usize;
        occupancy(claimer: &str, target: &str) -> Result<ClaimOccupancy, &'static str>;
        funding(id: &str) -> ClaimFunding;
    }
    fn reputation(&mut self, id: &str) -> Result<i64, Self::Error> {
        crate::domains::industrial::phase4_wave2_adapter::resolve_phase4_wave2_acquisition_reputation(self.0.0, id)
            .map_or_else(|| self.0.reputation(id), Ok)
    }
}

pub(super) fn hot_claim(
    world: &World,
    action_id: ActionId,
    claimer: &str,
    target: &str,
) -> Result<WorldEventBody, WorldError> {
    let decision = decide_acquisition(
        claimer,
        target,
        &mut Wave2AwareHotRead(HotRead(&world.state)),
    )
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
