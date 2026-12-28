use super::*;
use crate::controlled_authority::formal::endpoint::native_rpc::{
    paid_signature_copy, prepay_response_header_copies, sign_with_paid_oracle,
    sign_with_paid_oracle_reply,
};
use crate::controlled_authority::formal::transport::Value;
use oasis7_formal_protocol::controlled_authority::formal::bounded_context::{
    FormalBoundedContextV1 as Context, FormalBoundedWorkV1 as Work,
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};
use std::{cell::Cell, mem::size_of};

fn with_checkpoint_endpoint(
    run: impl FnOnce(&Fixture, &mut FileFormalEndpoint, &AtomicUsize, &AtomicUsize),
) {
    with_oracle_endpoint(|fixture, endpoint, acquisitions, signatures, _| {
        run(fixture, endpoint, acquisitions, signatures)
    });
}
fn with_oracle_endpoint(
    run: impl FnOnce(&Fixture, &mut FileFormalEndpoint, &AtomicUsize, &AtomicUsize, &Oracle),
) {
    let fixture = Fixture::new();
    let oracle = Oracle::start(&fixture, EndpointRole::Primary);
    let acquisitions = Arc::new(AtomicUsize::new(0));
    let signatures = Arc::new(AtomicUsize::new(0));
    let mut endpoint = FileFormalEndpoint::open_protected(
        &fixture.pdir,
        FormalEndpointAuthorizationV1 {
            authority: fixture.authority.clone(),
            original: fixture.authority.clone(),
            recovery: None,
            parent: None,
        },
        EndpointRole::Primary,
        Arc::new(CountingProvider {
            inner: oracle.provider(&fixture),
            acquisitions: Arc::clone(&acquisitions),
            signatures: Arc::clone(&signatures),
        }),
        None,
    )
    .unwrap();
    acquisitions.store(0, Ordering::SeqCst);
    signatures.store(0, Ordering::SeqCst);
    run(&fixture, &mut endpoint, &acquisitions, &signatures, &oracle);
}

/// Original source strings, charged before the response-body world/head
/// and checkpoint clones and retained to the signed response owner Drop.
fn response_header_charge(endpoint: &FileFormalEndpoint) -> usize {
    let world = &endpoint.authority.definition().world;
    let head = &endpoint.store.body.head;
    let checkpoint = &endpoint.store.checkpoint;
    [
        world.world_id.as_str(),
        world.chain_id.as_str(),
        world.genesis_digest.as_str(),
        head.record_id.as_str(),
        checkpoint.commitment.as_str(),
        checkpoint.head.decision_hash.as_str(),
    ]
    .iter()
    .map(|s| s.len())
    .sum::<usize>()
        + 6 * size_of::<String>()
}

#[test]
fn checkpoint_original_is_paid_before_read_and_released_with_its_owner() {
    with_checkpoint_endpoint(|_, endpoint, _, _| {
        let original = endpoint.store.checkpoint_bytes().unwrap();
        assert!(!original.is_empty());
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let work = Work::new(1_000, 1 << 20).unwrap();
        let peak = Cell::new(0);
        let mut stop = || {
            peak.set(peak.get().max(memory.used()));
            false
        };
        let paid = endpoint
            .store
            .checkpoint_bytes_bounded(&mut Context::new(&memory, &work, &mut stop))
            .unwrap();
        assert_eq!(paid.as_slice(), original.as_slice());
        assert!(paid.uses_budget(&memory));
        assert_eq!(paid.reserved_bytes(), original.len() + size_of::<Vec<u8>>());
        assert_eq!(memory.used(), paid.reserved_bytes());
        assert!(peak.get() > memory.used(), "path and original overlap");
        assert!(work.remaining_steps() < 1_000);
        assert!(work.remaining_read_bytes() < (1 << 20) - original.len() as u64);
        drop(paid);
        assert_eq!(memory.used(), 0);
        let tight = MemoryBudget::new(peak.get() - 1, 0).unwrap();
        let error = endpoint
            .store
            .checkpoint_bytes_bounded(&mut Context::new(&tight, &work, &mut || false))
            .unwrap_err();
        assert_eq!(error, invalid("bounded generation metadata admission"));
        assert_eq!(tight.used(), 0);
        assert!(!work.is_child_active());
    });
}

