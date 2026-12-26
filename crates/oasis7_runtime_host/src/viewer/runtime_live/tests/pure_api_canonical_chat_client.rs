use std::fs;
use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::net::TcpStream;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ed25519_dalek::SigningKey;
use oasis7_client_api::viewer_auth::{
    sign_agent_chat_auth_proof, sign_session_register_auth_proof,
};
use oasis7_client_api::viewer_protocol::{
    AgentChatRequest, AuthoritativeReconnectSyncRequest, AuthoritativeRecoveryCommand,
    AuthoritativeSessionRegisterRequest, VIEWER_PROTOCOL_VERSION, ViewerRequest, ViewerStream,
};
use oasis7_client_api::world_service::{
    self as authority, ProjectionVersion, ReadWorldViewRequest, VIEW_PATH, WorldIdentity,
};
use oasis7_proto::viewer::{
    AuthoritativeRecoveryStatus, CanonicalAgentChatViewV1, CanonicalAgentOwnerFenceV1,
};
use oasis7_viewer_codec::{
    ClientViewerResponse as ViewerResponse, decode_client_viewer_response as decode_viewer_response,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const MAX_PENDING_BYTES: u64 = 1024 * 1024;

pub(super) struct PureApiViewerConnection {
    reader: BufReader<TcpStream>,
    pub(super) writer: BufWriter<TcpStream>,
    pub(super) hello_ack: Value,
    pending_line: String,
    endpoint: String,
}

#[expect(
    clippy::large_enum_variant,
    reason = "Matches pure_api wire response collector enum layout in interop test harness."
)]
enum ReadResponseOutcome {
    Response(CollectedResponse),
    TimedOut,
    Closed,
}

#[derive(Debug)]
pub(super) struct CollectedResponse {
    pub(super) response: ViewerResponse,
    pub(super) raw: Value,
}

impl PureApiViewerConnection {
    pub(super) fn connect(addr: &str, client: &str, timeout: Duration) -> Result<Self, String> {
        let stream =
            TcpStream::connect(addr).map_err(|err| format!("connect {addr} failed: {err}"))?;
        stream
            .set_nodelay(true)
            .map_err(|err| format!("set_nodelay failed: {err}"))?;
        let reader = BufReader::new(
            stream
                .try_clone()
                .map_err(|err| format!("clone tcp stream failed: {err}"))?,
        );
        let writer = BufWriter::new(stream);
        let mut conn = Self {
            reader,
            writer,
            hello_ack: Value::Null,
            pending_line: String::new(),
            endpoint: addr.into(),
        };
        conn.send(&ViewerRequest::HelloV2 {
            client: client.to_string(),
            version: VIEWER_PROTOCOL_VERSION,
            capabilities: vec!["canonical_agent_chat_v1".into()],
        })?;
        let hello = conn.collect_until(timeout, terminal_hello, "waiting for hello ack")?;
        conn.hello_ack = hello
            .last()
            .map(|item| item.raw.clone())
            .unwrap_or(Value::Null);
        Ok(conn)
    }

    pub(super) fn send(&mut self, request: &ViewerRequest) -> Result<(), String> {
        let payload = serde_json::to_string(request)
            .map_err(|err| format!("serialize request failed: {err}"))?;
        self.writer
            .write_all(payload.as_bytes())
            .map_err(|err| format!("write request failed: {err}"))?;
        self.writer
            .write_all(b"\n")
            .map_err(|err| format!("write request delimiter failed: {err}"))?;
        self.writer
            .flush()
            .map_err(|err| format!("flush request failed: {err}"))?;
        Ok(())
    }

