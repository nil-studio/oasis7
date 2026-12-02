use super::super::coordinator::FormalDurabilityEndpoint;
use super::*;
use oasis7_proto::memory_budget::MemoryReservation;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
#[path = "client_attestation.rs"]
pub(super) mod attestation;
pub(in crate::controlled_authority::formal) use attestation::verify_paid_server_custody;
#[path = "client_observation.rs"]
mod observation;
pub use observation::VerifiedEndpointObservationV1;
#[path = "client_paid_query.rs"]
mod paid_query;
pub use paid_query::PaidRemoteFormalQueryV1;
#[path = "client_native.rs"]
mod native;
#[path = "client_native_context.rs"]
mod native_context;
#[path = "client_native_history.rs"]
mod native_history;
pub(crate) use native_context::VerifiedNativeRpcContextV1;
// The original verifier consumes the same paid domain frame as Request auth.
// Keep the canonical digest owner live in the caller through this phase.
fn verify_paid_response_signature(
    digest: &str,
    signature: &str,
    key: &str,
    ctx: &mut FormalBoundedContextV1<'_>,
) -> Result<(), FormalError> {
    request_auth::verify_paid_signature(
        RESPONSE_DOMAIN,
        &digest,
        signature,
        key,
        ctx,
        "formal RPC response signature admission",
    )
}

// Keep a single freshness predicate for both authenticated callers. Paid Query
// comparisons consume the original Common before scanning dynamic input.
fn verify_response_identity(
    body: &ResponseBody,
    request: &RequestBody,
    digest: &str,
    minimum: &FormalHeadRefV1,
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

    fn same_world(
        left: &FormalWorldIdentityV1,
        right: &FormalWorldIdentityV1,
        paid: &mut Option<&mut FormalBoundedContextV1<'_>>,
    ) -> Result<bool, FormalError> {
        // Exhaustive field patterns keep this bridge tied to the wire type.
        let FormalWorldIdentityV1 {
            world_id,
            chain_id,
            genesis_digest,
        } = left;
        Ok(same(world_id, &right.world_id, paid)?
            && same(chain_id, &right.chain_id, paid)?
            && same(genesis_digest, &right.genesis_digest, paid)?)
    }

    fn same_head(
        left: &FormalHeadRefV1,
        right: &FormalHeadRefV1,
        paid: &mut Option<&mut FormalBoundedContextV1<'_>>,
    ) -> Result<bool, FormalError> {
        let FormalHeadRefV1 {
            position,
            record_id,
        } = left;
        charge(paid, 0)?;
        Ok(*position == right.position && same(record_id, &right.record_id, paid)?)
    }

    charge(&mut paid, 0)?;
    if body.schema_version != 1
        || !same(&body.request_digest, digest, &mut paid)?
        || !same(&body.challenge, &request.challenge, &mut paid)?
        || !same_world(&body.world, &request.world, &mut paid)?
        || !same(&body.authority_id, &request.authority_id, &mut paid)?
        || !same(&body.instance_digest, &request.instance_digest, &mut paid)?
        || !same_head(&body.minimum, &request.minimum, &mut paid)?
        || {
            charge(&mut paid, 0)?;
            body.head.position < minimum.position
        }
        || (body.head.position == minimum.position
            && !same(&body.head.record_id, &minimum.record_id, &mut paid)?)
    {
        return Err(FormalError::Rollback(
            "formal RPC freshness/authority/canonical minimum".into(),
        ));
    }
    charge(&mut paid, body.head.record_id.len())?;
    hash_hex(&body.head.record_id)
}

// The final provider/head predicate is shared with the legacy caller.
fn verify_provider_head(
    head: &FormalHeadRefV1,
    checkpoint: &fencing::EndpointCheckpointBindingV1,
    mut paid: Option<&mut FormalBoundedContextV1<'_>>,
) -> Result<(), FormalError> {
    if let Some(ctx) = paid.as_deref_mut() {
        ctx.consume_steps(1)?;
    }
    let anchor = &checkpoint.head;
    if anchor.position < head.position
        || anchor.position > head.position.saturating_add(1)
        || (!anchor.qualified && Some(anchor.position) != head.position.checked_add(1))
        || (anchor.qualified
            && (anchor.position != head.position || {
                if let Some(ctx) = paid {
                    ctx.charge(
                        1,
                        anchor.decision_hash.len().max(head.record_id.len()) as u64,
                    )?;
                }
                anchor.decision_hash != head.record_id
            }))
    {
        return Err(invalid("formal RPC provider/head checkpoint mismatch"));
    }
    Ok(())
}

