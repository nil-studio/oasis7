//! Shared headless canonical service-agent cognition primitives (context, lease, wait, release).
use crate::agent_execution::continuous_agent_harness::{
    ContinuousAgentRequestContextV1, ContinuousAgentTurnContextV1, Digest32,
};
use crate::agent_execution::llm_agent::LlmAgentConfig;
use crate::cognition_policy::{
    ContinuationCurrentContextV1, GoalSnapshotInputV1, GoalSnapshotProjector, MemoryWriteStore,
};
use crate::decision_provider::{
    ActionCatalogEntry, DecisionRequest, ObservationEnvelope, ProviderExecutionMode,
    ProviderInteractionTarget, ProviderMissionContext, ProviderNavigationNode,
    ProviderNearbyEntity, ProviderObservation, ProviderRecentEvent, ProviderSelfState,
};
use oasis7_agent_api::{
    BudgetContractV1, CONTINUOUS_AGENT_CONTEXT_DISCRIMINATOR, CONTINUOUS_AGENT_CONTEXT_VERSION,
    CapabilityInvocationContext, ContinuationBudgetV1 as SimulatorContinuationBudgetV1,
    ContinuationProposalV1 as SimulatorContinuationProposalV1,
    DEFAULT_PROVIDER_ACTION_SCHEMA_VERSION, DEFAULT_PROVIDER_OBSERVATION_SCHEMA_VERSION,
    ProviderDecision, RuntimeBindingV1, WakeConditionV1, h_v1,
};
use oasis7_runtime::{
    Action as RuntimeAction, COGNITION_FIXED_UNIT_EXPERIMENTAL_POLICY_REVISION,
    COGNITION_RESOURCE_VERSION_V1, CognitionContinuationProposalV1, CognitionLeaseQuoteV1,
    CognitionLeaseRequestV1, CognitionLeaseStatusV1, CognitionLeaseV1, CognitionReceiptV1,
    SchedulerWakeV1,
};
use oasis7_simulator::{
    Action as SimulatorAction, GeoPos, Location, Observation, ObservationAgent, ObservationRoster,
    WorldConfig,
};
use oasis7_wasm_abi::{CapabilityCatalogSnapshot, CapabilitySubject};
use oasis7_world_service::projection::WorldServiceProjection;
use serde_json::Value;

const COGNITION_LEASE_RESOURCE: &str = "cognition_units";
const PROVIDER_ADAPTER_PROTOCOL_VERSION: &str = "world-simulator-provider-loopback-http-v1";
const PROVIDER_BACKED_DECISION_SOURCE: &str = "provider_backed";
const LOCAL_BRIDGE_PROVIDER_BACKEND: &str = "provider_local_bridge";
const LOCAL_MOCK_PROVIDER_BACKEND: &str = "provider_local_mock";
const WORLDSIM_PROVIDER_CONTRACT: &str = "worldsim_provider_v1";
const LOOPBACK_HTTP_PROVIDER_TRANSPORT: &str = "loopback_http";
const REMOTE_HTTPS_PROVIDER_TRANSPORT: &str = "remote_https";
const DEFAULT_PROVIDER_CONNECT_TIMEOUT_MS: u64 = 3_000;
const DEFAULT_PROVIDER_AGENT_PROFILE: &str = "oasis7_p0_low_freq_npc";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderDecisionSettings {
    pub provider_transport: String,
    pub base_url: String,
    pub auth_token: Option<String>,
    pub connect_timeout_ms: u64,
    pub decision_timeout_ms: u64,
    pub agent_profile: String,
    pub execution_mode: ProviderExecutionMode,
}

