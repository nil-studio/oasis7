use super::*;
pub(super) fn initialize(
    provider: &RemoteMonotonicEndpointProvider,
    instance: &EndpointInstanceBindingV1,
    registration: ProtectedEndpointRegistrationV1,
) -> Result<Box<dyn MonotonicEndpointGuard>, FencingError> {
    if instance.endpoint_public_key == hex::encode(provider.key.verifying_key().to_bytes()) {
        return Err(FencingError::FencingUnproven);
    }
    canonical_hash(&registration.authority_id)?;
    canonical_hash(&registration.activation_ref)?;
    if registration.unsigned_checkpoint_preimage.len() > 64 * 1024
        || registration
            .existing_checkpoint
            .as_ref()
            .is_some_and(|bytes| bytes.len() > 64 * 1024)
    {
        return Err(FencingError::FencingUnproven);
    }
    let mut stream = connect_oracle(&provider.address, provider.timeout)?;
    let state = exchange(
        &mut stream,
        instance,
        &provider.key,
        &provider.policy,
        None,
        MonotonicOracleCommandV1::InitializeProtected(Box::new(registration)),
    )?;
    if state.protected_custody != Some(ProtectedSignerCustodyV1::NonexportableLeaseBoundV1)
        || state.native_checkpoint_bytes.is_none()
    {
        return Err(FencingError::FencingUnproven);
    }
    Ok(Box::new(RemoteGuard {
        failed: false,
        stream: Mutex::new(stream),
        instance: instance.clone(),
        key: provider.key.clone(),
        policy: provider.policy.clone(),
        state,
    }))
}
pub(super) fn protected_sign(
    guard: &mut RemoteGuard,
    request: ProtectedEndpointSigningRequestV1,
    mut budget: Option<&mut dyn ProtectedOracleReplyBudgetV1>,
) -> Result<ProtectedEndpointSignatureV1, FencingError> {
    guard.state.check_origin(&mut budget)?;
    oracle_checks::preflight(&mut budget, &request, &guard.instance, &guard.state)?;
    let (state, command) = exchange_retaining_command(
        guard
            .stream
            .get_mut()
            .map_err(|_| invalid("protected oracle stream poisoned"))?,
        &guard.instance,
        &guard.key,
        &guard.policy,
        Some(&guard.state.lease),
        MonotonicOracleCommandV1::ProtectedSign(Box::new(request)),
        &mut budget,
    )?;
    let MonotonicOracleCommandV1::ProtectedSign(request) = command else {
        return Err(FencingError::FencingUnproven);
    };
    let signature = oracle_checks::verify_signing_result(
        &mut budget,
        &state,
        &guard.state,
        &request,
        &guard.instance,
        &guard.policy,
    )?;
    if let Some(budget) = budget.as_deref_mut() {
        budget.admit_signature_copy(signature)?;
    }
    let signature = signature.clone();
    // The authenticated reply and its protected signature have now both been
    // verified. Observe cancellation before publishing the new live lease.
    if let Some(budget) = budget {
        budget.charge_io(0)?;
    }
    guard.state = state;
    Ok(signature)
}
