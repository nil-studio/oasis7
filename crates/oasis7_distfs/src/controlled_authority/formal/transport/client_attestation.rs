//! A response header may promote native state only when endpoint key custody
//! attests this exact RPC preimage under the independently pinned current floor.
use super::*;
use oasis7_proto::memory_budget::MemoryReservation;

fn with_policy_clone_context<T>(
    key: &str,
    bindings: &[String],
    mut paid: Option<&mut FormalBoundedContextV1<'_>>,
    verify: impl FnOnce(
        &fencing::TrustedFencingPolicyV1,
        Option<&mut FormalBoundedContextV1<'_>>,
    ) -> Result<T, FormalError>,
) -> Result<T, FormalError> {
    let fee = if let Some(ctx) = paid.as_deref_mut() {
        let overflow = || invalid("formal RPC policy clone size overflow");
        let mut bytes = std::mem::size_of::<fencing::TrustedFencingPolicyV1>()
            .checked_add(key.len())
            .and_then(|n| {
                bindings
                    .len()
                    .checked_mul(std::mem::size_of::<String>())
                    .and_then(|b| n.checked_add(b))
            })
            .ok_or_else(overflow)?;
        ctx.charge(1, u64::try_from(bytes).map_err(|_| overflow())?)?;
        for binding in bindings {
            ctx.charge(1, u64::try_from(binding.len()).map_err(|_| overflow())?)?;
            bytes = bytes.checked_add(binding.len()).ok_or_else(overflow)?;
        }
        Some(
            ctx.memory()
                .reserve(bytes, MemoryClass::Ordinary)
                .map_err(|_| invalid("formal RPC policy clone admission"))?,
        )
    } else {
        None
    };
    // The ordinary fee remains live throughout the actual clone and verifier.
    // The two original verifiers run sequentially, so their fees do not overlap.
    let policy = fencing::TrustedFencingPolicyV1 {
        provider_public_key: key.to_owned(),
        authorized_resource_bindings: bindings.to_vec(),
    };
    if fee.is_some()
        && (policy.provider_public_key.capacity() != key.len()
            || policy.authorized_resource_bindings.capacity() != bindings.len()
            || policy
                .authorized_resource_bindings
                .iter()
                .zip(bindings)
                .any(|(copy, original)| copy.capacity() != original.len()))
    {
        return Err(invalid("formal RPC policy clone capacity"));
    }
    verify(&policy, paid)
}

#[cfg(test)]
fn with_policy_clone<T>(
    key: &str,
    bindings: &[String],
    paid: Option<&mut FormalBoundedContextV1<'_>>,
    verify: impl FnOnce(&fencing::TrustedFencingPolicyV1) -> Result<T, FormalError>,
) -> Result<T, FormalError> {
    with_policy_clone_context(key, bindings, paid, |policy, _| verify(policy))
}

pub(super) fn with_response_policy<T>(
    authority: &VerifiedAuthorityV1,
    paid: Option<&mut FormalBoundedContextV1<'_>>,
    verify: impl FnOnce(
        &fencing::TrustedFencingPolicyV1,
        Option<&mut FormalBoundedContextV1<'_>>,
    ) -> Result<T, FormalError>,
) -> Result<T, FormalError> {
    with_policy_clone_context(
        &authority.policy().fencing_provider_public_key,
        &authority.policy().authorized_fencing_resource_bindings,
        paid,
        verify,
    )
}

