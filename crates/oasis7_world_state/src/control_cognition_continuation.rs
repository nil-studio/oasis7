//! Native continuation admission under the continuing operation meter.
use super::{
    CanonicalCborAllocator, CanonicalCborStreamError, CanonicalCborWorkV1, ControlPageContext,
    ControlPageError, MemoryClass, MemoryReservation, RefCell, ReservedValue, Result,
    ValueTreeError,
};
use crate::cognition_wake::{AgentContinuation, WakeConditionError, WakeConditionValidator};
use oasis7_wasm_abi::CapabilityCanonicalWorkV1;
use std::cell::RefMut;

struct WakeWork<'a, 'pool, C> {
    context: RefCell<&'a mut ControlPageContext<'pool, C>>,
    // The codec holds this loan through allocator and output callbacks. Its
    // local limits mirror the current context. All actual work, including the
    // codec's own callbacks, debits the one continuing context below.
    codec: RefCell<CanonicalCborWorkV1>,
    first_error: RefCell<Option<ControlPageError>>,
}

impl<C> WakeWork<'_, '_, C> {
    fn preserve(&self, error: ControlPageError) -> CanonicalCborStreamError {
        let category = match &error {
            ControlPageError::Value(ValueTreeError::Cancelled) => {
                CanonicalCborStreamError::Cancelled
            }
            _ => CanonicalCborStreamError::ResourceLimited("continuation wake allowance"),
        };
        self.first_error.borrow_mut().get_or_insert(error);
        category
    }
}

impl<C: FnMut() -> bool> CanonicalCborAllocator for WakeWork<'_, '_, C> {
    type Charge = MemoryReservation;

    fn reserve(&self, bytes: usize) -> std::result::Result<Self::Charge, CanonicalCborStreamError> {
        self.context
            .borrow()
            .memory
            .reserve(bytes, MemoryClass::Ordinary)
            .map_err(|error| self.preserve(error.into()))
    }

    fn charge_work(
        &self,
        visits: u64,
        bytes: u64,
    ) -> std::result::Result<(), CanonicalCborStreamError> {
        self.context
            .borrow_mut()
            .charge_work(visits, bytes)
            .map_err(|error| self.preserve(error))
    }
}

impl<C: FnMut() -> bool> CapabilityCanonicalWorkV1 for WakeWork<'_, '_, C> {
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

type ContinuationValidation =
    std::result::Result<Option<ReservedValue<String>>, WakeConditionError>;

impl<C: FnMut() -> bool> ControlPageContext<'_, C> {
    /// Validate a borrowed durable continuation. A successful legacy row
    /// without a digest returns the same hydrated digest as native recovery.
    /// The caller retains the actual paid typed row and applies the active
    /// row filter before using its identity evidence.
    pub fn validate_tick_cognition_continuation(
        &mut self,
        row: &AgentContinuation,
    ) -> Result<ContinuationValidation> {
        self.run(|context| {
            // Identifier normalization is bounded to 128 input bytes per
            // string and uses one temporary at a time. Checking the trim
            // still walks the original bytes even when the string is long.
            let verdict = {
                let _shape = context.memory.reserve(8192, MemoryClass::Ordinary)?;
                for text in row.authoritative_identifiers().chain([
                    row.schema_version.as_str(),
                    row.remaining_budget.unit.as_str(),
                ]) {
                    for chunk in text.as_bytes().chunks(8192) {
                        let bytes = chunk.len() as u64;
                        context.charge_work(1 + 4 * bytes, bytes)?;
                    }
                }
                context.charge_work(16, 0)?;
                row.validate_authoritative_shape()
            };
            if let Err(error) = verdict {
                return Ok(Err(error));
            }
            let current = context.work.as_ref().ok_or(ControlPageError::Poisoned)?;
            let codec = CanonicalCborWorkV1 {
                visits_remaining: current.visits_remaining,
                bytes_remaining: current.bytes_remaining,
                max_depth: current.max_depth,
                max_map_keys: current.max_map_keys,
                max_key_bytes: current.max_key_bytes,
            };
            let wake = {
                let source = WakeWork {
                    context: RefCell::new(&mut *context),
                    codec: RefCell::new(codec),
                    first_error: RefCell::new(None),
                };
                WakeConditionValidator::validate_with_work_v1(&row.wake_conditions, &source)
                    .map_err(|cause| {
                        source
                            .first_error
                            .into_inner()
                            .unwrap_or(ControlPageError::Canonical(cause))
                    })?
            };
            if let Err(error) = wake.and_then(|()| row.validate_authoritative_disposition()) {
                return Ok(Err(error));
            }
            let preimage = row.status_digest_preimage(
                row.status,
                row.logical_tick,
                row.terminal_disposition.as_deref(),
            );
            let computed = context.canonical_blake3(&preimage, None)?;
            let Some(previous) = row.continuation_status_digest.as_deref() else {
                return Ok(Ok(Some(computed)));
            };
            context.charge_work(1, previous.len().min(computed.len()) as u64)?;
            if previous != computed.as_str() {
                return Ok(Err(WakeConditionError::new("recovery_pending")));
            }
            Ok(Ok(None))
        })
    }
}

#[cfg(test)]
#[path = "control_cognition_continuation_tests.rs"]
mod tests;
