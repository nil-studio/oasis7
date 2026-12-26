//! Retain the indexed Runtime and the actual watermark owner together.
//! Local recovery reexecutes archived originals before the live WAL tail.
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

pub struct FactoryPages {
    pub store: Arc<IncrementalPageStore>,
    pub reads: PageIoBudget,
    pub writes: PageIoBudget,
}

#[cfg(target_os = "linux")]
#[path = "stage_s1_local_gateway.rs"]
pub mod local_gateway;

#[cfg(target_os = "linux")]
#[path = "stage_s1_local_checkpoint.rs"]
mod local_checkpoint;

#[cfg(target_os = "linux")]
#[path = "stage_s1_local_runtime.rs"]
pub mod local_runtime;

pub struct FactoryHost<'lock> {
    pub fence: WalFence<'lock>,
    pub owner: StageS1IntentOwner,
    pub runtime: PagedActionWorld<RetainedPageSource>,
    pub pages: FactoryPages,
}

#[derive(Debug)]
pub enum Failure {
    Admission(HostAdmissionError),
    Batch(FactoryError),
    Io(io::Error),
}
impl From<HostAdmissionError> for Failure {
    fn from(e: HostAdmissionError) -> Self {
        Self::Admission(e)
    }
}
pub fn io_failure(e: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> Failure {
    Failure::Io(io::Error::other(e))
}
pub fn invalid() -> Failure {
    Failure::Admission(HostAdmissionError::RecoveryRequired)
}

// Indexed bootstrap and queue writes can be read back in the same
// operation. Publish these values immediately, with the original physical
// write allowance even on failure. Only sealed Merkle nodes may be packed.
pub struct VisiblePages<'a> {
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
    pub fn bootstrap<C: FnMut() -> bool>(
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

// WalFence intentionally omits Copy/Clone; reborrow shared references explicitly.
#[allow(clippy::needless_match)]
pub fn reborrow_fence<'a>(fence: &WalFence<'a>) -> WalFence<'a> {
    match *fence {
        WalFence::Local(local) => WalFence::Local(local),
        WalFence::Fenced(sequencer, now) => WalFence::Fenced(sequencer, now),
    }
}

impl<'lock> FactoryHost<'lock> {
    // dark: #8601
    pub fn create<C: FnMut() -> bool>(
        directory: &Path,
        fence: &'lock LocalFlockSequencer,
        world: Box<World>,
        pages: FactoryPages,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self, Failure> {
        Self::create_with_fence(directory, WalFence::Local(fence), world, pages, ctx)
    }

    pub fn create_with_fence<C: FnMut() -> bool>(
        directory: &Path,
        fence: WalFence<'lock>,
        world: Box<World>,
        mut pages: FactoryPages,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self, Failure> {
        let (runtime, scope) = pages.bootstrap(world, ctx)?;
        let owner = StageS1IntentOwner::create_genesis(
            directory,
            scope,
            [0; 32],
            reborrow_fence(&fence),
            ctx,
        )?;
        Ok(Self {
            fence,
            owner,
            runtime,
            pages,
        })
    }

    pub fn reborrow_fence(&self) -> WalFence<'lock> {
        reborrow_fence(&self.fence)
    }

    pub fn advance_fenced_clock(&mut self, now_ms: u64) -> Result<WalFence<'lock>, Failure> {
        match self.fence {
            WalFence::Fenced(sequencer, last_now_ms) if now_ms >= last_now_ms => {
                self.fence = WalFence::Fenced(sequencer, now_ms);
                Ok(WalFence::Fenced(sequencer, now_ms))
            }
            WalFence::Fenced(_, _) => Err(Failure::Admission(HostAdmissionError::Unauthorized(
                "regressed Stage S1 consensus lease clock",
            ))),
            WalFence::Local(_) => Err(Failure::Admission(HostAdmissionError::Unauthorized(
                "signed Frozen Stage S1 commit requires an epoch-fenced writer",
            ))),
        }
    }

