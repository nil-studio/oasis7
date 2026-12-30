//! Host qualification only. Charge the whole backing before allocation and
//! conservatively keep each decoded root's original fee while it is in a slot.
#![cfg_attr(not(feature = "test_tier_full"), allow(dead_code))]
#[cfg(test)]
use oasis7_proto::memory_budget::PaidValue;
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation};

#[cfg(test)]
pub(super) struct PaidBatch<'a, T> {
    values: Vec<PaidValue<T>>,
    backing: MemoryReservation,
    memory: &'a MemoryBudget,
}

#[cfg(test)]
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

#[cfg(test)]
use oasis7_proto::memory_budget::ReservedValue;
use oasis7_wasm_abi::CanonicalCborWorkV1;
#[cfg(test)]
use oasis7_world_service::consensus_action_payload::{
    ConsensusActionPayloadBody, ConsensusActionPayloadEnvelope as CatalogEnvelope,
    decode_paid_consensus_batch_v1, decode_paid_simulator_catalog_v1,
    encode_paid_canonical_consensus_payload_v1,
};

#[cfg(test)]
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

use oasis7_wasm_abi::{
    CanonicalCborAllocator, CanonicalCborStreamError as WorkError, CapabilityCanonicalWorkV1,
};
use std::cell::{RefCell, RefMut};

// Borrow the caller's counters across every signature and temporary allocation.
struct VerificationWork<'a> {
    memory: &'a MemoryBudget,
    callbacks: RefCell<&'a mut CanonicalCborWorkV1>,
    codec: RefCell<CanonicalCborWorkV1>,
    cancelled: RefCell<&'a mut dyn FnMut() -> bool>,
}

impl<'a> VerificationWork<'a> {
    fn new(
        memory: &'a MemoryBudget,
        work: &'a mut CanonicalCborWorkV1,
        cancelled: &'a mut dyn FnMut() -> bool,
    ) -> Self {
        // The encoder holds its loan while the signing writer charges callbacks.
        // Partition this fixture's remaining allowance so neither can overspend it.
        let codec = CanonicalCborWorkV1 {
            visits_remaining: work.visits_remaining / 2,
            // Encoded bytes are also charged to callbacks, which additionally
            // prepay sorting and hashing. Leave most byte work for those passes.
            bytes_remaining: work.bytes_remaining / 8,
            ..*work
        };
        work.visits_remaining -= codec.visits_remaining;
        work.bytes_remaining -= codec.bytes_remaining;
        Self {
            cancelled: RefCell::new(cancelled),
            memory,
            callbacks: RefCell::new(work),
            codec: RefCell::new(codec),
        }
    }
}

impl Drop for VerificationWork<'_> {
    fn drop(&mut self) {
        // Include error and cancellation exits. Consumed work is never refunded.
        let codec = self.codec.get_mut();
        let callbacks = self.callbacks.get_mut();
        callbacks.bytes_remaining += codec.bytes_remaining;
        callbacks.visits_remaining += codec.visits_remaining;
    }
}

// Qualify complete records before returning any part of the batch to Host.
// This checks identity and receipt association, without granting admission.
pub(super) fn validate_paid_results(
    results: &[oasis7_client_api::legacy_world_service::CanonicalIntentResultV1],
    memory: &MemoryBudget,
    work: &mut CanonicalCborWorkV1,
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<(), &'static str> {
    use oasis7_client_api::{
        legacy_world_service::validate_canonical_result_fields_with_work_v1,
        world_service::request_digest_with_work_v1,
    };
    let source = VerificationWork::new(memory, work, cancelled);
    for result in results {
        source
            .charge_work(0, 0)
            .map_err(|_| "terminal result key")?;
        let key =
            request_digest_with_work_v1("request-key", &result.request.correlation.key, &source)
                .map_err(|_| "terminal result key")?;
        validate_canonical_result_fields_with_work_v1(key.as_str(), result, &source)
            .map_err(|_| "terminal result validation")?;
    }
    Ok(())
}