fn clone_paid_minimum(
    head: &FormalHeadRefV1,
    fee: &MemoryReservation,
) -> Result<FormalHeadRefV1, FormalError> {
    let bytes = std::mem::size_of::<FormalHeadRefV1>()
        .checked_add(head.record_id.len())
        .ok_or_else(|| invalid("formal paid Query minimum owner layout"))?;
    if fee.bytes() != bytes {
        return Err(invalid("formal paid Query minimum owner layout"));
    }
    let mut record_id = String::with_capacity(head.record_id.len());
    if record_id.capacity() != head.record_id.len() {
        return Err(invalid("formal paid Query minimum owner capacity"));
    }
    record_id.push_str(&head.record_id);
    Ok(FormalHeadRefV1 {
        position: head.position,
        record_id,
    })
}

pub struct RemoteFormalEndpoint {
    address: SocketAddr,
    timeout: Duration,
    operation_deadline: Option<Instant>,
    authority: VerifiedAuthorityV1,
    role: EndpointRole,
    key: SigningKey,
    minimum: FormalHeadRefV1,
    last_checkpoint: Option<fencing::EndpointCheckpointBindingV1>,
    last_native_context: Option<VerifiedNativeRpcContextV1>,
    // Only the original caller-paid Query path retains an authenticated
    // minimum across calls. This fee follows the minimum for its lifetime.
    _paid_minimum_fee: Option<oasis7_proto::memory_budget::MemoryReservation>,
    archive_read_grant: Option<SignedArchiveReadGrantV1>,
    #[cfg(test)]
    last_native_restore_source_reads: usize,
}
impl RemoteFormalEndpoint {
    pub fn new(
        address: SocketAddr,
        timeout: Duration,
        authority: VerifiedAuthorityV1,
        role: EndpointRole,
        key: SigningKey,
        minimum: FormalHeadRefV1,
    ) -> Result<Self, FormalError> {
        Self::new_inner(address, timeout, authority, role, key, minimum, None)
    }
    pub fn new_archive_reader(
        address: SocketAddr,
        timeout: Duration,
        authority: VerifiedAuthorityV1,
        role: EndpointRole,
        key: SigningKey,
        grant: SignedArchiveReadGrantV1,
        target_instance_digest: &str,
    ) -> Result<Self, FormalError> {
        grant.verify(&authority, role)?;
        if grant.body.target_instance_digest != target_instance_digest {
            return Err(invalid("sealed archive grant target instance"));
        }
        let minimum = grant.body.sealed_cut.clone();
        Self::new_inner(address, timeout, authority, role, key, minimum, Some(grant))
    }
    fn new_inner(
        address: SocketAddr,
        timeout: Duration,
        authority: VerifiedAuthorityV1,
        role: EndpointRole,
        key: SigningKey,
        minimum: FormalHeadRefV1,
        archive_read_grant: Option<SignedArchiveReadGrantV1>,
    ) -> Result<Self, FormalError> {
        wire::address(address)?;
        if timeout.is_zero() || timeout > Duration::from_secs(60) {
            return Err(invalid("formal RPC timeout in (0,60s]"));
        }
        authority.definition().verify_policy(authority.policy())?;
        hash_hex(&minimum.record_id)?;
        let expected_key = archive_read_grant
            .as_ref()
            .map_or(authority.definition().writer_public_key.as_str(), |grant| {
                grant.body.reader_public_key.as_str()
            });
        if expected_key != hex::encode(key.verifying_key().to_bytes()) {
            return Err(invalid(
                "formal RPC writer key does not match verified active authority",
            ));
        }
        if minimum.position == 0 && minimum != authority.definition().world.genesis_head()? {
            return Err(invalid("formal RPC pinned genesis minimum"));
        }
        Ok(Self {
            address,
            timeout,
            operation_deadline: None,
            authority,
            role,
            key,
            minimum,
            last_checkpoint: None,
            last_native_context: None,
            _paid_minimum_fee: None,
            archive_read_grant,
            #[cfg(test)]
            last_native_restore_source_reads: 0,
        })
    }
    /// Bound a multi-RPC operation by one absolute deadline. The configured
    /// RPC window is still the maximum; an external caller cannot extend it.
    pub fn set_operation_deadline(&mut self, deadline: Instant) {
        let configured = Instant::now() + self.timeout;
        self.operation_deadline = Some(deadline.min(configured));
    }
    fn remaining_timeout(&self, deadline: Instant) -> Result<Duration, FormalError> {
        deadline
            .checked_duration_since(Instant::now())
            .filter(|time| !time.is_zero())
            .map(|time| time.min(self.timeout))
            .ok_or_else(|| FormalError::Io("formal RPC operation deadline expired".into()))
    }
    fn instance(&self) -> &fencing::EndpointInstanceBindingV1 {
        match self.role {
            EndpointRole::Primary => &self.authority.definition().primary.instance,
            EndpointRole::Replica => &self.authority.definition().replica.instance,
        }
    }
    fn call(&mut self, command: Command) -> Result<(Value, FormalHeadRefV1), FormalError> {
        let (body, _) = self.call_verified(command)?;
        Ok((body.result?, body.head))
    }

