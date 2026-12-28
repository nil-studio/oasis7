//! In-memory signed WorldService operations backed directly by `oasis7_runtime::World`.
use super::*;
use oasis7_runtime::{
    CausedBy, ChainResourceDerivationContext, DomainEvent, ReleaseSecurityPolicy, World,
    WorldEvent, WorldEventBody, blake3_hex,
};
use oasis7_runtime_world_host::gameplay_service as gameplay;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Clone)]
pub(super) struct PinnedCommit {
    pub(super) height: u64,
    pub(super) world: World,
    pub(super) commit: CommitRef,
}

pub(super) struct LoopbackDriverMeta {
    pub(super) last_applied_committed_height: u64,
}

pub(super) struct WorldHistoryState {
    pub(super) identity: WorldIdentity,
    pub(super) execution_world: World,
    pub(super) state: LoopbackDriverMeta,
    pub(super) last_height: u64,
    pub(super) prev_block_hash: String,
    pub(super) commits: BTreeMap<u64, PinnedCommit>,
    pub(super) in_flight: BTreeMap<String, SubmitIntentRequest<WorldServicePayloadV1>>,
}

pub(super) struct ServiceSigner {
    pub(super) public_key_hex: String,
    pub(super) private_key_hex: String,
}

const UNSUPPORTED_REQUEST_FIELD: &str = "unsupported service request field";
const PUBLIC_SERVICE_UNAVAILABLE: &str = "service request cannot be served";

fn parse_strict<T: DeserializeOwned>(body: &[u8]) -> Result<T, String> {
    if body.len() > 256 * 1024 {
        return Err("service request exceeds byte bound".into());
    }
    let mut decoder = serde_json::Deserializer::from_slice(body);
    let mut ignored = false;
    let request = serde_ignored::deserialize(&mut decoder, |_| ignored = true)
        .map_err(|error| error.to_string())?;
    decoder.end().map_err(|error| error.to_string())?;
    if ignored {
        return Err(UNSUPPORTED_REQUEST_FIELD.into());
    }
    Ok(request)
}

pub(super) fn publish_world_commit(
    world: &mut World,
    identity: &WorldIdentity,
    height: u64,
    prev_block_hash: &str,
) -> PinnedCommit {
    let context_hash = format!("execution_bridge_runtime_context_v1:{}", identity.world_id);
    let commit_block_hash = blake3_hex(
        format!(
            "execution_bridge_resource_commit_v1:{}:{height}",
            identity.world_id
        )
        .as_bytes(),
    );
    let snapshot = world.snapshot_with_chain_resource_context(
        ChainResourceDerivationContext {
            world_id: identity.world_id.as_str(),
            chain_id: identity.world_id.as_str(),
            genesis_ref: Some(identity.genesis_digest.as_str()),
            created_at_height: if height == 0 { 0 } else { 1 },
            manifest_height: height,
            commit_block_hash: Some(commit_block_hash.as_str()),
            tick: world.state().time,
        },
        context_hash.clone(),
        context_hash,
    );
    let snapshot_bytes = oasis7_world_state::codec::snapshot_cbor(&snapshot).unwrap();
    let state_root_ref = blake3_hex(&snapshot_bytes);
    let execution_block_hash = blake3_hex(
        format!(
            "qa-loopback-exec:{}:{height}:{prev_block_hash}:{state_root_ref}:{}",
            identity.world_id,
            world.journal().len()
        )
        .as_bytes(),
    );
    *world = oasis7_runtime_world_host::world::from_snapshot_with_release_security_policy(
        snapshot,
        world.journal().clone(),
        ReleaseSecurityPolicy::default(),
    )
    .unwrap();
    let binding = world.current_cognition_runtime_binding().unwrap();
    let commit = CommitRef {
        world: identity.clone(),
        binding: ExecutionBinding {
            provider_world_id: binding.world_id,
            branch_id: binding.branch_id,
            finality_ref: authority::request_digest(
                "finality",
                &(
                    binding.finality_epoch,
                    binding.finality_status,
                    binding.finality_block_hash,
                ),
            )
            .unwrap(),
            reorg_generation: binding.reorg_epoch,
            governing_manifest_ref: binding.runtime_manifest_hash.to_string(),
            authority_generation: world
                .capability_revocation_state()
                .authority_records
                .values()
                .map(|record| record.governance_epoch)
                .max()
                .unwrap_or(0),
            permission_generation: world.capability_revocation_state().epoch,
        },
        position: height,
        execution_block_hash,
        state_root_ref,
    };
    commit.validate().unwrap();
    PinnedCommit {
        height,
        world: world.clone(),
        commit,
    }
}

