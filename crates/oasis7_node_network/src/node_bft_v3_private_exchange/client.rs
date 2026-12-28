use super::wire::*;
use super::*;
use oasis7_net::{TRANSPORT_MEMORY_DIRECTION_BYTES, TransportMemoryDirection, TransportMemoryHold};
use std::{
    io::{Seek, Write},
    sync::mpsc,
    thread,
    time::Duration,
};
pub(super) struct ClientCore {
    pub network: Arc<Libp2pNetwork>,
    pub binding: BftSignerBindingV3,
    pub state: Arc<NodeBftPeerExecutionStateV3>,
    pub policy: String,
    pub grant_generation: u64,
    pub timeout: Duration,
    pub alive: Arc<AtomicBool>,
    pub credentials: Option<Arc<dyn NodeBftCommittedReadCredentialsV3>>,
    pub active: Arc<std::sync::atomic::AtomicUsize>,
}
// Conservative scheduling reservation: leave two 2 MiB inbound RPC holds
// available. This is not a measurement or proof of the decoded heap peak.
pub(super) const MATERIAL_ADMISSION_BYTES: usize =
    TRANSPORT_MEMORY_DIRECTION_BYTES - 4 * 1024 * 1024;

pub(super) fn reserve_material(network: &Libp2pNetwork) -> Result<TransportMemoryHold, String> {
    network
        .retain_transport_memory(TransportMemoryDirection::Inbound, MATERIAL_ADMISSION_BYTES)
        .map_err(|_| "private receiver shared material admission exhausted".into())
}

pub(super) struct Reservation {
    active: Arc<std::sync::atomic::AtomicUsize>,
    _material: TransportMemoryHold,
}
impl Drop for Reservation {
    fn drop(&mut self) {
        self.active.fetch_sub(1, Ordering::AcqRel);
    }
}

pub(super) fn reserve_candidate(
    network: &Libp2pNetwork,
    active: &Arc<std::sync::atomic::AtomicUsize>,
) -> Result<Arc<Reservation>, String> {
    let material = reserve_material(network)?;
    active
        .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
            if n < 2 { Some(n + 1) } else { None }
        })
        .map_err(|_| "private fetch global count budget")?;
    Ok(Arc::new(Reservation {
        active: Arc::clone(active),
        _material: material,
    }))
}