// Retain the actual request graph through the original custody verifier.
fn paid_custody_request(
    instance: &fencing::EndpointInstanceBindingV1,
    checkpoint: &fencing::EndpointCheckpointBindingV1,
    challenge: &str,
    response_digest: &str,
    ctx: &mut FormalBoundedContextV1<'_>,
) -> Result<ReservedValue<fencing::ProtectedEndpointSigningRequestV1>, FormalError> {
    let overflow = || invalid("formal RPC custody request size overflow");
    for field in [
        &instance.world_id,
        &instance.chain_id,
        &instance.endpoint_id,
        &instance.genesis_digest,
        &instance.endpoint_public_key,
        &instance.instance_id,
        &instance.storage_id,
        &instance.storage_fingerprint,
    ] {
        ctx.charge(1, u64::try_from(field.len()).map_err(|_| overflow())?)?;
    }
    instance
        .validate()
        .map_err(super::super::super::endpoint::fencing_error)?;
    let instance_bytes = encode_paid(
        instance,
        64 << 20,
        ctx,
        "formal encoding exceeds byte bound",
        "formal RPC custody instance encoding",
    )?;
    // A CBOR text string needs at most nine header bytes.
    let frame_bound = response_digest
        .len()
        .checked_add(9 + 8 + RESPONSE_DOMAIN.len())
        .ok_or_else(overflow)?;
    let mut total = std::mem::size_of::<fencing::ProtectedEndpointSigningRequestV1>()
        .checked_add(64)
        .and_then(|n| n.checked_add(frame_bound))
        .ok_or_else(overflow)?;
    for field in [
        checkpoint.commitment.as_str(),
        checkpoint.head.decision_hash.as_str(),
        challenge,
    ] {
        ctx.charge(1, u64::try_from(field.len()).map_err(|_| overflow())?)?;
        total = total.checked_add(field.len()).ok_or_else(overflow)?;
    }
    let fee = ctx
        .memory()
        .reserve(total, MemoryClass::Ordinary)
        .map_err(|_| invalid("formal RPC custody request admission"))?;
    ctx.charge(1, instance_bytes.len() as u64)?;
    ctx.charge(1, 64)?;
    let instance_digest = fencing::hash_encoded(instance_bytes.as_slice());
    drop(instance_bytes);
    let payload = encode_paid(
        &response_digest,
        64 << 20,
        ctx,
        "formal encoding exceeds byte bound",
        "formal RPC custody preimage encoding",
    )?;
    let frame_len = payload
        .len()
        .checked_add(8 + RESPONSE_DOMAIN.len())
        .ok_or_else(overflow)?;
    if frame_len > frame_bound {
        return Err(invalid("formal RPC custody preimage bound"));
    }
    ctx.charge(1, frame_len as u64)?;
    let mut preimage = Vec::with_capacity(frame_len);
    preimage.extend_from_slice(&(RESPONSE_DOMAIN.len() as u64).to_be_bytes());
    preimage.extend_from_slice(RESPONSE_DOMAIN.as_bytes());
    preimage.extend_from_slice(payload.as_slice());
    drop(payload);
    let request = fencing::ProtectedEndpointSigningRequestV1 {
        schema_version: 1,
        instance_digest,
        checkpoint: checkpoint.clone(),
        challenge: challenge.to_owned(),
        purpose: fencing::ProtectedEndpointSignaturePurposeV1::RpcResponse,
        preimage,
    };
    if request.instance_digest.capacity() != 64
        || request.checkpoint.commitment.capacity() != checkpoint.commitment.len()
        || request.checkpoint.head.decision_hash.capacity() != checkpoint.head.decision_hash.len()
        || request.challenge.capacity() != challenge.len()
        || request.preimage.capacity() > frame_bound
    {
        return Err(invalid("formal RPC custody request capacity"));
    }
    ctx.consume_steps(1)?;
    Ok(fee.retain(request))
}

pub(super) fn verify_response_custody(
    response: &Response,
    authority: &VerifiedAuthorityV1,
    role: EndpointRole,
    response_digest: &str,
    mut paid: Option<&mut FormalBoundedContextV1<'_>>,
) -> Result<(), FormalError> {
    let instance = match role {
        EndpointRole::Primary => &authority.definition().primary.instance,
        EndpointRole::Replica => &authority.definition().replica.instance,
    };
    let attestation = response
        .protected_signature
        .as_ref()
        .ok_or(FormalError::FencingUnproven)?;
    let paid_request;
    let legacy_request;
    let request = match paid.as_deref_mut() {
        Some(ctx) => {
            paid_request = paid_custody_request(
                instance,
                &response.body.checkpoint,
                &attestation.body.challenge,
                response_digest,
                ctx,
            )?;
            &*paid_request
        }
        None => {
            legacy_request = fencing::ProtectedEndpointSigningRequestV1 {
                schema_version: 1,
                instance_digest: instance
                    .digest()
                    .map_err(super::super::super::endpoint::fencing_error)?,
                checkpoint: response.body.checkpoint.clone(),
                challenge: attestation.body.challenge.clone(),
                purpose: fencing::ProtectedEndpointSignaturePurposeV1::RpcResponse,
                preimage: bytes(RESPONSE_DOMAIN, &response_digest)?,
            };
            &legacy_request
        }
    };
    with_response_policy(authority, paid, |policy, paid| {
        let legacy_signature;
        let signature = match paid {
            Some(ctx) => {
                let signature = verify_paid_custody(attestation, request, instance, policy, ctx)?;
                ctx.charge(1, signature.len().max(response.signature.len()) as u64)?;
                ctx.charge(
                    1,
                    attestation
                        .body
                        .resource_binding
                        .len()
                        .max(response.body.provider.statement.resource_binding.len())
                        as u64,
                )?;
                signature
            }
            None => {
                legacy_signature = fencing::verify_protected_endpoint_signature(
                    attestation,
                    request,
                    instance,
                    policy,
                )
                .map_err(super::super::super::endpoint::fencing_error)?;
                legacy_signature.as_str()
            }
        };
        if signature != response.signature
            || attestation.body.resource_binding
                != response.body.provider.statement.resource_binding
        {
            return Err(FormalError::FencingUnproven);
        }
        Ok(())
    })
}

// The original fencing predicate accepts fallible operational hooks. Keep
// budget/cancellation errors distinct from fencing errors on the paid path.
#[path = "client_oracle_checks.rs"]
pub(in crate::controlled_authority) mod oracle_checks;

