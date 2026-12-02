use super::super::transport::{
    Command, RESPONSE_DIGEST_DOMAIN, RESPONSE_DOMAIN, Response, ResponseBody, Value,
    matches_paid_pinned_identity, paid_authority_digest, paid_instance_digest,
    paid_response_digest, verify_paid_server_custody,
};
use super::*;
use oasis7_formal_protocol::controlled_authority::formal::bounded_context::FormalBoundedContextV1;
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation, ReservedValue};
#[path = "endpoint_rpc_archive_chunk_paid.rs"]
mod archive_chunk_paid;
#[path = "endpoint_rpc_business_path_paid.rs"]
mod business_path_paid;
#[path = "endpoint_rpc_minimum_paid.rs"]
mod minimum_paid;
#[path = "endpoint_rpc_oracle_reply.rs"]
mod oracle_reply;
use archive_chunk_paid::{PaidArchiveChunkRetention, paid_archive_chunk};
use business_path_paid::{PaidBusinessPathRetention, paid_business_index_path};
use minimum_paid::MinimumSource;
pub(crate) use minimum_paid::RpcReadBudget;
pub(super) use oracle_reply::sign_with_paid_oracle;
#[cfg(test)]
pub(super) use oracle_reply::sign_with_paid_oracle_reply;

pub(crate) struct RpcResponseOwner {
    // Drop the serialized fields before their source/copy reservations.
    response: Response,
    // Paid raw Original and its exact wire copy outlive response signing.
    _archive_object: Option<ArchiveObjectRetention>,
    _archive_chunk: Option<PaidArchiveChunkRetention>,
    _business_path: Option<PaidBusinessPathRetention>,
    _checkpoint: Option<CheckpointRetention>,
    _ancestry: Option<minimum_paid::AncestryRetention>,
    // Both the protected attestation graph and its separate endpoint signature
    // copy stay charged until the complete response is dropped.
    _signature_copy_fee: Option<MemoryReservation>,
    // The original pinned response identity digests stay paid until wire drop.
    _identity_fees: Option<[MemoryReservation; 2]>,
    // Paid original response world/head/checkpoint deep String copies live until wire Drop.
    _header_copy_fee: Option<MemoryReservation>,
}
impl RpcResponseOwner {
    #[cfg(test)]
    pub(in crate::controlled_authority::formal::endpoint) fn signature_owner_bytes(&self) -> usize {
        self._signature_copy_fee
            .as_ref()
            .map_or(0, MemoryReservation::bytes)
    }
    pub(crate) fn response(&self) -> &Response {
        &self.response
    }
}
pub(super) fn paid_signature_copy(
    source: &str,
    ctx: &mut FormalBoundedContextV1<'_>,
) -> Result<(String, MemoryReservation), FormalError> {
    let len = source.len();
    ctx.charge(1, len as u64)?;
    let fee = ctx
        .memory()
        .reserve(len, MemoryClass::Ordinary)
        .map_err(|_| invalid("formal RPC signature copy admission"))?;
    let mut signature = String::with_capacity(len);
    if signature.capacity() > len {
        return Err(invalid("formal RPC signature copy capacity"));
    }
    signature.push_str(source);
    Ok((signature, fee))
}

// The protected RPC preimage is a fixed domain plus a 64-byte hex digest.
// Reserve conservative encoder/allocator workspace as well as both owned
// request copies. Provider-internal workspace is a separate admission phase.
fn prepay_protected_rpc_request(
    instance_digest: &str,
    checkpoint: &fencing::EndpointCheckpointBindingV1,
    response_digest: &str,
    ctx: &mut FormalBoundedContextV1<'_>,
) -> Result<MemoryReservation, FormalError> {
    if response_digest.len() != 64 || instance_digest.len() != 64 {
        return Err(invalid("formal RPC signing request digest layout"));
    }
    let layout = || invalid("formal RPC signing request layout");
    let fields = instance_digest
        .len()
        .checked_add(checkpoint.commitment.len())
        .and_then(|n| n.checked_add(checkpoint.head.decision_hash.len()))
        .and_then(|n| n.checked_add(64)) // original fresh challenge
        .ok_or_else(layout)?;
    let frame = 8 + RESPONSE_DOMAIN.len() + 2 + response_digest.len();
    let allocation = fields
        .checked_add(std::mem::size_of::<
            fencing::ProtectedEndpointSigningRequestV1,
        >())
        .and_then(|n| n.checked_add(4096)) // framing Vec and allocator growth
        .and_then(|n| n.checked_mul(2))
        .and_then(|n| n.checked_add(4096)) // transient encoder workspace
        .ok_or_else(layout)?;
    let copy_work = fields
        .checked_add(frame)
        .and_then(|n| n.checked_mul(2))
        .and_then(|n| n.checked_add(frame + 64))
        .ok_or_else(layout)?;
    ctx.charge(1, u64::try_from(copy_work).map_err(|_| layout())?)?;
    ctx.memory()
        .reserve(allocation, MemoryClass::Ordinary)
        .map_err(|_| invalid("formal RPC signing request admission"))
}

