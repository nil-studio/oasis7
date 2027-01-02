//! Sparse atomic projection for terminal agent-claim outcomes.

use serde::ser::SerializeStruct;
use std::collections::BTreeMap;

use super::super::{
    AgentCell, DomainEvent, MainTokenAccountBalance, MainTokenSupplyState, MaterialLedgerId,
    WorldError, WorldTime,
};
use super::agent_claim_terminal_replay::{
    AgentClaimTerminalEvent, AgentClaimTerminalReplayError, ClaimTerminalRead,
};
use super::economy_data_publication::{
    invalid_resource_balance as invalid, serialize_main_token_treasury, serialize_sparse_map,
    serialize_sparse_map_with_deletion, serialize_world_materials,
};

#[derive(Debug)]
pub struct PreparedAgentClaimTerminal {
    event: DomainEvent,
    actor: String,
    account_key: String,
    target: String,
    account: Option<MainTokenAccountBalance>,
    supply: MainTokenSupplyState,
    treasury: BTreeMap<String, u128>,
    last_epoch: u64,
    agent: AgentCell,
    materials: BTreeMap<String, i64>,
}

impl PreparedAgentClaimTerminal {
    pub fn prepare(
        state: &impl crate::AsPublicationWorldView,
        event: &DomainEvent,
        now: WorldTime,
    ) -> Result<Self, WorldError> {
        let state = &state.as_publication_world_view();
        let terminal = AgentClaimTerminalEvent::from_domain_event(event)
            .map_err(|reason| invalid(reason.to_string()))?;
        let (actor, target, epoch) = terminal.publication();
        let mut agent =
            state
                .agents
                .get(actor)
                .cloned()
                .ok_or_else(|| WorldError::AgentNotFound {
                    agent_id: actor.to_owned(),
                })?;
        let raw_claim = state.agent_claims.get(target);
        let account_key = raw_claim
            .and_then(|c| c.owner_account_id.as_deref())
            .unwrap_or(actor)
            .to_owned();
        let plan = terminal
            .prepare(
                ClaimTerminalRead {
                    claim: raw_claim,
                    account: state.main_token_balances.get(&account_key),
                    supply: state.main_token_supply,
                    grant: state.restricted_starter_claim_grants.get(&account_key),
                },
                |bucket| {
                    Ok::<_, std::convert::Infallible>(
                        state
                            .main_token_treasury_balances
                            .get(bucket)
                            .copied()
                            .unwrap_or_default(),
                    )
                },
            )
            .map_err(|error| match error {
                AgentClaimTerminalReplayError::Rule(reason) => invalid(reason.to_string()),
                AgentClaimTerminalReplayError::Source(never) => match never {},
            })?;
        agent.last_active = now;
        Ok(Self {
            event: event.clone(),
            actor: actor.to_owned(),
            account_key,
            target: target.to_owned(),
            account: plan.account.map(|row| MainTokenAccountBalance {
                account_id: row.account_id.to_owned(),
                liquid_balance: row.liquid,
                vested_balance: row.vested,
                restricted_starter_claim_balance: row.restricted,
                restricted_fee_grant_balance: row.fee_grant,
            }),
            supply: plan.supply,
            treasury: plan
                .treasury
                .into_iter()
                .flatten()
                .map(|(key, value)| (key.to_owned(), value))
                .collect(),
            last_epoch: state.agent_claim_last_processed_epoch.max(epoch),
            agent,
            materials: state
                .material_ledgers
                .get(&MaterialLedgerId::world())
                .filter(|materials| !materials.is_empty())
                .unwrap_or(state.materials)
                .clone(),
        })
    }

    pub fn matches_event(&self, event: &DomainEvent) -> bool {
        &self.event == event
    }

    pub fn install_infallible(self, state: &mut impl crate::AsPublicationWorldMut) {
        let state = state.as_publication_world_mut();
        state.agent_claims.remove(&self.target);
        state.agents.insert(self.actor.clone(), self.agent);
        if let Some(account) = self.account {
            state.main_token_balances.insert(self.account_key, account);
        }
        *state.main_token_supply = self.supply;
        state.main_token_treasury_balances.extend(self.treasury);
        *state.agent_claim_last_processed_epoch = self.last_epoch;
        *state.materials = self.materials.clone();
        state
            .material_ledgers
            .insert(MaterialLedgerId::world(), self.materials);
    }

    pub fn serialize_agents<S: SerializeStruct>(
        &self,
        state: &impl crate::AsPublicationWorldView,
        out: &mut S,
    ) -> Result<(), S::Error> {
        let state = &state.as_publication_world_view();
        let mut agent = self.agent.clone();
        agent.mailbox.push_back(self.event.clone());
        let updates = BTreeMap::from([(self.actor.clone(), agent)]);
        serialize_sparse_map(out, "agents", state.agents, &updates)
    }

    pub fn serialize_materials<S: SerializeStruct>(
        &self,
        state: &impl crate::AsPublicationWorldView,
        out: &mut S,
    ) -> Result<(), S::Error> {
        let state = &state.as_publication_world_view();
        serialize_world_materials(out, state, &self.materials)
    }

    pub fn serialize_claims<S: SerializeStruct>(
        &self,
        state: &impl crate::AsPublicationWorldView,
        out: &mut S,
    ) -> Result<(), S::Error> {
        let state = &state.as_publication_world_view();
        let updates: BTreeMap<String, super::super::AgentClaimState> = BTreeMap::new();
        serialize_sparse_map_with_deletion(
            out,
            "agent_claims",
            state.agent_claims,
            &updates,
            Some(&self.target),
        )
    }

    pub fn serialize_last_epoch<S: SerializeStruct>(&self, out: &mut S) -> Result<(), S::Error> {
        out.serialize_field("agent_claim_last_processed_epoch", &self.last_epoch)
    }

    pub fn serialize_token<S: SerializeStruct>(
        &self,
        state: &impl crate::AsPublicationWorldView,
        out: &mut S,
    ) -> Result<(), S::Error> {
        let state = &state.as_publication_world_view();
        out.serialize_field("main_token_supply", &self.supply)?;
        let updates = self
            .account
            .clone()
            .map(|account| BTreeMap::from([(self.account_key.clone(), account)]))
            .unwrap_or_default();
        serialize_sparse_map(
            out,
            "main_token_balances",
            state.main_token_balances,
            &updates,
        )
    }

    pub fn serialize_treasury<S: SerializeStruct>(
        &self,
        state: &impl crate::AsPublicationWorldView,
        out: &mut S,
    ) -> Result<(), S::Error> {
        let state = &state.as_publication_world_view();
        serialize_main_token_treasury(out, state, &self.treasury)
    }
}
