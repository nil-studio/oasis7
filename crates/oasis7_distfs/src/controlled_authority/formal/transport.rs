//! Separate authenticated formal-profile wire domain. Loopback listeners require
//! an authenticated encrypted tunnel for cross-host deployment.
use super::{crypto::*, endpoint::*, *};
use crate::controlled_authority::replicated_protocol::{ClosedRecord, EndpointRole};
use ed25519_dalek::{Signer, SigningKey};
use oasis7_formal_protocol::controlled_authority::formal::{
    bounded_context::FormalBoundedContextV1, context_wire::encode_paid,
};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation, ReservedValue};
use serde::{Deserialize, Serialize};
mod archive_delegation;
mod client;
mod durable_set;
#[path = "transport/server_request_auth.rs"]
mod request_auth;
pub use archive_delegation::{
    ArchiveReadGrantBodyV1, SignedArchiveReadGrantV1, archive_read_grant_signing_bytes,
};
mod server;
mod wire;
pub(crate) use client::VerifiedNativeRpcContextV1;
pub(in crate::controlled_authority) use client::attestation::oracle_checks;
pub(super) use client::verify_paid_server_custody;
pub use client::{PaidRemoteFormalQueryV1, RemoteFormalEndpoint, VerifiedEndpointObservationV1};
pub use durable_set::{DurableSetCandidateServerV1, RemoteDurableSetCandidateV1};
pub(super) use request_auth::{
    matches_paid_pinned_identity, paid_authority_digest, paid_instance_digest,
    verify_paid_signature,
};
pub use server::{FormalEndpointServer, FormalRpcFrameAdmissionLimitsV1};
pub(crate) use wire::{Command, Request, RequestBody, Response, ResponseBody, Value};
pub(crate) const REQUEST_DOMAIN: &str = "oasis7.formal.endpoint.rpc.request.v1";
pub(crate) const RESPONSE_DOMAIN: &str = "oasis7.formal.endpoint.rpc.response.v1";
pub(crate) const RESPONSE_DIGEST_DOMAIN: &str = "oasis7.formal.endpoint.rpc.response_body.v1";

// Shared original response digest for the server signer and caller verifier.
pub(crate) fn paid_response_digest(
    body: &ResponseBody,
    ctx: &mut FormalBoundedContextV1<'_>,
) -> Result<ReservedValue<String>, FormalError> {
    let payload = encode_paid(
        body,
        64 << 20,
        ctx,
        "formal encoding exceeds byte bound",
        "formal RPC response body encoding",
    )?;
    ctx.consume_steps(1)?;
    // Admit the digest while its input payload is still live in the same pool.
    let fee = ctx
        .memory()
        .reserve(64 + std::mem::size_of::<String>(), MemoryClass::Ordinary)
        .map_err(|_| invalid("formal RPC response digest admission"))?;
    let mut hash = blake3::Hasher::new();
    for part in [
        &(RESPONSE_DIGEST_DOMAIN.len() as u64).to_be_bytes()[..],
        RESPONSE_DIGEST_DOMAIN.as_bytes(),
        payload.as_slice(),
    ] {
        for chunk in part.chunks(8192) {
            ctx.charge(1, chunk.len() as u64)?;
            hash.update(chunk);
        }
    }
    ctx.charge(1, 64)?;
    let digest = hash.finalize().to_hex().to_string();
    if digest.capacity() != 64 {
        return Err(invalid("formal RPC response digest capacity"));
    }
    Ok(fee.retain(digest))
}

