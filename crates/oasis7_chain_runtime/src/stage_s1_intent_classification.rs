//! Classify one authenticated original against the actual writer before CAS.
use crate::stage_s1_intent_verification::verify_current_intent;
use oasis7_proto::orthogonal_intent::BlobRefList;
use oasis7_runtime::stage_s1::{
    anchored_writer::{AnchoredWriter, WalFence},
    dedup_table::{DedupTable, SequenceDecision},
    host_contract::{HostAdmissionError, SessionAuthorityView, VerifiedIntent, actor_key_digest},
};
use oasis7_world_state::control_page_cbor::{ControlPageContext, ControlPageError};

pub(crate) enum IntentPath {
    /// Only this outcome lends the actual signed blob references to CAS.
    Fresh { commit_tick: u64 },
    /// Runtime still has to stage the original zero-spend tombstone.
    Expired { commit_tick: u64 },
    /// An exact matching durable original and receipt must be found separately.
    HistoryRequired,
}

/// Hold the actual writer and its trusted recovered watermark source while a
/// private Host consumer selects the next phase. No result is an ACK.
pub(crate) struct ClassifiedIntent<'owner, 'wire> {
    writer: &'owner mut AnchoredWriter,
    watermarks: &'owner DedupTable,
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

    pub(crate) fn into_inputs(
        self,
    ) -> (
        &'owner mut AnchoredWriter,
        &'owner DedupTable,
        VerifiedIntent<'wire>,
        IntentPath,
    ) {
        (self.writer, self.watermarks, self.original, self.path)
    }
}

pub(crate) fn classify_current_intent<'owner, 'wire, C: FnMut() -> bool>(
    writer: &'owner mut AnchoredWriter,
    watermarks: &'owner DedupTable,
    fence: WalFence<'_>,
    intent: VerifiedIntent<'wire>,
    authority: SessionAuthorityView,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<ClassifiedIntent<'owner, 'wire>, HostAdmissionError> {
    if writer.is_poisoned() || authority.current_tick != writer.last_tick() {
        return Err(HostAdmissionError::RecoveryRequired);
    }
    let (world, current_tick) = ctx
        .contribute(|ctx| -> Result<_, PreflightError> {
            if !watermarks.uses_paid_budget(ctx.memory_budget()) {
                return Err(ControlPageError::Invalid("Stage S1 watermark source pool").into());
            }
            writer
                .qualify_intent_endpoint(fence, |visits, bytes| {
                    ctx.charge_work(visits, bytes)
                        .map_err(std::io::Error::other)
                })
                .map_err(PreflightError::Io)
        })
        .map_err(PreflightError::into_host)?;

    let blob_refs = verify_current_intent(world, &intent, authority, ctx)?;
    let sequence = ctx
        .contribute(|ctx| -> Result<_, PreflightError> {
            // The existing entry key hashes fixed world and actor bytes with its
            // domain context; the actual table charges each following probe.
            ctx.charge_work(1, (2 * (16 + 32 + 32) + "oasis7.dedup.key.v1".len()) as u64)?;
            watermarks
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
            let commit_tick = current_tick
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
        writer,
        watermarks,
        original: intent,
        path,
        fresh_blob_refs,
    })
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

#[cfg(all(test, unix))]
#[path = "stage_s1_intent_classification_tests.rs"]
mod tests;