pub fn provider_settings_from_env() -> Result<Option<ProviderDecisionSettings>, String> {
    if std::env::var_os("OASIS7_AGENT_PROVIDER_MODE").is_some() {
        return Err(
            "OASIS7_AGENT_PROVIDER_MODE was retired; use OASIS7_AGENT_DECISION_SOURCE".to_string(),
        );
    }
    let decision_source = std::env::var("OASIS7_AGENT_DECISION_SOURCE").unwrap_or_default();
    let decision_source = decision_source.trim();
    if decision_source.is_empty() {
        return Ok(None);
    }
    if decision_source != PROVIDER_BACKED_DECISION_SOURCE {
        return Err(format!(
            "unsupported agent decision source `{decision_source}`; expected provider_backed"
        ));
    }
    let backend = std::env::var("OASIS7_AGENT_PROVIDER_BACKEND")
        .unwrap_or_else(|_| LOCAL_BRIDGE_PROVIDER_BACKEND.to_string());
    if !matches!(
        backend.trim(),
        LOCAL_MOCK_PROVIDER_BACKEND | LOCAL_BRIDGE_PROVIDER_BACKEND
    ) {
        return Err(format!(
            "unsupported agent provider backend `{backend}`; expected provider_local_bridge or provider_local_mock"
        ));
    }
    let contract = std::env::var("OASIS7_AGENT_PROVIDER_CONTRACT")
        .unwrap_or_else(|_| WORLDSIM_PROVIDER_CONTRACT.to_string());
    if contract.trim() != WORLDSIM_PROVIDER_CONTRACT {
        return Err(format!(
            "unsupported agent provider contract `{contract}`; expected worldsim_provider_v1"
        ));
    }
    let raw_transport = std::env::var("OASIS7_AGENT_PROVIDER_TRANSPORT")
        .unwrap_or_else(|_| LOOPBACK_HTTP_PROVIDER_TRANSPORT.to_string());
    let transport = match raw_transport.trim() {
        LOOPBACK_HTTP_PROVIDER_TRANSPORT => LOOPBACK_HTTP_PROVIDER_TRANSPORT,
        REMOTE_HTTPS_PROVIDER_TRANSPORT => REMOTE_HTTPS_PROVIDER_TRANSPORT,
        _ => {
            return Err(format!(
                "unsupported agent provider transport `{raw_transport}`; expected loopback_http or remote_https"
            ));
        }
    };
    let base_url = std::env::var("OASIS7_AGENT_PROVIDER_URL").unwrap_or_default();
    let base_url = base_url.trim();
    if base_url.is_empty() {
        return Err(
            "OASIS7_AGENT_PROVIDER_URL is required for provider_backed/provider_local_bridge"
                .to_string(),
        );
    }
    let connect_timeout_ms = parse_positive_timeout_env(
        "OASIS7_AGENT_PROVIDER_CONNECT_TIMEOUT_MS",
        DEFAULT_PROVIDER_CONNECT_TIMEOUT_MS,
    )?;
    let decision_timeout_ms = parse_positive_timeout_env(
        "OASIS7_AGENT_PROVIDER_DECISION_TIMEOUT_MS",
        connect_timeout_ms,
    )?;
    let agent_profile = std::env::var("OASIS7_AGENT_PROVIDER_PROFILE")
        .unwrap_or_else(|_| DEFAULT_PROVIDER_AGENT_PROFILE.to_string());
    let agent_profile = agent_profile.trim();
    if agent_profile.is_empty() {
        return Err(
            "OASIS7_AGENT_PROVIDER_PROFILE cannot be empty for provider_backed/provider_local_bridge"
                .to_string(),
        );
    }
    let auth_token = std::env::var("OASIS7_AGENT_PROVIDER_AUTH_TOKEN")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    let execution_mode = std::env::var("OASIS7_AGENT_EXECUTION_LANE")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .map(|value| {
            ProviderExecutionMode::parse(value.as_str()).ok_or_else(|| {
                format!(
                    "invalid OASIS7_AGENT_EXECUTION_LANE value `{value}`: expected player_parity or headless_agent"
                )
            })
        })
        .transpose()?
        .unwrap_or(ProviderExecutionMode::HeadlessAgent);
    Ok(Some(ProviderDecisionSettings {
        provider_transport: transport.to_string(),
        base_url: base_url.to_string(),
        auth_token,
        connect_timeout_ms,
        decision_timeout_ms,
        agent_profile: agent_profile.to_string(),
        execution_mode,
    }))
}

fn parse_positive_timeout_env(name: &str, default_ms: u64) -> Result<u64, String> {
    let parsed = std::env::var(name)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .map(|value| {
            value
                .parse::<u64>()
                .map_err(|err| format!("invalid {name} value `{value}`: {err}"))
        })
        .transpose()?
        .unwrap_or(default_ms);
    if parsed == 0 {
        return Err(format!("{name} must be greater than zero"));
    }
    Ok(parsed)
}

pub fn builtin_cognition_settings(agent_id: &str) -> Result<ProviderDecisionSettings, String> {
    let config = LlmAgentConfig::from_default_sources_for_agent(agent_id)
        .map_err(|error| format!("builtin cognition config failed for {agent_id}: {error}"))?;
    Ok(ProviderDecisionSettings {
        provider_transport: "builtin_openai".to_string(),
        base_url: config.base_url,
        auth_token: None,
        connect_timeout_ms: config.timeout_ms.max(1),
        decision_timeout_ms: config.timeout_ms.max(1),
        agent_profile: config.prompt_profile.as_str().to_string(),
        execution_mode: ProviderExecutionMode::HeadlessAgent,
    })
}

