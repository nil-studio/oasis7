use super::*;
use crate::controlled_authority::formal::coordinator::FormalDurabilityEndpoint;
use crate::controlled_authority::formal::crypto::invalid;
use crate::controlled_authority::formal::endpoint::{
    FormalArchiveReadWorkV1 as ReadWork, RpcReadBudget,
};
use ed25519_dalek::Signer;
use std::{
    io::{Read, Write},
    net::{SocketAddr, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::Duration,
};

#[path = "endpoint_rpc_read_test_server.rs"]
mod owned_server;
use owned_server::{OwnedRpcServer, RPC_TIMEOUT};
#[path = "endpoint_rpc_checkpoint_tests.rs"]
mod checkpoint_tests;

struct CountingProvider {
    inner: Arc<dyn fencing::MonotonicEndpointProvider>,
    acquisitions: Arc<AtomicUsize>,
    signatures: Arc<AtomicUsize>,
}

struct CountingGuard {
    inner: Box<dyn fencing::MonotonicEndpointGuard>,
    signatures: Arc<AtomicUsize>,
}

impl fencing::MonotonicEndpointGuard for CountingGuard {
    fn sign_endpoint(
        &mut self,
        request: fencing::ProtectedEndpointSigningRequestV1,
    ) -> Result<fencing::ProtectedEndpointSignatureV1, fencing::FencingError> {
        if request.purpose == fencing::ProtectedEndpointSignaturePurposeV1::RpcResponse {
            self.signatures.fetch_add(1, Ordering::SeqCst);
        }
        self.inner.sign_endpoint(request)
    }
    fn sign_endpoint_with_reply_budget(
        &mut self,
        request: fencing::ProtectedEndpointSigningRequestV1,
        budget: &mut dyn fencing::ProtectedOracleReplyBudgetV1,
    ) -> Result<fencing::ProtectedEndpointSignatureV1, fencing::FencingError> {
        let rpc = request.purpose == fencing::ProtectedEndpointSignaturePurposeV1::RpcResponse;
        let signed = self
            .inner
            .sign_endpoint_with_reply_budget(request, budget)?;
        if rpc {
            self.signatures.fetch_add(1, Ordering::SeqCst);
        }
        Ok(signed)
    }
    fn protected_native_checkpoint(&self) -> Option<&[u8]> {
        self.inner.protected_native_checkpoint()
    }
    fn durable_set_state(&self) -> Option<&fencing::DurableSetProviderStateV1> {
        self.inner.durable_set_state()
    }
    fn checkpoint(&self) -> &fencing::EndpointCheckpointBindingV1 {
        self.inner.checkpoint()
    }
    fn pending(&self) -> Option<&fencing::CheckpointIntentV1> {
        self.inner.pending()
    }
    fn seal(&self) -> Option<&fencing::EpochSealBodyV1> {
        self.inner.seal()
    }
    fn begin(&mut self, intent: fencing::CheckpointIntentV1) -> Result<(), fencing::FencingError> {
        self.inner.begin(intent)
    }
    fn finish(&mut self) -> Result<(), fencing::FencingError> {
        self.inner.finish()
    }
    fn evidence(&self) -> Result<fencing::MonotonicProviderEvidenceV1, fencing::FencingError> {
        self.inner.evidence()
    }
}

impl fencing::MonotonicEndpointProvider for CountingProvider {
    fn initialize_protected(
        &self,
        instance: &fencing::EndpointInstanceBindingV1,
        registration: fencing::ProtectedEndpointRegistrationV1,
    ) -> Result<Box<dyn fencing::MonotonicEndpointGuard>, fencing::FencingError> {
        self.inner.initialize_protected(instance, registration)
    }

    fn acquire(
        &self,
        instance: &fencing::EndpointInstanceBindingV1,
        checkpoint: &fencing::EndpointCheckpointBindingV1,
    ) -> Result<Box<dyn fencing::MonotonicEndpointGuard>, fencing::FencingError> {
        self.acquisitions.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(CountingGuard {
            inner: self.inner.acquire(instance, checkpoint)?,
            signatures: Arc::clone(&self.signatures),
        }))
    }
}

