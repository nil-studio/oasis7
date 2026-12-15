//! Borrow the retained Runtime session authority beside an actual WAL writer loan.
use super::{ControlPageContext, PagedActionError, PagedActionWorld};
use crate::stage_s1::{
    anchored_writer::{QualifiedIntentAppend, QualifiedIntentTip},
    host_contract::SessionAuthorityView,
};
use crate::world::session_delegation::{authority_wire_id, session_authority_view};
use oasis7_formal_protocol::incremental_execution::RootSetV1;
use std::mem::size_of;

/// Canonical retained session evidence while the source root and original WAL
/// writer remain borrowed. Before using this evidence the Host must establish
/// that this owner came from semantic replay of the same durable originals.
/// The root digest and WAL tip alone don't establish how the owner was restored.
pub struct StageS1SessionAuthorityLoan<'a> {
    roots: &'a oasis7_proto::memory_budget::ReservedValue<RootSetV1>,
    world: &'a crate::World,
    tip: &'a QualifiedIntentTip,
    parent_root_digest: [u8; 32],
    actor: [u8; 32],
    view: Option<SessionAuthorityView>,
}

impl StageS1SessionAuthorityLoan<'_> {
    /// Check the master of this exact writer loan only on fresh registrations.
    /// Historical originals do not depend on continuing master eligibility.
    // dark: #8601
    pub fn registration_master_eligible<C: FnMut() -> bool>(
        &self,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<bool, crate::stage_s1::host_contract::HostAdmissionError> {
        if !self.roots.uses_budget(ctx.memory_budget()) {
            return Err(crate::stage_s1::host_contract::HostAdmissionError::RecoveryRequired);
        }
        self.world
            .stage_s1_registration_master_eligible(self.actor, ctx)
    }

    pub fn tip(&self) -> &QualifiedIntentTip {
        self.tip
    }

    pub fn parent_root_digest(&self) -> [u8; 32] {
        self.parent_root_digest
    }

    pub fn actor(&self) -> [u8; 32] {
        self.actor
    }

    pub fn view(&self) -> Option<&SessionAuthorityView> {
        self.view.as_ref()
    }
}

impl<R> PagedActionWorld<R> {
    /// Inspect retained session state at the borrowed writer's durable tick.
    /// A missing session is represented by an empty view within the same loan.
    // dark: #8601
    pub fn lend_stage_s1_session_authority<'a, C: FnMut() -> bool>(
        &'a self,
        writer: &'a QualifiedIntentAppend<'_>,
        actor: [u8; 32],
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<StageS1SessionAuthorityLoan<'a>, PagedActionError> {
        ctx.contribute(|ctx| {
            let state = self.state();
            let world = &state.world;
            let roots = &state.roots;
            let tip = writer.tip();
            ctx.qualify_owned_control_allocations()?;
            if !state.memory.same_pool(ctx.memory_budget())
                || !roots.uses_budget(ctx.memory_budget())
            {
                return Err(PagedActionError::Invalid("Stage S1 authority source pool"));
            }
            let manifest = &world.chain_resource_manifest;
            let wire_bytes =
                manifest.world_id.len() + manifest.genesis_ref.as_ref().map_or(0, String::len);
            ctx.charge_work(
                8,
                (size_of::<StageS1SessionAuthorityLoan<'_>>() + 2 * wire_bytes + 64) as u64,
            )?;
            if roots.world_id != manifest.world_id
                || authority_wire_id(world).map_err(PagedActionError::Invalid)? != tip.world()
            {
                return Err(PagedActionError::Invalid("Stage S1 authority world scope"));
            }
            let parent_root_digest = ctx.root_digest(roots)?;
            let view = match ctx.read_retained_stage_s1_session_authority(
                &world.capability_revocation_state.session_delegations,
                actor,
            )? {
                Some(row) => {
                    ctx.charge_work(12, 8 * row.certificate_bytes.len() as u64 + 96)?;
                    Some(
                        session_authority_view(row, tip.world(), actor, tip.tick())
                            .map_err(PagedActionError::Invalid)?,
                    )
                }
                None => None,
            };
            Ok(StageS1SessionAuthorityLoan {
                roots,
                world,
                tip,
                parent_root_digest,
                actor,
                view,
            })
        })
    }
}

impl<R> PagedActionWorld<R> {
    /// Authenticate a redelivery with the same retained state that advanced
    /// the durable watermark. The Host must still compare the physical bytes.
    // dark: #8601
    pub fn authenticate_stage_s1_redelivery<'wire, C: FnMut() -> bool>(
        &self,
        writer: &QualifiedIntentAppend<'_>,
        wire: &'wire [u8],
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<
        (
            crate::stage_s1::host_contract::VerifiedIntent<'wire>,
            oasis7_proto::orthogonal_intent::BlobRefList,
        ),
        crate::stage_s1::host_contract::HostAdmissionError,
    > {
        if self.state().roots.height != writer.tip().tick()
            || !self.state().memory.same_pool(ctx.memory_budget())
        {
            return Err(crate::stage_s1::host_contract::HostAdmissionError::RecoveryRequired);
        }
        crate::stage_s1::intent_wire::authenticate_gameplay_wire(
            &self.state().world,
            writer,
            wire,
            ctx,
        )
    }
}

impl<R> PagedActionWorld<R> {
    /// The installed paged height fixes the transport view's validity tick.
    // dark: #8601
    pub fn stage_s1_session_reader(&self) -> crate::stage_s1::intent_wire::SessionReader<'_> {
        crate::stage_s1::intent_wire::SessionReader::at_host_tick(
            &self.state().world,
            self.state().roots.height,
        )
    }
    pub fn stage_s1_uses_budget(&self, memory: &oasis7_proto::memory_budget::MemoryBudget) -> bool {
        self.state().memory.same_pool(memory) && self.state().roots.uses_budget(memory)
    }
}