pub fn provider_phase1_action_catalog() -> Vec<ActionCatalogEntry> {
    vec![
        ActionCatalogEntry::new("wait", "yield current turn without acting"),
        ActionCatalogEntry::new("wait_ticks", "sleep for a bounded number of ticks"),
        ActionCatalogEntry::new("move_agent", "move to a neighboring location"),
        ActionCatalogEntry::new(
            "harvest_radiation",
            "recover electricity before industrial expansion or recipe execution",
        ),
        ActionCatalogEntry::new(
            "mine_compound",
            "extract raw compound mass when recovery needs material inputs",
        ),
        ActionCatalogEntry::new(
            "refine_compound",
            "convert compound mass into hardware output for recovery",
        ),
        ActionCatalogEntry::new(
            "build_factory",
            "start the first compatible factory line for industrial progression",
        ),
        ActionCatalogEntry::new(
            "schedule_recipe",
            "run the next compatible recipe on an existing factory line",
        ),
        ActionCatalogEntry::new("speak_to_nearby", "emit a lightweight nearby speech event"),
        ActionCatalogEntry::new(
            "inspect_target",
            "emit a lightweight target inspection event",
        ),
        ActionCatalogEntry::new(
            "simple_interact",
            "emit a lightweight simple interaction event",
        ),
    ]
}

pub fn provider_phase1_memory_summary() -> String {
    concat!(
        "goal=post_onboarding.establish_first_capability; ",
        "开局默认种子资源通常已足够首个 smelter（例如 electricity>=10 且 data>=5）；",
        "若当前没有 factory.smelter.mk1，不要先 harvest_radiation，优先 build_factory(factory.smelter.mk1)。",
        "只有在 electricity<10 时才先 harvest_radiation；只有在 data<5 时才先 mine_compound/refine_compound。 ",
        "build_factory 成功后立刻 schedule_recipe(",
        "recipe.smelter.iron_ingot|recipe.smelter.copper_wire|recipe.smelter.polymer_resin|recipe.smelter.alloy_plate",
        ")；不要长期停留在 wait/move/speak/inspect。"
    )
    .to_string()
}

pub fn runtime_live_phase1_short_term_goal() -> String {
    concat!(
        "post_onboarding.establish_first_capability 阶段，建设可持续工业线。 ",
        "开局种子资源已足够首个 smelter：若 self_resources.electricity>=10 且 data>=5 且还没有 factory.smelter.mk1，",
        "优先 build_factory(factory.smelter.mk1)，不要先 harvest_radiation。 ",
        "只有在 electricity<10 时才先 harvest_radiation；只有在 data<5 时才先 mine_compound/refine_compound。 ",
        "smelter 建好后立刻 schedule_recipe(recipe.smelter.iron_ingot 或其他首批 smelter 配方)，避免 wait。"
    )
    .to_string()
}

