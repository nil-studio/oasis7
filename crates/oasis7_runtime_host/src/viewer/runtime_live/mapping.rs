use super::ViewerLiveDecisionMode;
use super::control_plane::{RuntimeLlmSidecar, runtime_provider_settings_from_env};
use super::location_id_for_pos;
use super::power_projection::runtime_storage_power_statuses;
use super::support::FORMAL_RELEASE_DEFAULT_BOOTSTRAP_AGENT_ID;
use crate::bootstrap::formal_release_default_seed_location_for_pos;
use crate::geometry::{GeoPos, space_distance_cm};
#[cfg(test)]
#[cfg_attr(not(feature = "test_tier_full"), allow(unused_imports))]
use crate::runtime::RejectReason as RuntimeRejectReason;
use crate::runtime::{
    AgentActivityStatus, DomainEvent as RuntimeDomainEvent, WorldEvent as RuntimeWorldEvent,
    WorldEventBody as RuntimeWorldEventBody,
};
use crate::simulator::WorldEvent;
use oasis7_agent_api::{
    DEFAULT_PROVIDER_ACTION_SCHEMA_VERSION, DEFAULT_PROVIDER_OBSERVATION_SCHEMA_VERSION,
};
use oasis7_client_api::{provider_phase1_required_actions, provider_phase1_required_capabilities};
#[cfg(test)]
#[cfg_attr(not(feature = "test_tier_full"), allow(unused_imports))]
use oasis7_simulator::RejectReason as SimulatorRejectReason;
use oasis7_simulator::{
    Agent, AgentActivityProjectionV1, AgentExecutionDebugContext, Factory, Location, ResourceOwner,
    WorldConfig, WorldEventKind, WorldModel,
};
use std::borrow::Cow;
use std::collections::BTreeMap;

#[path = "mapping_events.rs"]
mod mapping_events;
#[path = "mapping_helpers.rs"]
mod mapping_helpers;
pub(super) use mapping_events::{
    action_accepted_player_feedback, fallback_non_empty, material_stack_summary,
    runtime_fallback_event_kind, runtime_reject_reason_to_simulator, runtime_structured_event,
    seed_location_id_for_agent_or_pos, seed_location_id_for_pos,
};
#[cfg(test)]
#[path = "mapping_module_visual_tests.rs"]
mod module_visual_tests;
// tier_full(slow): Multi-seed world state to simulator model projection suite (>= 300 LOC compile-budgeted suite)
#[cfg(all(test, feature = "test_tier_full"))]
#[path = "mapping_seed_tests.rs"]
mod seed_tests;