#[test]
fn checkpoint_copy_refusal_precedes_signing_and_success_retains_both_allocations() {
    with_checkpoint_endpoint(|fixture, endpoint, acquisitions, signatures| {
        let original = endpoint.store.checkpoint_bytes().unwrap();
        let fee = original.len() + size_of::<Vec<u8>>();
        let minimum = fixture.authority.definition().world.genesis_head().unwrap();
        let work = ReadWork::new(1_000_000, 1 << 30).unwrap();
        let probe = MemoryBudget::new(1 << 20, 0).unwrap();
        let empty = endpoint
            .store
            .minimum_witness_bounded(&minimum, &probe, &work, &mut || false)
            .unwrap();
        assert!(empty.is_empty());
        let ancestry_fee = empty.reserved_bytes() + size_of::<Vec<Vec<u8>>>();
        drop(empty);
        assert_eq!(probe.used(), 0);
        let retained = ancestry_fee + 2 * fee;
        let header_fee = response_header_charge(endpoint);
        for limit in [retained + header_fee - 1, 1 << 20] {
            let memory = MemoryBudget::new(limit, 0).unwrap();
            let mut stop = || false;
            let empty = endpoint
                .store
                .minimum_witness_bounded(&minimum, &memory, &work, &mut stop)
                .unwrap();
            let copy_pressure = memory
                .reserve(size_of::<Vec<Vec<u8>>>(), MemoryClass::Ordinary)
                .unwrap();
            // Keep A+B pressure so the extra ancestry allowance cannot mask HOT admission.
            let raw = endpoint
                .store
                .checkpoint_bytes_bounded(&mut work.bounded_context(&memory, &mut stop))
                .unwrap();
            assert_eq!(raw.reserved_bytes(), fee);
            drop(raw);
            drop(copy_pressure);
            drop(empty);
            assert_eq!(memory.used(), 0);
            acquisitions.store(0, Ordering::SeqCst);
            signatures.store(0, Ordering::SeqCst);
            let result = endpoint.sign_formal_rpc_response(
                h(21),
                h(22),
                minimum.clone(),
                Ok(Value::Complete),
                Some(RpcReadBudget::new(&memory, &work, &mut stop)),
            );
            assert_eq!(acquisitions.load(Ordering::SeqCst), 1);
            if limit == retained + header_fee - 1 {
                let error = result
                    .err()
                    .expect("original plus copy must be admitted together");
                assert_eq!(error, invalid("formal RPC checkpoint copy admission"));
                assert_eq!(signatures.load(Ordering::SeqCst), 0);
            } else {
                let owner = result.unwrap();
                assert_eq!(owner.response().body.checkpoint_bytes, original);
                assert!(owner.response().protected_signature.is_some());
                assert_eq!(signatures.load(Ordering::SeqCst), 1);
                let signature_fee = owner.response().signature.len()
                    + retained_attestation_bytes(
                        owner.response().protected_signature.as_ref().unwrap(),
                    );
                assert!(signature_fee > 0);
                assert_eq!(
                    owner.response().body.authority_id,
                    fixture.authority.authority_id().unwrap()
                );
                assert_eq!(
                    owner.response().body.instance_digest,
                    fixture
                        .authority
                        .definition()
                        .primary
                        .instance
                        .digest()
                        .unwrap()
                );
                assert_eq!(
                    memory.used(),
                    retained + signature_fee + 2 * (64 + size_of::<String>()) + header_fee
                );
                drop(owner);
            }
            assert_eq!(memory.used(), 0);
            assert!(
                !work
                    .bounded_context(&memory, &mut stop)
                    .work()
                    .is_child_active()
            );
        }
    });
}

#[cfg(unix)]
#[test]
fn checkpoint_paid_read_preserves_hot_group_write_permission_policy() {
    use std::os::unix::fs::PermissionsExt;
    with_checkpoint_endpoint(|fixture, endpoint, _, _| {
        let path = fixture.pdir.join("formal-checkpoint-v1.cbor");
        let original = fs::metadata(&path).unwrap().permissions();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o660)).unwrap();
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let work = Work::new(1_000, 1 << 20).unwrap();
        let legacy = endpoint.store.checkpoint_bytes();
        let paid =
            endpoint
                .store
                .checkpoint_bytes_bounded(&mut Context::new(&memory, &work, &mut || false));
        fs::set_permissions(&path, original).unwrap();
        assert_eq!(
            legacy.unwrap().as_slice(),
            paid.as_ref().unwrap().as_slice()
        );
        drop(paid);
        assert_eq!(memory.used(), 0);
    });
}