pub fn runtime_live_provider_observation_from_observation(
    observation: &Observation,
    mode: ProviderExecutionMode,
    action_catalog: &[ActionCatalogEntry],
    recent_event_summary: &[String],
) -> ProviderObservation {
    let mut locations = observation.visible_locations.clone();
    locations.sort_by(|left, right| {
        left.distance_cm
            .cmp(&right.distance_cm)
            .then_with(|| left.location_id.cmp(&right.location_id))
    });
    let mut agents = observation.visible_agents.clone();
    agents.sort_by(|left, right| {
        left.distance_cm
            .cmp(&right.distance_cm)
            .then_with(|| left.agent_id.cmp(&right.agent_id))
    });
    let current_location = locations
        .iter()
        .find(|location| location.distance_cm == 0)
        .or_else(|| locations.first())
        .map(|location| location.location_id.clone())
        .unwrap_or_else(|| format!("agent:{}:position", observation.agent_id));
    let move_available = action_catalog
        .iter()
        .any(|entry| entry.action_ref == "move_agent");
    let inspect_available = action_catalog
        .iter()
        .any(|entry| entry.action_ref == "inspect_target");
    let speak_available = action_catalog
        .iter()
        .any(|entry| entry.action_ref == "speak_to_nearby");
    let mut nearby_entities = locations
        .iter()
        .map(|location| ProviderNearbyEntity {
            entity_ref: location.location_id.clone(),
            kind: "location".to_string(),
            relation: if location.distance_cm == 0 {
                "current_location".to_string()
            } else {
                "reachable_location".to_string()
            },
            relative_hint: format!(
                "distance_cm={} visible_name={}",
                location.distance_cm.max(0),
                location.name
            ),
            interaction_hint: (location.distance_cm > 0 && move_available)
                .then(|| "move_agent".to_string()),
        })
        .collect::<Vec<_>>();
    nearby_entities.extend(agents.iter().map(|agent| ProviderNearbyEntity {
        entity_ref: agent.agent_id.clone(),
        kind: "agent".to_string(),
        relation: "nearby_agent".to_string(),
        relative_hint: format!("distance_cm={}", agent.distance_cm.max(0)),
        interaction_hint: if speak_available {
            Some("speak_to_nearby".to_string())
        } else if inspect_available {
            Some("inspect_target".to_string())
        } else {
            None
        },
    }));
    let local_navigation_graph = if matches!(mode, ProviderExecutionMode::HeadlessAgent) {
        locations
            .iter()
            .map(|location| ProviderNavigationNode {
                node_ref: location.location_id.clone(),
                relation: if location.distance_cm == 0 {
                    "current_location".to_string()
                } else {
                    "reachable_location".to_string()
                },
                relative_hint: format!(
                    "distance_cm={} visible_name={}",
                    location.distance_cm.max(0),
                    location.name
                ),
                traversable: location.distance_cm >= 0,
            })
            .collect()
    } else {
        Vec::new()
    };
    let interaction_targets = if matches!(mode, ProviderExecutionMode::HeadlessAgent) {
        let mut targets = Vec::new();
        if move_available {
            targets.extend(
                locations
                    .iter()
                    .filter(|location| location.distance_cm > 0)
                    .map(|location| ProviderInteractionTarget {
                        target_ref: location.location_id.clone(),
                        target_kind: "location".to_string(),
                        interaction_hint: "move_agent".to_string(),
                    }),
            );
        }
        if inspect_available {
            targets.extend(agents.iter().map(|agent| ProviderInteractionTarget {
                target_ref: agent.agent_id.clone(),
                target_kind: "agent".to_string(),
                interaction_hint: "inspect_target".to_string(),
            }));
        }
        targets
    } else {
        Vec::new()
    };
    ProviderObservation {
        self_state: ProviderSelfState {
            location_ref: current_location.clone(),
            pose_hint: match mode {
                ProviderExecutionMode::PlayerParity => {
                    format!("player_visible_pose@{current_location}")
                }
                ProviderExecutionMode::HeadlessAgent => format!(
                    "grid_pose=({}, {}, {}) visibility_range_cm={}",
                    observation.pos.x_cm,
                    observation.pos.y_cm,
                    observation.pos.z_cm,
                    observation.visibility_range_cm
                ),
            },
            status_flags: Vec::new(),
            resource_summary: observation
                .self_resources
                .amounts
                .iter()
                .map(|(kind, amount)| (format!("{kind:?}"), *amount))
                .collect(),
        },
        mission_context: ProviderMissionContext {
            goal_summary: match mode {
                ProviderExecutionMode::PlayerParity => {
                    "preserve player-visible forward progress".to_string()
                }
                ProviderExecutionMode::HeadlessAgent => {
                    "preserve deterministic local progress with structured hints".to_string()
                }
            },
            blocked_reason: None,
        },
        nearby_entities,
        recent_events: recent_event_summary
            .iter()
            .rev()
            .enumerate()
            .map(|(index, summary)| ProviderRecentEvent {
                event_ref: format!("recent_event_{index}"),
                kind: "runtime_event_summary".to_string(),
                summary: summary.clone(),
                age_ticks: index as u64,
            })
            .collect(),
        local_navigation_graph,
        hazard_summary: Vec::new(),
        interaction_targets,
    }
}

pub fn provider_payer_id(request: &ContinuousAgentRequestContextV1) -> Result<String, String> {
    let invocation = request
        .base_decision_request
        .capability_invocation_context
        .as_ref()
        .ok_or_else(|| {
            "Runtime provider invocation is missing its payer authority context".to_string()
        })?;
    let CapabilitySubject::Agent {
        agent_id,
        owner_binding,
        ..
    } = &invocation.subject
    else {
        return Err("Runtime provider invocation subject is not an Agent".to_string());
    };
    if agent_id != &request.agent_subject {
        return Err(
            "Runtime provider invocation subject does not match the request Agent".to_string(),
        );
    }
    if owner_binding.trim().is_empty() {
        return Err("Runtime provider invocation owner binding is empty".to_string());
    }
    Ok(owner_binding.clone())
}