    // Both callers construct the exact same signed request identity.
    fn signed_request_body(
        &self,
        command: Command,
        paid: Option<&mut FormalBoundedContextV1<'_>>,
    ) -> Result<(RequestBody, Option<[MemoryReservation; 2]>), FormalError> {
        let world = self.authority.definition().world.clone();
        let (authority_id, instance_digest, fees) = match paid {
            Some(ctx) => {
                let (authority, instance, fees) = paid_query::paid_request_identities(
                    self.authority.definition(),
                    self.instance(),
                    ctx,
                )?;
                (authority, instance, Some(fees))
            }
            None => (
                self.authority.authority_id()?,
                self.instance()
                    .digest()
                    .map_err(super::super::endpoint::fencing_error)?,
                None,
            ),
        };
        Ok((
            RequestBody {
                schema_version: 1,
                world,
                authority_id,
                instance_digest,
                challenge: fencing::fresh_challenge().map_err(wire::io)?,
                minimum: self.minimum.clone(),
                command,
                archive_read_grant: self.archive_read_grant.clone(),
            },
            fees,
        ))
    }

    fn signed_request(&self, command: Command) -> Result<(Request, String), FormalError> {
        let (body, _fees) = self.signed_request_body(command, None)?;
        let digest = hash(request_auth::DIGEST_DOMAIN, &body)?;
        let request = Request {
            signature: hex::encode(self.key.sign(&bytes(REQUEST_DOMAIN, &body)?).to_bytes()),
            body,
        };
        Ok((request, digest))
    }

    fn call_verified(&mut self, command: Command) -> Result<(ResponseBody, bool), FormalError> {
        let (request, digest) = self.signed_request(command)?;
        let deadline = self
            .operation_deadline
            .unwrap_or_else(|| Instant::now() + self.timeout);
        let mut stream =
            wire::connect_and_write_before_deadline(&self.address, &request, deadline)?;
        let response: Response = wire::read_before_deadline(&mut stream, deadline)?;
        let pending =
            self.verify_authenticated_response(&response, &request, &digest, deadline, None)?;
        Ok((response.body, pending))
    }