    pub(super) fn collect_until<F>(
        &mut self,
        timeout: Duration,
        is_terminal: F,
        timeout_context: &str,
    ) -> Result<Vec<CollectedResponse>, String>
    where
        F: Fn(&ViewerResponse) -> bool,
    {
        let deadline = Instant::now() + timeout;
        let mut responses = Vec::new();
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(format!("{timeout_context}: timeout after {timeout:?}"));
            }
            match self.read_response(remaining)? {
                ReadResponseOutcome::Response(response) => {
                    let terminal =
                        is_terminal(&response.response) || is_terminal_error(&response.response);
                    responses.push(response);
                    if terminal {
                        return Ok(responses);
                    }
                }
                ReadResponseOutcome::TimedOut => {}
                ReadResponseOutcome::Closed => {
                    return Err(format!("{timeout_context}: connection closed"));
                }
            }
        }
    }

    fn read_response(&mut self, timeout: Duration) -> Result<ReadResponseOutcome, String> {
        self.reader
            .get_mut()
            .set_read_timeout(Some(timeout))
            .map_err(|err| format!("set_read_timeout failed: {err}"))?;
        match self.reader.read_line(&mut self.pending_line) {
            Ok(0) => Ok(ReadResponseOutcome::Closed),
            Ok(_) if !self.pending_line.ends_with('\n') => Ok(ReadResponseOutcome::TimedOut),
            Ok(_) => {
                let line = std::mem::take(&mut self.pending_line);
                let raw: Value = serde_json::from_str(line.trim_end())
                    .map_err(|err| format!("parse response json failed: {err}"))?;
                let response = decode_viewer_response(&raw)
                    .map_err(|err| format!("decode response failed: {err}"))?;
                Ok(ReadResponseOutcome::Response(CollectedResponse {
                    response,
                    raw,
                }))
            }
            Err(err)
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::Interrupted
                ) =>
            {
                Ok(ReadResponseOutcome::TimedOut)
            }
            Err(err) => Err(format!("read response failed: {err}")),
        }
    }
}

pub(super) struct ChatInput<'a> {
    pub(super) agent_id: &'a str,
    pub(super) player_id: &'a str,
    pub(super) message: &'a str,
    pub(super) private_key_hex: &'a str,
    pub(super) public_key_hex: Option<&'a str>,
    pub(super) intent_tick: Option<u64>,
    pub(super) intent_seq: Option<u64>,
}

#[derive(Deserialize)]
struct OwnerContext {
    request: ReadWorldViewRequest,
    fence: Option<CanonicalAgentOwnerFenceV1>,
    expected: ExpectedOwner,
    signing_domain: String,
    signing_bytes_hex: String,
}