pub fn provider_cognition_lease_request_for_service(
    request: &ContinuousAgentRequestContextV1,
) -> Result<CognitionLeaseRequestV1, String> {
    let payer_id = provider_payer_id(request)?;
    let invocation_key = request.provider_invocation_key().to_string();
    let quote = CognitionLeaseQuoteV1::new(
        format!("cognition-quote:{invocation_key}"),
        COGNITION_LEASE_RESOURCE,
        1,
    )
    .with_authority(
        payer_id.clone(),
        COGNITION_RESOURCE_VERSION_V1,
        "provider_cognition",
        "agent_turn",
        COGNITION_FIXED_UNIT_EXPERIMENTAL_POLICY_REVISION,
        request.capability_invocation_context_digest.to_string(),
        request.runtime_binding.base_world_hash.to_string(),
    );
    Ok(CognitionLeaseRequestV1::new(
        invocation_key,
        payer_id,
        request.agent_subject.clone(),
        request.agent_session_id.clone(),
        request.agent_turn_id.clone(),
        request.decision_request_id.clone(),
        request.request_digest.to_string(),
        quote,
    ))
}

pub fn provider_wait_precondition_digest(observation: &Observation) -> String {
    h_v1("oasis7.cognition.provider-wait-precondition.v1", &{
        let mut stable = observation.clone();
        stable.time = 0;
        stable
    })
    .to_string()
}

pub fn provider_policy_context_digest(request: &ContinuousAgentRequestContextV1) -> String {
    let policy_hash = request
        .base_decision_request
        .capability_catalog
        .as_ref()
        .map(|catalog| catalog.policy_hash.as_str())
        .unwrap_or("missing-provider-policy");
    h_v1("oasis7.cognition.provider-policy.v1", &policy_hash).to_string()
}

pub fn observe_service_projection_agent(
    projection: &WorldServiceProjection,
    agent_id: &str,
) -> Result<Observation, String> {
    let mut roster = ObservationRoster::default();
    for (id, cell) in &projection.state.agents {
        let pos = cell.state.pos;
        let location_id = format!("runtime:{}:{}:{}", pos.x_cm, pos.y_cm, pos.z_cm);
        roster
            .added_locations
            .entry(location_id.clone())
            .or_insert_with(|| Location::new(&location_id, format!("runtime-{location_id}"), pos));
        roster.agents.insert(
            id.clone(),
            ObservationAgent {
                location_id,
                pos,
                resources: cell.state.resources.clone(),
            },
        );
    }
    roster
        .observe_agent_at(
            agent_id,
            projection.state.time,
            WorldConfig::default().visibility_range_cm,
            None,
        )
        .map_err(|error| format!("{error:?}"))
}

#[allow(clippy::too_many_arguments)]
pub fn build_service_provider_context(
    session_id: &str,
    sequence: u64,
    agent_id: &str,
    observation: Observation,
    settings: &ProviderDecisionSettings,
    runtime_binding: RuntimeBindingV1,
    catalog: CapabilityCatalogSnapshot,
    invocation: CapabilityInvocationContext,
    continuation: Option<&SimulatorContinuationProposalV1>,
    memory_store: &MemoryWriteStore,
    short_term_goal_override: Option<String>,
) -> Result<
    (
        ContinuousAgentTurnContextV1,
        ContinuousAgentRequestContextV1,
    ),
    String,
