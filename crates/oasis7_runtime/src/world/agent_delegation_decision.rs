//! Host delegation decision validation and native action electricity quoting.

use super::{
    AgentDelegationAuthorizationV1, AgentDelegationDecisionV1, World, action_scope, budget_key,
    denied,
};
use crate::cognition_recovery::cognition_digest_v1;
use crate::service_admission::participant_write::check_unversioned_agent;
use crate::{Action, DomainEvent, MaterialLedgerId, WorldError};
use oasis7_agent_api::spatial_beacon::{
    EscrowBeaconSide, EscrowBeaconSlot, EscrowSettlementCurrency, SiteBeaconCommandV1,
    decode_site_beacon_body_action,
};
use oasis7_world_state::state::{ColocatedHandoffDecision, evaluate_material_transfer_handoff};

impl World {
    /// Bind an exact host quote and context before the provider decision is
    /// committed. Quoted units are host accounting units, not invented prices.
    pub(crate) fn bind_agent_delegation_decision(
        &mut self,
        decision: AgentDelegationDecisionV1,
        action: &Action,
    ) -> Result<(), WorldError> {
        self.bind_agent_delegation_decision_with_mode(decision, action, false)
    }

    pub(super) fn bind_agent_delegation_decision_with_mode(
        &mut self,
        decision: AgentDelegationDecisionV1,
        action: &Action,
        preview_only: bool,
    ) -> Result<(), WorldError> {
        if decision.decision_request_id.trim().is_empty()
            || action.actor_id() != Some(decision.agent_id.as_str())
            || decision.action_digest
                != cognition_digest_v1("oasis7.cognition.action.v1", &serde_json::to_value(action)?)
        {
            return Err(denied("decision_identity_mismatch"));
        }
        if decision.grant_id.is_some()
            && decision
                .quote_id
                .as_deref()
                .is_none_or(|v| v.trim().is_empty())
        {
            return Err(denied("trusted_quote_required"));
        }
        if let Err(err) = self.validate_delegation_decision(&decision, action) {
            if !preview_only && check_unversioned_agent(self, &decision.agent_id).is_ok() {
                self.escalate_standing_policy_on_delegation_denial(&decision, action)?;
            }
            return Err(err);
        }
        self.admit_and_record_decision_in_ledger(decision, action, preview_only)
    }

