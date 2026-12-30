//! Negotiated frames and their recovery cursors come from the same signed
//! publication. The compatibility archive has its own preparation path.
use super::*;
use crate::runtime::{MaterialLedgerId, WorldState};
use crate::simulator::PlayerGameplaySnapshot;
use crate::world_service::verified_view::VerifiedWorldView;
use oasis7_agent_api::world_action::{MountedCapabilityStatus, is_industrial_byproduct_kind};
use oasis7_world_gameplay_projection::peacetime_monument_projection::validate_peacetime_surface_wire_value_v1 as ok_w3;
use oasis7_world_service::projection::{
    phase4_wave2_surface as w2_surf, phase4_wave3_surface as w3_surf,
};
use oasis7_world_state::ResolvedAgentOwnerV1;
use serde_json::{Value, json};

pub(super) const CAPABILITY: &str = "player_snapshot_v1";

pub(super) struct PreparedPlayerSnapshot<'a> {
    pub view: &'a VerifiedWorldView,
    pub owner_rs: Option<(String, Value)>,
    pub gameplay: PlayerGameplaySnapshot,
    pub owner: Option<(String, String)>,
}

impl ViewerRuntimeLiveServer {
    pub(super) fn player_snapshot_selected(&self, session: &RuntimeLiveSession) -> bool {
        self.config.uses_world_service()
            && session
                .negotiated_protocol
                .capabilities
                .iter()
                .any(|cap| cap == CAPABILITY)
    }

