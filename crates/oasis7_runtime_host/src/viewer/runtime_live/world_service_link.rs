use super::super::protocol::{CollectDataCommand, GameplayActionAck, GameplayActionError};
use super::chain_link::PreparedChainLinkedRuntimeUpdate;
use super::*;
use crate::world_service::client::{
    RemoteWorldServiceClient, WorldServiceClientConfig, WorldServiceClientError, WorldServicePort,
};
use crate::world_service::verified_view::VerifiedWorldView;
use oasis7_client_api::world_service::{
    CommitRef, ContractError, EventCursor, ReadWorldChangesRequest, ReadWorldViewRequest,
    RequestCorrelation, SubmitIntentRequest, SubmitObservation, WORLD_SERVICE_CONTRACT_VERSION,
};

#[cfg(all(test, feature = "test_tier_full"))]
mod coherence_tests;
mod formal_refresh;
#[cfg(all(test, feature = "test_tier_full"))]
mod formal_tests;

pub(super) fn coherence_trace_request_kind(request: &ViewerRequest) -> &'static str {
    match request {
        ViewerRequest::HelloV2 { .. } => "hello_v2",
        ViewerRequest::RequestSnapshot => "request_snapshot",
        ViewerRequest::AuthoritativeRecovery { .. } => "authoritative_recovery",
        ViewerRequest::PlaybackControl { .. } => "playback_control",
        ViewerRequest::LiveControl { .. } => "live_control",
        _ => "other",
    }
}

fn same_cursor_history(left: &EventCursor, right: &EventCursor) -> bool {
    left.stream_id == right.stream_id && left.scope_id == right.scope_id && left.era == right.era
}

fn coherence_refresh_eligible(
    baseline: &EventCursor,
    requested: &EventCursor,
    target: &EventCursor,
    changes: &EventCursor,
    refresh_used: bool,
) -> Result<bool, ContractError> {
    if refresh_used
        || !same_cursor_history(baseline, requested)
        || !same_cursor_history(baseline, target)
        || !same_cursor_history(baseline, changes)
        || target.sequence < baseline.sequence
        || requested.sequence < baseline.sequence
        || requested.sequence > target.sequence
        || changes.sequence < requested.sequence
    {
        return Ok(false);
    }
    if !target.commit.satisfies_minimum(&baseline.commit)?
        || !requested.commit.satisfies_minimum(&baseline.commit)?
        || !target.commit.satisfies_minimum(&requested.commit)?
        || !changes.commit.satisfies_minimum(&requested.commit)?
    {
        return Ok(false);
    }
    Ok(!target.commit.satisfies_minimum(&changes.commit)?)
}

fn coherence_refresh_target_valid(
    baseline: &EventCursor,
    requested: &EventCursor,
    sampled_target: &EventCursor,
    changes: &EventCursor,
    refreshed: &EventCursor,
    projection_commit: &CommitRef,
) -> Result<bool, ContractError> {
    if !same_cursor_history(baseline, requested)
        || !same_cursor_history(baseline, sampled_target)
        || !same_cursor_history(baseline, changes)
        || !same_cursor_history(baseline, refreshed)
        || refreshed.sequence < baseline.sequence
        || refreshed.sequence < requested.sequence
        || refreshed.sequence < sampled_target.sequence
        || refreshed.sequence < changes.sequence
        || refreshed.commit != *projection_commit
    {
        return Ok(false);
    }
    Ok(refreshed.commit.satisfies_minimum(&baseline.commit)?
        && refreshed.commit.satisfies_minimum(&requested.commit)?
        && refreshed.commit.satisfies_minimum(&sampled_target.commit)?
        && refreshed.commit.satisfies_minimum(&changes.commit)?)
}

#[derive(Clone, Copy)]
pub(super) struct WorldServiceCoherenceTraceContext {
    pub(super) caller_phase: &'static str,
    pub(super) request_kind: &'static str,
    pub(super) session_fence: &'static str,
}

#[cfg(any(test, feature = "test_tier_required"))]
struct CursorRelationFlags {
    stream_equal: bool,
    scope_equal: bool,
    era_equal: bool,
    sequence_order: &'static str,
}

#[cfg(any(test, feature = "test_tier_required"))]
impl CursorRelationFlags {
    fn between(left: &EventCursor, right: &EventCursor) -> Self {
        Self {
            stream_equal: left.stream_id == right.stream_id,
            scope_equal: left.scope_id == right.scope_id,
            era_equal: left.era == right.era,
            sequence_order: order(left.sequence, right.sequence),
        }
    }
}

#[cfg(any(test, feature = "test_tier_required"))]
struct CommitRelationFlags {
    world_id_equal: bool,
    genesis_digest_equal: bool,
    provider_world_id_equal: bool,
    branch_id_equal: bool,
    finality_ref_equal: bool,
    reorg_generation_equal: bool,
    governing_manifest_ref_equal: bool,
    authority_generation_equal: bool,
    permission_generation_equal: bool,
    position_order: &'static str,
    execution_block_hash_equal: bool,
    state_root_ref_equal: bool,
}

