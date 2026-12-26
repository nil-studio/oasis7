//! This profile starts from an asset-free formal genesis and retains all
//! committed inputs. Scan every archived original and the live WAL tail.
use super::super::{AnchorRecoveryWork, ControlPageContext, FactoryHost, StageS1OriginalLimits};
use crate::stage_s1_intent_classification::PreflightError;
use oasis7_cas::verified_retention::{
    BlobDescriptor, MAX_VERIFIED_BLOBS, Recovery, RetentionCheckpoint,
};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation};
use oasis7_runtime::stage_s1::FactoryHistory;
use oasis7_world_state::control_page_cbor::StageS1OriginalExpectation;
use std::io;

pub(in crate::stage_s1_intent_classification) fn collect<C: FnMut() -> bool>(
    host: &mut FactoryHost<'_>,
    work: &mut AnchorRecoveryWork,
    limits: StageS1OriginalLimits,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(Recovery<Vec<BlobDescriptor>>, MemoryReservation), String> {
    let commit_tick = host
        .qualify_local_gateway(ctx)
        .map_err(|e| format!("{e:?}"))?
        .tick();
    let root_digest = ctx
        .root_digest(host.runtime.roots())
        .map_err(|e| e.to_string())?;
    let memory = ctx.memory_budget().clone();
    let storage = memory
        .reserve(
            MAX_VERIFIED_BLOBS * size_of::<BlobDescriptor>(),
            MemoryClass::Ordinary,
        )
        .map_err(|e| e.to_string())?;
    let mut references = Vec::with_capacity(MAX_VERIFIED_BLOBS);
    let fence = host.reborrow_fence();
    let parent = host
        .owner
        .qualify_intent_parent(host.reborrow_fence(), ctx)
        .map_err(|e| format!("{e:?}"))?;
    ctx.contribute(|ctx| -> Result<(), PreflightError> {
        parent
            .append
            .scan_factory_history(&memory, work, fence, |frame, parent_ledger| {
                let original = ctx
                    .decode_stage_s1_original_record(
                        &frame.payload,
                        StageS1OriginalExpectation {
                            tick: frame.tick,
                            leader_epoch: frame.epoch,
                            parent_ledger,
                        },
                        limits,
                    )
                    .map_err(io::Error::other)?;
                let record = original.metadata();
                for blob in record.consumed.iter() {
                    // 8192 descriptors, binary search plus at most one suffix move.
                    ctx.charge_work(16, 16 * 32).map_err(io::Error::other)?;
                    match references.binary_search_by_key(&blob.cid, |d: &BlobDescriptor| d.cid) {
                        Ok(i) if references[i].byte_len == blob.byte_len => (),
                        Ok(_) => return Err(io::Error::other("conflicting retained lengths")),
                        Err(i) if references.len() < MAX_VERIFIED_BLOBS => {
                            ctx.charge_work(
                                1,
                                ((references.len() + 1 - i) * size_of::<BlobDescriptor>()) as u64,
                            )
                            .map_err(io::Error::other)?;
                            references.insert(
                                i,
                                BlobDescriptor {
                                    cid: blob.cid,
                                    byte_len: blob.byte_len,
                                    expiry: None,
                                },
                            );
                        }
                        Err(_) => return Err(io::Error::other("too many retained inputs")),
                    }
                }
                Ok(record.ledger)
            })
            .map_err(PreflightError::Io)
    })
    .map_err(|e| format!("local asset closure: {:?}", e.into_host()))?;
    Ok((
        Recovery {
            checkpoint: RetentionCheckpoint {
                commit_tick,
                root_digest,
            },
            references,
        },
        storage,
    ))
}