    pub(super) fn prepare_session_snapshot(
        &self,
        audience: super::control_blocking::SnapshotAudience<'_>,
    ) -> Option<PreparedPlayerSnapshot<'_>> {
        let view = self.published_verified_service_view()?;
        let state = &view.projection().state;
        if state.time != view.logical_tick() {
            return None;
        }
        let owner_rs = audience.owner_view.and_then(|ov| {
            let same = ov.version().commit == view.version().commit
                && ov.logical_tick() == view.logical_tick();
            let ch = same.then_some(ov.projection().canonical_agent_chat.as_ref())??;
            let scope_ok =
                ov.version().visibility_scope.strip_prefix("agent:") == Some(ch.agent_id.as_str());
            let key_ok = self
                .session_policy
                .validate_known_session_key(&ch.player_id, &ch.public_key)
                .is_ok();
            (scope_ok && audience.player == Some(ch.player_id.as_str()) && key_ok).then_some((
                ch.agent_id.clone(),
                ov.projection().world_rule_status.clone()?,
            ))
        });
        let presentation = self.project_player_gameplay(state, Some(view), audience);
        // An asserted player id is not proof of a private audience. Do not
        // acknowledge its cursor after reconnect before ownership is restored.
        if let Some(agent) = view.version().visibility_scope.strip_prefix("agent:")
            && presentation
                .owner
                .as_ref()
                .is_none_or(|(_, id)| id != agent)
        {
            return None;
        }
        Some(PreparedPlayerSnapshot {
            view,
            owner_rs,
            gameplay: presentation.gameplay,
            owner: presentation.owner,
        })
    }

    pub(super) fn send_session_snapshot(
        &mut self,
        session: &mut RuntimeLiveSession,
        writer: &mut dyn Write,
        generation: Option<String>,
    ) -> Result<(), ViewerRuntimeLiveServerError> {
        if self.player_snapshot_selected(session) {
            let audience = self.snapshot_audience(session);
            let Some(prepared) = self.prepare_session_snapshot(audience) else {
                session.last_world_service_snapshot = None;
                let error = ViewerResponse::AuthoritativeRecoveryError {
                    error: super::recovery_receipt::recovery_error(
                        "source_unavailable",
                        "player snapshot requires a current verified projection",
                        None,
                        None,
                        None,
                    ),
                };
                if let Some(request_generation) = generation {
                    let mut response = serde_json::to_value(error)
                        .map_err(|err| ViewerRuntimeLiveServerError::Serde(err.to_string()))?;
                    response["request_generation"] = Value::String(request_generation);
                    return write_frame(writer, &response);
                }
                return send_response(writer, &error);
            };
            return self.write_player_snapshot(writer, prepared, generation);
        }
        let snapshot = self.compat_snapshot_for_session(session);
        let response = match generation {
            Some(request_generation) => ViewerResponse::ScopeSnapshot {
                request_generation,
                snapshot,
            },
            None => ViewerResponse::Snapshot { snapshot },
        };
        self.write_compat_snapshot_response(session, writer, &response)
    }

    pub(super) fn write_compat_snapshot_response(
        &self,
        session: &RuntimeLiveSession,
        writer: &mut dyn Write,
        response: &ViewerResponse,
    ) -> Result<(), ViewerRuntimeLiveServerError> {
        if !self.config.uses_world_service() {
            let ag = (!self.chain_link_enabled())
                .then_some(session.current_player_id.as_deref())
                .flatten()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .and_then(|p| self.llm_sidecar.bound_agent_for_player(p));
            let pg = match response {
                ViewerResponse::ScopeSnapshot { snapshot, .. }
                | ViewerResponse::Snapshot { snapshot } => snapshot.player_gameplay.as_ref(),
                _ => None,
            };
            let fw = pg.and_then(|g| g.flywheel.as_deref());
            let own = ag.and_then(|a| {
                self.world
                    .local_world()
                    .and_then(|world| world.current_agent_owner(a))
                    .map(|o| o.player_id)
            });
            let pols = fw
                .map(|f| f.standing_policies.clone())
                .or_else(|| {
                    ag.and_then(|a| {
                        self.world
                            .local_world()
                            .and_then(|world| world.agent_standing_policies(a).ok())
                    })
                })
                .unwrap_or_default();
            let q = crate::phase4_wave2_tactical_host::HostTacticalDigestQuery {
                world_id: &self.config.world_id,
                subject_agent_id: ag,
                authoritative_owner_id: Some(own.as_deref()),
                is_authorized_owner_or_executor: ag.is_some(),
                since_tick: 0,
                idle_cost_per_tick: self.snapshot_config.power.idle_cost_per_tick,
                standing_policies: &pols,
                dilemma_inbox: fw.map(|f| &f.dilemma_inbox),
            };
            let st = self.world.state();
            let w2 = pg.and_then(|_| w2_surf::project_w2_card(st, ag, ag.is_some()));
            let w3 = pg.and_then(|_| w3_surf::project_w3_card(st, ag).filter(|v| ok_w3(v).is_ok()));
            let td = pg.and_then(|_| oasis7_world_state::phase4_wave2_tactical_digest::project_tactical_digest_from_world_state_v1(st, &q).and_then(|d| serde_json::to_value(d).ok()));
            if w2.is_some() || w3.is_some() || td.is_some() {
                let mut val = serde_json::to_value(response)
                    .map_err(|e| ViewerRuntimeLiveServerError::Serde(e.to_string()))?;
                if let Some(v) = w2 {
                    val["snapshot"]["player_gameplay"]["phase4_wave2_surface"] = v;
                }
                if let Some(v) = w3 {
                    val["snapshot"]["player_gameplay"]["phase4_wave3_surface"] = v;
                }
                if let Some(v) = td {
                    val["snapshot"]["player_gameplay"]["tactical_digest"] = v;
                }
                return write_frame(writer, &val);
            }
        }
        send_response(writer, response)
    }

    pub(super) fn write_player_snapshot(
        &self,
        writer: &mut dyn Write,
        prepared: PreparedPlayerSnapshot<'_>,
        generation: Option<String>,
    ) -> Result<(), ViewerRuntimeLiveServerError> {
        let owner = prepared.owner.as_ref().and_then(|(player, agent)| {
            let key = self.session_policy.active_session_public_key(player)?;
            self.session_policy
                .validate_known_session_key(player, key)
                .ok()?;
            (self
                .published_canonical_session_agent(player, key)
                .as_deref()
                == Some(agent.as_str()))
            .then_some((player.as_str(), agent.as_str(), key))
        });
        let rs = owner
            .and_then(|(_, a, _)| {
                prepared
                    .owner_rs
                    .as_ref()
                    .filter(|(s, _)| s == a)
                    .map(|(_, r)| r)
            })
            .or_else(|| prepared.view.projection().world_rule_status.as_ref());
        let snapshot = self.player_frame_with_rule_status(
            &prepared.view.projection().state,
            rs,
            &prepared.gameplay,
            owner,
        );
        type Frame = oasis7_proto::viewer::ViewerResponse<Value, (), (), (), u64>;
        let response = match generation {
            Some(request_generation) => Frame::ScopeSnapshot {
                request_generation,
                snapshot,
            },
            None => Frame::Snapshot { snapshot },
        };
        write_frame(writer, &response)
    }

    #[cfg(all(test, feature = "test_tier_full"))]
    fn player_frame(
        &self,
        state: &WorldState,
        gameplay: &PlayerGameplaySnapshot,
        owner: Option<(&str, &str, &str)>,
    ) -> Value {
        self.player_frame_with_rule_status(state, None, gameplay, owner)
    }

    fn player_frame_with_rule_status(
        &self,
        state: &WorldState,
        world_rule_status: Option<&Value>,
        gameplay: &PlayerGameplaySnapshot,
        owner: Option<(&str, &str, &str)>,
    ) -> Value {
        let seed = self.seed_model.as_deref();
        let records = super::request_dispatch::published_spatial_records::project(
            state,
            &self.llm_sidecar,
            seed,
        );
        let mut bindings = BTreeMap::new();
        let mut keys = BTreeMap::new();
        let mut profiles = BTreeMap::new();
        if let Some((player, primary, key)) = owner {
            bindings.insert(primary, player);
            keys.insert(primary, key);
            for id in records.agents.keys().copied() {
                if id != primary
                    && state.is_manufactured_agent(id)
                    && let Some(derived) = state.resolved_agent_owner(id)
                    && same_owner(&derived, player, primary, key)
                {
                    bindings.insert(id, player);
                    keys.insert(id, key);
                }
                if bindings.contains_key(id)
                    && let Some(profile) = self.llm_sidecar.prompt_profiles.get(id)
                {
                    let mut profile = profile.clone();
                    profile.short_term_goal_override = None;
                    profiles.insert(id, profile);
                }
            }
        }
        let debug: BTreeMap<_, _> = super::mapping::collect_agent_execution_debug_contexts(
            bindings.keys().copied(),
            &self.llm_sidecar,
        )
        .into_iter()
        .map(|(id, context)| (id, owner_diagnostics(&context)))
        .collect();
        let agents: BTreeMap<_,_> = records.agents.iter().map(|(&id, agent)| (id, json!({
            "id":id,"pos":agent.pos,"location_id":agent.location_id,"activity":agent.activity,
            "resources":agent.resources,"power":agent.power,
        }))).collect();
        let locations: BTreeMap<_,_> = records.locations.iter().map(|(id, location)| (id, json!({
            "id":location.id,"name":location.name,"pos":location.pos,"profile":location.profile,"resources":location.resources,
        }))).collect();
        let factories: BTreeMap<_, _> = records
            .factories
            .iter()
            .map(|(&id, factory)| {
                (
                    id,
                    json!({
                        "id":id, "location_id":factory.location_id, "kind":factory.kind,
                    }),
                )
            })
            .collect();
        let social_edges: BTreeMap<_,_> = seed.into_iter().flat_map(|seed| &seed.social_edges).map(|(id, edge)| (id, json!({
            "edge_id":edge.edge_id,"lifecycle":edge.lifecycle,"expires_at_tick":edge.expires_at_tick,
            "relation_kind":edge.relation_kind,"schema_id":edge.schema_id,"weight_bps":edge.weight_bps,
            "from":edge.from,"to":edge.to,
        }))).collect();
        // Only quote invalidation reads this subtree. Exclude all pending
        // actions, effect payloads, identity maps, receipts and raw intents.
        let products: BTreeMap<_,_> = state.product_profiles.iter().map(|(id, p)| (id, json!({
            "product_id":p.product_id,"role_tag":p.role_tag,"tradable":p.tradable,"unlock_stage":p.unlock_stage,
        }))).collect();
        let mut frame = json!({
            "version": SNAPSHOT_VERSION,
            "chunk_generation_schema_version": CHUNK_GENERATION_SCHEMA_VERSION,
            "time": state.time,
            "config": {"space": self.snapshot_config.space, "economy":self.snapshot_config.economy, "power":self.snapshot_config.power},
            "model": {
                "agents":agents,"locations":locations,"factories":factories,
                "agent_player_bindings":bindings,"agent_player_public_key_bindings":keys,
                "agent_execution_debug_contexts":debug,
                "agent_prompt_profiles":profiles,"module_visual_entities":state.module_visual_entities,
                "social_edges":social_edges,
            },
            "runtime_snapshot":{"state":{"product_profiles":products,"industry_progress":{"stage":state.industry_progress.stage}}},
            "player_gameplay":gameplay,
        });
        if let Some(card) = backpressure_card(state, owner.map_or("", |(_, primary, _)| primary)) {
            frame["player_gameplay"]["factory_capability_backpressure"] = card;
        }
        if let Some(w1) =
            super::phase4_wave1_host::project_phase4_wave1_card(state, owner.map(|(p, _, _)| p))
        {
            frame["player_gameplay"]["phase4_wave1_surface"] = w1;
        }
        let ag = owner.map(|(_, a, _)| a);
        if let Some(w2) = w2_surf::resolve_w2_card(state, world_rule_status, ag, ag.is_some()) {
            frame["player_gameplay"]["phase4_wave2_surface"] = w2;
        }
        if let Some(w3) =
            w3_surf::resolve_w3_card(state, world_rule_status, ag).filter(|v| ok_w3(v).is_ok())
        {
            frame["player_gameplay"]["phase4_wave3_surface"] = w3;
        }
        let td_q = crate::phase4_wave2_tactical_host::HostTacticalDigestQuery {
            world_id: &self.config.world_id,
            subject_agent_id: owner.map(|(_, primary, _)| primary),
            authoritative_owner_id: owner.map(|(p, _, _)| Some(p)),
            is_authorized_owner_or_executor: owner.is_some(),
            since_tick: 0,
            idle_cost_per_tick: self.snapshot_config.power.idle_cost_per_tick,
            standing_policies: gameplay
                .flywheel
                .as_ref()
                .map_or(&[], |f| f.standing_policies.as_slice()),
            dilemma_inbox: gameplay.flywheel.as_ref().map(|f| &f.dilemma_inbox),
        };
        if let Some(td) =
            crate::phase4_wave2_tactical_host::resolve_tactical_digest_from_state_or_rule_status(
                state,
                world_rule_status,
                &td_q,
            )
            && let Ok(td_val) = serde_json::to_value(td)
        {
            frame["player_gameplay"]["tactical_digest"] = td_val;
        }
        frame
    }
}

