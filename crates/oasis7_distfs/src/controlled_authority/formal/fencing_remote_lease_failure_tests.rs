//! Real signed TCP protocol tests. The peer is an in-memory simulated oracle,
//! not evidence of physical nonrollback storage or a two-endpoint write lease.
use super::*;
use crate::controlled_authority::replicated_protocol::HeadAnchor;
use ed25519_dalek::Signer;
use std::net::TcpListener;

#[derive(Clone, Copy)]
enum Fault {
    LostBegin,
    LostFinish,
    ChangedBeginChallenge,
}
fn key(value: u8) -> SigningKey {
    SigningKey::from_bytes(&[value; 32])
}
fn public(value: u8) -> String {
    hex::encode(key(value).verifying_key().to_bytes())
}
fn checkpoint(revision: u64, body: &[u8]) -> EndpointCheckpointBindingV1 {
    EndpointCheckpointBindingV1 {
        revision,
        commitment: blake3::hash(body).to_hex().to_string(),
        head: HeadAnchor {
            position: 0,
            decision_hash: "d".repeat(64),
            qualified: false,
        },
    }
}
fn receive(stream: &mut TcpStream) -> SignedMonotonicOracleRequestV1 {
    let mut header = [0; 4];
    stream.read_exact(&mut header).unwrap();
    let len = u32::from_be_bytes(header) as usize;
    assert!(len <= LIMIT);
    let mut body = vec![0; len];
    stream.read_exact(&mut body).unwrap();
    let request: SignedMonotonicOracleRequestV1 = serde_cbor::from_slice(&body).unwrap();
    assert_eq!(request.body.authentication_public_key, public(1));
    verify(REQUEST, &request.body, &request.signature, &public(1)).unwrap();
    request
}
fn reply(
    stream: &mut TcpStream,
    request: &SignedMonotonicOracleRequestV1,
    current: &EndpointCheckpointBindingV1,
    pending: Option<&CheckpointIntentV1>,
    changed_challenge: bool,
) {
    let statement = MonotonicProviderStatementV1 {
        schema_version: 1,
        capability: ProviderCapabilityV1::MonotonicExclusiveSignerStorageV1,
        resource_binding: "e".repeat(64),
        instance_digest: request.body.instance.digest().unwrap(),
        checkpoint: current.clone(),
        epoch_floor: request.body.instance.authority_epoch,
        seal_digest: None,
    };
    let evidence = pending.is_none().then(|| MonotonicProviderEvidenceV1 {
        signature: hex::encode(
            key(3)
                .sign(&bytes("oasis7.endpoint.monotonic-provider.v1", &statement).unwrap())
                .to_bytes(),
        ),
        statement,
    });
    let body = MonotonicOracleReplyBodyV1 {
        schema_version: 1,
        capability: ProviderCapabilityV1::MonotonicExclusiveSignerStorageV1,
        resource_binding: "e".repeat(64),
        request_digest: hash_value(&request.body).unwrap(),
        challenge: if changed_challenge {
            "0".repeat(64)
        } else {
            request.body.challenge.clone()
        },
        lease: "f".repeat(64),
        checkpoint: current.clone(),
        pending: pending.cloned(),
        seal: None,
        evidence,
        native_checkpoint_bytes: None,
        protected_custody: None,
        durable_set: None,
        protected_signature: None,
    };
    let reply = SignedMonotonicOracleReplyV1 {
        signature: hex::encode(key(3).sign(&bytes(RESPONSE, &body).unwrap()).to_bytes()),
        body,
    };
    let body = serde_cbor::to_vec(&reply).unwrap();
    stream
        .write_all(&(body.len() as u32).to_be_bytes())
        .unwrap();
    stream.write_all(&body).unwrap();
}
fn exercise(fault: Fault) {
    let instance = EndpointInstanceBindingV1 {
        schema_version: 1,
        world_id: "world".into(),
        chain_id: "chain".into(),
        genesis_digest: "a".repeat(64),
        authority_epoch: 4,
        endpoint_role: EndpointRole::Primary,
        endpoint_id: "primary".into(),
        endpoint_public_key: public(2),
        instance_id: "b".repeat(64),
        storage_id: "c".repeat(64),
        storage_fingerprint: "d".repeat(64),
    };
    let initial = checkpoint(1, b"initial");
    let intent = CheckpointIntentV1 {
        previous: initial.clone(),
        next: checkpoint(2, b"next"),
        checkpoint_bytes: b"next".to_vec(),
        seal: None,
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let provider = RemoteMonotonicEndpointProvider::new(
        listener.local_addr().unwrap(),
        Duration::from_secs(3),
        key(1),
        TrustedFencingPolicyV1 {
            provider_public_key: public(3),
            authorized_resource_bindings: vec!["e".repeat(64)],
        },
    )
    .unwrap();
    let expected_instance = instance.clone();
    let expected_intent = intent.clone();
    let worker = std::thread::spawn(move || {
        let accept = || {
            let (stream, _) = listener.accept().unwrap();
            stream.set_nodelay(true).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            stream
                .set_write_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            stream
        };
        let mut stream = accept();
        let acquire = receive(&mut stream);
        assert_eq!(acquire.body.instance, expected_instance);
        assert!(matches!(
            acquire.body.command,
            MonotonicOracleCommandV1::Acquire(_)
        ));
        assert!(acquire.body.lease.is_none());
        let mut current = expected_intent.previous.clone();
        reply(&mut stream, &acquire, &current, None, false);
        let begin = receive(&mut stream);
        assert_eq!(begin.body.lease.as_deref(), Some("f".repeat(64).as_str()));
        match &begin.body.command {
            MonotonicOracleCommandV1::Begin(actual) => {
                assert_eq!(actual.as_ref(), &expected_intent)
            }
            _ => panic!("expected Begin"),
        }
        // Apply before fault: a client-side error cannot roll this back.
        let mut pending = Some(expected_intent.clone());
        match fault {
            Fault::LostBegin => {}
            Fault::ChangedBeginChallenge => {
                reply(&mut stream, &begin, &current, pending.as_ref(), true);
                let mut byte = [0];
                assert_eq!(
                    stream.read(&mut byte).unwrap(),
                    0,
                    "failed guard must close its lease"
                );
            }
            Fault::LostFinish => {
                reply(&mut stream, &begin, &current, pending.as_ref(), false);
                let finish = receive(&mut stream);
                assert!(matches!(
                    finish.body.command,
                    MonotonicOracleCommandV1::Finish
                ));
                current = pending.take().unwrap().next;
            }
        }
        drop(stream);
        let mut recovered = accept();
        let acquire = receive(&mut recovered);
        assert!(matches!(
            acquire.body.command,
            MonotonicOracleCommandV1::Acquire(_)
        ));
        assert!(acquire.body.lease.is_none());
        reply(&mut recovered, &acquire, &current, pending.as_ref(), false);
        if let Some(intent) = pending {
            let finish = receive(&mut recovered);
            assert!(matches!(
                finish.body.command,
                MonotonicOracleCommandV1::Finish
            ));
            current = intent.next;
            reply(&mut recovered, &finish, &current, None, false);
        }
        assert_eq!(current, expected_intent.next);
    });
    let mut guard = provider.acquire(&instance, &initial).unwrap();
    assert!(guard.evidence().is_ok());
    if matches!(fault, Fault::LostFinish) {
        guard.begin(intent.clone()).unwrap();
        assert_remote_lease_failure_err(&guard.finish(), "guard.finish()");
    } else {
        assert_remote_lease_failure_err(
            &guard.begin(intent.clone()),
            "guard.begin(intent.clone())",
        );
    }
    assert_remote_lease_failure_err(
        &guard.evidence(),
        "old signed evidence must not survive a failed lease",
    );
    assert_remote_lease_failure_err(&guard.begin(intent.clone()), "guard.begin(intent.clone())");
    assert_remote_lease_failure_err(&guard.finish(), "guard.finish()");
    let signing = ProtectedEndpointSigningRequestV1 {
        schema_version: 1,
        instance_digest: instance.digest().unwrap(),
        checkpoint: initial.clone(),
        challenge: "9".repeat(64),
        purpose: ProtectedEndpointSignaturePurposeV1::RpcResponse,
        preimage: bytes("oasis7.formal.endpoint.rpc.response.v1", &"8".repeat(64)).unwrap(),
    };
    assert_remote_lease_failure_err(
        &guard.sign_endpoint(signing),
        "guard.sign_endpoint(signing)",
    );
    // Only a new authenticated connection may recover the actual committed or
    // pending state. No old request is replayed and no state is reset to initial.
    let mut recovered = provider.acquire(&instance, &initial).unwrap();
    if matches!(fault, Fault::LostFinish) {
        assert!(recovered.pending().is_none());
    } else {
        assert_eq!(recovered.pending(), Some(&intent));
        recovered.finish().unwrap();
    }
    assert_eq!(recovered.checkpoint(), &intent.next);
    assert!(recovered.evidence().is_ok());
    worker.join().unwrap();
}
#[test]
fn lost_begin_reply_retires_lease_and_fresh_acquire_recovers_pending() {
    exercise(Fault::LostBegin);
}
#[test]
fn lost_finish_reply_retires_lease_and_fresh_acquire_observes_commit() {
    exercise(Fault::LostFinish);
}
#[test]
fn signed_wrong_challenge_retires_lease_without_reusing_cached_evidence() {
    exercise(Fault::ChangedBeginChallenge);
}

fn protected_request() -> (
    EndpointInstanceBindingV1,
    EndpointCheckpointBindingV1,
    Box<ProtectedEndpointSigningRequestV1>,
) {
    let instance = EndpointInstanceBindingV1 {
        schema_version: 1,
        world_id: "world".into(),
        chain_id: "chain".into(),
        genesis_digest: "a".repeat(64),
        authority_epoch: 4,
        endpoint_role: EndpointRole::Primary,
        endpoint_id: "primary".into(),
        endpoint_public_key: public(2),
        instance_id: "b".repeat(64),
        storage_id: "c".repeat(64),
        storage_fingerprint: "d".repeat(64),
    };
    let initial = checkpoint(1, b"initial");
    let request = Box::new(ProtectedEndpointSigningRequestV1 {
        schema_version: 1,
        instance_digest: instance.digest().unwrap(),
        checkpoint: initial.clone(),
        challenge: "9".repeat(64),
        purpose: ProtectedEndpointSignaturePurposeV1::RpcResponse,
        preimage: bytes("oasis7.formal.endpoint.rpc.response.v1", &"8".repeat(64)).unwrap(),
    });
    (instance, initial, request)
}

#[test]
fn signed_oracle_exchange_retains_exact_protected_request_allocation() {
    let (instance, initial, request) = protected_request();
    let preimage_ptr = request.preimage.as_ptr();
    let request_ptr = request.as_ref() as *const ProtectedEndpointSigningRequestV1;
    let expected = request.clone();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut client =
        connect_oracle(&listener.local_addr().unwrap(), Duration::from_secs(3)).unwrap();
    let peer = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let signed = receive(&mut stream);
        let MonotonicOracleCommandV1::ProtectedSign(actual) = &signed.body.command else {
            panic!("expected ProtectedSign");
        };
        assert_eq!(actual, &expected);
        // Authenticate the transport reply, not a protected endpoint signature.
        // Full protected signing is exercised by the real endpoint fixture.
        reply(&mut stream, &signed, &actual.checkpoint, None, false);
    });
    let policy = TrustedFencingPolicyV1 {
        provider_public_key: public(3),
        authorized_resource_bindings: vec!["e".repeat(64)],
    };
    let (state, command) = exchange_retaining_command(
        &mut client,
        &instance,
        &key(1),
        &policy,
        Some(&"f".repeat(64)),
        MonotonicOracleCommandV1::ProtectedSign(request),
        &mut None,
    )
    .unwrap();
    assert_eq!(state.checkpoint, initial);
    let MonotonicOracleCommandV1::ProtectedSign(original) = command else {
        panic!("expected retained ProtectedSign");
    };
    assert_eq!(original.preimage.as_ptr(), preimage_ptr);
    assert_eq!(
        original.as_ref() as *const ProtectedEndpointSigningRequestV1,
        request_ptr
    );
    assert!(state.protected_signature.is_none());
    peer.join().unwrap();
}

