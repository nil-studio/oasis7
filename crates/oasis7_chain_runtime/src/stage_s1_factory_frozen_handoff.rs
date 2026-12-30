//! Scoped native worker handoff binding signed Frozen v3 environments and
//! consensus-fenced writer leases to Stage S1 live commits and WAL recovery.
//!
//! No `memfd` handle or native descriptor can escape the `with_native_input`
//! closure scope; unfenced writers, stale fence epochs, and cross-world/branch
//! Frozen materials fail closed before unsealing or dispatching a worker.
use crate::execution_bridge::formal_package::{
    VerifiedFrozenSnapshot, native_worker_handoff::with_native_input,
};
use crate::stage_s1_intent_classification::{
    BoundStreams, StageS1IntentOwner,
    factory_runtime::{FactoryHost, FactoryPages, Failure, invalid, io_failure, reborrow_fence},
};
use oasis7_chain_node_ops::stage_s1_snapshot_source::RetainedPageSource;
use oasis7_client_api::orthogonal_response::IntentReceipt;
use oasis7_distfs::controlled_authority::formal::{
    VerifiedAuthorityV1, VerifiedFormalCommitV1, coordinator::ExecutableFormalFrozenV1,
};
use oasis7_formal_protocol::incremental_execution::TransactionLimits;
use oasis7_proto::memory_budget::ReservedValue;
use oasis7_runtime::{
    PagedActionWorld, World,
    stage_s1::{
        anchored_writer::{AnchorRecoveryWork, WalFence, WalScope},
        host_contract::HostAdmissionError,
    },
    stage_s1_batch::{FactoryError, FactoryGenesis, FactoryInput, FactoryParent, FactoryProfile},
};
use oasis7_wasm_executor::bounded_worker::{WorkerExecutableV1, WorkerLimitsV1};
use oasis7_world_state::control_page_cbor::ControlPageError;
use oasis7_world_state::control_page_cbor::{ControlPageContext, StageS1OriginalLimits};
use std::{path::Path, sync::atomic::AtomicBool};

pub(crate) struct FrozenStageS1Authority<'a> {
    pub snapshot: &'a VerifiedFrozenSnapshot<'a>,
    pub frozen: &'a ExecutableFormalFrozenV1,
    pub authority: &'a VerifiedAuthorityV1,
    pub parent: &'a VerifiedFormalCommitV1,
}

pub(crate) struct FrozenWorkerBounds<'a> {
    pub transaction: TransactionLimits,
    pub original: StageS1OriginalLimits,
    pub maximum_owned: usize,
    pub worker: WorkerLimitsV1,
    pub image_limit: u64,
    pub cancelled: &'a AtomicBool,
}

struct ScopedHandoffFailure(Failure);

impl From<ControlPageError> for ScopedHandoffFailure {
    fn from(error: ControlPageError) -> Self {
        Self(Failure::Batch(FactoryError::Runtime(error.into())))
    }
}

impl From<Failure> for ScopedHandoffFailure {
    fn from(error: Failure) -> Self {
        Self(error)
    }
}

fn reborrow_executable<'a>(executable: &'a WorkerExecutableV1<'a>) -> WorkerExecutableV1<'a> {
    match *executable {
        WorkerExecutableV1::FixturePath(path) => WorkerExecutableV1::FixturePath(path),
        WorkerExecutableV1::SealedFd(file) => WorkerExecutableV1::SealedFd(file),
        WorkerExecutableV1::NativeBoundSealedFd { file, descriptor } => {
            WorkerExecutableV1::NativeBoundSealedFd { file, descriptor }
        }
    }
}

