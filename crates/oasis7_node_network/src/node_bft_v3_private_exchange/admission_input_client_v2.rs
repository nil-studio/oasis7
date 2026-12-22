//! Real authenticated Noise client for a *single original* admission-input attempt.
//! It returns only BLAKE3/length-staged raw original bytes, never admission
//! authority, a CAS publication, a protected transfer receipt or Runtime root.
//! The caller must use a disposable/private sink, publish only after successful
//! canonical AdmissionInput validation and protected CAS exact readback.
//! A failed/unknown RPC is terminal for this invocation: no hidden retry/refund.
use super::admission_input_request_v2::{
    AdmissionBatchOperationV2, AdmissionBatchRequestV2, AdmissionInputBoundContextV2, PROTOCOL_V2,
};
use super::admission_input_response_v2::OriginalAdmissionBatchResponseV2;
use oasis7_net::{Libp2pNetwork, TransportMemoryHold};
use oasis7_protected_bft::protected_bft_v3::{
    BFT_PRIVATE_RETENTION_INPUT_MAX_BYTES_V1, BftAdmissionInputTransferPlanV2,
    BftAdmissionInputV2StreamStage, BftPrivateRetentionAdmissionInputRefV1,
    BftPrivateRetentionAdmissionInputV1, LocalBftSuccessorArchiveStoreV1,
};
use std::{
    collections::VecDeque,
    io::{Read, Seek, Write},
    time::{Duration, Instant},
};

const ATTEMPT_LIMIT: Duration = Duration::from_secs(120);
const RPC_LIMIT: Duration = Duration::from_secs(10);
const PEER_WINDOW: Duration = Duration::from_secs(1);
const PEER_WINDOW_MAX: usize = 16;
const PARTS_PER_MESSAGE: u64 = 3;
const PART_BYTES: u64 = 16 * 1024;

/// Limit this caller's Noise requests to sixteen per rolling second, counting
/// Manifest too. Other callers still share the Net-level 16/peer, 128/global
/// budget; a remote denial is terminal, not a permission to retry for free.
fn admit_peer_request(
    recent: &mut VecDeque<Instant>,
    attempt_deadline: Instant,
) -> Result<(), String> {
    loop {
        let now = Instant::now();
        if now >= attempt_deadline {
            return Err("original admission attempt deadline exhausted".into());
        }
        while recent
            .front()
            .is_some_and(|start| now.saturating_duration_since(*start) >= PEER_WINDOW)
        {
            recent.pop_front();
        }
        if recent.len() < PEER_WINDOW_MAX {
            recent.push_back(now);
            return Ok(());
        }
        let next = recent[0]
            .checked_add(PEER_WINDOW)
            .ok_or("original admission rate window overflow")?;
        if next >= attempt_deadline {
            return Err("original admission per-peer rate exceeds deadline".into());
        }
        std::thread::sleep(next.saturating_duration_since(now));
    }
}

fn signed_operation<F>(
    template: &AdmissionBatchRequestV2,
    operation: AdmissionBatchOperationV2,
    context: &AdmissionInputBoundContextV2,
    sign_subject: &mut F,
) -> Result<AdmissionBatchRequestV2, String>
where
    F: FnMut(&[u8]) -> Result<String, String>,
{
    let mut request = template.clone();
    request.read.operation = operation;
    // The issuer's original dedicated grant/ref/nonce/Noise peers do not
    // change; only the subject re-signs this exact manifest/batch operation.
    request.authorization.signature_hex =
        sign_subject(&request.read.signing_bytes(&request.authorization.grant)?)?;
    request.verify_bound_subject(context)?;
    if request.original_attempt_digest()? != template.original_attempt_digest()? {
        return Err("original admission operation changed original attempt".into());
    }
    Ok(request)
}

fn query(
    network: &Libp2pNetwork,
    peer: libp2p::PeerId,
    request: &AdmissionBatchRequestV2,
    recent: &mut VecDeque<Instant>,
    deadline: Instant,
) -> Result<oasis7_net::HeldBytes, String> {
    admit_peer_request(recent, deadline)?;
    let payload = request.encode()?;
    let now = Instant::now();
    if now >= deadline {
        return Err("original admission attempt deadline exhausted".into());
    }
    network
        .request_authenticated_held_to_peer_before(
            PROTOCOL_V2,
            &payload,
            peer,
            deadline.min(now + RPC_LIMIT),
        )
        .map_err(|_| "original admission Noise request denied, lost or timed out".into())
}

/// Check the original absolute deadline both before and after completing the
/// digest/length proof and flushing the staging sink. A successful last RPC
/// does not extend the original attempt while final local work is running.
pub(super) fn finish_before_attempt_deadline<W: Write>(
    staging: BftAdmissionInputV2StreamStage<W>,
    deadline: Instant,
    now: impl Fn() -> Instant,
) -> Result<W, String> {
    if now() >= deadline {
        return Err("original admission attempt deadline exhausted".into());
    }
    let sink = staging.finish().map_err(|error| error.to_string())?;
    if now() >= deadline {
        return Err("original admission attempt deadline exhausted".into());
    }
    Ok(sink)
}

