//! Authorized observation material, never an execution snapshot.
use oasis7_runtime::{World, WorldState};
pub use oasis7_world_projection::{
    WorldServiceAgentContext, WorldServiceContinuationContext, WorldServiceProjection,
};
mod committed;
pub mod phase4_wave2_surface;
pub mod phase4_wave3_surface;
pub use committed::{from_committed_world, from_formal_committed_world};
mod feedback_history;
pub use feedback_history::{
    WorldServiceFeedbackHistory, WorldServiceFeedbackReplayRecord, feedback_history_from_world,
};

/// Called after scope authentication. Owner chat metadata has a stricter
/// audience than ordinary Agent cognition/delegation observation material.
pub fn from_authenticated_world(
    world: &World,
    authorized_agent: Option<&str>,
    caller_public_key: &str,
) -> Result<WorldServiceProjection, String> {
    let mut projection = from_world(world, authorized_agent)?;
    if let Some(agent) = authorized_agent {
        projection.native_delegation_authorizations = world
            .agent_delegation_authorizations(agent)
            .map_err(|_| "native delegation read unavailable")?;
        if oasis7_world_projection::original_formatter::owner_key_matches_data_v1(
            &super::agent_authority::owner_public_key(world, agent)?,
            caller_public_key,
        ) {
            projection.canonical_agent_chat = super::agent_chat::owner_view(world, agent)?;
        }
        if let Some(control) = super::game_task::current_control(world, agent)? {
            let fence = oasis7_agent_api::game::GameTaskFenceV1::from_control(&control);
            if super::game_task::validate_task_reader(world, &fence, caller_public_key).is_ok() {
                projection.game_task_control = Some(control);
            }
        }
    }
    let subject = match authorized_agent {
        Some(agent) => oasis7_world_state::gameplay_capability::GameplaySubject::Personal {
            owner_agent_id: agent.into(),
        },
        None => oasis7_world_state::gameplay_capability::GameplaySubject::Spectator,
    };
    let execution_actor = authorized_agent.filter(|agent| {
        super::agent_authority::owner_public_key(world, agent)
            .ok()
            .as_deref()
            == Some(caller_public_key)
    });
    let query =
        world.gameplay_capability_query(subject, "current_industrial_capability", execution_actor);
    let query = serde_json::to_value(query).map_err(|_| "gameplay query encoding unavailable")?;
    oasis7_world_projection::original_formatter::attach_gameplay_query_data_v1(
        &mut projection,
        query,
    );
    phase4_wave2_surface::attach_w2_rule_status(
        world.state(),
        authorized_agent,
        execution_actor.is_some(),
        &mut projection.world_rule_status,
    );
    phase4_wave3_surface::attach_w3_rule_status(
        world.state(),
        authorized_agent,
        &mut projection.world_rule_status,
    );
    #[cfg(not(target_arch = "wasm32"))]
    {
        let is_owner = execution_actor.is_some();
        let is_active_executor = authorized_agent.is_some_and(|agent| {
            projection
                .game_task_control
                .as_ref()
                .is_some_and(|control| {
                    control.agent_id == agent
                        && control.task_status == oasis7_agent_api::game::GameTaskStatusV1::Active
                        && control.executor_binding.as_ref().is_some_and(|b| {
                            b.executor_public_key == caller_public_key
                                && b.executor_epoch == control.executor_epoch
                        })
                })
        });
        let world_id = projection
            .runtime_binding
            .as_ref()
            .map(|b| b.world_id.as_str())
            .unwrap_or_else(|| world.chain_resource_manifest().world_id.as_str());
        let authorized = is_owner || is_active_executor;
        let live_owner =
            authorized_agent.and_then(|ag| world.current_agent_owner(ag).map(|o| o.player_id));
        let standing_policies = if authorized {
            authorized_agent
                .and_then(|ag| world.agent_standing_policies(ag).ok())
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let idle_cost_per_tick = oasis7_simulator::PowerConfig::default().idle_cost_per_tick;
        let td_query =
            oasis7_world_state::phase4_wave2_tactical_digest::WorldStateTacticalDigestQueryV1 {
                world_id,
                subject_agent_id: authorized_agent,
                authoritative_owner_id: Some(live_owner.as_deref()),
                is_authorized_owner_or_executor: authorized,
                since_tick: 0,
                idle_cost_per_tick,
                standing_policies: &standing_policies,
                dilemma_inbox: None,
            };
        if let Some(digest) =
            oasis7_world_state::phase4_wave2_tactical_digest::project_tactical_digest_from_world_state_v1(
                world.state(),
                &td_query,
            )
        {
            let encoded = serde_json::to_value(digest)
                .map_err(|_| "tactical digest encoding unavailable")?;
            let status = projection
                .world_rule_status
                .get_or_insert_with(|| serde_json::json!({}));
            status[oasis7_world_state::phase4_wave2_tactical_digest::WORLD_RULE_STATUS_TACTICAL_DIGEST_KEY_V1] = encoded;
        }
    }
    Ok(projection)
}

/// Called only after the service has authorized the requested audience.
/// An allowlist prevents newly added persistence fields leaking by default.
pub fn from_world(
    world: &World,
    authorized_agent: Option<&str>,
) -> Result<WorldServiceProjection, String> {
    let source = world.state();
    let mut state = WorldState {
        world_rules: source.world_rules.as_ref().map(|rules| {
            let mut visible = rules.for_current_reader(world.state(), authorized_agent);
            visible
                .agent_orders
                .retain(|_, order| world.can_read_agent_industrial_order(order, authorized_agent));
            visible
        }),
        time: source.time,
        agents: source.agents.clone(),
        resources: source.resources.clone(),
        materials: source.materials.clone(),
        material_ledgers: source.material_ledgers.clone(),
        material_profiles: source.material_profiles.clone(),
        logistics_routes: source.logistics_routes.clone(),
        factories: source.factories.clone(),
        recipe_profiles: source.recipe_profiles.clone(),
        factory_profiles: source.factory_profiles.clone(),
        product_profiles: source.product_profiles.clone(),
        latest_product_validation: source.latest_product_validation.clone(),
        pending_material_transits: source.pending_material_transits.clone(),
        pending_factory_builds: source.pending_factory_builds.clone(),
        factory_site_authorities: source.factory_site_authorities.clone(),
        agent_location_authorities: source.agent_location_authorities.clone(),
        industry_progress: source.industry_progress.clone(),
        alliances: source.alliances.clone(),
        gameplay_policy: source.gameplay_policy.clone(),
        agent_claims: source.agent_claims.clone(),
        agent_claim_acquisition_sequences: source
            .agent_claim_acquisition_sequences
            .iter()
            .filter(|(target, _)| source.agent_claims.contains_key(*target))
            .map(|(target, sequence)| (target.clone(), *sequence))
            .collect(),
        starter_oc_claims: source.starter_oc_claims.clone(),
        reputation_scores: source.reputation_scores.clone(),
        wars: source.wars.clone(),
        governance_votes: source.governance_votes.clone(),
        governance_proposals: source.governance_proposals.clone(),
        crises: source.crises.clone(),
        meta_progress: source.meta_progress.clone(),
        module_visual_entities: source.module_visual_entities.clone(),
        main_token_config: source.main_token_config.clone(),
        main_token_supply: source.main_token_supply.clone(),
        factory_construction_power_profiles: source.factory_construction_power_profiles.clone(),
        location_anchors: source.location_anchors.clone(),
        ..WorldState::default()
    };
    // Construction authority is scoped observation material. Preserve the
    // established public profiles/anchors, but never publish other Agents'
    // location assignments or a site's full private membership list.
    state.agent_location_authorities.retain(|id, authority| {
        authorized_agent == Some(id.as_str())
            && authorized_agent == Some(authority.agent_id.as_str())
    });
    state.factory_site_authorities.retain(|_, authority| {
        authorized_agent.is_some_and(|agent| {
            authority.owner_agent_id == agent
                || authority.authorized_agent_ids.iter().any(|id| id == agent)
        })
    });
    for authority in state.factory_site_authorities.values_mut() {
        authority
            .authorized_agent_ids
            .retain(|id| authorized_agent == Some(id.as_str()));
        if authorized_agent != Some(authority.owner_agent_id.as_str()) {
            authority.owner_agent_id.clear();
        }
    }
    state
        .pending_factory_builds
        .retain(|_, job| authorized_agent == Some(job.builder_agent_id.as_str()));
    for (id, agent) in &mut state.agents {
        agent.mailbox.clear();
        if authorized_agent != Some(id.as_str()) {
            agent.intent = None;
        }
    }
    let spatial_registry = source
        .spatial_beacon_registry()
        .map_err(|_| "spatial beacon registry unavailable")?;
    if let Some(projected_registry) =
        sanitize_spatial_beacon_registry_for_projection(&spatial_registry, authorized_agent)
    {
        state.store_spatial_beacon_registry(&projected_registry);
    }
    // Generic journals may contain private cognition/prompt artifacts.
    // Authorized committed changes are delivered by the changes route.
    let world_rule_status = world.world_rule_status(authorized_agent);
    let canonical_agent_owner = authorized_agent
        .map(|agent| super::agent_chat::owner_view(world, agent))
        .transpose()?
        .flatten()
        .as_ref()
        .map(Into::into);
    let feedback_history = authorized_agent
        .map(|agent| feedback_history_from_world(world, agent))
        .transpose()?;
    let runtime_binding = world.current_cognition_runtime_binding().ok();
    Ok(oasis7_world_projection::original_formatter::base_data_v1(
        state,
        world_rule_status,
        canonical_agent_owner,
        feedback_history,
        runtime_binding,
    ))
}

fn sanitize_spatial_beacon_registry_for_projection(
    registry: &oasis7_agent_api::spatial_beacon::SpatialBeaconRegistryV1,
    agent_scope: Option<&str>,
) -> Option<oasis7_agent_api::spatial_beacon::SpatialBeaconRegistryV1> {
    let beacons_by_id: std::collections::BTreeMap<_, _> = registry
        .beacons_by_id
        .iter()
        .filter(|(_, slot)| {
            let is_authoritative_micro_depot = registry
                .site_environments
                .get(slot.site_id.as_str())
                .is_some_and(|env| env.is_micro_depot);
            is_authoritative_micro_depot
                || agent_scope.is_some_and(|scope| scope == slot.maker_owner_id.as_str())
        })
        .map(|(beacon_id, slot)| {
            let mut projected = slot.clone();
            if agent_scope != Some(slot.maker_owner_id.as_str()) {
                projected.maker_material_ledger =
                    oasis7_world_state::types::MaterialLedgerId::World;
            }
            (beacon_id.clone(), projected)
        })
        .collect();
    if registry.site_environments.is_empty() && beacons_by_id.is_empty() {
        return None;
    }
    Some(oasis7_agent_api::spatial_beacon::SpatialBeaconRegistryV1 {
        site_environments: registry.site_environments.clone(),
        beacons_by_id,
        ..Default::default()
    })
}

#[cfg(test)]
pub(crate) fn legacy_projection_from_world(
    world: &World,
    authorized_agent: Option<&str>,
) -> Result<WorldServiceProjection, String> {
    let mut value = serde_json::to_value(world.state()).map_err(|e| e.to_string())?;
    let fields = [
        "world_rules",
        "time",
        "agents",
        "resources",
        "materials",
        "material_ledgers",
        "material_profiles",
        "logistics_routes",
        "factories",
        "recipe_profiles",
        "factory_profiles",
        "product_profiles",
        "latest_product_validation",
        "pending_material_transits",
        "pending_factory_builds",
        "factory_site_authorities",
        "agent_location_authorities",
        "industry_progress",
        "alliances",
        "gameplay_policy",
        "agent_claims",
        "agent_claim_acquisition_sequences",
        "starter_oc_claims",
        "reputation_scores",
        "wars",
        "governance_votes",
        "governance_proposals",
        "crises",
        "meta_progress",
        "module_visual_entities",
        "main_token_config",
        "main_token_supply",
        "factory_construction_power_profiles",
        "location_anchors",
    ];
    value
        .as_object_mut()
        .ok_or("invalid world state")?
        .retain(|key, _| fields.contains(&key.as_str()));
    let mut state: WorldState = serde_json::from_value(value).map_err(|e| e.to_string())?;
    state.world_rules = state.world_rules.map(|rules| {
        let mut visible = rules.for_current_reader(world.state(), authorized_agent);
        visible
            .agent_orders
            .retain(|_, order| world.can_read_agent_industrial_order(order, authorized_agent));
        visible
    });
    state
        .agent_claim_acquisition_sequences
        .retain(|target, _| state.agent_claims.contains_key(target));
    // Construction authority is scoped observation material. Preserve the
    // established public profiles/anchors, but never publish other Agents'
    // location assignments or a site's full private membership list.
    state.agent_location_authorities.retain(|id, authority| {
        authorized_agent == Some(id.as_str())
            && authorized_agent == Some(authority.agent_id.as_str())
    });
    state.factory_site_authorities.retain(|_, authority| {
        authorized_agent.is_some_and(|agent| {
            authority.owner_agent_id == agent
                || authority.authorized_agent_ids.iter().any(|id| id == agent)
        })
    });
    for authority in state.factory_site_authorities.values_mut() {
        authority
            .authorized_agent_ids
            .retain(|id| authorized_agent == Some(id.as_str()));
        if authorized_agent != Some(authority.owner_agent_id.as_str()) {
            authority.owner_agent_id.clear();
        }
    }
    state
        .pending_factory_builds
        .retain(|_, job| authorized_agent == Some(job.builder_agent_id.as_str()));
    for (id, agent) in &mut state.agents {
        agent.mailbox.clear();
        if authorized_agent != Some(id.as_str()) {
            agent.intent = None;
        }
    }
    let spatial_registry = world
        .state()
        .spatial_beacon_registry()
        .map_err(|_| "spatial beacon registry unavailable")?;
    if let Some(projected_registry) =
        sanitize_spatial_beacon_registry_for_projection(&spatial_registry, authorized_agent)
    {
        state.store_spatial_beacon_registry(&projected_registry);
    }
    // Generic journals may contain private cognition/prompt artifacts.
    // Authorized committed changes are delivered by the changes route.
    Ok(WorldServiceProjection::from(
        oasis7_world_projection::WorldServiceProjectionData {
            world_rule_status: world.world_rule_status(authorized_agent),
            canonical_agent_owner: authorized_agent
                .map(|agent| super::agent_chat::owner_view(world, agent))
                .transpose()?
                .flatten()
                .as_ref()
                .map(Into::into),
            canonical_agent_chat: None,
            game_task_control: None,
            native_delegation_authorizations: Vec::new(),
            feedback_history: authorized_agent
                .map(|agent| feedback_history_from_world(world, agent))
                .transpose()?,
            state,
            events: Vec::new(),
            formal_commit_header: None,
            runtime_binding: world.current_cognition_runtime_binding().ok(),
            agent_context: None,
            scheduler_wakes: Vec::new(),
            continuation_contexts: Default::default(),
            continuations: Vec::new(),
            cognition_leases: Vec::new(),
        },
    ))
}

#[cfg(test)]
#[path = "projection/native_delegation_tests.rs"]
mod native_delegation_tests;

#[cfg(test)]
#[path = "projection/factory_authority_tests.rs"]
mod factory_authority_tests;

#[cfg(test)]
mod read_contract_tests;

#[cfg(test)]
mod cognition_read_tests;