    // Shared real signature, protected attestation, checkpoint and minimum
    // verification for ordinary calls and caller-paid Query data.
    fn verify_authenticated_response(
        &mut self,
        response: &Response,
        request: &Request,
        digest: &str,
        deadline: Instant,
        paid: Option<(MemoryReservation, &mut FormalBoundedContextV1<'_>)>,
    ) -> Result<bool, FormalError> {
        let paid_digest;
        let legacy_digest;
        let (paid_minimum_fee, response_digest, mut paid_context) = match paid {
            Some((fee, ctx)) => {
                paid_digest = paid_response_digest(&response.body, ctx)?;
                verify_paid_response_signature(
                    paid_digest.as_str(),
                    &response.signature,
                    &self.instance().endpoint_public_key,
                    ctx,
                )?;
                (Some(fee), paid_digest.as_str(), Some(ctx))
            }
            None => {
                legacy_digest = hash(RESPONSE_DIGEST_DOMAIN, &response.body)?;
                verify(
                    RESPONSE_DOMAIN,
                    &legacy_digest,
                    &response.signature,
                    &self.instance().endpoint_public_key,
                )?;
                (None, legacy_digest.as_str(), None)
            }
        };
        // Custody must verify precisely the same immutable response preimage.
        // The caller-paid digest owner remains live across both checks.
        attestation::verify_response_custody(
            response,
            &self.authority,
            self.role,
            response_digest,
            paid_context.as_deref_mut(),
        )?;
        let body = &response.body;
        verify_response_identity(
            body,
            &request.body,
            digest,
            &self.minimum,
            paid_context.as_deref_mut(),
        )?;
        let pending = match paid_context.as_deref_mut() {
            Some(ctx) => super::super::endpoint::verify_formal_rpc_checkpoint_with_context(
                body,
                &self.authority,
                self.role,
                Some(ctx),
            )?,
            None => super::super::endpoint::verify_formal_rpc_checkpoint(
                body,
                &self.authority,
                self.role,
            )?,
        };
        attestation::verify_response_checkpoint(
            body,
            &self.authority,
            self.instance(),
            paid_context.as_deref_mut(),
        )?;
        verify_provider_head(&body.head, &body.checkpoint, paid_context.as_deref_mut())?;
        if let Some(ctx) = paid_context.as_deref_mut() {
            verify_paid_query_result(&request.body.command, &body.result, ctx)?;
        }
        // The old RPC legitimately caches a native restore promotion context.
        // A paid Query is data-only: caching these full response-derived copies
        // would leave uncharged heap after its original paid owner is dropped.
        // It must not create or retain such a privileged native context.
        let native_context = if paid_minimum_fee.is_none() {
            Some(native_context::context_after_authenticated_call(
                body,
                &self.authority,
                self.role,
            )?)
        } else {
            None
        };
        // Both old and replacement minimum fees remain live until installation.
        let paid_minimum = paid_minimum_fee
            .as_ref()
            .map(|fee| clone_paid_minimum(&body.head, fee))
            .transpose()?;
        if let Some(ctx) = paid_context {
            ctx.consume_steps(0)?;
        }
        self.remaining_timeout(deadline)?;
        self.last_native_context = native_context;
        self.last_checkpoint = if paid_minimum_fee.is_none() {
            Some(body.checkpoint.clone())
        } else {
            None
        };
        // A paid Query still advances its anti-rollback minimum. Its caller
        // reserved the real String clone before verification; retain that fee
        // in the endpoint until the next authenticated call or endpoint drop.
        self.minimum = paid_minimum.unwrap_or_else(|| body.head.clone());
        self._paid_minimum_fee = paid_minimum_fee;
        Ok(pending)
    }
    fn complete(&mut self, command: Command) -> Result<(), FormalError> {
        match self.call(command)?.0 {
            Value::Complete => Ok(()),
            _ => Err(invalid("formal RPC response type")),
        }
    }
    pub fn checkpoint(&mut self) -> Result<fencing::EndpointCheckpointBindingV1, FormalError> {
        self.call(Command::Head)?;
        self.last_checkpoint
            .clone()
            .ok_or_else(|| invalid("formal RPC missing checkpoint attestation"))
    }
    pub fn archive_manifest(&mut self) -> Result<SignedFormalArchiveTransferV1, FormalError> {
        match self.call(Command::ArchiveManifest)?.0 {
            Value::ArchiveManifest(m) => Ok(*m),
            _ => Err(invalid("formal RPC response type")),
        }
    }
    pub fn archive_object(&mut self, id: &str) -> Result<Option<Vec<u8>>, FormalError> {
        self.fetch_hash_object(id)
    }
    /// Fetch immutable path bytes only. The caller supplies its independently
    /// qualified descriptor; this RPC does not qualify a root or result.
    pub fn business_index_path(
        &mut self,
        root: &super::super::business_index::BusinessIndexRootV1,
        key_digest: &str,
    ) -> Result<super::super::business_index::BusinessIndexPathV1, FormalError> {
        root.validate().map_err(invalid)?;
        hash_hex(key_digest)?;
        match self
            .call(Command::BusinessIndexPath {
                root: root.clone(),
                key_digest: key_digest.to_owned(),
            })?
            .0
        {
            Value::BusinessIndexPath(path) => {
                path.verify(root, key_digest).map_err(invalid)?;
                Ok(*path)
            }
            _ => Err(invalid("formal RPC response type")),
        }
    }

    pub fn seal_epoch(
        &mut self,
        operation: String,
        next_epoch: u64,
        checkpoint: fencing::EndpointCheckpointBindingV1,
    ) -> Result<fencing::EpochSealReceiptV1, FormalError> {
        match self
            .call(Command::Seal {
                operation,
                next_epoch,
                checkpoint,
            })?
            .0
        {
            Value::Seal(seal) => Ok(*seal),
            _ => Err(invalid("formal RPC response type")),
        }
    }
    pub fn into_archive_source(self) -> Arc<dyn FormalArchiveSourceV1> {
        Arc::new(RemoteArchiveSource(Mutex::new(self)))
    }
    pub fn seal_durable_set(
        &mut self,
        transition: SignedNormalDurableSetTransitionV1,
        checkpoint: fencing::EndpointCheckpointBindingV1,
    ) -> Result<fencing::EpochSealReceiptV1, FormalError> {
        match self
            .call(Command::SealDurableSet {
                transition: Box::new(transition),
                checkpoint,
            })?
            .0
        {
            Value::DurableSetSeal(Some(seal)) => Ok(*seal),
            _ => Err(invalid("formal RPC durable set seal response type")),
        }
    }
    pub fn query_durable_set(
        &mut self,
        transition: SignedNormalDurableSetTransitionV1,
    ) -> Result<Option<fencing::EpochSealReceiptV1>, FormalError> {
        match self.call(Command::QueryDurableSet(Box::new(transition)))?.0 {
            Value::DurableSetSeal(seal) => Ok(seal.map(|seal| *seal)),
            _ => Err(invalid("formal RPC durable set query response type")),
        }
    }
}
struct RemoteArchiveSource(Mutex<RemoteFormalEndpoint>);
impl FormalArchiveSourceV1 for RemoteArchiveSource {
    fn read_range(
        &self,
        id: &str,
        offset: u64,
        limit: u32,
    ) -> Result<Option<FormalArchiveChunkV1>, FormalError> {
        self.0
            .lock()
            .map_err(|_| invalid("formal archive RPC mutex poisoned"))?
            .archive_chunk(id, offset, limit)
    }
    fn read_object(&self, id: &str) -> Result<Option<Vec<u8>>, FormalError> {
        self.0
            .lock()
            .map_err(|_| invalid("formal archive RPC mutex poisoned"))?
            .archive_object(id)
    }
}
impl FormalDurabilityEndpoint for RemoteFormalEndpoint {
    fn stage_native_environment(
        &mut self,
        descriptor: &super::super::native_environment::NativeExecutionEnvironmentV1,
        chunks: &[super::super::NativeEnvironmentChunkBytesV1],
    ) -> Result<(), FormalError> {
        descriptor.validate().map_err(invalid)?;
        if chunks.is_empty()
            || chunks.len() > 8
            || chunks.iter().map(|chunk| chunk.bytes.len()).sum::<usize>() > 8 * 1024 * 1024
        {
            return Err(invalid("native stage batch budget"));
        }
        match self
            .call(Command::StageNativeEnvironment(
                Box::new(descriptor.clone()),
                chunks.to_vec(),
            ))?
            .0
        {
            Value::Complete => Ok(()),
            _ => Err(invalid("native stage response type")),
        }
    }
    fn advance_native_environment_verification(
        &mut self,
        descriptor: &super::super::native_environment::NativeExecutionEnvironmentV1,
    ) -> Result<super::super::NativeEnvironmentVerificationProgressV1, FormalError> {
        let id = descriptor.digest().map_err(invalid)?;
        match self
            .call(Command::VerifyNativeEnvironment(Box::new(
                descriptor.clone(),
            )))?
            .0
        {
            Value::NativeEnvironment(progress) if progress.descriptor_digest == id => Ok(progress),
            _ => Err(invalid("native verification response identity/type")),
        }
    }

