//! One paid proposal reducer candidate. Group admission stays with its caller.
#[cfg(all(test, feature = "test_tier_full"))]
#[path = "paged_tick_proposal_prepare_tests.rs"]
mod tests;

use super::{TickFrame, governance_rows::GovernanceRows};
use crate::world::{
    governance_proposal_transition::{
        ProposalAllocatorUpdate, ProposalStatusView, ProposalTransitionFailure,
        ProposalTransitionInput, ProposalTransitionWork, plan_proposal_transition,
    },
    paged_actions::PagedActionError,
};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_world_state::control_page_cbor::{
    ControlPageContext, GovernanceEventParts, ManifestParts, OwnedTickEvent, OwnedTickProposal,
    ProposalParts, ProposalStatusParts, WorldEventBodyParts,
};
use std::mem::size_of;

pub(super) struct PreparedProposalUpdate {
    id: crate::ProposalId,
    proposal: OwnedTickProposal,
    allocator: Option<ProposalAllocatorUpdate>,
}

/// The paid journal entry and latest proposal are built from one event.
pub(super) struct PreparedGovernanceTransition {
    event: OwnedTickEvent,
    proposal: PreparedProposalUpdate,
}

impl PreparedProposalUpdate {
    pub(super) fn proposal_id(&self) -> crate::ProposalId {
        self.id
    }

    pub(super) fn contribute<C: FnMut() -> bool>(
        self,
        rows: &mut GovernanceRows<'_>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(), PagedActionError> {
        rows.contribute_proposal(self.id, self.proposal, self.allocator, ctx)
    }
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    pub(super) fn prepare_proposal<'a>(
        &'a self,
        event: &'a crate::GovernanceEvent,
        maximum: usize,
    ) -> Result<Result<PreparedProposalUpdate, ProposalTransitionFailure<'a>>, PagedActionError>
    {
        self.contribute(|ctx| prepare(&self.governance, event, maximum, ctx))
    }

    pub(super) fn prepare_governed_proposal<'a>(
        &'a self,
        event: &'a crate::GovernanceEvent,
        maximum: usize,
    ) -> Result<Result<PreparedGovernanceTransition, ProposalTransitionFailure<'a>>, PagedActionError>
    {
        self.contribute(|ctx| {
            let stage = self
                .commands
                .stage
                .as_ref()
                .ok_or(PagedActionError::Invalid("governed proposal Stage missing"))?;
            let proposal = match prepare(&self.governance, event, maximum, ctx)? {
                Ok(proposal) => proposal,
                Err(rejected) => return Ok(Err(rejected)),
            };
            let event = ctx.construct_tick_event_parts(
                stage.module_event_metadata(),
                WorldEventBodyParts::Governance(GovernanceEventParts::borrow_fields(event)),
                maximum,
            )?;
            Ok(Ok(PreparedGovernanceTransition { event, proposal }))
        })
    }

    pub(super) fn publish_governed_proposal(
        &mut self,
        prepared: PreparedGovernanceTransition,
    ) -> Result<u64, PagedActionError> {
        let Self {
            control,
            commands,
            governance,
            ..
        } = self;
        let stage = commands
            .stage
            .as_mut()
            .ok_or(PagedActionError::Invalid("governed proposal Stage missing"))?;
        stage.append_indexed_governed_proposal_using(control, prepared.event, || {
            control.with_io(|tx, _, _, ctx| {
                tx.contribute(|_| prepared.proposal.contribute(governance, ctx))
            })
        })
    }

    pub(super) fn contribute_proposal(
        &mut self,
        prepared: PreparedProposalUpdate,
    ) -> Result<(), PagedActionError> {
        self.control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| prepared.contribute(&mut self.governance, ctx))
        })
    }
}

fn charge<C: FnMut() -> bool>(
    phase: ProposalTransitionWork<'_>,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(), PagedActionError> {
    let bytes = match phase {
        ProposalTransitionWork::InspectInput => size_of::<crate::GovernanceEvent>(),
        ProposalTransitionWork::ReadProposalPresence => size_of::<Option<&crate::Proposal>>(),
        ProposalTransitionWork::ReadProposalFields => size_of::<crate::Proposal>(),
        ProposalTransitionWork::ReadStatus => size_of::<crate::ProposalStatus>(),
        ProposalTransitionWork::ReadDecision => size_of::<crate::ProposalDecision>(),
        ProposalTransitionWork::ReadAppliedHash => size_of::<Option<&str>>(),
        ProposalTransitionWork::CompareText { left, right } => left
            .len()
            .checked_add(right.len())
            .ok_or(PagedActionError::Invalid("proposal comparison work"))?,
        ProposalTransitionWork::CompareTimeline => 2 * size_of::<crate::WorldTime>(),
        ProposalTransitionWork::PreviewProposalAllocator => 3 * size_of::<u64>(),
    };
    ctx.charge_work(
        1,
        u64::try_from(bytes).map_err(|_| PagedActionError::Invalid("proposal transition work"))?,
    )?;
    Ok(())
}

pub(super) fn prepare<'a, C: FnMut() -> bool>(
    rows: &'a GovernanceRows<'_>,
    event: &'a crate::GovernanceEvent,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Result<PreparedProposalUpdate, ProposalTransitionFailure<'a>>, PagedActionError> {
    ctx.contribute(|ctx| {
        ctx.qualify_owned_control_allocations()?;
        let input = ProposalTransitionInput::from_event(event, &mut |phase| charge(phase, ctx))?
            .ok_or(PagedActionError::Invalid(
                "proposal transition event domain",
            ))?;
        let (next, era) = rows.proposal_allocator(ctx)?;
        // Proposed replaces any same-key value without reading it in Hot.
        let previous = if matches!(input, ProposalTransitionInput::Proposed { .. }) {
            None
        } else {
            rows.proposal(input.proposal_id(), ctx)?
        };
        let plan =
            match plan_proposal_transition(input, previous, next, era, |phase| charge(phase, ctx))?
            {
                Ok(plan) => plan,
                Err(failure) => return Ok(Err(failure)),
            };
        let fields = plan.fields;
        let status = match fields.status {
            ProposalStatusView::Proposed => ProposalStatusParts::Proposed,
            ProposalStatusView::Shadowed { manifest_hash } => {
                ProposalStatusParts::Shadowed { manifest_hash }
            }
            ProposalStatusView::Approved {
                manifest_hash,
                approver,
            } => ProposalStatusParts::Approved {
                manifest_hash,
                approver,
            },
            ProposalStatusView::Rejected { reason } => ProposalStatusParts::Rejected { reason },
            ProposalStatusView::Applied { manifest_hash } => {
                ProposalStatusParts::Applied { manifest_hash }
            }
        };
        let proposal = ctx.construct_tick_proposal(
            ProposalParts {
                id: fields.id,
                author: fields.author,
                base_manifest_hash: fields.base_manifest_hash,
                manifest: ManifestParts::borrow_fields(fields.manifest),
                patch: fields.patch,
                queued_at_tick: &fields.queued_at_tick,
                not_before_tick: &fields.not_before_tick,
                activate_epoch: &fields.activate_epoch,
                timelock_ticks: fields.timelock_ticks,
                status,
            },
            maximum,
        )?;
        Ok(Ok(PreparedProposalUpdate {
            id: input.proposal_id(),
            proposal,
            allocator: plan.allocator_update(),
        }))
    })
}