// The original serializer must not traverse a caller's source graph before
// charging its Work. Count its actual writes without allocating a wire copy.
fn paid_source_len<T: serde::Serialize>(
    value: &T,
    limit: usize,
    ctx: &mut FormalBoundedContextV1<'_>,
) -> Result<usize, FormalError> {
    struct Count<'a, 'b> {
        length: usize,
        limit: usize,
        ctx: &'a mut FormalBoundedContextV1<'b>,
        first_error: Option<FormalError>,
    }
    impl std::io::Write for Count<'_, '_> {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if self.first_error.is_some() {
                return Err(std::io::Error::other("signed Query source admission"));
            }
            let Some(next) = self
                .length
                .checked_add(bytes.len())
                .filter(|n| *n <= self.limit)
            else {
                self.first_error = Some(invalid("formal paid signed Query source frame bound"));
                return Err(std::io::Error::other("signed Query source admission"));
            };
            for chunk in bytes.chunks(8192) {
                if let Err(error) = self.ctx.charge(1, chunk.len() as u64) {
                    self.first_error = Some(error);
                    return Err(std::io::Error::other("signed Query source admission"));
                }
            }
            self.length = next;
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    ctx.consume_steps(1)?;
    let mut count = Count {
        length: 0,
        limit,
        ctx,
        first_error: None,
    };
    let result = serde_cbor::to_writer(&mut count, value);
    if let Some(error) = count.first_error {
        return Err(error);
    }
    result.map_err(|error| invalid(error.to_string()))?;
    count.ctx.consume_steps(0)?;
    Ok(count.length)
}

// A signed response authenticates the envelope, not the correspondence of a
// Recorded state to this Query's original request. Check that relation before
// advancing the caller's protected minimum, using the same continuing Work.
pub(in crate::controlled_authority::formal) fn verify_paid_query_result(
    command: &Command,
    result: &Result<Value, FormalError>,
    ctx: &mut FormalBoundedContextV1<'_>,
) -> Result<(), FormalError> {
    ctx.consume_steps(1)?;
    let Command::Query(request) = command else {
        return Err(invalid("formal paid Query request type"));
    };
    match result {
        Ok(Value::Query(outcome)) => {
            if let FormalQueryOutcomeV1::Recorded(state) = outcome.as_ref() {
                let recorded = state.request_digest();
                ctx.charge(1, request.len().max(recorded.len()) as u64)?;
                if request != recorded {
                    return Err(invalid("formal paid Query recorded request binding"));
                }
            }
            Ok(())
        }
        // The authenticated original remote error remains borrowed in its owner.
        Err(_) => Ok(()),
        _ => Err(invalid("formal paid Query response type")),
    }
}

// Keep the original query and its conservative response memory admission.
// Prepay the actual closed state's serializer traversal and a separate clone
// debit before constructing any response DTO. This is conservative Work
// accounting, not an exact allocator measurement or new execution authority.
pub(in crate::controlled_authority::formal) fn copy_paid_query_response(
    paid: &PaidFormalRequestQueryV1,
    ctx: &mut FormalBoundedContextV1<'_>,
) -> Result<(Value, MemoryReservation), FormalError> {
    ctx.consume_steps(0)?;
    if !paid.uses_budget(ctx.memory()) {
        return Err(invalid("formal paid Query response foreign pool"));
    }
    let workspace = paid.response_copy_workspace()?;
    let fee = ctx
        .memory()
        .reserve(workspace, MemoryClass::Ordinary)
        .map_err(|_| invalid("formal paid Query response admission"))?;
    let outcome = match paid.state() {
        Some(state) => {
            let before = ctx.work().remaining_steps();
            let length = paid_source_len(state, 64 << 20, ctx)?;
            let visits = before
                .checked_sub(ctx.work().remaining_steps())
                .ok_or_else(|| invalid("formal paid Query copy work increased"))?;
            // Every dynamic member is visited by the closed original
            // serializer. Charge that traversal again and the full encoded
            // length for the original synchronous clone before it starts.
            ctx.charge(visits.max(1), length as u64)?;
            FormalQueryOutcomeV1::Recorded(Box::new(state.clone()))
        }
        None => {
            ctx.consume_steps(1)?;
            FormalQueryOutcomeV1::NotRecorded
        }
    };
    let value = Value::Query(Box::new(outcome));
    ctx.consume_steps(0)?;
    Ok((value, fee))
}