pub(super) fn runtime_state_to_simulator_model(
    state: &crate::runtime::WorldState,
    sidecar: &RuntimeLlmSidecar,
    seed_model: Option<&WorldModel>,
) -> WorldModel {
    let empty;
    let seed = match seed_model {
        Some(seed) => seed,
        None => {
            empty = WorldModel::default();
            &empty
        }
    };
    // The wire snapshot requires a complete model. Spell out all fields so
    // additions must choose an authority instead of inheriting stale seed data.
    let mut model = WorldModel {
        agents: BTreeMap::new(),
        factories: BTreeMap::new(),
        module_visual_entities: state.module_visual_entities.clone(),
        agent_execution_debug_contexts: collect_agent_execution_debug_contexts(
            state.agents.keys().map(String::as_str),
            sidecar,
        ),
        agent_prompt_profiles: sidecar.prompt_profiles.clone(),
        agent_player_bindings: sidecar.agent_player_bindings.clone(),
        agent_player_public_key_bindings: sidecar.agent_public_key_bindings.clone(),
        player_auth_last_nonce: sidecar.player_auth_last_nonce.clone(),

        agent_long_term_memories: seed.agent_long_term_memories.clone(),
        locations: seed.locations.clone(),
        assets: seed.assets.clone(),
        module_artifacts: seed.module_artifacts.clone(),
        installed_modules: seed.installed_modules.clone(),
        module_artifact_listings: seed.module_artifact_listings.clone(),
        module_artifact_bids: seed.module_artifact_bids.clone(),
        next_module_market_order_id: seed.next_module_market_order_id,
        next_module_market_sale_id: seed.next_module_market_sale_id,
        power_plants: seed.power_plants.clone(),
        regional_infrastructure: seed.regional_infrastructure.clone(),
        power_order_book: seed.power_order_book.clone(),
        next_social_fact_id: seed.next_social_fact_id,
        social_facts: seed.social_facts.clone(),
        next_social_edge_id: seed.next_social_edge_id,
        social_edges: seed.social_edges.clone(),
        social_stake_pool: seed.social_stake_pool.clone(),
        owner_materials: seed.owner_materials.clone(),
        chunks: seed.chunks.clone(),
        chunk_resource_budgets: seed.chunk_resource_budgets.clone(),
        chunk_boundary_reservations: seed.chunk_boundary_reservations.clone(),
    };
    let runtime_power_statuses = runtime_storage_power_statuses(state);

    for (agent_id, cell) in &state.agents {
        let (location_id, new_location) = resolve_runtime_location(
            sidecar,
            seed_model,
            agent_id,
            cell.state.pos,
            &model.locations,
        );
        if let Some(location) = new_location {
            model.locations.insert(location_id.clone(), location);
        }

        let mut agent = Agent::new(agent_id.clone(), location_id, cell.state.pos);
        agent.body = cell.state.body.clone();
        agent.resources = cell.state.resources.clone();
        agent.activity = cell
            .activity
            .as_ref()
            .map(runtime_agent_activity_to_simulator_projection);
        if let Some(power) = runtime_power_statuses.get(agent_id) {
            agent.power = power.clone();
        }
        model.agents.insert(agent_id.clone(), agent);
    }

    // Runtime factories supersede seed factories at their builder's canonical location.
    for factory in state.factories.values() {
        let location_id = model
            .agents
            .get(&factory.builder_agent_id)
            .map(|agent| agent.location_id.clone())
            .unwrap_or_else(|| factory.site_id.clone());
        model.factories.insert(
            factory.factory_id.clone(),
            Factory {
                id: factory.factory_id.clone(),
                owner: ResourceOwner::Agent {
                    agent_id: factory.builder_agent_id.clone(),
                },
                location_id,
                kind: factory.spec.factory_id.clone(),
            },
        );
    }

    // Derived ownership is a read projection. It never changes the player's
    // primary binding, creates starter support, or authorizes a command.
    for agent_id in state
        .agents
        .keys()
        .filter(|id| state.is_manufactured_agent(id))
    {
        model.agent_player_bindings.remove(agent_id);
        model.agent_player_public_key_bindings.remove(agent_id);
        if let Some(owner) = state.resolved_agent_owner(agent_id) {
            model
                .agent_player_bindings
                .insert(agent_id.clone(), owner.player_id);
            if let Some(key) = owner.public_key {
                model
                    .agent_player_public_key_bindings
                    .insert(agent_id.clone(), key);
            }
        }
    }

    model
}

/// Resolve the agent's canonical ID before checking whether a row is needed.
/// An added row is always stored by its embedded ID, so remembering its
/// position alone suffices to follow a previously dangling seed reference.
fn runtime_location_source<'a>(
    sidecar: &RuntimeLlmSidecar,
    seed: Option<&'a WorldModel>,
    id: &str,
    pos: GeoPos,
    added_pos: impl Fn(&str) -> Option<GeoPos>,
) -> (String, Option<Cow<'a, Location>>) {
    if let Some(model) = seed
        && let Some(agent) = model.agents.get(id)
    {
        let key = &agent.location_id;
        match model.locations.get(key) {
            Some(location) if location.pos == pos => {
                return (location.id.clone(), Some(Cow::Borrowed(location)));
            }
            None if added_pos(key) == Some(pos) => return (key.clone(), None),
            _ => {}
        }
    }
    if let Some(location) = seed_location_for_runtime_agent(sidecar, id, pos) {
        return (location.id.clone(), Some(Cow::Owned(location)));
    }
    (location_id_for_pos(pos), None)
}