#[test]
fn paid_oracle_outbound_admits_every_byte_before_real_socket_writes() {
    use oasis7_formal_protocol::controlled_authority::formal::{
        FormalError,
        bounded_context::{FormalBoundedContextV1 as Context, FormalBoundedWorkV1 as Work},
    };
    use oasis7_proto::memory_budget::MemoryBudget;
    struct ObservedSocket<'a> {
        socket: TcpStream,
        memory: &'a MemoryBudget,
        writes: Vec<(usize, usize)>,
    }
    impl Write for ObservedSocket<'_> {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.writes.push((bytes.len(), self.memory.used()));
            self.socket.write(bytes)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            self.socket.flush()
        }
    }

    let (instance, _, request) = protected_request();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let lease = "f".repeat(64);
    let cases = [
        (1 << 20, 1 << 20, false, None),
        (
            0,
            1 << 20,
            false,
            Some("protected oracle request admission"),
        ),
        (1 << 20, 4, false, Some("bounded archive read bytes")),
        (
            1 << 20,
            1 << 20,
            true,
            Some("bounded archive read cancelled"),
        ),
        // The successful encoding fixes the amount needed for both writes.
        (1 << 20, 0, false, Some("bounded archive read bytes")),
    ];
    let mut success_debit = 0;
    for (capacity, bytes, cancel_final_wire, expected_error) in cases {
        let bytes = if bytes == 0 { success_debit - 1 } else { bytes };
        let memory = MemoryBudget::new(capacity, 0).unwrap();
        let work = Work::new(1 << 20, bytes).unwrap();
        let mut client = ObservedSocket {
            socket: connect_oracle(&listener.local_addr().unwrap(), Duration::from_secs(3))
                .unwrap(),
            memory: &memory,
            writes: Vec::new(),
        };
        let (mut peer, _) = listener.accept().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let mut encodes = 0;
        let mut was_child = false;
        let mut stop = || {
            let active = work.is_child_active();
            if active && !was_child {
                encodes += 1;
            }
            was_child = active;
            cancel_final_wire && encodes == 2
        };
        let mut ctx = Context::new(&memory, &work, &mut stop);
        let result = request_wire::send(
            &mut client,
            &instance,
            &key(1),
            Some(&lease),
            MonotonicOracleCommandV1::ProtectedSign(request.clone()),
            Some(ProtectedOracleRequestWorkV1::borrow(&mut ctx)),
        );
        client.socket.shutdown(std::net::Shutdown::Write).unwrap();
        let mut observed = Vec::new();
        peer.read_to_end(&mut observed).unwrap();
        if let Some(message) = expected_error {
            assert!(
                matches!(result, Err(request_wire::Error::Budget(FormalError::Invalid(ref why))) if why == message)
            );
            assert!(observed.is_empty() && client.writes.is_empty());
        } else {
            let sent = result.unwrap();
            let wire = serde_cbor::to_vec(&sent.request).unwrap();
            assert_eq!(observed[..4], (wire.len() as u32).to_be_bytes());
            assert_eq!(observed[4..], wire);
            assert_eq!(sent.request.body.lease.as_ref(), Some(&lease));
            assert_eq!(sent.request.body.instance, instance);
            assert!(
                matches!(&sent.request.body.command, MonotonicOracleCommandV1::ProtectedSign(owned) if owned == &request)
            );
            assert_eq!(sent.digest, hash_value(&sent.request.body).unwrap());
            assert_eq!(
                sent.request.signature,
                sign(REQUEST, &sent.request.body, &key(1)).unwrap()
            );
            verify(
                REQUEST,
                &sent.request.body,
                &sent.request.signature,
                &public(1),
            )
            .unwrap();
            assert_eq!(encodes, 2);
            assert!(memory.used() > 0);
            assert_eq!(client.writes[0].0, 4);
            assert!(client.writes.len() >= 2);
            assert!(
                client
                    .writes
                    .iter()
                    .all(|(_, reserved)| *reserved >= memory.used() + wire.len())
            );
            success_debit = bytes - work.remaining_read_bytes();
            assert!(success_debit > wire.len() as u64);
        }
        assert_eq!(memory.used(), 0);
        assert!(!work.is_child_active());
    }
}

