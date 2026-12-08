//! Dark #8337: complete strict Cleanup V2 catalog root, not authority.
use super::{
    ConsensusActionPayloadBody, ConsensusActionPayloadEnvelope, IgnoredSidePayloadV1,
    runtime_envelope_strict_impl_v1::read_runtime_envelope_in_frame_v1,
};
use crate::{
    action_seed::ActionSeedDecode,
    world_service::{SignedReadRequest, WorldIdentity, task_cleanup_v2::TaskCleanupSubmitV2},
};
use oasis7_proto::{
    budgeted_cbor::{CborSpan, DecodeError, DecodeFrame, DecodeResult, decode_budgeted_cbor_root},
    memory_budget::{MemoryBudget, PaidValue, ReservedValue},
};
use oasis7_wasm_abi::CanonicalCborWorkV1;

/// Only the fully represented Cleanup body is admitted by the root below.
/// Other body variants are never constructed or discarded during comparison.
pub type CleanupPayloadEnvelopeV1 = ConsensusActionPayloadEnvelope<
    ConsensusActionPayloadBody<
        IgnoredSidePayloadV1,
        IgnoredSidePayloadV1,
        TaskCleanupSubmitV2,
        IgnoredSidePayloadV1,
    >,
>;

fn required<T: ActionSeedDecode>(
    frame: &mut DecodeFrame<'_, '_>,
    span: Option<CborSpan>,
    depth: usize,
) -> DecodeResult<T> {
    T::read_in_frame(frame, span.ok_or(DecodeError::Invalid)?, depth)
}

fn cleanup_root(
    frame: &mut DecodeFrame<'_, '_>,
    span: CborSpan,
) -> DecodeResult<CleanupPayloadEnvelopeV1> {
    // Cleanup uses the V1 envelope, with neither runtime auth nor origin.
    let [version, body] = frame.fields(span, ["version", "body"], None, 0)?;
    let version = required::<u8>(frame, version, 1)?;
    if version != 1 {
        return Err(DecodeError::Invalid);
    }
    let (tag, body, depth) = frame.tag(
        body.ok_or(DecodeError::Invalid)?,
        "adjacent",
        "type",
        "data",
        1,
        None,
    )?;
    frame.comparisons(1, tag.0.len())?;
    if tag.0 != "world_cleanup_v2" {
        return Err(DecodeError::Invalid);
    }
    let [request] = frame.fields(body.ok_or(DecodeError::Invalid)?, ["request"], None, depth)?;
    let [api_revision, expected_world, original] = frame.fields(
        request.ok_or(DecodeError::Invalid)?,
        ["api_revision", "expected_world", "original"],
        None,
        depth + 1,
    )?;
    let [world_id, genesis_digest] = frame.fields(
        expected_world.ok_or(DecodeError::Invalid)?,
        ["world_id", "genesis_digest"],
        None,
        depth + 2,
    )?;
    let [request, subject_public_key, signature_hex] = frame.fields(
        original.ok_or(DecodeError::Invalid)?,
        ["request", "subject_public_key", "signature_hex"],
        None,
        depth + 2,
    )?;
    let request = TaskCleanupSubmitV2 {
        api_revision: required(frame, api_revision, depth + 2)?,
        expected_world: WorldIdentity {
            world_id: required(frame, world_id, depth + 3)?,
            genesis_digest: required(frame, genesis_digest, depth + 3)?,
        },
        original: SignedReadRequest {
            request: required(frame, request, depth + 3)?,
            subject_public_key: required(frame, subject_public_key, depth + 3)?,
            signature_hex: required(frame, signature_hex, depth + 3)?,
        },
    };
    Ok(ConsensusActionPayloadEnvelope {
        version,
        gameplay_submission_origin: None,
        auth: None,
        body: ConsensusActionPayloadBody::WorldCleanupV2 { request },
    })
}

/// Dark #8337: structurally decode the full original Cleanup V2 envelope.
/// Caller retains the charged raw allocation and supplies its continuous work
/// and cancellation. Signature, request validation and World authority are
/// separate obligations; this structural result does not establish them.
pub fn decode_paid_cleanup_consensus_payload_v1(
    raw: &ReservedValue<Vec<u8>>,
    memory: &MemoryBudget,
    work: &mut CanonicalCborWorkV1,
    cancelled: &mut dyn FnMut() -> bool,
    maximum: usize,
) -> DecodeResult<PaidValue<CleanupPayloadEnvelopeV1>> {
    if !raw.uses_budget(memory) || raw.reserved_bytes() < raw.capacity() {
        return Err(DecodeError::Memory);
    }
    decode_budgeted_cbor_root(
        raw.as_slice(),
        memory,
        work,
        cancelled,
        maximum,
        cleanup_root,
    )
}

/// Dark #8337: the two fully represented native catalog bodies share one
/// charged root. The classification is structural and grants no authority.
/// No second decoding attempt is made on a malformed or unsupported body.
fn native_catalog_root(
    frame: &mut DecodeFrame<'_, '_>,
    span: CborSpan,
) -> DecodeResult<CleanupPayloadEnvelopeV1> {
    let [_, _, _, body] = frame.fields(
        span,
        ["version", "gameplay_submission_origin", "auth", "body"],
        None,
        0,
    )?;
    let (tag, _, _) = frame.tag(
        body.ok_or(DecodeError::Invalid)?,
        "adjacent",
        "type",
        "data",
        1,
        None,
    )?;
    frame.comparisons(2, tag.0.len())?;
    match tag.0 {
        "world_cleanup_v2" => cleanup_root(frame, span),
        "runtime_action" => {
            let runtime = read_runtime_envelope_in_frame_v1(frame, span)?;
            let ConsensusActionPayloadBody::RuntimeAction { action } = runtime.body else {
                return Err(DecodeError::Invalid);
            };
            Ok(ConsensusActionPayloadEnvelope {
                version: runtime.version,
                gameplay_submission_origin: runtime.gameplay_submission_origin,
                auth: runtime.auth,
                body: ConsensusActionPayloadBody::RuntimeAction { action },
            })
        }
        _ => Err(DecodeError::Invalid),
    }
}

/// Dark #8337: fixed native catalog admission; integrate into actual Node/Host
/// or retire. RuntimeAction and Cleanup V2 are fully represented; Simulator
/// and direct legacy WorldServiceIntent remain outside this entry.
pub fn decode_paid_native_catalog_v1(
    raw: &ReservedValue<Vec<u8>>,
    memory: &MemoryBudget,
    work: &mut CanonicalCborWorkV1,
    cancelled: &mut dyn FnMut() -> bool,
    maximum: usize,
) -> DecodeResult<PaidValue<CleanupPayloadEnvelopeV1>> {
    if !raw.uses_budget(memory) || raw.reserved_bytes() < raw.capacity() {
        return Err(DecodeError::Memory);
    }
    decode_budgeted_cbor_root(
        raw.as_slice(),
        memory,
        work,
        cancelled,
        maximum,
        native_catalog_root,
    )
}