fn write_frame(
    writer: &mut dyn Write,
    response: &impl serde::Serialize,
) -> Result<(), ViewerRuntimeLiveServerError> {
    serde_json::to_writer(&mut *writer, response)
        .map_err(|err| ViewerRuntimeLiveServerError::Serde(err.to_string()))?;
    writer.write_all(b"\n")?;
    writer.flush()?;
    Ok(())
}

fn same_owner(derived: &ResolvedAgentOwnerV1, player: &str, primary: &str, key: &str) -> bool {
    derived.player_id == player
        && derived.primary_agent_id == primary
        && derived.public_key.as_deref() == Some(key)
}

// Show the expected contract and the actual probe separately. Keep provider
// configuration, raw error messages and free-form fallback details local.
fn owner_diagnostics(c: &oasis7_simulator::AgentExecutionDebugContext) -> Value {
    json!({
        "provider_mode":c.provider_mode, "execution_mode":c.execution_mode,
        "environment_class":c.environment_class, "observation_schema_version":c.observation_schema_version,
        "action_schema_version":c.action_schema_version, "capabilities":c.capabilities,
        "supported_action_sets":c.supported_action_sets,
        "provider_check_status":c.provider_check_status, "provider_check_source":c.provider_check_source,
        "provider_reported_capabilities":c.provider_reported_capabilities,
        "provider_reported_supported_action_sets":c.provider_reported_supported_action_sets,
    })
}

