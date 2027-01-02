pub use crate::*;
pub use oasis7_world_state_publications::world::{
    agent_claim_economic_publication, agent_claim_light_lifecycle_publication,
    agent_claim_monetary_replay, agent_claim_nonterminal_replay, agent_claim_terminal_publication,
    agent_claim_terminal_replay, agent_intent_publication, governance_registry_publication,
    main_token_governance_monetary_publication, main_token_monetary_publication,
    main_token_restricted_claim_publication, node_points_settlement_publication,
    power_redemption_publication, pure_helpers, starter_oc_claim_publication,
};

#[path = "world"]
pub mod alliance_war_publication {
    pub use oasis7_world_state_publications::world::alliance_war_publication::*;
    #[cfg(test)]
    #[path = "alliance_war_publication_tests.rs"]
    mod alliance_war_publication_tests;
}

#[path = "world"]
pub mod economic_contract_publication {
    #[cfg(test)]
    use crate::{
        AgentCell, DomainEvent, EconomicContractFulfillmentKind, EconomicContractState,
        EconomicContractStatus, WorldError, WorldState,
    };
    #[cfg(test)]
    use oasis7_agent_api::world_action::ResourceKind;
    pub use oasis7_world_state_publications::world::economic_contract_publication::*;

    #[cfg(test)]
    #[path = "../../tests/unit/economic_contract_expiry_tests.rs"]
    mod expiry_tests;

    #[cfg(test)]
    #[path = "."]
    mod exchange_tests_scope {
        pub use super::exchange::*;
        pub use super::*;
        #[path = "../../tests/unit/economic_contract_exchange_tests.rs"]
        mod tests;
    }
}

#[path = "world"]
pub mod economy_data_publication {
    #[cfg(test)]
    use crate::{AgentCell, DomainEvent, WorldError, WorldState};
    #[cfg(test)]
    use oasis7_agent_api::world_action::ResourceKind;
    pub use oasis7_world_state_publications::world::economy_data_publication::*;

    #[cfg(test)]
    #[path = "../../tests/unit/collection_balances_tests.rs"]
    mod collection_balances_tests;
}

#[path = "world"]
pub mod governance_meta_publication {
    pub use oasis7_world_state_publications::world::governance_meta_publication::*;
    #[cfg(test)]
    #[path = "governance_meta_publication_tests.rs"]
    mod governance_meta_publication_tests;
    #[cfg(test)]
    #[path = "."]
    mod meta_progress_tests_scope {
        pub use super::meta_progress::*;
        #[path = "governance_meta_progress_tests.rs"]
        mod governance_meta_progress_tests;
    }
}

#[path = "world"]
pub mod governance_vote_transition {
    #[cfg(test)]
    use crate::*;
    pub use oasis7_world_state_publications::world::governance_vote_transition::*;
    #[cfg(test)]
    #[path = "governance_vote_transition_tests.rs"]
    mod tests;
}

#[path = "world"]
pub mod main_token_monetary_fee_settlement {
    pub use oasis7_world_state_publications::world::main_token_monetary_fee_settlement::*;
    #[cfg(test)]
    #[path = "main_token_monetary_fee_settlement_tests.rs"]
    mod main_token_monetary_fee_settlement_tests;
}

pub mod cognition_economy;
pub mod runtime_values;
pub mod starter_sybil_and_drip_cap;
pub use cognition_economy::*;
pub use pure_helpers::{
    MATERIAL_TRANSFER_LOSS_PER_KM_BPS, MATERIAL_TRANSFER_MAX_INFLIGHT,
    MATERIAL_TRANSFER_SPEED_KM_PER_TICK, material_transit_has_capacity,
    material_transit_loss_bps_for_profile, material_transit_loss_bps_for_state,
    material_transit_ticks, recipe_preferred_tags_compatible, recipe_stage_gate_allowed,
};
pub use runtime_values::*;

#[path = "world"]
pub mod industrial_control {
    use crate::WorldState;
    use crate::world_rules::{OrganizationWorldView, WorldRulesStateV1};
    pub use oasis7_world_state_rules::industrial_control::{
        AgentOwnerRead, ResolvedAgentOwnerSourceId, ResolvedAgentOwnerV1, ResolvedAgentOwnerView,
        is_manufactured_agent_with_rules, resolve_agent_owner_view, resolved_agent_owner_in_view,
        resolved_agent_owner_view_in_view,
    };

    impl WorldState {
        pub fn is_manufactured_agent(&self, agent: &str) -> bool {
            self.is_manufactured_agent_with(
                agent,
                &mut |_, _| Ok::<_, std::convert::Infallible>(()),
            )
            .unwrap_or(false)
        }

        pub fn is_manufactured_agent_with<E>(
            &self,
            agent: &str,
            charge: &mut impl FnMut(u64, u64) -> Result<(), E>,
        ) -> Result<bool, E> {
            is_manufactured_agent_with_rules(self.world_rules.as_ref(), agent, charge)
        }

        pub fn resolved_agent_owner(&self, agent: &str) -> Option<ResolvedAgentOwnerV1> {
            resolved_agent_owner_in_view(OrganizationWorldView::from(self), agent)
        }

        pub fn resolved_agent_owner_view_with<E>(
            &self,
            agent: &str,
            charge: &mut impl FnMut(u64, u64) -> Result<(), E>,
        ) -> Result<Option<ResolvedAgentOwnerView<'_>>, E> {
            self.resolved_agent_owner_view_with_rules(self.world_rules.as_ref(), agent, charge)
        }

        pub(crate) fn resolved_agent_owner_view_with_rules<'a, E>(
            &'a self,
            rules: Option<&'a WorldRulesStateV1>,
            agent: &str,
            charge: &mut impl FnMut(u64, u64) -> Result<(), E>,
        ) -> Result<Option<ResolvedAgentOwnerView<'a>>, E> {
            resolved_agent_owner_view_in_view(
                OrganizationWorldView::from(self),
                rules,
                agent,
                charge,
            )
        }
    }

    #[cfg(test)]
    #[path = "industrial_control_tests.rs"]
    mod tests;
}
pub use industrial_control::*;
pub mod logistics {
    pub use super::pure_helpers::{
        MATERIAL_TRANSFER_LOSS_PER_KM_BPS, MATERIAL_TRANSFER_MAX_INFLIGHT,
        MATERIAL_TRANSFER_SPEED_KM_PER_TICK, material_transit_has_capacity,
        material_transit_loss_bps_for_profile, material_transit_loss_bps_for_state,
        material_transit_ticks, recipe_preferred_tags_compatible, recipe_stage_gate_allowed,
    };
}
