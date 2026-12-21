//! The negotiated browser frame is presentation data. Recovery separately
//! checks the authorized Runtime snapshot before issuing its cursor.
use super::*;
use crate::simulator::PlayerGameplaySnapshot;
use serde_json::{Value, json};

pub(super) const CAPABILITY: &str = "player_snapshot_v1";

pub(super) struct PreparedPlayerSnapshot {
    pub runtime: RuntimeSnapshot,
    pub gameplay: PlayerGameplaySnapshot,
    pub published: bool,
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

    pub(super) fn send_session_snapshot(
        &mut self,
        session: &mut RuntimeLiveSession,
        writer: &mut dyn Write,
        generation: Option<String>,
    ) -> Result<(), ViewerRuntimeLiveServerError> {
        if self.player_snapshot_selected(session) {
            let prepared = self.prepare_session_snapshot(session);
            if !prepared.published {
                session.last_world_service_snapshot = None;
                return send_response(
                    writer,
                    &ViewerResponse::AuthoritativeRecoveryError {
                        error: super::recovery_receipt::recovery_error(
                            "source_unavailable",
                            "player snapshot requires a current verified projection",
                            None,
                            None,
                            None,
                        ),
                    },
                );
            }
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
        send_response(writer, &response)
    }

    pub(super) fn write_player_snapshot(
        &self,
        writer: &mut dyn Write,
        prepared: PreparedPlayerSnapshot,
        generation: Option<String>,
    ) -> Result<(), ViewerRuntimeLiveServerError> {
        // RequestSnapshot reports a failed publication through its ordered
        // recovery response. Never fall back to the local mirror on the wire.
        if !prepared.published {
            return Ok(());
        }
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
        let snapshot = self.player_frame(&prepared, owner);
        type Frame = oasis7_proto::viewer::ViewerResponse<Value, (), (), (), u64>;
        let response = match generation {
            Some(request_generation) => Frame::ScopeSnapshot {
                request_generation,
                snapshot,
            },
            None => Frame::Snapshot { snapshot },
        };
        serde_json::to_writer(&mut *writer, &response)
            .map_err(|err| ViewerRuntimeLiveServerError::Serde(err.to_string()))?;
        writer.write_all(b"\n")?;
        writer.flush()?;
        Ok(())
    }

    fn player_frame(
        &self,
        prepared: &PreparedPlayerSnapshot,
        owner: Option<(&str, &str, &str)>,
    ) -> Value {
        let state = &prepared.runtime.state;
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
                    && derived.player_id == player
                {
                    bindings.insert(id, player);
                    if derived.public_key.as_deref() == Some(key) {
                        keys.insert(id, key);
                    }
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
        json!({
            "version": SNAPSHOT_VERSION,
            "chunk_generation_schema_version": CHUNK_GENERATION_SCHEMA_VERSION,
            "time": state.time,
            "config": {"space": self.snapshot_config.space, "economy":self.snapshot_config.economy, "power":self.snapshot_config.power},
            "model": {
                "agents":agents,"locations":locations,"factories":factories,
                "agent_player_bindings":bindings,"agent_player_public_key_bindings":keys,
                "agent_prompt_profiles":profiles,"module_visual_entities":state.module_visual_entities,
                "social_edges":social_edges,
            },
            "runtime_snapshot":{"state":{"product_profiles":products,"industry_progress":{"stage":state.industry_progress.stage}}},
            "player_gameplay":prepared.gameplay,
        })
    }
}

#[cfg(test)]
#[path = "player_snapshot_tests.rs"]
mod tests;