#[test]
fn prepaid_response_digest_refusal_precedes_protected_rpc_signature() {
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
    // Admit ancestry and HOT originals/copies first. The pinned identities
    // now have their own admission phase before the response digest.
    let checkpoint = endpoint.store.checkpoint_bytes().unwrap();
    let minimum = fixture.authority.definition().world.genesis_head().unwrap();
    let work = ReadWork::new(1_000_000, 1 << 30).unwrap();
    let probe = oasis7_proto::memory_budget::MemoryBudget::new(1 << 20, 0).unwrap();
    let empty = endpoint
        .store
        .minimum_witness_bounded(&minimum, &probe, &work, &mut || false)
        .unwrap();
    assert!(empty.is_empty());
    let ancestry_fee = empty.reserved_bytes() + std::mem::size_of::<Vec<Vec<u8>>>();
    drop(empty);
    assert_eq!(probe.used(), 0);
    let retained = ancestry_fee + 2 * (checkpoint.len() + std::mem::size_of::<Vec<u8>>());
    let world = &endpoint.authority.definition().world;
    let head = &endpoint.store.body.head;
    let binding = &endpoint.store.checkpoint;
    let header_fee = [
        world.world_id.as_str(),
        world.chain_id.as_str(),
        world.genesis_digest.as_str(),
        head.record_id.as_str(),
        binding.commitment.as_str(),
        binding.head.decision_hash.as_str(),
    ]
    .iter()
    .map(|source| source.len())
    .sum::<usize>()
        + 6 * std::mem::size_of::<String>();
    let retained_with_header = retained + header_fee;
    let identity_retained = retained_with_header + 2 * (64 + std::mem::size_of::<String>());
    for limit in [retained_with_header, 1 << 20] {
        let memory = oasis7_proto::memory_budget::MemoryBudget::new(limit, 0).unwrap();
        let mut pressure = None;
        acquisitions.store(0, Ordering::SeqCst);
        signatures.store(0, Ordering::SeqCst);
        let error = {
            let mut stop = || {
                // In the larger pool, exhaust only the remaining workspace
                // after both identity digests are live and their encoder
                // loans have ended. Keep the original response digest test.
                if limit > retained_with_header
                    && pressure.is_none()
                    && !work.is_child_active()
                    && memory.used() == identity_retained
                {
                    pressure = Some(
                        memory
                            .reserve(
                                limit - memory.used(),
                                oasis7_proto::memory_budget::MemoryClass::Ordinary,
                            )
                            .unwrap(),
                    );
                }
                false
            };
            endpoint
                .sign_formal_rpc_response(
                    h(21),
                    h(22),
                    minimum.clone(),
                    Ok(super::super::super::super::transport::Value::Complete),
                    Some(RpcReadBudget::new(&memory, &work, &mut stop)),
                )
                .err()
                .expect("the original pool must refuse before signing")
        };
        if limit == retained_with_header {
            assert_eq!(error, invalid("formal RPC authority validation admission"));
            assert!(pressure.is_none());
        } else {
            assert!(pressure.is_some(), "both paid identity owners must be live");
            assert!(
                matches!(&error, FormalError::Invalid(message)
                    if message.starts_with("formal RPC response body encoding:")),
                "{error:?}"
            );
        }
        assert_eq!(acquisitions.load(Ordering::SeqCst), 1);
        assert_eq!(signatures.load(Ordering::SeqCst), 0);
        drop(pressure);
        assert_eq!(memory.used(), 0);
        assert!(!work.is_child_active());
    }
    assert!(work.remaining_steps() < 1_000_000);
    assert!(work.remaining_read_bytes() < 1 << 30);
}