    // dark: #8601
    pub fn commit<C: FnMut() -> bool>(
        &mut self,
        authority: &[oasis7_world_state::session_delegation::SessionAuthorityOriginal<'_>],
        wires: &[&[u8]],
        assets: &oasis7_cas::verified_retention::VerifiedAssetScope,
        profile: FactoryProfile<'_>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<ReservedValue<Vec<IntentReceipt>>, Failure> {
        let p = self
            .owner
            .qualify_intent_parent(reborrow_fence(&self.fence), ctx)?;
        let parent = FactoryParent {
            append: p.append,
            table: p.watermarks,
            binding: p.binding,
            fence: reborrow_fence(&self.fence),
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
    pub fn redeliver<C: FnMut() -> bool>(
        &mut self,
        wire: &[u8],
        work: &mut AnchorRecoveryWork,
        limits: StageS1OriginalLimits,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<IntentReceipt, Failure> {
        let parent = self
            .owner
            .qualify_intent_parent(reborrow_fence(&self.fence), ctx)?;
        let (intent, refs) =
            self.runtime
                .authenticate_stage_s1_redelivery(&parent.append, wire, ctx)?;
        let classified = StageS1IntentOwner::classify_authenticated(parent, intent, refs, ctx)?;
        classified
            .read_retained_original(reborrow_fence(&self.fence), work, limits, ctx)?
            .ok_or_else(invalid)
    }

    // dark: #8601
    pub fn recover<'worker, C: FnMut() -> bool>(
        directory: &Path,
        fence: &'lock LocalFlockSequencer,
        world: Box<World>,
        pages: FactoryPages,
        work: &mut AnchorRecoveryWork,
        profile: impl Fn() -> FactoryProfile<'worker>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self, Failure> {
        Self::recover_with_fence(
            directory,
            WalFence::Local(fence),
            world,
            pages,
            work,
            profile,
            ctx,
        )
    }

    pub fn recover_with_fence<'worker, C: FnMut() -> bool>(
        directory: &Path,
        fence: WalFence<'lock>,
        world: Box<World>,
        mut pages: FactoryPages,
        work: &mut AnchorRecoveryWork,
        profile: impl Fn() -> FactoryProfile<'worker>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self, Failure> {
        let (runtime, scope) = pages.bootstrap(world, ctx)?;
        #[cfg(target_os = "linux")]
        let limits = profile().original;
        let recovered = runtime
            .recover_stage_s1_batches(
                FactoryGenesis {
                    directory,
                    scope,
                    fence: reborrow_fence(&fence),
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
        let host = Self {
            owner,
            fence,
            runtime: recovered.runtime,
            pages,
        };
        #[cfg(target_os = "linux")]
        let host = if matches!(host.fence, WalFence::Local(_)) {
            let mut host = host;
            if host.owner.writer.has_pending_local_seal() {
                host.checkpoint_local(work, limits, ctx)
                    .map_err(Failure::Io)?;
            } else if host.owner.writer.archive_selection().is_some() {
                host.finish_local_retirement(work, ctx)
                    .map_err(Failure::Io)?;
            }
            host
        } else {
            host
        };
        Ok(host)
    }
}

#[cfg(target_os = "linux")]
impl FactoryHost<'_> {
    /// Submit one signed delegation original under the same writer that owns
    /// the installed paged session state. Redelivery reads the physical receipt.
    // dark: #8601
    pub fn submit_authority<C: FnMut() -> bool>(
        &mut self,
        original: oasis7_world_state::session_delegation::SessionAuthorityOriginal<'_>,
        assets: &oasis7_cas::verified_retention::VerifiedAssetScope,
        mut profile: FactoryProfile<'_>,
        work: &mut AnchorRecoveryWork,
        limits: StageS1OriginalLimits,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<oasis7_client_api::orthogonal_response::AuthorityOperation, HostAdmissionError>
    {
        use oasis7_runtime::PagedActionError;
        use oasis7_runtime::stage_s1::anchored_writer::PreparedAppendError;
        use oasis7_world_state::session_delegation::SessionAuthorityOriginal;

        let parent = self
            .owner
            .qualify_intent_parent(reborrow_fence(&self.fence), ctx)?;
        let tip = *parent.append.tip();
        if tip.tick() != self.runtime.roots().height {
            return Err(HostAdmissionError::RecoveryRequired);
        }
        let (key, _) = super::history::authority_key(original, tip.world(), ctx)
            .map_err(|error| super::PreflightError::Control(error).into_host())?
            .ok_or(HostAdmissionError::Unauthorized(
                "paged session authority wire",
            ))?;
        let current = self
            .runtime
            .lend_stage_s1_session_authority(&parent.append, key.actor, ctx)
            .map_err(|error| match error {
                PagedActionError::Page(error) => super::PreflightError::Control(error).into_host(),
                _ => HostAdmissionError::RecoveryRequired,
            })?;
        let fresh = match original {
            SessionAuthorityOriginal::Register(_) => {
                current
                    .view()
                    .map_or(Some(0), |row| row.next_registration_epoch)
                    == Some(key.epoch)
            }
            SessionAuthorityOriginal::Revoke(_) => current.view().is_some_and(|row| {
                // Expiry alone must not prevent revocation of the installed epoch.
                row.active_session_epoch == key.epoch
                    && row.next_registration_epoch != Some(key.epoch)
                    && key.epoch != u32::MAX
                    && row
                        .next_revocation_nonce
                        .is_some_and(|minimum| key.sequence >= minimum)
            }),
        };
        if !fresh {
            return parent
                .read_retained_authority_original(
                    original,
                    reborrow_fence(&self.fence),
                    work,
                    limits,
                    ctx,
                )?
                .map(|found| found.receipt().clone())
                .ok_or(HostAdmissionError::Unauthorized(
                    "no matching authority original",
                ));
        }

        let tick = tip
            .tick()
            .checked_add(1)
            .ok_or(HostAdmissionError::Invalid(
                "paged session authority height",
            ))?;
        if let Some(window) = key.registration_window
            && (!window.contains(&tick) || !current.registration_master_eligible(ctx)?)
        {
            return Err(HostAdmissionError::Unauthorized(
                "paged session registration eligibility",
            ));
        }
        profile.original = limits;
        let receipts = self
            .runtime
            .prepare_stage_s1_authority_batch(
                FactoryParent {
                    append: parent.append,
                    table: parent.watermarks,
                    binding: parent.binding,
                    fence: reborrow_fence(&self.fence),
                },
                FactoryInput {
                    authority: &[original],
                    wires: &[],
                    assets,
                },
                profile,
                &mut self.pages,
                ctx,
            )
            .map_err(|error| match error {
                FactoryError::Runtime(PagedActionError::World(
                    oasis7_runtime::WorldError::CapabilityAuthorizationDenied { .. },
                )) => HostAdmissionError::Unauthorized("paged session authority refused"),
                FactoryError::Runtime(PagedActionError::Page(error)) => {
                    super::PreflightError::Control(error).into_host()
                }
                FactoryError::Append(PreparedAppendError::Rejected(error)) => {
                    HostAdmissionError::Persistence(error)
                }
                _ => HostAdmissionError::RecoveryRequired,
            })?;
        match receipts.as_slice() {
            [receipt] => Ok(receipt.clone()),
            _ => Err(HostAdmissionError::RecoveryRequired),
        }
    }

    pub fn submit_native<C: FnMut() -> bool>(
        &mut self,
        request: &oasis7_world_service::orthogonal_blob_data_http::AuthorizedIntent<'_>,
        mut profile: FactoryProfile<'_>,
        work: &mut AnchorRecoveryWork,
        limits: StageS1OriginalLimits,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<IntentReceipt, HostAdmissionError> {
        let parent = self
            .owner
            .qualify_intent_parent(reborrow_fence(&self.fence), ctx)?;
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
                .read_retained_original(reborrow_fence(&self.fence), work, limits, ctx)?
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
                    fence: reborrow_fence(&self.fence),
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