/// Admit all six source-backed String clones in the signed response before
/// copying world/head/checkpoint into the actual ResponseBody. The hash/digest
/// second walk is billed separately; this is the source allocation phase.
/// Do not infer acceptance or GEN authority from a paid response envelope.
pub(super) fn prepay_response_header_copies(
    fields: [&str; 6],
    ctx: &mut FormalBoundedContextV1<'_>,
) -> Result<MemoryReservation, FormalError> {
    let total = fields
        .iter()
        .try_fold(0usize, |sum, field| sum.checked_add(field.len()))
        .ok_or_else(|| invalid("formal RPC response header layout"))?;
    let allocation = total
        .checked_add(6 * std::mem::size_of::<String>())
        .ok_or_else(|| invalid("formal RPC response header layout"))?;
    ctx.consume_steps(0)?;
    ctx.charge(
        1,
        u64::try_from(total).map_err(|_| invalid("formal RPC response header layout"))?,
    )?;
    ctx.memory()
        .reserve(allocation, MemoryClass::Ordinary)
        .map_err(|_| invalid("formal RPC response header admission"))
}

struct ArchiveObjectRetention {
    _original: super::FormalArchiveReadOwnerV1,
    _copy_fee: MemoryReservation,
}

/// The guarded ArchiveObject command must consume the real physical original,
/// not an unmetered raw Store fallback. Retain both real owner and exact wire
/// copy charge until the signed response has been consumed.
fn paid_archive_object(
    store: &Store,
    id: &str,
    budget: &mut RpcReadBudget<'_>,
) -> Result<(Option<Vec<u8>>, Option<ArchiveObjectRetention>), FormalError> {
    let Some(original) =
        budget.archive_original(store, id, FORMAL_ARCHIVE_OBJECT_LIMIT as usize)?
    else {
        return Ok((None, None));
    };
    let mut ctx = budget.context();
    ctx.consume_steps(0)?;
    if !original.uses_budget(ctx.memory()) {
        return Err(invalid("formal RPC archive object source pool"));
    }
    let bytes = original.as_slice();
    let allocation = bytes
        .len()
        .checked_add(std::mem::size_of::<Vec<u8>>())
        .ok_or_else(|| invalid("formal RPC archive object copy layout"))?;
    ctx.charge(1, std::mem::size_of::<Vec<u8>>() as u64)?;
    let fee = ctx
        .memory()
        .reserve(allocation, MemoryClass::Ordinary)
        .map_err(|_| invalid("formal RPC archive object copy admission"))?;
    let mut copy = Vec::with_capacity(bytes.len());
    if copy.capacity() != bytes.len() {
        return Err(invalid("formal RPC archive object copy capacity"));
    }
    for chunk in bytes.chunks(8192) {
        ctx.charge(1, chunk.len() as u64)?;
        copy.extend_from_slice(chunk);
    }
    ctx.consume_steps(0)?;
    Ok((
        Some(copy),
        Some(ArchiveObjectRetention {
            _original: original,
            _copy_fee: fee,
        }),
    ))
}