#[cfg(any(test, feature = "test_tier_required"))]
impl CommitRelationFlags {
    fn between(left: &CommitRef, right: &CommitRef) -> Self {
        Self {
            world_id_equal: left.world.world_id == right.world.world_id,
            genesis_digest_equal: left.world.genesis_digest == right.world.genesis_digest,
            provider_world_id_equal: left.binding.provider_world_id
                == right.binding.provider_world_id,
            branch_id_equal: left.binding.branch_id == right.binding.branch_id,
            finality_ref_equal: left.binding.finality_ref == right.binding.finality_ref,
            reorg_generation_equal: left.binding.reorg_generation == right.binding.reorg_generation,
            governing_manifest_ref_equal: left.binding.governing_manifest_ref
                == right.binding.governing_manifest_ref,
            authority_generation_equal: left.binding.authority_generation
                == right.binding.authority_generation,
            permission_generation_equal: left.binding.permission_generation
                == right.binding.permission_generation,
            position_order: order(left.position, right.position),
            execution_block_hash_equal: left.execution_block_hash == right.execution_block_hash,
            state_root_ref_equal: left.state_root_ref == right.state_root_ref,
        }
    }
}

#[cfg(any(test, feature = "test_tier_required"))]
fn order(left: u64, right: u64) -> &'static str {
    match left.cmp(&right) {
        std::cmp::Ordering::Less => "less",
        std::cmp::Ordering::Equal => "equal",
        std::cmp::Ordering::Greater => "greater",
    }
}

#[cfg(any(test, feature = "test_tier_required"))]
fn minimum_comparison_name(satisfied: bool) -> &'static str {
    if satisfied {
        "satisfied"
    } else {
        "not_satisfied"
    }
}

#[cfg(any(test, feature = "test_tier_required"))]
fn minimum_error_name(error: &oasis7_client_api::world_service::ContractError) -> &'static str {
    match error.0 {
        "incompatible world or execution binding" => "incompatible_world_or_binding",
        "conflicting commit references" => "conflicting_commit_references",
        _ => "invalid_commit_reference",
    }
}

#[cfg(any(test, feature = "test_tier_required"))]
fn coherence_trace_enabled() -> bool {
    std::env::var("PRE2_WORLD_COHERENCE_TRACE").is_ok_and(|value| value == "1")
}

#[cfg(any(test, feature = "test_tier_required"))]
#[expect(
    clippy::too_many_arguments,
    reason = "The diagnostic compares four distinct cursor boundaries and the authenticated view without copying their payloads"
)]
fn trace_world_service_coherence_failure(
    context: WorldServiceCoherenceTraceContext,
    config: &WorldServiceClientConfig,
    baseline: &EventCursor,
    requested: &EventCursor,
    changes: &EventCursor,
    view: &EventCursor,
    view_commit: &CommitRef,
    view_visibility_scope: &str,
    minimum_comparison: &'static str,
) {
    if !coherence_trace_enabled() {
        return;
    }
    let config_scope_world_matches = config.expected_world.world_id == view_commit.world.world_id;
    let config_scope_genesis_matches =
        config.expected_world.genesis_digest == view_commit.world.genesis_digest;
    let baseline_changes_commit = CommitRelationFlags::between(&baseline.commit, &changes.commit);
    let request_changes_commit = CommitRelationFlags::between(&requested.commit, &changes.commit);
    let view_changes_commit = CommitRelationFlags::between(view_commit, &changes.commit);
    let view_version_cursor_commit = CommitRelationFlags::between(view_commit, &view.commit);
    eprintln!(
        "PRE2_WORLD_COHERENCE_TRACE schema=v1 caller_phase={} request_kind={} session_fence={} minimum_comparison={} config_world_id_equal={} config_genesis_digest_equal={} config_scope_id_equal={} view_visibility_scope_equal={} baseline_to_changes_cursor={:?} request_to_changes_cursor={:?} changes_to_view_cursor={:?} baseline_to_changes_commit={:?} request_to_changes_commit={:?} view_version_to_changes_commit={:?} view_version_to_cursor_commit={:?}",
        context.caller_phase,
        context.request_kind,
        context.session_fence,
        minimum_comparison,
        config_scope_world_matches,
        config_scope_genesis_matches,
        config.scope_id == view.scope_id,
        config.scope_id == view_visibility_scope,
        CursorRelationFlags::between(baseline, changes),
        CursorRelationFlags::between(requested, changes),
        CursorRelationFlags::between(changes, view),
        baseline_changes_commit,
        request_changes_commit,
        view_changes_commit,
        view_version_cursor_commit,
    );
}

#[derive(Debug)]
pub(super) struct WorldServiceGameplaySubmission {
    runtime_action_id: u64,
    consensus_action_payload_hash: Option<String>,
    status: &'static str,
    accepted_at_tick: u64,
}

impl WorldServiceGameplaySubmission {
    pub(super) fn into_ack(
        self,
        server: &mut ViewerRuntimeLiveServer,
        player_id: String,
        action_id: String,
        target_agent_id: String,
    ) -> GameplayActionAck {
        if self.runtime_action_id != 0 {
            server
                .runtime_action_players
                .insert(self.runtime_action_id, player_id.clone());
        }
        GameplayActionAck {
            submission_status: Some(self.status.into()),
            consensus_action_payload_hash: self.consensus_action_payload_hash,
            action_id,
            target_agent_id,
            player_id,
            runtime_action_id: self.runtime_action_id,
            accepted_at_tick: self.accepted_at_tick,
            message: Some(
                if self.status == "committed" {
                    "original request already committed; inspect the receipt for effects"
                } else {
                    "received by world service; await committed outcome"
                }
                .into(),
            ),
        }
    }
}

pub(super) struct PreparedWorldServiceSubmission {
    pub(super) gameplay_original: Option<Vec<u8>>,
    pub(super) correlation: RequestCorrelation,
    pub(super) outcome: Result<SubmitObservation<serde_json::Value>, String>,
    pub(super) admission_error: Option<GameplayActionError>,
    pub(super) feedback_origin: Option<super::gameplay_feedback_scope::GameplayFeedbackOrigin>,
}