#[test]
fn decoded_oracle_reply_preserves_original_wire_error_and_precedes_hinted_allocation() {
    use oasis7_formal_protocol::controlled_authority::formal::{
        FormalError,
        bounded_context::{FormalBoundedContextV1 as Context, FormalBoundedWorkV1 as Work},
    };
    use oasis7_proto::memory_budget::{MemoryBudget, MemoryReservation};
    struct Caller<'a> {
        ctx: Context<'a>,
        failure: Option<FormalError>,
    }
    impl ProtectedOracleReplyBudgetV1 for Caller<'_> {
        fn request_work(&mut self) -> Option<ProtectedOracleRequestWorkV1<'_>> {
            Some(ProtectedOracleRequestWorkV1::borrow(&mut self.ctx))
        }
        fn reject_request(&mut self, error: FormalError) -> FencingError {
            self.failure = Some(error);
            FencingError::FencingUnproven
        }
        fn reserve_frame(&mut self, _: usize) -> Result<MemoryReservation, FencingError> {
            unreachable!("this test begins with an existing TCP frame")
        }
        fn charge_io(&mut self, bytes: usize) -> Result<(), FencingError> {
            self.ctx
                .charge(1, bytes as u64)
                .map_err(|error| self.reject_request(error))
        }
    }
    let (instance, initial, request) = protected_request();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut client =
        connect_oracle(&listener.local_addr().unwrap(), Duration::from_secs(3)).unwrap();
    let (mut peer, _) = listener.accept().unwrap();
    request_wire::send(
        &mut client,
        &instance,
        &key(1),
        None,
        MonotonicOracleCommandV1::ProtectedSign(request),
        None,
    )
    .unwrap();
    let signed = receive(&mut peer);
    reply(&mut peer, &signed, &initial, None, false);
    let mut length = [0; 4];
    client.read_exact(&mut length).unwrap();
    let mut raw = vec![0; u32::from_be_bytes(length) as usize];
    client.read_exact(&mut raw).unwrap();

    let work = Work::new(1_000_000, 1 << 26).unwrap();
    let parse = |wire: &[u8], memory: &MemoryBudget| {
        let mut stop = || false;
        let mut caller = Caller {
            ctx: Context::new(memory, &work, &mut stop),
            failure: None,
        };
        let output = decoded_reply::decode(wire, &mut Some(&mut caller));
        (output, caller.failure)
    };
    let pool = MemoryBudget::new(1 << 20, 0).unwrap();
    let (decoded, cause) = parse(&raw, &pool);
    let original = decoded.unwrap();
    assert!(cause.is_none());
    assert_eq!(serde_cbor::to_vec(&original.signed).unwrap(), raw);
    let needed = pool.used();
    assert!(needed > raw.len());
    let retained = decoded_reply::State::authenticated(original);
    assert_eq!(retained.checkpoint, initial);
    assert_eq!(pool.used(), needed);
    drop(retained);
    assert_eq!(pool.used(), 0);
    let short = MemoryBudget::new(needed - 1, 0).unwrap();
    let expected = FormalError::Invalid("protected Oracle decoded reply admission".into());
    let (refused, cause) = parse(&raw, &short);
    assert_eq!(refused.unwrap_err(), FencingError::FencingUnproven);
    assert_eq!(cause, Some(expected.clone()));
    assert_eq!(short.used(), 0);
    let exact = MemoryBudget::new(needed, 0).unwrap();
    drop(parse(&raw, &exact).0.unwrap());
    assert_eq!(exact.used(), 0);

    let mut huge = vec![0xa1];
    huge.extend(serde_cbor::to_vec(&"body").unwrap());
    huge.push(0xa1);
    huge.extend(serde_cbor::to_vec(&"native_checkpoint_bytes").unwrap());
    huge.extend([0x9a, 0x00, 0x40, 0x00, 0x00]); // Declares four MiB in a short prefix.
    let incomplete = [0x85, 0x83, 0x00];
    // An incomplete enclosing sequence can hide child hints from the probe.
    assert_eq!(parse(&incomplete, &pool).1, Some(expected.clone()));
    assert_eq!(parse(&huge, &pool).1, Some(expected));
    let wide = MemoryBudget::new(8 << 20, 0).unwrap();
    let mut trailing = raw.clone();
    trailing.push(0);
    let mut duplicate = vec![0xa2];
    for _ in 0..2 {
        duplicate.extend(serde_cbor::to_vec(&"signature").unwrap());
        duplicate.extend(serde_cbor::to_vec(&"00").unwrap());
    }
    for problem in [
        &huge[..],
        &incomplete[..],
        &trailing[..],
        &duplicate[..],
        &raw[..raw.len() - 1],
        b"\xa1\x63bad\x00",
    ] {
        let old = decoded_reply::decode(problem, &mut None).unwrap_err();
        let (paid, cause) = parse(problem, &wide);
        assert_eq!(paid.unwrap_err(), old);
        assert_eq!(cause, None);
        assert_eq!(wide.used(), 0);
    }
    for (wire, valid) in [(&raw, true), (&trailing, false)] {
        let mut stop = || wide.used() > 0;
        let mut caller = Caller {
            ctx: Context::new(&wide, &work, &mut stop),
            failure: None,
        };
        let error = decoded_reply::decode(wire, &mut Some(&mut caller)).unwrap_err();
        if valid {
            assert_eq!(error, FencingError::FencingUnproven);
            assert_eq!(
                caller.failure,
                Some(FormalError::Invalid(
                    "bounded archive read cancelled".into()
                ))
            );
        } else {
            assert_eq!(error, decoded_reply::decode(wire, &mut None).unwrap_err());
            assert!(caller.failure.is_none());
        }
        assert_eq!(wide.used(), 0);
    }
    assert!(!work.is_child_active());
}

fn assert_remote_lease_failure_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}