    fn release_native_environment_verification(
        &mut self,
        descriptor_digest: &str,
    ) -> Result<(), FormalError> {
        hash_hex(descriptor_digest)?;
        match self
            .call(Command::ReleaseNativeEnvironmentVerification {
                descriptor_digest: descriptor_digest.into(),
            })?
            .0
        {
            Value::Complete => Ok(()),
            _ => Err(invalid("native verification release response type")),
        }
    }

    fn release_published_closure(&mut self, candidate_digest: &str) -> Result<(), FormalError> {
        match self
            .call(Command::ReleasePublishedClosure {
                candidate_digest: candidate_digest.into(),
            })?
            .0
        {
            Value::Complete => Ok(()),
            _ => Err(invalid("formal closure release response type")),
        }
    }
    fn verify_published_closure(
        &mut self,
        request: &str,
        candidate_digest: &str,
    ) -> Result<super::super::coordinator::FormalPublishedClosureReceiptV1, FormalError> {
        match self
            .call(Command::VerifyPublishedClosure {
                request: request.into(),
                candidate_digest: candidate_digest.into(),
            })?
            .0
        {
            Value::PublishedClosure(receipt) if receipt.candidate_digest == candidate_digest => {
                Ok(receipt)
            }
            _ => Err(invalid("formal independent closure response identity/type")),
        }
    }
    fn head(&mut self) -> Result<FormalHeadRefV1, FormalError> {
        let (value, head) = self.call(Command::Head)?;
        if !matches!(value, Value::Complete) {
            return Err(invalid("formal RPC response type"));
        }
        Ok(head)
    }
    fn query(&mut self, request: &str) -> Result<FormalQueryOutcomeV1, FormalError> {
        match self.call(Command::Query(request.into()))?.0 {
            Value::Query(q) => Ok(*q),
            _ => Err(invalid("formal RPC response type")),
        }
    }
    fn freeze(
        &mut self,
        input: SignedFormalFrozenV1,
        material: ClosedRecord,
    ) -> Result<FormalFrozenReceiptV1, FormalError> {
        match self
            .call(Command::Freeze(Box::new(input), Box::new(material)))?
            .0
        {
            Value::Frozen(r) => Ok(*r),
            _ => Err(invalid("formal RPC response type")),
        }
    }
    fn complete_frozen(
        &mut self,
        certificate: FormalFrozenCertificateV1,
    ) -> Result<(), FormalError> {
        self.complete(Command::CompleteFrozen(Box::new(certificate)))
    }
    fn install_recovery_frozen(
        &mut self,
        certificate: FormalFrozenCertificateV1,
        material: ClosedRecord,
    ) -> Result<(), FormalError> {
        self.complete(Command::InstallRecoveryFrozen(
            Box::new(certificate),
            Box::new(material),
        ))
    }
    fn prepare(
        &mut self,
        candidate: FormalCandidateMaterialV1,
    ) -> Result<FormalPrepareReceiptV1, FormalError> {
        match self.call(Command::Prepare(Box::new(candidate)))?.0 {
            Value::Prepare(r) => Ok(*r),
            _ => Err(invalid("formal RPC response type")),
        }
    }
    fn decide(
        &mut self,
        request: &str,
        primary: FormalPrepareReceiptV1,
        replica: FormalPrepareReceiptV1,
    ) -> Result<FormalFinalReceiptV1, FormalError> {
        match self
            .call(Command::Decide(
                request.into(),
                Box::new(primary),
                Box::new(replica),
            ))?
            .0
        {
            Value::Final(r) => Ok(*r),
            _ => Err(invalid("formal RPC response type")),
        }
    }
    fn install_proof(
        &mut self,
        decision: FormalDecisionProofV1,
    ) -> Result<FormalProofCompleteReceiptV1, FormalError> {
        match self.call(Command::InstallProof(Box::new(decision)))?.0 {
            Value::ProofComplete(r) => Ok(*r),
            _ => Err(invalid("formal RPC response type")),
        }
    }
    fn publish_qualified(
        &mut self,
        proof: FormalQualifiedCommitProofV1,
    ) -> Result<FormalHeadRefV1, FormalError> {
        let (value, head) = self.call(Command::PublishQualified(Box::new(proof)))?;
        if !matches!(value, Value::Complete) {
            return Err(invalid("formal RPC response type"));
        }
        Ok(head)
    }
}

#[path = "client_committed_history.rs"]
mod committed_history;

#[cfg(test)]
mod response_signature_tests {
    use super::*;
    use oasis7_formal_protocol::controlled_authority::formal::bounded_context::FormalBoundedWorkV1;
    use oasis7_proto::memory_budget::MemoryBudget;