// Preserve the original response-copy checksum predicate, but charge the
// independent second traversal before hashing each chunk. Budget exhaustion
// is not evidence of a corrupt object and must not poison the endpoint.
fn archive_object_checksum_matches(
    bytes: &[u8],
    id: &str,
    budget: Option<&mut RpcReadBudget<'_>>,
) -> Result<bool, FormalError> {
    if bytes.len() > FORMAL_ARCHIVE_OBJECT_LIMIT as usize {
        return Ok(false);
    }
    let Some(budget) = budget else {
        return Ok(blake3::hash(bytes).to_hex().as_str() == id);
    };
    let mut ctx = budget.context();
    ctx.consume_steps(1)?;
    let mut digest = blake3::Hasher::new();
    for chunk in bytes.chunks(8192) {
        ctx.charge(1, chunk.len() as u64)?;
        digest.update(chunk);
    }
    ctx.consume_steps(0)?;
    Ok(digest.finalize().to_hex().as_str() == id)
}

struct CheckpointRetention {
    _original: ReservedValue<Vec<u8>>,
    _copy_fee: MemoryReservation,
}
fn paid_checkpoint_copy(
    store: &Store,
    ctx: &mut FormalBoundedContextV1<'_>,
) -> Result<(Vec<u8>, CheckpointRetention), FormalError> {
    let original = store.checkpoint_bytes_bounded(ctx)?;
    let allocation = original
        .len()
        .checked_add(std::mem::size_of::<Vec<u8>>())
        .ok_or_else(|| invalid("formal RPC checkpoint copy layout"))?;
    ctx.consume_steps(1)?;
    let copy_fee = ctx
        .memory()
        .reserve(allocation, MemoryClass::Ordinary)
        .map_err(|_| invalid("formal RPC checkpoint copy admission"))?;
    let mut bytes = Vec::with_capacity(original.len());
    if bytes.capacity() > original.len() {
        return Err(invalid("formal RPC checkpoint copy capacity"));
    }
    for chunk in original.chunks(8192) {
        ctx.charge(1, chunk.len() as u64)?;
        bytes.extend_from_slice(chunk);
    }
    Ok((
        bytes,
        CheckpointRetention {
            _original: original,
            _copy_fee: copy_fee,
        },
    ))
}

pub(crate) fn verify_formal_rpc_checkpoint(
    response: &ResponseBody,
    authority: &VerifiedAuthorityV1,
    role: EndpointRole,
) -> Result<bool, FormalError> {
    verify_formal_rpc_checkpoint_with_context(response, authority, role, None)
}

// The authenticated signed HOT remains borrowed from the paid decoder while
// the original RPC checkpoint binding is computed. Charge the *second* hash
// traversal and exact commitment/head clone before calling the unchanged
// binding predicate. The fee is held until the equality check returns.
fn paid_checkpoint_binding(
    body: &store::HotBody,
    bytes: &[u8],
    ctx: &mut FormalBoundedContextV1<'_>,
) -> Result<(fencing::EndpointCheckpointBindingV1, MemoryReservation), FormalError> {
    let head = body.decision_head.as_ref().unwrap_or(&body.head);
    let copied = std::mem::size_of::<fencing::EndpointCheckpointBindingV1>()
        .checked_add(64)
        .and_then(|n| n.checked_add(head.record_id.len()))
        .ok_or_else(|| invalid("formal RPC checkpoint binding layout"))?;
    let debit = u64::try_from(bytes.len())
        .ok()
        .and_then(|n| n.checked_add(copied as u64))
        .ok_or_else(|| invalid("formal RPC checkpoint binding layout"))?;
    ctx.charge(2, debit)?;
    let fee = ctx
        .memory()
        .reserve(copied, MemoryClass::Ordinary)
        .map_err(|_| invalid("formal RPC checkpoint binding admission"))?;
    Ok((Store::binding(body, bytes), fee))
}