#[derive(Deserialize)]
struct ExpectedOwner {
    agent_id: String,
    player_id: String,
    public_key: String,
    world_id: String,
    branch_id: String,
    reorg_epoch: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SavedOriginalRequest {
    pub(super) version: u32,
    pub(super) endpoint: String,
    pub(super) world: WorldIdentity,
    pub(super) request: AgentChatRequest,
}

pub(super) struct ChatOutcome {
    pub(super) responses: Vec<CollectedResponse>,
    pub(super) artifact: PathBuf,
}

pub(super) fn next_u64_id() -> u64 {
    static SEQ: AtomicU64 = AtomicU64::new(1);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_else(|_| Duration::from_secs(1));
    let base = (now.as_nanos().min(u128::from(u64::MAX)) as u64).max(1);
    base.wrapping_add(SEQ.fetch_add(1, Ordering::Relaxed))
        .max(1)
}

pub(super) fn derive_public_key_hex(private_key_hex: &str) -> Result<String, String> {
    let bytes = hex::decode(private_key_hex)
        .map_err(|err| format!("decode private key hex failed: {err}"))?;
    let array: [u8; 32] = bytes
        .as_slice()
        .try_into()
        .map_err(|_| "private key must be exactly 32 bytes (64 hex chars)".to_string())?;
    let signing_key = SigningKey::from_bytes(&array);
    Ok(hex::encode(signing_key.verifying_key().to_bytes()))
}

fn resolve_public_key_hex(
    private_key_hex: &str,
    public_key_hex: Option<&str>,
) -> Result<String, String> {
    match public_key_hex {
        Some(value) => Ok(value.to_string()),
        None => derive_public_key_hex(private_key_hex),
    }
}

pub(super) fn subscribe_for_control(
    conn: &mut PureApiViewerConnection,
    include_events: bool,
    include_metrics: bool,
) -> Result<(), String> {
    let mut streams = vec![ViewerStream::Snapshot];
    if include_events {
        streams.push(ViewerStream::Events);
    }
    if include_metrics {
        streams.push(ViewerStream::Metrics);
    }
    conn.send(&ViewerRequest::Subscribe {
        streams,
        event_kinds: Vec::new(),
    })
}

pub(super) fn build_signed_session_register_request(
    player_id: &str,
    private_key_hex: &str,
    public_key_hex: Option<&str>,
    requested_agent_id: Option<String>,
    registration_grant: Option<String>,
) -> Result<AuthoritativeSessionRegisterRequest, String> {
    let public_key = resolve_public_key_hex(private_key_hex, public_key_hex)?;
    let request = AuthoritativeSessionRegisterRequest {
        player_id: player_id.to_string(),
        public_key: Some(public_key.clone()),
        registration_grant,
        auth: None,
        requested_agent_id,
        force_rebind: false,
    };
    let proof =
        sign_session_register_auth_proof(&request, next_u64_id(), &public_key, private_key_hex)?;
    Ok(AuthoritativeSessionRegisterRequest {
        auth: Some(proof),
        ..request
    })
}

fn terminal_hello(response: &ViewerResponse) -> bool {
    matches!(response, ViewerResponse::HelloAck { .. })
}

pub(super) fn terminal_snapshot(response: &ViewerResponse) -> bool {
    matches!(response, ViewerResponse::Snapshot { .. })
}

pub(super) fn terminal_recovery(response: &ViewerResponse) -> bool {
    matches!(
        response,
        ViewerResponse::AuthoritativeRecoveryAck { .. }
            | ViewerResponse::AuthoritativeRecoveryError { .. }
    )
}

fn is_terminal_error(response: &ViewerResponse) -> bool {
    matches!(response, ViewerResponse::Error { .. })
}

fn maybe_request_snapshot(
    conn: &mut PureApiViewerConnection,
    with_snapshot: bool,
    responses: &mut Vec<CollectedResponse>,
    timeout: Duration,
) -> Result<(), String> {
    if !with_snapshot {
        return Ok(());
    }
    conn.send(&ViewerRequest::RequestSnapshot)?;
    responses.extend(conn.collect_until(
        timeout,
        terminal_snapshot,
        "waiting for snapshot after command",
    )?);
    Ok(())
}

fn latest_snapshot_value(responses: &[CollectedResponse]) -> Option<Value> {
    responses
        .iter()
        .rev()
        .find_map(|item| match &item.response {
            ViewerResponse::Snapshot { snapshot } => item
                .raw
                .get("snapshot")
                .cloned()
                .or_else(|| serde_json::to_value(snapshot).ok()),
            _ => None,
        })
}

fn command_output(hello_ack: &Value, responses: &[CollectedResponse]) -> Value {
    let latest_snapshot = latest_snapshot_value(responses);
    let player_gameplay = latest_snapshot
        .as_ref()
        .and_then(|snapshot| snapshot.get("player_gameplay").cloned());
    json!({
        "hello_ack": hello_ack,
        "responses": responses.iter().map(|item| item.raw.clone()).collect::<Vec<_>>(),
        "latest_snapshot": latest_snapshot,
        "player_gameplay": player_gameplay,
    })
}

pub(super) fn finish_report(
    conn: &mut PureApiViewerConnection,
    mut outcome: ChatOutcome,
    with_snapshot: bool,
    timeout: Duration,
    output: &mut impl Write,
) -> Result<(), String> {
    let result: Result<(), String> = (|| {
        maybe_request_snapshot(conn, with_snapshot, &mut outcome.responses, timeout)?;
        let bytes = serde_json::to_vec_pretty(&command_output(&conn.hello_ack, &outcome.responses))
            .map_err(|e| format!("serialize output failed: {e}"))?;
        output
            .write_all(&bytes)
            .map_err(|e| format!("write output failed: {e}"))?;
        output
            .write_all(b"\n")
            .map_err(|e| format!("write output failed: {e}"))?;
        output
            .flush()
            .map_err(|e| format!("flush output failed: {e}"))?;
        Ok(())
    })();
    if let Err(error) = result {
        return Err(retained_error(
            &outcome.artifact,
            &format!("canonical chat committed; {error}"),
        ));
    }
    pending_complete(&outcome.artifact).map_err(|error| {
        if outcome.artifact.exists() {
            retained_error(
                &outcome.artifact,
                &format!("canonical chat committed; {error}"),
            )
        } else {
            format!("canonical chat committed; {error}; pending artifact already removed")
        }
    })
}

fn retained_error(path: &Path, error: &str) -> String {
    format!(
        "{error}; original signed request retained at {}. Retry with chat-retry --signed-request-file <that path>; do not create a new chat nonce",
        path.display()
    )
}

pub(super) fn exchange(
    conn: &mut PureApiViewerConnection,
    timeout: Duration,
    input: ChatInput<'_>,
    state_base: &Path,
) -> Result<ChatOutcome, String> {
    let canonical = conn.hello_ack["capabilities"]
        .as_array()
        .is_some_and(|values| values.iter().any(|v| v == "canonical_agent_chat_v1"));
    if !canonical {
        return Err("canonical_agent_chat_v1 capability required".into());
    }
    let deadline = Instant::now() + timeout;
    let (chat, responses, artifact) = prepare_canonical(conn, deadline, input, state_base)?;
    submit_original(conn, deadline, chat, responses, &artifact)
}

pub(super) fn prepare_canonical(
    conn: &mut PureApiViewerConnection,
    deadline: Instant,
    input: ChatInput<'_>,
    state_base: &Path,
) -> Result<(AgentChatRequest, Vec<CollectedResponse>, PathBuf), String> {
    let key = owner_public_key(input.private_key_hex, input.public_key_hex)?;
    conn.send(&ViewerRequest::AuthoritativeRecovery {
        command: AuthoritativeRecoveryCommand::ReconnectSync {
            request: AuthoritativeReconnectSyncRequest {
                player_id: input.player_id.into(),
                session_pubkey: Some(key.clone()),
                last_known_log_cursor: None,
                expected_reorg_epoch: None,
            },
        },
    })?;
    let mut responses = conn.collect_until(
        remaining(deadline)?,
        terminal_recovery,
        "restoring existing owner session (register-session must already be authorized)",
    )?;
    let epoch = match &responses
        .last()
        .ok_or("missing reconnect response")?
        .response
    {
        ViewerResponse::AuthoritativeRecoveryAck { ack }
            if ack.status == AuthoritativeRecoveryStatus::CatchUpReady
                && ack.player_id.as_deref() == Some(input.player_id)
                && ack.session_pubkey.as_deref() == Some(key.as_str())
                && ack
                    .agent_id
                    .as_deref()
                    .is_none_or(|agent| agent == input.agent_id) =>
        {
            ack.reorg_epoch
        }
        _ => return Err("existing owner session recovery rejected or mismatched".into()),
    };
    conn.send(&ViewerRequest::RequestSnapshot)?;
    let snapshot = conn.collect_until(
        remaining(deadline)?,
        terminal_snapshot,
        "priming verified canonical view",
    )?;
    let tick = match &snapshot.last().ok_or("missing snapshot")?.response {
        ViewerResponse::Snapshot { snapshot } => snapshot.time,
        _ => return Err("canonical snapshot unavailable".into()),
    };
    responses.extend(snapshot);
    conn.send(&ViewerRequest::RequestCanonicalAgentOwnerReadContext {
        agent_id: input.agent_id.into(),
    })?;
    let contexts = conn.collect_until(
        remaining(deadline)?,
        |v| matches!(v, ViewerResponse::CanonicalAgentOwnerReadContext { .. }),
        "waiting for owner read context",
    )?;
    let context = match &contexts.last().ok_or("missing owner context")?.response {
        ViewerResponse::CanonicalAgentOwnerReadContext { context } => {
            serde_json::from_value::<OwnerContext>(context.clone()).map_err(|e| e.to_string())?
        }
        _ => return Err("canonical owner context rejected".into()),
    };
    validate_context(&context, &input, &key, epoch, &conn.hello_ack)?;
    responses.extend(contexts);
    let signed =
        authority::sign_read_request(VIEW_PATH, context.request.clone(), input.private_key_hex)?;
    let original = serde_json::to_value(&signed).map_err(|e| e.to_string())?;
    let digest = authority::request_digest(VIEW_PATH, &signed)?;
    conn.send(&ViewerRequest::CanonicalAgentOwnerRead {
        request: original.clone(),
    })?;
    let reads = conn.collect_until(
        remaining(deadline)?,
        |v| matches!(v, ViewerResponse::CanonicalAgentOwnerView { .. }),
        "waiting for authenticated owner view",
    )?;
    let view = match &reads.last().ok_or("missing owner view")?.response {
        ViewerResponse::CanonicalAgentOwnerView {
            version,
            request_digest,
            request,
            view,
        } => {
            if request != &original || request_digest != &digest {
                return Err("owner response does not match original signed read".into());
            }
            let version: ProjectionVersion =
                serde_json::from_value(version.clone()).map_err(|e| e.to_string())?;
            validate_view(&context, &version, view)?;
            view.clone()
        }
        _ => return Err("authenticated owner read rejected".into()),
    };
    responses.extend(reads);
    let nonce = next_u64_id();
    let mut chat = AgentChatRequest {
        agent_id: input.agent_id.into(),
        message: input.message.into(),
        player_id: Some(input.player_id.into()),
        public_key: Some(key.clone()),
        auth: None,
        intent_tick: Some(input.intent_tick.unwrap_or(tick)),
        intent_seq: Some(input.intent_seq.unwrap_or(nonce)),
        world_id: Some(view.world_id),
        reorg_epoch: Some(view.reorg_epoch),
        authority_scope: Some(view.authority_scope),
        replaces_intent_id: view.current_intent_id,
        canonical_authority: Some(view.canonical_authority),
    };
    if chat.intent_seq == Some(0) {
        return Err("canonical intent sequence must be positive".into());
    }
    chat.auth = Some(sign_agent_chat_auth_proof(
        &chat,
        nonce,
        &key,
        input.private_key_hex,
    )?);
    let artifact = pending_save_at(&chat, &context.request.world, &conn.endpoint, state_base)?;
    Ok((chat, responses, artifact))
}

fn owner_public_key(private_key_hex: &str, public_key_hex: Option<&str>) -> Result<String, String> {
    let supplied = resolve_public_key_hex(private_key_hex, public_key_hex)?;
    let bytes = hex::decode(supplied.trim()).map_err(|_| "owner public key must be valid hex")?;
    if bytes.len() != 32 {
        return Err("owner public key must be exactly 32 bytes".into());
    }
    let key = hex::encode(bytes);
    if key != derive_public_key_hex(private_key_hex)? {
        return Err("owner public key does not match local private key".into());
    }
    Ok(key)
}

pub(super) fn submit_original(
    conn: &mut PureApiViewerConnection,
    deadline: Instant,
    chat: AgentChatRequest,
    mut responses: Vec<CollectedResponse>,
    artifact: &Path,
) -> Result<ChatOutcome, String> {
    match wait_committed(conn, deadline, chat, &mut responses) {
        Ok(()) => Ok(ChatOutcome {
            responses,
            artifact: artifact.to_path_buf(),
        }),
        Err(error) => Err(retained_error(artifact, &error)),
    }
}

fn wait_committed(
    conn: &mut PureApiViewerConnection,
    deadline: Instant,
    chat: AgentChatRequest,
    responses: &mut Vec<CollectedResponse>,
) -> Result<(), String> {
    let nonce = chat
        .auth
        .as_ref()
        .ok_or("original owner proof missing")?
        .nonce;
    let request = ViewerRequest::AgentChat {
        request: chat.clone(),
    };
    conn.send(&request)?;
    let mut retry_at = Instant::now() + Duration::from_millis(1500);
    loop {
        let wait = remaining(deadline)?.min(retry_at.saturating_duration_since(Instant::now()));
        if wait.is_zero() {
            conn.send(&request)?;
            retry_at = Instant::now() + Duration::from_millis(1500);
            continue;
        }
        match conn.read_response(wait)? {
            ReadResponseOutcome::Response(response) => {
                match &response.response {
                    ViewerResponse::AgentChatAck { ack } if correlated(ack, &chat, nonce) => {
                        if matches!(ack.status.as_deref(), Some("accepted" | "blocked"))
                            && ack.intent_id.as_ref().is_some_and(|id| !id.is_empty())
                            && ack.accepted_event_seq.is_some()
                        {
                            responses.push(response);
                            return Ok(());
                        }
                        if ack.status.as_deref() != Some("pending") {
                            return Err("canonical ACK lacks a committed receipt".into());
                        }
                    }
                    ViewerResponse::AgentChatError { error }
                        if matching_error(error, &chat)
                            && error.code == "world_service_outcome_unknown" => {}
                    ViewerResponse::AgentChatError { error } if matching_error(error, &chat) => {
                        return Err(format!(
                            "canonical chat rejected: {}: {}",
                            error.code, error.message
                        ));
                    }
                    ViewerResponse::Error { .. } => {
                        return Err("canonical chat transport rejected".into());
                    }
                    _ => {}
                }
                responses.push(response);
            }
            ReadResponseOutcome::TimedOut => {}
            ReadResponseOutcome::Closed => {
                return Err(
                    "canonical chat outcome unknown: connection closed; retain original request identity"
                        .into(),
                );
            }
        }
    }
}

fn remaining(deadline: Instant) -> Result<Duration, String> {
    let duration = deadline.saturating_duration_since(Instant::now());
    if duration.is_zero() {
        Err("canonical chat outcome not committed before deadline".into())
    } else {
        Ok(duration)
    }
}

fn validate_context(
    context: &OwnerContext,
    input: &ChatInput<'_>,
    key: &str,
    epoch: u64,
    hello: &Value,
) -> Result<(), String> {
    context.request.validate().map_err(|e| e.to_string())?;
    let expected = &context.expected;
    let minimum = context
        .request
        .min_commit
        .as_ref()
        .ok_or("owner context needs verified minimum commit")?;
    if context.signing_domain != VIEW_PATH
        || context.signing_bytes_hex
            != hex::encode(authority::signing_bytes(VIEW_PATH, &context.request)?)
        || expected.agent_id != input.agent_id
        || expected.player_id != input.player_id
        || expected.public_key != key
        || expected.reorg_epoch != epoch
        || hello["world_id"].as_str() != Some(expected.world_id.as_str())
        || context.request.world.world_id != expected.world_id
        || context.request.scope_id != format!("agent:{}", input.agent_id)
        || context.request.fixed_commit.is_some()
        || context.request.deadline_unix_ms.is_some()
        || minimum.binding.branch_id != expected.branch_id
        || minimum.binding.reorg_generation != epoch
    {
        return Err("owner signing context identity/domain mismatch".into());
    }
    Ok(())
}

fn validate_view(
    context: &OwnerContext,
    version: &ProjectionVersion,
    view: &CanonicalAgentChatViewV1,
) -> Result<(), String> {
    version.commit.validate().map_err(|e| e.to_string())?;
    let minimum = context
        .request
        .min_commit
        .as_ref()
        .ok_or("missing minimum commit")?;
    let expected = &context.expected;
    if version.commit.world != context.request.world
        || version.commit.binding != minimum.binding
        || !version
            .commit
            .satisfies_minimum(minimum)
            .map_err(|e| e.to_string())?
        || version.visibility_scope != context.request.scope_id
        || version.projection_revision.is_empty()
        || view.agent_id != expected.agent_id
        || view.player_id != expected.player_id
        || view.public_key != expected.public_key
        || view.world_id != expected.world_id
        || view.reorg_epoch != expected.reorg_epoch
        || view.authority_scope != "player_agent_chat"
        || view.canonical_authority.branch_id != expected.branch_id
        || view.canonical_authority.agent_identity_generation == 0
        || context
            .fence
            .as_ref()
            .is_some_and(|fence| fence != &CanonicalAgentOwnerFenceV1::from(view))
    {
        return Err("owner response commit/authority fence mismatch".into());
    }
    Ok(())
}

fn correlated(
    ack: &oasis7_proto::viewer::AgentChatAck<u64>,
    chat: &AgentChatRequest,
    nonce: u64,
) -> bool {
    ack.agent_id == chat.agent_id
        && ack.player_id == chat.player_id
        && ack.intent_tick == chat.intent_tick
        && ack.intent_seq == chat.intent_seq
        && ack.auth_nonce == Some(nonce)
}

fn matching_error(error: &oasis7_proto::viewer::AgentChatError, chat: &AgentChatRequest) -> bool {
    error.agent_id.as_deref() == Some(chat.agent_id.as_str())
}

pub(super) fn retry(
    conn: &mut PureApiViewerConnection,
    timeout: Duration,
    path: &Path,
) -> Result<ChatOutcome, String> {
    if !conn.hello_ack["capabilities"]
        .as_array()
        .is_some_and(|values| values.iter().any(|v| v == "canonical_agent_chat_v1"))
    {
        return Err("chat-retry requires canonical Agent chat capability".into());
    }
    let saved = pending_load(path)?;
    saved.world.validate().map_err(|error| error.to_string())?;
    if saved.version != 1 || saved.endpoint != conn.endpoint {
        return Err("original request is pinned to a different Viewer endpoint/version".into());
    }
    let chat = saved.request;
    let proof = chat
        .auth
        .as_ref()
        .ok_or("original signed owner proof missing")?;
    let verified = oasis7_proto::player_auth::verify_agent_chat_auth_proof(&chat, proof)?;
    if chat.agent_id.is_empty()
        || chat.world_id.is_none()
        || verified.nonce == 0
        || chat.intent_seq.is_none_or(|v| v == 0)
        || chat.intent_tick.is_none()
        || chat.authority_scope.as_deref() != Some("player_agent_chat")
        || chat
            .canonical_authority
            .as_ref()
            .is_none_or(|v| v.branch_id.is_empty() || v.agent_identity_generation == 0)
        || chat.world_id.as_deref() != conn.hello_ack["world_id"].as_str()
        || chat.reorg_epoch.is_none()
    {
        return Err("original canonical chat identity is incomplete or foreign".into());
    }
    let deadline = Instant::now() + timeout;
    conn.send(&ViewerRequest::AuthoritativeRecovery {
        command: AuthoritativeRecoveryCommand::ReconnectSync {
            request: AuthoritativeReconnectSyncRequest {
                player_id: verified.player_id.clone(),
                session_pubkey: Some(verified.public_key.clone()),
                last_known_log_cursor: None,
                expected_reorg_epoch: None,
            },
        },
    })?;
    let mut responses = conn.collect_until(
        remaining(deadline)?,
        terminal_recovery,
        "restoring original owner session",
    )?;
    match &responses
        .last()
        .ok_or("missing reconnect response")?
        .response
    {
        ViewerResponse::AuthoritativeRecoveryAck { ack }
            if ack.status == AuthoritativeRecoveryStatus::CatchUpReady
                && ack.player_id.as_deref() == Some(verified.player_id.as_str())
                && ack.session_pubkey.as_deref() == Some(verified.public_key.as_str())
                && ack.reorg_epoch == chat.reorg_epoch.unwrap()
                && ack
                    .agent_id
                    .as_deref()
                    .is_none_or(|agent| agent == chat.agent_id) => {}
        _ => {
            return Err(
                "original owner session/fence rejected; retained artifact must not be re-signed automatically"
                    .into(),
            );
        }
    }
    conn.send(&ViewerRequest::RequestSnapshot)?;
    responses.extend(conn.collect_until(
        remaining(deadline)?,
        terminal_snapshot,
        "verifying original world",
    )?);
    conn.send(&ViewerRequest::RequestCanonicalAgentOwnerReadContext {
        agent_id: chat.agent_id.clone(),
    })?;
    let contexts = conn.collect_until(
        remaining(deadline)?,
        |response| {
            matches!(
                response,
                ViewerResponse::CanonicalAgentOwnerReadContext { .. }
            )
        },
        "checking original world identity",
    )?;
    let context = match &contexts.last().ok_or("owner context missing")?.response {
        ViewerResponse::CanonicalAgentOwnerReadContext { context } => {
            serde_json::from_value::<OwnerContext>(context.clone()).map_err(|e| e.to_string())?
        }
        _ => return Err("original world identity context rejected".into()),
    };
    let input = ChatInput {
        agent_id: &chat.agent_id,
        player_id: &verified.player_id,
        message: &chat.message,
        private_key_hex: "",
        public_key_hex: None,
        intent_tick: chat.intent_tick,
        intent_seq: chat.intent_seq,
    };
    validate_context(
        &context,
        &input,
        &verified.public_key,
        chat.reorg_epoch.unwrap(),
        &conn.hello_ack,
    )?;
    if context.request.world != saved.world {
        return Err("original genesis/world identity changed; request retained".into());
    }
    responses.extend(contexts);
    submit_original(conn, deadline, chat, responses, path)
}

fn validate_ancestors(path: &Path) -> Result<(), String> {
    let absolute;
    let path = if path.is_absolute() {
        path
    } else {
        absolute = std::env::current_dir()
            .map_err(|e| e.to_string())?
            .join(path);
        absolute.as_path()
    };
    let owner = unsafe { libc::geteuid() };
    let mut current = PathBuf::new();
    for component in path.components() {
        match component {
            Component::RootDir | Component::Normal(_) => current.push(component.as_os_str()),
            _ => return Err("pending state path must use absolute normal components".into()),
        }
        let metadata = match fs::symlink_metadata(&current) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.to_string()),
        };
        let trusted_sticky = metadata.uid() == 0 && metadata.mode() & 0o1000 != 0;
        if !metadata.is_dir()
            || (metadata.uid() != owner && metadata.uid() != 0)
            || (metadata.mode() & 0o022 != 0 && !trusted_sticky)
        {
            return Err(
                "pending state ancestor must be a trusted non-symlink safe directory".into(),
            );
        }
    }
    Ok(())
}

