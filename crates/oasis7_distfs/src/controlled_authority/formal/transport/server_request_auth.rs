//! Shared paid Request authentication buffers; original predicates confer authority.
use super::*;
use oasis7_formal_protocol::controlled_authority::formal::bounded_context::FormalBoundedContextV1;
use oasis7_formal_protocol::controlled_authority::formal::context_wire::encode_paid;
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation, ReservedValue};
use std::{cell::RefCell, mem::size_of};

const LIMIT: usize = 64 << 20;
pub(super) const DIGEST_DOMAIN: &str = "oasis7.formal.endpoint.rpc.request_digest.v1";
pub(super) struct Preimage(ReservedValue<Vec<u8>>);
impl AsRef<[u8]> for Preimage {
    fn as_ref(&self) -> &[u8] {
        self.0.as_slice()
    }
}
fn encoded<T: Serialize>(
    value: &T,
    ctx: &mut FormalBoundedContextV1<'_>,
) -> Result<ReservedValue<Vec<u8>>, FormalError> {
    encode_paid(
        value,
        LIMIT,
        ctx,
        "formal encoding exceeds byte bound",
        "formal RPC request encoding",
    )
}
pub(super) fn frame<T: Serialize>(
    domain: &str,
    value: &T,
    ctx: &mut FormalBoundedContextV1<'_>,
) -> Result<Preimage, FormalError> {
    let payload = encoded(value, ctx)?;
    let length = payload
        .len()
        .checked_add(domain.len())
        .and_then(|n| n.checked_add(8))
        .ok_or_else(|| invalid("formal RPC request preimage layout"))?;
    let capacity = length
        .checked_add(4096)
        .ok_or_else(|| invalid("formal RPC request preimage layout"))?;
    let allocation = capacity
        .checked_add(size_of::<Vec<u8>>())
        .ok_or_else(|| invalid("formal RPC request preimage layout"))?;
    ctx.consume_steps(1)?;
    let fee = ctx
        .memory()
        .reserve(allocation, MemoryClass::Ordinary)
        .map_err(|_| invalid("formal RPC request preimage admission"))?;
    let mut bytes = Vec::with_capacity(length);
    if bytes.capacity() > capacity {
        return Err(invalid("formal RPC request preimage capacity"));
    }
    for part in [
        &(domain.len() as u64).to_be_bytes()[..],
        domain.as_bytes(),
        payload.as_slice(),
    ] {
        for chunk in part.chunks(8192) {
            ctx.charge(1, chunk.len() as u64)?;
            bytes.extend_from_slice(chunk);
        }
    }
    Ok(Preimage(fee.retain(bytes)))
}
// The authority is already trusted, but its original validators are still
// required by the digest APIs. Account their repeated scans and fixed key
// decoding/curve workspace conservatively before invoking those validators.
fn charge_instance_validation(
    instance: &fencing::EndpointInstanceBindingV1,
    ctx: &mut FormalBoundedContextV1<'_>,
) -> Result<(), FormalError> {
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
        charge_validation_scan(field, ctx)?;
    }
    Ok(())
}

fn charge_validation_scan(
    value: &str,
    ctx: &mut FormalBoundedContextV1<'_>,
) -> Result<(), FormalError> {
    let bytes = u64::try_from(value.len())
        .ok()
        .and_then(|n| n.checked_mul(8))
        .ok_or_else(|| invalid("formal RPC identity validation layout"))?;
    ctx.charge(8, bytes)
}