#[test]
fn checkpoint_child_cancellation_keeps_first_cause_and_continuing_work() {
    with_checkpoint_endpoint(|_, endpoint, _, _| {
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let work = Work::new(1_000, 1 << 20).unwrap();
        let mut child_calls = 0;
        let mut stop = || {
            if work.is_child_active() {
                child_calls += 1;
            }
            child_calls == 2
        };
        let error = endpoint
            .store
            .checkpoint_bytes_bounded(&mut Context::new(&memory, &work, &mut stop))
            .unwrap_err();
        assert_eq!(child_calls, 2, "cancel after the first physical read");
        assert_eq!(error, invalid("bounded generation selection cancelled"));
        assert!(work.remaining_steps() < 1_000);
        assert!(work.remaining_read_bytes() < 1 << 20);
        assert!(!work.is_child_active());
        assert_eq!(memory.used(), 0);
        work.consume_steps(work.remaining_steps(), &mut || false)
            .unwrap();
        for _ in 0..2 {
            let error = endpoint
                .store
                .checkpoint_bytes_bounded(&mut Context::new(&memory, &work, &mut || false))
                .unwrap_err();
            assert_eq!(error, invalid("bounded archive read steps"));
            assert_eq!(work.remaining_steps(), 0);
            assert!(!work.is_child_active());
            assert_eq!(memory.used(), 0);
        }
        let error = endpoint
            .store
            .checkpoint_bytes_bounded(&mut Context::new(
                &MemoryBudget::new(0, 0).unwrap(),
                &work,
                &mut || true,
            ))
            .unwrap_err();
        assert_eq!(error, invalid("bounded archive read cancelled"));
    });
}

#[test]
fn protected_response_verifies_after_real_provider_and_refuses_without_policy_fee() {
    with_checkpoint_endpoint(|fixture, endpoint, acquisitions, signatures| {
        let minimum = fixture.authority.definition().world.genesis_head().unwrap();
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let work = ReadWork::new(1_000_000, 1 << 30).unwrap();
        let mut pressure = None;
        let mut stop = || {
            if signatures.load(Ordering::SeqCst) == 1 && pressure.is_none() {
                pressure = Some(
                    memory
                        .reserve((1 << 20) - memory.used(), MemoryClass::Ordinary)
                        .unwrap(),
                );
            }
            false
        };
        let result = endpoint.sign_formal_rpc_response(
            h(21),
            h(22),
            minimum.clone(),
            Ok(Value::Complete),
            Some(RpcReadBudget::new(&memory, &work, &mut stop)),
        );
        assert_eq!(acquisitions.load(Ordering::SeqCst), 1);
        assert_eq!(signatures.load(Ordering::SeqCst), 1);
        assert_eq!(
            result.err().unwrap(),
            invalid("formal RPC policy clone admission")
        );
        drop(pressure);
        assert_eq!(memory.used(), 0);
        assert!(
            !work
                .bounded_context(&memory, &mut || false)
                .work()
                .is_child_active()
        );

        // The response-only refusal releases the guard, not a claim that a
        // prior mutating command can safely be replayed.
        let owner = endpoint
            .sign_formal_rpc_response(
                h(21),
                h(22),
                minimum,
                Ok(Value::Complete),
                Some(RpcReadBudget::new(&memory, &work, &mut || false)),
            )
            .unwrap();
        assert_eq!(signatures.load(Ordering::SeqCst), 2);
        let response = owner.response();
        let signed = response.protected_signature.as_ref().unwrap();
        assert_eq!(response.signature, signed.body.endpoint_signature);
        drop(owner);
        assert_eq!(memory.used(), 0);
    });
}

