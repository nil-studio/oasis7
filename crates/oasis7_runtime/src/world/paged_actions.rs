//! Opt-in pending-actions owner. This does not implement a World tick or ACK.
use super::World;
#[path = "paged_replay.rs"]
mod replay;
pub use replay::{PagedReplayLimits, PreparedPagedReplay, ReadyPagedReplay};
#[path = "paged_command.rs"]
pub(in crate::world) mod commands;
#[cfg(all(test, feature = "test_tier_full"))]
pub(in crate::world) use commands::authorization::mixed::PagedMixedLegacyRequest;
pub use commands::authorization::mixed::{
    PagedMixedLimits, PagedMixedOutcome, PagedMixedRequest, PreparedPagedMixed, ReadyPagedMixed,
};
pub use commands::{
    PagedCommandRequest, PagedRawCommandRequest, PreparedPagedCommand, ReadyPagedCommandInstall,
};
#[cfg(not(target_arch = "wasm32"))]
#[path = "paged_stage_s1_authority_loan.rs"]
mod stage_s1_authority_loan;
// dark: #8600
#[allow(dead_code)]
#[path = "paged_stage_s1_session_owner.rs"]
mod stage_s1_session_owner;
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
#[cfg(not(target_arch = "wasm32"))]
pub use stage_s1_authority_loan::StageS1SessionAuthorityLoan;
use std::sync::Arc;
fn snapshot_authorization_view(
    snapshot: &oasis7_world_state::snapshot::Snapshot,
) -> oasis7_world_state::commitment_envelope::AuthorizationRootCommitmentView<'_> {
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
    Worker(crate::world::capability_authorization_command_stage::PaidCommandWorkerFailure),
    RuleWorker(super::paid_rule_worker::PaidRuleWorkerFailure),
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
    state: Option<Box<PagedOwnerState<R>>>,
}
struct PagedOwnerState<R> {
    world: Box<World>,
    batch_authorization: Option<MemoryReservation>,
    batch_threat: Option<(MemoryReservation, Option<MemoryReservation>)>,
    actor_bank: commands::authorization::tick::ActorBank,
    industry_bank: commands::authorization::tick::IndustryBank,
    event_allocations: super::effect_event_stage::EventStageAllocations,
    receipt_allocations: effects::ReceiptAllocations,
    stage_s1_session_allocations: stage_s1_session_owner::SessionAllocationBank,
    command_allocations: commands::authorization::CommandAllocations,
    command_fields: commands::fields::CommandFieldAllocations,
    effects: Option<EffectOwnerMetadata>,
    roots: Arc<ReservedValue<RootSetV1>>,
    source: Arc<R>,
    memory: MemoryBudget,
    _owner: Option<MemoryReservation>,
}
impl<R> PagedActionWorld<R> {
    // Kept private: the opaque owner never exposes a World reference.
    fn state(&self) -> &PagedOwnerState<R> {
        self.state.as_deref().expect("live paged owner")
    }
    fn state_mut(&mut self) -> &mut PagedOwnerState<R> {
        self.state.as_deref_mut().expect("live paged owner")
    }
    /// Verify world, genesis, and chain identity strictly without exposing `&World`.
    pub fn matches_chain_scope(
        &self,
        world_id: &str,
        genesis_digest: &str,
        chain_id: &str,
    ) -> bool {
        if world_id.is_empty()
            || world_id == "unbound"
            || genesis_digest.is_empty()
            || chain_id.is_empty()
            || chain_id == "unbound"
        {
            return false;
        }
        let state = self.state();
        let manifest = state.world.chain_resource_manifest();
        state.roots.world_id == world_id
            && manifest.world_id == world_id
            && manifest.genesis_ref.as_deref() == Some(genesis_digest)
            && manifest.chain_id == chain_id
    }
    pub fn memory_budget(&self) -> &MemoryBudget {
        &self.state().memory
    }
    pub fn active_rule_binding(&self) -> Option<&super::ActiveRuleBinding> {
        self.state().world.active_rule_binding()
    }
    pub fn clear_active_rule_binding(&mut self) {
        self.state_mut().world.clear_active_rule_binding();
    }
    pub fn set_active_rule_binding(
        &mut self,
        binding: super::ActiveRuleBinding,
    ) -> Result<(), PagedActionError> {
        if let super::ActiveRuleBinding::GovernedPlan(ref plan) = binding
            && !plan.uses_budget(&self.state().memory)
        {
            return Err(PagedActionError::Invalid(
                "VerifiedActiveRulePlan must share PagedActionWorld MemoryBudget pool",
            ));
        }
        self.state_mut()
            .world
            .set_active_rule_binding(binding)
            .map_err(|_| PagedActionError::Invalid("ActiveRuleBinding manifest validation failed"))
    }
}
impl<R> Drop for PagedActionWorld<R> {
    fn drop(&mut self) {
        if let Some(mut state) = self.state.take() {
            let fee = state._owner.take();
            // World and all of its paid children, then the State allocation,
            // are destroyed before this allocation's reservation is returned.
            drop(state);
            drop(fee);
        }
    }
}