impl CanonicalCborAllocator for VerificationWork<'_> {
    type Charge = MemoryReservation;

    // Borrow fixed field names across signing and correlation. Dynamic maps
    // still pay the general comparator cost under the same batch allowance.
    fn use_static_struct_keys(&self) -> bool {
        true
    }

    fn reserve(&self, bytes: usize) -> Result<Self::Charge, WorkError> {
        self.memory
            .reserve(bytes, MemoryClass::Ordinary)
            .map_err(|_| WorkError::ResourceLimited("Host verification memory"))
    }

    fn charge_work(&self, visits: u64, bytes: u64) -> Result<(), WorkError> {
        if (self.cancelled.borrow_mut())() {
            return Err(WorkError::Cancelled);
        }
        let mut work = self.callbacks.borrow_mut();
        let remaining = work
            .visits_remaining
            .checked_sub(visits)
            .ok_or(WorkError::ResourceLimited("Host verification visits"))?;
        work.bytes_remaining = work
            .bytes_remaining
            .checked_sub(bytes)
            .ok_or(WorkError::ResourceLimited("Host verification bytes"))?;
        work.visits_remaining = remaining;
        Ok(())
    }
}

impl CapabilityCanonicalWorkV1 for VerificationWork<'_> {
    type Loan<'a>
        = RefMut<'a, CanonicalCborWorkV1>
    where
        Self: 'a;

    fn is_metered(&self) -> bool {
        true
    }

    fn loan_canonical_work(&self) -> Self::Loan<'_> {
        self.codec.borrow_mut()
    }
}