    #[test]
    fn paid_response_signature_meters_preimage_before_original_verification() {
        let digest = "ab".repeat(32);
        let key = SigningKey::from_bytes(&[7; 32]);
        let public = hex::encode(key.verifying_key().to_bytes());
        let preimage = bytes(RESPONSE_DOMAIN, &digest).unwrap();
        let signature = hex::encode(key.sign(&preimage).to_bytes());
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let work = FormalBoundedWorkV1::new(1000, 1 << 20).unwrap();
        let before = work.remaining_read_bytes();
        verify_paid_response_signature(
            &digest,
            &signature,
            &public,
            &mut FormalBoundedContextV1::new(&memory, &work, &mut || false),
        )
        .unwrap();
        let legacy_bytes = (public.len() + signature.len() + preimage.len()) as u64;
        // The original verifier's scan debit is not the preimage construction
        // debit. The shared encoder and frame copy must both spend work.
        assert!(before - work.remaining_read_bytes() >= legacy_bytes + preimage.len() as u64);
        assert_eq!(memory.used(), 0);

        let low = FormalBoundedWorkV1::new(1000, legacy_bytes).unwrap();
        assert!(matches!(
            verify_paid_response_signature(
                &digest,
                &signature,
                &public,
                &mut FormalBoundedContextV1::new(&memory, &low, &mut || false),
            ),
            Err(FormalError::Invalid(reason)) if reason == "bounded archive read bytes"
        ));
        assert_eq!(memory.used(), 0);
        assert!(!low.is_child_active());

        for (bad_signature, bad_key) in [("BAD", public.as_str()), ("BAD", "BAD")] {
            let original = verify(RESPONSE_DOMAIN, &digest, bad_signature, bad_key).unwrap_err();
            let paid = verify_paid_response_signature(
                &digest,
                bad_signature,
                bad_key,
                &mut FormalBoundedContextV1::new(&memory, &work, &mut || false),
            )
            .unwrap_err();
            assert_eq!(paid, original);
            assert_eq!(memory.used(), 0);
        }
    }