#[path = "paged_action_contribution.rs"]
mod action_contribution;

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
/// Resource bounds for the opt-in command consumer. A stored original's
/// encoded length is distinct from a decoded Grant's requested allocations;
/// neither limit is an authorization fact or a caller-supplied heap model.
#[derive(Clone, Copy, Debug)]
pub struct PagedCommandLimits {
    pub maximum_grant_owned_bytes: usize,
    pub maximum_effect_original_bytes: usize,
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
        world: Box<World>,
        roots: &RootSetV1,
        source: Arc<R>,
        sink: &mut W,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self, (Box<World>, PagedActionError)> {
        let result = (|| {
            let owner = ctx.memory_budget().reserve(
                std::mem::size_of::<Self>() + std::mem::size_of::<PagedOwnerState<R>>(),
                MemoryClass::Ordinary,
            )?;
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
                let mut state = Box::new(PagedOwnerState {
                    batch_authorization: None,
                    batch_threat: None,
                    actor_bank: Default::default(),
                    industry_bank: Default::default(),
                    world,
                    event_allocations: Default::default(),
                    receipt_allocations: Default::default(),
                    stage_s1_session_allocations: Default::default(),
                    command_allocations: Default::default(),
                    command_fields: Default::default(),
                    effects: None,
                    roots,
                    source,
                    memory: ctx.memory_budget().clone(),
                    _owner: Some(owner),
                });
                state.world.pending_actions.clear();
                state.world.pending_actions.shrink_to_fit();
                Ok(Self { state: Some(state) })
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
        if super::effect_event_stage::EffectEventStage::validate_profile(&self.state().world)
            .is_err()
        {
            return Err((
                self,
                PagedActionError::Unsupported("legacy Formal/BFT Effects profile"),
            ));
        }
        let result = (|| {
            if self.state().effects.is_some() || !self.state().memory.same_pool(ctx.memory_budget())
            {
                return Err(PagedActionError::Invalid("Effects migration state/pool"));
            }
            let metadata = EffectOwnerMetadata {
                next_id: self.state().world.next_intent_id,
                era: self.state().world.next_intent_id_era,
                pending_evicted: self
                    .state()
                    .world
                    .runtime_backpressure_stats
                    .pending_effects_evicted,
                inflight_evicted: self
                    .state()
                    .world
                    .runtime_backpressure_stats
                    .inflight_effects_evicted,
                dispatch_blocked: self
                    .state()
                    .world
                    .runtime_backpressure_stats
                    .inflight_effect_dispatch_blocked,
                next_event_id: self.state().world.next_event_id,
                next_event_era: self.state().world.next_event_id_era,
                event_batch_count: 0,
                event_batch_hash: [0; 32],
            };
            let root_charge = ctx.memory_budget().reserve(
                8192 + self.state().roots.world_id.len(),
                MemoryClass::Ordinary,
            )?;
            let roots = bootstrap_indexed_effects(
                &self.state().roots,
                EffectBootstrapView {
                    pending: &self.state().world.pending_effects,
                    inflight: &self.state().world.inflight_effects,
                    links: &self.state().world.capability_effect_receipt_links,
                },
                metadata,
                &*self.state().source,
                sink,
                ctx,
            )?;
            Ok::<_, PagedActionError>((metadata, Arc::new(root_charge.retain((*roots).clone()))))
        })();
        match result {
            Err(error) => Err((self, error)),
            Ok((metadata, roots)) => {
                let state = self.state_mut();
                // No operation below can fail. The one World loses its Hot copies
                // only after all isolated original and index pages are complete.
                state.world.pending_effects.clear();
                state.world.pending_effects.shrink_to_fit();
                state.world.inflight_effects.clear();
                state.world.capability_effect_receipt_links.clear();
                state.effects = Some(metadata);
                state.roots = roots;
                Ok(self)
            }
        }
    }
    pub fn roots(&self) -> &RootSetV1 {
        &self.state().roots
    }
    fn reject_unvalidated_control_prefix<C: FnMut() -> bool>(
        &self,
        tx: &ExecutionTransaction<'_, R>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(), PagedActionError> {
        if !tx.uses_budget(ctx.memory_budget())
            || !self.state().memory.same_pool(ctx.memory_budget())
        {
            return Err(PagedActionError::Invalid("control owner prefix pool"));
        }
        effects::reject_owned_prewrite(
            tx,
            oasis7_formal_protocol::incremental_state::StateNamespaceV1::Scheduler,
            ctx,
            |key| {
                key.starts_with(b"oasis7.actions.")
                    || key.starts_with(b"oasis7.control-queue.v1\0\x01")
                    || key.starts_with(b"oasis7.control-queue.v2\0\x01")
            },
        )?;
        if self.state().effects.is_some() {
            effects::reject_owned_prewrite(
                tx,
                oasis7_formal_protocol::incremental_state::StateNamespaceV1::Effects,
                ctx,
                |_| true,
            )?;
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
        let (metadata, outcomes, charge) = tx.contribute(|tx| {
            ctx.contribute(|ctx| {
                ctx.qualify_owned_control_allocations()?;
                self.reject_unvalidated_control_prefix(tx, ctx)?;
                if tx.parent_fence().parent_roots != ctx.root_digest(&self.state().roots)?
                    || !tx.uses_budget(ctx.memory_budget())
                    || !self.state().memory.same_pool(ctx.memory_budget())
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
                let mut metadata = read_action_owner_metadata(tx, &*self.state().source, ctx)?;
                if metadata != self.metadata() {
                    return Err(PagedActionError::Invalid("action allocator cache/root"));
                }
                let mut outcomes = Vec::with_capacity(64);
                for request in requests {
                    if outcomes.len() == 64 {
                        return Err(PagedActionError::Invalid("action batch hard cap"));
                    }
                    outcomes.push(
                        action_contribution::ActionContributionIo {
                            tx,
                            source: &*self.state().source,
                            sink,
                            ctx,
                            metadata: &mut metadata,
                            maximum_pending: self
                                .state()
                                .world
                                .runtime_memory_limits
                                .max_pending_actions
                                .max(1) as u64,
                            maximum_original: max_record_output,
                        }
                        .apply(request)?,
                    );
                }
                write_action_owner_metadata(tx, &*self.state().source, sink, ctx, metadata)?;
                Ok::<_, PagedActionError>((metadata, outcomes, charge))
            })
        })?;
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
            next_id: self.state().world.next_action_id,
            era: self.state().world.next_action_id_era,
            evicted: self
                .state()
                .world
                .runtime_backpressure_stats
                .pending_actions_evicted,
        }
    }
    /// Retain the current immutable roots and exact page source for CheckpointWorker.
    // dark: #8601
    pub fn capture_stage_s1_checkpoint_view<C: FnMut() -> bool>(
        &self,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<SnapshotView<R>, PagedActionError> {
        let state = self.state();
        SnapshotView::new_bounded(Arc::clone(&state.roots), Arc::clone(&state.source), ctx)
            .map_err(PagedActionError::from)
    }

    /// Complete old DTO. Cold action output is explicitly admitted; the remaining
    /// legacy Hot Snapshot's allocations retain their existing separate contract.
    pub fn snapshot<C: FnMut() -> bool>(
        &self,
        ctx: &mut ControlPageContext<'_, C>,
        max_action_output: usize,
    ) -> Result<PagedActionSnapshot, PagedActionError> {
        ctx.contribute(|ctx| {
            let view = SnapshotView::new_bounded(
                Arc::clone(&self.state().roots),
                Arc::clone(&self.state().source),
                ctx,
            )?;
            let actions = view.indexed_action_snapshot(ctx, max_action_output)?;
            let effects = if self.state().effects.is_some() {
                let remaining = max_action_output
                    .checked_sub(actions.reserved_control_bytes())
                    .ok_or(PagedActionError::Invalid("combined control snapshot limit"))?;
                Some(view.indexed_effect_snapshot(ctx, remaining)?)
            } else {
                None
            };
            let snapshot = actions.into_snapshot(self.state().world.snapshot());
            Ok(match effects {
                Some(effects) => snapshot.with_effects(effects)?,
                None => snapshot,
            })
        })
    }
    pub fn commitment_envelope_v2<C: FnMut() -> bool>(
        &self,
        ctx: &mut ControlPageContext<'_, C>,
        max_action_output: usize,
    ) -> Result<WorldCommitmentEnvelope, PagedActionError> {
        ctx.contribute(|ctx| {
            use oasis7_world_state::commitment_envelope::{
                ControlContinuationCommitmentView, GovernanceSidecarCommitmentView,
                compute_business_state_root_digest32,
            };
            let snapshot = self.snapshot(ctx, max_action_output)?;
            if self.state().effects.is_none() {
                return Ok(WorldCommitmentEnvelope::v2_from_snapshot(&snapshot)?);
            }
            let view = SnapshotView::new_bounded(
                Arc::clone(&self.state().roots),
                Arc::clone(&self.state().source),
                ctx,
            )?;
            let authorization_root = view.effect_authorization_root_data(
                &snapshot_authorization_view(&snapshot),
                ctx,
                max_action_output,
            )?;
            // Preserve the old cached-root check, without a second cold map
            // capture or allocating another hexadecimal String.
            if !snapshot.capability_authorization_root.is_empty() {
                ctx.charge_work(1, 64 + snapshot.capability_authorization_root.len() as u64)?;
                let mut hex = [0u8; 64];
                for (n, byte) in authorization_root.iter().enumerate() {
                    hex[2 * n] = b"0123456789abcdef"[(byte >> 4) as usize];
                    hex[2 * n + 1] = b"0123456789abcdef"[(byte & 15) as usize];
                }
                if snapshot.capability_authorization_root.as_bytes() != hex {
                    return Err(PagedActionError::Invalid("cached cold authorization root"));
                }
            }
            Ok(WorldCommitmentEnvelope::new_v2(
                compute_business_state_root_digest32(
                    &snapshot.state,
                    &snapshot.manifest,
                    &snapshot.policies,
                )?,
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
        binding.validate_source_guard(&self.guard, &self.owner.state().memory)?;
        binding.validate_after_roots(after, &self.owner.state().memory)?;
        let charge = self
            .owner
            .state()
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
        let state = owner.state_mut();
        state.roots = roots;
        state.world.next_action_id = metadata.next_id;
        state.world.next_action_id_era = metadata.era;
        state
            .world
            .runtime_backpressure_stats
            .pending_actions_evicted = metadata.evicted;
        _charge.retain(outcomes)
    }
}

#[cfg(test)]
#[path = "paged_actions_tests.rs"]
pub(in crate::world) mod tests;

#[path = "paged_effects.rs"]
mod effects;
#[cfg(all(test, feature = "test_tier_full"))]
#[path = "paid_rule_preparation_tests.rs"]
mod rule_preparation_tests;
#[cfg(all(test, feature = "test_tier_full"))]
#[path = "paid_rule_worker_tests.rs"]
mod rule_worker_tests;
pub use effects::{
    PagedEffectFailure, PagedEffectOutcome, PagedEffectRequest, PreparedPagedEffects,
    ReadyPagedEffectInstall,
};

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "command_control_tests.rs"]
mod command_control_tests;

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "paged_safe_alternative_tests.rs"]
mod safe_alternative_tests;

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "paged_command_raw_tests.rs"]
mod raw_command_tests;

#[cfg(all(
    test,
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    feature = "wasmtime"
))]
#[path = "paged_command_raw_worker_tests.rs"]
pub(in crate::world) mod raw_command_worker_tests;

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    feature = "wasmtime"
))]
// keep(dead_code): capability-gated runtime RulePlan worker call budget settlement helpers
#[allow(dead_code)]
#[path = "paid_rule_call_budget.rs"]
pub(in crate::world) mod rule_call_budget;

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "paged_mixed_frame_tests.rs"]
mod mixed_frame_tests;

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    feature = "wasmtime",
    any(test, feature = "test-support")
))]
pub use commands::authorization::tick::rule_plan_bench::{
    RulePlanBenchRunConfig, run_full_tick_rule_plan_benchmark_to_json,
};