fn submit_original(
    client: &RemoteWorldServiceClient,
    correlation: &RequestCorrelation,
    payload: crate::world_service::WorldServicePayloadV1,
) -> Result<SubmitObservation<serde_json::Value>, String> {
    let gameplay = matches!(
        payload,
        crate::world_service::WorldServicePayloadV1::GameplayJson(_)
    );
    match client.submit(SubmitIntentRequest {
        contract_version: WORLD_SERVICE_CONTRACT_VERSION,
        correlation: correlation.clone(),
        deadline_unix_ms: None,
        signed_payload: payload,
    }) {
        // An HTTP error can follow an accepted enqueue (e.g. failed pending
        // capture). Only a verified outcome can establish terminal rejection.
        Err(WorldServiceClientError::Assurance(_) | WorldServiceClientError::Rejected { .. })
            if gameplay =>
        {
            Ok(SubmitObservation::OutcomeUnknown(correlation.clone()))
        }
        result => result.map_err(|error| error.to_string()),
    }
}

impl ViewerRuntimeLiveServer {
    pub(super) fn prepare_shared_world_service_submission(
        shared: &Arc<Mutex<Self>>,
        request: &ViewerRequest,
    ) -> Result<Option<PreparedWorldServiceSubmission>, ViewerRuntimeLiveServerError> {
        let (config, query_state) = {
            let server = lock_shared_server(shared)?;
            if server.authoritative_recovery_write_fence.is_some() {
                return Ok(None);
            }
            (
                server.config.world_service.clone(),
                server.world_service_query_state.clone(),
            )
        };
        let Some(config) = config else {
            return Ok(None);
        };
        let payload = match request {
            ViewerRequest::AgentChat { request } => {
                crate::world_service::WorldServicePayloadV1::AgentChat(request.clone())
            }
            ViewerRequest::GameplayAction { request }
                if !super::player_gameplay::is_capability_backpressure_action_id(
                    &request.action_id,
                ) && !super::player_gameplay::is_spatial_beacon_action_id(
                    &request.action_id,
                ) =>
            {
                crate::world_service::WorldServicePayloadV1::GameplayJson(
                    serde_json::to_vec(request)
                        .map_err(|e| ViewerRuntimeLiveServerError::Serde(e.to_string()))?,
                )
            }
            ViewerRequest::CollectData { command }
                if matches!(command, CollectDataCommand::Submit { .. }) =>
            {
                crate::world_service::WorldServicePayloadV1::GameplayJson(
                    serde_json::to_vec(command)
                        .map_err(|e| ViewerRuntimeLiveServerError::Serde(e.to_string()))?,
                )
            }
            _ => return Ok(None),
        };
        let correlation =
            match crate::world_service::derive_correlation(config.expected_world.clone(), &payload)
            {
                Ok(correlation) => correlation,
                Err(_) => return Ok(None), // local admission returns the auth error
            };
        // Authenticate the Viewer session before crossing the canonical Submit
        // boundary. This lock protects admission only, never HTTP I/O.
        let admission = {
            use super::super::auth::{
                verify_collect_data_auth_proof, verify_gameplay_action_auth_proof,
            };
            let mut server = lock_shared_server(shared)?;
            let verified = match request {
                ViewerRequest::AgentChat { request } => request
                    .auth
                    .as_ref()
                    .ok_or_else(|| "auth proof required".to_string())
                    .and_then(|auth| crate::viewer::verify_agent_chat_auth_proof(request, auth)),
                ViewerRequest::GameplayAction { request } => request
                    .auth
                    .as_ref()
                    .ok_or_else(|| "auth proof required".to_string())
                    .and_then(|auth| verify_gameplay_action_auth_proof(request, auth)),
                ViewerRequest::CollectData { command } => {
                    let CollectDataCommand::Submit { request } = command else {
                        unreachable!()
                    };
                    request
                        .auth
                        .as_ref()
                        .ok_or_else(|| "auth proof required".to_string())
                        .and_then(|auth| verify_collect_data_auth_proof(command, auth))
                }
                _ => unreachable!("only signed mutation requests were prepared"),
            };
            verified
                .and_then(|verified| {
                    server
                        .session_policy
                        .validate_known_session_key(&verified.player_id, &verified.public_key)
                        .map(|_| ())?;
                    Ok(verified)
                })
                .map_err(|message| GameplayActionError {
                    code: super::session_policy::map_session_policy_error_code(&message).into(),
                    message,
                    action_id: None,
                    target_agent_id: None,
                })
                .and_then(|verified| {
                    if let ViewerRequest::GameplayAction { request } = request
                        && request.action_id == crate::viewer::ACTION_CLAIM_FIRST_AGENT
                    {
                        let runtime_state = server
                            .verified_world_view
                            .as_ref()
                            .map(|view| &view.projection().state)
                            .unwrap_or_else(|| server.world.state());
                        if let Some((code, message)) = server
                            .world_service_first_agent_claim_block_reason(
                                runtime_state,
                                request.target_agent_id.as_str(),
                            )
                        {
                            return Err(GameplayActionError {
                                code: code.into(),
                                message: message.into(),
                                action_id: Some(request.action_id.clone()),
                                target_agent_id: Some(request.target_agent_id.clone()),
                            });
                        }
                    }
                    Ok(server.new_gameplay_feedback_origin(&verified))
                })
        };
        let feedback_origin = match admission {
            Ok(origin) => origin,
            Err(admission_error) => {
                return Ok(Some(PreparedWorldServiceSubmission {
                    gameplay_original: None,
                    correlation,
                    outcome: Err("Viewer admission rejected before service submission".into()),
                    admission_error: Some(admission_error),
                    feedback_origin: None,
                }));
            }
        };
        let client = RemoteWorldServiceClient::new(config)
            .map_err(|e| ViewerRuntimeLiveServerError::Init(e.to_string()))?
            .with_query_state(query_state);
        let gameplay_original = match &payload {
            crate::world_service::WorldServicePayloadV1::GameplayJson(bytes) => Some(bytes.clone()),
            _ => None,
        };
        let outcome = submit_original(&client, &correlation, payload);
        Ok(Some(PreparedWorldServiceSubmission {
            gameplay_original,
            correlation,
            outcome,
            admission_error: None,
            feedback_origin,
        }))
    }
    // The session can be revoked while Submit is outside the Viewer mutex.
    // If dispatch rejected the session before consuming its response, retain
    // the admitted original for lookup without granting feedback to a new owner.
    pub(super) fn finish_prepared_submission(&mut self) {
        use oasis7_client_api::world_service::IntentOutcome;
        let Some(prepared) = self.prepared_world_service_submission.take() else {
            return;
        };
        let Some(bytes) = prepared.gameplay_original else {
            return;
        };
        if prepared.admission_error.is_some()
            || matches!(
                &prepared.outcome,
                Ok(SubmitObservation::Response(response))
                    if response.validate(&prepared.correlation).is_ok()
                        && matches!(response.outcome, IntentOutcome::Rejected { .. } | IntentOutcome::Expired)
            )
        {
            return;
        }
        self.pending_gameplay_feedback_origin(&prepared.correlation, prepared.feedback_origin);
        self.remember_pending_world_service_gameplay(
            prepared.correlation,
            crate::world_service::WorldServicePayloadV1::GameplayJson(bytes),
        );
    }