fn runtime_location(id: &str, pos: GeoPos) -> Location {
    Location::new(id, format!("runtime-{id}"), pos)
}

/// Accept either an incremental map or the wire snapshot's already seeded
/// destination. Never overwrite a seed key or an earlier agent's insertion.
pub(super) fn resolve_runtime_location(
    sidecar: &RuntimeLlmSidecar,
    seed: Option<&WorldModel>,
    id: &str,
    pos: GeoPos,
    added: &BTreeMap<String, Location>,
) -> (String, Option<Location>) {
    let (key, source) =
        runtime_location_source(sidecar, seed, id, pos, |key| added.get(key).map(|l| l.pos));
    if added.contains_key(&key) || seed.is_some_and(|model| model.locations.contains_key(&key)) {
        return (key, None);
    }
    let location = source
        .map(Cow::into_owned)
        .unwrap_or_else(|| runtime_location(&key, pos));
    (key, Some(location))
}

/// Spatial and radiation reads borrow seed rows. A trade with no dangling
/// references needs only the ID and passes no destination at all.
pub(super) fn project_runtime_location<'a>(
    sidecar: &RuntimeLlmSidecar,
    seed: Option<&'a WorldModel>,
    id: &str,
    pos: GeoPos,
    locations: Option<&mut BTreeMap<String, Cow<'a, Location>>>,
) -> String {
    let (key, source) = runtime_location_source(sidecar, seed, id, pos, |key| {
        locations.as_ref()?.get(key).map(|l| l.pos)
    });
    if let Some(locations) = locations {
        locations
            .entry(key.clone())
            .or_insert_with(|| source.unwrap_or_else(|| Cow::Owned(runtime_location(&key, pos))));
    }
    key
}

pub(super) fn runtime_location_stock<'a>(
    state: &crate::runtime::WorldState,
    sidecar: &RuntimeLlmSidecar,
    seed: Option<&'a WorldModel>,
    location_id: &str,
) -> Option<Cow<'a, oasis7_simulator::ResourceStock>> {
    let seeded = |id: &str| seed.and_then(|model| model.locations.get(id));
    if let Some(location) = seeded(location_id) {
        return Some(Cow::Borrowed(&location.resources));
    }
    let mut added = BTreeMap::new();
    for (agent_id, cell) in &state.agents {
        let pos = cell.state.pos;
        let (key, source) =
            runtime_location_source(sidecar, seed, agent_id, pos, |key| added.get(key).copied());
        if key == location_id {
            return Some(match source {
                Some(Cow::Borrowed(location)) => Cow::Borrowed(&location.resources),
                Some(Cow::Owned(location)) => Cow::Owned(location.resources),
                None => Cow::Owned(Default::default()),
            });
        }
        if seeded(&key).is_none() {
            added.entry(key).or_insert(pos);
        }
    }
    None
}

pub(super) fn runtime_agent_activity_to_simulator_projection(
    activity: &crate::runtime::AgentActivityV1,
) -> AgentActivityProjectionV1 {
    AgentActivityProjectionV1 {
        status: match activity.status {
            AgentActivityStatus::Idle => "idle",
            AgentActivityStatus::Executing => "executing",
            AgentActivityStatus::Blocked => "blocked",
            AgentActivityStatus::Waiting => "waiting",
            AgentActivityStatus::Unavailable => "unavailable",
        }
        .to_string(),
        operation: activity.operation_kind.clone(),
        target: activity.target_id.clone(),
        reason: activity
            .reason_summary
            .clone()
            .or_else(|| activity.reason_code.clone()),
        updated_at: activity.updated_at,
    }
}