fn signed_rpc(
    address: SocketAddr,
    authority: &VerifiedAuthorityV1,
    minimum: FormalHeadRefV1,
    command: super::super::super::super::transport::Command,
) -> Result<super::super::super::super::transport::Response, FormalError> {
    use super::super::super::super::transport::{Request, RequestBody};
    use super::super::super::super::{crypto, transport};

    let instance = &authority.definition().primary.instance;
    let body = RequestBody {
        archive_read_grant: None,
        schema_version: 1,
        world: authority.definition().world.clone(),
        authority_id: authority.authority_id()?,
        instance_digest: instance
            .digest()
            .map_err(super::super::super::super::endpoint::fencing_error)?,
        challenge: fencing::fresh_challenge()
            .map_err(super::super::super::super::endpoint::fencing_error)?,
        minimum,
        command,
    };
    let request_digest = crypto::hash("oasis7.formal.endpoint.rpc.request_digest.v1", &body)?;
    let request = Request {
        signature: hex::encode(
            key(4)
                .sign(&crypto::bytes(transport::REQUEST_DOMAIN, &body)?)
                .to_bytes(),
        ),
        body,
    };
    let bytes = serde_cbor::to_vec(&request).map_err(|error| invalid(error.to_string()))?;
    let mut stream = TcpStream::connect_timeout(&address, RPC_TIMEOUT)
        .map_err(|error| invalid(error.to_string()))?;
    stream
        .set_read_timeout(Some(RPC_TIMEOUT))
        .map_err(|error| invalid(error.to_string()))?;
    stream
        .set_write_timeout(Some(RPC_TIMEOUT))
        .map_err(|error| invalid(error.to_string()))?;
    stream
        .write_all(&(bytes.len() as u32).to_be_bytes())
        .and_then(|_| stream.write_all(&bytes))
        .map_err(|error| invalid(error.to_string()))?;
    let mut length = [0; 4];
    stream
        .read_exact(&mut length)
        .map_err(|error| invalid(error.to_string()))?;
    let length = u32::from_be_bytes(length) as usize;
    if length == 0 || length > 64 * 1024 * 1024 {
        return Err(invalid("formal RPC test response frame bound"));
    }
    let mut bytes = vec![0; length];
    stream
        .read_exact(&mut bytes)
        .map_err(|error| invalid(error.to_string()))?;
    let response: transport::Response =
        serde_cbor::from_slice(&bytes).map_err(|error| invalid(error.to_string()))?;
    if response.body.request_digest != request_digest
        || response.body.challenge != request.body.challenge
    {
        return Err(invalid("formal RPC test response request binding"));
    }
    let response_digest = crypto::hash(
        "oasis7.formal.endpoint.rpc.response_body.v1",
        &response.body,
    )?;
    crypto::verify(
        transport::RESPONSE_DOMAIN,
        &response_digest,
        &response.signature,
        &instance.endpoint_public_key,
    )?;
    super::super::super::native_rpc::verify_formal_rpc_checkpoint(
        &response.body,
        authority,
        EndpointRole::Primary,
    )?;
    let protected = response
        .protected_signature
        .as_ref()
        .ok_or(FormalError::FencingUnproven)?;
    let signing = fencing::ProtectedEndpointSigningRequestV1 {
        schema_version: 1,
        instance_digest: instance
            .digest()
            .map_err(super::super::super::super::endpoint::fencing_error)?,
        checkpoint: response.body.checkpoint.clone(),
        challenge: protected.body.challenge.clone(),
        purpose: fencing::ProtectedEndpointSignaturePurposeV1::RpcResponse,
        preimage: crypto::bytes(transport::RESPONSE_DOMAIN, &response_digest)?,
    };
    let signature = fencing::verify_protected_endpoint_signature(
        protected,
        &signing,
        instance,
        &fencing::TrustedFencingPolicyV1 {
            provider_public_key: authority.policy().fencing_provider_public_key.clone(),
            authorized_resource_bindings: authority
                .policy()
                .authorized_fencing_resource_bindings
                .clone(),
        },
    )
    .map_err(super::super::super::super::endpoint::fencing_error)?;
    if signature != response.signature {
        return Err(FormalError::FencingUnproven);
    }
    Ok(response)
}