fn ensure_directory(path: &Path, private: bool) -> Result<(), String> {
    validate_ancestors(path)?;
    if !path.exists() {
        let parent = path.parent().ok_or("state directory parent missing")?;
        ensure_directory(parent, false)?;
        fs::DirBuilder::new()
            .mode(0o700)
            .create(path)
            .or_else(|e| {
                if e.kind() == std::io::ErrorKind::AlreadyExists {
                    Ok(())
                } else {
                    Err(e)
                }
            })
            .map_err(|e| e.to_string())?;
        fs::File::open(parent)
            .and_then(|f| f.sync_all())
            .map_err(|e| e.to_string())?;
    }
    let metadata = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if !metadata.is_dir()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.mode() & 0o022 != 0
        || (private && metadata.mode() & 0o777 != 0o700)
    {
        return Err(
            "pending state requires owned safe directories; private application directories must be 0700"
                .into(),
        );
    }
    Ok(())
}

fn pending_save_at(
    chat: &AgentChatRequest,
    world: &WorldIdentity,
    endpoint: &str,
    base: &Path,
) -> Result<PathBuf, String> {
    if !base.is_absolute() {
        return Err("pending state base must be absolute".into());
    }
    ensure_directory(base, false)?;
    let app = base.join("oasis7");
    ensure_directory(&app, true)?;
    let root = app.join("canonical-chat");
    ensure_directory(&root, true)?;
    let nonce = chat.auth.as_ref().ok_or("owner proof missing")?.nonce;
    let dir = root.join(format!(
        "oasis7-canonical-chat-{}-{nonce}",
        std::process::id()
    ));
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&dir)
        .map_err(|e| format!("create private pending directory: {e}"))?;
    let path = dir.join("original-request.json");
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&path)
        .map_err(|e| e.to_string())?;
    let bytes = serde_json::to_vec(&SavedOriginalRequest {
        version: 1,
        endpoint: endpoint.into(),
        world: world.clone(),
        request: chat.clone(),
    })
    .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_PENDING_BYTES {
        return Err("original request exceeds pending artifact limit".into());
    }
    file.write_all(&bytes).map_err(|e| e.to_string())?;
    file.sync_all().map_err(|e| e.to_string())?;
    fs::File::open(&dir)
        .and_then(|f| f.sync_all())
        .map_err(|e| e.to_string())?;
    fs::File::open(dir.parent().ok_or("pending base missing")?)
        .and_then(|f| f.sync_all())
        .map_err(|e| e.to_string())?;
    Ok(path)
}

