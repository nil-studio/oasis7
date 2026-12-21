use super::control_plane::{
    ensure_agent_player_access_runtime, map_auth_verify_error_code, normalize_optional_public_key,
};
use super::session_policy::map_session_policy_error_code;
use super::*;
use crate::viewer::auth::verify_power_sale_quote_auth_proof;
use crate::viewer::protocol::{
    GameplayActionError, PowerSaleQuotePreflight, PowerSaleQuoteRequest,
};
use oasis7_simulator::{Agent, Location, PowerQuoteView, ResourceOwner};
use std::borrow::Cow;

/// Only project the requested participants. Harvest also needs the complete
/// radiation field in location-key order, including runtime-only locations.
pub(super) struct RuntimePowerFacts<'a> {
    config: WorldConfig,
    agents: BTreeMap<String, Agent>,
    locations: BTreeMap<String, Cow<'a, Location>>,
}

impl<'a> RuntimePowerFacts<'a> {
    pub(super) fn new(
        state: &crate::runtime::WorldState,
        sidecar: &RuntimeLlmSidecar,
        seed: Option<&'a WorldModel>,
        config: &WorldConfig,
        actor: &str,
        counterparty: Option<&str>,
    ) -> Self {
        let mut agents = BTreeMap::new();
        let power = super::power_projection::runtime_storage_power_statuses(state);
        // A dangling seed location may resolve to a location inserted by an
        // earlier runtime agent. Preserve that first-writer order when needed.
        let needs_locations = counterparty.is_none()
            || seed.is_some_and(|model| {
                [Some(actor), counterparty].into_iter().flatten().any(|id| {
                    model
                        .agents
                        .get(id)
                        .is_some_and(|agent| !model.locations.contains_key(&agent.location_id))
                })
            });
        let mut locations: BTreeMap<String, Cow<'a, Location>> = BTreeMap::new();
        if let Some(seed) = seed.filter(|_| needs_locations) {
            locations.extend(
                seed.locations
                    .iter()
                    .map(|(id, location)| (id.clone(), Cow::Borrowed(location))),
            );
        }

        let mut visit = |id: &str, cell: &crate::runtime::AgentCell| {
            let pos = cell.state.pos;
            let known = seed
                .and_then(|model| {
                    let key = &model.agents.get(id)?.location_id;
                    model
                        .locations
                        .get(key)
                        .map(Cow::Borrowed)
                        .or_else(|| locations.get(key).cloned())
                })
                .filter(|location| location.pos == pos);
            let location = known.or_else(|| {
                super::mapping::seed_location_for_runtime_agent(sidecar, id, pos).map(Cow::Owned)
            });
            let location_id = location
                .as_ref()
                .map(|location| location.id.clone())
                .unwrap_or_else(|| location_id_for_pos(pos));
            if needs_locations {
                locations.entry(location_id.clone()).or_insert_with(|| {
                    location.unwrap_or_else(|| {
                        Cow::Owned(Location::new(
                            location_id.clone(),
                            format!("runtime-{location_id}"),
                            pos,
                        ))
                    })
                });
            }
            if id == actor || Some(id) == counterparty {
                let mut agent = Agent::new(id, location_id, pos);
                agent.resources = cell.state.resources.clone();
                if let Some(status) = power.get(id) {
                    agent.power = status.clone();
                }
                agents.insert(id.to_owned(), agent);
            }
        };
        if needs_locations {
            for (id, cell) in &state.agents {
                visit(id, cell);
            }
        } else {
            for id in [Some(actor), counterparty.filter(|id| *id != actor)]
                .into_iter()
                .flatten()
            {
                if let Some(cell) = state.agents.get(id) {
                    visit(id, cell);
                }
            }
        }
        Self {
            config: config.clone().sanitized(),
            agents,
            locations,
        }
    }

    pub(super) fn view(&self) -> PowerQuoteView<'_, Cow<'a, Location>> {
        PowerQuoteView {
            config: &self.config,
            agents: &self.agents,
            locations: &self.locations,
        }
    }
}

#[cfg(test)]
#[path = "power_quote_facts_tests.rs"]
mod facts_tests;