> {
    let goal_snapshot = GoalSnapshotProjector::project(
        Some(GoalSnapshotInputV1 {
            revision: 1,
            short_term_summary: short_term_goal_override
                .unwrap_or_else(runtime_live_phase1_short_term_goal),
            long_term_summary: String::new(),
            blocked_reason: None,
            provenance: "harness_projection".to_string(),
        }),
        None,
    )
    .map_err(|error| format!("trusted provider goal snapshot invalid: {error}"))?;
    let action_catalog = provider_phase1_action_catalog();
    let memory_snapshot = memory_store.context_snapshot(agent_id, session_id, "session_private", 8);
    let mut memory_summary = provider_phase1_memory_summary();
    if !memory_snapshot.entries.is_empty() {
        memory_summary.push_str("\ncommitted_memory_snapshot:");
        for entry in &memory_snapshot.entries {
            memory_summary.push_str("\n- ");
            memory_summary.push_str(entry.summary.as_str());
            if !entry.tags.is_empty() {
                memory_summary.push_str(" [");
                memory_summary.push_str(entry.tags.join(",").as_str());
                memory_summary.push(']');
            }
        }
        const MAX_SUMMARY_BYTES: usize = 4096;
        if memory_summary.len() > MAX_SUMMARY_BYTES {
            let mut end = MAX_SUMMARY_BYTES;
            while !memory_summary.is_char_boundary(end) {
                end -= 1;
            }
            memory_summary.truncate(end);
        }
    }
    let provider_observation = runtime_live_provider_observation_from_observation(
        &observation,
        settings.execution_mode,
        action_catalog.as_slice(),
        &[],
    );
    let capability_catalog_digest = h_v1("oasis7.cognition.capability-catalog.v1", &catalog);
    let capability_invocation_context_digest = h_v1(
        "oasis7.cognition.capability-invocation-context.v1",
        &invocation,
    );
    let base_decision_request = DecisionRequest {
        observation: ObservationEnvelope {
            agent_id: agent_id.to_string(),
            world_time: observation.time,
            mode: settings.execution_mode,
            observation_schema_version: DEFAULT_PROVIDER_OBSERVATION_SCHEMA_VERSION.to_string(),
            action_schema_version: DEFAULT_PROVIDER_ACTION_SCHEMA_VERSION.to_string(),
            environment_class: Some("runtime_live".to_string()),
            fallback_reason: None,
            recent_event_summary: provider_observation
                .recent_events
                .iter()
                .map(|event| event.summary.clone())
                .collect(),
            observation: provider_observation,
            memory_summary: Some(memory_summary),
            action_catalog,
            module_command_catalog: Vec::new(),
            timeout_budget_ms: settings.decision_timeout_ms,
        },
        provider_config_ref: Some(format!(
            "provider://{}/runtime-live/{}",
            settings.provider_transport, agent_id
        )),
        agent_profile: Some(settings.agent_profile.clone()),
        fixture_id: None,
        replay_id: None,
        capability_catalog: Some(catalog),
        capability_invocation_context: Some(invocation),
        timeout_budget_ms: settings.decision_timeout_ms,
    };
    let agent_turn_id = continuation
        .map(|value| value.agent_turn_id.clone())
        .unwrap_or_else(|| format!("{session_id}-turn-{sequence}"));
    let decision_request_id = continuation
        .map(|value| value.decision_request_id.clone())
        .unwrap_or_else(|| format!("{session_id}-request-{sequence}"));
    let mut request_context = ContinuousAgentRequestContextV1 {
        base_decision_request,
        context_discriminator: CONTINUOUS_AGENT_CONTEXT_DISCRIMINATOR.to_string(),
        context_version: CONTINUOUS_AGENT_CONTEXT_VERSION,
        protocol_version: "oasis7.continuous-agent-request.v1".to_string(),
        agent_session_id: session_id.to_string(),
        agent_turn_id: agent_turn_id.clone(),
        decision_request_id: decision_request_id.clone(),
        retry_seq: sequence,
        transport_attempt: 1,
        agent_subject: agent_id.to_string(),
        runtime_binding,
        observation_digest: h_v1("oasis7.cognition.observation.v1", &Value::Null),
        capability_catalog_digest,
        capability_invocation_context_digest,
        memory_snapshot_digest: Digest32::from(memory_snapshot.digest.clone()),
        goal_snapshot_digest: Digest32::from(goal_snapshot.digest.clone()),
        continuation_digest: continuation
            .map(|value| h_v1("oasis7.cognition.continuation.v1", value))
            .unwrap_or_else(|| h_v1("oasis7.cognition.continuation.v1", &Value::Null)),
        adapter_protocol_version: PROVIDER_ADAPTER_PROTOCOL_VERSION.to_string(),
        budget_contract: BudgetContractV1 {
            max_latency_ms: settings.decision_timeout_ms,
            max_repair_attempts: 0,
            max_model_calls: 4,
            max_tool_calls: 3,
        },
        request_digest: Digest32::default(),
    };
    request_context.observation_digest = h_v1(
        "oasis7.cognition.observation.v1",
        &request_context.base_decision_request.observation,
    );
    request_context.request_digest = request_context.request_digest();
    request_context
        .validate_production_lane()
        .map_err(|error| format!("provider request context invalid: {error}"))?;
    let turn_context = ContinuousAgentTurnContextV1 {
        agent_id: agent_id.to_string(),
        agent_session_id: session_id.to_string(),
        agent_turn_id,
        decision_request_id,
        request_digest: request_context.request_digest.clone(),
        memory_snapshot,
        goal_snapshot,
        continuation: continuation.cloned(),
    };
    turn_context
        .validate_for_agent(agent_id)
        .map_err(|error| format!("provider turn context invalid: {error}"))?;
    Ok((turn_context, request_context))
}

