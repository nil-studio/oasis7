use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use ed25519_dalek::{Signer, SigningKey};
use oasis7_bft_protocol::{BftBlockV1, BftScopeV1, BftVotePhaseV1, BftVoteValueV1};
use oasis7_consensus_tendermint::tendermint_v1::{
    BftConsensusActionV1, BftConsensusMachineV1, BftHeightProposerScheduleV1,
    BftSigningJournalEventV1, BftSigningJournalV1, BftTimeoutsV1, BftValidatorV1,
    verify_commit_certificate_token_v1,
};

use super::backend::{BftSignerBackendSnapshotV1, BftSignerBackendV1};
use super::binding::{BftSignerBindingV1, BftSignerError, BftSignerTrustV1};
use super::client::{BftSignerLeaseV1, BftSignerProviderV1, RemoteBftSignerProviderV1};
use super::service::{BftSignerServiceV1, SoftwareBftSigningKeyV1};
use super::validation::{BftProtectedCheckpointV1, BftSignerCandidateV1, BftSignerStateV1};
use super::wire::{
    BFT_REQUEST_DOMAIN_V1, BftSignerCommandV1, BftSignerReplyKindV1, BftSignerRequestBodyV1,
    SignedBftSignerReplyV1, SignedBftSignerRequestV1, decode_bounded, encode_bounded, framed_cbor,
};

#[path = "acquire_race_tests.rs"]
mod acquire_race_tests;
#[path = "cas_poison_tests.rs"]
mod cas_poison_tests;
#[path = "protected_time_cache_tests.rs"]
mod protected_time_cache_tests;
#[path = "tcp_service_fixture.rs"]
mod tcp_service_fixture;
use tcp_service_fixture::TcpServiceServer;

struct MemoryLedger {
    state: BftSignerStateV1,
    binding_digest: String,
    lease_generation: u64,
    lease_token_digest: String,
    protected_time_floor_ms: i64,
    now_ms: i64,
    read_for_lease_calls: usize,
    fail_next_release: bool,
    corrupt_next_acquire_snapshot: bool,
    corrupt_next_cas_snapshot: bool,
    mutate_next_read_snapshot_without_digest: bool,
    next_cas_snapshot_floor_override_ms: Option<i64>,
}

struct AcquirePause {
    entered: Sender<()>,
    resume: Receiver<()>,
}

#[derive(Clone)]
struct MemoryBackend(Arc<Mutex<MemoryLedger>>, Arc<Mutex<Option<AcquirePause>>>);

impl MemoryBackend {
    fn provision(binding: &BftSignerBindingV1) -> Result<Self, BftSignerError> {
        Ok(Self(
            Arc::new(Mutex::new(MemoryLedger {
                state: BftSignerStateV1::genesis(binding)?,
                binding_digest: binding.digest()?,
                lease_generation: 0,
                lease_token_digest: String::new(),
                protected_time_floor_ms: 0,
                now_ms: 100,
                read_for_lease_calls: 0,
                fail_next_release: false,
                corrupt_next_acquire_snapshot: false,
                corrupt_next_cas_snapshot: false,
                mutate_next_read_snapshot_without_digest: false,
                next_cas_snapshot_floor_override_ms: None,
            })),
            Arc::new(Mutex::new(None)),
        ))
    }

    fn pause_next_acquire(&self) -> (Receiver<()>, Sender<()>) {
        let (entered, entered_rx) = mpsc::channel();
        let (resume_tx, resume) = mpsc::channel();
        *self.1.lock().expect("acquire pause lock") = Some(AcquirePause { entered, resume });
        (entered_rx, resume_tx)
    }

    fn snapshot(ledger: &MemoryLedger) -> BftSignerBackendSnapshotV1 {
        BftSignerBackendSnapshotV1 {
            state: ledger.state.clone(),
            lease_generation: ledger.lease_generation,
            lease_token_digest: ledger.lease_token_digest.clone(),
            protected_time_floor_ms: ledger.protected_time_floor_ms,
        }
    }