    pub(super) fn submit_world_service_gameplay<T: serde::Serialize>(
        &mut self,
        original: &T,
    ) -> Result<WorldServiceGameplaySubmission, GameplayActionError> {
        use oasis7_client_api::world_service::IntentOutcome;
        let bytes = serde_json::to_vec(original).map_err(|e| GameplayActionError {
            code: "world_service_invalid_request".into(),
            message: e.to_string(),
            action_id: None,
            target_agent_id: None,
        })?;
        let (action_id, target_agent_id) = extract_gameplay_json_context(&bytes);
        let error = |code: &str, message: String| GameplayActionError {
            code: code.into(),
            message,
            action_id: action_id.clone(),
            target_agent_id: target_agent_id.clone(),
        };
        let client = self
            .world_service_client()
            .map_err(|e| error("world_service_unavailable", format!("{e:?}")))?
            .ok_or_else(|| {
                error(
                    "world_service_unavailable",
                    "service is not configured".into(),
                )
            })?;
        let payload = crate::world_service::WorldServicePayloadV1::GameplayJson(bytes);
        let correlation = crate::world_service::derive_correlation(
            client.config().expected_world.clone(),
            &payload,
        )
        .map_err(|e| error("world_service_invalid_request", e))?;
        let origin = self.reuse_pending_gameplay_feedback_origin(
            &correlation,
            self.active_gameplay_feedback_origin.clone(),
        );
        self.active_gameplay_feedback_origin = origin.clone();
        let outcome = if let Some(prepared) = self.prepared_world_service_submission.take() {
            if prepared.correlation != correlation {
                self.prepared_world_service_submission = Some(prepared);
                self.finish_prepared_submission();
                return Err(error(
                    "world_service_invalid_request",
                    "prepared submission identity differs".into(),
                ));
            }
            if let Some(error) = prepared.admission_error {
                return Err(error);
            }
            prepared.outcome
        } else {
            submit_original(&client, &correlation, payload.clone())
        }
        .map_err(|e| error("world_service_unavailable", e))?;
        // Both paths use the authenticated Submit client. Check the original
        // binding once more after a prepared reply crosses the Viewer lock.
        let observed = match outcome {
            SubmitObservation::Response(response) if response.validate(&correlation).is_ok() => {
                (response.outcome, response.gameplay_submit_tick)
            }
            _ => (IntentOutcome::Unknown, None),
        };
        let disposition = classify_public_intent_outcome(&observed.0);
        match observed {
            (IntentOutcome::Rejected { .. }, _) => {
                let code = disposition
                    .rejection_code
                    .unwrap_or("world_service_intent_rejected");
                Err(error(
                    code,
                    "world service rejected the original request".into(),
                ))
            }
            (IntentOutcome::Expired, _) => Err(error(
                disposition
                    .public_reason
                    .unwrap_or("world_service_intent_expired"),
                "world service expired the original request".into(),
            )),
            (IntentOutcome::Committed { receipt, .. }, Some(accepted_at_tick)) => {
                let Some(committed_action_id) = receipt
                    .get("action_id")
                    .and_then(serde_json::Value::as_u64)
                    .filter(|id| *id != 0)
                else {
                    self.pending_gameplay_feedback_origin(&correlation, origin);
                    self.remember_pending_world_service_gameplay(correlation, payload);
                    return Err(error(
                        "world_service_invalid_receipt",
                        "receipt has no action reference".into(),
                    ));
                };
                let payload_hash = receipt
                    .get("consensus_action_payload_hash")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned);
                if let Some(origin) = origin {
                    self.set_request_gameplay_feedback(
                        origin,
                        Self::make_player_gameplay_feedback(
                            action_id.as_deref().unwrap_or("world_service_intent"),
                            disposition.stage,
                            "original signed request has an authenticated canonical disposition",
                            None,
                            target_agent_id.clone(),
                            None,
                            Some(disposition.hint.into()),
                            0,
                            0,
                        ),
                    );
                }
                Ok(WorldServiceGameplaySubmission {
                    runtime_action_id: committed_action_id,
                    consensus_action_payload_hash: payload_hash,
                    accepted_at_tick,
                    status: disposition.stage,
                })
            }
            (IntentOutcome::Received { .. } | IntentOutcome::Pending, Some(accepted_at_tick)) => {
                if let Some(origin) = origin.clone() {
                    self.set_request_gameplay_feedback(
                        origin,
                        Self::make_player_gameplay_feedback(
                            action_id.as_deref().unwrap_or("world_service_intent"),
                            disposition.stage,
                            "intent received; no committed world effect yet",
                            None,
                            target_agent_id.clone(),
                            None,
                            Some(disposition.hint.into()),
                            0,
                            0,
                        ),
                    );
                }
                self.pending_gameplay_feedback_origin(&correlation, origin);
                self.remember_pending_world_service_gameplay(correlation, payload);
                // Legacy ACK has a scalar action ID; zero denotes no
                // committed action reference, never execution success.
                Ok(WorldServiceGameplaySubmission {
                    runtime_action_id: 0,
                    consensus_action_payload_hash: None,
                    accepted_at_tick,
                    status: disposition.stage,
                })
            }
            // A missing signed tick cannot be filled with the Viewer clock.
            // Keep the original for lookup even if the request already committed.
            _ => {
                self.pending_gameplay_feedback_origin(&correlation, origin);
                self.remember_pending_world_service_gameplay(correlation, payload);
                Err(error("world_service_outcome_unknown", "original request outcome is unavailable; retain its signed correlation for reconciliation".into()))
            }
        }
    }
}