#[test]
fn protected_signature_copy_has_original_bytes_and_owner_lifetime() {
    let memory = MemoryBudget::new(2048, 0).unwrap();
    let work = Work::new(100, 4096).unwrap();
    let original = "ab".repeat(256);
    let mut stop = || false;
    let mut ctx = Context::new(&memory, &work, &mut stop);
    let (copy, fee) = paid_signature_copy(&original, &mut ctx).unwrap();
    assert_eq!(copy, original);
    assert_eq!(memory.used(), original.len());
    assert!(work.remaining_steps() < 100);
    assert!(work.remaining_read_bytes() < 4096);
    drop(copy);
    assert_eq!(
        memory.used(),
        original.len(),
        "copy is paid until owner release"
    );
    drop(fee);
    assert_eq!(memory.used(), 0);

    let tight = MemoryBudget::new(original.len() - 1, 0).unwrap();
    let error = paid_signature_copy(&original, &mut Context::new(&tight, &work, &mut || false))
        .err()
        .expect("tight pool must refuse signature copy");
    assert_eq!(error, invalid("formal RPC signature copy admission"));
    assert_eq!(tight.used(), 0);

    let stopped = paid_signature_copy(&original, &mut Context::new(&memory, &work, &mut || true))
        .err()
        .expect("cancelled work must refuse signature copy");
    assert_eq!(stopped, invalid("bounded archive read cancelled"));
    assert_eq!(memory.used(), 0);
}

#[test]
fn protected_signing_request_refusal_precedes_real_provider_signature() {
    with_checkpoint_endpoint(|fixture, endpoint, acquisitions, signatures| {
        let minimum = fixture.authority.definition().world.genesis_head().unwrap();
        let checkpoint = endpoint.store.checkpoint_bytes().unwrap();
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let work = ReadWork::new(1_000_000, 1 << 30).unwrap();
        let empty = endpoint
            .store
            .minimum_witness_bounded(&minimum, &memory, &work, &mut || false)
            .unwrap();
        assert!(empty.is_empty());
        let before_signing = empty.reserved_bytes()
            + size_of::<Vec<Vec<u8>>>()
            + 2 * (checkpoint.len() + size_of::<Vec<u8>>())
            + 3 * (64 + size_of::<String>())
            + response_header_charge(endpoint);
        drop(empty);
        assert_eq!(memory.used(), 0);
        let mut pressure = None;
        let result = {
            let mut stop = || {
                if pressure.is_none() && !work.is_child_active() && memory.used() == before_signing
                {
                    pressure = Some(
                        memory
                            .reserve((1 << 20) - memory.used(), MemoryClass::Ordinary)
                            .unwrap(),
                    );
                }
                false
            };
            endpoint.sign_formal_rpc_response(
                h(31),
                h(32),
                minimum.clone(),
                Ok(Value::Complete),
                Some(RpcReadBudget::new(&memory, &work, &mut stop)),
            )
        };
        assert!(pressure.is_some(), "response digest must be live");
        assert_eq!(
            result.err().unwrap(),
            invalid("formal RPC signing request admission")
        );
        assert_eq!(acquisitions.load(Ordering::SeqCst), 1);
        assert_eq!(signatures.load(Ordering::SeqCst), 0);
        drop(pressure);
        assert_eq!(memory.used(), 0);
        assert!(!work.is_child_active());

        let owner = endpoint
            .sign_formal_rpc_response(
                h(31),
                h(32),
                minimum,
                Ok(Value::Complete),
                Some(RpcReadBudget::new(&memory, &work, &mut || false)),
            )
            .unwrap();
        assert_eq!(signatures.load(Ordering::SeqCst), 1);
        let signed = owner.response().protected_signature.as_ref().unwrap();
        assert_eq!(owner.response().signature, signed.body.endpoint_signature);
        drop(owner);
        assert_eq!(memory.used(), 0);
        assert!(!work.is_child_active());
    });
}

