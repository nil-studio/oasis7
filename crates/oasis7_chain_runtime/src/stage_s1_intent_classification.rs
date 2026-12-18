//! Classify one authenticated original against the actual writer before CAS.
use crate::stage_s1_intent_verification::verify_current_intent;
use oasis7_cas::verified_retention::{
    AssetLease, MeteredAssetLeaseError, RetentionError, VerifiedAssetScope,
};
use oasis7_proto::{memory_budget::MemoryBudget, orthogonal_intent::BlobRefList};
use oasis7_runtime::stage_s1::{
    anchored_writer::{
        AnchoredWriter, QualifiedIntentAppend, QualifiedIntentTip, WalFence, WalScope,
    },
    dedup_table::{DedupCheckpointBinding, DedupTable, SequenceDecision},
    host_contract::{HostAdmissionError, SessionAuthorityView, VerifiedIntent, actor_key_digest},
};
use oasis7_world_state::control_page_cbor::{ControlPageContext, ControlPageError};
use std::path::Path;

#[path = "stage_s1_intent_history.rs"]
mod history;
// dark: #8601
#[path = "stage_s1_intent_prefix.rs"]
mod prefix;
#[path = "stage_s1_intent_preparation.rs"]
mod preparation;
#[path = "stage_s1_intent_recovery.rs"]
mod recovery;
// dark: #8601
#[path = "stage_s1_paid_gameplay_host.rs"]
mod paid_gameplay_host;
#[path = "stage_s1_paid_gameplay_root.rs"]
mod paid_gameplay_root;
// dark: #8601, #9410
#[path = "stage_s1_factory_runtime.rs"]
pub(crate) mod factory_runtime;

pub(crate) enum IntentPath {
    /// Only this outcome lends the actual signed blob references to CAS.
    Fresh { commit_tick: u64 },
    /// Runtime still has to stage the original zero-spend tombstone.
    Expired { commit_tick: u64 },
    /// An exact matching durable original and receipt must be found separately.
    HistoryRequired,
}

/// The Host admits only against the watermark table owned with this writer.
/// Genesis starts at an empty table. Recovery and durable publication must
/// establish the same owner invariant through their actual ordered replay.
pub(crate) struct StageS1IntentOwner {
    writer: AnchoredWriter,
    watermarks: BoundStreams,
}
struct BoundStreams {
    binding: DedupCheckpointBinding,
    table: DedupTable,
}
impl std::ops::Deref for BoundStreams {
    type Target = DedupTable;
    fn deref(&self) -> &Self::Target {
        &self.table
    }
}

impl StageS1IntentOwner {
    // dark: #9410
    pub(crate) fn checkpoint_binding(&self) -> DedupCheckpointBinding {
        self.watermarks.binding
    }

    pub(crate) fn create_genesis<C: FnMut() -> bool>(
        directory: &Path,
        scope: WalScope,
        initial_ledger: [u8; 32],
        fence: WalFence<'_>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self, HostAdmissionError> {
        // A budget failure must happen before publishing the actual genesis.
        let watermarks = ctx
            .contribute(prepare_intent_watermarks)
            .map_err(PreflightError::into_host)?;
        let writer = AnchoredWriter::create_genesis(directory, scope, initial_ledger, fence)
            .map_err(HostAdmissionError::Persistence)?;
        Ok(Self {
            writer,
            watermarks: BoundStreams {
                table: watermarks,
                binding: DedupCheckpointBinding {
                    scope,
                    tick: 0,
                    ledger: initial_ledger,
                },
            },
        })
    }

    /// Use the same continuing Control run for signature, sequence, and the
    /// optional Fresh CAS admission while borrowing the actual writer.
    pub(crate) fn classify_intent_with_assets<'owner, 'wire, 'cas, C: FnMut() -> bool>(
        &'owner mut self,
        fence: WalFence<'_>,
        intent: VerifiedIntent<'wire>,
        authority: SessionAuthorityView,
        scope: &'cas VerifiedAssetScope,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<AssetAdmittedIntent<'owner, 'wire, 'cas>, AssetAdmissionError> {
        self.classify_current_intent(fence, intent, authority, ctx)
            .map_err(AssetAdmissionError::Host)?
            .lease_for_preparation(scope, ctx)
    }

