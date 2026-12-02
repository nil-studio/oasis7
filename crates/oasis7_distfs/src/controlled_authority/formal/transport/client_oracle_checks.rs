//! Original provider predicates shared by the full paid and legacy Oracle leases.
use super::*;
use fencing::{
    EndpointInstanceBindingV1 as Instance, FencingError, MonotonicOracleReplyBodyV1 as State,
    ProtectedEndpointSigningRequestV1 as Request, ProtectedOracleReplyBudgetV1 as Budget,
    ProtectedOracleRequestWorkV1 as Work, SignedMonotonicOracleReplyV1 as Reply,
    TrustedFencingPolicyV1 as Policy,
};

type ResultV<T> = Result<T, PaidCheckpointError>;
struct Checks<'a>(Option<Work<'a>>);

fn checked<T>(
    budget: &mut Option<&mut dyn Budget>,
    check: impl FnOnce(&mut Checks<'_>) -> ResultV<T>,
) -> Result<T, FencingError> {
    let work = budget.as_deref_mut().and_then(|b| b.request_work());
    match check(&mut Checks(work)) {
        Ok(value) => Ok(value),
        Err(PaidCheckpointError::Provider(error)) => Err(error),
        Err(PaidCheckpointError::Work(error)) => Err(budget
            .as_deref_mut()
            .map_or(FencingError::FencingUnproven, |b| b.reject_request(error))),
    }
}

impl Checks<'_> {
    fn charge(&mut self, n: usize) -> ResultV<()> {
        if let Some(work) = &mut self.0 {
            work.charge(n)?;
        }
        Ok(())
    }

    fn same_text(&mut self, a: &str, b: &str) -> ResultV<bool> {
        self.charge(a.len().max(b.len()))?;
        Ok(a == b)
    }

    // Use the actual closed typed value to bound a data-dependent traversal.
    // The verifier or Rust equality below still makes the decision.
    fn measure<T: Serialize>(&mut self, value: &T) -> ResultV<()> {
        if let Some(work) = &mut self.0 {
            let size = work.encode(value, 1 << 20)?.len();
            work.charge(size)?;
        }
        Ok(())
    }
    fn same<T: Serialize + PartialEq>(&mut self, a: &T, b: &T) -> ResultV<bool> {
        self.measure(a)?;
        self.measure(b)?;
        Ok(a == b)
    }
    fn authorized(&mut self, resource: &str, policy: &Policy) -> ResultV<bool> {
        for binding in &policy.authorized_resource_bindings {
            if self.same_text(binding, resource)? {
                return Ok(true);
            }
        }
        Ok(false)
    }
    fn same_instance_digest(&mut self, instance: &Instance, expected: &str) -> ResultV<bool> {
        match &mut self.0 {
            None => Ok(expected == instance.digest()?),
            Some(work) => {
                let mut ops = PaidCustodyOps {
                    ctx: work.context(),
                    instance_fee: None,
                    request_fee: None,
                };
                use fencing::ProtectedSignatureValidationOpsV1;
                let actual = ops.instance_digest(instance)?;
                ops.compare(expected.len().max(actual.len()))?;
                Ok(expected == actual)
            }
        }
    }
}

pub(in crate::controlled_authority) fn preflight(
    budget: &mut Option<&mut dyn Budget>,
    request: &Request,
    instance: &Instance,
    old: &State,
) -> Result<(), FencingError> {
    checked(budget, |checks| {
        match &mut checks.0 {
            Some(work) => validate_paid_protected_request(request, work.context())?,
            None => request.validate()?,
        }
        if old
            .durable_set
            .as_ref()
            .is_some_and(|s| s.activation_digest.is_none())
            || old.protected_custody
                != Some(fencing::ProtectedSignerCustodyV1::NonexportableLeaseBoundV1)
            || !checks.same_instance_digest(instance, &request.instance_digest)?
            || !checks.same(&request.checkpoint, &old.checkpoint)?
            || old.pending.is_some()
            || (old.seal.is_some() && request.purpose.mutation())
        {
            return Err(FencingError::FencingUnproven.into());
        }
        Ok(())
    })
}