#[test]
fn response_header_original_clones_pay_the_caller_before_real_signing() {
    with_checkpoint_endpoint(|fixture, endpoint, _, signatures| {
        let world = endpoint.authority.definition().world.clone();
        let head = endpoint.store.body.head.clone();
        let checkpoint = endpoint.store.checkpoint.clone();
        let fields = [
            world.world_id.as_str(),
            world.chain_id.as_str(),
            world.genesis_digest.as_str(),
            head.record_id.as_str(),
            checkpoint.commitment.as_str(),
            checkpoint.head.decision_hash.as_str(),
        ];
        let allocation = fields.iter().map(|f| f.len()).sum::<usize>() + 6 * size_of::<String>();
        assert!(allocation > 1);
        let insufficient = MemoryBudget::new(allocation - 1, 0).unwrap();
        let work = Work::new(100_000, 1 << 20).unwrap();
        let err = prepay_response_header_copies(
            fields,
            &mut Context::new(&insufficient, &work, &mut || false),
        )
        .unwrap_err();
        assert_eq!(err, invalid("formal RPC response header admission"));
        assert_eq!(insufficient.used(), 0);
        assert_eq!(signatures.load(Ordering::SeqCst), 0);

        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let work = ReadWork::new(1_000_000, 1 << 30).unwrap();
        let before = work.remaining_read_bytes();
        let minimum = fixture.authority.definition().world.genesis_head().unwrap();
        let owner = endpoint
            .sign_formal_rpc_response(
                h(31),
                h(32),
                minimum,
                Ok(Value::Complete),
                Some(RpcReadBudget::new(&memory, &work, &mut || false)),
            )
            .unwrap();
        assert_eq!(owner.response().body.world, world);
        assert_eq!(owner.response().body.head, head);
        assert_eq!(owner.response().body.checkpoint, checkpoint);
        assert_eq!(signatures.load(Ordering::SeqCst), 1);
        assert!(
            memory.used() >= allocation,
            "header copies must remain charged while signed wire lives"
        );
        assert!(work.remaining_read_bytes() < before);
        drop(owner);
        assert_eq!(memory.used(), 0);
        assert!(!work.is_child_active());
    });
}

fn retained_attestation_bytes(signed: &fencing::ProtectedEndpointSignatureV1) -> usize {
    let body = &signed.body;
    let contents = [
        &signed.provider_signature,
        &body.instance_digest,
        &body.resource_binding,
        &body.checkpoint.commitment,
        &body.checkpoint.head.decision_hash,
        &body.request_digest,
        &body.challenge,
        &body.endpoint_signature,
    ]
    .into_iter()
    .map(String::capacity)
    .sum::<usize>();
    size_of::<fencing::ProtectedEndpointSignatureV1>() + contents
}

#[test]
fn real_protected_response_keeps_signature_copy_fee_until_drop() {
    with_checkpoint_endpoint(|fixture, endpoint, _, signatures| {
        let minimum = fixture.authority.definition().world.genesis_head().unwrap();
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let work = ReadWork::new(1_000_000, 1 << 30).unwrap();
        let owner = endpoint
            .sign_formal_rpc_response(
                h(31),
                h(32),
                minimum,
                Ok(Value::Complete),
                Some(RpcReadBudget::new(&memory, &work, &mut || false)),
            )
            .unwrap();
        assert_eq!(signatures.load(Ordering::SeqCst), 1);
        let signed = owner.response().protected_signature.as_ref().unwrap();
        assert_eq!(owner.response().signature, signed.body.endpoint_signature);
        let copy_fee = owner.response().signature.len();
        assert!(copy_fee > 0);
        assert!(
            memory.used() >= copy_fee,
            "signed response copy must be charged while owner is live"
        );
        assert_eq!(
            owner.signature_owner_bytes(),
            copy_fee + retained_attestation_bytes(signed)
        );
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (mut peer, _) = listener.accept().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(15)))
            .unwrap();
        let retained = memory.used();
        let mut peak = retained;
        owner
            .write_prepaid_before_deadline(
                &mut client,
                std::time::Instant::now() + Duration::from_secs(15),
                &memory,
                &work,
                &mut || {
                    peak = peak.max(memory.used());
                    assert!(memory.used() >= retained);
                    false
                },
            )
            .unwrap();
        let mut length = [0; 4];
        peer.read_exact(&mut length).unwrap();
        let mut wire = vec![0; u32::from_be_bytes(length) as usize];
        peer.read_exact(&mut wire).unwrap();
        assert_eq!(wire, serde_cbor::to_vec(owner.response()).unwrap());
        assert!(peak >= retained + wire.len());
        assert_eq!(memory.used(), retained);
        drop(owner);
        assert_eq!(memory.used(), 0);
    });
}