    #[test]
    fn paid_response_signature_preserves_original_verdict_and_budget() {
        let digest = "ab".repeat(32);
        let key = SigningKey::from_bytes(&[7; 32]);
        let public = hex::encode(key.verifying_key().to_bytes());
        let signature = hex::encode(
            key.sign(&bytes(RESPONSE_DOMAIN, &digest).unwrap())
                .to_bytes(),
        );
        let wrong = hex::encode(key.sign(b"not the response preimage").to_bytes());
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let empty = MemoryBudget::new(0, 0).unwrap();
        let work = FormalBoundedWorkV1::new(1000, 1 << 20).unwrap();
        let mut stop = || false;
        let mut ctx = FormalBoundedContextV1::new(&memory, &work, &mut stop);
        let before = (work.remaining_steps(), work.remaining_read_bytes());
        verify_paid_response_signature(&digest, &signature, &public, &mut ctx).unwrap();
        assert_eq!(memory.used(), 0);
        assert!(work.remaining_steps() < before.0);
        assert!(work.remaining_read_bytes() < before.1);
        let before = (work.remaining_steps(), work.remaining_read_bytes());
        assert!(matches!(
            verify_paid_response_signature(&digest, &wrong, &public, &mut ctx),
            Err(FormalError::Invalid(reason)) if reason == "formal signature verification"
        ));
        assert_eq!(memory.used(), 0);
        assert!(work.remaining_steps() < before.0);
        assert!(work.remaining_read_bytes() < before.1);
        assert!(matches!(
            verify_paid_response_signature(
                &digest,
                &signature,
                &public,
                &mut FormalBoundedContextV1::new(&empty, &work, &mut || false),
            ),
            Err(FormalError::Invalid(reason)) if reason == "formal RPC response signature admission"
        ));
        assert_eq!(empty.used(), 0);
        assert!(matches!(
            verify_paid_response_signature(
                &digest,
                &signature,
                &public,
                &mut FormalBoundedContextV1::new(&memory, &work, &mut || true),
            ),
            Err(FormalError::Invalid(reason)) if reason == "bounded archive read cancelled"
        ));
        assert_eq!(memory.used(), 0);
        ctx.consume_steps(work.remaining_steps()).unwrap();
        assert!(matches!(
            verify_paid_response_signature(&digest, &signature, &public, &mut ctx),
            Err(FormalError::Invalid(reason)) if reason == "bounded archive read steps"
        ));
        assert_eq!(memory.used(), 0);
    }
}

#[cfg(test)]
mod paid_response_identity_tests {
    use super::*;
    use oasis7_formal_protocol::controlled_authority::formal::bounded_context::FormalBoundedWorkV1;
    use oasis7_proto::memory_budget::MemoryBudget;

    #[test]
    fn caller_paid_final_head_keeps_original_predicate_and_exact_minimum_fee() {
        let head = FormalHeadRefV1 {
            position: 2,
            record_id: "ab".repeat(4096),
        };
        let checkpoint = fencing::EndpointCheckpointBindingV1 {
            revision: 2,
            commitment: "cd".repeat(32),
            head: crate::controlled_authority::replicated_protocol::HeadAnchor {
                position: head.position,
                decision_hash: head.record_id.clone(),
                qualified: true,
            },
        };
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let work = FormalBoundedWorkV1::new(1000, 1 << 20).unwrap();
        let mut stop = || false;
        let mut ctx = FormalBoundedContextV1::new(&memory, &work, &mut stop);
        let before = work.remaining_read_bytes();
        verify_provider_head(&head, &checkpoint, Some(&mut ctx)).unwrap();
        assert_eq!(
            before - work.remaining_read_bytes(),
            head.record_id.len() as u64
        );
        for (position, qualified, mismatch) in [
            (1, true, false),
            (3, true, false),
            (3, false, false),
            (4, false, false),
            (2, false, false),
            (2, true, true),
        ] {
            let mut candidate = checkpoint.clone();
            candidate.head.position = position;
            candidate.head.qualified = qualified;
            if mismatch {
                candidate.head.decision_hash.push('x');
            }
            assert_eq!(
                verify_provider_head(&head, &candidate, Some(&mut ctx)),
                verify_provider_head(&head, &candidate, None)
            );
        }
        let low = FormalBoundedWorkV1::new(1000, 128).unwrap();
        let mut ctx = FormalBoundedContextV1::new(&memory, &low, &mut stop);
        assert!(matches!(
            verify_provider_head(&head, &checkpoint, Some(&mut ctx)),
            Err(FormalError::Invalid(reason)) if reason == "bounded archive read bytes"
        ));
        let mut cancel = || true;
        let mut ctx = FormalBoundedContextV1::new(&memory, &work, &mut cancel);
        assert!(matches!(
            verify_provider_head(&head, &checkpoint, Some(&mut ctx)),
            Err(FormalError::Invalid(reason)) if reason == "bounded archive read cancelled"
        ));
        let bytes = std::mem::size_of::<FormalHeadRefV1>() + head.record_id.len();
        let fee = memory.reserve(bytes, MemoryClass::Ordinary).unwrap();
        let copy = clone_paid_minimum(&head, &fee).unwrap();
        assert_eq!(copy, head);
        assert_eq!(copy.record_id.capacity(), head.record_id.len());
        assert_eq!(memory.used(), bytes);
        drop(copy);
        drop(fee);
        assert_eq!(memory.used(), 0);
    }