#[derive(Debug)]
pub(in crate::controlled_authority) enum PaidCheckpointError {
    Work(FormalError),
    Provider(fencing::FencingError),
}
impl From<FormalError> for PaidCheckpointError {
    fn from(error: FormalError) -> Self {
        Self::Work(error)
    }
}
impl From<fencing::FencingError> for PaidCheckpointError {
    fn from(error: fencing::FencingError) -> Self {
        Self::Provider(error)
    }
}
impl From<PaidCheckpointError> for FormalError {
    fn from(error: PaidCheckpointError) -> Self {
        match error {
            PaidCheckpointError::Work(e) => e,
            PaidCheckpointError::Provider(e) => super::super::super::endpoint::fencing_error(e),
        }
    }
}

struct PaidProviderFrame(ReservedValue<Vec<u8>>);

impl AsRef<[u8]> for PaidProviderFrame {
    fn as_ref(&self) -> &[u8] {
        self.0.as_slice()
    }
}

fn paid_fencing_frame<T: Serialize>(
    domain: &str,
    statement: &T,
    ctx: &mut FormalBoundedContextV1<'_>,
) -> Result<PaidProviderFrame, PaidCheckpointError> {
    let payload = encode_paid(
        statement,
        64 << 20,
        ctx,
        "formal encoding exceeds byte bound",
        "formal RPC provider statement encoding",
    )?;
    let overflow = || invalid("formal RPC provider frame size overflow");
    let len = payload
        .len()
        .checked_add(domain.len() + 8)
        .ok_or_else(overflow)?;
    let capacity = len.checked_add(4096).ok_or_else(overflow)?;
    let fee = ctx
        .memory()
        .reserve(
            capacity
                .checked_add(std::mem::size_of::<Vec<u8>>())
                .ok_or_else(overflow)?,
            MemoryClass::Ordinary,
        )
        .map_err(|_| invalid("formal RPC provider frame admission"))?;
    ctx.consume_steps(1)?;
    let mut frame = Vec::with_capacity(len);
    if frame.capacity() > capacity {
        return Err(invalid("formal RPC provider frame capacity").into());
    }
    for part in [
        &(domain.len() as u64).to_be_bytes()[..],
        domain.as_bytes(),
        payload.as_slice(),
    ] {
        for chunk in part.chunks(8192) {
            ctx.charge(1, chunk.len() as u64)?;
            frame.extend_from_slice(chunk);
        }
    }
    Ok(PaidProviderFrame(fee.retain(frame)))
}

fn paid_crypto_phase(
    signature: &str,
    key: &str,
    ctx: &mut FormalBoundedContextV1<'_>,
) -> Result<MemoryReservation, PaidCheckpointError> {
    // The decoder may grow a temporary Vec even for malformed input.
    // Admit a conservative input-dependent bound before the original
    // canonical-key/hex/curve/preimage sequence, not just the valid length.
    let bytes = key
        .len()
        .checked_add(signature.len())
        .and_then(|n| n.checked_mul(2))
        .and_then(|n| n.checked_add(4096))
        .and_then(|n| {
            n.checked_add(
                2 * std::mem::size_of::<Vec<u8>>()
                    + std::mem::size_of::<ed25519_dalek::VerifyingKey>()
                    + std::mem::size_of::<ed25519_dalek::Signature>(),
            )
        })
        .ok_or_else(|| invalid("formal RPC provider crypto size overflow"))?;
    ctx.consume_steps(1)?;
    Ok(ctx
        .memory()
        .reserve(bytes, MemoryClass::Ordinary)
        .map_err(|_| invalid("formal RPC provider crypto admission"))?)
}

fn verify_paid_fencing_body<T: Serialize>(
    domain: &str,
    statement: &T,
    signature: &str,
    key: &str,
    ctx: &mut FormalBoundedContextV1<'_>,
) -> Result<(), PaidCheckpointError> {
    let _phase = paid_crypto_phase(signature, key, ctx)?;
    let shared = std::cell::RefCell::new(ctx);
    fencing::verify_with_preimage(
        signature,
        key,
        || paid_fencing_frame(domain, statement, &mut shared.borrow_mut()),
        |n| -> Result<(), PaidCheckpointError> { Ok(shared.borrow_mut().charge(1, n as u64)?) },
    )?;
    Ok(shared.borrow_mut().consume_steps(1)?)
}

fn validate_paid_protected_request(
    request: &fencing::ProtectedEndpointSigningRequestV1,
    ctx: &mut FormalBoundedContextV1<'_>,
) -> Result<(), PaidCheckpointError> {
    let shared = std::cell::RefCell::new(ctx);
    fencing::validate_protected_request_with(
        request,
        |domain| paid_fencing_frame(domain, &(), &mut shared.borrow_mut()),
        |n| -> Result<(), PaidCheckpointError> { Ok(shared.borrow_mut().charge(1, n as u64)?) },
    )
}