fn oracle_signing_request(
    endpoint: &FileFormalEndpoint,
    guard: &dyn fencing::MonotonicEndpointGuard,
) -> fencing::ProtectedEndpointSigningRequestV1 {
    fencing::ProtectedEndpointSigningRequestV1 {
        schema_version: 1,
        instance_digest: endpoint.instance().digest().unwrap(),
        checkpoint: guard.checkpoint().clone(),
        challenge: h(34),
        purpose: fencing::ProtectedEndpointSignaturePurposeV1::RpcResponse,
        preimage: fencing::encoding_bytes(
            fencing::ProtectedEndpointSignaturePurposeV1::RpcResponse.domain(),
            &h(35),
        )
        .unwrap(),
    }
}
#[test]
fn paid_oracle_outbound_refusal_retires_real_guard_and_fresh_lease_can_sign() {
    with_checkpoint_endpoint(|_, endpoint, _, signatures| {
        let mut guard = endpoint.guard().unwrap();
        let request = oracle_signing_request(endpoint, &*guard);
        let work = Work::new(100_000, 1 << 22).unwrap();
        let tight = MemoryBudget::new(32, 0).unwrap();
        let error = sign_with_paid_oracle(
            guard.as_mut(),
            request.clone(),
            &mut Context::new(&tight, &work, &mut || false),
        )
        .unwrap_err();
        assert_eq!(error, invalid("formal RPC provider frame admission"));
        assert_endpoint_rpc_checkpoint_err(guard.evidence(), "guard.evidence()");
        assert_eq!(signatures.load(Ordering::SeqCst), 0);
        assert_eq!(tight.used(), 0);
        drop(guard);

        let mut fresh = endpoint.guard().unwrap();
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let (signed, signature_fee) = sign_with_paid_oracle(
            fresh.as_mut(),
            request.clone(),
            &mut Context::new(&memory, &work, &mut || false),
        )
        .unwrap();
        assert_eq!(signed.body.challenge, request.challenge);
        assert_eq!(signatures.load(Ordering::SeqCst), 1);
        assert!(fresh.evidence().is_ok());
        assert!(memory.used() > signature_fee.bytes());
        drop(fresh);
        assert_eq!(memory.used(), signature_fee.bytes());
        drop(signed);
        drop(signature_fee);
        assert_eq!(memory.used(), 0);
        assert!(!work.is_child_active());
    });
}

