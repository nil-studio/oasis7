//! Retain the indexed Runtime and the actual watermark owner together.
//! Only unarchived factory history can be opened by this implementation.
use super::{
    BoundStreams, DedupCheckpointBinding, HostAdmissionError, StageS1IntentOwner,
    history::data_error, prepare_intent_watermarks,
};
use crate::stage_s1_snapshot_source::RetainedPageSource;
use oasis7_client_api::orthogonal_response::IntentReceipt;
use oasis7_distfs::incremental_page_store::{IncrementalPageStore, PageIoBudget};
use oasis7_formal_protocol::incremental_execution::RootSetV1;
use oasis7_proto::memory_budget::{MemoryClass, ReservedValue};
use oasis7_runtime::{
    PagedActionWorld, World,
    stage_s1::{
        anchored_writer::{AnchorRecoveryWork, AnchoredWriter, WalFence, WalScope},
        archived_originals::check_stage_s1_original_root_transition,
        sequencer::LocalFlockSequencer,
    },
    stage_s1_batch::{FactoryError, FactoryInput, FactoryParent, FactoryProfile},
};
use oasis7_world_state::control_page_cbor::{
    ControlPageContext, StageS1OriginalExpectation, StageS1OriginalLimits, StageS1OriginalRecord,
};
use std::{
    io,
    path::Path,
    sync::{Arc, atomic::AtomicBool},
};

pub(super) struct FactoryPages {
    pub(super) store: Arc<IncrementalPageStore>,
    pub(super) reads: PageIoBudget,
    pub(super) writes: PageIoBudget,
}

pub(super) struct FactoryHost<'lock> {
    fence: &'lock LocalFlockSequencer,
    owner: StageS1IntentOwner,
    pub(super) runtime: PagedActionWorld<RetainedPageSource>,
    pages: FactoryPages,
}

