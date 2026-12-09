//! Authenticated collection uses the original verifier with continuing Tick work.
use super::{
    CanonicalCborAllocator, CanonicalCborStreamError, CanonicalCborWorkV1, ControlPageContext,
    ControlPageError, MemoryClass, MemoryReservation, RefCell, Result, ValueTreeError,
};
use oasis7_proto::{
    collect_data_auth::{CollectDataAuthorizationV1, verify_authorization_with_work_v1},
    player_auth::{PaidPlayerAuthRefusalV1, PlayerAuthWorkErrorV1},
};
use oasis7_wasm_abi::CapabilityCanonicalWorkV1;
use std::cell::RefMut;

struct SignatureWork<'a, 'pool, C> {
    context: RefCell<&'a mut ControlPageContext<'pool, C>>,
    original_error: RefCell<Option<ControlPageError>>,
}

impl<C> SignatureWork<'_, '_, C> {
    fn preserve(&self, error: ControlPageError) -> CanonicalCborStreamError {
        let category = match &error {
            ControlPageError::Value(ValueTreeError::Cancelled) => {
                CanonicalCborStreamError::Cancelled
            }
            ControlPageError::Value(ValueTreeError::Memory(_)) => {
                CanonicalCborStreamError::ResourceLimited("CollectData signature memory")
            }
            _ => CanonicalCborStreamError::ResourceLimited("CollectData signature work"),
        };
        self.original_error.borrow_mut().get_or_insert(error);
        category
    }
}

impl<C: FnMut() -> bool> CanonicalCborAllocator for SignatureWork<'_, '_, C> {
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

impl<C: FnMut() -> bool> CapabilityCanonicalWorkV1 for SignatureWork<'_, '_, C> {
    type Loan<'a>
        = RefMut<'a, CanonicalCborWorkV1>
    where
        Self: 'a;

    fn is_metered(&self) -> bool {
        true
    }

    fn loan_canonical_work(&self) -> Self::Loan<'_> {
        RefMut::map(self.context.borrow_mut(), |context| {
            context
                .work
                .as_mut()
                .expect("admitted continuing signature work")
        })
    }
}

impl<C: FnMut() -> bool> ControlPageContext<'_, C> {
    /// Verify borrowed signed action fields in this private Tick. A protocol
    /// refusal carries its paid diagnostic. Context errors poison the candidate.
    // dark: #8600 connects this paid verifier to native signed collection.
    pub fn verify_tick_collect_data_signature(
        &mut self,
        request: CollectDataAuthorizationV1<'_>,
    ) -> Result<Option<PaidPlayerAuthRefusalV1<MemoryReservation>>> {
        self.run(|context| {
            let work = SignatureWork {
                context: RefCell::new(context),
                original_error: RefCell::new(None),
            };
            match verify_authorization_with_work_v1(request, &work) {
                Ok(()) => Ok(None),
                Err(PlayerAuthWorkErrorV1::Protocol(refusal)) => Ok(Some(refusal)),
                Err(PlayerAuthWorkErrorV1::Work(error)) => Err(work
                    .original_error
                    .into_inner()
                    .unwrap_or(ControlPageError::Canonical(error))),
            }
        })
    }
}

#[cfg(test)]
#[path = "control_collect_data_signature_tests.rs"]
mod tests;