fn paid_protected_digest<T: Serialize>(
    value: &T,
    ctx: &mut FormalBoundedContextV1<'_>,
) -> Result<(String, MemoryReservation), PaidCheckpointError> {
    let payload = encode_paid(
        value,
        64 << 20,
        ctx,
        "formal encoding exceeds byte bound",
        "formal RPC protected digest encoding",
    )?;
    let fee = ctx
        .memory()
        .reserve(64 + std::mem::size_of::<String>(), MemoryClass::Ordinary)
        .map_err(|_| invalid("formal RPC protected digest admission"))?;
    let mut hash = blake3::Hasher::new();
    for chunk in payload.as_slice().chunks(8192) {
        ctx.charge(1, chunk.len() as u64)?;
        hash.update(chunk);
    }
    ctx.charge(1, 64)?;
    let digest = hash.finalize().to_hex().to_string();
    if digest.capacity() != 64 {
        return Err(invalid("formal RPC protected digest capacity").into());
    }
    Ok((digest, fee))
}

// The original protocol predicate owns the verdict and evaluation order.
struct PaidCustodyOps<'a, 'ctx> {
    ctx: &'a mut FormalBoundedContextV1<'ctx>,
    instance_fee: Option<MemoryReservation>,
    request_fee: Option<MemoryReservation>,
}

impl fencing::ProtectedSignatureValidationOpsV1 for PaidCustodyOps<'_, '_> {
    type Error = PaidCheckpointError;

    fn validate_request(
        &mut self,
        request: &fencing::ProtectedEndpointSigningRequestV1,
    ) -> Result<(), Self::Error> {
        validate_paid_protected_request(request, self.ctx)
    }

    fn verify_attestation(
        &mut self,
        body: &fencing::ProtectedEndpointSignatureBodyV1,
        signature: &str,
        key: &str,
    ) -> Result<(), Self::Error> {
        verify_paid_fencing_body(
            fencing::PROTECTED_SIGNATURE_ATTEST_DOMAIN,
            body,
            signature,
            key,
            self.ctx,
        )
    }

    fn instance_digest(
        &mut self,
        instance: &fencing::EndpointInstanceBindingV1,
    ) -> Result<String, Self::Error> {
        for field in [
            &instance.world_id,
            &instance.chain_id,
            &instance.endpoint_id,
            &instance.genesis_digest,
            &instance.endpoint_public_key,
            &instance.instance_id,
            &instance.storage_id,
            &instance.storage_fingerprint,
        ] {
            self.ctx.charge(1, field.len() as u64)?;
        }
        instance.validate()?;
        let (digest, fee) = paid_protected_digest(instance, self.ctx)?;
        self.instance_fee = Some(fee);
        Ok(digest)
    }

    fn request_digest(
        &mut self,
        request: &fencing::ProtectedEndpointSigningRequestV1,
    ) -> Result<String, Self::Error> {
        self.validate_request(request)?;
        let (digest, fee) = paid_protected_digest(request, self.ctx)?;
        self.request_fee = Some(fee);
        Ok(digest)
    }

    fn authorized(
        &mut self,
        policy: &fencing::TrustedFencingPolicyV1,
        resource: &str,
    ) -> Result<bool, Self::Error> {
        for binding in &policy.authorized_resource_bindings {
            self.compare(binding.len().max(resource.len()))?;
            if binding == resource {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn compare(&mut self, bytes: usize) -> Result<(), Self::Error> {
        Ok(self.ctx.charge(1, bytes as u64)?)
    }

    fn verify_endpoint(
        &mut self,
        key: &str,
        signature: &str,
        preimage: &[u8],
    ) -> Result<(), Self::Error> {
        let _phase = paid_crypto_phase(signature, key, self.ctx)?;
        fencing::verify_endpoint_preimage_with(key, signature, preimage, |n| self.compare(n))?;
        Ok(self.ctx.consume_steps(1)?)
    }
}

fn verify_paid_custody<'s>(
    attestation: &'s fencing::ProtectedEndpointSignatureV1,
    request: &fencing::ProtectedEndpointSigningRequestV1,
    instance: &fencing::EndpointInstanceBindingV1,
    policy: &fencing::TrustedFencingPolicyV1,
    ctx: &mut FormalBoundedContextV1<'_>,
) -> Result<&'s str, FormalError> {
    Ok(verify_paid_custody_checked(
        attestation,
        request,
        instance,
        policy,
        ctx,
    )?)
}

fn verify_paid_custody_checked<'s>(
    attestation: &'s fencing::ProtectedEndpointSignatureV1,
    request: &fencing::ProtectedEndpointSigningRequestV1,
    instance: &fencing::EndpointInstanceBindingV1,
    policy: &fencing::TrustedFencingPolicyV1,
    ctx: &mut FormalBoundedContextV1<'_>,
) -> Result<&'s str, PaidCheckpointError> {
    let mut ops = PaidCustodyOps {
        ctx,
        instance_fee: None,
        request_fee: None,
    };
    let result = fencing::verify_protected_endpoint_signature_with(
        attestation,
        request,
        instance,
        policy,
        &mut ops,
    )?;
    ops.ctx.consume_steps(1)?;
    Ok(result)
}