/// Fetch the original signed grant's Manifest followed by every exact 16-KiB
/// part over real authenticated Noise and stage the original into `sink`.
///
/// The already-issued dedicated grant and separately verified bound context
/// must refer to this actual local/remote Noise identity and original nonce.
/// `sign_subject` signs the existing subject key's operation preimage only;
/// it must not issue grants. The full attempt uses one non-resettable 120-second
/// deadline; each RPC has a separate <=10-second bound. No transport error
/// retries or budget refunds occur. Return value is raw original bytes ONLY:
/// the consumer still owes canonical decoding, original admission_digest,
/// immutable CAS exact readback, protected 4-GiB transfer ledger and Runtime
/// acceptance, and must not publish the sink from a failed attempt.
pub fn fetch_original_admission_input_v2<W, F>(
    network: &Libp2pNetwork,
    peer: libp2p::PeerId,
    template: &AdmissionBatchRequestV2,
    context: &AdmissionInputBoundContextV2,
    mut sign_subject: F,
    sink: W,
) -> Result<W, String>
where
    W: Write,
    F: FnMut(&[u8]) -> Result<String, String>,
{
    let deadline = Instant::now()
        .checked_add(ATTEMPT_LIMIT)
        .ok_or("original admission attempt deadline overflow")?;
    fetch_original_admission_input_v2_before_deadline(
        network,
        peer,
        template,
        context,
        &mut sign_subject,
        sink,
        deadline,
    )
}

/// Borrow-only original material coupled to the shared Network admission
/// reservation. The input is dropped before its permit. This is no read or
/// signing authority and does not certify actual heap usage.
pub struct HeldOriginalAdmissionInputV2 {
    input: BftPrivateRetentionAdmissionInputV1,
    _material: TransportMemoryHold,
}

impl HeldOriginalAdmissionInputV2 {
    pub fn input(&self) -> &BftPrivateRetentionAdmissionInputV1 {
        &self.input
    }
}

/// Compatibility entry: the attempt and readback are admitted, but the bare
/// returned input is not held during subsequent caller consumption. Use the
/// held entry for a receiver whose consumer must retain the reservation.
pub fn fetch_original_admission_input_v2_into_cas<F>(
    network: &Libp2pNetwork,
    peer: libp2p::PeerId,
    template: &AdmissionBatchRequestV2,
    context: &AdmissionInputBoundContextV2,
    sign_subject: F,
    archive: &LocalBftSuccessorArchiveStoreV1,
) -> Result<BftPrivateRetentionAdmissionInputV1, String>
where
    F: FnMut(&[u8]) -> Result<String, String>,
{
    let held = fetch_original_admission_input_v2_into_cas_held(
        network,
        peer,
        template,
        context,
        sign_subject,
        archive,
    )?;
    Ok(held.input)
}

/// Actual authenticated Noise attempt, canonical validation and immutable
/// CAS exact readback under the shared material admission reservation.
/// External protected transfer accounting and Runtime acceptance remain
/// separate. The caller keeps the returned owner through consumption.
pub fn fetch_original_admission_input_v2_into_cas_held<F>(
    network: &Libp2pNetwork,
    peer: libp2p::PeerId,
    template: &AdmissionBatchRequestV2,
    context: &AdmissionInputBoundContextV2,
    mut sign_subject: F,
    archive: &LocalBftSuccessorArchiveStoreV1,
) -> Result<HeldOriginalAdmissionInputV2, String>
where
    F: FnMut(&[u8]) -> Result<String, String>,
{
    let deadline = Instant::now()
        .checked_add(ATTEMPT_LIMIT)
        .ok_or("original admission attempt deadline overflow")?;
    let reference = &template.read.reference;
    reference.validate().map_err(|error| error.to_string())?;
    let length = usize::try_from(reference.object.bytes)
        .map_err(|_| "original admission length conversion")?;
    let material = super::client::reserve_material(network)?;
    let stage = super::staging::PrivateStage::new(length, deadline)
        .map_err(|_| "original admission private staging")?;
    let stage = fetch_original_admission_input_v2_before_deadline(
        network,
        peer,
        template,
        context,
        &mut sign_subject,
        stage,
        deadline,
    )?;
    let input = publish_verified_original_stage(stage, reference, archive, deadline)?;
    Ok(HeldOriginalAdmissionInputV2 {
        input,
        _material: material,
    })
}