#[test]
fn signed_read_rpcs_use_one_guard_and_still_verify_minimum_and_sealed_reads() {
    if crate::test_process::run_isolated(
        concat!(
            module_path!(),
            "::signed_read_rpcs_use_one_guard_and_still_verify_minimum_and_sealed_reads"
        ),
        Duration::from_secs(180),
    ) {
        return;
    }
    let fixture = Arc::new(Fixture::new());
    let primary_oracle = Arc::new(Oracle::start(&fixture, EndpointRole::Primary));
    let replica_oracle = Arc::new(Oracle::start(&fixture, EndpointRole::Replica));
    let open = |role, oracle: &Oracle| {
        FileFormalEndpoint::open_protected(
            if role == EndpointRole::Primary {
                &fixture.pdir
            } else {
                &fixture.rdir
            },
            FormalEndpointAuthorizationV1 {
                authority: fixture.authority.clone(),
                original: fixture.authority.clone(),
                recovery: None,
                parent: None,
            },
            role,
            oracle.provider(&fixture),
            None,
        )
        .unwrap()
    };
    let mut coordinator = FormalCoordinator::new(
        open(EndpointRole::Primary, &primary_oracle),
        open(EndpointRole::Replica, &replica_oracle),
        fixture.authority.clone(),
        fixture.authority.clone(),
        None,
        None,
    )
    .unwrap();
    let first = coordinator.submit(fixture.initial.clone()).unwrap();
    let first_commit = verify_formal_qualified(&first, &fixture.authority, None, None).unwrap();
    let (input, material) = fixture.frozen(&first_commit, 33);
    let frozen = coordinator.freeze(input, material).unwrap();
    let second = coordinator.submit(fixture.candidate(&frozen)).unwrap();
    let second_commit =
        verify_formal_qualified(&second, &fixture.authority, Some(&first_commit), None).unwrap();
    drop(coordinator);

    let acquisitions = Arc::new(AtomicUsize::new(0));
    let counting_provider = Arc::new(CountingProvider {
        inner: primary_oracle.provider(&fixture),
        acquisitions: Arc::clone(&acquisitions),
        signatures: Arc::new(AtomicUsize::new(0)),
    });
    let endpoint = FileFormalEndpoint::open_protected(
        &fixture.pdir,
        FormalEndpointAuthorizationV1 {
            authority: fixture.authority.clone(),
            original: fixture.authority.clone(),
            recovery: None,
            parent: None,
        },
        EndpointRole::Primary,
        counting_provider,
        None,
    )
    .unwrap();
    // Immutable path reads do not confer qualification on this descriptor.
    use crate::controlled_authority::formal::business_index::{
        BusinessIndexDeltaV1, BusinessIndexLeafKindV1, BusinessIndexLeafV1, BusinessIndexRootV1,
        metadata_key_digest,
    };
    let business_key = h(7);
    let mut updates = vec![
        BusinessIndexLeafV1 {
            key_digest: metadata_key_digest(),
            kind: BusinessIndexLeafKindV1::CommitMetadata,
            canonical_value: vec![1],
        },
        BusinessIndexLeafV1 {
            key_digest: business_key.clone(),
            kind: BusinessIndexLeafKindV1::Outcome,
            canonical_value: vec![2],
        },
    ];
    updates.sort_by(|a, b| a.key_digest.cmp(&b.key_digest));
    let delta = BusinessIndexDeltaV1::build(
        BusinessIndexRootV1::empty().unwrap(),
        updates,
        &endpoint.store,
    )
    .unwrap();
    endpoint
        .store
        .persist_business_nodes(&delta.node_writes)
        .unwrap();
    let business_root = delta.new;
    acquisitions.store(0, Ordering::SeqCst);
    let head_node_id = endpoint
        .store
        .body
        .head_node
        .as_deref()
        .expect("qualified head has a history node");
    let head_node: super::super::super::store::HistoryNode =
        endpoint.store.get(head_node_id).unwrap();
    let object_id = head_node.entry;
    let object_bytes = endpoint.store.raw_object(&object_id).unwrap().unwrap();
    assert_eq!(blake3::hash(&object_bytes).to_hex().as_str(), object_id);

    let expected_pending = endpoint.store.body.pending.is_some();
    let expected_checkpoint = endpoint.store.checkpoint.clone();
    let mut server = OwnedRpcServer::start_prepaid(
        endpoint,
        (
            primary_oracle.clone(),
            replica_oracle.clone(),
            fixture.clone(),
        ),
        crate::controlled_authority::formal::transport::FormalRpcFrameAdmissionLimitsV1 {
            ordinary_bytes: 512 << 20,
            work_steps: 10_000_000,
            work_bytes: 4 << 30,
        },
    )
    .unwrap();
    let address = server.address;

    // Real protected-signer TCP Query (both signed Recorded and absent):
    // the server must use the same production paid Store Index/five-state
    // reader as #7240, keep its original owner across reply signing/write
    // and return the original wire DTO without granting accepted GEN.
    let recorded = server
        .call("paid_signed_query_hit", || {
            signed_rpc(
                address,
                &fixture.authority,
                first_commit.head(),
                super::super::super::super::transport::Command::Query(
                    fixture.initial.candidate.record.request_digest.clone(),
                ),
            )
        })
        .unwrap();
    assert_eq!(recorded.body.minimum, first_commit.head());
    assert!(recorded.body.head.position > recorded.body.minimum.position);
    assert_eq!(recorded.body.ancestry.len(), 1);
    assert!(matches!(
        recorded.body.result,
        Ok(super::super::super::super::transport::Value::Query(query))
            if matches!(query.as_ref(), FormalQueryOutcomeV1::Recorded(state)
                if matches!(state.as_ref(), FormalRequestStateV1::Qualified { .. }))
    ));
    let absent = server
        .call("paid_signed_query_miss", || {
            signed_rpc(
                address,
                &fixture.authority,
                first_commit.head(),
                super::super::super::super::transport::Command::Query(h(209)),
            )
        })
        .unwrap();
    assert!(absent.body.head.position > absent.body.minimum.position);
    assert_eq!(absent.body.ancestry.len(), 1);
    assert!(matches!(
        absent.body.result,
        Ok(super::super::super::super::transport::Value::Query(query))
            if matches!(*query, FormalQueryOutcomeV1::NotRecorded)
    ));
    // Preserve all existing one-guard counter assertions below, without
    // confusing the two genuine preceding signed Query operations.
    acquisitions.store(0, Ordering::SeqCst);

    // This functional fixture reads and verifies all 257 cold sparse-tree nodes.
    // Give debug-build I/O bounded headroom; this is not a product latency budget.
    // The server transport and cleanup deadlines remain unchanged.
    let mut client = super::super::super::super::transport::RemoteFormalEndpoint::new(
        address,
        Duration::from_secs(15),
        fixture.authority.clone(),
        EndpointRole::Primary,
        key(4),
        first_commit.head(),
    )
    .unwrap();
    assert_eq!(
        server.call("head", || client.head()).unwrap(),
        second_commit.head()
    );
    assert_eq!(acquisitions.swap(0, Ordering::SeqCst), 1);

    let observation = server
        .call("observe_authority", || client.observe_authority())
        .unwrap();
    assert_eq!(observation.head(), &second_commit.head());
    assert_eq!(observation.checkpoint(), &expected_checkpoint);
    assert_eq!(observation.native_request_pending(), expected_pending);
    assert_eq!(
        observation.authority_id(),
        fixture.authority.authority_id().unwrap()
    );
    assert_eq!(
        observation.instance_digest(),
        fixture
            .authority
            .definition()
            .primary
            .instance
            .digest()
            .unwrap()
    );
    assert_eq!(
        observation.epoch_floor(),
        fixture.authority.definition().epoch
    );
    assert_eq!(observation.seal_digest(), None);
    assert_eq!(acquisitions.swap(0, Ordering::SeqCst), 1);
    let next = server
        .call("observe_again", || client.observe_authority())
        .unwrap();
    assert_ne!(observation.challenge(), next.challenge());
    assert!(observation.age() >= next.age());
    assert_eq!(acquisitions.swap(0, Ordering::SeqCst), 1);
    let mut deadline_client = super::super::super::super::transport::RemoteFormalEndpoint::new(
        address,
        Duration::from_secs(15),
        fixture.authority.clone(),
        EndpointRole::Primary,
        key(4),
        first_commit.head(),
    )
    .unwrap();
    server
        .call("deadline_client_seed", || {
            deadline_client.observe_authority()
        })
        .unwrap();
    assert_eq!(acquisitions.swap(0, Ordering::SeqCst), 1);
    deadline_client.set_operation_deadline(std::time::Instant::now());
    assert_endpoint_rpc_read_err(
        &deadline_client.observe_authority(),
        "expired observation must not return its cached predecessor",
    );
    deadline_client.set_operation_deadline(std::time::Instant::now() + Duration::from_secs(15));
    assert_eq!(
        server
            .call("observe_after_deadline", || deadline_client
                .observe_authority())
            .unwrap()
            .head(),
        &second_commit.head()
    );
    assert_eq!(acquisitions.swap(0, Ordering::SeqCst), 1);
    let replay = server
        .call("signed_head", || {
            signed_rpc(
                address,
                &fixture.authority,
                first_commit.head(),
                super::super::super::super::transport::Command::Head,
            )
        })
        .unwrap();
    assert_eq!(acquisitions.swap(0, Ordering::SeqCst), 1);
    let error = replay_observation(&fixture.authority, first_commit.head(), &replay);
    assert!(matches!(error, FormalError::Rollback(_)), "{error:?}");
    let mut tampered = replay;
    tampered.body.provider.statement.epoch_floor += 1;
    let error = replay_observation(&fixture.authority, first_commit.head(), &tampered);
    assert_eq!(
        error,
        FormalError::Invalid("formal signature verification".into())
    );
    // Invalid responses cannot poison the independent healthy endpoint or make
    // a prior observed success stand in for the next authenticated request.
    assert_eq!(
        server
            .call("observe_after_invalid", || client.observe_authority())
            .unwrap()
            .head(),
        &second_commit.head()
    );
    assert_eq!(acquisitions.swap(0, Ordering::SeqCst), 1);

    let chunk_len = object_bytes.len().min(32);
    let chunk = server
        .call("archive_chunk", || {
            client.archive_chunk(&object_id, 0, chunk_len as u32)
        })
        .unwrap()
        .unwrap();
    assert_eq!(chunk.bytes, object_bytes[..chunk_len]);
    assert_eq!(acquisitions.swap(0, Ordering::SeqCst), 1);

    let response = server
        .call("signed_archive_object", || {
            signed_rpc(
                address,
                &fixture.authority,
                first_commit.head(),
                super::super::super::super::transport::Command::ArchiveObject(object_id.clone()),
            )
        })
        .unwrap();
    assert_eq!(response.body.minimum, first_commit.head());
    assert_eq!(response.body.head, second_commit.head());
    assert_eq!(response.body.ancestry.len(), 1);
    assert!(matches!(
        &response.body.result,
        Ok(super::super::super::super::transport::Value::ArchiveObject(Some(bytes)))
            if bytes == &object_bytes
    ));
    assert_eq!(acquisitions.swap(0, Ordering::SeqCst), 1);

    let path = server
        .call("business_index_path", || {
            client.business_index_path(&business_root, &business_key)
        })
        .unwrap();
    assert_eq!(path.nodes.len(), 257);
    assert_eq!(
        path.verify(&business_root, &business_key)
            .unwrap()
            .unwrap()
            .key_digest,
        business_key
    );
    assert_eq!(
        acquisitions.swap(0, Ordering::SeqCst),
        1,
        "one guarded signed RPC for the whole cold path"
    );
    let absent = h(8);
    let absence = server
        .call("business_index_absent", || {
            client.business_index_path(&business_root, &absent)
        })
        .unwrap();
    assert!(absence.verify(&business_root, &absent).unwrap().is_none());
    assert_eq!(acquisitions.swap(0, Ordering::SeqCst), 1);

    let wrong_minimum = FormalHeadRefV1 {
        position: second_commit.head().position,
        record_id: h(244),
    };
    assert_ne!(wrong_minimum, second_commit.head());
    let mut forked_client = super::super::super::super::transport::RemoteFormalEndpoint::new(
        address,
        Duration::from_secs(3),
        fixture.authority.clone(),
        EndpointRole::Primary,
        key(4),
        wrong_minimum,
    )
    .unwrap();
    assert_endpoint_rpc_read_err(
        &server.call("wrong_minimum_head", || forked_client.head()),
        "server .call(\"wrong_minimum_head\", || forked_client.head())",
    );
    assert_eq!(acquisitions.swap(0, Ordering::SeqCst), 1);
    assert_eq!(
        server.call("head", || client.head()).unwrap(),
        second_commit.head()
    );
    assert_eq!(acquisitions.swap(0, Ordering::SeqCst), 1);
    assert!(
        server
            .diagnostics
            .errors
            .lock()
            .unwrap()
            .iter()
            .any(|error| matches!(error, FormalError::Rollback(_)))
    );

    let checkpoint = server.call("checkpoint", || client.checkpoint()).unwrap();
    server
        .call("seal_epoch", || client.seal_epoch(h(245), 2, checkpoint))
        .unwrap();
    acquisitions.store(0, Ordering::SeqCst);
    assert_eq!(
        server.call("head", || client.head()).unwrap(),
        second_commit.head()
    );
    assert_eq!(acquisitions.swap(0, Ordering::SeqCst), 1);
    let sealed = server
        .call("observe_sealed", || client.observe_authority())
        .unwrap();
    assert_eq!(sealed.head(), &second_commit.head());
    assert!(sealed.seal_digest().is_some());
    assert_eq!(acquisitions.swap(0, Ordering::SeqCst), 1);
    let sealed_path = server
        .call("sealed_business_index_path", || {
            client.business_index_path(&business_root, &business_key)
        })
        .unwrap();
    assert_eq!(sealed_path, path);
    assert_eq!(acquisitions.swap(0, Ordering::SeqCst), 1);

    server.finish().unwrap();
    // Join before inspecting worker observations: each Query pays both real
    // walks; guarded Head pays its single walk under the existing guard.
    assert_eq!(
        &server.diagnostics.minimum_reads.lock().unwrap()[..3],
        &[2, 2, 1]
    );
    drop(primary_oracle);
    drop(replica_oracle);
}