pub(super) fn pending_load(path: &Path) -> Result<SavedOriginalRequest, String> {
    let parent = path.parent().ok_or("pending artifact parent missing")?;
    validate_ancestors(parent)?;
    let directory = fs::symlink_metadata(parent).map_err(|e| e.to_string())?;
    let owner = unsafe { libc::geteuid() };
    if !directory.is_dir() || directory.uid() != owner || directory.mode() & 0o777 != 0o700 {
        return Err("pending artifact requires an owned private directory".into());
    }
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|e| e.to_string())?;
    let metadata = file.metadata().map_err(|e| e.to_string())?;
    if !metadata.is_file()
        || metadata.uid() != owner
        || metadata.mode() & 0o777 != 0o600
        || metadata.nlink() != 1
        || metadata.len() > MAX_PENDING_BYTES
    {
        return Err("pending artifact must be an owned private bounded regular file".into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_PENDING_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_PENDING_BYTES {
        return Err("pending artifact exceeds size limit".into());
    }
    let raw: Value =
        serde_json::from_slice(&bytes).map_err(|_| "invalid pending artifact JSON".to_string())?;
    let chat: SavedOriginalRequest = serde_json::from_value(raw.clone()).map_err(|_| {
        "invalid pending artifact schema; expected saved canonical request".to_string()
    })?;
    if serde_json::to_value(&chat).map_err(|e| e.to_string())? != raw {
        return Err("pending artifact contains unknown or noncanonical fields".into());
    }
    Ok(chat)
}

fn pending_complete(path: &Path) -> Result<(), String> {
    fs::remove_file(path)
        .map_err(|e| format!("committed; pending artifact removal failed: {e}"))?;
    if let Some(parent) = path.parent() {
        fs::File::open(parent)
            .and_then(|file| file.sync_all())
            .map_err(|e| e.to_string())?;
        if parent
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with("oasis7-canonical-chat-"))
        {
            let _ = fs::remove_dir(parent);
        }
    }
    Ok(())
}