/// Server-side original post-provider verifier. The caller owns the signed
/// reply and request through the entire check; the returned signature only
/// borrows that reply. Final copying is a separate response-owner phase.
pub(in crate::controlled_authority::formal) fn verify_paid_server_custody<'s>(
    attestation: &'s fencing::ProtectedEndpointSignatureV1,
    request: &fencing::ProtectedEndpointSigningRequestV1,
    instance: &fencing::EndpointInstanceBindingV1,
    authority: &VerifiedAuthorityV1,
    ctx: &mut FormalBoundedContextV1<'_>,
) -> Result<&'s str, FormalError> {
    with_response_policy(authority, Some(ctx), |policy, paid| {
        let ctx = paid.ok_or_else(|| invalid("formal RPC missing paid server custody context"))?;
        verify_paid_custody(attestation, request, instance, policy, ctx)
    })
}

fn verify_paid_monotonic_checkpoint(
    evidence: &fencing::MonotonicProviderEvidenceV1,
    instance: &fencing::EndpointInstanceBindingV1,
    checkpoint: &fencing::EndpointCheckpointBindingV1,
    policy: &fencing::TrustedFencingPolicyV1,
    ctx: &mut FormalBoundedContextV1<'_>,
) -> Result<(), FormalError> {
    Ok(verify_paid_monotonic_checked(
        evidence, instance, checkpoint, policy, ctx,
    )?)
}

fn verify_paid_monotonic_checked(
    evidence: &fencing::MonotonicProviderEvidenceV1,
    instance: &fencing::EndpointInstanceBindingV1,
    checkpoint: &fencing::EndpointCheckpointBindingV1,
    policy: &fencing::TrustedFencingPolicyV1,
    ctx: &mut FormalBoundedContextV1<'_>,
) -> Result<(), PaidCheckpointError> {
    let shared = std::cell::RefCell::new(ctx);
    // The digest returned through the original hook remains covered until
    // the enclosing predicate has consumed it, including error exits.
    let mut digest_fee = None;
    fencing::verify_monotonic_checkpoint_evidence_with(
        evidence,
        instance,
        checkpoint,
        policy,
        |statement, signature, key| {
            verify_paid_fencing_body(
                fencing::PROVIDER_DOMAIN,
                statement,
                signature,
                key,
                &mut shared.borrow_mut(),
            )
        },
        |instance| -> Result<String, PaidCheckpointError> {
            let mut ctx = shared.borrow_mut();
            for field in [
                &instance.world_id,
                &instance.chain_id,
                &instance.endpoint_id,
                &instance.genesis_digest,
                &instance.endpoint_public_key,
                &instance.instance_id,
                &instance.storage_id,
                &instance.storage_fingerprint,
            ] {
                ctx.charge(1, field.len() as u64)?;
            }
            instance.validate()?;
            let payload = encode_paid(
                instance,
                64 << 20,
                &mut ctx,
                "formal encoding exceeds byte bound",
                "formal RPC provider instance encoding",
            )?;
            digest_fee = Some(
                ctx.memory()
                    .reserve(64 + std::mem::size_of::<String>(), MemoryClass::Ordinary)
                    .map_err(|_| invalid("formal RPC provider instance digest admission"))?,
            );
            ctx.charge(1, payload.len() as u64)?;
            ctx.charge(1, 64)?;
            let digest = fencing::hash_encoded(payload.as_slice());
            if digest.capacity() != 64 {
                return Err(invalid("formal RPC provider instance digest capacity").into());
            }
            for field in [
                &evidence.statement.instance_digest,
                &evidence.statement.checkpoint.commitment,
                &evidence.statement.checkpoint.head.decision_hash,
                &checkpoint.commitment,
                &checkpoint.head.decision_hash,
            ] {
                ctx.charge(1, field.len() as u64)?;
            }
            Ok(digest)
        },
        |policy, resource| {
            let mut ctx = shared.borrow_mut();
            for binding in &policy.authorized_resource_bindings {
                ctx.charge(1, binding.len().max(resource.len()) as u64)?;
                if binding == resource {
                    return Ok(true);
                }
            }
            Ok(false)
        },
    )?;
    Ok(shared.borrow_mut().consume_steps(1)?)
}

pub(super) fn verify_response_checkpoint(
    body: &ResponseBody,
    authority: &VerifiedAuthorityV1,
    instance: &fencing::EndpointInstanceBindingV1,
    paid: Option<&mut FormalBoundedContextV1<'_>>,
) -> Result<(), FormalError> {
    with_policy_clone_context(
        &authority.policy().fencing_provider_public_key,
        &authority.policy().authorized_fencing_resource_bindings,
        paid,
        |policy, paid| match paid {
            Some(ctx) => verify_paid_monotonic_checkpoint(
                &body.provider,
                instance,
                &body.checkpoint,
                policy,
                ctx,
            ),
            None => fencing::verify_monotonic_checkpoint_evidence(
                &body.provider,
                instance,
                &body.checkpoint,
                policy,
            )
            .map_err(super::super::super::endpoint::fencing_error),
        },
    )
}