pub(crate) fn verify_formal_rpc_checkpoint_with_context(
    response: &ResponseBody,
    authority: &VerifiedAuthorityV1,
    role: EndpointRole,
    mut paid: Option<&mut FormalBoundedContextV1<'_>>,
) -> Result<bool, FormalError> {
    let instance = match role {
        EndpointRole::Primary => &authority.definition().primary.instance,
        EndpointRole::Replica => &authority.definition().replica.instance,
    };
    if response.minimum.position == 0
        && response.minimum != authority.definition().world.genesis_head()?
    {
        return Err(invalid("formal RPC pinned genesis bridge"));
    }
    let legacy;
    let paid_hot;
    let body = match paid.as_deref_mut() {
        Some(ctx) => {
            paid_hot = Store::verify_remote_minimum_with_context(
                &response.checkpoint_bytes,
                &instance.endpoint_public_key,
                &response.minimum,
                &response.ancestry,
                ctx,
            )?;
            paid_hot.body()
        }
        None => {
            legacy = Store::verify_remote_minimum(
                &response.checkpoint_bytes,
                &instance.endpoint_public_key,
                &response.minimum,
                &response.ancestry,
            )?;
            &legacy
        }
    };
    let (binding, _binding_fee) = match paid.as_deref_mut() {
        Some(ctx) => {
            let (binding, fee) = paid_checkpoint_binding(body, &response.checkpoint_bytes, ctx)?;
            (binding, Some(fee))
        }
        None => (Store::binding(body, &response.checkpoint_bytes), None),
    };
    let mismatch = || invalid("formal RPC signed checkpoint/authority/ancestry bridge");
    if binding != response.checkpoint || body.head != response.head {
        return Err(mismatch());
    }
    let identities_match = match paid {
        Some(ctx) => matches_paid_pinned_identity(
            &body.authority_id,
            &body.instance_digest,
            authority.definition(),
            instance,
            ctx,
        )?,
        None => {
            body.authority_id == authority.authority_id()?
                && body.instance_digest == instance.digest().map_err(fencing_error)?
        }
    };
    if !identities_match
        || body.activation_ref != authority.activation_ref()
        || body.epoch != authority.definition().epoch
    {
        return Err(mismatch());
    }
    // This is the authenticated native request slot, not the provider
    // checkpoint publication intent and not proof of new-write eligibility.
    Ok(body.pending.is_some())
}
impl FileFormalEndpoint {
    /// Serve the inexpensive immutable RPC reads under one authenticated
    /// monotonic guard. The guard spans minimum verification, object loading,
    /// and response signing so a read cannot cross an endpoint floor change.
    pub(crate) fn sign_formal_rpc_read_response(
        &mut self,
        request_digest: String,
        challenge: String,
        minimum: FormalHeadRefV1,
        command: &Command,
        mut budget: Option<RpcReadBudget<'_>>,
    ) -> Result<RpcResponseOwner, FormalError> {
        let mut guard = self.guard()?;
        let ancestry = self.minimum_witness_under_guard(&minimum, budget.as_mut())?;
        let mut archive_retention = None;
        let mut archive_chunk_retention = None;
        let mut business_path_retention = None;
        let result = match command {
            Command::Head => Ok(Value::Complete),
            Command::ArchiveChunk { id, offset, limit } => match budget.as_mut() {
                Some(budget) => {
                    match paid_archive_chunk(&self.store, id, *offset, *limit, budget) {
                        Ok((chunk, retention)) => {
                            archive_chunk_retention = retention;
                            Ok(Value::ArchiveChunk(chunk))
                        }
                        Err(error) => Err(error),
                    }
                }
                None => self
                    .store
                    .object_range(id, *offset, *limit)
                    .map(Value::ArchiveChunk),
            },
            Command::ArchiveObject(id) => {
                let read = match budget.as_mut() {
                    Some(budget) => paid_archive_object(&self.store, id, budget),
                    None => self.store.raw_object(id).map(|bytes| (bytes, None)),
                };
                match read {
                    Ok((bytes, retention)) => {
                        let checked = match bytes.as_ref() {
                            Some(bytes) => {
                                archive_object_checksum_matches(bytes, id, budget.as_mut())
                            }
                            None => Ok(true),
                        };
                        match checked {
                            Ok(true) => {
                                archive_retention = retention;
                                Ok(Value::ArchiveObject(bytes))
                            }
                            Ok(false) => {
                                self.poisoned = true;
                                Err(invalid("formal archived object checksum"))
                            }
                            Err(error) => Err(error),
                        }
                    }
                    Err(error) => Err(error),
                }
            }
            Command::BusinessIndexPath { root, key_digest } => match budget.as_mut() {
                Some(budget) => {
                    match paid_business_index_path(&self.store, root, key_digest, budget) {
                        Ok((path, retained)) => {
                            business_path_retention = Some(retained);
                            Ok(Value::BusinessIndexPath(Box::new(path)))
                        }
                        Err(error) => Err(error),
                    }
                }
                None => root
                    .path_nodes(key_digest, &self.store)
                    .map(|path| Value::BusinessIndexPath(Box::new(path)))
                    .map_err(invalid),
            },
            _ => Err(invalid("formal RPC guarded read command")),
        };
        if self.poisoned {
            return Err(FormalError::Io(
                "formal endpoint outcome unknown; reopen required".into(),
            ));
        }
        let mut response = self.sign_formal_rpc_response_with_guard(
            (request_digest, challenge, minimum),
            result,
            ancestry,
            guard.as_mut(),
            budget,
        )?;
        response._archive_object = archive_retention;
        response._archive_chunk = archive_chunk_retention;
        response._business_path = business_path_retention;
        Ok(response)
    }

