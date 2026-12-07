//! Original governance admission at the ordinary front boundary.
//!
//! TickFrame::begin has already checked the real parent and ordinary scope.
//! The shared World gate repeats that scope check on that same immutable source;
//! both formal qualification sources are excluded. No signing, nonce minting,
//! signature success, sparse nonce update, or fallback parent is provided here.
use super::{FrontData, TickFrame};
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
    /// The driver must call this immediately after consuming the real front,
    /// before safe-alternative admission, economy resolution or any Rule phase.
    /// The result is only a completed original check, not actor/GEN authority.
    pub(super) fn validate_front_governance(
        &self,
        front: &FrontData,
        maximum: usize,
    ) -> Result<(), PagedActionError> {
        let stage = match self.commands.stage.as_ref() {
            Some(stage) => stage,
            None => {
                return self.control.with_io(|tx, _, _, ctx| {
                    tx.contribute(|_| {
                        ctx.contribute(|_| {
                            Err(PagedActionError::Invalid("tick governance Stage missing"))
                        })
                    })
                });
            }
        };
        stage.check_indexed_control(self.control)?;
        self.control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    ctx.qualify_owned_control_allocations()?;
                    if !front.original.uses_budget(ctx.memory_budget()) {
                        return Err(PagedActionError::Invalid("tick governance front pool"));
                    }
                    // The shared gate reads only source phase/Option discriminants and
                    // the Action tag. It never scans proof strings or signature maps.
                    ctx.charge_work(1, size_of::<crate::ActionEnvelope>() as u64)?;
                    let failure = match self
                        .owner
                        .state()
                        .world
                        .ordinary_action_governance_gate(&front.original)
                    {
                        Ok(()) => return Ok(()),
                        Err(failure) => failure,
                    };
                    let reason = match &failure {
                        GovernanceGateFailure::Ordinary(reason)
                        | GovernanceGateFailure::Authorization(reason) => *reason,
                    };
                    ctx.charge_work(
                        1,
                        u64::try_from(reason.len())
                            .map_err(|_| PagedActionError::Invalid("tick governance work"))?,
                    )?;
                    let bytes = size_of::<crate::WorldError>()
                        .checked_add(reason.len())
                        .ok_or(PagedActionError::Invalid("tick governance allocation"))?;
                    if bytes > maximum {
                        return Err(PagedActionError::Invalid("tick governance maximum bytes"));
                    }
                    let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
                    let reason = String::from(reason);
                    let error = match failure {
                        GovernanceGateFailure::Ordinary(_) => {
                            crate::WorldError::DistributedValidationFailed { reason }
                        }
                        GovernanceGateFailure::Authorization(_) => {
                            crate::WorldError::GovernancePolicyInvalid { reason }
                        }
                    };
                    Err(crate::world::effect_event_stage::StageError::PaidWorld {
                        error,
                        _fee: fee,
                    }
                    .into())
                })
            })
        })
    }
}

#[cfg(test)]
#[path = "paged_tick_governance_tests.rs"]
mod tests;