pub(super) fn reserve(core: &ClientCore) -> Result<Arc<Reservation>, String> {
    reserve_candidate(&core.network, &core.active)
}
pub(super) struct Fetch {
    pub receiver: Option<mpsc::Receiver<Result<NodeBftPrivateCandidatePackageV3, String>>>,
    pub cancelled: Arc<AtomicBool>,
    pub alive: Arc<AtomicBool>,
    pub deadline: Instant,
    pub reservation: Option<Arc<Reservation>>,
    pub done: bool,
}
impl NodeBftPrivateCandidateFetchV3 for Fetch {
    fn poll(&mut self) -> Result<Option<NodeBftPrivateCandidatePackageV3>, String> {
        if self.done {
            return Err("private fetch already consumed".into());
        }
        if self.cancelled.load(Ordering::Acquire)
            || !self.alive.load(Ordering::Acquire)
            || Instant::now() >= self.deadline
        {
            self.cancel();
            return Err("private original fetch cancelled/deadline".into());
        }
        let received = self
            .receiver
            .as_ref()
            .ok_or("private fetch receiver absent")?
            .try_recv();
        match received {
            Ok(result) => {
                self.done = true;
                self.receiver = None;
                self.reservation = None;
                result.map(Some)
            }
            Err(mpsc::TryRecvError::Empty) => Ok(None),
            Err(_) => {
                self.done = true;
                self.receiver = None;
                self.reservation = None;
                Err("private fetch worker disconnected".into())
            }
        }
    }
    fn hold_for_consumption(&self) -> Option<Box<dyn Send>> {
        self.reservation
            .as_ref()
            .map(|reservation| Box::new(Arc::clone(reservation)) as Box<dyn Send>)
    }
    fn cancel(&mut self) {
        self.cancelled.store(true, Ordering::Release);
        // Discard a queued package before returning our reservation. A still
        // running worker owns its separate Arc until its result is dropped.
        self.receiver = None;
        self.reservation = None;
    }
}
impl Drop for Fetch {
    fn drop(&mut self) {
        self.cancel();
    }
}
fn live(core: &ClientCore, cancel: &AtomicBool, deadline: Instant) -> Result<(), String> {
    if !core.alive.load(Ordering::Acquire)
        || cancel.load(Ordering::Acquire)
        || Instant::now() >= deadline
    {
        return Err("private original fetch cancelled/deadline".into());
    }
    Ok(())
}
fn authorization(
    core: &ClientCore,
    target: &Target,
    value: &BftHeaderValueV3,
    signer: &NodeBftSharedSignerV3,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<NodeBftPrivateReadAuthorizationV3, String> {
    live(core, cancel, deadline)?;
    match target.kind {
        NodeBftPrivateFetchKindV3::PendingCandidate => {
            let view = core
                .state
                .view()?
                .ok_or("private local verified view unavailable")?;
            target.validate_value(value)?;
            value.validate_for_schedule(&view.schedule)?;
            let key = view
                .schedule
                .active_set()
                .validator(&core.binding.local_validator_id)
                .ok_or("private reader is not current active validator")?;
            let body = target.pending_body(
                value,
                key.validator_id.clone(),
                key.public_key_hex.clone(),
                core.policy.clone(),
                core.grant_generation,
            )?;
            // Try-lock polling is cancellable. A held signer mutex never blocks
            // the consensus event loop or silently renews this operation.
            loop {
                live(core, cancel, deadline)?;
                match signer.try_lock() {
                    Ok(mut signer) => {
                        let proof = signer
                            .sign_candidate_read_request(&body)
                            .map_err(|_| "native typed candidate read key proof unavailable")?;
                        live(core, cancel, deadline)?;
                        proof.verify_for(&body, &key.public_key_hex)?;
                        return Ok(NodeBftPrivateReadAuthorizationV3::Pending(Box::new(proof)));
                    }
                    Err(std::sync::TryLockError::WouldBlock) => {
                        thread::sleep(Duration::from_millis(5))
                    }
                    Err(_) => return Err("private read signer poisoned".into()),
                }
            }
        }
        NodeBftPrivateFetchKindV3::CommittedState => {
            let credentials = core
                .credentials
                .as_ref()
                .ok_or("committed private read requires explicit V1 read grant/key credentials")?;
            let grant = credentials.grant();
            let subject = grant.body.node_public_key.clone();
            let preimage = committed_payload(target, &grant, &subject)?;
            let signature_hex = credentials.sign_request(&preimage)?;
            verify_signature(&subject, &preimage, &signature_hex)?;
            live(core, cancel, deadline)?;
            Ok(NodeBftPrivateReadAuthorizationV3::Committed(Box::new(
                NodeBftCommittedReadAuthorizationV3 {
                    grant,
                    subject_public_key: subject,
                    signature_hex,
                },
            )))
        }
    }
}
// Field order drops decoded reply storage before returning the original
// transport permit. Callers may only borrow the decoded response.
struct DecodedReply {
    reply: Response,
    _raw: oasis7_net::HeldBytes,
}

fn rpc(
    core: &ClientCore,
    peer: libp2p::PeerId,
    request: &Request,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<DecodedReply, String> {
    request.validate()?;
    let bytes = encode_frame(request)?;
    let expected = request.request_digest()?;
    loop {
        live(core, cancel, deadline)?;
        let rpc_deadline = deadline.min(Instant::now() + Duration::from_secs(1));
        match core.network.request_authenticated_held_to_peer_before(
            PROTOCOL,
            &bytes,
            peer,
            rpc_deadline,
        ) {
            Ok(raw) => {
                live(core, cancel, deadline)?;
                let reply: Response = decode_frame(raw.as_slice())?;
                if reply.domain != DOMAIN
                    || reply.request_digest != expected
                    || reply.chunk_index != request.chunk_index
                {
                    return Err("private reply does not echo original request".into());
                }
                reply.manifest.operation().validate()?;
                return Ok(DecodedReply { reply, _raw: raw });
            }
            Err(WorldError::NetworkRequestFailed {
                retryable: false, ..
            }) => return Err("private peer denied original read request".into()),
            Err(_) => {
                thread::sleep(Duration::from_millis(100));
            }
        }
    }
}
/// The ordinary public exchange remains single-chunk schema 2.
pub(super) fn fetch(
    core: &ClientCore,
    request: NodeBftPrivateFetchRequestV3,
    signer: NodeBftSharedSignerV3,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<NodeBftPrivateCandidatePackageV3, String> {
    fetch_with_mode(core, request, signer, cancel, deadline, false)
}

/// Only an explicitly selected caller may use the optional schema-3 binary
/// batches. Never fall back to schema 2 after a failed/unknown authenticated
/// batch, which could duplicate the original operation or response spend.
pub(super) fn fetch_batched(
    core: &ClientCore,
    request: NodeBftPrivateFetchRequestV3,
    signer: NodeBftSharedSignerV3,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<NodeBftPrivateCandidatePackageV3, String> {
    fetch_with_mode(core, request, signer, cancel, deadline, true)
}

/// Refuse mixed legacy hex/binary replies even when the outer signed request
/// digest, manifest and Noise endpoint happen to be correct. The original
/// Package layout fixes the complete contiguous range of every batch.
fn verified_batch_bytes<'a>(
    response: &'a Response,
    manifest: &Manifest,
    index: u32,
) -> Result<&'a [u8], String> {
    if manifest.chunk_size != CHUNK
        || !index.is_multiple_of(BATCH_CHUNKS)
        || response.chunk_index != Some(index)
        || response.chunk_hex.is_some()
    {
        return Err("private batch response index/legacy material mismatch".into());
    }
    let (offset, _) = manifest.operation().chunk_range(index)?;
    let expected = manifest
        .total_bytes
        .checked_sub(offset)
        .ok_or("private batch response start overflow")?
        .min(u64::from(CHUNK * BATCH_CHUNKS));
    let bytes = response
        .batch_bytes
        .as_ref()
        .ok_or("private batch binary material missing")?
        .as_slice();
    if bytes.len() as u64 != expected {
        return Err("private batch original byte count differs".into());
    }
    Ok(bytes)
}

fn fetch_with_mode(
    core: &ClientCore,
    request: NodeBftPrivateFetchRequestV3,
    signer: NodeBftSharedSignerV3,
    cancel: &AtomicBool,
    deadline: Instant,
    batched: bool,
) -> Result<NodeBftPrivateCandidatePackageV3, String> {
    let peer = request
        .peer_id
        .parse::<libp2p::PeerId>()
        .map_err(|_| "private fetch peer identity")?;
    let nonce = {
        let mut h = blake3::Hasher::new();
        h.update(b"oasis7.bft.private-fetch.nonce.v1");
        let mut random = [0u8; 32];
        getrandom::fill(&mut random).map_err(|_| "private fetch CSPRNG unavailable")?;
        h.update(&random);
        h.finalize().to_hex().to_string()
    };
    let mut target = Target {
        context: oasis7_consensus::tendermint_v3::BftPeerContextV3::from_handoff(
            core.binding.handoff(),
        ),
        height: request.value.execution_commitment.height,
        header_id: request.value.block_id()?,
        execution_commitment_hash: request.value.header.execution_commitment_hash.clone(),
        kind: request.kind,
        requester_peer_id: core.network.peer_id().to_string(),
        serving_peer_id: peer.to_string(),
        nonce,
        operation: BftCandidateReadOperationV3::Manifest,
    };
    target.validate()?;
    target.validate_value(&request.value)?;
    let auth = authorization(core, &target, &request.value, &signer, cancel, deadline)?;
    let reply = rpc(
        core,
        peer,
        &Request {
            domain: DOMAIN.into(),
            schema_version: 2,
            target: target.clone(),
            authorization: auth,
            chunk_index: None,
        },
        cancel,
        deadline,
    )?;
    if reply.reply.chunk_hex.is_some() || reply.reply.batch_bytes.is_some() {
        return Err("private manifest response included data".into());
    }
    let manifest = reply.reply.manifest.clone();
    drop(reply);
    target.operation = manifest.operation();
    let auth = authorization(core, &target, &request.value, &signer, cancel, deadline)?;
    let total = usize::try_from(manifest.total_bytes).map_err(|_| "private package total size")?;
    if total > MAX_PACKAGE {
        return Err("private package capacity".into());
    }
    let mut stage =
        super::staging::PrivateStage::new(total, deadline).map_err(|_| "private fetch staging")?;
    for index in (0..manifest.total_chunks).step_by(if batched { BATCH_CHUNKS as usize } else { 1 })
    {
        // The existing per-peer Network quota and shared material permit are
        // authoritative. Both modes retain the single original absolute
        // deadline, original signed Package authorization and nonce.
        live(core, cancel, deadline)?;
        thread::sleep(Duration::from_millis(75));
        let reply = rpc(
            core,
            peer,
            &Request {
                domain: DOMAIN.into(),
                schema_version: if batched { 3 } else { 2 },
                target: target.clone(),
                authorization: auth.clone(),
                chunk_index: Some(index),
            },
            cancel,
            deadline,
        )?;
        if reply.reply.manifest != manifest {
            return Err("private package manifest changed across chunks".into());
        }
        if batched {
            let chunk = verified_batch_bytes(&reply.reply, &manifest, index)?;
            let (offset, _) = manifest.operation().chunk_range(index)?;
            if offset
                != stage
                    .stream_position()
                    .map_err(|_| "private staging position")?
            {
                return Err("private batch staging offset mismatch".into());
            }
            // The CBOR bytes remain tied to the original Network HeldBytes
            // throughout the durable private staging write.
            stage
                .write_all(chunk)
                .map_err(|_| "private staging write")?;
        } else {
            if reply.reply.batch_bytes.is_some() {
                return Err("legacy private fetch received unrequested binary".into());
            }
            let encoded = reply
                .reply
                .chunk_hex
                .as_deref()
                .ok_or("private chunk missing")?;
            let chunk = hex::decode(encoded).map_err(|_| "private chunk hex")?;
            let (offset, len) = manifest.operation().chunk_range(index)?;
            if offset
                != stage
                    .stream_position()
                    .map_err(|_| "private staging position")?
                || chunk.len() != len as usize
                || hex::encode(&chunk) != encoded
            {
                return Err("private chunk exact range/encoding".into());
            }
            stage
                .write_all(&chunk)
                .map_err(|_| "private staging write")?;
        }
        drop(reply);
    }
    live(core, cancel, deadline)?;
    let package = super::package::decode_staged(stage, &manifest)?;
    if package.candidate.public_value != request.value {
        return Err("private package differs from exact requested public value".into());
    }
    live(core, cancel, deadline)?;
    Ok(package)
}

#[cfg(test)]
mod consumption_tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    fn network() -> Libp2pNetwork {
        Libp2pNetwork::new(oasis7_net::Libp2pNetworkConfig {
            listen_addrs: vec!["/ip4/127.0.0.1/tcp/0".parse().unwrap()],
            ..Default::default()
        })
    }

    fn operation(
        network: &Libp2pNetwork,
    ) -> (
        Fetch,
        mpsc::Sender<Result<NodeBftPrivateCandidatePackageV3, String>>,
        Arc<AtomicUsize>,
    ) {
        let active = Arc::new(AtomicUsize::new(0));
        let reservation = reserve_candidate(network, &active).unwrap();
        let (sender, receiver) = mpsc::channel();
        let fetch = Fetch {
            receiver: Some(receiver),
            cancelled: Arc::new(AtomicBool::new(false)),
            alive: Arc::new(AtomicBool::new(true)),
            deadline: Instant::now() + Duration::from_secs(30),
            reservation: Some(reservation),
            done: false,
        };
        (fetch, sender, active)
    }

    #[test]
    fn successful_poll_retains_count_through_consumption() {
        let network = network();
        let (mut fetch, sender, active) = operation(&network);
        assert_eq!(
            network.transport_memory_usage(),
            [MATERIAL_ADMISSION_BYTES, 0]
        );
        assert_eq!(
            reserve_material(&network).err().as_deref(),
            Some("private receiver shared material admission exhausted")
        );
        assert!(matches!(fetch.poll(), Ok(None)));
        let hold = fetch.hold_for_consumption().unwrap();
        assert!(sender.send(Ok(super::super::tests::package())).is_ok());
        let package = fetch.poll().unwrap().unwrap();
        assert!(fetch.hold_for_consumption().is_none());
        assert_eq!(active.load(Ordering::Acquire), 1);
        fetch.cancel();
        drop(fetch);
        assert_eq!(active.load(Ordering::Acquire), 1);
        assert_eq!(
            reserve_material(&network).err().as_deref(),
            Some("private receiver shared material admission exhausted")
        );
        drop(package);
        drop(hold);
        assert_eq!(active.load(Ordering::Acquire), 0);
        assert_eq!(network.transport_memory_usage(), [0, 0]);
    }

    #[test]
    fn failed_disconnected_and_cancelled_fetch_release_count() {
        let network = network();
        for failure in 0..3 {
            let (mut fetch, sender, active) = operation(&network);
            let hold = fetch.hold_for_consumption().unwrap();
            match failure {
                0 => assert!(sender.send(Err("failed".into())).is_ok()),
                1 => {}
                _ => {
                    assert!(sender.send(Ok(super::super::tests::package())).is_ok());
                    fetch.cancel();
                }
            }
            drop(sender);
            let expected_err = match failure {
                0 => "failed",
                1 => "private fetch worker disconnected",
                _ => "private original fetch cancelled/deadline",
            };
            assert_eq!(fetch.poll().err().as_deref(), Some(expected_err));
            drop(fetch);
            assert_eq!(active.load(Ordering::Acquire), 1);
            assert_eq!(
                reserve_material(&network).err().as_deref(),
                Some("private receiver shared material admission exhausted")
            );
            drop(hold);
            assert_eq!(active.load(Ordering::Acquire), 0);
            assert_eq!(network.transport_memory_usage(), [0, 0]);
        }
    }

    #[test]
    fn cancellation_drops_queue_but_late_worker_retains_shared_admission() {
        let network = network();
        let (mut fetch, sender, active) = operation(&network);
        let worker = fetch.reservation.as_ref().unwrap().clone();
        fetch.cancel();
        assert!(fetch.receiver.is_none());
        assert!(fetch.reservation.is_none());
        assert_eq!(active.load(Ordering::Acquire), 1);
        assert_eq!(
            reserve_material(&network).err().as_deref(),
            Some("private receiver shared material admission exhausted")
        );
        let late = sender.send(Ok(super::super::tests::package())).unwrap_err();
        drop(late);
        drop(worker);
        assert_eq!(active.load(Ordering::Acquire), 0);
        assert_eq!(network.transport_memory_usage(), [0, 0]);
        assert!(reserve_material(&network).is_ok());
    }
    #[test]
    fn explicit_batch_consumer_checks_original_ranges_and_rejects_mixed_responses() {
        let manifest = Manifest {
            package_digest: "a2".repeat(32),
            total_bytes: u64::from(CHUNK * BATCH_CHUNKS) + 7,
            chunk_size: CHUNK,
            total_chunks: BATCH_CHUNKS + 1,
        };
        let original = vec![0x5a; (CHUNK * BATCH_CHUNKS) as usize];
        let mut reply = Response {
            domain: DOMAIN.into(),
            request_digest: "b3".repeat(32),
            manifest: manifest.clone(),
            chunk_index: Some(0),
            chunk_hex: None,
            batch_bytes: Some(BatchBytes::new(original.clone()).unwrap()),
        };
        assert_eq!(
            verified_batch_bytes(&reply, &manifest, 0).unwrap(),
            original
        );
        // A signed batch must never accept a legacy hex chunk or a different
        // original chunk start from a dishonest/older peer.
        reply.chunk_hex = Some("00".into());
        assert_eq!(
            verified_batch_bytes(&reply, &manifest, 0),
            Err("private batch response index/legacy material mismatch".into())
        );
        reply.chunk_hex = None;
        reply.chunk_index = Some(1);
        assert_eq!(
            verified_batch_bytes(&reply, &manifest, 0),
            Err("private batch response index/legacy material mismatch".into())
        );
        reply.chunk_index = Some(0);
        assert_eq!(
            verified_batch_bytes(&reply, &manifest, 1),
            Err("private batch response index/legacy material mismatch".into())
        );
        reply.batch_bytes = Some(BatchBytes::new(vec![0x7a; original.len() - 1]).unwrap());
        assert_eq!(
            verified_batch_bytes(&reply, &manifest, 0),
            Err("private batch original byte count differs".into())
        );

        // The exact final batch is permitted and cannot smuggle an oversized
        // tail, wrong original layout or an absent body into a successful poll.
        reply.chunk_index = Some(BATCH_CHUNKS);
        reply.batch_bytes = Some(BatchBytes::new(vec![0x6b; 7]).unwrap());
        assert_eq!(
            verified_batch_bytes(&reply, &manifest, BATCH_CHUNKS).unwrap(),
            &[0x6b; 7]
        );
        reply.batch_bytes = Some(BatchBytes::new(vec![0x6b; 8]).unwrap());
        assert_eq!(
            verified_batch_bytes(&reply, &manifest, BATCH_CHUNKS),
            Err("private batch original byte count differs".into())
        );
        reply.batch_bytes = None;
        assert_eq!(
            verified_batch_bytes(&reply, &manifest, BATCH_CHUNKS),
            Err("private batch binary material missing".into())
        );
        reply.batch_bytes = Some(BatchBytes::new(vec![0x6b; 7]).unwrap());
        let mut altered = manifest;
        altered.chunk_size = CHUNK / 2;
        assert_eq!(
            verified_batch_bytes(&reply, &altered, BATCH_CHUNKS),
            Err("private batch response index/legacy material mismatch".into())
        );
    }
}
