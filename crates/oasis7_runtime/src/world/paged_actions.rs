//! Opt-in pending-actions owner. This does not implement a World tick or ACK.
use super::World;
use crate::{Action, ActionEnvelope, ActionId, CommittedRecipeOrigin};
use oasis7_formal_protocol::{
    incremental_execution::{
        ExecutionError, ExecutionTransaction, PreparedGuard, RootSetV1, SealedExecutionBindingV1,
    },
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation, ReservedValue};
pub use oasis7_world_state::control_page_cbor::PagedActionSnapshot;
use oasis7_world_state::{
    commitment_envelope::WorldCommitmentEnvelope, control_page_cbor::*, snapshot_view::SnapshotView,
};
use std::sync::Arc;
fn snapshot_authorization_view(snapshot: &oasis7_world_state::snapshot::Snapshot)
    -> oasis7_world_state::commitment_envelope::AuthorizationRootCommitmentView<'_> {
    oasis7_world_state::commitment_envelope::AuthorizationRootCommitmentView {
        grants: &snapshot.capability_grants_v2,
        revocation: &snapshot.capability_revocation_state,
        invocation_contexts: &snapshot.capability_invocation_contexts,
        budget_accounts: &snapshot.capability_budget_accounts,
        nonce_records: &snapshot.capability_nonce_records,
        receipts: &snapshot.capability_authorization_receipts,
        effect_receipt_links: &snapshot.capability_effect_receipt_links,
    }
}
#[derive(Debug)]
pub enum PagedActionError {
    Page(ControlPageError),
    Execution(ExecutionError),
    World(crate::WorldError),
    Invalid(&'static str),
    Unsupported(&'static str),
    Effects(PagedEffectFailure),
}
impl From<ControlPageError> for PagedActionError {
    fn from(e: ControlPageError) -> Self {
        Self::Page(e)
    }
}
impl From<ExecutionError> for PagedActionError {
    fn from(e: ExecutionError) -> Self {
        Self::Execution(e)
    }
}
impl From<crate::WorldError> for PagedActionError {
    fn from(e: crate::WorldError) -> Self {
        Self::World(e)
    }
}
impl From<oasis7_proto::memory_budget::MemoryLimitExceeded> for PagedActionError {
    fn from(e: oasis7_proto::memory_budget::MemoryLimitExceeded) -> Self {
        Self::Execution(ExecutionError::Memory(e))
    }
}
/// Sole World ownership; neither World references nor an into_inner escape exist.
pub struct PagedActionWorld<R> {
    world: Box<World>,
    event_allocations: super::effect_event_stage::EventStageAllocations,
    receipt_allocations: effects::ReceiptAllocations,
    effects: Option<EffectOwnerMetadata>,
    roots: Arc<ReservedValue<RootSetV1>>,
    source: Arc<R>,
    memory: MemoryBudget,
    _owner: MemoryReservation,
}
pub enum PagedActionRequest {
    Submit(Action),
    Governance(
        Action,
        oasis7_agent_api::world_action::GovernanceAuthorizationV1,
    ),
    Recipe(Action, CommittedRecipeOrigin),
    ConsumeFront,
    RemoveId(ActionId),
}
pub enum PagedActionOutcome {
    Submitted(ActionId),
    Consumed(Option<Box<ReservedValue<ActionEnvelope>>>),
    Removed(u64),
}
pub struct PreparedPagedActions<'a, R> {
    owner: &'a mut PagedActionWorld<R>,
    guard: PreparedGuard,
    metadata: ActionOwnerMetadata,
    outcomes: Vec<PagedActionOutcome>,
    _charge: MemoryReservation,
}
pub struct ReadyPagedActionInstall<'a, R> {
    prepared: PreparedPagedActions<'a, R>,
    roots: Arc<ReservedValue<RootSetV1>>,
}
impl<R: MerkleNodeReader + ValueNodeReader + Send + Sync> PagedActionWorld<R> {
    /// The caller retains its original World on failure. No partial root escapes.
    pub fn bootstrap<W: ValueNodeWriter, C: FnMut() -> bool>(
        mut world: Box<World>,
        roots: &RootSetV1,
        source: Arc<R>,
        sink: &mut W,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self, (Box<World>, PagedActionError)> {
        let result = (|| {
            let owner = ctx
                .memory_budget()
                .reserve(std::mem::size_of::<Self>(), MemoryClass::Ordinary)?;
            let root_charge = ctx
                .memory_budget()
                .reserve(8192 + roots.world_id.len(), MemoryClass::Ordinary)?;
            let metadata = ActionOwnerMetadata {
                next_id: world.next_action_id,
                era: world.next_action_id_era,
                evicted: world.runtime_backpressure_stats.pending_actions_evicted,
            };
            let data = bootstrap_indexed_actions(
                roots,
                &world.pending_actions,
                metadata,
                &*source,
                sink,
                ctx,
            )?;
            Ok::<_, PagedActionError>((owner, Arc::new(root_charge.retain((*data).clone()))))
        })();
        match result {
            Ok((owner, roots)) => {
                world.pending_actions.clear();
                world.pending_actions.shrink_to_fit();
                Ok(Self {
                    world,
                    event_allocations: Default::default(),
                    receipt_allocations: Default::default(),
                    effects: None,
                    roots,
                    source,
                    memory: ctx.memory_budget().clone(),
                    _owner: owner,
                })
            }
            Err(e) => Err((world, e)),
        }
    }
    /// Opt into the ordinary S1 Effects profile without exposing a second World.
    /// An unsupported profile or failed migration returns this owner unchanged.
    pub fn bootstrap_effects<W: ValueNodeWriter, C: FnMut() -> bool>(
        mut self,
        sink: &mut W,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self, (Self, PagedActionError)> {
        // This check intentionally precedes context work, allocation and IO.
        if super::effect_event_stage::EffectEventStage::validate_profile(&self.world).is_err() {
            return Err((
                self,
                PagedActionError::Unsupported("legacy Formal/BFT Effects profile"),
            ));
        }
        let result = (|| {
            if self.effects.is_some() || !self.memory.same_pool(ctx.memory_budget()) {
                return Err(PagedActionError::Invalid("Effects migration state/pool"));
            }
            let metadata = EffectOwnerMetadata {
                next_id: self.world.next_intent_id,
                era: self.world.next_intent_id_era,
                pending_evicted: self
                    .world
                    .runtime_backpressure_stats
                    .pending_effects_evicted,
                inflight_evicted: self
                    .world
                    .runtime_backpressure_stats
                    .inflight_effects_evicted,
                dispatch_blocked: self
                    .world
                    .runtime_backpressure_stats
                    .inflight_effect_dispatch_blocked,
                next_event_id: self.world.next_event_id,
                next_event_era: self.world.next_event_id_era,
                event_batch_count: 0,
                event_batch_hash: [0; 32],
            };
            let root_charge = ctx
                .memory_budget()
                .reserve(8192 + self.roots.world_id.len(), MemoryClass::Ordinary)?;
            let roots = bootstrap_indexed_effects(
                &self.roots,
                EffectBootstrapView {
                    pending: &self.world.pending_effects,
                    inflight: &self.world.inflight_effects,
                    links: &self.world.capability_effect_receipt_links,
                },
                metadata,
                &*self.source,
                sink,
                ctx,
            )?;
            Ok::<_, PagedActionError>((metadata, Arc::new(root_charge.retain((*roots).clone()))))
        })();
        match result {
            Err(error) => Err((self, error)),
            Ok((metadata, roots)) => {
                // No operation below can fail. The one World loses its Hot copies
                // only after all isolated original and index pages are complete.
                self.world.pending_effects.clear();
                self.world.pending_effects.shrink_to_fit();
                self.world.inflight_effects.clear();
                self.world.capability_effect_receipt_links.clear();
                self.effects = Some(metadata);
                self.roots = roots;
                Ok(self)
            }
        }
    }
    pub fn roots(&self) -> &RootSetV1 {
        &self.roots
    }
    fn reject_unvalidated_control_prefix<C: FnMut() -> bool>(
        &self, tx: &ExecutionTransaction<'_, R>, ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(), PagedActionError> {
        if !tx.uses_budget(ctx.memory_budget()) || !self.memory.same_pool(ctx.memory_budget()) {
            return Err(PagedActionError::Invalid("control owner prefix pool"));
        }
        effects::reject_owned_prewrite(tx,
            oasis7_formal_protocol::incremental_state::StateNamespaceV1::Scheduler,
            ctx, |key| key.starts_with(b"oasis7.actions.")
                || key.starts_with(b"oasis7.control-queue.v1\0\x01")
                || key.starts_with(b"oasis7.control-queue.v2\0\x01"))?;
        if self.effects.is_some() {
            effects::reject_owned_prewrite(tx,
                oasis7_formal_protocol::incremental_state::StateNamespaceV1::Effects,
                ctx, |_| true)?;
        }
        Ok(())
    }
    /// One Actions frame on the existing World; no step or ACK is granted.
    pub fn prepare<'a, W: ValueNodeWriter, C: FnMut() -> bool>(
        &'a mut self,
        tx: &mut ExecutionTransaction<'_, R>,
        sink: &mut W,
        ctx: &mut ControlPageContext<'_, C>,
        requests: impl IntoIterator<Item = PagedActionRequest>,
        max_record_output: usize,
    ) -> Result<PreparedPagedActions<'a, R>, PagedActionError> {
        let (metadata, outcomes, charge) = tx.contribute(|tx| ctx.contribute(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            self.reject_unvalidated_control_prefix(tx, ctx)?;
            if tx.parent_fence().parent_roots != ctx.root_digest(&self.roots)?
                || !tx.uses_budget(ctx.memory_budget())
                || !self.memory.same_pool(ctx.memory_budget())
            {
                return Err(PagedActionError::Invalid("paged action parent/pool"));
            }
            let charge = ctx.memory_budget().reserve(
                // The batch charge outlives every outcome and pays the Box allocation
                // before any value is moved into it; the inner reservation pays children.
                64 * (std::mem::size_of::<PagedActionOutcome>()
                    + std::mem::size_of::<ReservedValue<ActionEnvelope>>())
                    + 4096,
                MemoryClass::Ordinary,
            )?;
            let mut metadata = read_action_owner_metadata(tx, &*self.source, ctx)?;
            if metadata != self.metadata() {
                return Err(PagedActionError::Invalid("action allocator cache/root"));
            }
            let mut outcomes = Vec::with_capacity(64);
            for request in requests {
                if outcomes.len() == 64 {
                    return Err(PagedActionError::Invalid("action batch hard cap"));
                }
                match request {
                    PagedActionRequest::ConsumeFront => {
                        let value = consume_indexed_action_front(
                            tx,
                            &*self.source,
                            sink,
                            ctx,
                            max_record_output,
                        )?;
                        outcomes.push(PagedActionOutcome::Consumed(value.map(Box::new)));
                    }
                    PagedActionRequest::RemoveId(id) => {
                        let n = edit_indexed_actions(
                            tx,
                            &*self.source,
                            sink,
                            ctx,
                            IndexedActionEdit::RemoveId(id),
                            max_record_output,
                        )?;
                        outcomes.push(PagedActionOutcome::Removed(n));
                    }
                    submit => {
                        let (action, authorization, origin) = match submit {
                            PagedActionRequest::Submit(a) => (a, None, None),
                            PagedActionRequest::Governance(a, g) => (a, Some(g), None),
                            PagedActionRequest::Recipe(a, o) => {
                                match &a {
                                    Action::ScheduleRecipe {
                                        requester_agent_id,
                                        factory_id,
                                        recipe_id,
                                        ..
                                    } if o.matches_recipe(
                                        requester_agent_id,
                                        factory_id,
                                        recipe_id,
                                    ) => {}
                                    _ => {
                                        return Err(PagedActionError::Invalid(
                                            "committed recipe origin action mismatch",
                                        ));
                                    }
                                }
                                (a, None, Some(o))
                            }
                            _ => unreachable!(),
                        };
                        let (id, next, era) =
                            World::preview_rolling_sequence_id(metadata.next_id, metadata.era);
                        let original = ActionEnvelope {
                            id,
                            action,
                            governance_authorization: authorization,
                            committed_recipe_origin: origin,
                        };
                        edit_indexed_actions(
                            tx,
                            &*self.source,
                            sink,
                            ctx,
                            IndexedActionEdit::Append(&original),
                            max_record_output,
                        )?;
                        metadata.next_id = next;
                        metadata.era = era;
                        let maximum =
                            self.world.runtime_memory_limits.max_pending_actions.max(1) as u64;
                        while indexed_action_count(tx, &*self.source, ctx)? > maximum {
                            edit_indexed_actions(
                                tx,
                                &*self.source,
                                sink,
                                ctx,
                                IndexedActionEdit::PopFront,
                                max_record_output,
                            )?;
                            metadata.evicted = metadata.evicted.saturating_add(1);
                        }
                        outcomes.push(PagedActionOutcome::Submitted(id));
                    }
                }
            }
            write_action_owner_metadata(tx, &*self.source, sink, ctx, metadata)?;
            Ok::<_, PagedActionError>((metadata, outcomes, charge))
        }))?;
        Ok(PreparedPagedActions {
            owner: self,
            guard: tx.guard(),
            metadata,
            outcomes,
            _charge: charge,
        })
    }
    fn metadata(&self) -> ActionOwnerMetadata {
        ActionOwnerMetadata {
            next_id: self.world.next_action_id,
            era: self.world.next_action_id_era,
            evicted: self
                .world
                .runtime_backpressure_stats
                .pending_actions_evicted,
        }
    }
    /// Complete old DTO. Cold action output is explicitly admitted; the remaining
    /// legacy Hot Snapshot's allocations retain their existing separate contract.
    pub fn snapshot<C: FnMut() -> bool>(
        &self,
        ctx: &mut ControlPageContext<'_, C>,
        max_action_output: usize,
    ) -> Result<PagedActionSnapshot, PagedActionError> {
        ctx.contribute(|ctx| {
            let view = SnapshotView::new_bounded(Arc::clone(&self.roots), Arc::clone(&self.source), ctx)?;
            let actions = view.indexed_action_snapshot(ctx, max_action_output)?;
            let effects = if self.effects.is_some() {
                let remaining = max_action_output.checked_sub(actions.reserved_control_bytes())
                    .ok_or(PagedActionError::Invalid("combined control snapshot limit"))?;
                Some(view.indexed_effect_snapshot(ctx, remaining)?)
            } else { None };
            let snapshot = actions.into_snapshot(self.world.snapshot());
            Ok(match effects { Some(effects) => snapshot.with_effects(effects)?, None => snapshot })
        })
    }
    pub fn commitment_envelope_v2<C: FnMut() -> bool>(
        &self, ctx: &mut ControlPageContext<'_, C>, max_action_output: usize,
    ) -> Result<WorldCommitmentEnvelope, PagedActionError> {
        ctx.contribute(|ctx| {
            use oasis7_world_state::commitment_envelope::{
                ControlContinuationCommitmentView, GovernanceSidecarCommitmentView,
                compute_business_state_root_digest32,
            };
            let snapshot = self.snapshot(ctx, max_action_output)?;
            if self.effects.is_none() {
                return Ok(WorldCommitmentEnvelope::v2_from_snapshot(&snapshot)?);
            }
            let view = SnapshotView::new_bounded(Arc::clone(&self.roots), Arc::clone(&self.source), ctx)?;
            let authorization_root = view.effect_authorization_root_data(
                &snapshot_authorization_view(&snapshot), ctx, max_action_output)?;
            // Preserve the old cached-root check, without a second cold map
            // capture or allocating another hexadecimal String.
            if !snapshot.capability_authorization_root.is_empty() {
                ctx.charge_work(1, 64 + snapshot.capability_authorization_root.len() as u64)?;
                let mut hex = [0u8; 64];
                for (n, byte) in authorization_root.iter().enumerate() {
                    hex[2*n] = b"0123456789abcdef"[(byte >> 4) as usize];
                    hex[2*n+1] = b"0123456789abcdef"[(byte & 15) as usize];
                }
                if snapshot.capability_authorization_root.as_bytes() != hex {
                    return Err(PagedActionError::Invalid("cached cold authorization root"));
                }
            }
            Ok(WorldCommitmentEnvelope::new_v2(
                compute_business_state_root_digest32(&snapshot.state, &snapshot.manifest, &snapshot.policies)?,
                authorization_root,
                GovernanceSidecarCommitmentView::from_snapshot(&snapshot).digest32()?,
                ControlContinuationCommitmentView::from_snapshot(&snapshot).digest32()?,
            ))
        })
    }

}
impl<'a, R> PreparedPagedActions<'a, R> {
    pub fn outcomes(&self) -> &[PagedActionOutcome] {
        &self.outcomes
    }
    /// Actual seal identity, not accepted/durable permission or payload authentication.
    pub fn qualify(
        self,
        binding: &SealedExecutionBindingV1,
        after: &RootSetV1,
    ) -> Result<ReadyPagedActionInstall<'a, R>, PagedActionError> {
        binding.validate_source_guard(&self.guard, &self.owner.memory)?;
        binding.validate_after_roots(after, &self.owner.memory)?;
        let charge = self
            .owner
            .memory
            .reserve(8192 + after.world_id.len(), MemoryClass::Ordinary)?;
        let roots = Arc::new(charge.retain(after.clone()));
        Ok(ReadyPagedActionInstall {
            prepared: self,
            roots,
        })
    }
}
impl<R> ReadyPagedActionInstall<'_, R> {
    /// No IO, allocation, canonical decoding or post-sync fallible callback.
    /// A real durable host must call this only after its own commit succeeds.
    pub fn install(self) -> ReservedValue<Vec<PagedActionOutcome>> {
        let Self { prepared, roots } = self;
        let PreparedPagedActions {
            owner,
            metadata,
            outcomes,
            _charge,
            ..
        } = prepared;
        owner.roots = roots;
        owner.world.next_action_id = metadata.next_id;
        owner.world.next_action_id_era = metadata.era;
        owner
            .world
            .runtime_backpressure_stats
            .pending_actions_evicted = metadata.evicted;
        _charge.retain(outcomes)
    }
}

#[cfg(test)]
#[path = "paged_actions_tests.rs"]
mod tests;

#[path = "paged_effects.rs"]
mod effects;
pub use effects::{
    PagedEffectFailure, PagedEffectOutcome, PagedEffectRequest, PreparedPagedEffects,
    ReadyPagedEffectInstall,
};