    fn require_lease(
        ledger: &MemoryLedger,
        generation: u64,
        token_digest: &str,
    ) -> Result<(), BftSignerError> {
        if ledger.lease_generation != generation || ledger.lease_token_digest != token_digest {
            return Err(BftSignerError("stale test lease".into()));
        }
        Ok(())
    }
}

impl BftSignerBackendV1 for MemoryBackend {
    fn load_provisioned(
        &mut self,
        binding_digest: &str,
    ) -> Result<BftSignerBackendSnapshotV1, BftSignerError> {
        let ledger = self.0.lock().map_err(|_| BftSignerError("lock".into()))?;
        if ledger.binding_digest != binding_digest {
            return Err(BftSignerError("wrong binding".into()));
        }
        Ok(Self::snapshot(&ledger))
    }

    fn acquire_lease(
        &mut self,
        binding_digest: &str,
        expected_generation: u64,
        new_lease_token_digest: &str,
    ) -> Result<BftSignerBackendSnapshotV1, BftSignerError> {
        if let Some(pause) = self
            .1
            .lock()
            .map_err(|_| BftSignerError("pause lock".into()))?
            .take()
        {
            pause
                .entered
                .send(())
                .map_err(|_| BftSignerError("test acquire pause receiver closed".into()))?;
            pause
                .resume
                .recv()
                .map_err(|_| BftSignerError("test acquire pause was not resumed".into()))?;
        }
        let mut ledger = self.0.lock().map_err(|_| BftSignerError("lock".into()))?;
        if ledger.binding_digest != binding_digest || ledger.lease_generation != expected_generation
        {
            return Err(BftSignerError("wrong binding".into()));
        }
        ledger.lease_generation = ledger
            .lease_generation
            .checked_add(1)
            .ok_or_else(|| BftSignerError("lease generation overflow".into()))?;
        ledger.lease_token_digest = new_lease_token_digest.to_string();
        let mut snapshot = Self::snapshot(&ledger);
        if ledger.corrupt_next_acquire_snapshot {
            ledger.corrupt_next_acquire_snapshot = false;
            snapshot.state.state_digest = "00".repeat(32);
        }
        Ok(snapshot)
    }

    fn release_lease(
        &mut self,
        expected_generation: u64,
        expected_lease_token_digest: &str,
    ) -> Result<BftSignerBackendSnapshotV1, BftSignerError> {
        let mut ledger = self.0.lock().map_err(|_| BftSignerError("lock".into()))?;
        if ledger.fail_next_release {
            ledger.fail_next_release = false;
            return Err(BftSignerError("simulated uncertain release".into()));
        }
        if ledger.lease_generation > expected_generation
            && ledger.lease_token_digest != expected_lease_token_digest
        {
            return Ok(Self::snapshot(&ledger));
        }
        if ledger.lease_generation != expected_generation
            || ledger.lease_token_digest != expected_lease_token_digest
        {
            return Err(BftSignerError("release lease mismatch".into()));
        }
        ledger.lease_generation = ledger
            .lease_generation
            .checked_add(1)
            .ok_or_else(|| BftSignerError("lease generation overflow".into()))?;
        ledger.lease_token_digest.clear();
        Ok(Self::snapshot(&ledger))
    }

    fn read_for_lease(
        &mut self,
        lease_generation: u64,
        lease_token_digest: &str,
    ) -> Result<BftSignerBackendSnapshotV1, BftSignerError> {
        let mut ledger = self.0.lock().map_err(|_| BftSignerError("lock".into()))?;
        Self::require_lease(&ledger, lease_generation, lease_token_digest)?;
        ledger.read_for_lease_calls = ledger
            .read_for_lease_calls
            .checked_add(1)
            .ok_or_else(|| BftSignerError("test read counter overflow".into()))?;
        let mut snapshot = Self::snapshot(&ledger);
        if ledger.mutate_next_read_snapshot_without_digest {
            ledger.mutate_next_read_snapshot_without_digest = false;
            snapshot.state.journal.height_started_at_ms = Some(
                snapshot
                    .state
                    .journal
                    .height_started_at_ms
                    .unwrap_or(0)
                    .saturating_add(1),
            );
        }
        Ok(snapshot)
    }