impl ViewerRuntimeLiveServer {
    /// Computes the kernel's `SellPower` preflight for the seller bound to the signed session.
    /// Only the trading pair is needed for the read-only preflight.
    pub(in crate::viewer::runtime_live) fn handle_power_sale_quote(
        &mut self,
        request: PowerSaleQuoteRequest,
    ) -> Result<PowerSaleQuotePreflight, GameplayActionError> {
        let auth = request.auth.as_ref().ok_or_else(|| GameplayActionError {
            code: "auth_proof_required".to_string(),
            message: "quote_power_sale requires auth proof".to_string(),
            action_id: Some("quote_power_sale".to_string()),
            target_agent_id: None,
        })?;
        let verified = verify_power_sale_quote_auth_proof(&request, auth).map_err(|message| {
            GameplayActionError {
                code: map_auth_verify_error_code(message.as_str()).to_string(),
                message,
                action_id: Some("quote_power_sale".to_string()),
                target_agent_id: None,
            }
        })?;
        self.session_policy
            .validate_known_session_key(verified.player_id.as_str(), verified.public_key.as_str())
            .map_err(|message| GameplayActionError {
                code: map_session_policy_error_code(message.as_str()).to_string(),
                message,
                action_id: Some("quote_power_sale".to_string()),
                target_agent_id: None,
            })?;
        let seller_agent_id = self
            .llm_sidecar
            .bound_agent_for_player(verified.player_id.as_str())
            .ok_or_else(|| GameplayActionError {
                code: "player_agent_binding_required".to_string(),
                message: "quote_power_sale requires a bound player Agent session".to_string(),
                action_id: Some("quote_power_sale".to_string()),
                target_agent_id: None,
            })?;
        let public_key = normalize_optional_public_key(request.public_key.as_deref());
        ensure_agent_player_access_runtime(
            &self.world,
            &self.llm_sidecar,
            seller_agent_id,
            verified.player_id.as_str(),
            public_key.as_deref(),
        )
        .map_err(|err| GameplayActionError {
            code: err.code,
            message: err.message,
            action_id: Some("quote_power_sale".to_string()),
            target_agent_id: err.agent_id,
        })?;
        let facts = RuntimePowerFacts::new(
            self.world.state(),
            &self.llm_sidecar,
            self.seed_model.as_ref(),
            &self.snapshot_config,
            seller_agent_id,
            Some(&request.buyer_agent_id),
        );
        let quote = facts
            .view()
            .quote_power_sale(
                &ResourceOwner::Agent {
                    agent_id: seller_agent_id.to_string(),
                },
                &ResourceOwner::Agent {
                    agent_id: request.buyer_agent_id.clone(),
                },
                request.amount,
                request.requested_price_per_pu,
            )
            .map_err(|reason| GameplayActionError {
                code: "power_sale_quote_rejected".to_string(),
                message: format!("quote_power_sale rejected: {reason:?}"),
                action_id: Some("quote_power_sale".to_string()),
                target_agent_id: Some(seller_agent_id.to_string()),
            })?;
        Ok(PowerSaleQuotePreflight {
            seller_agent_id: quote.agent_id,
            buyer_agent_id: request.buyer_agent_id,
            current_power_level: quote.current_power_level,
            power_state_before: quote.power_state_before,
            sale_amount: quote.sale_amount,
            price_per_pu: quote.price_per_pu,
            expected_revenue: quote.expected_revenue,
            power_state_after_sale: quote.power_state_after_sale,
            remaining_runway_ticks: quote.remaining_runway_ticks,
            next_action_affordability_after_sale: quote.next_action_affordability_after_sale,
            production_interrupt_risk: quote.production_interrupt_risk,
            recommended_sale_action: quote.recommended_sale_action,
            why_sale_is_safe_or_risky: quote.why_sale_is_safe_or_risky,
        })
    }

    pub(in crate::viewer::runtime_live) fn quote_power_sale(
        &mut self,
        request: PowerSaleQuoteRequest,
        writer: &mut dyn Write,
    ) -> Result<(), ViewerRuntimeLiveServerError> {
        send_response(
            writer,
            &self
                .handle_power_sale_quote(request)
                .map(|quote| ViewerResponse::PowerSaleQuotePreflight { quote })
                .unwrap_or_else(|error| ViewerResponse::GameplayActionError { error }),
        )
    }
}