pub(super) fn extract_gameplay_json_context(bytes: &[u8]) -> (Option<String>, Option<String>) {
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(bytes) else {
        return (None, None);
    };
    let action_id = value
        .get("action_id")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            (value.get("mode").and_then(serde_json::Value::as_str) == Some("submit")
                && value
                    .get("request")
                    .is_some_and(serde_json::Value::is_object))
            .then(|| "collect_data".to_owned())
        });
    let target_agent_id = value
        .get("target_agent_id")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    (action_id, target_agent_id)
}

pub(super) fn extract_gameplay_payload_context(
    payload: &crate::world_service::WorldServicePayloadV1,
) -> (Option<String>, Option<String>) {
    match payload {
        crate::world_service::WorldServicePayloadV1::GameplayJson(bytes) => {
            extract_gameplay_json_context(bytes)
        }
        _ => (None, None),
    }
}

pub(super) fn world_service_error_kind_label(
    kind: &oasis7_client_api::world_service::WorldServiceErrorKind,
) -> &'static str {
    use oasis7_client_api::world_service::WorldServiceErrorKind;
    match kind {
        WorldServiceErrorKind::UnsupportedContract => "unsupported_contract",
        WorldServiceErrorKind::UnsupportedCapability => "unsupported_capability",
        WorldServiceErrorKind::Unauthorized => "unauthorized",
        WorldServiceErrorKind::Conflict => "conflict",
        WorldServiceErrorKind::Unavailable => "unavailable",
        WorldServiceErrorKind::AssuranceUnavailable => "assurance_unavailable",
        WorldServiceErrorKind::ReadNotCaughtUp => "read_not_caught_up",
        WorldServiceErrorKind::HistoryUnavailable => "history_unavailable",
        WorldServiceErrorKind::CursorExpired => "cursor_expired",
        WorldServiceErrorKind::ResyncRequired => "resync_required",
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PublicIntentDisposition {
    pub(super) stage: &'static str,
    pub(super) rejection_code: Option<&'static str>,
    pub(super) public_reason: Option<&'static str>,
    pub(super) hint: &'static str,
}

fn canonical_allowlisted_rejection_code(code: Option<&str>) -> Option<&'static str> {
    use oasis7_client_api::world_service::{
        INTENT_REJECTION_CODE_ALLOWLIST, is_valid_intent_rejection_code,
    };
    let code = code?;
    if !is_valid_intent_rejection_code(code) {
        return None;
    }
    INTENT_REJECTION_CODE_ALLOWLIST
        .iter()
        .copied()
        .find(|allowed| *allowed == code)
}

pub(super) fn classify_public_intent_outcome<T>(
    outcome: &oasis7_client_api::world_service::IntentOutcome<T>,
) -> PublicIntentDisposition {
    use oasis7_client_api::world_service::IntentOutcome;
    match outcome {
        IntentOutcome::Committed { .. } => PublicIntentDisposition {
            stage: "committed",
            rejection_code: None,
            public_reason: None,
            hint: "inspect the committed view and receipt for actual effects",
        },
        IntentOutcome::Rejected {
            reason,
            rejection_code,
        } => {
            let allowlisted = canonical_allowlisted_rejection_code(rejection_code.as_deref());
            let public_reason =
                allowlisted.unwrap_or_else(|| world_service_error_kind_label(reason));
            let hint = match public_reason {
                "agent_already_exists" => {
                    "target agent already exists; refresh the world view or enter via canonical participant admission"
                }
                "stale_base" => "refresh the world view and retry with the latest state",
                _ => "inspect the rejection code and refresh the world view before retrying",
            };
            PublicIntentDisposition {
                stage: "rejected",
                rejection_code: allowlisted,
                public_reason: Some(public_reason),
                hint,
            }
        }
        IntentOutcome::Expired => PublicIntentDisposition {
            stage: "expired",
            rejection_code: None,
            public_reason: Some("world_service_intent_expired"),
            hint: "refresh the world view and submit a fresh signed request if still needed",
        },
        IntentOutcome::Received { .. } => PublicIntentDisposition {
            stage: "received",
            rejection_code: None,
            public_reason: None,
            hint: "wait for the original request outcome",
        },
        IntentOutcome::Pending => PublicIntentDisposition {
            stage: "pending",
            rejection_code: None,
            public_reason: None,
            hint: "wait for the original request outcome",
        },
        IntentOutcome::Unknown => PublicIntentDisposition {
            stage: "unknown",
            rejection_code: None,
            public_reason: None,
            hint: "original request outcome is unavailable; retain its signed correlation for reconciliation",
        },
        IntentOutcome::HistoryUnavailable => PublicIntentDisposition {
            stage: "history_unavailable",
            rejection_code: None,
            public_reason: None,
            hint: "history is unavailable for this request",
        },
    }
}