pub(super) fn commit_request(
    history: &mut WorldHistoryState,
    identity: &WorldIdentity,
    request: Option<SubmitIntentRequest<WorldServicePayloadV1>>,
) {
    let height = history.last_height + 1;
    let mut world = history
        .commits
        .get(&history.last_height)
        .expect("latest committed world")
        .world
        .clone();
    let mut staged_result: Option<(CanonicalIntentResultV1, Option<u64>)> = None;
    let mut step_world = request.is_none();

    if let Some(request) = request {
        request.validate().unwrap();
        let correlation = derive_correlation(identity.clone(), &request.signed_payload).unwrap();
        assert_eq!(request.correlation, correlation);
        let key = correlation::key_digest(&correlation.key).unwrap();
        let hash = blake3::hash(key.as_bytes());
        let action_id = u64::from_be_bytes(hash.as_bytes()[..8].try_into().unwrap()).max(1);
        let already_recorded = world
            .capability_revocation_state()
            .world_service_results
            .contains_key(&key);
        let consumed_nonce = matches!(
            &request.signed_payload,
            WorldServicePayloadV1::GameplayJson(bytes)
                if gameplay::consumed_collect_data_nonce(&world, bytes).unwrap()
        );
        if !already_recorded && !consumed_nonce {
            if let Err(reason) = oasis7_world_service::gameplay::check_fresh_participant_write(
                &world,
                &request.signed_payload,
                gameplay::authenticated_action,
            ) {
                staged_result = Some((
                    CanonicalIntentResultV1 {
                        request,
                        action_id,
                        committed_height: height,
                        receipt: Value::Null,
                        rejected: Some(reason),
                    },
                    None,
                ));
            } else {
                let mut candidate = world.clone();
                let mut runtime_action_id = None;
                let mut rejected_cognition = None;
                let applied = match &request.signed_payload {
                    WorldServicePayloadV1::GameplayJson(bytes) => {
                        step_world = true;
                        gameplay::authenticated_action(&candidate, bytes).map(|action| {
                            let id = candidate.submit_action(action);
                            runtime_action_id = Some(id);
                            let encoded =
                                oasis7_world_service::correlation::encode_consensus_intent(
                                    &request,
                                )
                                .unwrap();
                            json!({
                                "action_id": action_id,
                                "runtime_action_id": id,
                                "consensus_action_payload_hash": blake3_hex(&encoded),
                            })
                        })
                    }
                    WorldServicePayloadV1::Cognition(signed) => {
                        match candidate
                            .commit_authenticated_cognition_disposition_staged(signed.clone(), &[])
                        {
                            Ok(AuthenticatedCognitionDisposition::Committed(receipt)) => {
                                Ok(receipt)
                            }
                            Ok(AuthenticatedCognitionDisposition::RejectedStale(rejection)) => {
                                let reason = rejection.rejection_text();
                                rejected_cognition = Some(rejection);
                                Err(reason)
                            }
                            Err(error) => Err(error),
                        }
                    }
                    WorldServicePayloadV1::FeedbackAck(signed) => {
                        candidate.apply_authenticated_feedback_ack(signed.clone())
                    }
                    WorldServicePayloadV1::Delegation(signed) => candidate
                        .apply_agent_signer_delegation(signed)
                        .map(|()| json!({"delegation": signed.request})),
                    WorldServicePayloadV1::Scheduler(signed) => {
                        candidate.apply_authenticated_scheduler_staged(signed.clone(), &[])
                    }
                    WorldServicePayloadV1::SafeAlternative(signed) => {
                        candidate.apply_authenticated_safe_alternative(signed)
                    }
                    WorldServicePayloadV1::AgentChat(chat) => {
                        candidate.apply_authenticated_agent_chat(chat)
                    }
                    other => Err(format!(
                        "unsupported loopback test payload variant: {other:?}"
                    )),
                };
                let (receipt, rejected) = match applied {
                    Ok(value) => {
                        world = candidate;
                        (value, None)
                    }
                    Err(reason) => {
                        if let Some(rejection) = rejected_cognition {
                            let mut rejected_world = world.clone();
                            rejection.publish(&mut rejected_world).unwrap();
                            world = rejected_world;
                        }
                        (Value::Null, Some(reason))
                    }
                };
                staged_result = Some((
                    CanonicalIntentResultV1 {
                        request,
                        action_id,
                        committed_height: height,
                        receipt,
                        rejected,
                    },
                    runtime_action_id,
                ));
            }
        }
    }

    if step_world {
        world.step().unwrap();
    }

    if let Some((mut result, runtime_action_id)) = staged_result {
        if let Some(id) = runtime_action_id {
            let mut events = Vec::new();
            let mut first_rejection: Option<String> = None;
            for event in &world.journal().events {
                if event.caused_by != Some(CausedBy::Action(id)) {
                    continue;
                }
                if first_rejection.is_none()
                    && let WorldEventBody::Domain(DomainEvent::ActionRejected { action_id, reason }) =
                        &event.body
                    && *action_id == id
                {
                    first_rejection = Some(format!("{reason:?}"));
                }
                events.push(serde_json::to_value(event).unwrap());
            }
            assert!(
                !events.is_empty(),
                "service gameplay execution produced no correlated event evidence"
            );
            if let Some(reason) = first_rejection {
                result.rejected = Some(reason);
            }
            result.receipt["events"] = Value::Array(events);
        }
        world.record_world_service_result(result).unwrap();
    }

    let prev = history.prev_block_hash.clone();
    let pinned = publish_world_commit(&mut world, identity, height, &prev);
    history.execution_world = pinned.world.clone();
    history.state.last_applied_committed_height = height;
    history.prev_block_hash = pinned.commit.execution_block_hash.clone();
    history.last_height = height;
    history.commits.insert(height, pinned);
}

