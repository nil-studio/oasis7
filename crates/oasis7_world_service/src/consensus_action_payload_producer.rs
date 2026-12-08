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
    envelope: &ConsensusActionPayloadEnvelope,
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