pub(in crate::controlled_authority::formal) fn paid_authority_digest(
    definition: &AuthorityDefinitionV1,
    ctx: &mut FormalBoundedContextV1<'_>,
) -> Result<(String, MemoryReservation), FormalError> {
    for field in [
        &definition.world.world_id,
        &definition.world.chain_id,
        &definition.world.genesis_digest,
        &definition.profile,
        &definition.writer_public_key,
        &definition.recovery_policy_digest,
        &definition.primary.fault_domain_id,
        &definition.replica.fault_domain_id,
    ] {
        charge_validation_scan(field, ctx)?;
    }
    if let Some(parent) = &definition.predecessor_authority_id {
        charge_validation_scan(parent, ctx)?;
    }
    charge_instance_validation(&definition.primary.instance, ctx)?;
    charge_instance_validation(&definition.replica.instance, ctx)?;
    let scratch = ctx
        .memory()
        .reserve(
            4096 + 3 * (32 + size_of::<Vec<u8>>() + size_of::<ed25519_dalek::VerifyingKey>()),
            MemoryClass::Ordinary,
        )
        .map_err(|_| invalid("formal RPC authority validation admission"))?;
    definition.validate()?;
    drop(scratch);
    value_digest(Some(AUTHORITY_ID_DOMAIN_V1), definition, ctx)
}

pub(in crate::controlled_authority::formal) fn paid_instance_digest(
    instance: &fencing::EndpointInstanceBindingV1,
    ctx: &mut FormalBoundedContextV1<'_>,
) -> Result<(String, MemoryReservation), FormalError> {
    charge_instance_validation(instance, ctx)?;
    instance
        .validate()
        .map_err(super::super::endpoint::fencing_error)?;
    value_digest(None, instance, ctx)
}

// Keep one original paid validator/hash path for both Request and signed HOT.
// An authority mismatch must not evaluate the selected instance digest.
pub(in crate::controlled_authority::formal) fn matches_paid_pinned_identity(
    authority_id: &str,
    instance_digest: &str,
    definition: &AuthorityDefinitionV1,
    instance: &fencing::EndpointInstanceBindingV1,
    ctx: &mut FormalBoundedContextV1<'_>,
) -> Result<bool, FormalError> {
    let (digest, fee) = paid_authority_digest(definition, ctx)?;
    let digest = fee.retain(digest);
    ctx.charge(1, authority_id.len().max(digest.len()) as u64)?;
    if authority_id != digest.as_str() {
        return Ok(false);
    }
    drop(digest);
    let (digest, fee) = paid_instance_digest(instance, ctx)?;
    let digest = fee.retain(digest);
    ctx.charge(1, instance_digest.len().max(digest.len()) as u64)?;
    if instance_digest != digest.as_str() {
        return Ok(false);
    }
    ctx.consume_steps(0)?;
    Ok(true)
}

// The original pre-dispatch gate, shared by paid and legacy server paths.
// Do not compute the selected instance digest until authority matches.
pub(super) fn verify_pinned_request(
    body: &RequestBody,
    definition: &AuthorityDefinitionV1,
    instance: &fencing::EndpointInstanceBindingV1,
    mut paid: Option<&mut FormalBoundedContextV1<'_>>,
) -> Result<(), FormalError> {
    fn charge(
        paid: &mut Option<&mut FormalBoundedContextV1<'_>>,
        bytes: usize,
    ) -> Result<(), FormalError> {
        if let Some(ctx) = paid.as_deref_mut() {
            ctx.charge(1, bytes as u64)?;
        }
        Ok(())
    }

    fn same(
        left: &str,
        right: &str,
        paid: &mut Option<&mut FormalBoundedContextV1<'_>>,
    ) -> Result<bool, FormalError> {
        charge(paid, left.len().max(right.len()))?;
        Ok(left == right)
    }

    let mismatch = || invalid("formal RPC exact pinned authority/instance");
    charge(&mut paid, body.challenge.len())?;
    hash_hex(&body.challenge)?;
    charge(&mut paid, body.minimum.record_id.len())?;
    hash_hex(&body.minimum.record_id)?;
    charge(&mut paid, 0)?;
    if body.schema_version != 1
        || !same(&body.world.world_id, &definition.world.world_id, &mut paid)?
        || !same(&body.world.chain_id, &definition.world.chain_id, &mut paid)?
        || !same(
            &body.world.genesis_digest,
            &definition.world.genesis_digest,
            &mut paid,
        )?
    {
        return Err(mismatch());
    }
    match paid {
        Some(ctx) => {
            if !matches_paid_pinned_identity(
                &body.authority_id,
                &body.instance_digest,
                definition,
                instance,
                ctx,
            )? {
                return Err(mismatch());
            }
        }
        None => {
            if body.authority_id != definition.authority_id()?
                || body.instance_digest
                    != instance
                        .digest()
                        .map_err(super::super::endpoint::fencing_error)?
            {
                return Err(mismatch());
            }
        }
    }
    Ok(())
}

