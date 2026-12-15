//! Original governance admission at the ordinary Tick FIFO boundary.
use super::{FrontData, TickFrame};
use crate::world::effect_event_stage::StageError;
use crate::world::governance_authorization::GovernanceGateFailure;
use crate::world::paged_actions::PagedActionError;
use oasis7_formal_protocol::incremental_state::MerkleNodeReader;
use oasis7_formal_protocol::incremental_value::{ValueNodeReader, ValueNodeWriter};
use oasis7_proto::memory_budget::MemoryClass;
use std::mem::size_of;

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    /// Check the actual original before the driver can prepare or rewrite it.
    pub(super) fn next_governance_front(
        &self,
        maximum_original: usize,
        maximum_error: usize,
    ) -> Result<Option<FrontData>, PagedActionError> {
        let Some(front) = self.next_front(maximum_original)? else {
            return Ok(None);
        };
        self.validate_front_governance(&front, maximum_error)?;
        Ok(Some(front))
    }

    fn validate_front_governance(
        &self,
        front: &FrontData,
        maximum: usize,
    ) -> Result<(), PagedActionError> {
        self.contribute(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            ctx.charge_work(
                1,
                (size_of::<FrontData>() + size_of::<crate::ActionEnvelope>()) as u64,
            )?;
            if !front.original.uses_budget(ctx.memory_budget()) {
                return Err(PagedActionError::Invalid("tick governance front pool"));
            }
            let failure = match self
                .agents
                .projection_base()
                .ordinary_action_governance_gate(&front.original)
            {
                Ok(()) => return Ok(()),
                Err(failure) => failure,
            };
            reject_ordinary(failure, maximum, ctx)
        })
    }
}

pub(super) fn reject_ordinary<T, C: FnMut() -> bool>(
    failure: GovernanceGateFailure,
    maximum: usize,
    ctx: &mut oasis7_world_state::control_page_cbor::ControlPageContext<'_, C>,
) -> Result<T, PagedActionError> {
    let reason = match failure {
        GovernanceGateFailure::Ordinary(reason) | GovernanceGateFailure::Authorization(reason) => {
            reason
        }
    };
    ctx.charge_work(1, reason.len() as u64)?;
    let bytes = size_of::<crate::WorldError>()
        .checked_add(reason.len())
        .ok_or(PagedActionError::Invalid("tick governance allocation"))?;
    if bytes > maximum {
        return Err(PagedActionError::Invalid("tick governance maximum bytes"));
    }
    let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
    let reason = reason.to_owned();
    let error = match failure {
        GovernanceGateFailure::Ordinary(_) => {
            crate::WorldError::DistributedValidationFailed { reason }
        }
        GovernanceGateFailure::Authorization(_) => {
            crate::WorldError::GovernancePolicyInvalid { reason }
        }
    };
    Err(StageError::PaidWorld { error, _fee: fee }.into())
}

#[cfg(test)]
#[path = "paged_tick_governance_tests.rs"]
pub(super) mod tests;