fn seed_location_for_runtime_agent(
    sidecar: &RuntimeLlmSidecar,
    agent_id: &str,
    pos: GeoPos,
) -> Option<Location> {
    if let Some(location) = sidecar.seed_location_for_pos(pos) {
        return Some(location);
    }
    if agent_id != FORMAL_RELEASE_DEFAULT_BOOTSTRAP_AGENT_ID {
        return None;
    }
    formal_release_default_seed_location_for_pos(pos)
}

pub(super) fn collect_agent_execution_debug_contexts<'a>(
    agent_ids: impl IntoIterator<Item = &'a str>,
    sidecar: &RuntimeLlmSidecar,
) -> BTreeMap<String, AgentExecutionDebugContext> {
    if !matches!(sidecar.decision_mode, ViewerLiveDecisionMode::Llm) {
        return BTreeMap::new();
    }

    let Ok(Some(settings)) = runtime_provider_settings_from_env() else {
        return BTreeMap::new();
    };

    agent_ids
        .into_iter()
        .map(|agent_id| {
            let provider_check_snapshot = sidecar.provider_check_snapshot().cloned();
            (
                agent_id.to_owned(),
                AgentExecutionDebugContext {
                    provider_mode: Some("provider_loopback_http".to_string()),
                    compatibility_status: Some("ready".to_string()),
                    provider_check_source: provider_check_snapshot
                        .as_ref()
                        .map(|snapshot| snapshot.source.clone()),
                    provider_check_status: provider_check_snapshot
                        .as_ref()
                        .map(|snapshot| snapshot.status.clone()),
                    execution_mode: Some(settings.execution_mode.as_str().to_string()),
                    observation_schema_version: Some(
                        DEFAULT_PROVIDER_OBSERVATION_SCHEMA_VERSION.to_string(),
                    ),
                    action_schema_version: Some(DEFAULT_PROVIDER_ACTION_SCHEMA_VERSION.to_string()),
                    environment_class: Some("runtime_live".to_string()),
                    capabilities: provider_phase1_required_capabilities()
                        .iter()
                        .map(|value| (*value).to_string())
                        .collect(),
                    supported_action_sets: provider_phase1_required_actions()
                        .iter()
                        .map(|value| (*value).to_string())
                        .collect(),
                    provider_reported_capabilities: provider_check_snapshot
                        .as_ref()
                        .map(|snapshot| snapshot.capabilities.clone())
                        .unwrap_or_default(),
                    provider_reported_supported_action_sets: provider_check_snapshot
                        .as_ref()
                        .map(|snapshot| snapshot.supported_action_sets.clone())
                        .unwrap_or_default(),
                    fallback_reason: None,
                    provider_check_fallback_reason: provider_check_snapshot
                        .as_ref()
                        .and_then(|snapshot| snapshot.fallback_reason.clone()),
                    provider_check_error: provider_check_snapshot
                        .as_ref()
                        .and_then(|snapshot| snapshot.error.clone()),
                    provider_config_ref: Some(format!(
                        "provider://loopback-http/runtime-live/{}",
                        agent_id
                    )),
                    agent_profile: Some(settings.agent_profile.clone()),
                },
            )
        })
        .collect()
}

pub(super) fn can_publish_runtime_event_payload(event: &RuntimeWorldEvent) -> bool {
    serde_json::to_value(event)
        .is_ok_and(|value| !super::snapshot_privacy::contains_private_canonical_input(&value))
}

pub(super) fn map_runtime_event(
    runtime_event: &RuntimeWorldEvent,
    config: &WorldConfig,
    seed_model: Option<&WorldModel>,
) -> WorldEvent {
    // Runtime-live compat keeps unmapped runtime events visible to the viewer
    // while preserving the canonical runtime payload for later inspection.
    let kind = match &runtime_event.body {
        RuntimeWorldEventBody::Domain(domain) => {
            map_runtime_domain_event(domain, config, seed_model)
                .unwrap_or_else(|| runtime_fallback_event_kind(runtime_event))
        }
        _ => runtime_fallback_event_kind(runtime_event),
    };

    WorldEvent {
        id: runtime_event.id,
        time: runtime_event.time,
        kind,
        runtime_event: can_publish_runtime_event_payload(runtime_event)
            .then(|| runtime_event.clone()),
    }
}