#[cfg(test)]
mod paid_policy_tests {
    use super::*;
    use oasis7_formal_protocol::controlled_authority::formal::bounded_context::FormalBoundedWorkV1;
    use oasis7_proto::memory_budget::MemoryBudget;

    #[test]
    fn caller_paid_custody_verifier_preserves_original_signed_predicate() {
        let provider = SigningKey::from_bytes(&[7; 32]);
        let endpoint = SigningKey::from_bytes(&[8; 32]);
        let digest = "ab".repeat(32);
        let instance = fencing::EndpointInstanceBindingV1 {
            schema_version: 1,
            world_id: "world".into(),
            chain_id: "chain".into(),
            genesis_digest: digest.clone(),
            authority_epoch: 1,
            endpoint_role: EndpointRole::Primary,
            endpoint_id: "primary".into(),
            endpoint_public_key: hex::encode(endpoint.verifying_key().to_bytes()),
            instance_id: digest.clone(),
            storage_id: digest.clone(),
            storage_fingerprint: digest.clone(),
        };
        let checkpoint = fencing::EndpointCheckpointBindingV1 {
            revision: 2,
            commitment: digest.clone(),
            head: crate::controlled_authority::replicated_protocol::HeadAnchor {
                position: 1,
                decision_hash: digest.clone(),
                qualified: true,
            },
        };
        let mut request = fencing::ProtectedEndpointSigningRequestV1 {
            schema_version: 1,
            instance_digest: instance.digest().unwrap(),
            checkpoint,
            challenge: "cd".repeat(32),
            purpose: fencing::ProtectedEndpointSignaturePurposeV1::RpcResponse,
            preimage: bytes(RESPONSE_DOMAIN, &digest).unwrap(),
        };
        request.preimage.extend_from_slice(&[42; 9000]);
        let body = fencing::ProtectedEndpointSignatureBodyV1 {
            schema_version: 1,
            custody: fencing::ProtectedSignerCustodyV1::NonexportableLeaseBoundV1,
            instance_digest: request.instance_digest.clone(),
            resource_binding: "resource-b".into(),
            checkpoint: request.checkpoint.clone(),
            request_digest: request.digest().unwrap(),
            challenge: request.challenge.clone(),
            endpoint_signature: hex::encode(endpoint.sign(&request.preimage).to_bytes()),
        };
        let signed = |body: fencing::ProtectedEndpointSignatureBodyV1| {
            let provider_signature = fencing::sign_fencing_body(
                fencing::PROTECTED_SIGNATURE_ATTEST_DOMAIN,
                &body,
                &provider,
            )
            .unwrap();
            fencing::ProtectedEndpointSignatureV1 {
                body,
                provider_signature,
            }
        };
        let attestation = signed(body.clone());
        let mut bad_endpoint = body.clone();
        bad_endpoint.endpoint_signature = "00".repeat(64);
        let bad_endpoint = signed(bad_endpoint);
        let mut bad_request = body;
        bad_request.request_digest = "ef".repeat(32);
        let bad_request = signed(bad_request);
        let mut bad_provider = attestation.clone();
        bad_provider.provider_signature = "a".repeat(9001);
        let policy = fencing::TrustedFencingPolicyV1 {
            provider_public_key: hex::encode(provider.verifying_key().to_bytes()),
            authorized_resource_bindings: vec!["resource-a".into(), "resource-b".into()],
        };
        let mut denied = policy.clone();
        denied.authorized_resource_bindings.clear();
        let pool = MemoryBudget::new(1 << 20, 0).unwrap();
        let work = FormalBoundedWorkV1::new(10_000, 1 << 20).unwrap();
        let mut stop = || false;
        let mut ctx = FormalBoundedContextV1::new(&pool, &work, &mut stop);
        let before = (work.remaining_steps(), work.remaining_read_bytes());
        assert_eq!(
            verify_paid_custody(&attestation, &request, &instance, &policy, &mut ctx).unwrap(),
            attestation.body.endpoint_signature
        );
        for (candidate, trust) in [
            (&attestation, &policy),
            (&bad_endpoint, &policy),
            (&bad_request, &policy),
            (&bad_provider, &policy),
            (&attestation, &denied),
        ] {
            let original =
                fencing::verify_protected_endpoint_signature(candidate, &request, &instance, trust)
                    .map_err(|error| FormalError::from(PaidCheckpointError::from(error)));
            let paid = verify_paid_custody(candidate, &request, &instance, trust, &mut ctx);
            assert_eq!(paid.map(str::to_owned), original);
            assert_eq!(pool.used(), 0);
        }
        assert!(work.remaining_steps() < before.0);
        assert!(work.remaining_read_bytes() < before.1);
        let empty = MemoryBudget::new(0, 0).unwrap();
        let mut ctx = FormalBoundedContextV1::new(&empty, &work, &mut stop);
        assert!(verify_paid_custody(&attestation, &request, &instance, &policy, &mut ctx).is_err());
        assert_eq!(empty.used(), 0);
        let mut cancel = || true;
        let mut ctx = FormalBoundedContextV1::new(&pool, &work, &mut cancel);
        assert!(matches!(
            verify_paid_custody(&attestation, &request, &instance, &policy, &mut ctx),
            Err(FormalError::Invalid(reason)) if reason == "bounded archive read cancelled"
        ));
        assert_eq!(pool.used(), 0);
    }