    pub(crate) fn classify_current_intent<'owner, 'wire, C: FnMut() -> bool>(
        &'owner mut self,
        fence: WalFence<'_>,
        intent: VerifiedIntent<'wire>,
        authority: SessionAuthorityView,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<ClassifiedIntent<'owner, 'wire>, HostAdmissionError> {
        let tick = self.writer.last_tick();
        if authority.current_tick != tick {
            return Err(HostAdmissionError::RecoveryRequired);
        }
        let parent = self.qualify_intent_parent(fence, ctx)?;
        let world = parent.append.tip().world();
        let blob_refs = verify_current_intent(world, &intent, authority, ctx)?;
        Self::classify_authenticated(parent, intent, blob_refs, ctx)
    }

    fn classify_gameplay_wire<'owner, 'wire, C: FnMut() -> bool>(
        &'owner mut self,
        fence: WalFence<'_>,
        runtime: &oasis7_runtime::World,
        installed_height: u64,
        bytes: &'wire [u8],
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<ClassifiedIntent<'owner, 'wire>, HostAdmissionError> {
        let parent = self.qualify_intent_parent(fence, ctx)?;
        let tip = parent.append.tip();
        if installed_height != tip.tick() {
            return Err(HostAdmissionError::RecoveryRequired);
        }
        let (intent, blob_refs) =
            oasis7_runtime::stage_s1::intent_wire::authenticate_gameplay_wire(
                runtime,
                &parent.append,
                bytes,
                ctx,
            )?;
        Self::classify_authenticated(parent, intent, blob_refs, ctx)
    }

    fn classify_authenticated<'owner, 'wire, C: FnMut() -> bool>(
        parent: IntentParent<'owner>,
        intent: VerifiedIntent<'wire>,
        blob_refs: BlobRefList,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<ClassifiedIntent<'owner, 'wire>, HostAdmissionError> {
        let world = parent.append.tip().world();
        let sequence = ctx
            .contribute(|ctx| -> Result<_, PreflightError> {
                // The existing entry key hashes fixed world and actor bytes with its
                // domain context; the actual table charges each following probe.
                ctx.charge_work(1, (2 * (16 + 32 + 32) + "oasis7.dedup.key.v1".len()) as u64)?;
                parent
                    .watermarks
                    .classify_metered(
                        &actor_key_digest(world, intent.actor_pubkey),
                        intent.session_epoch,
                        intent.client_seq,
                        &mut |visits, bytes| {
                            ctx.charge_work(visits, bytes)
                                .map_err(std::io::Error::other)
                        },
                    )
                    .map_err(PreflightError::Io)
            })
            .map_err(PreflightError::into_host)?;
        let (path, fresh_blob_refs) = match sequence {
            SequenceDecision::Execute => {
                let commit_tick = parent
                    .append
                    .tip()
                    .tick()
                    .checked_add(1)
                    .ok_or(HostAdmissionError::Sequence(SequenceDecision::Exhausted))?;
                if intent.max_tick_expiry < commit_tick {
                    (IntentPath::Expired { commit_tick }, None)
                } else {
                    (IntentPath::Fresh { commit_tick }, Some(blob_refs))
                }
            }
            SequenceDecision::Cached(_) | SequenceDecision::StaleSequence => {
                (IntentPath::HistoryRequired, None)
            }
            decision => return Err(HostAdmissionError::Sequence(decision)),
        };
        Ok(ClassifiedIntent {
            parent,
            original: intent,
            path,
            fresh_blob_refs,
        })
    }

    fn qualify_intent_parent<C: FnMut() -> bool>(
        &mut self,
        fence: WalFence<'_>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<IntentParent<'_>, HostAdmissionError> {
        if self.writer.is_poisoned() || self.watermarks.binding.tick != self.writer.last_tick() {
            return Err(HostAdmissionError::RecoveryRequired);
        }
        let append = ctx
            .contribute(|ctx| -> Result<_, PreflightError> {
                if !self.watermarks.uses_paid_budget(ctx.memory_budget()) {
                    return Err(ControlPageError::Invalid("Stage S1 watermark source pool").into());
                }
                self.writer
                    .qualify_intent_append(fence, |visits, bytes| {
                        ctx.charge_work(visits, bytes)
                            .map_err(std::io::Error::other)
                    })
                    .map_err(PreflightError::Io)
            })
            .map_err(PreflightError::into_host)?;
        ctx.charge_work(4, 2 * size_of::<DedupCheckpointBinding>() as u64)
            .map_err(|e| PreflightError::Control(e).into_host())?;
        if append.tip().dedup_binding() != self.watermarks.binding {
            return Err(HostAdmissionError::RecoveryRequired);
        }
        Ok(IntentParent {
            append,
            watermarks: &mut self.watermarks.table,
            binding: &mut self.watermarks.binding,
        })
    }
}

fn prepare_intent_watermarks<C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<DedupTable, PreflightError> {
    ctx.qualify_owned_control_allocations()?;
    ctx.charge_work(1, DedupTable::allocation_bytes() as u64)?;
    DedupTable::new_paid(ctx.memory_budget()).map_err(PreflightError::Io)
}

pub(crate) struct IntentParent<'owner> {
    append: QualifiedIntentAppend<'owner>,
    watermarks: &'owner mut DedupTable,
    binding: &'owner mut DedupCheckpointBinding,
}

/// Shared only for the duration of the admitted prefix or replay callback.
struct StreamParent<'a> {
    binding: DedupCheckpointBinding,
    table: &'a DedupTable,
}
impl IntentParent<'_> {
    fn streams(&self) -> StreamParent<'_> {
        StreamParent {
            binding: *self.binding,
            table: self.watermarks,
        }
    }
}
/// Borrow the actual writer and private watermarks through pre-CAS admission.
/// A classified original is never a durable result.
pub(crate) struct ClassifiedIntent<'owner, 'wire> {
    parent: IntentParent<'owner>,
    original: VerifiedIntent<'wire>,
    path: IntentPath,
    fresh_blob_refs: Option<BlobRefList>,
}