/// Accept only the private descriptor, not a public caller's assertion that
/// some raw bytes were verified. The complete typed value is released before
/// the single raw allocation, and that raw allocation before cold readback.
pub(super) fn publish_verified_original_stage(
    mut stage: super::staging::PrivateStage,
    reference: &BftPrivateRetentionAdmissionInputRefV1,
    archive: &LocalBftSuccessorArchiveStoreV1,
    deadline: Instant,
) -> Result<BftPrivateRetentionAdmissionInputV1, String> {
    reference.validate().map_err(|error| error.to_string())?;
    let length = usize::try_from(reference.object.bytes)
        .map_err(|_| "original admission length conversion")?;
    if Instant::now() >= deadline {
        return Err("original admission attempt deadline exhausted before validation".into());
    }
    let decoded = BftPrivateRetentionAdmissionInputV1::from_canonical_reader(reference, &mut stage)
        .map_err(|error| error.to_string())?;
    drop(decoded);
    if Instant::now() >= deadline {
        return Err("original admission attempt deadline exhausted after validation".into());
    }

    stage
        .rewind()
        .map_err(|_| "original admission staging rewind")?;
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(length)
        .map_err(|_| "original admission exact allocation")?;
    bytes.resize(length, 0);
    stage
        .read_exact(&mut bytes)
        .map_err(|_| "original admission staging read")?;
    let mut extra = [0];
    if stage
        .read(&mut extra)
        .map_err(|_| "original admission staging EOF")?
        != 0
        || blake3::hash(&bytes).to_hex().as_str() != reference.object.digest
    {
        return Err("original admission staged bytes differ from exact reference".into());
    }
    drop(stage);
    if Instant::now() >= deadline {
        return Err("original admission attempt deadline exhausted before CAS".into());
    }
    // The exact descriptor and raw hash/length were just checked. Do not use
    // persist_original_admission_input_raw: it would decode a second full
    // owned value alongside this raw allocation. The existing immutable
    // archive path checks exact CAS readback and publishes a bounded pin.
    if archive
        .persist_object(&bytes, BFT_PRIVATE_RETENTION_INPUT_MAX_BYTES_V1)
        .map_err(|error| error.to_string())?
        != reference.object
    {
        return Err("original admission staged CAS reference changed".into());
    }
    drop(bytes);
    if Instant::now() >= deadline {
        return Err("original admission attempt deadline exhausted after CAS".into());
    }
    let readback = archive
        .load_original_admission_input(reference)
        .map_err(|error| error.to_string())?;
    if Instant::now() >= deadline {
        return Err("original admission attempt deadline exhausted after readback".into());
    }
    Ok(readback)
}

fn fetch_original_admission_input_v2_before_deadline<W, F>(
    network: &Libp2pNetwork,
    peer: libp2p::PeerId,
    template: &AdmissionBatchRequestV2,
    context: &AdmissionInputBoundContextV2,
    sign_subject: &mut F,
    sink: W,
    deadline: Instant,
) -> Result<W, String>
where
    W: Write,
    F: FnMut(&[u8]) -> Result<String, String>,
{
    template.verify_bound_subject(context)?;
    if template.read.requester_peer_id != network.peer_id().to_string()
        || template.read.serving_peer_id != peer.to_string()
        || context.authenticated_requester_peer_id != network.peer_id().to_string()
        || context.authenticated_serving_peer_id != peer.to_string()
    {
        return Err("original admission signed grant mismatches actual Noise peers".into());
    }
    let plan = BftAdmissionInputTransferPlanV2::for_original(&template.read.reference)
        .map_err(|error| error.to_string())?;
    let mut recent = VecDeque::with_capacity(PEER_WINDOW_MAX);
    let manifest = signed_operation(
        template,
        AdmissionBatchOperationV2::Manifest,
        context,
        sign_subject,
    )?;
    let raw_manifest = query(network, peer, &manifest, &mut recent, deadline)?;
    OriginalAdmissionBatchResponseV2::decode_for(raw_manifest.as_slice(), &manifest)?;
    drop(raw_manifest);
    let mut staging = BftAdmissionInputV2StreamStage::new(&template.read.reference, sink)
        .map_err(|error| error.to_string())?;

    for index in 0..plan.messages() {
        let parts = plan.message(index).map_err(|error| error.to_string())?;
        let part_count = parts.parts.iter().flatten().count() as u8;
        let offset_bytes = u64::from(index)
            .checked_mul(PARTS_PER_MESSAGE * PART_BYTES)
            .ok_or("original admission batch offset overflow")?;
        let request = signed_operation(
            template,
            AdmissionBatchOperationV2::Batch {
                offset_bytes,
                part_count,
            },
            context,
            sign_subject,
        )?;
        let raw_response = query(network, peer, &request, &mut recent, deadline)?;
        OriginalAdmissionBatchResponseV2::decode_and_stage(
            raw_response.as_slice(),
            &request,
            &mut staging,
        )?;
        drop(raw_response);
    }
    finish_before_attempt_deadline(staging, deadline, Instant::now)
}