    #[test]
    fn caller_paid_monotonic_checkpoint_preserves_signed_predicate_and_work() {
        let key = SigningKey::from_bytes(&[7; 32]);
        let digest = "ab".repeat(32);
        let instance = fencing::EndpointInstanceBindingV1 {
            schema_version: 1,
            world_id: "world".into(),
            chain_id: "chain".into(),
            genesis_digest: digest.clone(),
            authority_epoch: 1,
            endpoint_role: EndpointRole::Primary,
            endpoint_id: "primary".into(),
            endpoint_public_key: digest.clone(),
            instance_id: digest.clone(),
            storage_id: digest.clone(),
            storage_fingerprint: digest.clone(),
        };
        let checkpoint = fencing::EndpointCheckpointBindingV1 {
            revision: 2,
            commitment: digest.clone(),
            head: crate::controlled_authority::replicated_protocol::HeadAnchor {
                position: 1,
                decision_hash: digest,
                qualified: true,
            },
        };
        let statement = fencing::MonotonicProviderStatementV1 {
            schema_version: 1,
            capability: fencing::ProviderCapabilityV1::MonotonicExclusiveSignerStorageV1,
            resource_binding: "resource-b".into(),
            instance_digest: instance.digest().unwrap(),
            checkpoint: checkpoint.clone(),
            epoch_floor: 1,
            seal_digest: None,
        };
        let signature =
            fencing::sign_fencing_body(fencing::PROVIDER_DOMAIN, &statement, &key).unwrap();
        let evidence = fencing::MonotonicProviderEvidenceV1 {
            statement,
            signature,
        };
        let policy = fencing::TrustedFencingPolicyV1 {
            provider_public_key: hex::encode(key.verifying_key().to_bytes()),
            authorized_resource_bindings: vec!["resource-a".into(), "resource-b".into()],
        };
        let pool = MemoryBudget::new(1 << 20, 0).unwrap();
        let work = FormalBoundedWorkV1::new(10_000, 1 << 20).unwrap();
        let mut stop = || false;
        let mut ctx = FormalBoundedContextV1::new(&pool, &work, &mut stop);
        let before = (work.remaining_steps(), work.remaining_read_bytes());
        let mut bad_signature = evidence.clone();
        bad_signature.signature = "00".repeat(64);
        let mut bad_checkpoint = checkpoint.clone();
        bad_checkpoint.revision += 1;
        let mut denied_policy = policy.clone();
        denied_policy.authorized_resource_bindings.clear();
        for (candidate, floor, trust) in [
            (&evidence, &checkpoint, &policy),
            (&bad_signature, &checkpoint, &policy),
            (&evidence, &bad_checkpoint, &policy),
            (&evidence, &checkpoint, &denied_policy),
        ] {
            let original =
                fencing::verify_monotonic_checkpoint_evidence(candidate, &instance, floor, trust)
                    .map_err(|error| FormalError::from(PaidCheckpointError::from(error)));
            let paid =
                verify_paid_monotonic_checkpoint(candidate, &instance, floor, trust, &mut ctx);
            assert_eq!(paid, original);
            assert_eq!(pool.used(), 0);
        }
        assert!(work.remaining_steps() < before.0);
        assert!(work.remaining_read_bytes() < before.1);

        let empty = MemoryBudget::new(0, 0).unwrap();
        let mut ctx = FormalBoundedContextV1::new(&empty, &work, &mut stop);
        assert!(
            verify_paid_monotonic_checkpoint(&evidence, &instance, &checkpoint, &policy, &mut ctx,)
                .is_err()
        );
        assert_eq!(empty.used(), 0);

        let mut cancel = || true;
        let mut ctx = FormalBoundedContextV1::new(&pool, &work, &mut cancel);
        assert!(matches!(
            verify_paid_monotonic_checkpoint(&evidence, &instance, &checkpoint, &policy, &mut ctx),
            Err(FormalError::Invalid(reason)) if reason == "bounded archive read cancelled"
        ));
        assert_eq!(pool.used(), 0);
    }

