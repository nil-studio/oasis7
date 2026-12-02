//! Native production sender. A signed ACK never authorizes deleting an original.
use ed25519_dalek::SigningKey;
use oasis7_client_api::{
    orthogonal_control::{AuthorityRequest, ResumeRequest},
    orthogonal_response::*,
    world_service::{WorldIdentity, sign_read_request},
};
use oasis7_client_storage::{
    operation_store::OperationStore,
    orthogonal_outbox::{DurablePacket, OutboxError, OutboxPartition},
};
use oasis7_proto::{orthogonal_intent::*, viewer::GameplayActionRequest};
use serde::{Deserialize, Serialize, de::IntoDeserializer};
use serde_json::{Value, json};
use std::{
    io::Read,
    path::PathBuf,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;
type Result<T> = std::result::Result<T, String>;
fn storage(error: OutboxError) -> String {
    format!("{error:?}")
}
const SIGNED: &str = "x-oasis7-signed-request";
const CERTIFICATE: &str = "x-oasis7-session-certificate";
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeIntentRequest {
    pub endpoint: String,
    pub world: WorldIdentity,
    pub service_public_key: String,
    pub state_directory: PathBuf,
    pub certificate_hex: String,
    #[serde(default)]
    pub create_new: bool,
    pub action: Option<GameplayActionRequest>,
    pub max_tick_expiry: Option<DecimalU64>,
    pub timeout_ms: Option<u64>,
}
struct Http<'a> {
    config: &'a NativeIntentRequest,
    client: reqwest::blocking::Client,
    deadline: Instant,
}
impl Http<'_> {
    fn call(&self, kind: ControlKind, raw: &[u8], cert: Option<&[u8]>) -> Result<VerifiedResponse> {
        if raw.len() > MAX_INTENT_BYTES {
            return Err("control original exceeds 4096 bytes".into());
        }
        let expected = ExpectedResponse::new(
            kind,
            self.config.world.clone(),
            self.config.service_public_key.clone(),
            raw,
        )?;
        let url = format!("{}{}", self.config.endpoint, kind.path());
        let request = if kind == ControlKind::Intent {
            self.client
                .post(url)
                .header("content-type", "application/octet-stream")
                .body(raw.to_vec())
        } else {
            self.client.get(url).header(SIGNED, hex::encode(raw))
        };
        let request = if let Some(cert) = cert {
            request.header(CERTIFICATE, hex::encode(cert))
        } else {
            request
        };
        let remaining = self.deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err("deadline elapsed; originals retained".into());
        }
        let request = request
            .timeout(remaining)
            .build()
            .map_err(|_| "invalid control carrier")?;
        // Includes a conservative allowance for Host/automatic framing headers.
        if request
            .headers()
            .iter()
            .map(|(k, v)| k.as_str().len() + v.as_bytes().len() + 4)
            .sum::<usize>()
            + request.url().as_str().len()
            + 256
            > 16384
        {
            return Err("HTTP header bound exceeded".into());
        }
        let response = self
            .client
            .execute(request)
            .map_err(|_| "outcome unknown; originals retained; use recover")?;
        if !response.status().is_success() {
            return Err(format!(
                "HTTP {}; originals retained",
                response.status().as_u16()
            ));
        }
        let mut bytes = Vec::new();
        response
            .take(MAX_RESPONSE_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| "response unknown; originals retained")?;
        verify_response(&expected, &bytes)
    }
    fn signed<T: Serialize>(
        &self,
        kind: ControlKind,
        request: T,
        key: &SigningKey,
        cert: Option<&[u8]>,
    ) -> Result<VerifiedResponse> {
        let material = Zeroizing::new(key.to_bytes());
        let secret = Zeroizing::new(hex::encode(material.as_slice()));
        // Keep the typed numeric-CBOR nonce adapter; never sign a generic JSON Value.
        let signed = sign_read_request(kind.path(), request, &secret)?;
        let raw = serde_json::to_vec(&signed).map_err(|_| "control serialization failed")?;
        self.call(kind, &raw, cert)
    }
    fn resume(
        &self,
        cert: &SessionDelegationCert,
        key: &SigningKey,
        epoch: u32,
    ) -> Result<VerifiedResume> {
        self.signed(
            ControlKind::Resume,
            ResumeRequest {
                world_wire_id: cert.world_id,
                actor_pubkey: cert.actor_id,
                session_epoch: cert.session_epoch,
                nonce: nonce()?,
                requested_session_epoch: epoch,
            },
            key,
            Some(&cert.encode()),
        )?
        .into_resume(cert.actor_id, epoch)
    }
    fn send(&self, packet: &DurablePacket) -> Result<IntentReceipt> {
        let response = self.call(
            ControlKind::Intent,
            packet.original(),
            Some(packet.certificate()),
        )?;
        let ControlResult::Intent(receipt) = &response.payload().result else {
            return Err("wrong ACK kind; original retained".into());
        };
        if receipt.actor_pubkey != packet.partition().actor()
            || receipt.session_epoch != packet.epoch()
            || receipt.client_seq.get() != packet.sequence()
            || receipt.original_intent_digest != *blake3::hash(packet.original()).as_bytes()
        {
            return Err("ACK differs from original; retained".into());
        }
        Ok(receipt.clone())
    }
}
fn nonce() -> Result<DecimalU64> {
    let mut bytes = [0; 8];
    getrandom::fill(&mut bytes).map_err(|_| "read nonce unavailable")?;
    Ok(u64::from_le_bytes(bytes).max(1).into())
}
/// Keys stay in the caller's wallet; this function owns no World/Runtime state.
pub fn execute_native_intent(
    mut config: NativeIntentRequest,
    master: &SigningKey,
    session: &SigningKey,
) -> Result<Value> {
    if config.endpoint.len() > 2048
        || config.service_public_key.len() != 64
        || config.world.world_id.len() > 512
        || config.world.genesis_digest.len() > 512
        || config.certificate_hex.len() > MAX_INTENT_BYTES
    {
        return Err("native metadata exceeds bounds".into());
    }
    let url = reqwest::Url::parse(&config.endpoint).map_err(|_| "invalid endpoint")?;
    let local = url.scheme() == "http"
        && match url.host() {
            Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
            Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
            _ => false,
        };
    if (!local && url.scheme() != "https")
        || url.origin().ascii_serialization() != config.endpoint
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err("endpoint must be an exact HTTPS or numeric-loopback HTTP origin".into());
    }
    let timeout = config.timeout_ms.unwrap_or(1500);
    if !(100..=30000).contains(&timeout)
        || config.action.is_some() != config.max_tick_expiry.is_some()
    {
        return Err("invalid native operation".into());
    }
    let raw_cert = hex::decode(&config.certificate_hex).map_err(|_| "certificate malformed")?;
    let cert = SessionDelegationCert::decode(&raw_cert).map_err(|_| "certificate malformed")?;
    if cert.actor_id != master.verifying_key().to_bytes()
        || cert.session_pubkey != session.verifying_key().to_bytes()
        || cert.world_id != world_wire_id(&config.world.world_id, &config.world.genesis_digest)
    {
        return Err("certificate/key/World mismatch".into());
    }
    let partition = OutboxPartition::new(
        config.world.clone(),
        config.service_public_key.clone(),
        cert.actor_id,
    )
    .map_err(|_| "invalid partition")?;
    let material = Zeroizing::new(master.to_bytes());
    let storage_key = Zeroizing::new(blake3::derive_key(
        "oasis7/orthogonal-native-state/v1",
        material.as_slice(),
    ));
    let store = if config.create_new {
        OperationStore::open(&config.state_directory, *storage_key)
    } else {
        OperationStore::open_existing(&config.state_directory, *storage_key)
    }?;
    // Check existing encrypted state before any RPC; never rebuild a missing queue.
    let existing = if config.create_new {
        None
    } else {
        Some(store.open_outbox(partition.clone()).map_err(storage)?)
    };
    let action = config.action.take();
    let http = Http {
        config: &config,
        client: crate::formal_read_http_client(Duration::from_millis(timeout))
            .map_err(|_| "HTTP client unavailable")?,
        deadline: Instant::now() + Duration::from_millis(timeout),
    };
    let resume = http.resume(&cert, session, cert.session_epoch)?;
    let outbox = match existing {
        Some(outbox) => {
            outbox.reconcile(&resume).map_err(storage)?;
            outbox
        }
        None => store.create_outbox(partition, &resume).map_err(storage)?,
    };
    let epochs = outbox
        .pending()
        .map_err(storage)?
        .iter()
        .map(|p| p.epoch())
        .collect::<std::collections::BTreeSet<_>>();
    for epoch in epochs {
        if epoch != cert.session_epoch {
            outbox
                .reconcile(&http.resume(&cert, session, epoch)?)
                .map_err(storage)?;
        }
    }
    let authority = http
        .signed(
            ControlKind::Authority,
            AuthorityRequest {
                world_wire_id: cert.world_id,
                actor_pubkey: cert.actor_id,
                nonce: nonce()?,
            },
            master,
            None,
        )?
        .into_authority(cert.actor_id)?;
    outbox
        .remember_certificate(&authority, &raw_cert)
        .map_err(storage)?;
    if let Some(action) = action {
        let seq = outbox
            .next_sequence(cert.session_epoch)
            .map_err(storage)?
            .ok_or("sequence exhausted")?;
        let mut intent = IntentEnvelope {
            world_id: cert.world_id,
            actor_id: cert.actor_id,
            session_epoch: cert.session_epoch,
            client_seq: seq,
            max_tick_expiry: config.max_tick_expiry.unwrap().get(),
            action,
            blob_refs: BlobRefList::default(),
            signature: [0; 64],
        };
        intent
            .sign(session)
            .map_err(|_| "intent exceeds bounded signing contract")?;
        let raw = intent.encode().map_err(|_| "intent encoding invalid")?;
        outbox
            .enqueue(&authority, &raw_cert, &raw)
            .map_err(storage)?;
    }
    let mut pending = outbox.pending().map_err(storage)?;
    pending.sort_by_key(|p| (p.epoch(), p.sequence()));
    let mut acknowledgments = Vec::new();
    let mut old_epoch_requires_proof = std::collections::BTreeSet::new();
    for packet in pending {
        if packet.epoch() != cert.session_epoch {
            old_epoch_requires_proof.insert(packet.epoch());
            continue;
        }
        if packet.certificate() != raw_cert {
            return Err("current-epoch certificate differs; retained".into());
        }
        acknowledgments.push(http.send(&packet)?);
    }
    // Only this opaque per-original proof, never any ACK/watermark, can delete.
    outbox
        .reconcile(&http.resume(&cert, session, cert.session_epoch)?)
        .map_err(storage)?;
    Ok(
        json!({"acknowledgments":acknowledgments,"old_epoch_requires_proof":old_epoch_requires_proof,"retained":outbox.pending().map_err(storage)?.len(),
        "next_sequence":outbox.next_sequence(cert.session_epoch).map_err(storage)?.map(|v|v.to_string()),
        "server_tick":outbox.last_service_tick().map_err(storage)?.to_string()}),
    )
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CliRequest {
    request: NativeIntentRequest,
    master_key_file: PathBuf,
    session_key_file: PathBuf,
}
pub fn run_native_intent_cli(raw: &str) -> Result<Value> {
    let value = oasis7_agent_api::game::parse_bounded_json(raw.as_bytes(), 16384)
        .map_err(|_| "native request JSON invalid")?;
    let mut ignored = false;
    let request: CliRequest =
        serde_ignored::deserialize(value.into_deserializer(), |_| ignored = true)
            .map_err(|_| "native request fields invalid")?;
    if ignored {
        return Err("unknown native request field".into());
    }
    let master = crate::private_key_file::read_private_key_file(&request.master_key_file)?;
    let session = crate::private_key_file::read_private_key_file(&request.session_key_file)?;
    execute_native_intent(
        request.request,
        &SigningKey::from_bytes(&master),
        &SigningKey::from_bytes(&session),
    )
}