// Match the browser's held > configured > settled byproduct priority. Project
// only the selected card, never its source ledgers, pending jobs or quotes.
fn backpressure_card(state: &WorldState, operator: &str) -> Option<Value> {
    if state.factories.is_empty() {
        return None;
    }
    let registry = state.capability_backpressure_registry().ok()?;
    let held: BTreeSet<_> = registry
        .buffer_held_outputs
        .values()
        .map(|h| h.factory_id.as_str())
        .collect();
    let factory = state.factories.values().min_by_key(|factory| {
        let id = factory.factory_id.as_str();
        let ledger = state
            .material_ledgers
            .get(&factory.output_ledger)
            .filter(|m| !m.is_empty())
            .or_else(|| {
                (factory.output_ledger == MaterialLedgerId::World).then_some(&state.materials)
            });
        if held.contains(id) {
            0
        } else if registry.output_container_specs.contains_key(id) {
            1
        } else if ledger.is_some_and(|m| {
            m.iter()
                .any(|(k, n)| *n > 0 && is_industrial_byproduct_kind(k))
        }) {
            2
        } else if id == "factory.assembler.mk1" {
            3
        } else if id == "factory.smelter.mk1" {
            4
        } else {
            5
        }
    })?;
    let view = state.project_factory_capability_backpressure_view(operator, &factory.factory_id)?;
    if view.output_container_spec.is_none()
        && view.mounted_slots.is_empty()
        && view.buffer_held.is_empty()
        && view.clearance_comparisons.is_empty()
    {
        return None;
    }
    let slots: Vec<_> = view.mounted_slots.iter().map(|s|{
        let status = match s.status { MountedCapabilityStatus::Active => "active", MountedCapabilityStatus::Retired{..}=>"retired" };
        json!({"kind":s.kind, "remaining_service_units":s.remaining_service_units, "status":{"state":status}})
    }).collect();
    let occupancy: Vec<_> = view
        .occupancy
        .iter()
        .map(|o| {
            json!({
                "kind":o.kind,"committed_total":o.committed_total, "saturated":o.saturated,
                "capacity_limit":(o.capacity_limit != u64::MAX).then_some(o.capacity_limit),
            })
        })
        .collect();
    let comparisons: Vec<_> = view.clearance_comparisons.iter().map(|c|{
        let backfill = c.slag_subgrade_backfill_quote.as_ref().filter(|q| c.available_amount >= q.slag_required)
            .map(|q|json!({"slag_required":q.slag_required,"structural_frame_offset":q.structural_frame_offset}));
        json!({
            "byproduct_kind":c.byproduct_kind,"available_amount":c.available_amount,
            "clear_to_sink_quote":{"electricity_cost":c.clear_to_sink_quote.electricity_cost},
            "slag_subgrade_backfill_quote":backfill,
        })
    }).collect();
    Some(json!({
        "factory_id":view.factory_id,"site_id":view.site_id,"base_recipe_slots":view.base_recipe_slots,
        "effective_concurrent_job_slots":view.effective_concurrent_job_slots,"mounted_slots":slots,
        "distinct_slots_used":view.distinct_slots_used,"occupancy":occupancy,
        "is_backpressured":view.is_backpressured,"clearance_comparisons":comparisons,
    }))
}