pub fn build_hosted_wait_proposal_parts<A, Q>(
    turn_context: &ContinuousAgentTurnContextV1,
    request: &ContinuousAgentRequestContextV1,
    decision: &ProviderDecision<A, Q>,
    observation: Observation,
) -> Result<
    (
        SimulatorContinuationProposalV1,
        CognitionContinuationProposalV1,
        ContinuationCurrentContextV1,
    ),
    String,
> {
    let precondition_digest = provider_wait_precondition_digest(&observation);
    let current = ContinuationCurrentContextV1::from_observation(
        observation,
        &turn_context.goal_snapshot,
        provider_policy_context_digest(request),
        precondition_digest,
    );
    current
        .validate_for_agent(request.agent_subject.as_str())
        .map_err(|error| format!("provider Wait current context invalid: {error}"))?;
    let wait_ticks = match decision {
        ProviderDecision::WaitTicks { ticks } => (*ticks).max(1),
        _ => 1,
    };
    let wake_tick = request.runtime_binding.base_tick.saturating_add(wait_ticks);
    let mut simulator = SimulatorContinuationProposalV1 {
        schema_version: 1,
        continuation_proposal_id: format!(
            "provider-wait:{}:{}:{}",
            request.agent_subject, request.agent_turn_id, request.decision_request_id
        ),
        world_id: request.runtime_binding.world_id.clone(),
        agent_id: request.agent_subject.clone(),
        agent_session_id: request.agent_session_id.clone(),
        agent_turn_id: request.agent_turn_id.clone(),
        decision_request_id: request.decision_request_id.clone(),
        origin_turn_id: request.agent_turn_id.clone(),
        origin_request_digest: request.request_digest.to_string(),
        action_or_plan_kind: "wait".to_string(),
        action_or_envelope_digest: None,
        remaining_budget: SimulatorContinuationBudgetV1 {
            unit: "ticks".to_string(),
            value: 2,
        },
        baseline_observation_digest: current.authority.baseline_observation_digest.clone(),
        goal_digest: current.authority.goal_digest.clone(),
        policy_digest: current.authority.policy_digest.clone(),
        policy_revision: turn_context.goal_snapshot.revision.max(1),
        precondition_summary: "provider wait until the next Runtime tick".to_string(),
        precondition_digest: current.authority.precondition_digest.clone(),
        wake_conditions: vec![WakeConditionV1 {
            schema_version: "wake-condition.v1".to_string(),
            kind: "at_or_after_tick".to_string(),
            logical_tick: Some(wake_tick),
            event_digest: None,
            receipt_id: None,
            subject: None,
            path_or_rule: None,
            operator: None,
            expected_value_bytes: None,
        }],
        valid_until_tick: Some(wake_tick.saturating_add(16)),
        source: "provider_wait".to_string(),
        proposal_digest: String::new(),
    };
    simulator.proposal_digest = simulator
        .proposal_digest()
        .map_err(|error| format!("provider Wait Harness proposal invalid: {error}"))?
        .to_string();
    let mut runtime: CognitionContinuationProposalV1 = serde_json::from_value(
        serde_json::to_value(&simulator)
            .map_err(|error| format!("provider Wait Runtime proposal encoding failed: {error}"))?,
    )
    .map_err(|error| format!("provider Wait Runtime proposal decoding failed: {error}"))?;
    runtime.proposal_digest = runtime.proposal_digest();
    Ok((simulator, runtime, current))
}

pub fn runtime_continuation_for_projected_wake(
    projection: &WorldServiceProjection,
    wake: &SchedulerWakeV1,
    session_id: &str,
    sequence: u64,
) -> Result<
    (
        SimulatorContinuationProposalV1,
        CognitionContinuationProposalV1,
    ),
    String,