#[test]
fn signed_read_rpc_fixture_joins_server_when_client_panics() {
    if crate::test_process::run_isolated(
        concat!(
            module_path!(),
            "::signed_read_rpc_fixture_joins_server_when_client_panics"
        ),
        Duration::from_secs(180),
    ) {
        return;
    }
    let fixture = Arc::new(Fixture::new());
    let endpoint = fixture.endpoint(EndpointRole::Primary);
    let diagnostics = Arc::new(Mutex::new(None));
    let observed = diagnostics.clone();
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let owned = OwnedRpcServer::start(endpoint, fixture.clone()).unwrap();
        *observed.lock().unwrap() = Some(owned.diagnostics.clone());
        // Exercise a real connection with an incomplete frame, then unwind at
        // the client. Its socket closes before the owned server guard drops.
        let mut partial_client = TcpStream::connect_timeout(&owned.address, RPC_TIMEOUT).unwrap();
        partial_client.set_write_timeout(Some(RPC_TIMEOUT)).unwrap();
        partial_client.write_all(&[0]).unwrap();
        panic!("injected client assertion failure");
    }));
    assert_endpoint_rpc_read_err(&outcome, "outcome");
    let diagnostics = diagnostics.lock().unwrap().take().unwrap();
    assert!(
        diagnostics.joined.load(Ordering::Acquire),
        "{}",
        diagnostics.report()
    );
    // The server's actual endpoint lock is released, not just a stop flag. The
    // same owned storage can reopen immediately while the fixture still lives.
    drop(fixture.endpoint(EndpointRole::Primary));
    assert!(fixture.pdir.exists());
}