#[cfg(test)]
mod wave3_initial_snapshot_tests {
    use super::*;
    use oasis7_world_state::peacetime_coordination_and_season::{
        M4_PHASE4_PEACETIME_COORDINATION_STATE_KEY as KEY_P3,
        PeacetimeCoordinationAndSeasonLedgerV1 as P3Led,
    };

    #[test]
    fn initial_local_request_snapshot_includes_phase4_wave3_surface() {
        let mut srv = ViewerRuntimeLiveServer::new(ViewerRuntimeLiveServerConfig::new(
            WorldScenario::Minimal,
        ))
        .unwrap();
        let mut led = P3Led::new_active();
        led.open_peacetime_chapter_window_v1("s-init", "harmony", 0, 50)
            .unwrap();
        let mut st = srv.world.state().clone();
        st.module_states
            .insert(KEY_P3.into(), serde_json::to_vec(&led).unwrap());
        srv.world
            .replace_test_world(crate::world::new_with_state(st));
        let (mut sess, mut wire) = (RuntimeLiveSession::new(), Vec::new());
        srv.handle_request(ViewerRequest::RequestSnapshot, &mut sess, &mut wire)
            .unwrap();
        let first: Value =
            serde_json::from_str(std::str::from_utf8(&wire).unwrap().lines().next().unwrap())
                .unwrap();
        assert_eq!(
            first["snapshot"]["player_gameplay"]["phase4_wave3_surface"]["active_season_id"],
            "s-init"
        );
    }
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "player_snapshot_tests.rs"]
mod tests;