#[test]
fn real_oracle_reply_uses_the_callers_frame_budget_and_retires_refused_leases() {
    with_checkpoint_endpoint(|_, endpoint, _, _| {
        let mut guard = endpoint.guard().unwrap();
        let request = oracle_signing_request(endpoint, &*guard);
        let work = Work::new(1000, 1 << 20).unwrap();
        let tight = MemoryBudget::new(0, 0).unwrap();
        let error = sign_with_paid_oracle_reply(
            guard.as_mut(),
            request.clone(),
            &mut Context::new(&tight, &work, &mut || false),
        )
        .unwrap_err();
        assert_eq!(
            error,
            invalid("formal protected oracle reply frame admission")
        );
        assert_eq!(tight.used(), 0);
        assert_endpoint_rpc_checkpoint_err(guard.evidence(), "guard.evidence()");
        drop(guard);

        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let mut guard = endpoint.guard().unwrap();
        let short_work = Work::new(1000, 4).unwrap();
        let error = sign_with_paid_oracle_reply(
            guard.as_mut(),
            request.clone(),
            &mut Context::new(&memory, &short_work, &mut || false),
        )
        .unwrap_err();
        assert_eq!(error, invalid("bounded archive read bytes"));
        assert_eq!(short_work.remaining_read_bytes(), 0);
        assert_eq!(memory.used(), 0);
        assert_endpoint_rpc_checkpoint_err(guard.evidence(), "guard.evidence()");
        drop(guard);

        let mut guard = endpoint.guard().unwrap();
        let error = sign_with_paid_oracle_reply(
            guard.as_mut(),
            request.clone(),
            &mut Context::new(&memory, &work, &mut || memory.used() > 0),
        )
        .unwrap_err();
        assert_eq!(error, invalid("bounded archive read cancelled"));
        assert_eq!(memory.used(), 0);
        assert_endpoint_rpc_checkpoint_err(guard.evidence(), "guard.evidence()");
        drop(guard);

        let mut guard = endpoint.guard().unwrap();
        let peak = Cell::new(0);
        let before = work.remaining_read_bytes();
        let signed = sign_with_paid_oracle_reply(
            guard.as_mut(),
            request.clone(),
            &mut Context::new(&memory, &work, &mut || {
                peak.set(peak.get().max(memory.used()));
                false
            }),
        )
        .unwrap();
        assert_eq!(signed.body.challenge, request.challenge);
        assert!(peak.get() > 0);
        assert_eq!(before - work.remaining_read_bytes(), 4 + peak.get() as u64);
        assert_eq!(memory.used(), 0);
        assert!(guard.evidence().is_ok());
        drop(guard);

        // One poll for each body read followed by a final poll while the
        // original frame is still owned, before decoding its last bytes.
        let mut guard = endpoint.guard().unwrap();
        let mut observed = 0;
        let last_read = peak.get().div_ceil(8192);
        let error = sign_with_paid_oracle_reply(
            guard.as_mut(),
            request.clone(),
            &mut Context::new(&memory, &work, &mut || {
                if memory.used() > 0 {
                    observed += 1;
                }
                observed > last_read
            }),
        )
        .unwrap_err();
        assert_eq!(error, invalid("bounded archive read cancelled"));
        assert_endpoint_rpc_checkpoint_err(guard.evidence(), "guard.evidence()");
        assert_eq!(memory.used(), 0);
        drop(guard);

        // The original frame is gone, but the guard is not committed until
        // the final cancellation check after protected-signature verification.
        let mut guard = endpoint.guard().unwrap();
        let mut saw_frame = false;
        let error = sign_with_paid_oracle_reply(
            guard.as_mut(),
            request,
            &mut Context::new(&memory, &work, &mut || {
                saw_frame |= memory.used() > 0;
                saw_frame && memory.used() == 0
            }),
        )
        .unwrap_err();
        assert_eq!(error, invalid("bounded archive read cancelled"));
        assert_endpoint_rpc_checkpoint_err(guard.evidence(), "guard.evidence()");
        assert_eq!(memory.used(), 0);
    });
}

#[test]
fn paid_oracle_verifies_original_reply_identity_evidence_and_both_signatures() {
    use fencing::{
        SignedMonotonicOracleReplyV1 as Reply, monotonic_oracle_reply_signing_bytes,
        protected_endpoint_signature_signing_bytes,
    };
    fn resign(r: &mut Reply) {
        r.signature = signed(monotonic_oracle_reply_signing_bytes(&r.body).unwrap(), 3);
    }
    let cases: &[fn(&mut Reply)] = &[
        |r| r.signature = "00".repeat(64),
        |r| {
            r.body.challenge = h(72);
            resign(r);
        },
        |r| {
            r.body.request_digest = h(73);
            resign(r);
        },
        |r| {
            r.body.lease = h(74);
            resign(r);
        },
        |r| {
            r.body.resource_binding = h(75);
            resign(r);
        },
        |r| {
            r.body.evidence.as_mut().unwrap().signature = "00".repeat(64);
            resign(r);
        },
        |r| {
            let evidence = r.body.evidence.as_mut().unwrap();
            evidence.statement.epoch_floor += 1;
            evidence.signature = signed(
                fencing::encoding_bytes(fencing::PROVIDER_DOMAIN, &evidence.statement).unwrap(),
                3,
            );
            resign(r);
        },
        |r| {
            r.body
                .protected_signature
                .as_mut()
                .unwrap()
                .provider_signature = "00".repeat(64);
            resign(r);
        },
        |r| {
            let sig = r.body.protected_signature.as_mut().unwrap();
            sig.body.endpoint_signature = "00".repeat(64);
            sig.provider_signature = signed(
                protected_endpoint_signature_signing_bytes(&sig.body).unwrap(),
                3,
            );
            resign(r);
        },
    ];
    with_oracle_endpoint(|_, endpoint, _, signatures, oracle| {
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let work = Work::new(1_000_000, 1 << 26).unwrap();
        for fault in cases {
            let mut run = |paid: bool| {
                let mut guard = endpoint.guard().unwrap();
                let request = oracle_signing_request(endpoint, &*guard);
                *oracle.next_signed_reply_fault.lock().unwrap() = Some(*fault);
                let error = if paid {
                    sign_with_paid_oracle(
                        &mut *guard,
                        request,
                        &mut Context::new(&memory, &work, &mut || false),
                    )
                    .unwrap_err()
                } else {
                    fencing_error(guard.sign_endpoint(request).unwrap_err())
                };
                assert!(oracle.next_signed_reply_fault.lock().unwrap().is_none());
                assert_endpoint_rpc_checkpoint_err(guard.evidence(), "guard.evidence()");
                assert_eq!(memory.used(), 0);
                error
            };
            let original = run(false);
            let before = work.remaining_read_bytes();
            assert_eq!(run(true), original);
            assert!(work.remaining_read_bytes() < before);
            assert!(!work.is_child_active());
        }
        // The peer has already signed. Cancel in the encoder child that
        // authenticates its original reply after the raw frame read.
        let mut guard = endpoint.guard().unwrap();
        let request = oracle_signing_request(endpoint, &*guard);
        *oracle.next_signed_reply_fault.lock().unwrap() = Some(|_| {});
        let mut observed = false;
        let error = sign_with_paid_oracle(
            &mut *guard,
            request,
            &mut Context::new(&memory, &work, &mut || {
                observed = work.is_child_active()
                    && oracle.next_signed_reply_fault.lock().unwrap().is_none();
                observed
            }),
        )
        .unwrap_err();
        assert!(
            observed,
            "expected checkpoint observation before guard rejection"
        );
        assert_endpoint_rpc_checkpoint_err(guard.evidence(), "guard.evidence()");
        assert_eq!(error, invalid("bounded archive read cancelled"));
        assert_eq!(memory.used(), 0);
        assert!(!work.is_child_active());
        assert_eq!(signatures.load(Ordering::SeqCst), cases.len());
    });
}