fn verify_frozen_scope<C: FnMut() -> bool>(
    expected_scope: WalScope,
    runtime: &PagedActionWorld<RetainedPageSource>,
    authority: &VerifiedAuthorityV1,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(), Failure> {
    let formal_world = &authority.definition().world;
    ctx.charge_work(
        8,
        (formal_world.world_id.len()
            + formal_world.genesis_digest.len()
            + formal_world.chain_id.len()) as u64,
    )
    .map_err(|e| Failure::Batch(FactoryError::Runtime(e.into())))?;
    let frozen_scope =
        WalScope::new(&formal_world.world_id, &formal_world.genesis_digest).map_err(io_failure)?;
    if frozen_scope != expected_scope
        || !runtime.matches_chain_scope(
            &formal_world.world_id,
            &formal_world.genesis_digest,
            &formal_world.chain_id,
        )
    {
        return Err(Failure::Admission(HostAdmissionError::Unauthorized(
            "signed Frozen scope mismatch",
        )));
    }
    Ok(())
}

// dark: #8601
#[allow(dead_code)]
pub(crate) trait FrozenFactoryHostExt<'lock>: Sized {
    #[expect(
        clippy::too_many_arguments,
        reason = "Live fenced commit binds Frozen authority, session originals, intent wires, CAS scope, worker bounds, live lease clock, and control budget explicitly."
    )]
    fn commit_with_signed_frozen<C: FnMut() -> bool>(
        &mut self,
        handoff: FrozenStageS1Authority<'_>,
        clock_ms: &mut dyn FnMut() -> u64,
        authority: &[oasis7_world_state::session_delegation::SessionAuthorityOriginal<'_>],
        wires: &[&[u8]],
        assets: &oasis7_cas::verified_retention::VerifiedAssetScope,
        bounds: FrozenWorkerBounds<'_>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<ReservedValue<Vec<IntentReceipt>>, Failure>;

    #[expect(
        clippy::too_many_arguments,
        reason = "Fenced WAL recovery binds directory, fence, Frozen authority, genesis World, page budgets, recovery work, worker bounds, and control budget explicitly."
    )]
    fn recover_with_signed_frozen<C: FnMut() -> bool>(
        directory: &Path,
        fence: WalFence<'lock>,
        handoff: FrozenStageS1Authority<'_>,
        world: Box<World>,
        pages: FactoryPages,
        work: &mut AnchorRecoveryWork,
        bounds: FrozenWorkerBounds<'_>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self, Failure>;
}

