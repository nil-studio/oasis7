//! Dark #8337: replacement canonical producer for the concrete envelope.
use super::ConsensusActionPayloadEnvelope;
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation, ReservedValue};
use oasis7_wasm_abi::{
    CanonicalCborAllocator, CanonicalCborStreamContextV1, CanonicalCborStreamError,
    CanonicalCborWorkV1, stream_canonical_cbor_v1,
};
use std::io::{self, Write};

struct Allocator<'a>(&'a MemoryBudget);

impl CanonicalCborAllocator for Allocator<'_> {
    type Charge = MemoryReservation;

    fn reserve(&self, bytes: usize) -> Result<Self::Charge, CanonicalCborStreamError> {
        self.0
            .reserve(bytes, MemoryClass::Ordinary)
            .map_err(|_| CanonicalCborStreamError::ResourceLimited("consensus producer memory"))
    }
}

struct BoundedOutput {
    maximum: usize,
    length: usize,
    bytes: Option<Vec<u8>>,
    exceeded: bool,
}

impl Write for BoundedOutput {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let Some(next) = self.length.checked_add(bytes.len()) else {
            self.exceeded = true;
            return Err(io::ErrorKind::InvalidData.into());
        };
        if next > self.maximum {
            self.exceeded = true;
            return Err(io::ErrorKind::InvalidData.into());
        }
        if let Some(output) = &mut self.bytes {
            output.extend_from_slice(bytes);
        }
        self.length = next;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn encode(
    envelope: &impl serde::Serialize,
    context: &mut CanonicalCborStreamContextV1<'_, Allocator<'_>, &mut dyn FnMut() -> bool>,
    output: &mut BoundedOutput,
) -> Result<(), CanonicalCborStreamError> {
    let result = stream_canonical_cbor_v1(envelope, context, output);
    if output.exceeded {
        return Err(CanonicalCborStreamError::ResourceLimited(
            "consensus producer output bound",
        ));
    }
    let summary = result?;
    if summary.encoded_bytes != output.length as u64 {
        return Err(CanonicalCborStreamError::Invalid(
            "consensus producer length mismatch",
        ));
    }
    Ok(())
}

/// Dark #8337: encode a borrowed, stable typed envelope into one paid original.
/// The caller retains the source's allocation, IO and authority obligations.
/// Both passes use the same finite work and cancellation; no output grows
/// beyond its pre-admitted physical capacity and no original is rewritten.
pub fn encode_paid_canonical_consensus_payload_v1(
    envelope: &ConsensusActionPayloadEnvelope,
    memory: &MemoryBudget,
    work: &mut CanonicalCborWorkV1,
    cancelled: &mut dyn FnMut() -> bool,
    maximum: usize,
) -> Result<ReservedValue<Vec<u8>>, CanonicalCborStreamError> {
    encode_stable(envelope, memory, work, cancelled, maximum)
}

// #8337 Use the shared wire declaration with borrowed service slots. The
// Simulator slots cannot occur in either constructor and need no owned DTO.
type BorrowedServiceBody<'a> = oasis7_client_api::consensus_action_wire::ConsensusActionPayloadBody<
    (),
    (),
    &'a crate::task_cleanup_v2::TaskCleanupSubmitV2,
    &'a crate::SubmitIntentRequest<crate::WorldServicePayloadV1>,
>;

fn encode_service_body(
    body: BorrowedServiceBody<'_>,
    memory: &MemoryBudget,
    work: &mut CanonicalCborWorkV1,
    cancelled: &mut dyn FnMut() -> bool,
    maximum: usize,
) -> Result<ReservedValue<Vec<u8>>, CanonicalCborStreamError> {
    let envelope = oasis7_client_api::consensus_action_wire::ConsensusActionPayloadEnvelope {
        version: 1,
        gameplay_submission_origin: None,
        auth: None,
        body,
    };
    encode_stable(&envelope, memory, work, cancelled, maximum)
}

/// Dark #8337. Encode a new direct service original without a Runtime JSON
/// projection. The caller retains the source and all signature, deadline and
/// admission obligations. Never use this to rewrite an existing wire record.
pub fn encode_paid_direct_intent_v1(
    request: &crate::SubmitIntentRequest<crate::WorldServicePayloadV1>,
    memory: &MemoryBudget,
    work: &mut CanonicalCborWorkV1,
    cancelled: &mut dyn FnMut() -> bool,
    maximum: usize,
) -> Result<ReservedValue<Vec<u8>>, CanonicalCborStreamError> {
    encode_service_body(
        BorrowedServiceBody::WorldServiceIntent { request },
        memory,
        work,
        cancelled,
        maximum,
    )
}

/// Dark #8337. Borrow Cleanup V2 inside the V1 catalog. This structural
/// encoder does not perform or replace owner signature and profile checks.
pub fn encode_paid_direct_cleanup_v2(
    request: &crate::task_cleanup_v2::TaskCleanupSubmitV2,
    memory: &MemoryBudget,
    work: &mut CanonicalCborWorkV1,
    cancelled: &mut dyn FnMut() -> bool,
    maximum: usize,
) -> Result<ReservedValue<Vec<u8>>, CanonicalCborStreamError> {
    encode_service_body(
        BorrowedServiceBody::WorldCleanupV2 { request },
        memory,
        work,
        cancelled,
        maximum,
    )
}

/// Encode a stable, borrowed legacy result into a separately paid canonical
/// original. The caller retains the source owner and receipt obligations.
pub fn encode_paid_canonical_result_v1(
    result: &oasis7_client_api::legacy_world_service::CanonicalIntentResultV1,
    memory: &MemoryBudget,
    work: &mut CanonicalCborWorkV1,
    cancelled: &mut dyn FnMut() -> bool,
    maximum: usize,
) -> Result<ReservedValue<Vec<u8>>, CanonicalCborStreamError> {
    encode_stable(result, memory, work, cancelled, maximum)
}

// Keep the two-pass writer private to the reviewed stable input types.
fn encode_stable(
    envelope: &impl serde::Serialize,
    memory: &MemoryBudget,
    work: &mut CanonicalCborWorkV1,
    cancelled: &mut dyn FnMut() -> bool,
    maximum: usize,
) -> Result<ReservedValue<Vec<u8>>, CanonicalCborStreamError> {
    let allocator = Allocator(memory);
    let placeholder = CanonicalCborWorkV1 {
        visits_remaining: 0,
        bytes_remaining: 0,
        max_depth: work.max_depth,
        max_map_keys: work.max_map_keys,
        max_key_bytes: work.max_key_bytes,
    };
    let mut context = CanonicalCborStreamContextV1::new(
        &allocator,
        std::mem::replace(work, placeholder),
        cancelled,
    );
    let result = (|| {
        let mut output = BoundedOutput {
            maximum,
            length: 0,
            bytes: None,
            exceeded: false,
        };
        encode(envelope, &mut context, &mut output)?;
        let length = output.length;
        let charge = length.checked_add(std::mem::size_of::<Vec<u8>>()).ok_or(
            CanonicalCborStreamError::ResourceLimited("consensus output size"),
        )?;
        let fee = allocator.reserve(charge)?;
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(length).map_err(|_| {
            CanonicalCborStreamError::ResourceLimited("consensus output allocation")
        })?;
        if bytes.capacity() != length {
            return Err(CanonicalCborStreamError::ResourceLimited(
                "consensus output capacity",
            ));
        }
        let mut output = BoundedOutput {
            maximum: length,
            length: 0,
            bytes: Some(bytes),
            exceeded: false,
        };
        encode(envelope, &mut context, &mut output)?;
        if output.length != length {
            return Err(CanonicalCborStreamError::Invalid(
                "consensus producer changed length",
            ));
        }
        let bytes = output.bytes.take().expect("bounded destination");
        Ok(fee.retain(bytes))
    })();
    *work = context.work;
    result
}

use oasis7_client_api::{
    action_seed::ActionSeedDecode,
    consensus_action_wire::{ConsensusActionPayloadBody, NativeCatalogEnvelopeV1},
    legacy_world_service::WorldServicePayloadV1,
    world_service::SubmitIntentRequest,
};
use oasis7_proto::{
    budgeted_cbor::{DecodeError, decode_budgeted_cbor_root},
    memory_budget::PaidValue,
};

#[derive(Debug)]
pub enum RuntimeIntentConversionError {
    Decode(DecodeError),
    Encode(CanonicalCborStreamError),
}

/// Dark structural conversion of the public JSON request. The caller keeps the
/// paid envelope and original bytes. No signature or authority is inferred.
pub fn convert_paid_runtime_intent_v1(
    source: &PaidValue<NativeCatalogEnvelopeV1>,
    memory: &MemoryBudget,
    work: &mut CanonicalCborWorkV1,
    cancelled: &mut dyn FnMut() -> bool,
    maximum: usize,
) -> Result<PaidValue<SubmitIntentRequest<WorldServicePayloadV1>>, RuntimeIntentConversionError> {
    convert_runtime_intent(source, memory, work, cancelled, maximum)
}

/// Dark #8337: convert a nested Runtime intent directly from the complete
/// catalog. Direct service requests are already typed and must be borrowed.
pub fn convert_paid_catalog_runtime_intent_v1(
    source: &PaidValue<ConsensusActionPayloadEnvelope>,
    memory: &MemoryBudget,
    work: &mut CanonicalCborWorkV1,
    cancelled: &mut dyn FnMut() -> bool,
    maximum: usize,
) -> Result<PaidValue<SubmitIntentRequest<WorldServicePayloadV1>>, RuntimeIntentConversionError> {
    convert_runtime_intent(source, memory, work, cancelled, maximum)
}

// Only the two Simulator slots differ between the public catalog owners.
type IntentSource<S, U> = oasis7_client_api::consensus_action_wire::ConsensusActionPayloadEnvelope<
    ConsensusActionPayloadBody<
        S,
        U,
        crate::task_cleanup_v2::TaskCleanupSubmitV2,
        SubmitIntentRequest<WorldServicePayloadV1>,
    >,
>;

fn convert_runtime_intent<S, U: Default>(
    source: &PaidValue<IntentSource<S, U>>,
    memory: &MemoryBudget,
    work: &mut CanonicalCborWorkV1,
    cancelled: &mut dyn FnMut() -> bool,
    maximum: usize,
) -> Result<PaidValue<SubmitIntentRequest<WorldServicePayloadV1>>, RuntimeIntentConversionError> {
    use RuntimeIntentConversionError::{Decode, Encode};
    if !source.uses_budget(memory) {
        return Err(Decode(DecodeError::Memory));
    }
    let ConsensusActionPayloadBody::RuntimeAction {
        action: oasis7_runtime::Action::WorldServiceIntent { request },
    } = &source.value().body
    else {
        return Err(Decode(DecodeError::Invalid));
    };
    // The temporary canonical bytes remain charged throughout construction
    // and full typed comparison. Never retry via an unbounded JSON decoder.
    let bytes = encode_stable(request, memory, work, cancelled, maximum).map_err(Encode)?;
    decode_budgeted_cbor_root(
        bytes.as_slice(),
        memory,
        work,
        cancelled,
        maximum,
        |frame, span| SubmitIntentRequest::<WorldServicePayloadV1>::read_in_frame(frame, span, 0),
    )
    .map_err(Decode)
}