> {
    let continuation = projection
        .continuations
        .iter()
        .find(|continuation| {
            continuation.continuation_id == wake.continuation_id
                && continuation.agent_id == wake.agent_id
        })
        .cloned()
        .ok_or("authorized continuation missing")?;
    if continuation.remaining_budget.value <= 1 {
        return Err(format!(
            "Runtime continuation {} has no budget for a resumed request",
            continuation.continuation_id
        ));
    }
    let mut proposal = serde_json::to_value(continuation).map_err(|error| {
        format!(
            "Runtime continuation {} cannot cross provider boundary: {error}",
            wake.continuation_id
        )
    })?;
    let projected_context = projection
        .continuation_contexts
        .get(&wake.continuation_id)
        .map(serde_json::to_value)
        .transpose()
        .map_err(|error| format!("canonical continuation context invalid: {error}"))?
        .ok_or("authorized canonical continuation context missing")?;
    if let Some(context) = projected_context.as_object() {
        for field in [
            "baseline_observation_digest",
            "goal_digest",
            "policy_digest",
            "policy_revision",
            "precondition_summary",
            "precondition_digest",
        ] {
            if let Some(value) = context.get(field) {
                proposal[field] = value.clone();
            }
        }
    }
    proposal["action_or_plan_kind"] = serde_json::json!("continuation_resume");
    proposal["source"] = serde_json::json!("runtime-resume");
    let continuation_proposal_id = format!(
        "{}:resume:{}",
        proposal["continuation_proposal_id"]
            .as_str()
            .unwrap_or("continuation"),
        sequence
    );
    proposal["continuation_proposal_id"] = serde_json::json!(continuation_proposal_id);
    proposal["agent_session_id"] = serde_json::json!(session_id);
    proposal["agent_turn_id"] = serde_json::json!(format!("{session_id}-turn-{sequence}"));
    proposal["decision_request_id"] = serde_json::json!(format!("{session_id}-request-{sequence}"));
    let remaining = proposal
        .get("remaining_budget")
        .and_then(Value::as_object)
        .and_then(|budget| budget.get("value"))
        .and_then(Value::as_u64)
        .and_then(|value| value.checked_sub(1))
        .ok_or_else(|| "Runtime continuation budget is exhausted".to_string())?;
    proposal["remaining_budget"]["value"] = serde_json::json!(remaining);
    proposal["schema_version"] = serde_json::json!(1);
    proposal["next_wake_tick"] = Value::Null;
    let mut simulator = serde_json::from_value::<SimulatorContinuationProposalV1>(proposal.clone())
        .map_err(|error| {
            format!(
                "Runtime continuation {} cannot cross provider boundary: {error}",
                wake.continuation_id
            )
        })?;
    simulator.proposal_digest = simulator
        .proposal_digest()
        .map_err(|error| format!("simulator continuation digest failed: {error}"))?
        .to_string();
    let mut runtime =
        serde_json::from_value::<CognitionContinuationProposalV1>(proposal).map_err(|error| {
            format!(
                "Runtime continuation {} cannot produce admission proposal: {error}",
                wake.continuation_id
            )
        })?;
    runtime.proposal_digest = runtime.proposal_digest();
    Ok((simulator, runtime))
}

pub fn validate_service_release_receipt_fields(
    request: &ContinuousAgentRequestContextV1,
    lease: &CognitionLeaseV1,
    value: Value,
) -> Result<(), String> {
    if lease.agent_id != request.agent_subject
        || lease.agent_session_id != request.agent_session_id
        || lease.agent_turn_id != request.agent_turn_id
        || lease.decision_request_id != request.decision_request_id
        || lease.request_digest != request.request_digest.to_string()
    {
        return Err("canonical release lease identity mismatch".into());
    }
    let receipt: CognitionReceiptV1 = serde_json::from_value(value)
        .map_err(|error| format!("canonical release receipt decode failed: {error}"))?;
    receipt
        .validate()
        .map_err(|error| format!("canonical release receipt invalid: {error}"))?;
    if receipt.operation != "release"
        || receipt.status != CognitionLeaseStatusV1::Released
        || receipt.lease_id != lease.lease_id
        || receipt.idempotency_key != lease.idempotency_key
        || receipt.account_id != lease.account_id
        || receipt.agent_id != lease.agent_id
        || receipt.agent_session_id != lease.agent_session_id
        || receipt.agent_turn_id != lease.agent_turn_id
        || receipt.decision_request_id != lease.decision_request_id
        || receipt.request_digest != lease.request_digest
        || receipt.quote != lease.quote
        || receipt.reserved_amount != lease.reserved_amount
        || receipt.released_amount != lease.reserved_amount
        || receipt.consumed_amount != 0
        || receipt.refunded_amount != 0
        || receipt.net_amount != 0
    {
        return Err("canonical release receipt identity or accounting mismatch".into());
    }
    Ok(())
}

pub fn simulator_move_action_to_runtime(action: &SimulatorAction) -> Option<RuntimeAction> {
    let SimulatorAction::MoveAgent { agent_id, to } = action else {
        return None;
    };
    let raw = to.strip_prefix("runtime:")?;
    let mut parts = raw.split(':');
    let x = parts.next()?.parse::<i64>().ok()?;
    let y = parts.next()?.parse::<i64>().ok()?;
    let z = parts.next()?.parse::<i64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some(RuntimeAction::MoveAgent {
        agent_id: agent_id.clone(),
        to: GeoPos::new(x, y, z),
    })
}
