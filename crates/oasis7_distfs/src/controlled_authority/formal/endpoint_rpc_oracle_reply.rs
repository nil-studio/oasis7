use super::*;

struct OracleReplyBudget<'a, 'b> {
    context: &'a mut FormalBoundedContextV1<'b>,
    first_error: Option<FormalError>,
}

impl OracleReplyBudget<'_, '_> {
    // The lease must see the failure and retire its stream. Return the caller's
    // original budget/cancellation error across the fencing interface.
    fn record<T>(&mut self, result: Result<T, FormalError>) -> Result<T, fencing::FencingError> {
        result.map_err(|error| {
            self.first_error.get_or_insert(error);
            fencing::FencingError::FencingUnproven
        })
    }
}

impl fencing::ProtectedOracleReplyBudgetV1 for OracleReplyBudget<'_, '_> {
    fn reserve_frame(&mut self, bytes: usize) -> Result<MemoryReservation, fencing::FencingError> {
        let result = self.context.charge(1, bytes as u64).and_then(|()| {
            self.context
                .memory()
                .reserve(bytes, MemoryClass::Ordinary)
                .map_err(|_| invalid("formal protected oracle reply frame admission"))
        });
        self.record(result)
    }

    fn charge_io(&mut self, bytes: usize) -> Result<(), fencing::FencingError> {
        let result = self.context.charge(1, bytes as u64);
        self.record(result)
    }
}

pub(in crate::controlled_authority::formal::endpoint) fn sign_with_paid_oracle_reply(
    guard: &mut dyn fencing::MonotonicEndpointGuard,
    request: fencing::ProtectedEndpointSigningRequestV1,
    context: &mut FormalBoundedContextV1<'_>,
) -> Result<fencing::ProtectedEndpointSignatureV1, FormalError> {
    let mut budget = OracleReplyBudget {
        context,
        first_error: None,
    };
    let signed = guard.sign_endpoint_with_reply_budget(request, &mut budget);
    match budget.first_error {
        Some(error) => Err(error),
        None => signed.map_err(fencing_error),
    }
}