fn pin_commit(
    history: &Mutex<WorldHistoryState>,
    identity: &WorldIdentity,
    fixed: Option<&CommitRef>,
) -> Result<PinnedCommit, String> {
    let guard = history.lock().unwrap();
    if let Some(fixed) = fixed {
        if &fixed.world != identity {
            return Err("fixed commit world mismatch".into());
        }
        let pinned = guard
            .commits
            .get(&fixed.position)
            .cloned()
            .ok_or_else(|| "historical record unavailable".to_string())?;
        if &pinned.commit != fixed {
            return Err("fixed commit reference conflict".into());
        }
        Ok(pinned)
    } else {
        guard
            .commits
            .get(&guard.last_height)
            .cloned()
            .ok_or_else(|| "committed view unavailable".to_string())
    }
}

fn pin_at_height(
    history: &Mutex<WorldHistoryState>,
    height: u64,
) -> Result<Option<PinnedCommit>, String> {
    Ok(history.lock().unwrap().commits.get(&height).cloned())
}

fn sign_payload<Q: Serialize, T: Serialize>(
    signer: &ServiceSigner,
    path: &str,
    request: &Q,
    payload: T,
) -> Result<Value, String> {
    serde_json::to_value(sign_service_response(
        path,
        request_digest(path, request)?,
        payload,
        &signer.private_key_hex,
    )?)
    .map_err(|e| e.to_string())
}