pub(super) fn prepare_world_service_update(
    config: WorldServiceClientConfig,
    previous: Option<VerifiedWorldView>,
    pending: Vec<(
        oasis7_client_api::world_service::RequestCorrelation,
        crate::world_service::WorldServicePayloadV1,
    )>,
    query_state: crate::world_service::client::WorldServiceQueryState,
) -> Result<PreparedChainLinkedRuntimeUpdate, ViewerRuntimeLiveServerError> {
    prepare_world_service_update_until(config, previous, pending, query_state, None, true)
}

pub(super) fn prepare_world_service_update_for_shared_request(
    config: WorldServiceClientConfig,
    previous: Option<VerifiedWorldView>,
    pending: Vec<(
        oasis7_client_api::world_service::RequestCorrelation,
        crate::world_service::WorldServicePayloadV1,
    )>,
    query_state: crate::world_service::client::WorldServiceQueryState,
    retry_policy_on_unchanged: bool,
    context: WorldServiceCoherenceTraceContext,
) -> Result<PreparedChainLinkedRuntimeUpdate, ViewerRuntimeLiveServerError> {
    prepare_world_service_update_with_trace_context(
        config,
        previous,
        pending,
        query_state,
        None,
        retry_policy_on_unchanged,
        context,
    )
}

pub(super) fn prepare_world_service_update_until(
    config: WorldServiceClientConfig,
    previous: Option<VerifiedWorldView>,
    pending: Vec<(
        oasis7_client_api::world_service::RequestCorrelation,
        crate::world_service::WorldServicePayloadV1,
    )>,
    query_state: crate::world_service::client::WorldServiceQueryState,
    deadline: Option<Instant>,
    retry_policy_on_unchanged: bool,
) -> Result<PreparedChainLinkedRuntimeUpdate, ViewerRuntimeLiveServerError> {
    let context = WorldServiceCoherenceTraceContext {
        caller_phase: if deadline.is_some() {
            "periodic_service_worker"
        } else {
            "synchronous_chain_sync"
        },
        request_kind: if deadline.is_some() {
            "periodic_read"
        } else {
            "chain_sync"
        },
        session_fence: if deadline.is_some() {
            "not_evaluated_worker_pre_apply"
        } else {
            "not_applicable_no_session"
        },
    };
    prepare_world_service_update_with_trace_context(
        config,
        previous,
        pending,
        query_state,
        deadline,
        retry_policy_on_unchanged,
        context,
    )
}

