//! Retain the indexed Runtime and the actual watermark owner together.
//! Only unarchived factory history can be opened by this implementation.
use super::{BoundStreams, HostAdmissionError, StageS1IntentOwner};
use crate::stage_s1_snapshot_source::RetainedPageSource;
use oasis7_client_api::orthogonal_response::IntentReceipt;
use oasis7_distfs::incremental_page_store::{IncrementalPageStore, PageIoBudget};
use oasis7_formal_protocol::incremental_execution::RootSetV1;
use oasis7_proto::memory_budget::{MemoryClass, ReservedValue};
use oasis7_runtime::{
    PagedActionWorld, World,
    stage_s1::{
        anchored_writer::{AnchorRecoveryWork, WalFence, WalScope},
        sequencer::LocalFlockSequencer,
    },
    stage_s1_batch::{
        FactoryError, FactoryGenesis, FactoryInput, FactoryParent, FactoryProfile, FactoryStorage,
    },
};
use oasis7_world_state::control_page_cbor::{ControlPageContext, StageS1OriginalLimits};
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
    pub(super) fence: &'lock LocalFlockSequencer,
    pub(super) owner: StageS1IntentOwner,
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

// Indexed bootstrap and queue writes can be read back in the same
// operation. Publish these values immediately, with the original physical
// write allowance even on failure. Only sealed Merkle nodes may be packed.
pub(super) struct VisiblePages<'a> {
    pages: &'a mut FactoryPages,
    cancel: &'a AtomicBool,
}
impl oasis7_formal_protocol::incremental_value::ValueNodeWriter for VisiblePages<'_> {
    fn put_node(
        &mut self,
        id: [u8; 32],
        bytes: ReservedValue<Vec<u8>>,
    ) -> Result<(), oasis7_formal_protocol::incremental_value::ValueTreeError> {
        self.pages
            .store
            .put_page(id, &bytes, &mut self.pages.writes, self.cancel)
            .map_err(|e| {
                oasis7_formal_protocol::incremental_value::ValueTreeError::Io(io::Error::other(e))
            })
    }
}
impl FactoryStorage for FactoryPages {
    type Visible<'a> = VisiblePages<'a>;
    fn visible<'a>(&'a mut self, cancel: &'a AtomicBool) -> Self::Visible<'a> {
        VisiblePages {
            pages: self,
            cancel,
        }
    }
    type Sink<'a> = oasis7_distfs::incremental_page_store::BufferedPageWriter<'a>;
    fn begin<'a>(
        &'a mut self,
        cancel: &'a AtomicBool,
        poll: &'a mut dyn FnMut() -> bool,
    ) -> io::Result<Self::Sink<'a>> {
        self.store
            .buffered_page_writer(&mut self.writes, cancel, poll)
            .map_err(io::Error::other)
    }
    fn finish(sink: Self::Sink<'_>) -> io::Result<()> {
        sink.finish().map_err(io::Error::other)
    }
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
        let mut sink = self.visible(&cancel);
        let runtime = PagedActionWorld::bootstrap(world, &roots, source, &mut sink, ctx)
            .map_err(|(_, e)| Failure::Batch(FactoryError::Runtime(e)))?;
        let runtime = runtime
            .bootstrap_effects(&mut sink, ctx)
            .map_err(|(_, e)| Failure::Batch(FactoryError::Runtime(e)))?;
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
        let p = self
            .owner
            .qualify_intent_parent(WalFence::Local(self.fence), ctx)?;
        let parent = FactoryParent {
            append: p.append,
            table: p.watermarks,
            binding: p.binding,
            fence: WalFence::Local(self.fence),
        };
        self.runtime
            .prepare_stage_s1_batch(
                parent,
                FactoryInput {
                    authority,
                    wires,
                    assets,
                },
                profile,
                &mut self.pages,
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
        let recovered = runtime
            .recover_stage_s1_batches(
                FactoryGenesis {
                    directory,
                    scope,
                    fence: WalFence::Local(fence),
                    work,
                },
                profile,
                &mut pages,
                ctx,
            )
            .map_err(Failure::Batch)?;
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

#[cfg(target_os = "linux")]
impl FactoryHost<'_> {
    pub(super) fn submit_native<C: FnMut() -> bool>(
        &mut self,
        request: &oasis7_world_service::orthogonal_blob_data_http::AuthorizedIntent<'_>,
        mut profile: FactoryProfile<'_>,
        work: &mut AnchorRecoveryWork,
        limits: StageS1OriginalLimits,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<IntentReceipt, HostAdmissionError> {
        let parent = self
            .owner
            .qualify_intent_parent(WalFence::Local(self.fence), ctx)?;
        let wire = request.original();
        let (intent, refs) =
            self.runtime
                .authenticate_stage_s1_redelivery(&parent.append, wire, ctx)?;
        // Recheck the transport's exact session at the qualified writer before
        // either returning a historical receipt or preparing a new frame.
        let row = self
            .runtime
            .lend_stage_s1_session_authority(&parent.append, intent.actor_pubkey, ctx)
            .map_err(|_| HostAdmissionError::RecoveryRequired)?;
        if !request.session().active || row.view() != Some(request.session()) {
            return Err(HostAdmissionError::Unauthorized(
                "paged intent delegation changed",
            ));
        }
        let classified = StageS1IntentOwner::classify_authenticated(parent, intent, refs, ctx)?;
        if matches!(classified.path(), super::IntentPath::HistoryRequired) {
            return classified
                .read_retained_original(WalFence::Local(self.fence), work, limits, ctx)?
                .ok_or(HostAdmissionError::RecoveryRequired);
        }
        let (p, _, _) = classified.into_inputs();
        profile.original = limits;
        let receipts = self
            .runtime
            .prepare_stage_s1_batch(
                FactoryParent {
                    append: p.append,
                    table: p.watermarks,
                    binding: p.binding,
                    fence: WalFence::Local(self.fence),
                },
                FactoryInput {
                    authority: &[],
                    wires: &[wire],
                    assets: request.scope(),
                },
                profile,
                &mut self.pages,
                ctx,
            )
            .map_err(|e| match e {
                FactoryError::Sequence(_, decision) => HostAdmissionError::Sequence(decision),
                _ => HostAdmissionError::RecoveryRequired,
            })?;
        match receipts.as_slice() {
            [receipt] => Ok(receipt.clone()),
            _ => Err(HostAdmissionError::RecoveryRequired),
        }
    }
}
