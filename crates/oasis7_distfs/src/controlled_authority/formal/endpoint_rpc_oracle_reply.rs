use super::*;

struct OracleReplyBudget<'a, 'b> {
    context: &'a mut FormalBoundedContextV1<'b>,
    first_error: Option<FormalError>,
    admit_request: bool,
    signature_fee: Option<MemoryReservation>,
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

    fn admit_signature_copy(
        &mut self,
        sig: &fencing::ProtectedEndpointSignatureV1,
    ) -> Result<(), fencing::FencingError> {
        if self.admit_request {
            let result = signature_size(sig, String::len).and_then(|bytes| {
                self.context.charge(
                    1,
                    (bytes - size_of::<fencing::ProtectedEndpointSignatureV1>()) as u64,
                )?;
                reserve_signature(bytes, self.context)
            });
            self.signature_fee = Some(self.record(result)?);
        }
        Ok(())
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

fn signature_size(
    sig: &fencing::ProtectedEndpointSignatureV1,
    field_size: fn(&String) -> usize,
) -> Result<usize, FormalError> {
    let body = &sig.body;
    let payload = [
        &sig.provider_signature,
        &body.instance_digest,
        &body.resource_binding,
        &body.checkpoint.commitment,
        &body.checkpoint.head.decision_hash,
        &body.request_digest,
        &body.challenge,
        &body.endpoint_signature,
    ]
    .into_iter()
    .try_fold(0usize, |sum, field| sum.checked_add(field_size(field)))
    .ok_or_else(|| invalid("formal Oracle protected signature layout"))?;
    payload
        .checked_add(size_of::<fencing::ProtectedEndpointSignatureV1>())
        .ok_or_else(|| invalid("formal Oracle protected signature layout"))
}
fn reserve_signature(
    bytes: usize,
    ctx: &mut FormalBoundedContextV1<'_>,
) -> Result<MemoryReservation, FormalError> {
    ctx.consume_steps(1)?;
    ctx.memory()
        .reserve(bytes, MemoryClass::Ordinary)
        .map_err(|_| invalid("formal Oracle protected signature owner admission"))
}

pub(in crate::controlled_authority::formal::endpoint) fn sign_with_paid_oracle(
    guard: &mut dyn fencing::MonotonicEndpointGuard,
    request: fencing::ProtectedEndpointSigningRequestV1,
    context: &mut FormalBoundedContextV1<'_>,
) -> Result<(fencing::ProtectedEndpointSignatureV1, MemoryReservation), FormalError> {
    // Declare the reservation before the value so all fallible postchecks
    // drop the signature graph before returning the caller's capacity.
    let (mut existing, signed) = sign_using_budget(guard, request, context, true)?;
    // Existing non-socket providers may transfer an independently obtained
    // signature directly. Admit their moved value at the actual RPC boundary.
    let required = signature_size(&signed, String::capacity)?;
    if let Some(fee) = existing.as_mut()
        && fee.bytes() < required
    {
        let mut extra = reserve_signature(required - fee.bytes(), context)?;
        fee.merge(&mut extra).map_err(invalid)?;
    }
    let fee = match existing {
        Some(fee) => fee,
        None => reserve_signature(required, context)?,
    };
    Ok((signed, fee))
}

#[cfg(test)]
pub(in crate::controlled_authority::formal::endpoint) fn sign_with_paid_oracle_reply(
    guard: &mut dyn fencing::MonotonicEndpointGuard,
    request: fencing::ProtectedEndpointSigningRequestV1,
    context: &mut FormalBoundedContextV1<'_>,
) -> Result<fencing::ProtectedEndpointSignatureV1, FormalError> {
    sign_using_budget(guard, request, context, false).map(|(_, signature)| signature)
}

fn sign_using_budget(
    guard: &mut dyn fencing::MonotonicEndpointGuard,
    request: fencing::ProtectedEndpointSigningRequestV1,
    context: &mut FormalBoundedContextV1<'_>,
    admit_request: bool,
) -> Result<
    (
        Option<MemoryReservation>,
        fencing::ProtectedEndpointSignatureV1,
    ),
    FormalError,
> {
    let mut budget = OracleReplyBudget {
        context,
        first_error: None,
        admit_request,
        signature_fee: None,
    };
    let signed = guard.sign_endpoint_with_reply_budget(request, &mut budget);
    match budget.first_error {
        Some(error) => Err(error),
        None => Ok((budget.signature_fee, signed.map_err(fencing_error)?)),
    }
}