#[cfg(test)]
pub(super) fn verify_scheduler(
    request: &oasis7_client_api::world_service::SubmitIntentRequest<
        oasis7_client_api::legacy_world_service::WorldServicePayloadV1,
    >,
    record: &serde_json::Value,
    memory: &MemoryBudget,
    work: &mut CanonicalCborWorkV1,
    maximum: usize,
) {
    use oasis7_client_api::legacy_world_service::{
        CanonicalIntentResultV1, WorldServicePayloadV1, derive_correlation_with_work_v1,
        validate_canonical_result_fields_with_work_v1,
    };
    use oasis7_client_api::world_service::{
        ServiceAuthorityWorkErrorV1, request_digest_with_work_v1, verify_read_request_with_work_v1,
    };
    use oasis7_world_service::consensus_action_payload::{
        decode_paid_canonical_result_v1, encode_paid_canonical_result_v1,
    };

    // Only the frozen JSON oracle is constructed outside the batch allowance.
    let expected_key = record["key"].as_str().unwrap();
    let oracle: CanonicalIntentResultV1 =
        serde_json::from_str(record["result"].as_str().unwrap()).unwrap();
    let initial = memory.used();
    let before_encode = work.bytes_remaining;
    let bytes =
        encode_paid_canonical_result_v1(&oracle, memory, work, &mut || false, maximum).unwrap();
    assert!(work.bytes_remaining < before_encode);
    assert!(bytes.uses_budget(memory));
    assert_eq!(memory.used(), initial + bytes.reserved_bytes());
    let before_decode = work.bytes_remaining;
    let result =
        decode_paid_canonical_result_v1(&bytes, memory, work, &mut || false, maximum).unwrap();
    assert!(work.bytes_remaining < before_decode);
    assert!(result.uses_budget(memory));
    assert_eq!(
        memory.used(),
        initial + bytes.reserved_bytes() + result.reserved_bytes()
    );
    assert_eq!(result.value(), &oracle);
    let mut invalid = oracle;
    invalid.committed_height = 0;
    let live = memory.used();
    let (before_bytes, before_visits) = (work.bytes_remaining, work.visits_remaining);
    assert_eq!(
        validate_paid_results(std::slice::from_ref(&invalid), memory, work, &mut || true),
        Err("terminal result key")
    );
    assert_eq!(work.bytes_remaining, before_bytes);
    assert_eq!(work.visits_remaining, before_visits);
    assert_eq!(memory.used(), live);
    assert_eq!(
        validate_paid_results(&[invalid], memory, work, &mut || false),
        Err("terminal result validation")
    );
    assert!(work.bytes_remaining < before_bytes);
    assert!(work.visits_remaining < before_visits);
    assert_eq!(memory.used(), live);
    drop(bytes);
    assert_eq!(memory.used(), initial + result.reserved_bytes());
    assert_eq!(&result.value().request, request);
    let WorldServicePayloadV1::Scheduler(signed) = &request.signed_payload else {
        panic!("expected scheduler request")
    };
    let baseline = memory.used();
    let mut never = || false;
    let source = VerificationWork::new(memory, work, &mut never);
    let blocker = memory
        .reserve(maximum - baseline, MemoryClass::Ordinary)
        .unwrap();
    assert!(matches!(
        verify_read_request_with_work_v1("scheduler", signed, &source),
        Err(ServiceAuthorityWorkErrorV1::Work(
            WorkError::ResourceLimited("Host verification memory")
        ))
    ));
    drop(blocker);
    assert_eq!(memory.used(), baseline);
    let before_codec = source.codec.borrow().bytes_remaining;
    let before_callbacks = source.callbacks.borrow().bytes_remaining;
    verify_read_request_with_work_v1("scheduler", signed, &source).unwrap();
    assert_eq!(memory.used(), baseline);

    assert!(source.codec.borrow().bytes_remaining < before_codec);
    assert!(source.callbacks.borrow().bytes_remaining < before_callbacks);

    // Supply the frozen fixture world independently of the received key.
    // Derive the complete identity from the retained payload under the
    // allowance left by verification, including the failed first attempt.
    let world = oasis7_client_api::world_service::WorldIdentity {
        world_id: "world".into(),
        genesis_digest: "genesis".into(),
    };
    let remaining = source.callbacks.borrow().bytes_remaining;
    let derived = derive_correlation_with_work_v1(world, &request.signed_payload, &source).unwrap();
    assert!(source.callbacks.borrow().bytes_remaining < remaining);
    assert!(memory.used() > baseline);
    assert_eq!(derived.correlation(), &request.correlation);
    // The lookup key must retain its own fee after its source is released.
    let correlation_fee = memory.used() - baseline;
    let key =
        request_digest_with_work_v1("request-key", &derived.correlation().key, &source).unwrap();
    let key_fee = memory.used() - baseline - correlation_fee;
    assert_eq!(key_fee, std::mem::size_of_val(&key) + expected_key.len());
    drop(derived);
    assert_eq!(memory.used(), baseline + key_fee);
    assert_eq!(key.as_str(), expected_key);
    // Keep both the paid request and its lookup key live across refusal and retry.
    let live = memory.used();
    let blocker = memory
        .reserve(maximum - live, MemoryClass::Ordinary)
        .unwrap();
    assert!(matches!(
        validate_canonical_result_fields_with_work_v1(key.as_str(), result.value(), &source),
        Err(ServiceAuthorityWorkErrorV1::Work(
            WorkError::ResourceLimited("Host verification memory")
        ))
    ));
    drop(blocker);
    assert_eq!(memory.used(), live);
    let before_result = source.callbacks.borrow().bytes_remaining;
    validate_canonical_result_fields_with_work_v1(key.as_str(), result.value(), &source).unwrap();
    assert!(source.callbacks.borrow().bytes_remaining < before_result);
    assert_eq!(memory.used(), live);
    drop(key);
    assert_eq!(memory.used(), baseline);
    drop(source);
    assert_eq!(memory.used(), baseline);
    drop(result);
    assert_eq!(memory.used(), initial);
}