pub(super) fn map_runtime_domain_event(
    event: &RuntimeDomainEvent,
    config: &WorldConfig,
    seed_model: Option<&WorldModel>,
) -> Option<WorldEventKind> {
    match event {
        RuntimeDomainEvent::AgentRegistered { agent_id, pos, .. } => {
            Some(WorldEventKind::AgentRegistered {
                agent_id: agent_id.clone(),
                location_id: seed_location_id_for_agent_or_pos(seed_model, agent_id, *pos)
                    .unwrap_or_else(|| location_id_for_pos(*pos)),
                pos: *pos,
            })
        }
        RuntimeDomainEvent::AgentMoved { agent_id, from, to } => {
            let distance_cm = space_distance_cm(*from, *to);
            Some(WorldEventKind::AgentMoved {
                agent_id: agent_id.clone(),
                from: seed_location_id_for_pos(seed_model, *from)
                    .unwrap_or_else(|| location_id_for_pos(*from)),
                to: seed_location_id_for_pos(seed_model, *to)
                    .unwrap_or_else(|| location_id_for_pos(*to)),
                distance_cm,
                electricity_cost: config.movement_cost(distance_cm),
            })
        }
        RuntimeDomainEvent::ResourceTransferred {
            from_agent_id,
            to_agent_id,
            kind,
            amount,
        } => Some(WorldEventKind::ResourceTransferred {
            from: ResourceOwner::Agent {
                agent_id: from_agent_id.clone(),
            },
            to: ResourceOwner::Agent {
                agent_id: to_agent_id.clone(),
            },
            kind: *kind,
            amount: *amount,
        }),
        RuntimeDomainEvent::ActionRejected { reason, .. } => Some(WorldEventKind::ActionRejected {
            reason: runtime_reject_reason_to_simulator(reason),
        }),
        RuntimeDomainEvent::ActionAccepted {
            action_id,
            action_kind,
            actor_id,
            eta_ticks,
            notes,
        } => Some(runtime_structured_event(
            "runtime.action_accepted",
            format!(
                "action_id={action_id} action_kind={} actor_id={} eta_ticks={eta_ticks} player_feedback={}",
                fallback_non_empty(action_kind, "unknown_action"),
                fallback_non_empty(actor_id, "system"),
                action_accepted_player_feedback(notes),
            ),
        )),
        RuntimeDomainEvent::WarDeclared {
            war_id,
            objective,
            intensity,
            ..
        } => Some(runtime_structured_event(
            "runtime.gameplay.war_declared",
            format!(
                "war_id={} objective={} intensity={intensity}",
                fallback_non_empty(war_id, "unknown_war"),
                fallback_non_empty(objective, "unknown_objective"),
            ),
        )),
        RuntimeDomainEvent::WarConcluded {
            war_id,
            winner_alliance_id,
            summary,
            ..
        } => Some(runtime_structured_event(
            "runtime.gameplay.war_concluded",
            format!(
                "war_id={} winner={} summary={}",
                fallback_non_empty(war_id, "unknown_war"),
                fallback_non_empty(winner_alliance_id, "unknown_winner"),
                fallback_non_empty(summary, "none"),
            ),
        )),
        RuntimeDomainEvent::GovernanceProposalOpened {
            proposal_key,
            title,
            closes_at,
            ..
        } => Some(runtime_structured_event(
            "runtime.gameplay.governance_proposal_opened",
            format!(
                "proposal_key={} title={} closes_at={closes_at}",
                fallback_non_empty(proposal_key, "unknown_proposal"),
                fallback_non_empty(title, "untitled"),
            ),
        )),
        RuntimeDomainEvent::GovernanceVoteCast {
            proposal_key,
            option,
            weight,
            ..
        } => Some(runtime_structured_event(
            "runtime.gameplay.governance_vote_cast",
            format!(
                "proposal_key={} option={} weight={weight}",
                fallback_non_empty(proposal_key, "unknown_proposal"),
                fallback_non_empty(option, "unknown_option"),
            ),
        )),
        RuntimeDomainEvent::GovernanceProposalFinalized {
            proposal_key,
            winning_option,
            passed,
            ..
        } => Some(runtime_structured_event(
            "runtime.gameplay.governance_proposal_finalized",
            format!(
                "proposal_key={} winning_option={} passed={passed}",
                fallback_non_empty(proposal_key, "unknown_proposal"),
                winning_option.as_deref().unwrap_or("none"),
            ),
        )),
        RuntimeDomainEvent::CrisisSpawned {
            crisis_id,
            kind,
            severity,
            expires_at,
        } => Some(runtime_structured_event(
            "runtime.gameplay.crisis_spawned",
            format!(
                "crisis_id={} kind={} severity={severity} expires_at={expires_at}",
                fallback_non_empty(crisis_id, "unknown_crisis"),
                fallback_non_empty(kind, "unknown_kind"),
            ),
        )),
        RuntimeDomainEvent::CrisisResolved {
            crisis_id,
            strategy,
            success,
            impact,
            ..
        } => Some(runtime_structured_event(
            "runtime.gameplay.crisis_resolved",
            format!(
                "crisis_id={} strategy={} success={success} impact={impact}",
                fallback_non_empty(crisis_id, "unknown_crisis"),
                fallback_non_empty(strategy, "unknown_strategy"),
            ),
        )),
        RuntimeDomainEvent::CrisisTimedOut {
            crisis_id,
            penalty_impact,
        } => Some(runtime_structured_event(
            "runtime.gameplay.crisis_timed_out",
            format!(
                "crisis_id={} penalty_impact={penalty_impact}",
                fallback_non_empty(crisis_id, "unknown_crisis"),
            ),
        )),
        RuntimeDomainEvent::EconomicContractOpened {
            contract_id,
            counterparty_agent_id,
            settlement_amount,
            expires_at,
            ..
        } => Some(runtime_structured_event(
            "runtime.gameplay.economic_contract_opened",
            format!(
                "contract_id={} counterparty={} settlement_amount={settlement_amount} expires_at={expires_at}",
                fallback_non_empty(contract_id, "unknown_contract"),
                fallback_non_empty(counterparty_agent_id, "unknown_counterparty"),
            ),
        )),
        RuntimeDomainEvent::EconomicContractAccepted {
            contract_id,
            accepter_agent_id,
        } => Some(runtime_structured_event(
            "runtime.gameplay.economic_contract_accepted",
            format!(
                "contract_id={} accepter={}",
                fallback_non_empty(contract_id, "unknown_contract"),
                fallback_non_empty(accepter_agent_id, "unknown_accepter"),
            ),
        )),
        RuntimeDomainEvent::EconomicContractSettled {
            contract_id,
            success,
            transfer_amount,
            tax_amount,
            ..
        } => Some(runtime_structured_event(
            "runtime.gameplay.economic_contract_settled",
            format!(
                "contract_id={} success={success} transfer_amount={transfer_amount} tax_amount={tax_amount}",
                fallback_non_empty(contract_id, "unknown_contract"),
            ),
        )),
        RuntimeDomainEvent::EconomicContractExpired {
            contract_id,
            creator_agent_id,
            counterparty_agent_id,
            ..
        } => Some(runtime_structured_event(
            "runtime.gameplay.economic_contract_expired",
            format!(
                "contract_id={} creator={} counterparty={}",
                fallback_non_empty(contract_id, "unknown_contract"),
                fallback_non_empty(creator_agent_id, "unknown_creator"),
                fallback_non_empty(counterparty_agent_id, "unknown_counterparty"),
            ),
        )),
        RuntimeDomainEvent::MetaProgressGranted {
            target_agent_id,
            track,
            points,
            achievement_id,
            ..
        } => Some(runtime_structured_event(
            "runtime.gameplay.meta_progress_granted",
            format!(
                "target={} track={} points={points} achievement_id={}",
                fallback_non_empty(target_agent_id, "unknown_target"),
                fallback_non_empty(track, "unknown_track"),
                achievement_id.as_deref().unwrap_or("none"),
            ),
        )),
        RuntimeDomainEvent::FactoryBuilt {
            builder_agent_id,
            site_id,
            spec,
            ..
        } => Some(runtime_structured_event(
            "runtime.economy.factory_built",
            format!(
                "factory={} builder={} site={}",
                fallback_non_empty(&spec.factory_id, "unknown_factory"),
                fallback_non_empty(builder_agent_id, "unknown_builder"),
                fallback_non_empty(site_id, "unknown_site"),
            ),
        )),
        RuntimeDomainEvent::RecipeStarted {
            requester_agent_id,
            factory_id,
            recipe_id,
            accepted_batches,
            produce,
            ..
        } => Some(runtime_structured_event(
            "runtime.economy.recipe_started",
            format!(
                "factory={} recipe={} requester={} batches={accepted_batches} outputs={}",
                fallback_non_empty(factory_id, "unknown_factory"),
                fallback_non_empty(recipe_id, "unknown_recipe"),
                fallback_non_empty(requester_agent_id, "unknown_requester"),
                material_stack_summary(produce),
            ),
        )),
        RuntimeDomainEvent::RecipeCompleted {
            requester_agent_id,
            factory_id,
            recipe_id,
            accepted_batches,
            produce,
            ..
        } => Some(runtime_structured_event(
            "runtime.economy.recipe_completed",
            format!(
                "factory={} recipe={} requester={} batches={accepted_batches} outputs={}",
                fallback_non_empty(factory_id, "unknown_factory"),
                fallback_non_empty(recipe_id, "unknown_recipe"),
                fallback_non_empty(requester_agent_id, "unknown_requester"),
                material_stack_summary(produce),
            ),
        )),
        RuntimeDomainEvent::FactoryProductionBlocked {
            requester_agent_id,
            factory_id,
            recipe_id,
            blocker_kind,
            blocker_detail,
            ..
        } => Some(runtime_structured_event(
            "runtime.economy.factory_production_blocked",
            format!(
                "factory={} recipe={} requester={} reason={} detail={}",
                fallback_non_empty(factory_id, "unknown_factory"),
                fallback_non_empty(recipe_id, "unknown_recipe"),
                fallback_non_empty(requester_agent_id, "unknown_requester"),
                fallback_non_empty(blocker_kind, "unknown_reason"),
                fallback_non_empty(blocker_detail, "none"),
            ),
        )),
        RuntimeDomainEvent::FactoryProductionResumed {
            requester_agent_id,
            factory_id,
            recipe_id,
            previous_blocker_kind,
            previous_blocker_detail,
            ..
        } => Some(runtime_structured_event(
            "runtime.economy.factory_production_resumed",
            format!(
                "factory={} recipe={} requester={} previous_reason={} previous_detail={}",
                fallback_non_empty(factory_id, "unknown_factory"),
                fallback_non_empty(recipe_id, "unknown_recipe"),
                fallback_non_empty(requester_agent_id, "unknown_requester"),
                previous_blocker_kind.as_deref().unwrap_or("none"),
                previous_blocker_detail.as_deref().unwrap_or("none"),
            ),
        )),
        _ => None,
    }
}

// tier_full(slow): Full live viewer runtime mapping & event projection suite (>= 300 LOC)
#[cfg(all(test, feature = "test_tier_full"))]
#[path = "mapping_tests.rs"]
mod tests;
