pub use crate::*;
use std::collections::BTreeMap;
pub mod agent_claim_economic_publication;
pub mod agent_claim_light_lifecycle_publication;
pub mod agent_claim_monetary_replay;
pub mod agent_claim_nonterminal_replay;
pub mod agent_claim_terminal_publication;
pub mod agent_claim_terminal_replay;
pub mod agent_intent_publication;
pub mod alliance_war_publication;
pub mod economic_contract_publication;
pub mod economy_data_publication;
pub mod governance_meta_publication;
pub mod governance_registry_publication;
pub mod governance_vote_transition;
pub mod main_token_governance_monetary_publication;
pub mod main_token_monetary_fee_settlement;
pub mod main_token_monetary_publication;
pub mod main_token_restricted_claim_publication;
pub mod node_points_settlement_publication;
pub mod power_redemption_publication;
pub mod runtime_values;
pub mod starter_oc_claim_publication;
pub mod starter_sybil_and_drip_cap;
pub use runtime_values::*;
pub mod cognition_economy;
pub use cognition_economy::*;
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
pub mod pure_helpers;
pub use pure_helpers::*;
pub mod logistics {
    pub use super::pure_helpers::*;
}