    fn protected_time_ms(
        &mut self,
        lease_generation: u64,
        lease_token_digest: &str,
    ) -> Result<i64, BftSignerError> {
        let mut ledger = self.0.lock().map_err(|_| BftSignerError("lock".into()))?;
        Self::require_lease(&ledger, lease_generation, lease_token_digest)?;
        ledger.now_ms = ledger
            .now_ms
            .checked_add(1)
            .ok_or_else(|| BftSignerError("test clock overflow".into()))?;
        if ledger.now_ms < ledger.protected_time_floor_ms {
            return Err(BftSignerError("test clock rollback".into()));
        }
        ledger.protected_time_floor_ms = ledger.now_ms;
        Ok(ledger.now_ms)
    }

    fn compare_and_swap(
        &mut self,
        lease_generation: u64,
        lease_token_digest: &str,
        expected_revision: u64,
        expected_state_digest: &str,
        minimum_event_time_ms: Option<i64>,
        next_state: BftSignerStateV1,
    ) -> Result<BftSignerBackendSnapshotV1, BftSignerError> {
        let mut ledger = self.0.lock().map_err(|_| BftSignerError("lock".into()))?;
        Self::require_lease(&ledger, lease_generation, lease_token_digest)?;
        if ledger.state.revision != expected_revision
            || ledger.state.state_digest != expected_state_digest
            || next_state.revision != expected_revision + 1
        {
            return Err(BftSignerError("test CAS mismatch".into()));
        }
        ledger.now_ms = ledger
            .now_ms
            .checked_add(1)
            .ok_or_else(|| BftSignerError("test clock overflow".into()))?;
        if ledger.now_ms < ledger.protected_time_floor_ms
            || minimum_event_time_ms.is_some_and(|time| time > ledger.now_ms)
        {
            return Err(BftSignerError("test clock fence".into()));
        }
        ledger.protected_time_floor_ms = ledger.now_ms.max(minimum_event_time_ms.unwrap_or(0));
        ledger.state = next_state;
        let mut snapshot = Self::snapshot(&ledger);
        if ledger.corrupt_next_cas_snapshot {
            ledger.corrupt_next_cas_snapshot = false;
            snapshot.state.state_digest = "00".repeat(32);
        }
        if let Some(floor) = ledger.next_cas_snapshot_floor_override_ms.take() {
            snapshot.protected_time_floor_ms = floor;
        }
        Ok(snapshot)
    }
}

fn raw_signed_request(
    binding: &BftSignerBindingV1,
    key: &SigningKey,
    challenge: &str,
    command: BftSignerCommandV1,
) -> Vec<u8> {
    let body = BftSignerRequestBodyV1 {
        schema_version: 1,
        binding_digest: binding.digest().expect("binding digest"),
        challenge: challenge.to_string(),
        lease: None,
        command,
    };
    let preimage = framed_cbor(BFT_REQUEST_DOMAIN_V1, &body, usize::MAX)
        .expect("encode signed request preimage");
    let request = SignedBftSignerRequestV1 {
        body,
        authentication_public_key: hex::encode(key.verifying_key().to_bytes()),
        signature_hex: hex::encode(key.sign(&preimage).to_bytes()),
    };
    encode_bounded(&request).expect("encode signed request")
}