    pub(super) fn validate_delegation_decision(
        &self,
        decision: &AgentDelegationDecisionV1,
        action: &Action,
    ) -> Result<Option<AgentDelegationAuthorizationV1>, WorldError> {
        check_unversioned_agent(self, &decision.agent_id).map_err(denied)?;
        if let Some(intent_id) = &decision.context.intent_id {
            let intent = self
                .state
                .agent_intent_ledger
                .get(intent_id)
                .ok_or_else(|| denied("intent_missing"))?;
            if intent.agent_id != decision.agent_id
                || !matches!(intent.status.as_str(), "accepted" | "blocked")
                || self
                    .state
                    .agents
                    .get(&decision.agent_id)
                    .and_then(|c| c.intent.as_ref())
                    .is_none_or(|v| &v.intent_id != intent_id)
            {
                return Err(denied("intent_replan_required"));
            }
        }
        // The acting Agent's signature, task fence and electricity budget do
        // not convey another material ledger's ownership. Reuse canonical
        // ownership on every decision validation, including no-grant legacy
        // cognition and the recheck immediately before releasing effects.
        if let Action::TransferMaterial { from_ledger, .. } = action {
            let authorized = match from_ledger {
                MaterialLedgerId::Agent(agent) => agent == &decision.agent_id,
                MaterialLedgerId::Site(site) => self
                    .state
                    .factory_site_authorities
                    .get(site)
                    .is_some_and(|authority| {
                        authority.site_id == *site
                            && authority.authority_revision > 0
                            && authority.owner_agent_id == decision.agent_id
                    }),
                MaterialLedgerId::Factory(factory) => {
                    self.state.factories.get(factory).is_some_and(|state| {
                        state.factory_id == *factory && state.builder_agent_id == decision.agent_id
                    })
                }
                MaterialLedgerId::World => false,
            };
            if !authorized {
                return Err(denied("asset_source_unsupported"));
            }
        }
        let site_beacon_command =
            if let Some((body_actor, parsed)) = decode_site_beacon_body_action(action) {
                if body_actor != decision.agent_id {
                    return Err(denied("action_unsupported"));
                }
                let command = parsed.map_err(|_| denied("action_unsupported"))?;
                if let SiteBeaconCommandV1::PostSiteBeacon {
                    maker_material_ledger: ledger,
                    ..
                }
                | SiteBeaconCommandV1::FulfillSiteBeacon {
                    taker_material_ledger: ledger,
                    ..
                } = &command
                {
                    let authorized = match ledger {
                        MaterialLedgerId::Agent(agent) => agent == &decision.agent_id,
                        MaterialLedgerId::Site(site) => self
                            .state
                            .factory_site_authorities
                            .get(site)
                            .is_some_and(|authority| {
                                authority.site_id == *site
                                    && authority.active
                                    && authority.authority_revision > 0
                                    && authority.owner_agent_id == decision.agent_id
                            }),
                        MaterialLedgerId::Factory(_) | MaterialLedgerId::World => false,
                    };
                    if !authorized {
                        return Err(denied("asset_source_unsupported"));
                    }
                }
                Some(command)
            } else {
                None
            };
        let Some(grant_id) = &decision.grant_id else {
            if self
                .delegation_ledger()?
                .grants
                .values()
                .any(|g| g.agent_id == decision.agent_id)
            {
                return Err(denied("grant_binding_required"));
            }
            if decision.context.override_actor.is_some() {
                return Err(denied("override_requires_grant"));
            }
            return Ok(None);
        };
        let ledger = self.delegation_ledger()?;
        let grant = ledger
            .grants
            .get(grant_id)
            .ok_or_else(|| denied("grant_missing"))?;
        self.validate_grant_source(grant)?;
        if grant.revoked {
            return Err(denied("grant_revoked"));
        }
        if grant.revision != decision.grant_revision.unwrap_or(0) {
            return Err(denied("grant_revision_stale"));
        }
        if self.state.time < grant.valid_from_tick
            || self.state.time > grant.valid_until_tick
            || self.state.time > decision.quote_valid_until_tick
        {
            return Err(denied("grant_or_quote_expired"));
        }
        let (kind, object) = action_scope(action).ok_or_else(|| denied("action_unsupported"))?;
        if grant.agent_id != decision.agent_id
            || grant.object_id != object
            || !grant.action_kinds.iter().any(|v| v == kind)
        {
            return Err(denied("grant_scope_mismatch"));
        }
        if let Action::TransferMaterial { from_ledger, .. } = action
            && from_ledger != &MaterialLedgerId::agent(&decision.agent_id)
            && !self.is_direct_site_collection(&decision.agent_id, action)
        {
            return Err(denied("asset_source_unsupported"));
        }
        if let Some(command) = &site_beacon_command {
            match command {
                SiteBeaconCommandV1::PostSiteBeacon {
                    settlement_currency,
                    ..
                } => {
                    if *settlement_currency != EscrowSettlementCurrency::Electricity {
                        return Err(denied("settlement_currency_unsupported"));
                    }
                }
                SiteBeaconCommandV1::FulfillSiteBeacon {
                    site_id, beacon_id, ..
                } => {
                    let currency = match self
                        .site_beacon_exact_replay_currency(&decision.agent_id, command)?
                    {
                        Some(currency) => currency,
                        None => {
                            self.active_site_beacon_slot(site_id, beacon_id)?
                                .settlement_currency
                        }
                    };
                    if currency != EscrowSettlementCurrency::Electricity {
                        return Err(denied("settlement_currency_unsupported"));
                    }
                }
                SiteBeaconCommandV1::CancelSiteBeacon { .. } => {}
            }
        }
        if let Some(intent_id) = &decision.context.intent_id
            && self
                .state
                .agent_intent_ledger
                .get(intent_id)
                .is_none_or(|intent| intent.actor_id != grant.owner_id)
        {
            return Err(denied("intent_authority_changed"));
        }
        if let Some(actor) = &decision.context.override_actor {
            if actor != &grant.owner_id {
                return Err(denied("override_owner_mismatch"));
            }
            self.validate_recorded_owner_override(&ledger, grant, &decision.context)?;
        }
        // Dissent is causal evidence, not a new permission gate. A current
        // scoped grant already authorizes the action; an explicit override,
        // when supplied, still requires its authenticated one-shot record.
        let spent = *ledger.spent.get(&budget_key(grant)?).unwrap_or(&0);
        let remaining = grant
            .limit_units
            .checked_sub(spent)
            .ok_or_else(|| denied("budget_corrupt"))?;
        if decision.quoted_units != self.native_delegation_quote(action)? {
            return Err(denied("quote_units_mismatch"));
        }
        if decision.quoted_units > remaining {
            return Err(denied("budget_exhausted"));
        }
        Ok(Some(AgentDelegationAuthorizationV1 {
            grant: grant.clone(),
            cost_units: decision.quoted_units,
            spent_units: spent,
            remaining_units: remaining,
        }))
    }

