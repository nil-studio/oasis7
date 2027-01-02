use std::net::TcpStream;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use crate::oasis7_node::NodeRuntime;
use crate::oasis7_runtime::{Action, DomainEvent, RejectReason, World, WorldEventBody};
use oasis7_client_api::runtime_action_auth::{
    MainTokenActionAuthError, extract_inline_agent_claim_auth_proof,
    verify_main_token_runtime_action_auth_for_chain,
};
use serde::{Deserialize, Serialize};

const AGENT_CLAIM_SUBMIT_PATH: &str = "/v1/chain/agent-claim/submit";
const AGENT_CLAIM_RELEASE_PATH: &str = "/v1/chain/agent-claim/release";
const AGENT_CLAIM_ERROR_INVALID_REQUEST: &str = "invalid_request";
const AGENT_CLAIM_ERROR_INVALID_AUTH: &str = "invalid_auth";
const AGENT_CLAIM_ERROR_ACTION_REJECTED: &str = "action_rejected";
const AGENT_CLAIM_ERROR_INTERNAL: &str = "internal_error";
const AGENT_CLAIM_ERROR_SUBMIT_FAILED: &str = "submit_failed";

static NEXT_AGENT_CLAIM_ACTION_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ChainAgentClaimSubmitRequest {
    pub claimer_agent_id: String,
    pub target_agent_id: String,
    pub owner_account_id: String,
    pub chain_id: String,
    pub nonce: u64,
    pub public_key: String,
    pub signature: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "oasis7_client_api::decimal_u128_wire::option"
    )]
    pub max_fee: Option<u128>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sybil_attestation: Option<oasis7_client_api::StarterSybilAttestationV1>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ChainAgentClaimReleaseSubmitRequest {
    pub claimer_agent_id: String,
    pub target_agent_id: String,
    pub owner_account_id: String,
    pub chain_id: String,
    pub nonce: u64,
    pub public_key: String,
    pub signature: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ChainAgentClaimActionPreview {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub claimer_agent_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requester_agent_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_agent_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner_account_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slot_index: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reputation_tier: Option<u8>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "oasis7_client_api::decimal_u128_wire::option"
    )]
    pub requested_total_upfront_amount: Option<u128>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "oasis7_client_api::decimal_u128_wire::option"
    )]
    pub auto_issued_restricted_amount: Option<u128>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub release_ready_at_epoch: Option<u64>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "oasis7_client_api::decimal_u128_wire::option"
    )]
    pub refunded_bond_liquid_amount: Option<u128>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChainAgentClaimActionResponse {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action_id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub submitted_at_unix_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview: Option<ChainAgentClaimActionPreview>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl ChainAgentClaimActionResponse {
    fn success(
        action_id: u64,
        submitted_at_unix_ms: i64,
        preview: ChainAgentClaimActionPreview,
    ) -> Self {
        Self {
            ok: true,
            action_id: Some(action_id),
            submitted_at_unix_ms: Some(submitted_at_unix_ms),
            preview: Some(preview),
            error_code: None,
            error: None,
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "Stable protocol and runtime seam keeps independently validated inputs explicit."
)]
pub fn maybe_handle_agent_claim_request(
    stream: &mut TcpStream,
    request_bytes: &[u8],
    runtime: &Arc<Mutex<NodeRuntime>>,
    method: &str,
    _target: &str,
    path: &str,
    _node_id: &str,
    _world_id: &str,
    execution_world_dir: &Path,
) -> Result<bool, String> {
    match path {
        AGENT_CLAIM_SUBMIT_PATH => {
            if !method.eq_ignore_ascii_case("POST") {
                write_agent_claim_error(
                    stream,
                    405,
                    AGENT_CLAIM_ERROR_INVALID_REQUEST,
                    format!("method {method} is not allowed for {AGENT_CLAIM_SUBMIT_PATH}")
                        .as_str(),
                )?;
                return Ok(true);
            }
            handle_agent_claim_submit(stream, request_bytes, runtime, execution_world_dir)?;
            Ok(true)
        }
        AGENT_CLAIM_RELEASE_PATH => {
            if !method.eq_ignore_ascii_case("POST") {
                write_agent_claim_error(
                    stream,
                    405,
                    AGENT_CLAIM_ERROR_INVALID_REQUEST,
                    format!("method {method} is not allowed for {AGENT_CLAIM_RELEASE_PATH}")
                        .as_str(),
                )?;
                return Ok(true);
            }
            handle_agent_claim_release(stream, request_bytes, runtime, execution_world_dir)?;
            Ok(true)
        }
        _ => Ok(false),
    }
}

fn parse_json_request<T: for<'de> Deserialize<'de>>(request_bytes: &[u8]) -> Result<T, String> {
    let body = super::feedback_submit_api::extract_http_json_body(request_bytes)
        .map_err(|err| format!("invalid agent claim request body: {err}"))?;
    serde_json::from_slice(body).map_err(|err| format!("invalid agent claim request: {err}"))
}

fn normalize_required_claim_field(raw: &str, label: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(format!("agent claim {label} cannot be empty"));
    }
    Ok(trimmed.to_string())
}

fn handle_agent_claim_submit(
    stream: &mut TcpStream,
    request_bytes: &[u8],
    runtime: &Arc<Mutex<NodeRuntime>>,
    execution_world_dir: &Path,
) -> Result<(), String> {
    let request = match parse_json_request::<ChainAgentClaimSubmitRequest>(request_bytes) {
        Ok(request) => request,
        Err(err) => {
            return write_agent_claim_error(
                stream,
                400,
                AGENT_CLAIM_ERROR_INVALID_REQUEST,
                err.as_str(),
            );
        }
    };
    let action = match build_signed_claim_action(request) {
        Ok(action) => action,
        Err(err) => {
            return write_agent_claim_error(
                stream,
                400,
                AGENT_CLAIM_ERROR_INVALID_REQUEST,
                err.as_str(),
            );
        }
    };
    handle_agent_claim_action(stream, runtime, execution_world_dir, action)
}

fn handle_agent_claim_release(
    stream: &mut TcpStream,
    request_bytes: &[u8],
    runtime: &Arc<Mutex<NodeRuntime>>,
    execution_world_dir: &Path,
) -> Result<(), String> {
    let request = match parse_json_request::<ChainAgentClaimReleaseSubmitRequest>(request_bytes) {
        Ok(request) => request,
        Err(err) => {
            return write_agent_claim_error(
                stream,
                400,
                AGENT_CLAIM_ERROR_INVALID_REQUEST,
                err.as_str(),
            );
        }
    };
    let action = match build_signed_release_action(request) {
        Ok(action) => action,
        Err(err) => {
            return write_agent_claim_error(
                stream,
                400,
                AGENT_CLAIM_ERROR_INVALID_REQUEST,
                err.as_str(),
            );
        }
    };
    handle_agent_claim_action(stream, runtime, execution_world_dir, action)
}

fn build_signed_claim_action(request: ChainAgentClaimSubmitRequest) -> Result<Action, String> {
    let claimer_agent_id =
        normalize_required_claim_field(&request.claimer_agent_id, "claimer_agent_id")?;
    let target_agent_id =
        normalize_required_claim_field(&request.target_agent_id, "target_agent_id")?;
    let owner_account_id =
        normalize_required_claim_field(&request.owner_account_id, "owner_account_id")?;
    oasis7_world_state::main_token::parse_canonical_main_token_user_account_pubkey(
        owner_account_id.as_str(),
    )
    .map_err(|err| format!("invalid owner_account_id: {err}"))?;
    let chain_id = normalize_required_claim_field(&request.chain_id, "chain_id")?;
    if request.nonce == 0 {
        return Err("agent claim nonce must be > 0".to_string());
    }
    if request.max_fee == Some(0) {
        return Err("agent claim max_fee must be > 0 when present".to_string());
    }
    let public_key = normalize_required_claim_field(&request.public_key, "public_key")?;
    let signature = normalize_required_claim_field(&request.signature, "signature")?;
    Ok(
        oasis7_client_api::build_claim_agent_signed_action_with_fee_and_attestation(
            claimer_agent_id,
            target_agent_id,
            owner_account_id,
            chain_id,
            request.nonce,
            public_key,
            signature,
            request.max_fee,
            request.sybil_attestation,
        ),
    )
}

fn build_signed_release_action(
    request: ChainAgentClaimReleaseSubmitRequest,
) -> Result<Action, String> {
    let claimer_agent_id =
        normalize_required_claim_field(&request.claimer_agent_id, "claimer_agent_id")?;
    let target_agent_id =
        normalize_required_claim_field(&request.target_agent_id, "target_agent_id")?;
    let owner_account_id =
        normalize_required_claim_field(&request.owner_account_id, "owner_account_id")?;
    oasis7_world_state::main_token::parse_canonical_main_token_user_account_pubkey(
        owner_account_id.as_str(),
    )
    .map_err(|err| format!("invalid owner_account_id: {err}"))?;
    let chain_id = normalize_required_claim_field(&request.chain_id, "chain_id")?;
    if request.nonce == 0 {
        return Err("agent claim release nonce must be > 0".to_string());
    }
    let public_key = normalize_required_claim_field(&request.public_key, "public_key")?;
    let signature = normalize_required_claim_field(&request.signature, "signature")?;
    Ok(Action::ReleaseAgentClaim {
        claimer_agent_id,
        target_agent_id,
        owner_account_id: Some(owner_account_id),
        chain_id: Some(chain_id),
        nonce: Some(request.nonce),
        public_key: Some(public_key),
        signature: Some(signature),
    })
}

fn verify_inline_claim_action_auth(
    action: &Action,
    expected_chain_id: &str,
) -> Result<(), (u16, &'static str, String)> {
    let proof = extract_inline_agent_claim_auth_proof(action)
        .map_err(map_claim_auth_error)?
        .ok_or_else(|| {
            (
                400,
                AGENT_CLAIM_ERROR_INVALID_REQUEST,
                "agent claim owner signature proof is required".to_string(),
            )
        })?;
    verify_main_token_runtime_action_auth_for_chain(action, &proof, expected_chain_id)
        .map(|_| ())
        .map_err(map_claim_auth_error)
}

fn map_claim_auth_error(err: MainTokenActionAuthError) -> (u16, &'static str, String) {
    match err {
        MainTokenActionAuthError::InvalidRequest(msg) => {
            if msg.contains("chain_id mismatch") || msg.contains("chain_id does not match") {
                (401, AGENT_CLAIM_ERROR_INVALID_AUTH, msg)
            } else {
                (400, AGENT_CLAIM_ERROR_INVALID_REQUEST, msg)
            }
        }
        MainTokenActionAuthError::InvalidSignature(msg)
        | MainTokenActionAuthError::AccountMismatch(msg)
        | MainTokenActionAuthError::UnsupportedAction(msg) => {
            (401, AGENT_CLAIM_ERROR_INVALID_AUTH, msg)
        }
    }
}

fn handle_agent_claim_action(
    stream: &mut TcpStream,
    runtime: &Arc<Mutex<NodeRuntime>>,
    execution_world_dir: &Path,
    action: Action,
) -> Result<(), String> {
    let Ok(expected_chain_id) = runtime.lock().map(|g| g.effective_chain_id().to_string()) else {
        return write_agent_claim_error(
            stream,
            502,
            AGENT_CLAIM_ERROR_INTERNAL,
            "failed to lock node runtime for agent claim auth",
        );
    };
    if let Err((status, code, msg)) =
        verify_inline_claim_action_auth(&action, expected_chain_id.as_str())
    {
        return write_agent_claim_error(stream, status, code, msg.as_str());
    }
    let preview = match preflight_agent_claim_action(execution_world_dir, action.clone()) {
        Ok(preview) => preview,
        Err((error_code, error)) => {
            write_agent_claim_error(stream, 409, error_code.as_str(), error.as_str())?;
            return Ok(());
        }
    };
    let action_id = match submit_runtime_action(runtime, action) {
        Ok(action_id) => action_id,
        Err(err) => {
            write_agent_claim_error(stream, 502, AGENT_CLAIM_ERROR_SUBMIT_FAILED, err.as_str())?;
            return Ok(());
        }
    };
    let response = ChainAgentClaimActionResponse::success(action_id, super::now_unix_ms(), preview);
    write_agent_claim_json_response(stream, 200, &response)
}

pub fn preflight_agent_claim_action(
    execution_world_dir: &Path,
    action: Action,
) -> Result<ChainAgentClaimActionPreview, (String, String)> {
    let cached_view =
        super::execution_bridge::load_cached_execution_world_for_preflight(execution_world_dir)
            .map_err(|err| {
                (
                    AGENT_CLAIM_ERROR_INTERNAL.to_string(),
                    format!("load execution world failed: {err}"),
                )
            })?;
    let mut world = cached_view
        .materialize_dry_run_world()
        .map_err(|err| (AGENT_CLAIM_ERROR_INTERNAL.to_string(), err))?;
    let journal_len_before = world.journal().events.len();
    world.submit_action(action);
    world.step().map_err(|err| {
        (
            AGENT_CLAIM_ERROR_INTERNAL.to_string(),
            format!("agent claim preflight step failed: {err:?}"),
        )
    })?;
    extract_agent_claim_preview(&world, journal_len_before)
}

fn extract_agent_claim_preview(
    world: &World,
    journal_len_before: usize,
) -> Result<ChainAgentClaimActionPreview, (String, String)> {
    for event in &world.journal().events[journal_len_before..] {
        let WorldEventBody::Domain(domain_event) = &event.body else {
            continue;
        };
        match domain_event {
            DomainEvent::ActionRejected { reason, .. } => {
                return Err(reject_reason_to_api_error(reason));
            }
            DomainEvent::AgentClaimed {
                claimer_agent_id,
                target_agent_id,
                slot_index,
                reputation_tier,
                activation_fee_amount,
                claim_bond_amount,
                upkeep_per_epoch,
                auto_issued_restricted_amount,
                owner_account_id,
                ..
            } => {
                return Ok(ChainAgentClaimActionPreview {
                    claimer_agent_id: Some(claimer_agent_id.clone()),
                    target_agent_id: Some(target_agent_id.clone()),
                    owner_account_id: owner_account_id.clone(),
                    slot_index: Some(*slot_index),
                    reputation_tier: Some(*reputation_tier),
                    requested_total_upfront_amount: Some(
                        into_u128(*activation_fee_amount)
                            .saturating_add(into_u128(*claim_bond_amount))
                            .saturating_add(into_u128(*upkeep_per_epoch)),
                    ),
                    auto_issued_restricted_amount: (into_u128(*auto_issued_restricted_amount) > 0)
                        .then_some(into_u128(*auto_issued_restricted_amount)),
                    ..ChainAgentClaimActionPreview::default()
                });
            }
            DomainEvent::AgentClaimReleaseRequested {
                claimer_agent_id,
                target_agent_id,
                ready_at_epoch,
                owner_account_id,
                ..
            } => {
                return Ok(ChainAgentClaimActionPreview {
                    claimer_agent_id: Some(claimer_agent_id.clone()),
                    requester_agent_id: Some(claimer_agent_id.clone()),
                    target_agent_id: Some(target_agent_id.clone()),
                    owner_account_id: owner_account_id.clone(),
                    release_ready_at_epoch: Some(*ready_at_epoch),
                    ..ChainAgentClaimActionPreview::default()
                });
            }
            DomainEvent::AgentClaimReleased {
                claimer_agent_id,
                target_agent_id,
                released_at_epoch,
                refunded_bond_liquid_amount,
                ..
            } => {
                return Ok(ChainAgentClaimActionPreview {
                    claimer_agent_id: Some(claimer_agent_id.clone()),
                    requester_agent_id: Some(claimer_agent_id.clone()),
                    target_agent_id: Some(target_agent_id.clone()),
                    release_ready_at_epoch: Some(*released_at_epoch),
                    refunded_bond_liquid_amount: Some(into_u128(*refunded_bond_liquid_amount)),
                    ..ChainAgentClaimActionPreview::default()
                });
            }
            _ => {}
        }
    }
    Err((
        AGENT_CLAIM_ERROR_INTERNAL.to_string(),
        "agent claim preflight produced no terminal event".to_string(),
    ))
}

fn reject_reason_to_api_error(reason: &RejectReason) -> (String, String) {
    match reason {
        RejectReason::AgentAlreadyExists { agent_id } => (
            AGENT_CLAIM_ERROR_ACTION_REJECTED.to_string(),
            format!("agent already exists: {agent_id}"),
        ),
        RejectReason::AgentNotFound { agent_id } => (
            AGENT_CLAIM_ERROR_ACTION_REJECTED.to_string(),
            format!("agent not found: {agent_id}"),
        ),
        RejectReason::AgentsNotCoLocated {
            agent_id,
            other_agent_id,
        } => (
            AGENT_CLAIM_ERROR_ACTION_REJECTED.to_string(),
            format!("agents not co-located: agent_id={agent_id} other_agent_id={other_agent_id}"),
        ),
        RejectReason::InvalidAmount { amount } => (
            AGENT_CLAIM_ERROR_ACTION_REJECTED.to_string(),
            format!("invalid amount: {amount}"),
        ),
        RejectReason::InsufficientResource {
            agent_id,
            kind,
            requested,
            available,
        } => (
            AGENT_CLAIM_ERROR_ACTION_REJECTED.to_string(),
            format!(
                "insufficient resource: agent_id={agent_id} kind={kind:?} requested={requested} available={available}"
            ),
        ),
        RejectReason::InsufficientResources { deficits } => (
            AGENT_CLAIM_ERROR_ACTION_REJECTED.to_string(),
            format!("insufficient resources: {deficits:?}"),
        ),
        RejectReason::InsufficientMaterial {
            material_kind,
            requested,
            available,
        } => (
            AGENT_CLAIM_ERROR_ACTION_REJECTED.to_string(),
            format!(
                "insufficient material: material_kind={material_kind} requested={requested} available={available}"
            ),
        ),
        RejectReason::MaterialTransferDistanceExceeded {
            distance_km,
            max_distance_km,
        } => (
            AGENT_CLAIM_ERROR_ACTION_REJECTED.to_string(),
            format!(
                "material transfer distance exceeded: distance_km={distance_km} max_distance_km={max_distance_km}"
            ),
        ),
        RejectReason::MaterialTransitCapacityExceeded {
            in_flight,
            max_in_flight,
        } => (
            AGENT_CLAIM_ERROR_ACTION_REJECTED.to_string(),
            format!(
                "material transit capacity exceeded: in_flight={in_flight} max_in_flight={max_in_flight}"
            ),
        ),
        RejectReason::FactoryNotFound { factory_id } => (
            AGENT_CLAIM_ERROR_ACTION_REJECTED.to_string(),
            format!("factory not found: {factory_id}"),
        ),
        RejectReason::FactoryBusy {
            factory_id,
            active_jobs,
            recipe_slots,
        } => (
            AGENT_CLAIM_ERROR_ACTION_REJECTED.to_string(),
            format!(
                "factory busy: factory_id={factory_id} active_jobs={active_jobs} recipe_slots={recipe_slots}"
            ),
        ),
        RejectReason::RuleDenied { notes } => (
            AGENT_CLAIM_ERROR_ACTION_REJECTED.to_string(),
            notes.join(" | "),
        ),
    }
}

fn submit_runtime_action(runtime: &Arc<Mutex<NodeRuntime>>, action: Action) -> Result<u64, String> {
    let payload = build_runtime_action_payload(action)?;
    let action_id = next_agent_claim_action_id()?;
    runtime
        .lock()
        .map_err(|_| "failed to lock node runtime for agent claim submit".to_string())?
        .submit_consensus_action_payload(action_id, payload)
        .map_err(|err| format!("agent claim submit failed: {err}"))?;
    Ok(action_id)
}

#[doc(hidden)]
pub fn build_runtime_action_payload(action: Action) -> Result<Vec<u8>, String> {
    super::runtime_submission::encode_action(action, None)
        .map_err(|err| format!("encode agent claim consensus action payload failed: {err}"))
}

fn next_agent_claim_action_id() -> Result<u64, String> {
    super::runtime_submission::next_submit_action_id(&NEXT_AGENT_CLAIM_ACTION_ID, "agent claim")
}

fn write_agent_claim_error(
    stream: &mut TcpStream,
    status_code: u16,
    error_code: &str,
    error: &str,
) -> Result<(), String> {
    super::runtime_submission::write_action_submit_error(
        stream,
        status_code,
        error_code,
        error,
        "agent claim response",
    )
}

fn write_agent_claim_json_response(
    stream: &mut TcpStream,
    status_code: u16,
    payload: &ChainAgentClaimActionResponse,
) -> Result<(), String> {
    super::runtime_submission::write_submit_json_response(
        stream,
        status_code,
        payload,
        "agent claim response",
        false,
    )
}

#[doc(hidden)]
pub fn reset_agent_claim_api_state_for_tests() {
    NEXT_AGENT_CLAIM_ACTION_ID.store(1, Ordering::Relaxed);
}

fn into_u128<T: Into<u128>>(value: T) -> u128 {
    value.into()
}