fn exchange_raw(
    stream: &mut TcpStream,
    frame: &[u8],
) -> Result<SignedBftSignerReplyV1, BftSignerError> {
    let frame_len = u32::try_from(frame.len())
        .map_err(|_| BftSignerError("test request frame length".into()))?;
    stream
        .write_all(&frame_len.to_be_bytes())
        .and_then(|_| stream.write_all(frame))
        .map_err(|error| BftSignerError(format!("test request write: {error}")))?;
    let mut length = [0; 4];
    stream
        .read_exact(&mut length)
        .map_err(|error| BftSignerError(format!("test response header: {error}")))?;
    let response_len = usize::try_from(u32::from_be_bytes(length))
        .map_err(|_| BftSignerError("test response length".into()))?;
    if response_len == 0 || response_len > super::validation::BFT_SIGNER_MAX_FRAME_BYTES_V1 {
        return Err(BftSignerError("test response frame bound".into()));
    }
    let mut response = vec![0; response_len];
    stream
        .read_exact(&mut response)
        .map_err(|error| BftSignerError(format!("test response body: {error}")))?;
    decode_bounded(&response)
}

struct DropReplyTransport {
    stream: TcpStream,
    drop_next_reply: Arc<AtomicBool>,
}

impl Read for DropReplyTransport {
    fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        self.stream.read(bytes)
    }
}

impl Write for DropReplyTransport {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if self.drop_next_reply.swap(false, Ordering::SeqCst) {
            let _ = self.stream.shutdown(std::net::Shutdown::Both);
            return Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "test drops provider reply",
            ));
        }
        self.stream.write(bytes)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.stream.flush()
    }
}

struct Fixture {
    binding: BftSignerBindingV1,
    requester_key: SigningKey,
    provider_key: SigningKey,
    validator_key: SigningKey,
    backend: MemoryBackend,
    server: TcpServiceServer,
}

impl Fixture {
    fn new() -> Self {
        let validator_key = SigningKey::from_bytes(&[7; 32]);
        let requester_key = SigningKey::from_bytes(&[8; 32]);
        let provider_key = SigningKey::from_bytes(&[9; 32]);
        let scope = BftScopeV1 {
            world_id: "protected-world".into(),
            chain_id: "protected-chain".into(),
            genesis_hash: "11".repeat(32),
        };
        let binding = BftSignerBindingV1 {
            schema_version: 1,
            scope,
            authority_epoch: 1,
            validators: vec![BftValidatorV1 {
                validator_id: "validator-a".into(),
                public_key_hex: hex::encode(validator_key.verifying_key().to_bytes()),
                voting_power: 1,
            }],
            local_validator_id: "validator-a".into(),
            local_signing_public_key: hex::encode(validator_key.verifying_key().to_bytes()),
            timeouts: BftTimeoutsV1 {
                propose_ms: 100,
                prevote_ms: 100,
                precommit_ms: 100,
                round_delta_ms: 10,
            },
            operator_instance_id: "test-provider-1".into(),
            requester_auth_public_key: hex::encode(requester_key.verifying_key().to_bytes()),
        };
        let backend = MemoryBackend::provision(&binding).expect("provision test fixture");
        let service = Arc::new(
            BftSignerServiceV1::open(
                binding.clone(),
                Box::new(SoftwareBftSigningKeyV1::new(provider_key.clone())),
                Box::new(SoftwareBftSigningKeyV1::new(validator_key.clone())),
                Box::new(backend.clone()),
            )
            .expect("open provisioned service"),
        );
        let server = TcpServiceServer::start(service);
        Self {
            binding,
            requester_key,
            provider_key,
            validator_key,
            backend,
            server,
        }
    }

    fn provider(&self) -> RemoteBftSignerProviderV1 {
        let trust = BftSignerTrustV1 {
            schema_version: 1,
            provider_public_key: hex::encode(self.provider_key.verifying_key().to_bytes()),
            binding_digest: self.binding.digest().expect("binding digest"),
        };
        RemoteBftSignerProviderV1::new(
            self.server.address,
            Duration::from_secs(2),
            self.binding.clone(),
            self.requester_key.clone(),
            trust,
        )
        .expect("construct remote signer client")
    }

