//! Canonical serialization entry points for base and projected world state.
use super::*;

impl Serialize for WorldState {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serialize_world_state(
            self, None, None, None, None, None, None, None, None, None, None, None, None, None,
            None, None, None, None, None, None, None, None, None, None, None, None, None, None,
            None, None, None, None, None, None, None, None, None, None, None, None, None, None,
            None, None, None, None, None, serializer,
        )
    }
}

impl Serialize for WorldStateProjection<'_> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        if self
            .tick_recipes
            .is_some_and(|recipe| recipe.pending.is_some())
            && self.industry_overlay.is_some()
        {
            return Err(serde::ser::Error::custom(
                "conflicting pending recipe projections",
            ));
        }
        if self.tick_collect_data_nonces.is_some() && self.economy_data_overlay.is_some() {
            return Err(serde::ser::Error::custom(
                "conflicting Tick collection nonce projections",
            ));
        }
        if self.tick_data_permissions.is_some() && self.economy_data_overlay.is_some() {
            return Err(serde::ser::Error::custom(
                "conflicting Tick Data permission projections",
            ));
        }

        if let Some(recipe) = self.tick_recipes.and_then(|rows| rows.fields)
            && (self.industry_overlay.is_some()
                || self.core_policy_overlay.is_some()
                || !recipe.ordered())
        {
            return Err(serde::ser::Error::custom("invalid Tick recipe projections"));
        }
        if let Some(fields) = self.tick_gameplay_policy
            && (self.core_policy_overlay.is_some()
                || fields.stage.is_some()
                    && (self.industry_overlay.is_some()
                        || self
                            .tick_factory_builds
                            .as_ref()
                            .is_some_and(|builds| builds.stage.is_some())))
        {
            return Err(serde::ser::Error::custom(
                "conflicting Tick gameplay policy projections",
            ));
        }
        if let Some(claims) = &self.tick_claim_fields
            && (!claims.ordered_keys()
                || self.agent_claim_terminal_overlay.is_some()
                || self.agent_claim_economic_overlay.is_some()
                || self.agent_claim_light_lifecycle_overlay.is_some())
        {
            return Err(serde::ser::Error::custom(
                "invalid Tick claim field projection",
            ));
        }
        if let Some(tokens) = &self.tick_claim_tokens
            && (!tokens.ordered_keys()
                || self.world_rule_overlay.is_some()
                || self.agent_claim_terminal_overlay.is_some()
                || self.agent_claim_economic_overlay.is_some()
                || self.starter_oc_claim_overlay.is_some()
                || self.main_token_restricted_claim_overlay.is_some()
                || self.main_token_governance_monetary_overlay.is_some()
                || self.main_token_monetary_overlay.is_some()
                || self.node_points_settlement_overlay.is_some())
        {
            return Err(serde::ser::Error::custom(
                "invalid Tick claim token field projection",
            ));
        }
        if self.tick_crises.is_some()
            && matches!(
                self.governance_meta_overlay,
                Some(
                    crate::world::governance_meta_publication::PreparedGovernanceMetaEvent::Crisis(
                        _
                    )
                )
            )
        {
            return Err(serde::ser::Error::custom(
                "conflicting Tick crisis projections",
            ));
        }
        if (self.tick_votes.is_some() || self.tick_gameplay_proposals.is_some())
            && matches!(
                self.governance_meta_overlay,
                Some(crate::world::governance_meta_publication::PreparedGovernanceMetaEvent::Proposal(_))
            )
        {
            return Err(serde::ser::Error::custom("conflicting Tick vote projections"));
        }
        if let Some(contracts) = &self.tick_contract_fields
            && (self.economic_contract_overlay.is_some()
                || self.alliance_war_overlay.is_some()
                || !contracts.organization_settlements.is_empty()
                    && (self.world_rule_overlay.is_some() || self.industry_overlay.is_some())
                || !contracts.scores.is_empty()
                    && self
                        .tick_wars
                        .as_ref()
                        .is_some_and(|wars| !wars.reputation.is_empty()))
        {
            return Err(serde::ser::Error::custom(
                "conflicting tick contract field projections",
            ));
        }
        if (self.tick_organization_membership.is_some() || self.tick_restricted_power.is_some())
            && (self.world_rule_overlay.is_some()
                || self.industry_overlay.is_some()
                || self.alliance_war_overlay.is_some()
                || self.economic_contract_overlay.is_some())
        {
            return Err(serde::ser::Error::custom(
                "conflicting tick organization membership projections",
            ));
        }
        if let Some(modules) = self.tick_module_fields.as_ref() {
            if (modules.review.is_some() && self.module_release_overlay.is_some())
                || self.module_instance_overlay.is_some()
                || self.module_marketplace_overlay.is_some()
            {
                return Err(serde::ser::Error::custom(
                    "conflicting tick module field projections",
                ));
            }
            if !modules.ordered_keys() {
                return Err(serde::ser::Error::custom(
                    "tick module field keys must be strictly ordered",
                ));
            }
        }
        if self.tick_alliances.is_some()
            && (self.world_rule_overlay.is_some() || self.alliance_war_overlay.is_some())
        {
            return Err(serde::ser::Error::custom(
                "conflicting tick alliance field projections",
            ));
        }
        if let Some(fields) = &self.tick_wars
            && (!fields.ordered_keys()
                || self.economic_contract_overlay.is_some()
                || self.alliance_war_overlay.is_some())
        {
            return Err(serde::ser::Error::custom(
                "invalid tick war field projections",
            ));
        }
        if let Some(rows) = self.tick_meta_progress
            && (!rows.windows(2).all(|pair| pair[0].0 < pair[1].0)
                || matches!(self.governance_meta_overlay, Some(crate::world::governance_meta_publication::PreparedGovernanceMetaEvent::Meta(_))))
        {
            return Err(serde::ser::Error::custom("invalid Tick MetaProgress rows"));
        }
        if let Some(replay) = self.tick_material_replay.as_ref()
            && (self.industry_overlay.is_some()
                || !replay.matches_routes(self.state)
                || (!replay.industry.is_empty()
                    && (self.module_release_overlay.is_some()
                        || self.core_policy_overlay.is_some())))
        {
            return Err(serde::ser::Error::custom(
                "invalid tick material replay projection",
            ));
        }
        if let Some(tick) = self.tick_overlay.as_ref()
            && (!tick.agents.windows(2).all(|pair| pair[0].id < pair[1].id)
                || tick.factories.is_some_and(|rows| {
                    if let Some(builds) = self
                        .tick_factory_builds
                        .as_ref()
                        .filter(|builds| !builds.settled.is_empty() || !builds.recycled.is_empty())
                    {
                        return !builds.matches_factory_rows(self.state, rows);
                    }
                    rows.len() != self.state.factories.len()
                        || rows
                            .iter()
                            .zip(&self.state.factories)
                            .any(|(row, (id, factory))| {
                                row.id != id || !std::ptr::eq(row.factory, factory)
                            })
                })
                || self.body_overlay.is_some()
                || self.world_rule_overlay.is_some()
                || self.command_agent_resources.is_some()
                || self
                    .command_overlay
                    .as_ref()
                    .is_some_and(|command| !command.agents.is_empty())
                || self.module_instance_overlay.is_some()
                || self.module_release_overlay.is_some()
                || self.module_marketplace_overlay.is_some()
                || self.economy_data_overlay.is_some()
                || self.economic_contract_overlay.is_some()
                || self.alliance_war_overlay.is_some()
                || self.governance_meta_overlay.is_some()
                || self.core_policy_overlay.is_some()
                || self.industry_overlay.is_some()
                || self.power_redemption_overlay.is_some()
                || self.node_points_settlement_overlay.is_some()
                || self.main_token_monetary_overlay.is_some()
                || self.main_token_governance_monetary_overlay.is_some()
                || self.main_token_restricted_claim_overlay.is_some()
                || self.starter_oc_claim_overlay.is_some()
                || self.agent_claim_light_lifecycle_overlay.is_some()
                || self.agent_claim_economic_overlay.is_some()
                || self.agent_claim_terminal_overlay.is_some()
                || self.industry_history_overlay.is_some())
        {
            return Err(serde::ser::Error::custom(
                "conflicting tick field projections",
            ));
        }
        if let Some(overlay) = self.body_overlay.as_ref()
            && overlay.requires_body_target()
            && !self.state.agents.contains_key(&overlay.agent_id)
        {
            return Err(serde::ser::Error::custom(format!(
                "body overlay target agent not found: {}",
                overlay.agent_id
            )));
        }
        if self.command_agent_resources.is_some()
            && self
                .command_overlay
                .as_ref()
                .is_some_and(|overlay| !overlay.agents.is_empty())
        {
            return Err(serde::ser::Error::custom(
                "conflicting command agent projections",
            ));
        }
        serialize_world_state(
            self.state,
            self.world_rule_overlay,
            self.body_overlay.as_ref(),
            self.command_overlay.as_ref(),
            self.command_agent_resources,
            self.module_visual_entities_overlay,
            self.module_instance_overlay,
            self.module_release_overlay,
            self.module_marketplace_overlay,
            self.governance_identity_profile_overlay.as_ref(),
            self.governance_registry_overlay,
            self.agent_intent_overlay,
            self.economy_data_overlay,
            self.tick_contract_fields.as_ref(),
            self.tick_data_fields(),
            self.economic_contract_overlay,
            self.alliance_war_overlay,
            self.governance_meta_overlay,
            self.core_policy_overlay,
            self.industry_overlay,
            self.power_redemption_overlay,
            self.node_points_settlement_overlay,
            self.main_token_monetary_overlay,
            self.main_token_governance_monetary_overlay,
            self.main_token_restricted_claim_overlay,
            self.starter_oc_claim_overlay,
            self.agent_claim_light_lifecycle_overlay,
            self.agent_claim_economic_overlay,
            self.agent_claim_terminal_overlay,
            self.product_validation_delivery_cursor,
            self.industry_history_overlay,
            self.tick_overlay.as_ref(),
            self.tick_module_fields.as_ref(),
            self.tick_material_replay.as_ref(),
            self.tick_factory_builds.as_ref(),
            self.tick_recipes,
            self.tick_product_validation,
            self.tick_meta_progress,
            self.tick_wars.as_ref(),
            self.tick_alliances.as_ref(),
            self.tick_claim_fields.as_ref(),
            self.tick_claim_tokens.as_ref(),
            self.tick_restricted_power,
            self.tick_organization_membership,
            self.tick_votes,
            self.tick_crises,
            self.tick_gameplay_proposals,
            self.tick_gameplay_policy,
            serializer,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{agent_cell::AgentCell, agent_state::AgentState};
    use oasis7_agent_api::world_action::GeoPos;

    #[test]
    fn permissions_and_signed_collection_nonces_compose_in_either_order() {
        let state = WorldState::default();
        let permissions = BTreeSet::from([String::from("collector")]);
        let nonces = BTreeMap::from([(String::from("collector"), 7_u64)]);
        let mut expected = state.clone();
        expected
            .data_access_permissions
            .insert("owner".into(), permissions.clone());
        expected
            .authenticated_collect_data_last_nonces
            .insert("owner".into(), nonces.clone());
        let grants = [("owner", Some(&permissions))];
        let signed = [("owner", Some(&nonces))];
        for projected in [
            WorldStateProjection::borrowed(&state)
                .with_tick_data_permissions(&grants)
                .with_tick_collect_data_nonces(&signed),
            WorldStateProjection::borrowed(&state)
                .with_tick_collect_data_nonces(&signed)
                .with_tick_data_permissions(&grants),
        ] {
            assert_eq!(
                serde_cbor::to_vec(&projected).unwrap(),
                serde_cbor::to_vec(&expected).unwrap()
            );
            assert_eq!(
                serde_json::to_vec(&projected).unwrap(),
                serde_json::to_vec(&expected).unwrap()
            );
        }
    }

    #[test]
    fn native_tick_permissions_refuse_an_unordered_economy_data_overlay() {
        let mut state = WorldState::default();
        for id in ["owner", "grantee"] {
            state.agents.insert(
                id.into(),
                AgentCell::new(AgentState::new(id, GeoPos::new(0, 0, 0)), 0),
            );
        }
        let grant = DomainEvent::DataAccessGranted {
            owner_agent_id: "owner".into(),
            grantee_agent_id: "grantee".into(),
        };
        let hot = crate::world::economy_data_publication::PreparedEconomyDataEvent::prepare(
            &state, &grant, 1,
        )
        .unwrap();
        let edits = [("owner", None)];
        let projected = WorldStateProjection::borrowed(&state);
        assert!(serde_cbor::to_vec(&projected.with_tick_data_permissions(&edits)).is_ok());
        let projected = WorldStateProjection::borrowed(&state).with_economy_data_overlay(&hot);
        assert!(serde_cbor::to_vec(&projected).is_ok());
        let overlap = projected.with_tick_data_permissions(&edits);
        let error = serde_cbor::to_vec(&overlap).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("conflicting Tick Data permission projections")
        );
    }
}