fn prepare_world_service_update_with_trace_context(
    config: WorldServiceClientConfig,
    previous: Option<VerifiedWorldView>,
    pending: Vec<(
        oasis7_client_api::world_service::RequestCorrelation,
        crate::world_service::WorldServicePayloadV1,
    )>,
    query_state: crate::world_service::client::WorldServiceQueryState,
    deadline: Option<Instant>,
    retry_policy_on_unchanged: bool,
    trace_context: WorldServiceCoherenceTraceContext,
) -> Result<PreparedChainLinkedRuntimeUpdate, ViewerRuntimeLiveServerError> {
    // The coherence diagnostic is test-tier only; keep its call context
    // explicit in production without suppressing dead-code checks.
    let _ = (
        trace_context.caller_phase,
        trace_context.request_kind,
        trace_context.session_fence,
    );
    if config.formal_read_trust.is_some() {
        return formal_refresh::prepare_formal_refresh(
            config,
            previous,
            !pending.is_empty(),
            query_state,
            deadline,
        );
    }
    let client = || {
        let mut bounded = config.clone();
        if let Some(deadline) = deadline {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(ViewerRuntimeLiveServerError::Init(
                    "periodic read deadline exceeded; original intents retained".into(),
                ));
            }
            bounded.timeout = bounded.timeout.min(remaining);
        }
        RemoteWorldServiceClient::new(bounded)
            .map_err(|e| ViewerRuntimeLiveServerError::Init(e.to_string()))
            .map(|client| client.with_query_state(query_state.clone()))
    };
    let mut minimum = previous.as_ref().map(|view| view.version().commit.clone());
    let mut intent_results = Vec::new();
    for (correlation, payload) in pending.into_iter().take(32) {
        let result = client()?
            .lookup(
                oasis7_client_api::world_service::LookupIntentRequest {
                    contract_version: WORLD_SERVICE_CONTRACT_VERSION,
                    key: correlation.key,
                },
                payload,
            )
            .map_err(|e| ViewerRuntimeLiveServerError::Init(e.to_string()))?;
        if let oasis7_client_api::world_service::IntentOutcome::Committed { commit, .. } =
            &result.outcome
        {
            if let Some(current) = &minimum {
                if commit
                    .satisfies_minimum(current)
                    .map_err(|e| ViewerRuntimeLiveServerError::Init(e.to_string()))?
                {
                    minimum = Some(commit.as_ref().clone());
                }
            } else {
                minimum = Some(commit.as_ref().clone());
            }
        }
        intent_results.push(result);
    }
    let mut view = client()?
        .read_view(ReadWorldViewRequest {
            observation_nonce: None,
            formal_anchor: None,
            contract_version: WORLD_SERVICE_CONTRACT_VERSION,
            world: config.expected_world.clone(),
            scope_id: config.scope_id.clone(),
            min_commit: minimum,
            fixed_commit: None,
            deadline_unix_ms: None,
        })
        .map_err(|e| ViewerRuntimeLiveServerError::Init(e.to_string()))?;
    let events = if let Some(previous) = previous.as_ref() {
        let mut cursor = previous.continuation().clone();
        let baseline_cursor = cursor.clone();
        let mut events = Vec::new();
        let mut coherence_refresh_used = false;
        for _ in 0..8 {
            let requested_cursor = cursor.clone();
            let changes = client()?
                .read_changes(ReadWorldChangesRequest {
                    contract_version: WORLD_SERVICE_CONTRACT_VERSION,
                    cursor: requested_cursor.clone(),
                    max_items: 256,
                    max_bytes: 1_048_576,
                })
                .map_err(|e| ViewerRuntimeLiveServerError::Init(e.to_string()))?;
            let target_cursor = view.continuation().clone();
            let cursor_mismatch = !same_cursor_history(&baseline_cursor, &requested_cursor)
                || !same_cursor_history(&baseline_cursor, &target_cursor)
                || !same_cursor_history(&baseline_cursor, &changes.next_cursor)
                || requested_cursor.sequence < baseline_cursor.sequence
                || requested_cursor.sequence > target_cursor.sequence
                || target_cursor.sequence < baseline_cursor.sequence
                || changes.next_cursor.sequence < requested_cursor.sequence;
            if cursor_mismatch {
                #[cfg(any(test, feature = "test_tier_required"))]
                if coherence_trace_enabled() {
                    let minimum_comparison = view
                        .version()
                        .commit
                        .satisfies_minimum(&changes.next_cursor.commit)
                        .map(minimum_comparison_name)
                        .unwrap_or_else(|error| minimum_error_name(&error));
                    trace_world_service_coherence_failure(
                        trace_context,
                        &config,
                        &baseline_cursor,
                        &requested_cursor,
                        &changes.next_cursor,
                        &target_cursor,
                        &view.version().commit,
                        &view.version().visibility_scope,
                        minimum_comparison,
                    );
                }
                return Err(ViewerRuntimeLiveServerError::Init(
                    "view and changes are not coherent; resynchronize".into(),
                ));
            }
            let minimum = view
                .version()
                .commit
                .satisfies_minimum(&changes.next_cursor.commit);
            let minimum_satisfied = match minimum {
                Ok(satisfied) => satisfied,
                Err(error) => {
                    #[cfg(any(test, feature = "test_tier_required"))]
                    trace_world_service_coherence_failure(
                        trace_context,
                        &config,
                        &baseline_cursor,
                        &requested_cursor,
                        &changes.next_cursor,
                        &target_cursor,
                        &view.version().commit,
                        &view.version().visibility_scope,
                        minimum_error_name(&error),
                    );
                    return Err(ViewerRuntimeLiveServerError::Init(error.to_string()));
                }
            };
            if !minimum_satisfied {
                let refresh_eligible = coherence_refresh_eligible(
                    &baseline_cursor,
                    &requested_cursor,
                    &target_cursor,
                    &changes.next_cursor,
                    coherence_refresh_used,
                )
                .map_err(|e| ViewerRuntimeLiveServerError::Init(e.to_string()))?;
                if !refresh_eligible {
                    #[cfg(any(test, feature = "test_tier_required"))]
                    trace_world_service_coherence_failure(
                        trace_context,
                        &config,
                        &baseline_cursor,
                        &requested_cursor,
                        &changes.next_cursor,
                        &target_cursor,
                        &view.version().commit,
                        &view.version().visibility_scope,
                        "not_satisfied",
                    );
                    return Err(ViewerRuntimeLiveServerError::Init(
                        "view and changes are not coherent; resynchronize".into(),
                    ));
                }
                let refreshed_view = client()?
                    .read_view(ReadWorldViewRequest {
                        observation_nonce: None,
                        formal_anchor: None,
                        contract_version: WORLD_SERVICE_CONTRACT_VERSION,
                        world: config.expected_world.clone(),
                        scope_id: config.scope_id.clone(),
                        min_commit: Some(changes.next_cursor.commit.clone()),
                        fixed_commit: None,
                        deadline_unix_ms: None,
                    })
                    .map_err(|e| ViewerRuntimeLiveServerError::Init(e.to_string()))?;
                let refreshed_target = refreshed_view.continuation();
                if !coherence_refresh_target_valid(
                    &baseline_cursor,
                    &requested_cursor,
                    &target_cursor,
                    &changes.next_cursor,
                    refreshed_target,
                    &refreshed_view.version().commit,
                )
                .map_err(|e| ViewerRuntimeLiveServerError::Init(e.to_string()))?
                {
                    return Err(ViewerRuntimeLiveServerError::Init(
                        "view and changes are not coherent; resynchronize".into(),
                    ));
                }
                view = refreshed_view;
                coherence_refresh_used = true;
            } else if changes.next_cursor.sequence > target_cursor.sequence {
                #[cfg(any(test, feature = "test_tier_required"))]
                trace_world_service_coherence_failure(
                    trace_context,
                    &config,
                    &baseline_cursor,
                    &requested_cursor,
                    &changes.next_cursor,
                    &target_cursor,
                    &view.version().commit,
                    &view.version().visibility_scope,
                    "satisfied",
                );
                return Err(ViewerRuntimeLiveServerError::Init(
                    "view and changes are not coherent; resynchronize".into(),
                ));
            }
            let stopped = changes.next_cursor == cursor;
            cursor = changes.next_cursor.clone();
            for event in changes.changes {
                events.push(
                    serde_json::from_value(event.change)
                        .map_err(|e| ViewerRuntimeLiveServerError::Serde(e.to_string()))?,
                );
            }
            if cursor.sequence == view.continuation().sequence {
                break;
            }
            if stopped {
                return Err(ViewerRuntimeLiveServerError::Init(
                    "changes stopped before view cursor".into(),
                ));
            }
        }
        if cursor.sequence != view.continuation().sequence {
            return Err(ViewerRuntimeLiveServerError::Init(
                "changes catch-up exceeds bounded sync budget".into(),
            ));
        }
        events
    } else {
        view.projection().events.clone()
    };
    let commit_changed = previous
        .as_ref()
        .is_none_or(|old| old.version().commit != view.version().commit);
    let participant_admission_active = if commit_changed || retry_policy_on_unchanged {
        read_verified_participant_policy_available(&config, deadline)
    } else {
        None
    };
    Ok(PreparedChainLinkedRuntimeUpdate::service_read(
        config.read_authority().ok(),
        previous.as_ref(),
        view,
        events,
        intent_results,
    )
    .with_participant_admission_active(participant_admission_active))
}