    fn reopened_service(&self) -> Arc<BftSignerServiceV1> {
        Arc::new(
            BftSignerServiceV1::open(
                self.binding.clone(),
                Box::new(SoftwareBftSigningKeyV1::new(self.provider_key.clone())),
                Box::new(SoftwareBftSigningKeyV1::new(self.validator_key.clone())),
                Box::new(self.backend.clone()),
            )
            .expect("reopen provisioned service on same backend"),
        )
    }
}

fn acquire_started(
    fixture: &Fixture,
) -> (Box<dyn BftSignerLeaseV1>, BftProtectedCheckpointV1, i64) {
    let provider = fixture.provider();
    let mut lease = provider
        .acquire(&fixture.binding)
        .expect("acquire test lease");
    let genesis = lease.checkpoint().expect("read test genesis");
    let checkpoint = lease
        .start_height_timer(genesis.state.revision)
        .expect("start provider-controlled timer");
    let started_at = checkpoint
        .state
        .journal
        .height_started_at_ms
        .expect("height timer persisted");
    (lease, checkpoint, started_at)
}

fn last_event_time(checkpoint: &BftProtectedCheckpointV1) -> i64 {
    checkpoint
        .state
        .journal
        .events()
        .last()
        .map(BftSigningJournalEventV1::event_time_ms)
        .expect("journal has an event")
}

#[test]
fn captured_prepare_acquire_pair_cannot_replay_across_connection_or_service_restart() {
    let fixture = Fixture::new();
    let prepare_frame = raw_signed_request(
        &fixture.binding,
        &fixture.requester_key,
        &"11".repeat(32),
        BftSignerCommandV1::PrepareAcquire {
            binding: Box::new(fixture.binding.clone()),
        },
    );
    let mut first_stream = TcpStream::connect(fixture.server.address).expect("first connection");
    first_stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .expect("read timeout");
    let prepared = exchange_raw(&mut first_stream, &prepare_frame).expect("prepare response");
    let (expected_generation, old_prepare_nonce) = match &prepared.body.result {
        BftSignerReplyKindV1::Prepared {
            expected_generation,
            prepare_nonce,
        } => (*expected_generation, prepare_nonce.clone()),
        result => panic!("expected PrepareAcquire response, got {result:?}"),
    };
    assert_eq!(expected_generation, 0);
    assert!(prepared.body.state.is_none());

    let acquire_frame = raw_signed_request(
        &fixture.binding,
        &fixture.requester_key,
        &"22".repeat(32),
        BftSignerCommandV1::Acquire {
            binding: Box::new(fixture.binding.clone()),
            expected_generation,
            prepare_nonce: old_prepare_nonce.clone(),
        },
    );
    let acquired = exchange_raw(&mut first_stream, &acquire_frame).expect("acquire response");
    assert!(matches!(
        acquired.body.result,
        BftSignerReplyKindV1::Acquired
    ));
    assert_eq!(acquired.body.lease_generation, 1);
    assert!(acquired.body.lease_token.is_some());
    drop(first_stream);
    wait_for_generation(&fixture.backend, 2);

    // Reopening the service retains the same backend generation. Replaying
    // only the old Acquire has no session-local Prepare state.
    let reopened_service = fixture.reopened_service();
    let reopened_server = TcpServiceServer::start(reopened_service);
    let mut acquire_only = TcpStream::connect(reopened_server.address).expect("new connection");
    acquire_only
        .set_read_timeout(Some(Duration::from_secs(2)))
        .expect("read timeout");
    let rejected = exchange_raw(&mut acquire_only, &acquire_frame).expect("replayed acquire");
    assert!(matches!(
        rejected.body.result,
        BftSignerReplyKindV1::Rejected { .. }
    ));
    drop(acquire_only);

    // Replaying the old signed pair also fails: the new connection's server
    // generated one-use nonce differs from the captured response.
    let mut replay_stream = TcpStream::connect(reopened_server.address).expect("replay connection");
    replay_stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .expect("read timeout");
    let replay_prepared =
        exchange_raw(&mut replay_stream, &prepare_frame).expect("replayed prepare");
    let BftSignerReplyKindV1::Prepared { prepare_nonce, .. } = replay_prepared.body.result else {
        panic!("expected new prepared session nonce");
    };
    assert_ne!(prepare_nonce, old_prepare_nonce);
    let rejected = exchange_raw(&mut replay_stream, &acquire_frame).expect("old acquire frame");
    assert!(matches!(
        rejected.body.result,
        BftSignerReplyKindV1::Rejected { .. }
    ));
    drop(replay_stream);

    let ledger = fixture.backend.0.lock().expect("test backend lock");
    assert_eq!(ledger.lease_generation, 2);
    assert!(ledger.lease_token_digest.is_empty());
}