pub(super) fn verify_request(
    body: &RequestBody,
    signature: &str,
    key: &str,
    ctx: &mut FormalBoundedContextV1<'_>,
) -> Result<(), FormalError> {
    verify_paid_signature(
        REQUEST_DOMAIN,
        body,
        signature,
        key,
        ctx,
        "formal RPC request crypto admission",
    )
}

pub(in crate::controlled_authority::formal) fn verify_paid_signature<T: Serialize>(
    domain: &str,
    value: &T,
    signature: &str,
    key: &str,
    ctx: &mut FormalBoundedContextV1<'_>,
    admission_error: &str,
) -> Result<(), FormalError> {
    ctx.consume_steps(1)?;
    // Original hex decoding and verifier phase, separate from payload/frame.
    let _phase = ctx
        .memory()
        .reserve(
            4096 + 96
                + 2 * size_of::<Vec<u8>>()
                + size_of::<ed25519_dalek::VerifyingKey>()
                + size_of::<ed25519_dalek::Signature>(),
            MemoryClass::Ordinary,
        )
        .map_err(|_| invalid(admission_error))?;
    {
        let shared = RefCell::new(&mut *ctx);
        verify_with_preimage(
            signature,
            key,
            || frame(domain, value, &mut shared.borrow_mut()),
            |n| shared.borrow_mut().charge(1, n as u64),
        )?;
    }
    ctx.consume_steps(1)
}
pub(super) fn request_digest(
    body: &RequestBody,
    ctx: &mut FormalBoundedContextV1<'_>,
) -> Result<(String, MemoryReservation), FormalError> {
    value_digest(Some(DIGEST_DOMAIN), body, ctx)
}

// Domain-prefixed authority/Request hashes and the fencing instance's raw
// CBOR hash share the same encoder and live output reservation.
pub(super) fn value_digest<T: Serialize>(
    domain: Option<&str>,
    value: &T,
    ctx: &mut FormalBoundedContextV1<'_>,
) -> Result<(String, MemoryReservation), FormalError> {
    let payload = encoded(value, ctx)?;
    ctx.consume_steps(1)?;
    let fee = ctx
        .memory()
        .reserve(64 + size_of::<String>(), MemoryClass::Ordinary)
        .map_err(|_| invalid("formal RPC request digest admission"))?;
    let mut hash = blake3::Hasher::new();
    // Same original domain preimage, streamed without a second full Vec.
    if let Some(domain) = domain {
        for part in [&(domain.len() as u64).to_be_bytes()[..], domain.as_bytes()] {
            for chunk in part.chunks(8192) {
                ctx.charge(1, chunk.len() as u64)?;
                hash.update(chunk);
            }
        }
    }
    for chunk in payload.as_slice().chunks(8192) {
        ctx.charge(1, chunk.len() as u64)?;
        hash.update(chunk);
    }
    ctx.charge(1, 64)?;
    let digest = hash.finalize().to_hex().to_string();
    if digest.capacity() != 64 {
        return Err(invalid("formal RPC request digest capacity"));
    }
    // Private transfer: serve_stream keeps this fee while the String moves
    // into ResponseBody and remains live through physical response output.
    Ok((digest, fee))
}

#[cfg(test)]
#[path = "server_request_auth_tests.rs"]
mod tests;