// Return a genuine previously signed response to a new authenticated request.
// All sockets and worker lifetime are bounded even when an assertion fails.
fn replay_observation(
    authority: &VerifiedAuthorityV1,
    minimum: FormalHeadRefV1,
    response: &super::super::super::super::transport::Response,
) -> FormalError {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let bytes = serde_cbor::to_vec(response).unwrap();
    let server = thread::spawn(move || {
        let deadline = std::time::Instant::now() + RPC_TIMEOUT;
        let mut stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(
                        std::time::Instant::now() < deadline,
                        "replay accept deadline"
                    );
                    thread::sleep(Duration::from_millis(1));
                }
                Err(error) => panic!("replay accept: {error}"),
            }
        };
        stream.set_read_timeout(Some(RPC_TIMEOUT)).unwrap();
        stream.set_write_timeout(Some(RPC_TIMEOUT)).unwrap();
        let mut size = [0; 4];
        stream.read_exact(&mut size).unwrap();
        let size = u32::from_be_bytes(size) as usize;
        assert!(size <= 64 * 1024);
        let mut request = vec![0; size];
        stream.read_exact(&mut request).unwrap();
        stream
            .write_all(&(bytes.len() as u32).to_be_bytes())
            .unwrap();
        stream.write_all(&bytes).unwrap();
    });
    let result = super::super::super::super::transport::RemoteFormalEndpoint::new(
        address,
        RPC_TIMEOUT,
        authority.clone(),
        EndpointRole::Primary,
        key(4),
        minimum,
    )
    .unwrap()
    .observe_authority();
    server.join().unwrap();
    result.unwrap_err()
}

fn assert_endpoint_rpc_read_err<T, E: std::fmt::Debug>(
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