    // A transfer grant binds one source, destination and material. The sole
    // additional source allowed under a grant is the actor's own active site,
    // returning goods directly to its owner. A public/operator allowlist or
    // legacy zero-distance transit is insufficient. Run this on every check,
    // including commit, to catch changes since the original host quote.
    fn is_direct_site_collection(&self, actor: &str, action: &Action) -> bool {
        let Action::TransferMaterial {
            requester_agent_id,
            from_ledger: source @ MaterialLedgerId::Site(site),
            to_ledger: destination @ MaterialLedgerId::Agent(recipient),
            kind,
            amount,
            distance_km: 0,
            priority: _,
            route_id: None,
            route_ids,
            auto_reroute: false,
        } = action
        else {
            return false;
        };
        requester_agent_id == actor
            && recipient == actor
            && route_ids.is_empty()
            && *amount > 0
            // Grant objects encode `from->to:kind`. Keep the ledger boundary
            // and final material component unambiguous for site collection.
            && !site.contains("->")
            && !actor.contains("->")
            && !kind.contains("->")
            && !kind.contains(':')
            && kind.trim() == kind
            && matches!(
                evaluate_material_transfer_handoff(
                    &self.state, actor, source, destination, kind, *amount, 0, false,
                ),
                Ok(ColocatedHandoffDecision::DirectColocated(scope))
                    if scope.effective_owner_agent_id == actor
                        && scope.source_site_id.as_ref() == Some(site)
                        && self.state.location_anchors.contains_key(&scope.location_id)
            )
    }