    #[test]
    fn caller_paid_custody_request_matches_original_and_retains_graph() {
        let digest = "ab".repeat(32);
        let instance = fencing::EndpointInstanceBindingV1 {
            schema_version: 1,
            world_id: "world".into(),
            chain_id: "chain".into(),
            genesis_digest: digest.clone(),
            authority_epoch: 1,
            endpoint_role: EndpointRole::Primary,
            endpoint_id: "primary".into(),
            endpoint_public_key: digest.clone(),
            instance_id: digest.clone(),
            storage_id: digest.clone(),
            storage_fingerprint: digest.clone(),
        };
        let checkpoint = fencing::EndpointCheckpointBindingV1 {
            revision: 2,
            commitment: digest.clone(),
            head: crate::controlled_authority::replicated_protocol::HeadAnchor {
                position: 1,
                decision_hash: digest.clone(),
                qualified: true,
            },
        };
        let challenge = "cd".repeat(32);
        let expected = fencing::ProtectedEndpointSigningRequestV1 {
            schema_version: 1,
            instance_digest: instance.digest().unwrap(),
            checkpoint: checkpoint.clone(),
            challenge: challenge.clone(),
            purpose: fencing::ProtectedEndpointSignaturePurposeV1::RpcResponse,
            preimage: bytes(RESPONSE_DOMAIN, &digest).unwrap(),
        };
        let pool = MemoryBudget::new(1 << 20, 0).unwrap();
        let work = FormalBoundedWorkV1::new(10_000, 1 << 20).unwrap();
        let mut stop = || false;
        let mut ctx = FormalBoundedContextV1::new(&pool, &work, &mut stop);
        let before = (work.remaining_steps(), work.remaining_read_bytes());
        let paid =
            paid_custody_request(&instance, &checkpoint, &challenge, &digest, &mut ctx).unwrap();
        assert_eq!(*paid, expected);
        assert_eq!(pool.used(), paid.reserved_bytes());
        assert!(pool.used() > expected.preimage.len());
        assert!(work.remaining_steps() < before.0);
        assert!(work.remaining_read_bytes() < before.1);
        drop(paid);
        assert_eq!(pool.used(), 0);

        let empty = MemoryBudget::new(0, 0).unwrap();
        let mut ctx = FormalBoundedContextV1::new(&empty, &work, &mut stop);
        assert!(
            paid_custody_request(&instance, &checkpoint, &challenge, &digest, &mut ctx).is_err()
        );
        assert_eq!(empty.used(), 0);
        let mut cancel = || true;
        let mut ctx = FormalBoundedContextV1::new(&pool, &work, &mut cancel);
        assert!(matches!(
            paid_custody_request(&instance, &checkpoint, &challenge, &digest, &mut ctx),
            Err(FormalError::Invalid(reason)) if reason == "bounded archive read cancelled"
        ));
        assert_eq!(pool.used(), 0);
    }

    #[test]
    fn caller_paid_policy_clones_hold_real_graphs_and_release() {
        let key = "ab".repeat(32);
        let bindings = vec!["resource-a".to_owned(), "resource-b".to_owned()];
        let bytes = std::mem::size_of::<fencing::TrustedFencingPolicyV1>()
            + key.len()
            + bindings.len() * std::mem::size_of::<String>()
            + bindings.iter().map(String::len).sum::<usize>();
        let work = FormalBoundedWorkV1::new(30, 1 << 20).unwrap();
        let pool = MemoryBudget::new(bytes, 0).unwrap();
        let mut stop = || false;
        let mut ctx = FormalBoundedContextV1::new(&pool, &work, &mut stop);
        let remaining = (work.remaining_steps(), work.remaining_read_bytes());
        for _ in 0..2 {
            with_policy_clone(&key, &bindings, Some(&mut ctx), |policy| {
                assert_eq!(pool.used(), bytes);
                assert_eq!(policy.provider_public_key, key);
                assert_eq!(policy.authorized_resource_bindings, bindings);
                Ok(())
            })
            .unwrap();
            assert_eq!(pool.used(), 0);
        }
        assert!(work.remaining_steps() < remaining.0);
        assert!(work.remaining_read_bytes() < remaining.1);
        let too_small = MemoryBudget::new(bytes - 1, 0).unwrap();
        let mut ctx = FormalBoundedContextV1::new(&too_small, &work, &mut stop);
        let error = with_policy_clone::<()>(&key, &bindings, Some(&mut ctx), |_| {
            panic!("unpaid verifier ran")
        })
        .unwrap_err();
        assert_eq!(error, invalid("formal RPC policy clone admission"));
        assert_eq!(too_small.used(), 0);
        let mut checks = 0;
        let mut cancel = || {
            checks += 1;
            checks > 1
        };
        let mut ctx = FormalBoundedContextV1::new(&pool, &work, &mut cancel);
        let result: Result<(), FormalError> =
            with_policy_clone(&key, &bindings, Some(&mut ctx), |_| {
                panic!("cancelled verifier ran")
            });
        assert_eq!(
            result.unwrap_err(),
            invalid("bounded archive read cancelled")
        );
        assert_eq!(pool.used(), 0);
    }
}