fn resolve_scope(pinned: &PinnedCommit, scope: &str, key: &str) -> Result<Option<String>, String> {
    if scope == "public" {
        return Ok(None);
    }
    let agent = scope
        .strip_prefix("agent:")
        .ok_or("unsupported visibility scope")?;
    let generation = if agent_authority::owner_public_key(&pinned.world, agent)? == key {
        0
    } else {
        pinned
            .world
            .capability_revocation_state()
            .agent_signer_delegations
            .get(agent)
            .ok_or("scope delegation unavailable")?
            .generation
    };
    agent_authority::validate_agent_signer(&pinned.world, agent, key, generation)?;
    Ok(Some(agent.into()))
}

fn check_payload(pinned: &PinnedCommit, payload: &WorldServicePayloadV1) -> Result<(), String> {
    match payload {
        WorldServicePayloadV1::GameplayJson(bytes) => {
            gameplay::authenticated_action(&pinned.world, bytes)?;
        }
        WorldServicePayloadV1::Cognition(signed) => {
            agent_authority::validate_cognition(&pinned.world, signed)?;
        }
        WorldServicePayloadV1::FeedbackAck(signed) => {
            agent_authority::validate_feedback_ack(&pinned.world, signed)?;
        }
        WorldServicePayloadV1::Delegation(signed) => {
            agent_authority::validate_delegation(&pinned.world, signed)?;
        }
        WorldServicePayloadV1::Scheduler(signed) => {
            verify_read_request("scheduler", signed)?;
            agent_authority::validate_agent_signer(
                &pinned.world,
                &signed.request.agent_id,
                &signed.subject_public_key,
                signed.request.delegation_generation,
            )?;
        }
        WorldServicePayloadV1::AgentChat(request) => {
            agent_chat::validate_owner(&pinned.world, request)?;
        }
        other => {
            return Err(format!(
                "unsupported loopback payload check variant: {other:?}"
            ));
        }
    }
    Ok(())
}

fn check_replay_payload(
    pinned: &PinnedCommit,
    payload: &WorldServicePayloadV1,
) -> Result<(), String> {
    match payload {
        WorldServicePayloadV1::Cognition(signed) => agent_authority::validate_agent_signer(
            &pinned.world,
            &signed.request.request.agent_id,
            &signed.subject_public_key,
            signed.request.delegation_generation,
        ),
        WorldServicePayloadV1::Scheduler(signed) => agent_authority::validate_agent_signer(
            &pinned.world,
            &signed.request.agent_id,
            &signed.subject_public_key,
            signed.request.delegation_generation,
        ),
        _ => check_payload(pinned, payload),
    }
}

fn outcome_with_historical(
    history: &Mutex<WorldHistoryState>,
    pinned: &PinnedCommit,
    correlation: &RequestCorrelation,
) -> Result<IntentOutcome<Value>, String> {
    let key = correlation::key_digest(&correlation.key)?;
    let Some(value) = pinned
        .world
        .capability_revocation_state()
        .world_service_results
        .get(&key)
    else {
        return Ok(IntentOutcome::Unknown);
    };
    correlation::validate_result(&key, value)?;
    let result: CanonicalIntentResultV1 =
        serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
    if result.request.correlation != *correlation {
        return Err("request key already has different signed payload".into());
    }
    if let Some(rejected) = result.rejected.as_deref() {
        return Ok(IntentOutcome::Rejected {
            reason: WorldServiceErrorKind::Conflict,
            rejection_code: oasis7_client_api::world_service::classify_intent_rejection_code(Some(
                rejected,
            ))
            .map(str::to_owned),
        });
    }
    let Some(historical) = pin_at_height(history, result.committed_height)? else {
        return Ok(IntentOutcome::HistoryUnavailable);
    };
    if historical
        .world
        .capability_revocation_state()
        .world_service_results
        .get(&key)
        != Some(value)
    {
        return Err("historical snapshot does not bind canonical result".into());
    }
    Ok(IntentOutcome::Committed {
        commit: Box::new(historical.commit),
        receipt: result.receipt,
    })
}