    pub(crate) fn native_delegation_quote(&self, action: &Action) -> Result<u64, WorldError> {
        let cost = match action {
            Action::WorldRule {
                actor_id,
                request_id,
                command,
            } => {
                let event = DomainEvent::WorldRuleCommitted {
                    action_id: u64::MAX,
                    actor_id: actor_id.clone(),
                    request_id: request_id.clone(),
                    command: command.clone(),
                    governance_epoch: self.current_governance_epoch(),
                    world_binding: self.world_rule_binding(),
                };
                self.prepare_world_rule_event(&event, self.state.time)?;
                if self
                    .state
                    .world_rules
                    .as_ref()
                    .is_some_and(|rules| rules.has_exact_request(actor_id, request_id, command))
                {
                    0
                } else {
                    match command {
                        oasis7_agent_api::world_action::WorldRuleCommandV1::RecipeSubstitution { command } => {
                            if let oasis7_agent_api::world_action::RecipeSubstitutionCommandV1::Convert { decision_ref } = command.as_ref() {
                                let rules = self.state.world_rules.as_ref().ok_or_else(|| denied("substitution state unavailable"))?;
                                if rules.substitution.settlements.contains_key(&decision_ref.id) { 0 } else {
                                    let decision = rules.substitution.decisions.get(&decision_ref.id).filter(|d| d.decision_ref == *decision_ref).ok_or_else(|| denied("substitution decision unavailable"))?;
                                    i64::try_from(decision.candidate.authority.power_cost).map_err(|_| denied("substitution electricity cost overflow"))?
                                }
                            } else { 0 }
                        }
                        oasis7_agent_api::world_action::WorldRuleCommandV1::IndustrialWork { command } => {
                            if let oasis7_agent_api::world_action::IndustrialWorkCommandV1::StartRoot { root_ref, .. } = command.as_ref() {
                                let root = self.state.world_rules.as_ref().and_then(|rules| rules.industrial_work.roots.get(&root_ref.id)).filter(|r| r.root_ref == *root_ref).ok_or_else(|| denied("industrial root unavailable"))?;
                                crate::builtin_or_progression_recipe_plan(&root.pinned_recipe_id, root.accepted_batches).ok_or_else(|| denied("industrial recipe unavailable"))?.power_required
                            } else { 0 }
                        }
                        oasis7_agent_api::world_action::WorldRuleCommandV1::ConfirmAgentOrder {
                            ..
                        } => crate::world_rules::AGENT_MANUFACTURING_POWER,
                        oasis7_agent_api::world_action::WorldRuleCommandV1::EmergencySupply {
                            command:
                                oasis7_agent_api::world_action::EmergencySupplyCommandV1::Authorize {
                                    quantity,
                                    ..
                                },
                        } => *quantity,
                        _ => 0,
                    }
                }
            }
            Action::MoveAgent { .. } => 0,
            Action::TransferMaterial {
                requester_agent_id,
                from_ledger,
                to_ledger,
                kind,
                amount,
                distance_km,
                priority,
                route_id,
                route_ids,
                auto_reroute,
            } => {
                self.logistics_transfer_quote_with_route_id(
                    requester_agent_id,
                    from_ledger,
                    to_ledger,
                    kind,
                    *amount,
                    *distance_km,
                    *priority,
                    route_id.as_deref(),
                    route_ids,
                    *auto_reroute,
                )
                .map_err(|_| denied("domain_quote_unavailable"))?
                .tariff_electricity_total
            }
            Action::BuildFactory { spec, .. } => {
                let power = self
                    .state
                    .factory_construction_power_profiles
                    .get(&spec.factory_id)
                    .ok_or_else(|| denied("domain_quote_construction_power_missing"))?;
                if power.factory_id != spec.factory_id
                    || !power.active
                    || power.authority_revision == 0
                    || power.electricity_amount < 0
                {
                    return Err(denied("domain_quote_construction_power_invalid"));
                }
                let canonical = crate::builtin_or_progression_factory_spec(
                    &power.factory_kind,
                    &spec.factory_id,
                )
                .ok_or_else(|| denied("domain_quote_factory_kind_unsupported"))?;
                if &canonical != spec {
                    return Err(denied("domain_quote_factory_spec_mismatch"));
                }
                let profile = self
                    .state
                    .factory_profiles
                    .get(&spec.factory_id)
                    .ok_or_else(|| denied("domain_quote_factory_profile_missing"))?;
                let tags = |values: &[String]| {
                    values
                        .iter()
                        .map(|v| v.trim().to_ascii_lowercase())
                        .filter(|v| !v.is_empty())
                        .collect::<std::collections::BTreeSet<_>>()
                };
                if profile.factory_id != canonical.factory_id
                    || profile.tier != canonical.tier
                    || profile.recipe_slots != canonical.recipe_slots
                    || tags(&profile.tags) != tags(&canonical.tags)
                {
                    return Err(denied("domain_quote_factory_profile_mismatch"));
                }
                power.electricity_amount
            }
            Action::ScheduleEssentialRecipe {
                recipe_id, batches, ..
            } => {
                crate::builtin_or_progression_recipe_plan(recipe_id, *batches)
                    .ok_or_else(|| denied("domain_quote_unsupported"))?
                    .power_required
            }
            Action::ScheduleRecipe {
                factory_id,
                recipe_id,
                plan,
                ..
            } => {
                let base_plan =
                    crate::builtin_or_progression_recipe_plan(recipe_id, plan.accepted_batches)
                        .ok_or_else(|| denied("domain_quote_unsupported"))?;
                let world_plan = oasis7_world_state::state::industry_transition::batch_durability::build_world_paced_builtin_recipe_plan(
                    &self.state,
                    factory_id,
                    recipe_id,
                    plan.accepted_batches,
                )
                .ok_or_else(|| denied("domain_quote_unsupported"))?;
                let preset_counts = oasis7_agent_api::world_quote::canonical_recipe_batch_preset_counts(recipe_id)
                    .or_else(|| oasis7_agent_api::world_quote::progression_mining_recipe_batch_preset_counts(recipe_id));
                let preset_plan = preset_counts
                    .filter(|counts| counts.contains(&plan.accepted_batches))
                    .and_then(|_| {
                        oasis7_world_state::state::industry_transition::batch_durability::resolve_world_liquidity_preset_pacing_params(
                            &self.state,
                            factory_id,
                            recipe_id,
                        )
                    })
                    .and_then(|pacing| {
                        oasis7_agent_api::world_quote::builtin_or_progression_paced_recipe_plan(
                            recipe_id,
                            plan.accepted_batches,
                            pacing,
                        )
                    });
                let legacy_unpaced_compatible =
                    world_plan.power_required == base_plan.power_required && *plan == base_plan;
                if *plan != world_plan
                    && preset_plan.as_ref() != Some(plan)
                    && !legacy_unpaced_compatible
                {
                    return Err(denied("domain_quote_plan_mismatch"));
                }
                world_plan.power_required
            }
            Action::BodyAction { .. } => {
                let Some((actor_id, parsed)) = decode_site_beacon_body_action(action) else {
                    return Err(denied("domain_quote_unsupported"));
                };
                let command = parsed.map_err(|_| denied("action_unsupported"))?;
                match &command {
                    SiteBeaconCommandV1::PostSiteBeacon {
                        side,
                        qty,
                        settlement_currency,
                        unit_price_electricity_or_oc,
                        ..
                    } => {
                        if *settlement_currency != EscrowSettlementCurrency::Electricity {
                            return Err(denied("settlement_currency_unsupported"));
                        }
                        if let Some(currency) =
                            self.site_beacon_exact_replay_currency(actor_id, &command)?
                        {
                            if currency != EscrowSettlementCurrency::Electricity {
                                return Err(denied("settlement_currency_unsupported"));
                            }
                            0
                        } else {
                            if *qty <= 0 || *unit_price_electricity_or_oc <= 0 {
                                return Err(denied("domain_quote_invalid"));
                            }
                            match side {
                                EscrowBeaconSide::BuyMaterial => qty
                                    .checked_mul(*unit_price_electricity_or_oc)
                                    .ok_or_else(|| denied("domain_quote_invalid"))?,
                                EscrowBeaconSide::SellMaterial => 0,
                            }
                        }
                    }
                    SiteBeaconCommandV1::FulfillSiteBeacon {
                        site_id,
                        beacon_id,
                        fill_qty,
                        ..
                    } => {
                        if let Some(currency) =
                            self.site_beacon_exact_replay_currency(actor_id, &command)?
                        {
                            if currency != EscrowSettlementCurrency::Electricity {
                                return Err(denied("settlement_currency_unsupported"));
                            }
                            0
                        } else {
                            if *fill_qty <= 0 {
                                return Err(denied("domain_quote_invalid"));
                            }
                            let slot = self.active_site_beacon_slot(site_id, beacon_id)?;
                            if slot.settlement_currency != EscrowSettlementCurrency::Electricity {
                                return Err(denied("settlement_currency_unsupported"));
                            }
                            match slot.side {
                                EscrowBeaconSide::SellMaterial => fill_qty
                                    .checked_mul(slot.unit_price_electricity_or_oc)
                                    .ok_or_else(|| denied("domain_quote_invalid"))?,
                                EscrowBeaconSide::BuyMaterial => 0,
                            }
                        }
                    }
                    SiteBeaconCommandV1::CancelSiteBeacon { .. } => 0,
                }
            }
            // Module-produced plans require their actual native plan at the
            // execution seam. Never trust a desired-batch request as a quote.
            _ => return Err(denied("domain_quote_unsupported")),
        };
        u64::try_from(cost).map_err(|_| denied("domain_quote_invalid"))
    }