    pub(crate) fn sign_formal_rpc_response(
        &mut self,
        request_digest: String,
        challenge: String,
        minimum: FormalHeadRefV1,
        result: Result<Value, FormalError>,
        mut budget: Option<RpcReadBudget<'_>>,
    ) -> Result<RpcResponseOwner, FormalError> {
        let mut guard = self.guard()?;
        // The original second walk has no additional poison wrapper.
        let ancestry = MinimumSource::load(&self.store, &minimum, budget.as_mut())?;
        self.sign_formal_rpc_response_with_guard(
            (request_digest, challenge, minimum),
            result,
            ancestry,
            guard.as_mut(),
            budget,
        )
    }

    fn sign_formal_rpc_response_with_guard(
        &mut self,
        request_binding: (String, String, FormalHeadRefV1),
        result: Result<Value, FormalError>,
        ancestry: MinimumSource,
        guard: &mut dyn fencing::MonotonicEndpointGuard,
        mut budget: Option<RpcReadBudget<'_>>,
    ) -> Result<RpcResponseOwner, FormalError> {
        let (request_digest, challenge, minimum) = request_binding;
        // Copy after the original walk/command, outside the guarded poison wrapper.
        let paid = ancestry.into_wire(budget.as_mut())?;
        // Declare the fees first: every early return drops wire DATA before them.
        let ancestry_retention = paid.retention;
        let ancestry = paid.wire;
        let mut context = budget.as_mut().map(RpcReadBudget::context);
        let mut checkpoint_retention = None;
        let mut identity_fees = None;
        // Source-backed deep clones are real allocations, separate from the
        // subsequent response digest/serialization. Charge the same original
        // caller before the first world clone, and retain the fee until Drop.
        let header_copy_fee = match context.as_mut() {
            Some(ctx) => {
                let world = &self.authority.definition().world;
                let head = &self.store.body.head;
                let checkpoint = &self.store.checkpoint;
                Some(prepay_response_header_copies(
                    [
                        &world.world_id,
                        &world.chain_id,
                        &world.genesis_digest,
                        &head.record_id,
                        &checkpoint.commitment,
                        &checkpoint.head.decision_hash,
                    ],
                    ctx,
                )?)
            }
            None => None,
        };
        let world = self.authority.definition().world.clone();
        let (authority_id, instance_digest, checkpoint_bytes) = match context.as_mut() {
            Some(ctx) => {
                // Admit the real HOT original and wire copy first, then the
                // pinned response identity using the existing paid validators.
                let (checkpoint_bytes, retention) = paid_checkpoint_copy(&self.store, ctx)?;
                checkpoint_retention = Some(retention);
                let (authority_id, authority_fee) =
                    paid_authority_digest(self.authority.definition(), ctx)?;
                let (instance_digest, instance_fee) = paid_instance_digest(self.instance(), ctx)?;
                identity_fees = Some([authority_fee, instance_fee]);
                (authority_id, instance_digest, checkpoint_bytes)
            }
            None => (
                self.authority.authority_id()?,
                self.instance().digest().map_err(fencing_error)?,
                self.store.checkpoint_bytes()?,
            ),
        };
        let body = ResponseBody {
            schema_version: 1,
            request_digest,
            challenge,
            world,
            authority_id,
            instance_digest,
            minimum,
            head: self.store.body.head.clone(),
            checkpoint: self.store.checkpoint.clone(),
            checkpoint_bytes,
            ancestry,
            provider: guard.evidence().map_err(fencing_error)?,
            result,
        };
        let legacy_digest;
        let paid_digest;
        let response_digest = match context.as_mut() {
            Some(ctx) => {
                paid_digest = paid_response_digest(&body, ctx)?;
                &*paid_digest
            }
            None => {
                legacy_digest = hash(RESPONSE_DIGEST_DOMAIN, &body)?;
                &legacy_digest
            }
        };
        // The digest owner spans the original preimage/signing operations.
        // Response DTO/source reads and signer workspace are separate phases.
        let (signature, protected_signature, signature_copy_fee) = if self.key.is_some() {
            (
                self.sign_at_checkpoint(
                    guard,
                    fencing::ProtectedEndpointSignaturePurposeV1::RpcResponse,
                    bytes(RESPONSE_DOMAIN, response_digest)?,
                )?,
                None,
                None,
            )
        } else {
            // Both the request and the copy sent to the original provider
            // must be admitted before allocating the signing preimage.
            let signing_request_fee = match context.as_mut() {
                Some(ctx) => Some(prepay_protected_rpc_request(
                    &body.instance_digest,
                    guard.checkpoint(),
                    response_digest,
                    ctx,
                )?),
                None => None,
            };
            let instance_digest = if signing_request_fee.is_some() {
                // Same immutable instance already validated for this envelope.
                body.instance_digest.clone()
            } else {
                self.instance().digest().map_err(fencing_error)?
            };
            let request = fencing::ProtectedEndpointSigningRequestV1 {
                schema_version: 1,
                instance_digest,
                checkpoint: guard.checkpoint().clone(),
                challenge: fencing::fresh_challenge().map_err(fencing_error)?,
                purpose: fencing::ProtectedEndpointSignaturePurposeV1::RpcResponse,
                preimage: bytes(RESPONSE_DOMAIN, response_digest)?,
            };
            let mut signature_owner = None;
            let signed = match context.as_mut() {
                Some(ctx) => {
                    let (signed, fee) = sign_with_paid_oracle(guard, request.clone(), ctx)?;
                    signature_owner = Some(fee);
                    signed
                }
                None => guard
                    .sign_endpoint(request.clone())
                    .map_err(fencing_error)?,
            };
            let (signature, fee) = match context.as_mut() {
                Some(ctx) => {
                    let verified = verify_paid_server_custody(
                        &signed,
                        &request,
                        self.instance(),
                        &self.authority,
                        ctx,
                    )?;
                    let (copy, mut fee) = paid_signature_copy(verified, ctx)?;
                    if let Some(retained) = signature_owner.as_mut() {
                        fee.merge(retained).map_err(invalid)?;
                    }
                    (copy, Some(fee))
                }
                None => (
                    fencing::verify_protected_endpoint_signature(
                        &signed,
                        &request,
                        self.instance(),
                        &self.signing_policy(),
                    )
                    .map_err(fencing_error)?,
                    None,
                ),
            };
            (signature, Some(signed), fee)
        };
        Ok(RpcResponseOwner {
            response: Response {
                body,
                signature,
                protected_signature,
            },
            _archive_object: None,
            _archive_chunk: None,
            _business_path: None,
            _checkpoint: checkpoint_retention,
            _ancestry: ancestry_retention,
            _signature_copy_fee: signature_copy_fee,
            _identity_fees: identity_fees,
            _header_copy_fee: header_copy_fee,
        })
    }

    fn minimum_witness_under_guard(
        &mut self,
        minimum: &FormalHeadRefV1,
        budget: Option<&mut RpcReadBudget<'_>>,
    ) -> Result<MinimumSource, FormalError> {
        if minimum.position == 0 && minimum != &self.authority.definition().world.genesis_head()? {
            return Err(FormalError::Rollback(
                "formal pinned genesis minimum fork".into(),
            ));
        }
        let result = MinimumSource::load(&self.store, minimum, budget);
        if matches!(&result, Err(FormalError::Invalid(_) | FormalError::Io(_))) {
            self.poisoned = true;
        }
        result
    }
}

#[cfg(test)]
#[path = "endpoint_rpc_response_digest_tests.rs"]
mod response_digest_tests;