#[test]
fn retained_oracle_state_overlaps_its_replacement_and_rejects_foreign_callers() {
    with_checkpoint_endpoint(|_, endpoint, _, _| {
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let other_memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let work = Work::new(1_000_000, 1 << 26).unwrap();
        let other_work = Work::new(1_000_000, 1 << 26).unwrap();
        for (swap_memory, cancelled) in [(true, false), (false, false), (true, true)] {
            let mut guard = endpoint.guard().unwrap();
            let request = oracle_signing_request(endpoint, &*guard);
            let sign = |guard: &mut dyn fencing::MonotonicEndpointGuard, ctx: &mut Context<'_>| {
                sign_with_paid_oracle(guard, request.clone(), ctx)
            };
            drop(
                sign(
                    &mut *guard,
                    &mut Context::new(&memory, &work, &mut || false),
                )
                .unwrap(),
            );
            let previous = memory.used();
            assert!(previous > 0);
            let mut peak = 0;
            drop(
                sign(
                    &mut *guard,
                    &mut Context::new(&memory, &work, &mut || {
                        let live = memory.used();
                        assert!(live >= previous);
                        peak = peak.max(live);
                        false
                    }),
                )
                .unwrap(),
            );
            assert!(peak >= 2 * previous);
            assert_eq!(memory.used(), previous);
            let (pool, meter) = if swap_memory {
                (&other_memory, &work)
            } else {
                (&memory, &other_work)
            };
            let error = sign(
                &mut *guard,
                &mut Context::new(pool, meter, &mut || cancelled),
            )
            .unwrap_err();
            let message = if cancelled {
                "bounded archive read cancelled"
            } else {
                "protected Oracle previous reply owner"
            };
            assert_eq!(error, invalid(message));
            assert_endpoint_rpc_checkpoint_err(guard.evidence(), "guard.evidence()");
            assert_eq!(other_memory.used(), 0);
            assert_eq!(memory.used(), previous);
            drop(guard);
            assert_eq!(memory.used(), 0);
        }
    });
}

fn assert_endpoint_rpc_checkpoint_err<T, E: std::fmt::Debug>(
    result: std::result::Result<T, E>,
    context: &str,
) {
    let Err(err) = result else {
        panic!("expected endpoint RPC checkpoint rejection ({context}), got Ok");
    };
    assert!(
        !format!("{err:?}").is_empty(),
        "{context}: empty error debug"
    );
}