#[derive(Debug)]
pub(super) enum Failure {
    Admission(HostAdmissionError),
    Batch(FactoryError),
    Io(io::Error),
}
impl From<HostAdmissionError> for Failure {
    fn from(e: HostAdmissionError) -> Self {
        Self::Admission(e)
    }
}
fn io_failure(e: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> Failure {
    Failure::Io(io::Error::other(e))
}
fn invalid() -> Failure {
    Failure::Admission(HostAdmissionError::RecoveryRequired)
}

impl FactoryPages {
    fn bootstrap<C: FnMut() -> bool>(
        &mut self,
        world: Box<World>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(PagedActionWorld<RetainedPageSource>, WalScope), Failure> {
        let manifest = world.chain_resource_manifest();
        let genesis = manifest
            .genesis_ref
            .as_deref()
            .filter(|s| !s.is_empty() && s.len() <= 256)
            .ok_or_else(invalid)?;
        if manifest.world_id.is_empty() || manifest.world_id.len() > 256 {
            return Err(invalid());
        }
        let _roots = ctx
            .memory_budget()
            .reserve(8192, MemoryClass::Ordinary)
            .map_err(io_failure)?;
        ctx.charge_work(16, 4096).map_err(io_failure)?;
        let scope = WalScope::new(&manifest.world_id, genesis).map_err(io_failure)?;
        let mut roots = RootSetV1::empty(
            manifest.world_id.clone(),
            blake3::derive_key("oasis7.stage-s1.factory.genesis.v1", genesis.as_bytes()),
        )
        .map_err(io_failure)?;
        roots.simulation_tick = world.state().time;
        let source = Arc::new(
            RetainedPageSource::new(self.store.clone(), self.reads.clone()).map_err(io_failure)?,
        );
        let cancel = AtomicBool::new(false);
        let mut poll = || false;
        let mut sink = self
            .store
            .buffered_page_writer(&mut self.writes, &cancel, &mut poll)
            .map_err(io_failure)?;
        let runtime = PagedActionWorld::bootstrap(world, &roots, source, &mut sink, ctx)
            .map_err(|(_, e)| Failure::Batch(FactoryError::Runtime(e)))?;
        sink.finish().map_err(io_failure)?;
        let mut sink = self
            .store
            .buffered_page_writer(&mut self.writes, &cancel, &mut poll)
            .map_err(io_failure)?;
        let runtime = runtime
            .bootstrap_effects(&mut sink, ctx)
            .map_err(|(_, e)| Failure::Batch(FactoryError::Runtime(e)))?;
        sink.finish().map_err(io_failure)?;
        Ok((runtime, scope))
    }
}

impl<'lock> FactoryHost<'lock> {
    // dark: #8601
    pub(super) fn create<C: FnMut() -> bool>(
        directory: &Path,
        fence: &'lock LocalFlockSequencer,
        world: Box<World>,
        mut pages: FactoryPages,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self, Failure> {
        let (runtime, scope) = pages.bootstrap(world, ctx)?;
        let owner = StageS1IntentOwner::create_genesis(
            directory,
            scope,
            [0; 32],
            WalFence::Local(fence),
            ctx,
        )?;
        Ok(Self {
            fence,
            owner,
            runtime,
            pages,
        })
    }
    // dark: #8601
    pub(super) fn commit<C: FnMut() -> bool>(
        &mut self,
        authority: &[oasis7_world_state::session_delegation::SessionAuthorityOriginal<'_>],
        wires: &[&[u8]],
        assets: &oasis7_cas::verified_retention::VerifiedAssetScope,
        profile: FactoryProfile<'_>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<ReservedValue<Vec<IntentReceipt>>, Failure> {
        self.execute(
            FactoryInput::Live {
                authority,
                wires,
                assets,
            },
            profile,
            ctx,
        )
    }
    fn execute<C: FnMut() -> bool>(
        &mut self,
        input: FactoryInput<'_, '_>,
        profile: FactoryProfile<'_>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<ReservedValue<Vec<IntentReceipt>>, Failure> {
        let fence = WalFence::Local(self.fence);
        let parent = match &input {
            FactoryInput::Live { .. } => {
                let p = self
                    .owner
                    .qualify_intent_parent(WalFence::Local(self.fence), ctx)?;
                FactoryParent {
                    append: p.append,
                    table: p.watermarks,
                    binding: p.binding,
                    fence,
                }
            }
            FactoryInput::Replay { .. } => {
                let append = self
                    .owner
                    .writer
                    .qualify_intent_append(WalFence::Local(self.fence), |v, b| {
                        ctx.charge_work(v, b).map_err(io::Error::other)
                    })
                    .map_err(io_failure)?;
                FactoryParent {
                    append,
                    table: &mut self.owner.watermarks.table,
                    binding: &mut self.owner.watermarks.binding,
                    fence,
                }
            }
        };
        let mut poll = || false;
        let sink = self
            .pages
            .store
            .buffered_page_writer(&mut self.pages.writes, profile.cancelled, &mut poll)
            .map_err(io_failure)?;
        self.runtime
            .prepare_stage_s1_batch(
                parent,
                input,
                profile,
                sink,
                |sink| sink.finish().map_err(io::Error::other),
                ctx,
            )
            .map_err(Failure::Batch)
    }

    // dark: #8601
    pub(super) fn redeliver<C: FnMut() -> bool>(
        &mut self,
        wire: &[u8],
        work: &mut AnchorRecoveryWork,
        limits: StageS1OriginalLimits,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<IntentReceipt, Failure> {
        let parent = self
            .owner
            .qualify_intent_parent(WalFence::Local(self.fence), ctx)?;
        let (intent, refs) =
            self.runtime
                .authenticate_stage_s1_redelivery(&parent.append, wire, ctx)?;
        let classified = StageS1IntentOwner::classify_authenticated(parent, intent, refs, ctx)?;
        classified
            .read_retained_original(WalFence::Local(self.fence), work, limits, ctx)?
            .ok_or_else(invalid)
    }

    // dark: #8601
    pub(super) fn recover<'worker, C: FnMut() -> bool>(
        directory: &Path,
        fence: &'lock LocalFlockSequencer,
        world: Box<World>,
        mut pages: FactoryPages,
        work: &mut AnchorRecoveryWork,
        profile: impl Fn() -> FactoryProfile<'worker>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self, Failure> {
        let (runtime, scope) = pages.bootstrap(world, ctx)?;
        let memory = ctx.memory_budget().clone();
        let table = prepare_intent_watermarks(ctx).map_err(|e| e.into_host())?;
        let binding = DedupCheckpointBinding {
            scope,
            tick: 0,
            ledger: [0; 32],
        };
        let mut digest = ctx.root_digest(runtime.roots()).map_err(io_failure)?;
        let limits = profile().original;
        // Bound the retained decoded originals in addition to their own
        // memory reservations and the shared physical scan allowance.
        let capacity = work.frames.min(128) as usize;
        let _fee = memory
            .reserve(
                capacity * size_of::<StageS1OriginalRecord>(),
                MemoryClass::Ordinary,
            )
            .map_err(io_failure)?;
        let mut originals = Vec::with_capacity(capacity);
        let (writer, ledger) = AnchoredWriter::recover_genesis_paid_linked(
            directory,
            scope,
            binding.ledger,
            &memory,
            work,
            WalFence::Local(fence),
            |world, parent_ledger, frame| {
                if originals.len() >= capacity {
                    return Err(io::Error::other("unarchived factory replay limit"));
                }
                let identity = StageS1OriginalExpectation {
                    tick: frame.tick,
                    leader_epoch: frame.epoch,
                    parent_ledger,
                };
                let record = ctx
                    .decode_stage_s1_original_record(&frame.payload, identity, limits)
                    .map_err(data_error)?;
                ctx.check_stage_s1_original_authority_events(&record, world)
                    .map_err(data_error)?;
                let meta = record.metadata();
                digest = check_stage_s1_original_root_transition(
                    ctx,
                    &memory,
                    &meta,
                    digest,
                    runtime.roots(),
                )?;
                let ledger = meta.ledger;
                originals.push(record);
                Ok(ledger)
            },
        )
        .map_err(io_failure)?;
        let owner = StageS1IntentOwner {
            writer,
            watermarks: BoundStreams { binding, table },
        };
        let mut host = Self {
            fence,
            owner,
            runtime,
            pages,
        };
        for original in &originals {
            let meta = original.metadata();
            let identity = StageS1OriginalExpectation {
                tick: meta.tick,
                leader_epoch: meta.leader_epoch,
                parent_ledger: meta.parent_ledger,
            };
            host.execute(
                FactoryInput::Replay {
                    original,
                    identity,
                    work,
                },
                profile(),
                ctx,
            )?;
        }
        if host.owner.writer.last_tick() != host.owner.watermarks.binding.tick
            || ledger != host.owner.watermarks.binding.ledger
            || digest != ctx.root_digest(host.runtime.roots()).map_err(io_failure)?
        {
            return Err(invalid());
        }
        Ok(host)
    }
}