    #[test]
    fn caller_paid_identity_preserves_freshness_and_original_work() {
        let hash = "ab".repeat(32);
        let world = FormalWorldIdentityV1 {
            world_id: "world".repeat(2048),
            chain_id: "chain".into(),
            genesis_digest: hash.clone(),
        };
        let minimum = FormalHeadRefV1 {
            position: 1,
            record_id: hash.clone(),
        };
        let request = RequestBody {
            schema_version: 1,
            world: world.clone(),
            authority_id: hash.clone(),
            instance_digest: hash.clone(),
            challenge: hash.clone(),
            minimum: minimum.clone(),
            command: Command::Query(hash.clone()),
            archive_read_grant: None,
        };
        let checkpoint = fencing::EndpointCheckpointBindingV1 {
            revision: 1,
            commitment: hash.clone(),
            head: crate::controlled_authority::replicated_protocol::HeadAnchor {
                position: 1,
                decision_hash: hash.clone(),
                qualified: true,
            },
        };
        // This isolates the identity phase; real signed TCP tests exercise the
        // surrounding signature, custody, minimum and provider verifiers.
        let body = ResponseBody {
            schema_version: 1,
            request_digest: hash.clone(),
            challenge: request.challenge.clone(),
            world,
            authority_id: request.authority_id.clone(),
            instance_digest: request.instance_digest.clone(),
            minimum: minimum.clone(),
            head: minimum.clone(),
            checkpoint: checkpoint.clone(),
            checkpoint_bytes: Vec::new(),
            ancestry: Vec::new(),
            provider: fencing::MonotonicProviderEvidenceV1 {
                statement: fencing::MonotonicProviderStatementV1 {
                    schema_version: 1,
                    capability: fencing::ProviderCapabilityV1::ControlledLocalTest,
                    resource_binding: hash.clone(),
                    instance_digest: hash.clone(),
                    checkpoint,
                    epoch_floor: 1,
                    seal_digest: None,
                },
                signature: hash.clone(),
            },
            result: Ok(Value::Query(Box::new(FormalQueryOutcomeV1::NotRecorded))),
        };
        let memory = MemoryBudget::new(0, 0).unwrap();
        let work = FormalBoundedWorkV1::new(10_000, 1 << 20).unwrap();
        let mut stop = || false;
        let mut ctx = FormalBoundedContextV1::new(&memory, &work, &mut stop);
        let before = work.remaining_read_bytes();
        verify_response_identity(&body, &request, &hash, &minimum, Some(&mut ctx)).unwrap();
        assert!(before - work.remaining_read_bytes() >= body.world.world_id.len() as u64);
        for index in 0..11 {
            let mut bad = body.clone();
            match index {
                0 => bad.schema_version = 2,
                1 => bad.request_digest.push('x'),
                2 => bad.challenge.push('x'),
                3 => bad.world.world_id.push('x'),
                4 => bad.world.chain_id.push('x'),
                5 => bad.world.genesis_digest.push('x'),
                6 => bad.authority_id.push('x'),
                7 => bad.instance_digest.push('x'),
                8 => bad.minimum.position += 1,
                9 => bad.head.position -= 1,
                _ => bad.head.record_id.push('x'),
            }
            let expected = verify_response_identity(&bad, &request, &hash, &minimum, None);
            assert!(matches!(expected, Err(FormalError::Rollback(_))));
            assert_eq!(
                verify_response_identity(&bad, &request, &hash, &minimum, Some(&mut ctx)),
                expected
            );
        }
        let mut bad = body.clone();
        bad.head.position += 1;
        bad.head.record_id.push('x');
        let expected = verify_response_identity(&bad, &request, &hash, &minimum, None);
        assert!(matches!(expected, Err(FormalError::Invalid(_))));
        assert_eq!(
            verify_response_identity(&bad, &request, &hash, &minimum, Some(&mut ctx)),
            expected
        );
        let exhausted = FormalBoundedWorkV1::new(1000, 128).unwrap();
        let mut ctx = FormalBoundedContextV1::new(&memory, &exhausted, &mut stop);
        for _ in 0..2 {
            assert!(matches!(
                verify_response_identity(&body, &request, &hash, &minimum, Some(&mut ctx)),
                Err(FormalError::Invalid(reason)) if reason == "bounded archive read bytes"
            ));
            assert_eq!(exhausted.remaining_read_bytes(), 0);
        }
        let mut cancel = || true;
        let mut ctx = FormalBoundedContextV1::new(&memory, &work, &mut cancel);
        assert!(matches!(
            verify_response_identity(&body, &request, &hash, &minimum, Some(&mut ctx)),
            Err(FormalError::Invalid(reason)) if reason == "bounded archive read cancelled"
        ));
        assert_eq!(memory.used(), 0);
    }
}