pub(super) fn read_verified_participant_policy_available(
    config: &WorldServiceClientConfig,
    deadline: Option<Instant>,
) -> Option<bool> {
    use oasis7_client_api::world_service::{
        SignedServiceResponse,
        participant_discovery::{PARTICIPANT_POLICY_PATH, ParticipantPolicyRequestV1},
    };
    use std::io::Read as _;

    let mut timeout = config.timeout;
    if let Some(deadline) = deadline {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return None;
        }
        timeout = timeout.min(remaining);
    }
    let mut nonce_bytes = [0u8; 32];
    getrandom::fill(&mut nonce_bytes).ok()?;
    let request = crate::world_service::authority::sign_read_request(
        PARTICIPANT_POLICY_PATH,
        ParticipantPolicyRequestV1 {
            contract_version: 1,
            expected_world: config.expected_world.clone(),
            trust_config_ref: config.trusted_service_public_key.clone(),
            observation_nonce: hex::encode(nonce_bytes),
        },
        &config.read_private_key_hex,
    )
    .ok()?;
    let digest =
        crate::world_service::authority::request_digest(PARTICIPANT_POLICY_PATH, &request).ok()?;
    let url = format!(
        "{}{PARTICIPANT_POLICY_PATH}",
        config.endpoint.trim_end_matches('/')
    );
    let http = oasis7_game_client_formal::formal_read_http_client(timeout).ok()?;
    let response = http.post(url).json(&request).send().ok()?;
    if response.status().as_u16() != 200 {
        return None;
    }
    let max_bytes = config.max_response_bytes.clamp(1, 65_536);
    let mut bytes = Vec::new();
    response
        .take((max_bytes + 1) as u64)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > max_bytes {
        return None;
    }
    let signed: SignedServiceResponse<serde_json::Value> = serde_json::from_slice(&bytes).ok()?;
    crate::world_service::authority::verify_service_response(
        PARTICIPANT_POLICY_PATH,
        &digest,
        &signed,
        &config.trusted_service_public_key,
    )
    .ok()?;
    if signed
        .payload
        .get("world_id")
        .and_then(serde_json::Value::as_str)
        != Some(config.expected_world.world_id.as_str())
        || signed
            .payload
            .get("genesis_digest")
            .and_then(serde_json::Value::as_str)
            != Some(config.expected_world.genesis_digest.as_str())
    {
        return None;
    }
    signed
        .payload
        .get("available")
        .and_then(serde_json::Value::as_bool)
}

#[cfg(any(test, feature = "test_tier_required"))]
impl std::fmt::Debug for CursorRelationFlags {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CursorRelationFlags")
            .field("stream_equal", &self.stream_equal)
            .field("scope_equal", &self.scope_equal)
            .field("era_equal", &self.era_equal)
            .field("sequence_order", &self.sequence_order)
            .finish()
    }
}

#[cfg(any(test, feature = "test_tier_required"))]
impl std::fmt::Debug for CommitRelationFlags {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CommitRelationFlags")
            .field("world_id_equal", &self.world_id_equal)
            .field("genesis_digest_equal", &self.genesis_digest_equal)
            .field("provider_world_id_equal", &self.provider_world_id_equal)
            .field("branch_id_equal", &self.branch_id_equal)
            .field("finality_ref_equal", &self.finality_ref_equal)
            .field("reorg_generation_equal", &self.reorg_generation_equal)
            .field(
                "governing_manifest_ref_equal",
                &self.governing_manifest_ref_equal,
            )
            .field(
                "authority_generation_equal",
                &self.authority_generation_equal,
            )
            .field(
                "permission_generation_equal",
                &self.permission_generation_equal,
            )
            .field("position_order", &self.position_order)
            .field(
                "execution_block_hash_equal",
                &self.execution_block_hash_equal,
            )
            .field("state_root_ref_equal", &self.state_root_ref_equal)
            .finish()
    }
}