#[test]
fn uncertain_connection_release_poisons_service_before_another_acquire() {
    let fixture = Fixture::new();
    let provider = fixture.provider();
    let lease = provider.acquire(&fixture.binding).expect("first lease");
    fixture
        .backend
        .0
        .lock()
        .expect("test backend lock")
        .fail_next_release = true;
    drop(lease);

    for _ in 0..200 {
        if !fixture
            .backend
            .0
            .lock()
            .expect("test backend lock")
            .fail_next_release
        {
            break;
        }
        thread::sleep(Duration::from_millis(2));
    }
    assert_protected_bft_signer_err(
        provider.acquire(&fixture.binding),
        "a release with unknown durability must poison the service",
    );
    let ledger = fixture.backend.0.lock().expect("test backend lock");
    assert_eq!(ledger.lease_generation, 1);
    assert!(!ledger.lease_token_digest.is_empty());
}

fn wait_for_generation(backend: &MemoryBackend, expected: u64) {
    for _ in 0..200 {
        if backend
            .0
            .lock()
            .expect("test backend lock")
            .lease_generation
            == expected
        {
            return;
        }
        thread::sleep(Duration::from_millis(2));
    }
    panic!("provider generation did not reach {expected}");
}

#[test]
fn remote_tcp_clock_is_fresh_without_journal_revision_and_new_lease_fences_old_client() {
    let fixture = Fixture::new();
    let provider = fixture.provider();
    let mut old_lease = provider.acquire(&fixture.binding).expect("first lease");
    let initial = old_lease.checkpoint().expect("initial checkpoint");
    assert_eq!(initial.state.revision, 0);
    let time = old_lease
        .protected_time_ms()
        .expect("protected clock sample");
    assert!(time > 0);
    let after_clock = old_lease.checkpoint().expect("checkpoint after clock");
    assert_eq!(after_clock.state.revision, initial.state.revision);
    assert_eq!(after_clock.state.state_digest, initial.state.state_digest);

    let mut new_lease = provider.acquire(&fixture.binding).expect("second lease");
    assert_protected_bft_signer_err(old_lease.checkpoint(), "older lease must be fenced");
    drop(old_lease);
    let current = new_lease.checkpoint().expect("new lease checkpoint");
    assert_eq!(current.state, initial.state);
    let ledger = fixture.backend.0.lock().expect("test backend lock");
    assert_eq!(ledger.lease_generation, 2);
    assert!(!ledger.lease_token_digest.is_empty());
}

#[path = "recovery_and_lease_tests.rs"]
mod recovery_and_lease_tests;

fn assert_protected_bft_signer_err<T>(result: Result<T, BftSignerError>, context: &str) {
    let Err(err) = result else {
        panic!("expected BftSignerError ({context}), got Ok");
    };
    assert!(!err.0.is_empty(), "{context}: empty BftSignerError message");
}