    fn site_beacon_exact_replay_currency(
        &self,
        actor_id: &str,
        command: &SiteBeaconCommandV1,
    ) -> Result<Option<EscrowSettlementCurrency>, WorldError> {
        let registry = self
            .state
            .spatial_beacon_registry()
            .map_err(|_| denied("domain_quote_unavailable"))?;
        match command {
            SiteBeaconCommandV1::PostSiteBeacon {
                request_id,
                beacon_id,
                site_id,
                maker_material_ledger,
                side,
                material_kind,
                qty,
                settlement_currency,
                unit_price_electricity_or_oc,
                expires_at_tick,
            } => {
                let Some(existing) = registry.post_receipts_by_request.get(request_id) else {
                    return Ok(None);
                };
                let exact = existing.maker_owner_id == actor_id
                    && existing.beacon_id == *beacon_id
                    && existing.site_id == *site_id
                    && existing.maker_material_ledger == *maker_material_ledger
                    && existing.side == *side
                    && existing.material_kind == *material_kind
                    && existing.posted_qty == *qty
                    && existing.settlement_currency == *settlement_currency
                    && existing.unit_price_electricity_or_oc == *unit_price_electricity_or_oc
                    && existing.expires_at_tick == *expires_at_tick;
                exact
                    .then_some(existing.settlement_currency)
                    .ok_or_else(|| denied("domain_quote_unavailable"))
                    .map(Some)
            }
            SiteBeaconCommandV1::FulfillSiteBeacon {
                request_id,
                site_id,
                beacon_id,
                taker_material_ledger,
                expected_revision,
                fill_qty,
            } => {
                let Some(existing) = registry.fulfill_receipts_by_request.get(request_id) else {
                    return Ok(None);
                };
                let exact = existing.taker_agent_id == actor_id
                    && existing.site_id == *site_id
                    && existing.beacon_id == *beacon_id
                    && existing.taker_material_ledger == *taker_material_ledger
                    && existing.previous_revision == *expected_revision
                    && existing.filled_qty == *fill_qty;
                exact
                    .then_some(existing.settlement_currency)
                    .ok_or_else(|| denied("domain_quote_unavailable"))
                    .map(Some)
            }
            SiteBeaconCommandV1::CancelSiteBeacon { .. } => Ok(None),
        }
    }

    fn active_site_beacon_slot(
        &self,
        site_id: &str,
        beacon_id: &str,
    ) -> Result<EscrowBeaconSlot, WorldError> {
        let registry = self
            .state
            .spatial_beacon_registry()
            .map_err(|_| denied("domain_quote_unavailable"))?;
        registry
            .beacons_by_id
            .get(beacon_id)
            .filter(|slot| slot.site_id == site_id && slot.is_active())
            .cloned()
            .ok_or_else(|| denied("domain_quote_unavailable"))
    }
}
