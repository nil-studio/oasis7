use super::*;

struct OracleReplyBudget<'a, 'b> {
    context: &'a mut FormalBoundedContextV1<'b>,
    first_error: Option<FormalError>,
    admit_request: bool,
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
    fn request_work(&mut self) -> Option<fencing::ProtectedOracleRequestWorkV1<'_>> {
        self.admit_request
            .then(|| fencing::ProtectedOracleRequestWorkV1::borrow(self.context))
    }

    fn reject_request(&mut self, error: FormalError) -> fencing::FencingError {
        self.first_error.get_or_insert(error);
        fencing::FencingError::FencingUnproven
    }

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

pub(in crate::controlled_authority::formal::endpoint) fn sign_with_paid_oracle(
    guard: &mut dyn fencing::MonotonicEndpointGuard,
    request: fencing::ProtectedEndpointSigningRequestV1,
    context: &mut FormalBoundedContextV1<'_>,
) -> Result<fencing::ProtectedEndpointSignatureV1, FormalError> {
    sign_using_budget(guard, request, context, true)
}

#[cfg(test)]
pub(in crate::controlled_authority::formal::endpoint) fn sign_with_paid_oracle_reply(
    guard: &mut dyn fencing::MonotonicEndpointGuard,
    request: fencing::ProtectedEndpointSigningRequestV1,
    context: &mut FormalBoundedContextV1<'_>,
) -> Result<fencing::ProtectedEndpointSignatureV1, FormalError> {
    sign_using_budget(guard, request, context, false)
}

fn sign_using_budget(
    guard: &mut dyn fencing::MonotonicEndpointGuard,
    request: fencing::ProtectedEndpointSigningRequestV1,
    context: &mut FormalBoundedContextV1<'_>,
    admit_request: bool,
) -> Result<fencing::ProtectedEndpointSignatureV1, FormalError> {
    let mut budget = OracleReplyBudget {
        context,
        first_error: None,
        admit_request,
    };
    let signed = guard.sign_endpoint_with_reply_budget(request, &mut budget);
    match budget.first_error {
        Some(error) => Err(error),
        None => signed.map_err(fencing_error),
    }
}
