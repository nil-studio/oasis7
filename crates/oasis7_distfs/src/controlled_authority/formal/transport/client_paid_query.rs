//! Genuine remote signed-Query DATA owner with caller-owned prepaid inbound
//! frame and closed CBOR decoding. Never an accepted GEN/Root execution permit.
use super::super::paid_source_len;
use super::*;
use oasis7_formal_protocol::controlled_authority::formal::bounded_cbor_data::{
    BoundedCborDataErrorV1, CborDataLayoutV1, PaidCborDataV1,
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation, ReservedValue};
use std::borrow::Borrow;
use std::mem::size_of;

pub struct PaidRemoteFormalQueryV1 {
    response: PaidCborDataV1<Response>,
    _raw: ReservedValue<Vec<u8>>,
}
impl PaidRemoteFormalQueryV1 {
    /// Verified signed data, not qualified execution authority. Remote errors
    /// remain available by reference without losing their original identity.
    pub fn outcome(&self) -> Option<&FormalQueryOutcomeV1> {
        let response: &Response = self.response.borrow();
        match &response.body.result {
            Ok(Value::Query(value)) => Some(value.as_ref()),
            _ => None,
        }
    }
    pub fn remote_error(&self) -> Option<&FormalError> {
        let response: &Response = self.response.borrow();
        response.body.result.as_ref().err()
    }
    pub fn validate_owner(
        &self,
        memory: &MemoryBudget,
        work: &super::super::super::endpoint::FormalArchiveReadWorkV1,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<(), FormalError> {
        let mut common = work.bounded_context(memory, cancelled);
        self.response
            .validate_context(&mut common)
            .map_err(|error| match error {
                BoundedCborDataErrorV1::Common(source) => source,
                other => invalid(other.to_string()),
            })?;
        if !self._raw.uses_budget(memory) {
            return Err(invalid("formal RPC paid response original pool"));
        }
        Ok(())
    }
}
// Reuse the same paid validation and digest path as the server and HOT
// checkpoint verifier; the original caller retains both output reservations.
pub(super) fn paid_request_identities(
    definition: &AuthorityDefinitionV1,
    instance: &fencing::EndpointInstanceBindingV1,
    ctx: &mut FormalBoundedContextV1<'_>,
) -> Result<(String, String, [MemoryReservation; 2]), FormalError> {
    ctx.consume_steps(0)?;
    let (authority, authority_fee) = request_auth::paid_authority_digest(definition, ctx)?;
    ctx.consume_steps(0)?;
    let (instance, instance_fee) = request_auth::paid_instance_digest(instance, ctx)?;
    Ok((authority, instance, [authority_fee, instance_fee]))
}

/// Copy the real original signed Query request only after its precise Work
/// debit and ordinary allocation admission. This fee is held through the
/// physical signed request lifetime, independently of conservative admission.
fn paid_original_query_copy(
    source: &str,
    ctx: &mut FormalBoundedContextV1<'_>,
) -> Result<(String, MemoryReservation), FormalError> {
    let len = source.len();
    let charged = len
        .checked_add(size_of::<String>() + 64)
        .ok_or_else(|| invalid("formal paid Query original copy overflow"))?;
    ctx.charge(
        1,
        u64::try_from(len).map_err(|_| invalid("formal paid Query original copy work"))?,
    )?;
    let fee = ctx
        .memory()
        .reserve(charged, MemoryClass::Ordinary)
        .map_err(|_| invalid("formal paid Query original copy admission"))?;
    let mut owned = String::new();
    owned
        .try_reserve_exact(len)
        .map_err(|_| invalid("formal paid Query original copy allocation"))?;
    if owned.capacity() > charged - size_of::<String>() {
        return Err(invalid("formal paid Query original copy capacity"));
    }
    owned.push_str(source);
    ctx.consume_steps(0)?;
    Ok((owned, fee))
}

// The original source reservation stays live in the caller. The digest and
// signature have distinct fees, retained with the signed request.
struct PaidSignedQueryRequest {
    request: Request,
    digest: String,
    _digest_fee: MemoryReservation,
    _signature_fee: MemoryReservation,
}

fn sign_paid_query_request(
    body: RequestBody,
    key: &SigningKey,
    ctx: &mut FormalBoundedContextV1<'_>,
) -> Result<PaidSignedQueryRequest, FormalError> {
    let (digest, digest_fee) = request_auth::request_digest(&body, ctx)?;
    let frame = request_auth::frame(REQUEST_DOMAIN, &body, ctx)?;
    ctx.charge(1, frame.as_ref().len() as u64)?;
    let signature_fee = ctx
        .memory()
        .reserve(128 + size_of::<String>(), MemoryClass::Ordinary)
        .map_err(|_| invalid("formal paid Query signature admission"))?;
    ctx.charge(1, 128)?;
    let signature = hex::encode(key.sign(frame.as_ref()).to_bytes());
    if signature.capacity() != 128 {
        return Err(invalid("formal paid Query signature capacity"));
    }
    ctx.consume_steps(0)?;
    Ok(PaidSignedQueryRequest {
        request: Request { signature, body },
        digest,
        _digest_fee: digest_fee,
        _signature_fee: signature_fee,
    })
}

impl RemoteFormalEndpoint {
    // Admission for the signed Query DTO before any RequestBody clone, digest
    // CBOR, signing preimage, or TCP connection. Count the immutable source
    // fields by streaming into a non-allocating writer; keep the admitted
    // Ordinary fee until the original response has been authenticated.
    // This is conservative heap/phase admission, not authority or GEN proof.
    fn prepay_signed_query_request(
        &self,
        request: &str,
        memory: &MemoryBudget,
        work: &super::super::super::endpoint::FormalArchiveReadWorkV1,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<MemoryReservation, FormalError> {
        const LIMIT: usize = 64 * 1024 * 1024;
        let mut ctx = work.bounded_context(memory, cancelled);
        ctx.consume_steps(1)?;
        let grant_bytes = match &self.archive_read_grant {
            Some(grant) => paid_source_len(grant, LIMIT, &mut ctx)?,
            None => 0,
        };
        // signed_request also validates and hashes the complete authority
        // definition and selected instance. Their transient encodings do not
        // appear in RequestBody (only the digests do), so admit these source
        // graphs separately from the actual Request frame bound.
        let authority_bytes = paid_source_len(self.authority.definition(), LIMIT, &mut ctx)?;
        let instance_bytes = paid_source_len(self.instance(), LIMIT, &mut ctx)?;
        let sources = [
            paid_source_len(&self.authority.definition().world, LIMIT, &mut ctx)?,
            paid_source_len(&self.minimum, LIMIT, &mut ctx)?,
            grant_bytes,
            request.len(),
            // Wire tags, authority/instance/challenge, digest, signature, and
            // fixed Request/RequestBody/Command allocations.
            size_of::<Request>() + size_of::<RequestBody>() + size_of::<Command>() + 4096,
        ];
        let base = sources
            .into_iter()
            .try_fold(0usize, |sum, n| sum.checked_add(n))
            .ok_or_else(|| invalid("formal paid signed Query size overflow"))?;
        if base > LIMIT {
            return Err(invalid("formal paid signed Query source frame bound"));
        }
        // Includes cloned source graphs, transient hash/signature CBOR and
        // signed preimages, and their possible Vec capacity growth. Distinct
        // outbound TCP encoding has its own independently held fee.
        let signing_source = base
            .checked_add(authority_bytes)
            .and_then(|n| n.checked_add(instance_bytes))
            .ok_or_else(|| invalid("formal paid signed Query size overflow"))?;
        let signing_capacity = signing_source
            .checked_mul(24)
            .ok_or_else(|| invalid("formal paid signed Query capacity overflow"))?;
        let work_bytes = signing_source
            .checked_mul(3)
            .and_then(|n| u64::try_from(n).ok())
            .ok_or_else(|| invalid("formal paid signed Query work overflow"))?;
        ctx.charge(6, work_bytes)?;
        memory
            .reserve(signing_capacity, MemoryClass::Ordinary)
            .map_err(|_| invalid("formal paid signed Query pre-admission"))
    }

    /// Opt-in real remote Query with one caller-provided Ordinary pool,
    /// continuing Work, cancellation, original signed provenance and paid
    /// response ownership through caller inspection. The legacy query trait
    /// remains separately callable and does not inherit this budget guarantee.
    pub fn query_data_bounded(
        &mut self,
        request: &str,
        memory: &MemoryBudget,
        work: &super::super::super::endpoint::FormalArchiveReadWorkV1,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<PaidRemoteFormalQueryV1, FormalError> {
        work.consume_steps(1, cancelled)?;
        let deadline = self
            .operation_deadline
            .unwrap_or_else(|| Instant::now() + self.timeout);
        // The caller's deadline also covers source traversal, signing and
        // both closed CBOR passes, not just physical socket IO. Preserve the
        // original caller cancellation check above and the existing deadline
        // error at entry; during metered work use the same cooperative
        // cancellation path already used by response authentication.
        self.remaining_timeout(deadline)?;
        let mut operation_cancelled = || cancelled() || Instant::now() >= deadline;
        let cancelled = &mut operation_cancelled;
        let _signed_request_owner =
            self.prepay_signed_query_request(request, memory, work, cancelled)?;
        // Declare the identity fees first so the signed Request (and its
        // identity strings) drops before them.
        let (_identity_fees, _original_request_fee, signed) = {
            let mut ctx = work.bounded_context(memory, cancelled);
            let (original, fee) = paid_original_query_copy(request, &mut ctx)?;
            let (body, identity_fees) =
                self.signed_request_body(Command::Query(original), Some(&mut ctx))?;
            (
                identity_fees,
                fee,
                sign_paid_query_request(body, &self.key, &mut ctx)?,
            )
        };
        work.consume_steps(0, cancelled)?;
        let mut stream = wire::connect_and_write_paid_before_deadline(
            &self.address,
            &signed.request,
            deadline,
            memory,
            work,
            cancelled,
        )?;
        // The signed Query carries exactly one boxed FormalRequestStateV1;
        // that complete fixed-size root is included above. Its thousands of
        // CBOR array elements are repeated small headers, String/Vec payload
        // carriers and signed history head references, never thousands of
        // independent complete FormalRequestStateV1 allocations. Applying
        // size_of::<FormalRequestStateV1>() per sequence element multiplies
        // 5,583 elements by the entire state and a 15-phase scratch bound,
        // rejecting a genuine 22,397-byte Qualified signed response.
        // Leave the complete state charge in the root and preserve the
        // shared decoder's extra 4x per-element/serde Content/phase bounds.
        let root = size_of::<ResponseBody>()
            .saturating_add(size_of::<Response>())
            .saturating_add(size_of::<FormalQueryOutcomeV1>())
            .saturating_add(size_of::<FormalRequestStateV1>());
        let layout = CborDataLayoutV1 {
            root,
            sequence_element: size_of::<FormalHeadRefV1>()
                .max(size_of::<String>())
                .max(size_of::<Vec<u8>>()),
            map_pair: size_of::<(String, String)>().max(size_of::<(String, Vec<u8>)>()),
            set_element: size_of::<String>(),
            box_pointee: size_of::<FormalRequestStateV1>(),
            default_heap_per_value: size_of::<String>(),
            symbols_bytes: 0,
            visits: 64,
            missing: None,
        };
        let (response, raw): (PaidCborDataV1<Response>, ReservedValue<Vec<u8>>) =
            wire::read_paid_before_deadline(
                &mut stream,
                deadline,
                memory,
                work,
                layout,
                cancelled,
            )?;
        let verified: &Response = response.borrow();
        // Verification advances the client's anti-rollback minimum even
        // though this is data-only. Charge the persistent minimum head clone
        // to the original caller pool/Work, not only the transient response.
        // The fee moves into RemoteFormalEndpoint and is released when the
        // minimum is replaced by a later authenticated RPC or on drop.
        let minimum_bytes = size_of::<FormalHeadRefV1>()
            .checked_add(verified.body.head.record_id.len())
            .ok_or_else(|| invalid("formal paid Query minimum owner layout"))?;
        work.charge(1, minimum_bytes as u64, cancelled)?;
        let minimum_fee = memory
            .reserve(minimum_bytes, MemoryClass::Ordinary)
            .map_err(|_| invalid("formal paid Query minimum owner admission"))?;
        self.verify_authenticated_response(
            verified,
            &signed.request,
            &signed.digest,
            deadline,
            Some((minimum_fee, &mut work.bounded_context(memory, cancelled))),
        )?;
        Ok(PaidRemoteFormalQueryV1 {
            response,
            _raw: raw,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::controlled_authority::formal::endpoint::FormalArchiveReadWorkV1;

    #[test]
    fn paid_query_stops_before_connection_on_expiry_or_source_cancellation() {
        let (_, authority, _, _) =
            oasis7_formal_protocol::controlled_authority::formal::test_fixtures::initial();
        let minimum = authority.definition().world.genesis_head().unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let mut remote = RemoteFormalEndpoint::new(
            listener.local_addr().unwrap(),
            Duration::from_secs(10),
            authority,
            EndpointRole::Primary,
            SigningKey::from_bytes(&[4; 32]),
            minimum.clone(),
        )
        .unwrap();
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let work = FormalArchiveReadWorkV1::new(100_000, 1 << 24).unwrap();
        let before = work.remaining_read_bytes();
        remote.set_operation_deadline(Instant::now() - Duration::from_millis(1));
        assert!(matches!(
            remote.query_data_bounded("request", &memory, &work, &mut || false),
            Err(FormalError::Io(reason)) if reason == "formal RPC operation deadline expired"
        ));
        assert_eq!(before, work.remaining_read_bytes());
        assert!(matches!(
            remote.query_data_bounded("request", &memory, &work, &mut || true),
            Err(FormalError::Invalid(reason)) if reason == "bounded archive read cancelled"
        ));
        remote.set_operation_deadline(Instant::now() + Duration::from_secs(10));
        assert!(matches!(
            remote.query_data_bounded("request", &memory, &work, &mut || {
                work.remaining_read_bytes() < before
            }),
            Err(FormalError::Invalid(reason)) if reason == "bounded archive read cancelled"
        ));
        assert!(work.remaining_read_bytes() < before);
        assert_eq!(memory.used(), 0);
        assert_eq!(remote.minimum, minimum);
        assert!(matches!(
            listener.accept(),
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock
        ));
    }

    #[test]
    fn paid_request_identities_preserve_validated_original_digests() {
        let (_, authority, _, _) =
            oasis7_formal_protocol::controlled_authority::formal::test_fixtures::initial();
        let definition = authority.definition();
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let work = FormalArchiveReadWorkV1::new(100_000, 1 << 24).unwrap();
        for instance in [&definition.primary.instance, &definition.replica.instance] {
            let before = work.remaining_read_bytes();
            let (id, digest, fees) = paid_request_identities(
                definition,
                instance,
                &mut work.bounded_context(&memory, &mut || false),
            )
            .unwrap();
            assert_eq!(id, definition.authority_id().unwrap());
            assert_eq!(digest, instance.digest().unwrap());
            assert!(work.remaining_read_bytes() < before);
            assert_eq!(memory.used(), fees[0].bytes() + fees[1].bytes());
            drop(id);
            drop(digest);
            drop(fees);
            assert_eq!(memory.used(), 0);
        }

        let instance = &definition.primary.instance;
        // The same real authority validator now charges its scratch before
        // validation, even when the original trusted definition is borrowed.
        let small = MemoryBudget::new(1024, 0).unwrap();
        assert!(matches!(
            paid_request_identities(
                definition,
                instance,
                &mut work.bounded_context(&small, &mut || false),
            ),
            Err(FormalError::Invalid(reason)) if reason == "formal RPC authority validation admission"
        ));
        assert_eq!(small.used(), 0);

        let mut bad = definition.clone();
        bad.schema_version = 0;
        let error = paid_request_identities(
            &bad,
            instance,
            &mut work.bounded_context(&memory, &mut || false),
        )
        .err()
        .unwrap();
        assert_eq!(
            error.to_string(),
            bad.authority_id().unwrap_err().to_string()
        );

        let mut bad_instance = instance.clone();
        bad_instance.schema_version = 0;
        let error = paid_request_identities(
            definition,
            &bad_instance,
            &mut work.bounded_context(&memory, &mut || false),
        )
        .err()
        .unwrap();
        assert_eq!(
            error.to_string(),
            super::super::super::super::endpoint::fencing_error(
                bad_instance.digest().unwrap_err(),
            )
            .to_string()
        );
        let low = FormalArchiveReadWorkV1::new(1000, 128).unwrap();
        assert!(matches!(
            paid_request_identities(
                definition,
                instance,
                &mut low.bounded_context(&memory, &mut || false),
            ),
            Err(FormalError::Invalid(reason)) if reason == "bounded archive read bytes"
        ));
        assert!(matches!(
            paid_request_identities(
                definition,
                instance,
                &mut work.bounded_context(&memory, &mut || true),
            ),
            Err(FormalError::Invalid(reason)) if reason == "bounded archive read cancelled"
        ));
        assert_eq!(memory.used(), 0);
    }

    #[test]
    fn paid_query_signer_preserves_original_request_bytes_and_output_fees() {
        let body = || RequestBody {
            schema_version: 1,
            world: FormalWorldIdentityV1 {
                world_id: "world".into(),
                chain_id: "chain".into(),
                genesis_digest: "ab".repeat(32),
            },
            authority_id: "ab".repeat(32),
            instance_digest: "cd".repeat(32),
            challenge: "ef".repeat(32),
            minimum: FormalHeadRefV1 {
                position: 1,
                record_id: "12".repeat(32),
            },
            command: Command::Query("source".repeat(4096)),
            archive_read_grant: None,
        };
        let key = SigningKey::from_bytes(&[7; 32]);
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let work = FormalArchiveReadWorkV1::new(100_000, 1 << 24).unwrap();
        let before = work.remaining_read_bytes();
        let signed = sign_paid_query_request(
            body(),
            &key,
            &mut work.bounded_context(&memory, &mut || false),
        )
        .unwrap();
        let original = bytes(REQUEST_DOMAIN, &signed.request.body).unwrap();
        assert_eq!(
            signed.request.signature,
            hex::encode(key.sign(&original).to_bytes())
        );
        assert_eq!(
            signed.digest,
            hash(request_auth::DIGEST_DOMAIN, &signed.request.body).unwrap()
        );
        assert_eq!(
            memory.used(),
            signed._digest_fee.bytes() + signed._signature_fee.bytes()
        );
        assert!(before - work.remaining_read_bytes() >= original.len() as u64);
        drop(signed);
        assert_eq!(memory.used(), 0);

        let low = FormalArchiveReadWorkV1::new(1000, 128).unwrap();
        assert!(matches!(
            sign_paid_query_request(
                body(),
                &key,
                &mut low.bounded_context(&memory, &mut || false),
            ),
            Err(FormalError::Invalid(reason)) if reason == "bounded archive read bytes"
        ));
        assert!(matches!(
            sign_paid_query_request(
                body(),
                &key,
                &mut work.bounded_context(&memory, &mut || true),
            ),
            Err(FormalError::Invalid(reason)) if reason == "bounded archive read cancelled"
        ));
        assert_eq!(memory.used(), 0);
    }

    #[test]
    fn original_query_copy_keeps_exact_bytes_and_budget_until_request_drops() {
        let value = "source\u{0000}é".repeat(2048);
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let work = FormalArchiveReadWorkV1::new(100_000, 1 << 24).unwrap();
        let original_bytes = work.remaining_read_bytes();
        let (copied, fee) =
            paid_original_query_copy(&value, &mut work.bounded_context(&memory, &mut || false))
                .unwrap();
        assert_eq!(copied.as_bytes(), value.as_bytes());
        assert_eq!(
            original_bytes - work.remaining_read_bytes(),
            value.len() as u64
        );
        assert_eq!(memory.used(), fee.bytes());
        drop(copied);
        assert_eq!(memory.used(), fee.bytes(), "request owner retains copy fee");
        drop(fee);
        assert_eq!(memory.used(), 0);

        let low = FormalArchiveReadWorkV1::new(1_000, 8).unwrap();
        assert!(matches!(
            paid_original_query_copy(
                &value,
                &mut low.bounded_context(&memory, &mut || false),
            ),
            Err(FormalError::Invalid(reason)) if reason == "bounded archive read bytes"
        ));
        assert_eq!(low.remaining_read_bytes(), 0);
        assert_eq!(memory.used(), 0);

        let cancelled = FormalArchiveReadWorkV1::new(100_000, 1 << 24).unwrap();
        assert!(matches!(
            paid_original_query_copy(
                &value,
                &mut cancelled.bounded_context(&memory, &mut || true),
            ),
            Err(FormalError::Invalid(reason)) if reason == "bounded archive read cancelled"
        ));
        assert_eq!(memory.used(), 0);
        let small = MemoryBudget::new(1024, 0).unwrap();
        assert!(matches!(
            paid_original_query_copy(
                &value,
                &mut work.bounded_context(&small, &mut || false),
            ),
            Err(FormalError::Invalid(reason)) if reason == "formal paid Query original copy admission"
        ));
        assert_eq!(small.used(), 0);
    }

    #[test]
    fn signed_query_source_count_charges_original_bytes_and_stops_on_first_error() {
        let value = "source".repeat(4096);
        let wire = serde_cbor::to_vec(&value).unwrap();
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let work = FormalArchiveReadWorkV1::new(1000, 1 << 20).unwrap();
        let before = work.remaining_read_bytes();
        let count = paid_source_len(
            &value,
            wire.len(),
            &mut work.bounded_context(&memory, &mut || false),
        )
        .unwrap();
        assert_eq!(count, wire.len());
        assert_eq!(before - work.remaining_read_bytes(), wire.len() as u64);
        assert_eq!(memory.used(), 0);

        let low = FormalArchiveReadWorkV1::new(1000, 8192).unwrap();
        assert!(matches!(
            paid_source_len(
                &value,
                wire.len(),
                &mut low.bounded_context(&memory, &mut || false),
            ),
            Err(FormalError::Invalid(reason)) if reason == "bounded archive read bytes"
        ));
        assert_eq!(low.remaining_read_bytes(), 0);

        let before = work.remaining_read_bytes();
        let mut calls = 0;
        let mut stop = || {
            calls += 1;
            calls >= 4
        };
        assert!(matches!(
            paid_source_len(
                &value,
                wire.len(),
                &mut work.bounded_context(&memory, &mut stop),
            ),
            Err(FormalError::Invalid(reason)) if reason == "bounded archive read cancelled"
        ));
        assert!(work.remaining_read_bytes() < before);
        assert_eq!(memory.used(), 0);
        assert!(matches!(
            paid_source_len(
                &value,
                wire.len() - 1,
                &mut work.bounded_context(&memory, &mut || false),
            ),
            Err(FormalError::Invalid(reason)) if reason == "formal paid signed Query source frame bound"
        ));
    }
}