impl<'lock> FrozenFactoryHostExt<'lock> for FactoryHost<'lock> {
    /// Execute one live Stage S1 batch using the sealed `memfd` borrowed from
    /// a verified signed Frozen v3 closure under an active epoch-fenced writer,
    /// sampling `clock_ms` both pre-qualification and right before WAL confirmation.
    // dark: #8601
    #[allow(dead_code)]
    fn commit_with_signed_frozen<C: FnMut() -> bool>(
        &mut self,
        handoff: FrozenStageS1Authority<'_>,
        clock_ms: &mut dyn FnMut() -> u64,
        authority: &[oasis7_world_state::session_delegation::SessionAuthorityOriginal<'_>],
        wires: &[&[u8]],
        assets: &oasis7_cas::verified_retention::VerifiedAssetScope,
        bounds: FrozenWorkerBounds<'_>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<ReservedValue<Vec<IntentReceipt>>, Failure> {
        let pre_fence = self.advance_fenced_clock(clock_ms())?;
        verify_frozen_scope(
            self.owner.checkpoint_binding().scope,
            &self.runtime,
            handoff.authority,
            ctx,
        )?;
        // Qualify the live writer permit and epoch fence BEFORE unsealing or
        // dispatching the native worker so stale/expired credentials fail pre-dispatch.
        let p = self.owner.qualify_intent_parent(pre_fence, ctx)?;
        let tip = p.append.tip();
        if tip
            .fence_epoch()
            .is_none_or(|epoch| epoch == 0 || epoch < tip.committed_epoch())
            || tip.tick() != self.runtime.roots().height
        {
            return Err(Failure::Admission(HostAdmissionError::Unauthorized(
                "stale or unfenced Stage S1 writer credential",
            )));
        }
        let (sequencer, mut observed_post_ms) = match self.fence {
            WalFence::Fenced(seq, t) => (seq, t),
            WalFence::Local(_) => unreachable!("checked by advance_fenced_clock"),
        };
        observed_post_ms = observed_post_ms.max(clock_ms());
        let dispatch_fence = WalFence::Fenced(sequencer, observed_post_ms);
        let runtime = &mut self.runtime;
        let pages = &mut self.pages;
        let mut commit_clock = || {
            observed_post_ms = observed_post_ms.max(clock_ms());
            observed_post_ms
        };
        let result = crate::execution_bridge::formal_package::native_worker_handoff::with_native_input_for_commit(
            handoff.snapshot,
            handoff.frozen,
            handoff.authority,
            handoff.parent,
            bounds.image_limit,
            ctx,
            |executable, ctx| {
                if !matches!(executable, WorkerExecutableV1::NativeBoundSealedFd { .. }) {
                    return Err(ScopedHandoffFailure(invalid()));
                }
                let profile = FactoryProfile {
                    transaction: bounds.transaction,
                    original: bounds.original,
                    maximum_owned: bounds.maximum_owned,
                    executable,
                    worker: bounds.worker,
                    cancelled: bounds.cancelled,
                };
                runtime
                    .prepare_fenced_stage_s1_batch(
                        FactoryParent {
                            append: p.append,
                            table: p.watermarks,
                            binding: p.binding,
                            fence: dispatch_fence,
                        },
                        &mut commit_clock,
                        FactoryInput {
                            authority,
                            wires,
                            assets,
                        },
                        profile,
                        pages,
                        ctx,
                    )
                    .map_err(|e| ScopedHandoffFailure(Failure::Batch(e)))
            },
        )
        .map_err(|e| e.0);
        let _ = self.advance_fenced_clock(observed_post_ms);
        result
    }

    /// Reconstruct a Stage S1 host from physical WAL frames while holding the
    /// scoped `NativeBoundSealedFd` from a verified signed Frozen v3 closure.
    // dark: #8601
    #[allow(dead_code)]
    fn recover_with_signed_frozen<C: FnMut() -> bool>(
        directory: &Path,
        fence: WalFence<'lock>,
        handoff: FrozenStageS1Authority<'_>,
        world: Box<World>,
        mut pages: FactoryPages,
        work: &mut AnchorRecoveryWork,
        bounds: FrozenWorkerBounds<'_>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self, Failure> {
        if !matches!(fence, WalFence::Fenced(_, _)) {
            return Err(Failure::Admission(HostAdmissionError::Unauthorized(
                "signed Frozen Stage S1 recovery requires an epoch-fenced writer",
            )));
        }
        let (runtime, scope) = pages.bootstrap(world, ctx)?;
        verify_frozen_scope(scope, &runtime, handoff.authority, ctx)?;
        let recovered = with_native_input(
            handoff.snapshot,
            handoff.frozen,
            handoff.authority,
            handoff.parent,
            bounds.image_limit,
            ctx,
            |executable, ctx| {
                if !matches!(executable, WorkerExecutableV1::NativeBoundSealedFd { .. }) {
                    return Err(ScopedHandoffFailure(invalid()));
                }
                runtime
                    .recover_stage_s1_batches(
                        FactoryGenesis {
                            directory,
                            scope,
                            fence: reborrow_fence(&fence),
                            work,
                        },
                        || FactoryProfile {
                            transaction: bounds.transaction,
                            original: bounds.original,
                            maximum_owned: bounds.maximum_owned,
                            executable: reborrow_executable(&executable),
                            worker: WorkerLimitsV1 {
                                address_space_bytes: bounds.worker.address_space_bytes,
                                max_request_bytes: bounds.worker.max_request_bytes,
                                max_output_bytes: bounds.worker.max_output_bytes,
                                wall_time_ms: bounds.worker.wall_time_ms,
                            },
                            cancelled: bounds.cancelled,
                        },
                        &mut pages,
                        ctx,
                    )
                    .map_err(|e| ScopedHandoffFailure(Failure::Batch(e)))
            },
        )
        .map_err(|e| e.0)?;
        let owner = StageS1IntentOwner {
            writer: recovered.writer,
            watermarks: BoundStreams {
                binding: recovered.binding,
                table: recovered.table,
            },
        };
        Ok(Self {
            owner,
            fence,
            runtime: recovered.runtime,
            pages,
        })
    }
}