impl<'owner, 'wire> ClassifiedIntent<'owner, 'wire> {
    pub(crate) fn path(&self) -> &IntentPath {
        &self.path
    }

    pub(crate) fn fresh_blob_refs(&self) -> Option<&BlobRefList> {
        self.fresh_blob_refs.as_ref()
    }

    pub(crate) fn original(&self) -> &VerifiedIntent<'wire> {
        &self.original
    }

    pub(crate) fn tip(&self) -> &QualifiedIntentTip {
        self.parent.append.tip()
    }

    fn lease_for_preparation<'cas, C: FnMut() -> bool>(
        self,
        scope: &'cas VerifiedAssetScope,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<AssetAdmittedIntent<'owner, 'wire, 'cas>, AssetAdmissionError> {
        let lease = match self.path {
            IntentPath::Fresh { commit_tick } => {
                let refs = self
                    .fresh_blob_refs
                    .as_ref()
                    .ok_or(AssetAdmissionError::Source)?;
                Some(self.parent.lease_assets(scope, refs, commit_tick, ctx)?)
            }
            IntentPath::Expired { .. } | IntentPath::HistoryRequired => None,
        };
        Ok(AssetAdmittedIntent {
            classified: self,
            lease,
        })
    }

    pub(crate) fn into_inputs(self) -> (IntentParent<'owner>, VerifiedIntent<'wire>, IntentPath) {
        (self.parent, self.original, self.path)
    }
}

impl IntentParent<'_> {
    fn lease_assets<'cas, C: FnMut() -> bool>(
        &self,
        scope: &'cas VerifiedAssetScope,
        refs: &BlobRefList,
        commit_tick: u64,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<AssetLease<'cas>, AssetAdmissionError> {
        let budget = ctx.contribute(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            ctx.charge_work(1, size_of::<MemoryBudget>() as u64)?;
            if !self.watermarks.uses_paid_budget(ctx.memory_budget()) {
                return Err(AssetAdmissionError::Source);
            }
            Ok(ctx.memory_budget().clone())
        })?;
        let lease = scope
            .lease_assets_for_world_metered(
                refs,
                commit_tick,
                self.append.tip().world(),
                &budget,
                |visits, bytes| ctx.charge_work(visits, bytes),
            )
            .map_err(|error| match error {
                MeteredAssetLeaseError::Work(error) => AssetAdmissionError::Control(error),
                MeteredAssetLeaseError::Retention(error) => AssetAdmissionError::Retention(error),
            })?;
        // The physical owner check can outlast the preceding poll. Cancellation
        // after the check returns the private lease to the retention owner.
        ctx.charge_work(0, 0)?;
        Ok(lease)
    }
}

/// Keep the original writer exclusively borrowed beside its actual input lease
/// until Stage S1 hands both owners into batch preparation.
pub(crate) struct AssetAdmittedIntent<'owner, 'wire, 'cas> {
    classified: ClassifiedIntent<'owner, 'wire>,
    lease: Option<AssetLease<'cas>>,
}

impl<'owner, 'wire, 'cas> AssetAdmittedIntent<'owner, 'wire, 'cas> {
    pub(crate) fn tip(&self) -> &QualifiedIntentTip {
        self.classified.tip()
    }

    pub(crate) fn lease(&self) -> Option<&AssetLease<'cas>> {
        self.lease.as_ref()
    }

    pub(crate) fn into_inputs(
        self,
    ) -> (
        IntentParent<'owner>,
        VerifiedIntent<'wire>,
        IntentPath,
        Option<AssetLease<'cas>>,
    ) {
        let (parent, original, path) = self.classified.into_inputs();
        (parent, original, path, self.lease)
    }
}

#[derive(Debug)]
pub(crate) enum AssetAdmissionError {
    Host(HostAdmissionError),
    Source,
    Control(ControlPageError),
    Retention(RetentionError),
}

impl From<ControlPageError> for AssetAdmissionError {
    fn from(error: ControlPageError) -> Self {
        Self::Control(error)
    }
}

enum PreflightError {
    Control(ControlPageError),
    Io(std::io::Error),
}

impl From<ControlPageError> for PreflightError {
    fn from(error: ControlPageError) -> Self {
        Self::Control(error)
    }
}

impl PreflightError {
    fn into_host(self) -> HostAdmissionError {
        HostAdmissionError::Persistence(match self {
            Self::Control(error) => std::io::Error::other(error),
            Self::Io(error) => error,
        })
    }
}

// Share the generic decoder, WAL and recovery code across non-cancelling
// Host fixtures. Tests that measure or trigger cancellation keep their probes.
#[cfg(all(test, unix))]
fn no_stop() -> bool {
    false
}

#[cfg(all(test, unix))]
#[path = "stage_s1_intent_classification_tests.rs"]
mod tests;