fn projection_version<T: Serialize>(
    pinned: &PinnedCommit,
    scope: &str,
    projection: &T,
) -> Result<ProjectionVersion, String> {
    Ok(ProjectionVersion {
        commit: pinned.commit.clone(),
        projection_revision: request_digest("projection", projection)?,
        visibility_scope: scope.into(),
    })
}

fn event_cursor(pinned: &PinnedCommit, scope: &str, sequence: u64) -> EventCursor {
    EventCursor {
        stream_id: format!("domain-events:{}", pinned.commit.world.world_id),
        scope_id: scope.into(),
        era: pinned.world.event_id_allocator_era(),
        sequence,
        commit: pinned.commit.clone(),
    }
}

fn scoped_events<'a>(pinned: &'a PinnedCommit, agent: Option<&str>) -> Vec<&'a WorldEvent> {
    pinned
        .world
        .journal()
        .events
        .iter()
        .filter(|event| match &event.body {
            WorldEventBody::Domain(domain) => {
                agent.is_some_and(|agent| domain.agent_id() == Some(agent))
            }
            _ => false,
        })
        .collect()
}

pub(super) fn handle_route(
    history: &Mutex<WorldHistoryState>,
    identity: &WorldIdentity,
    signer: &ServiceSigner,
    method: &str,
    path: &str,
    body: &[u8],
) -> (u16, Vec<u8>, bool) {
    if ![
        DESCRIBE_PATH,
        SUBMIT_PATH,
        LOOKUP_PATH,
        VIEW_PATH,
        CHANGES_PATH,
    ]
    .contains(&path)
    {
        return (
            404,
            serde_json::to_vec(&json!({"error": "not_found"})).unwrap(),
            false,
        );
    }
    let result: Result<Value, String> = (|| {
        if method != "POST" {
            return Err("world service requires POST".into());
        }
        match path {
            DESCRIBE_PATH => {
                let request: SignedReadRequest<DescribeWorldRequest> = parse_strict(body)?;
                verify_read_request(DESCRIBE_PATH, &request)?;
                request.request.validate().map_err(|e| e.to_string())?;
                if &request.request.expected_world != identity
                    || request.request.trust_config_ref != signer.public_key_hex
                {
                    return Err("service world or configured trust mismatch".into());
                }
                let pinned = pin_commit(history, identity, None)?;
                let version = projection_version(&pinned, "public", &json!(null))?;
                sign_payload(
                    signer,
                    DESCRIBE_PATH,
                    &request,
                    DescribeWorldResponse {
                        formal_profile: None,
                        execution_evidence_scope: None,
                        contract_version: WORLD_SERVICE_CONTRACT_VERSION,
                        world: identity.clone(),
                        binding: pinned.commit.binding.clone(),
                        capabilities: vec![
                            Capability::StableLookup,
                            Capability::IdempotentRetry,
                            Capability::CommittedView,
                            Capability::MinimumCommit,
                            Capability::FixedHistoricalView,
                            Capability::BoundedChanges,
                        ],
                        availability: WorldAvailability {
                            readable: true,
                            writable: true,
                            recovering: false,
                            reason: None,
                            retry_after_ms: None,
                        },
                        current_view: Some(version),
                    },
                )
            }
            SUBMIT_PATH => {
                let request: SubmitIntentRequest<WorldServicePayloadV1> = parse_strict(body)?;
                request.validate().map_err(|e| e.to_string())?;
                let correlation = derive_correlation(identity.clone(), &request.signed_payload)?;
                if correlation != request.correlation {
                    return Err("submit signed correlation mismatch".into());
                }
                let pinned = pin_commit(history, identity, None)?;
                let existing = outcome_with_historical(history, &pinned, &correlation)?;
                if matches!(existing, IntentOutcome::Unknown) {
                    check_payload(&pinned, &request.signed_payload)?;
                    oasis7_world_service::gameplay::check_fresh_participant_write(
                        &pinned.world,
                        &request.signed_payload,
                        gameplay::authenticated_action,
                    )?;
                } else {
                    check_replay_payload(&pinned, &request.signed_payload)?;
                }
                let status = if matches!(existing, IntentOutcome::Unknown) {
                    if let WorldServicePayloadV1::AgentChat(chat) = &request.signed_payload {
                        agent_chat::validate_fresh(&pinned.world, chat)?;
                    }
                    if matches!(
                        &request.signed_payload,
                        WorldServicePayloadV1::GameplayJson(bytes)
                            if gameplay::consumed_collect_data_nonce(&pinned.world, bytes)?
                    ) {
                        IntentOutcome::HistoryUnavailable
                    } else {
                        IntentOutcome::Received {
                            durability: AdmissionDurability::Volatile,
                        }
                    }
                } else {
                    existing
                };
                let gameplay_submit_tick = (matches!(
                    request.signed_payload,
                    WorldServicePayloadV1::GameplayJson(_)
                ) && matches!(
                    status,
                    IntentOutcome::Received { .. } | IntentOutcome::Committed { .. }
                ))
                .then_some(pinned.world.state().time);
                sign_payload(
                    signer,
                    SUBMIT_PATH,
                    &request,
                    IntentResponse {
                        gameplay_submit_tick,
                        terminal_recovery_authority: None,
                        formal_profile: None,
                        execution_evidence_scope: None,
                        contract_version: WORLD_SERVICE_CONTRACT_VERSION,
                        correlation,
                        outcome: status,
                    },
                )
            }
            LOOKUP_PATH => {
                let request: AuthenticatedLookup = parse_strict(body)?;
                request.request.validate().map_err(|e| e.to_string())?;
                let correlation = derive_correlation(identity.clone(), &request.original)?;
                if correlation.key != request.request.key {
                    return Err("lookup proof does not bind key".into());
                }
                let pinned = pin_commit(history, identity, None)?;
                let existing = outcome_with_historical(history, &pinned, &correlation)?;
                if matches!(existing, IntentOutcome::Unknown) {
                    check_payload(&pinned, &request.original)?;
                } else {
                    check_replay_payload(&pinned, &request.original)?;
                }
                sign_payload(
                    signer,
                    LOOKUP_PATH,
                    &request,
                    IntentResponse {
                        gameplay_submit_tick: None,
                        terminal_recovery_authority: None,
                        formal_profile: None,
                        execution_evidence_scope: None,
                        contract_version: WORLD_SERVICE_CONTRACT_VERSION,
                        outcome: existing,
                        correlation,
                    },
                )
            }
            VIEW_PATH => {
                let request: SignedReadRequest<ReadWorldViewRequest> = parse_strict(body)?;
                verify_read_request(VIEW_PATH, &request)?;
                request.request.validate().map_err(|e| e.to_string())?;
                if &request.request.world != identity {
                    return Err("view world mismatch".into());
                }
                let pinned = pin_commit(history, identity, request.request.fixed_commit.as_ref())?;
                if let Some(minimum) = &request.request.min_commit
                    && !pinned
                        .commit
                        .satisfies_minimum(minimum)
                        .map_err(|e| e.to_string())?
                {
                    return Err("read not caught up".into());
                }
                let agent = resolve_scope(
                    &pinned,
                    &request.request.scope_id,
                    &request.subject_public_key,
                )?;
                let projection = projection::from_committed_world(
                    &pinned.world,
                    agent.as_deref(),
                    &request.subject_public_key,
                )?;
                let response = ReadWorldViewResponse {
                    formal_profile: None,
                    formal_proof: None,
                    execution_evidence_scope: None,
                    contract_version: WORLD_SERVICE_CONTRACT_VERSION,
                    version: projection_version(&pinned, &request.request.scope_id, &projection)?,
                    logical_tick: pinned.world.state().time,
                    continuation: event_cursor(
                        &pinned,
                        &request.request.scope_id,
                        projection.events.last().map_or(0, |event| event.id),
                    ),
                    view: projection,
                };
                response
                    .validate(&request.request)
                    .map_err(|e| e.to_string())?;
                sign_payload(signer, VIEW_PATH, &request, response)
            }
            CHANGES_PATH => {
                let request: SignedReadRequest<ReadWorldChangesRequest> = parse_strict(body)?;
                verify_read_request(CHANGES_PATH, &request)?;
                request.request.validate().map_err(|e| e.to_string())?;
                let pinned = pin_commit(history, identity, None)?;
                let agent = resolve_scope(
                    &pinned,
                    &request.request.cursor.scope_id,
                    &request.subject_public_key,
                )?;
                let expected = event_cursor(
                    &pinned,
                    &request.request.cursor.scope_id,
                    request.request.cursor.sequence,
                );
                expected
                    .validate_continuation(&request.request.cursor)
                    .map_err(|e| e.to_string())?;
                let first = pinned
                    .world
                    .journal()
                    .events
                    .first()
                    .map_or(0, |event| event.id);
                if request.request.cursor.sequence < first.saturating_sub(1) {
                    return Err("cursor expired by journal retention".into());
                }
                if request.request.cursor.sequence
                    > pinned
                        .world
                        .journal()
                        .events
                        .last()
                        .map_or(0, |event| event.id)
                {
                    return Err("cursor beyond pinned history".into());
                }
                let mut response = ReadWorldChangesResponse {
                    formal_profile: None,
                    execution_evidence_scope: None,
                    contract_version: WORLD_SERVICE_CONTRACT_VERSION,
                    changes: Vec::new(),
                    next_cursor: request.request.cursor.clone(),
                };
                for event in scoped_events(&pinned, agent.as_deref())
                    .into_iter()
                    .filter(|event| event.id > request.request.cursor.sequence)
                {
                    if response.changes.len() >= request.request.max_items.min(1024) as usize {
                        break;
                    }
                    let next = event_cursor(&pinned, &request.request.cursor.scope_id, event.id);
                    let previous = response.next_cursor.clone();
                    response.changes.push(WorldChange {
                        cursor: next.clone(),
                        change: serde_json::to_value(event).map_err(|e| e.to_string())?,
                    });
                    response.next_cursor = next;
                    if serde_json::to_vec(&response)
                        .map_err(|e| e.to_string())?
                        .len() as u64
                        > request.request.max_bytes.min(1024 * 1024)
                    {
                        response.changes.pop();
                        response.next_cursor = previous;
                        break;
                    }
                }
                response
                    .validate(&request.request)
                    .map_err(|e| e.to_string())?;
                if serde_json::to_vec(&response)
                    .map_err(|e| e.to_string())?
                    .len() as u64
                    > request.request.max_bytes
                {
                    return Err("changes response byte bound too small".into());
                }
                sign_payload(signer, CHANGES_PATH, &request, response)
            }
            _ => unreachable!(),
        }
    })();
    let (status, value, handled_ok) = match result {
        Ok(value) => (200, value, true),
        Err(reason) if reason == UNSUPPORTED_REQUEST_FIELD => (
            400,
            json!({"error": "unsupported_request_field", "reason": reason}),
            true,
        ),
        Err(_) => (
            503,
            json!({"error": "world_service_unavailable", "reason": PUBLIC_SERVICE_UNAVAILABLE}),
            true,
        ),
    };
    (status, serde_json::to_vec(&value).unwrap(), handled_ok)
}
