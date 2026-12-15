//! Host qualification only. Charge the whole backing before allocation and
//! conservatively keep each decoded root's original fee while it is in a slot.
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation, PaidValue};

pub(super) struct PaidBatch<'a, T> {
    values: Vec<PaidValue<T>>,
    backing: MemoryReservation,
    memory: &'a MemoryBudget,
}

impl<'a, T> PaidBatch<'a, T> {
    pub(super) fn new(memory: &'a MemoryBudget, count: usize) -> Result<Self, &'static str> {
        let bytes = std::mem::size_of::<PaidValue<T>>()
            .checked_mul(count)
            .ok_or("batch layout overflow")?;
        let backing = memory
            .reserve(bytes, MemoryClass::Ordinary)
            .map_err(|_| "batch budget")?;
        let mut values = Vec::new();
        values
            .try_reserve_exact(count)
            .map_err(|_| "batch allocation")?;
        if values.capacity() != count {
            return Err("batch capacity");
        }
        Ok(Self {
            values,
            backing,
            memory,
        })
    }

    pub(super) fn backing_bytes(&self) -> usize {
        self.backing.bytes()
    }

    pub(super) fn len(&self) -> usize {
        self.values.len()
    }

    pub(super) fn push(&mut self, value: PaidValue<T>) {
        assert!(value.uses_budget(self.memory));
        assert!(self.values.len() < self.values.capacity());
        self.values.push(value);
    }

    pub(super) fn drain(&mut self) -> std::vec::Drain<'_, PaidValue<T>> {
        self.values.drain(..)
    }
}

#[test]
fn host_batch_refuses_one_byte_short_before_allocating_and_retries() {
    type Envelope = oasis7_world_service::consensus_action_payload::ConsensusActionPayloadEnvelope;
    let bytes = 5 * std::mem::size_of::<PaidValue<Envelope>>();
    let memory = MemoryBudget::new(bytes, 0).unwrap();
    let blocker = memory.reserve(1, MemoryClass::Ordinary).unwrap();
    assert!(matches!(
        PaidBatch::<Envelope>::new(&memory, 5),
        Err("batch budget")
    ));
    assert_eq!(memory.used(), 1);
    drop(blocker);
    let batch = PaidBatch::<Envelope>::new(&memory, 5).unwrap();
    assert_eq!(memory.used(), bytes);
    drop(batch);
    assert_eq!(memory.used(), 0);
}

use oasis7_proto::memory_budget::ReservedValue;
use oasis7_wasm_abi::CanonicalCborWorkV1;
use oasis7_world_service::consensus_action_payload::{
    ConsensusActionPayloadBody, ConsensusActionPayloadEnvelope as CatalogEnvelope,
    decode_paid_consensus_batch_v1, decode_paid_simulator_catalog_v1,
    encode_paid_canonical_consensus_payload_v1,
};

pub(super) fn decode_batch<const N: usize>(
    envelopes: &[CatalogEnvelope; N],
    memory: &MemoryBudget,
    work: &mut CanonicalCborWorkV1,
    maximum: usize,
) -> ReservedValue<Vec<PaidValue<CatalogEnvelope>>> {
    let baseline = memory.used();
    // Fixed fixture slots on the stack. Every input allocation stays charged
    // until the whole typed batch has been admitted and compared.
    let raw: [_; N] = std::array::from_fn(|i| {
        encode_paid_canonical_consensus_payload_v1(
            &envelopes[i],
            memory,
            work,
            &mut || false,
            maximum,
        )
        .unwrap()
    });
    let inputs = raw.iter().map(|r| r.reserved_bytes()).sum::<usize>();
    assert_eq!(memory.used(), baseline + inputs);
    let batch = decode_paid_consensus_batch_v1(&raw, memory, work, &mut || false, maximum).unwrap();
    assert_eq!(batch.len(), N);
    assert_eq!(
        batch.reserved_bytes(),
        std::mem::size_of_val(batch.as_slice())
    );
    let mut charged = batch.reserved_bytes();
    for ((typed, original), bytes) in batch.iter().zip(envelopes).zip(&raw) {
        assert!(typed.uses_budget(memory));
        assert_eq!(typed.value(), original);
        charged += typed.reserved_bytes();
        if matches!(
            &typed.value().body,
            ConsensusActionPayloadBody::RuntimeAction { .. }
        ) {
            // Separate negative control after successful batch classification.
            assert!(matches!(
                decode_paid_simulator_catalog_v1(bytes, memory, work, &mut || false, maximum),
                Err(oasis7_proto::budgeted_cbor::DecodeError::Invalid)
            ));
        }
    }
    assert_eq!(memory.used(), baseline + inputs + charged);
    drop(raw);
    assert_eq!(memory.used(), baseline + charged);
    batch
}