pub(in crate::controlled_authority) fn authenticate_reply(
    budget: &mut Option<&mut dyn Budget>,
    reply: &Reply,
    domain: &str,
    sent: &fencing::SignedMonotonicOracleRequestV1,
    digest: &str,
    instance: &Instance,
    policy: &Policy,
) -> Result<(), FencingError> {
    checked(budget, |checks| {
        let state = &reply.body;
        match &mut checks.0 {
            Some(w) => verify_paid_fencing_body(
                domain,
                state,
                &reply.signature,
                &policy.provider_public_key,
                w.context(),
            )?,
            None => fencing::verify(domain, state, &reply.signature, &policy.provider_public_key)?,
        }
        checks.charge(state.lease.len())?;
        fencing::canonical_hash(&state.lease)?;
        if state.schema_version != 1
            || state.capability != fencing::ProviderCapabilityV1::MonotonicExclusiveSignerStorageV1
            || !checks.authorized(&state.resource_binding, policy)?
            || !checks.same_text(&state.request_digest, digest)?
            || !checks.same_text(&state.challenge, &sent.body.challenge)?
            || match sent.body.lease.as_deref() {
                Some(old) => !checks.same_text(old, &state.lease)?,
                None => false,
            }
        {
            return Err(FencingError::FencingUnproven.into());
        }
        checks.measure(&state.checkpoint)?;
        state.checkpoint.validate()?;
        if let Some(seal) = &state.seal {
            checks.measure(seal)?;
            seal.validate()?;
            if !checks.same(&seal.instance, instance)? {
                return Err(FencingError::FencingUnproven.into());
            }
        }
        if state.pending.is_none() {
            let evidence = state
                .evidence
                .as_ref()
                .ok_or(FencingError::FencingUnproven)?;
            match &mut checks.0 {
                Some(w) => verify_paid_monotonic_checked(
                    evidence,
                    instance,
                    &state.checkpoint,
                    policy,
                    w.context(),
                )?,
                None => fencing::verify_monotonic_checkpoint_evidence(
                    evidence,
                    instance,
                    &state.checkpoint,
                    policy,
                )?,
            }
            if !checks.same_text(
                &evidence.statement.resource_binding,
                &state.resource_binding,
            )? {
                return Err(FencingError::FencingUnproven.into());
            }
            let digest = match (&state.seal, &mut checks.0) {
                (None, _) => None,
                (Some(seal), None) => Some((seal.digest()?, None)),
                (Some(seal), Some(w)) => {
                    let wire = w.encode(seal, 1 << 20)?;
                    w.charge(wire.len())?;
                    seal.validate()?;
                    let (digest, fee) = paid_protected_digest(seal, w.context())?;
                    Some((digest, Some(fee)))
                }
            };
            let same_digest = match (evidence.statement.seal_digest.as_deref(), digest.as_ref()) {
                (None, None) => true,
                (Some(a), Some((b, _))) => checks.same_text(a, b)?,
                _ => false,
            };
            if !same_digest
                || evidence.statement.epoch_floor
                    != state
                        .seal
                        .as_ref()
                        .map(|s| s.next_epoch_floor)
                        .unwrap_or(instance.authority_epoch)
            {
                return Err(FencingError::FencingUnproven.into());
            }
        }
        Ok(())
    })
}

pub(in crate::controlled_authority) fn verify_signing_result<'r>(
    budget: &mut Option<&mut dyn Budget>,
    state: &'r State,
    old: &State,
    request: &Request,
    instance: &Instance,
    policy: &Policy,
) -> Result<&'r fencing::ProtectedEndpointSignatureV1, FencingError> {
    checked(budget, |checks| {
        if !checks.same(&state.durable_set, &old.durable_set)?
            || !checks.same_text(&state.resource_binding, &old.resource_binding)?
            || state.protected_custody != old.protected_custody
            || !checks.same(&state.native_checkpoint_bytes, &old.native_checkpoint_bytes)?
            || !checks.same(&state.checkpoint, &old.checkpoint)?
            || state.pending.is_some()
            || !checks.same(&state.seal, &old.seal)?
        {
            return Err(FencingError::FencingUnproven.into());
        }
        let sig = state
            .protected_signature
            .as_ref()
            .ok_or(FencingError::FencingUnproven)?;
        if !checks.same_text(&sig.body.resource_binding, &state.resource_binding)? {
            return Err(FencingError::FencingUnproven.into());
        }
        match &mut checks.0 {
            Some(w) => {
                verify_paid_custody_checked(sig, request, instance, policy, w.context())?;
            }
            None => {
                fencing::verify_protected_endpoint_signature(sig, request, instance, policy)?;
            }
        }
        Ok(sig)
    })
}
